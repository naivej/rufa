//! Current-user protection for a single explicitly selected read-only EVE account.
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
    },
    path::{Path, PathBuf},
    ptr, slice,
};

use rufa::preview::Issue;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
    Storage::FileSystem::{
        FILE_FLAG_DELETE_ON_CLOSE, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    },
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};
use zeroize::{Zeroize, Zeroizing};

use super::{issue, provider::SCOPES};

const MAX_TOKEN: usize = 16_384;
const MAX_FILE: usize = 128 * 1024;
// A development opt-in never authorizes the release to open the same slot.
#[cfg(feature = "esi-development-vault")]
const NAMESPACE: (&str, &str) = ("DevelopmentEsi", "Rufa development ESI vault v1");
#[cfg(not(feature = "esi-development-vault"))]
const NAMESPACE: (&str, &str) = ("Esi", "Rufa ESI vault v1");

pub(super) struct Vault {
    _exclusive: File,
    file: PathBuf,
    stage: PathBuf,
    binding: [u8; 32],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RememberedGrant {
    version: u8,
    pub character_id: u64,
    #[serde(deserialize_with = "secret")]
    pub refresh_token: Zeroizing<String>,
}

fn secret<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(deserializer).map(Zeroizing::new)
}

#[derive(Serialize)]
struct StoredGrant<'a> {
    version: u8,
    character_id: u64,
    refresh_token: &'a str,
}

impl Vault {
    pub(super) fn open(client: &str, redirect: &str, slot: &str) -> Result<Self, Issue> {
        let directory = local_app_data()?.join("Rufa").join(NAMESPACE.0);
        Self::open_directory(&directory, client, redirect, slot)
    }

    pub(super) fn open_directory(
        directory: &Path,
        client: &str,
        redirect: &str,
        slot: &str,
    ) -> Result<Self, Issue> {
        let mut digest = Sha256::new();
        for part in [NAMESPACE.1, client, redirect, slot]
            .into_iter()
            .chain(SCOPES)
        {
            digest.update(part.as_bytes());
            digest.update([0]);
        }
        let binding: [u8; 32] = digest.finalize().into();
        let slot = binding
            .iter()
            .map(|part| format!("{part:02x}"))
            .collect::<String>();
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

    pub(super) fn load(&self) -> Result<Option<RememberedGrant>, Issue> {
        let file = match File::open(&self.file) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(unavailable()),
        };
        let mut ciphertext = Zeroizing::new(Vec::new());
        file.take((MAX_FILE + 1) as u64)
            .read_to_end(&mut ciphertext)
            .map_err(|_| unavailable())?;
        let plaintext = crypt(&ciphertext, &self.binding, false)?;
        let record: RememberedGrant =
            serde_json::from_slice(&plaintext).map_err(|_| unavailable())?;
        if record.version != 1 || !valid(record.character_id, record.refresh_token.as_str()) {
            return Err(unavailable());
        }
        Ok(Some(record))
    }

    pub(super) fn write(&self, character_id: u64, refresh_token: &str) -> Result<(), Issue> {
        if !valid(character_id, refresh_token) {
            return Err(unavailable());
        }
        let plaintext = Zeroizing::new(
            serde_json::to_vec(&StoredGrant {
                version: 1,
                character_id,
                refresh_token,
            })
            .map_err(|_| unavailable())?,
        );
        let ciphertext = crypt(plaintext.as_slice(), &self.binding, true)?;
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
            let renamed = unsafe {
                MoveFileExW(
                    stage.as_ptr(),
                    file.as_ptr(),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            };
            (renamed != 0).then_some(()).ok_or_else(unavailable)
        })();
        if result.is_err() {
            let _ = remove_if_present(&self.stage);
        }
        result
    }

    pub(super) fn clear(&self) -> Result<bool, Issue> {
        remove_if_present(&self.stage)?;
        remove_if_present(&self.file)
    }
}

fn valid(character_id: u64, refresh_token: &str) -> bool {
    character_id > 0 && !refresh_token.is_empty() && refresh_token.len() <= MAX_TOKEN
}

fn unavailable() -> Issue {
    issue(
        "esi_vault_unavailable",
        "connection",
        "Rufa could not access this Windows user's remembered connection. Close any other Rufa process using this registration and slot. If the error persists, check access to your Windows local app data.",
        false,
    )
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
