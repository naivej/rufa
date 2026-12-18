use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    ptr, slice,
};

use super::{Issue, MAX_FILE, NAMESPACE, Zeroizing, unavailable};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FileDispositionInfo, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        SetFileInformationByHandle,
    },
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};
use zeroize::Zeroize;

pub(super) struct Store {
    _exclusive: File,
    file: PathBuf,
    stage: PathBuf,
    binding: [u8; 32],
}

pub(super) fn directory() -> Result<PathBuf, Issue> {
    Ok(local_app_data()?.join("Rufa").join(NAMESPACE.0))
}

impl Store {
    pub(super) fn open(directory: &Path, slot: &str, binding: [u8; 32]) -> Result<Self, Issue> {
        fs::create_dir_all(directory).map_err(|_| unavailable())?;
        let exclusive = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open(directory.join(format!("{slot}.lock")))
            .map_err(|_| unavailable())?;
        let stage = directory.join(format!("{slot}.new"));
        remove_if_present(&stage)?;
        Ok(Self {
            _exclusive: exclusive,
            file: directory.join(format!("{slot}.dpapi")),
            stage,
            binding,
        })
    }

    pub(super) fn exists(&self) -> Result<bool, Issue> {
        self.file.try_exists().map_err(|_| unavailable())
    }

    pub(super) fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Issue> {
        let file = match File::open(&self.file) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(unavailable()),
        };
        self.decrypt(&file).map(Some)
    }

    fn decrypt(&self, file: &File) -> Result<Zeroizing<Vec<u8>>, Issue> {
        let mut ciphertext = Zeroizing::new(Vec::new());
        file.take((MAX_FILE + 1) as u64)
            .read_to_end(&mut ciphertext)
            .map_err(|_| unavailable())?;
        crypt(&ciphertext, &self.binding, false)
    }

    pub(super) fn write(&self, plaintext: &[u8]) -> Result<(), Issue> {
        let ciphertext = crypt(plaintext, &self.binding, true)?;
        let result = (|| {
            let mut stage = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&self.stage)
                .map_err(|_| unavailable())?;
            stage
                .write_all(&ciphertext)
                .and_then(|()| stage.sync_all())
                .map_err(|_| unavailable())?;
            drop(stage);
            let stage = wide_path(&self.stage);
            let file = wide_path(&self.file);
            // The locked staging and destination files share a directory and volume.
            let renamed =
                unsafe { MoveFileExW(stage.as_ptr(), file.as_ptr(), MOVEFILE_WRITE_THROUGH) };
            (renamed != 0).then_some(()).ok_or_else(unavailable)
        })();
        if result.is_err() {
            let _ = remove_if_present(&self.stage);
        }
        result
    }

    pub(super) fn clear(&self, expected: Option<&[u8]>) -> Result<bool, Issue> {
        remove_if_present(&self.stage)?;
        match expected {
            Some(expected) => self.remove_if(|record| record == expected),
            None => remove_if_present(&self.file),
        }
    }

    fn remove_if(&self, matches: impl FnOnce(&[u8]) -> bool) -> Result<bool, Issue> {
        // The slot lock coordinates Rufa processes. Keep independent writers
        // from replacing the file while we compare and retire this record.
        let file = match OpenOptions::new()
            .access_mode(FILE_GENERIC_READ | DELETE)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.file)
        {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(unavailable()),
        };
        if !matches(&self.decrypt(&file)?) {
            return Ok(false);
        }
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: the exclusive handle and disposition remain valid for the
        // entire call. Dropping the handle deletes this exact file on success.
        let result = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                ptr::from_ref(&disposition).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        (result != 0).then_some(true).ok_or_else(unavailable)
    }
}

#[test]
fn dpapi_grant_cannot_be_replaced_between_comparison_and_deletion() {
    let root = std::env::temp_dir().join(format!("rufa-dpapi-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let store = Store::open(&root, "synthetic", [1; 32]).unwrap();
    store.write(b"initial").unwrap();
    let replacement = root.join("replacement");
    fs::write(&replacement, b"other character").unwrap();
    let mut replaced = false;
    let removed = store
        .remove_if(|bytes| {
            replaced = fs::rename(&replacement, &store.file).is_ok();
            bytes == b"initial"
        })
        .unwrap();
    drop(store);
    let intact = fs::read(&replacement).ok();
    let _ = fs::remove_file(replacement);
    fs::remove_dir(&root).unwrap();
    assert!(removed);
    assert!(!replaced);
    assert_eq!(intact.unwrap(), b"other character");
}

fn remove_if_present(file: &Path) -> Result<bool, Issue> {
    match fs::remove_file(file) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(_) => Err(unavailable()),
    }
}

fn local_app_data() -> Result<PathBuf, Issue> {
    let mut wide = ptr::null_mut();
    // A null user token selects the interactive current user's known folder.
    let result =
        unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, ptr::null_mut(), &mut wide) };
    if result < 0 || wide.is_null() {
        return Err(unavailable());
    }
    // The Shell provides an allocated, null-terminated UTF-16 path.
    let mut length = 0;
    unsafe {
        while *wide.add(length) != 0 {
            length += 1;
        }
        let directory = PathBuf::from(OsString::from_wide(slice::from_raw_parts(wide, length)));
        CoTaskMemFree(wide.cast());
        Ok(directory)
    }
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

struct LocalBlob(CRYPT_INTEGER_BLOB);

impl Drop for LocalBlob {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            // DPAPI owns the allocation until LocalFree. Scrub decrypted bytes first.
            unsafe {
                slice::from_raw_parts_mut(self.0.pbData, self.0.cbData as usize).zeroize();
                LocalFree(self.0.pbData.cast());
            }
        }
    }
}

fn blob(input: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        // DPAPI reads the input blob through this legacy mutable pointer.
        pbData: input.as_ptr().cast_mut(),
    }
}

fn crypt(input: &[u8], binding: &[u8; 32], protect: bool) -> Result<Zeroizing<Vec<u8>>, Issue> {
    if input.is_empty() || input.len() > MAX_FILE {
        return Err(unavailable());
    }
    let input = blob(input);
    let entropy = blob(binding);
    let mut output = LocalBlob(CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    });
    // Current-user protection is the default when CRYPTPROTECT_LOCAL_MACHINE is absent.
    let success = unsafe {
        if protect {
            CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output.0,
            )
        } else {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output.0,
            )
        }
    };
    if success == 0 || output.0.pbData.is_null() || output.0.cbData as usize > MAX_FILE {
        return Err(unavailable());
    }
    // A successful DPAPI call supplies cbData accessible bytes.
    let value = unsafe { slice::from_raw_parts(output.0.pbData, output.0.cbData as usize) };
    Ok(Zeroizing::new(value.to_vec()))
}
