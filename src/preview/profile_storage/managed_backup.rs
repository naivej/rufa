//! Windows backup file inside an already provisioned, private managed directory.
//!
//! This does not provision or authenticate the parent path. The caller must use
//! a managed root under its exclusive control, never an arbitrary profile path.
//! All backup operations in a root must use the held root lock. SQLite must
//! close its backup connection before publishing. Callers must still establish
//! the managed root's authority and control its ancestors.

use std::{
    ffi::{OsStr, c_void},
    fs::{self, File},
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree},
    Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
    Security::{
        ACCESS_ALLOWED_ACE, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
        GetSecurityDescriptorControl, GetTokenInformation, OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateFileW, FILE_ALL_ACCESS,
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
        GetFileInformationByHandle, GetVolumeInformationByHandleW, MOVEFILE_WRITE_THROUGH,
        MoveFileExW, OPEN_ALWAYS, OPEN_EXISTING, READ_CONTROL,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

pub(in crate::preview) struct ManagedBackup {
    directory: File,
    _lock: File,
    file: Option<File>,
    path: PathBuf,
    final_path: PathBuf,
    published: bool,
}

/// A validated private backup, held against replacement or modification.
pub(in crate::preview) struct HeldBackup {
    _directory: File,
    file: File,
    path: PathBuf,
}

impl HeldBackup {
    pub(in crate::preview) fn open(root: &Path, name: &str) -> io::Result<Self> {
        let stem = name
            .strip_prefix("rufa-")
            .and_then(|s| s.strip_suffix(".db"));
        if !root.is_absolute()
            || name.len() > 128
            || !stem.is_some_and(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            || !matches!(
                Path::new(name).components().collect::<Vec<_>>().as_slice(),
                [Component::Normal(_)]
            )
        {
            return Err(invalid("Invalid managed backup identity."));
        }
        let user_buffer = current_user()?;
        let user = unsafe { (*(user_buffer.as_ptr() as *const TOKEN_USER)).User.Sid };
        let directory = open(
            root,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        )?;
        let dir_info = info(&directory, true)?;
        check_ntfs(&directory)?;
        check_acl(&directory, user, true)?;
        let lock = open(
            &root.join("rufa-backup.lock"),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
        )?;
        let lock_info = info(&lock, false)?;
        if lock_info.dwVolumeSerialNumber != dir_info.dwVolumeSerialNumber {
            return Err(invalid("Backup lock changed volumes."));
        }
        check_acl(&lock, user, false)?;
        lock.try_lock()
            .map_err(|e| io::Error::other(format!("Backup root is busy: {e}")))?;
        let path = root.join(name);
        let file = open_validation(&path, false)?;
        let file_info = info(&file, false)?;
        if file_info.dwVolumeSerialNumber != dir_info.dwVolumeSerialNumber {
            return Err(invalid("Backup changed volumes."));
        }
        check_acl(&file, user, false)?;
        // The file handle denies write and delete sharing, so it remains pinned
        // after releasing the root lock for the recovery's own pre-write backup.
        drop(lock);
        Ok(Self {
            _directory: directory,
            file,
            path,
        })
    }
    pub(in crate::preview) fn path(&self) -> &Path {
        &self.path
    }
    pub(in crate::preview) fn sha256(&mut self, limit: u64) -> io::Result<String> {
        backup_sha256(&mut self.file, limit)
    }
}

fn backup_sha256(file: &mut File, limit: u64) -> io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, SeekFrom};

    if file.metadata()?.len() > limit {
        return Err(invalid("Backup exceeds the size limit."));
    }
    file.seek(SeekFrom::Start(0))?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65_536];
    let mut total = 0u64;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > limit {
            return Err(invalid("Backup exceeds the size limit."));
        }
        hash.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut result: Vec<u16> = value.encode_wide().collect();
    if result.contains(&0) {
        return Err(invalid("Path contains a NUL character."));
    }
    result.push(0);
    Ok(result)
}

fn open(path: &Path, disposition: u32, flags: u32) -> io::Result<File> {
    let path = wide(path.as_os_str())?;
    // SAFETY: the UTF-16 path is NUL terminated, and the returned handle is
    // either invalid or transferred exactly once to File. No delete sharing
    // is granted, so these opened objects cannot be replaced while held.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            disposition,
            flags,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn open_validation(path: &Path, directory: bool) -> io::Result<File> {
    let path = wide(path.as_os_str())?;
    let flags = FILE_FLAG_OPEN_REPARSE_POINT
        | if directory {
            FILE_FLAG_BACKUP_SEMANTICS
        } else {
            0
        };
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | READ_CONTROL,
            FILE_SHARE_READ,
            ptr::null(),
            OPEN_EXISTING,
            flags,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}

pub(in crate::preview) fn verify_install_root(root: &Path) -> io::Result<()> {
    if !root.is_absolute() {
        return Err(invalid("Installation root must be absolute."));
    }
    let user_buffer = current_user()?;
    let user = unsafe { (*(user_buffer.as_ptr() as *const TOKEN_USER)).User.Sid };
    let directory = open_validation(root, true)?;
    let root_info = info(&directory, true)?;
    check_ntfs(&directory)?;
    check_acl(&directory, user, true)?;
    for name in ["rufa.dll", "rufa.exe", "registration.json", "launcher.py"] {
        let file = open_validation(&root.join(name), false)?;
        let file_info = info(&file, false)?;
        if file_info.dwVolumeSerialNumber != root_info.dwVolumeSerialNumber {
            return Err(invalid("Installation file changed volumes."));
        }
        check_acl(&file, user, false)?;
    }
    Ok(())
}

struct LocalDescriptor(PSECURITY_DESCRIPTOR);
impl Drop for LocalDescriptor {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

// The vector keeps the TOKEN_USER and its SID alive during all comparisons.
fn current_user() -> io::Result<Vec<usize>> {
    let mut token = ptr::null_mut();
    // SAFETY: output pointers are valid and GetCurrentProcess is a pseudo-handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { File::from_raw_handle(token) };
    let mut needed = 0;
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            ptr::null_mut(),
            0,
            &mut needed,
        );
    }
    if needed == 0 || needed > 64 * 1024 {
        return Err(invalid("Cannot identify the current user."));
    }
    let mut buffer = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(buffer)
}

fn info(file: &File, directory: bool) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut result = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut result) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let attrs = result.dwFileAttributes;
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (attrs & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
    {
        return Err(invalid(
            "Backup object has an unexpected type or is a reparse point.",
        ));
    }
    if !directory && result.nNumberOfLinks != 1 {
        return Err(invalid("Backup file has more than one link."));
    }
    Ok(result)
}

fn check_ntfs(file: &File) -> io::Result<()> {
    let mut name = [0u16; 32];
    if unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    if name[..len] != [b'N' as u16, b'T' as u16, b'F' as u16, b'S' as u16] {
        return Err(invalid("Backup requires NTFS."));
    }
    Ok(())
}

fn check_acl(file: &File, user: PSID, directory: bool) -> io::Result<()> {
    let mut owner: PSID = ptr::null_mut();
    let mut acl: *mut ACL = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let code = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    let _descriptor = LocalDescriptor(descriptor);
    if owner.is_null() || acl.is_null() || unsafe { EqualSid(owner, user) } == 0 {
        return Err(invalid(
            "Backup owner or DACL does not match the current user.",
        ));
    }
    let mut control = 0;
    let mut revision = 0;
    if unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if directory && control & SE_DACL_PROTECTED == 0 {
        return Err(invalid("Backup directory DACL must be protected."));
    }
    if unsafe { (*acl).AceCount } != 1 {
        return Err(invalid("Backup DACL must contain exactly one ACE."));
    }
    let mut raw: *mut c_void = ptr::null_mut();
    if unsafe { GetAce(acl, 0, &mut raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let ace = unsafe { &*(raw as *const ACCESS_ALLOWED_ACE) };
    // Accept only one full-access current-user ACE with the expected inheritance.
    let flags = if directory { 0x03 } else { 0x10 };
    let ace_sid = (&ace.SidStart as *const u32).cast_mut().cast();
    if ace.Header.AceType != 0
        || ace.Header.AceFlags != flags
        || ace.Mask != FILE_ALL_ACCESS
        || unsafe { EqualSid(ace_sid, user) } == 0
    {
        return Err(invalid("Backup DACL is not the required owner-only rule."));
    }
    Ok(())
}

impl ManagedBackup {
    /// Validate a pre-provisioned private NTFS root without creating a backup.
    pub(in crate::preview) fn validate_root(private_root: &Path) -> io::Result<()> {
        if !private_root.is_absolute() {
            return Err(invalid("Backup root must be absolute."));
        }
        let user_buffer = current_user()?;
        let user = unsafe { (*(user_buffer.as_ptr() as *const TOKEN_USER)).User.Sid };
        let directory = open(
            private_root,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        )?;
        info(&directory, true)?;
        check_ntfs(&directory)?;
        check_acl(&directory, user, true)
    }
    pub(in crate::preview) fn create(private_root: &Path, file_name: &OsStr) -> io::Result<Self> {
        let name = file_name.to_str().unwrap_or("");
        let stem = name
            .strip_prefix("rufa-")
            .and_then(|s| s.strip_suffix(".db"));
        if !private_root.is_absolute()
            || name.len() > 128
            || !stem.is_some_and(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            || !matches!(
                Path::new(file_name)
                    .components()
                    .collect::<Vec<_>>()
                    .as_slice(),
                [Component::Normal(_)]
            )
        {
            return Err(invalid(
                "Backup requires an absolute managed directory and a rufa-<id>.db file name.",
            ));
        }
        let user_buffer = current_user()?;
        let user = unsafe { (*(user_buffer.as_ptr() as *const TOKEN_USER)).User.Sid };
        let directory = open(
            private_root,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        )?;
        let dir_info = info(&directory, true)?;
        check_ntfs(&directory)?;
        check_acl(&directory, user, true)?;
        let lock = open(
            &private_root.join("rufa-backup.lock"),
            OPEN_ALWAYS,
            FILE_FLAG_OPEN_REPARSE_POINT,
        )?;
        let lock_info = info(&lock, false)?;
        if lock_info.dwVolumeSerialNumber != dir_info.dwVolumeSerialNumber {
            return Err(invalid("Backup lock changed volumes."));
        }
        check_acl(&lock, user, false)?;
        lock.try_lock()
            .map_err(|e| io::Error::other(format!("Backup root is busy: {e}")))?;
        let path = private_root.join("rufa-stage.tmp");
        remove_staging(private_root, &dir_info, user)?;
        let file = open(&path, CREATE_NEW, FILE_FLAG_OPEN_REPARSE_POINT)?;
        let file_info = info(&file, false)?;
        if file_info.dwVolumeSerialNumber != dir_info.dwVolumeSerialNumber {
            return Err(invalid("Backup file changed volumes."));
        }
        check_acl(&file, user, false)?;
        Ok(Self {
            directory,
            _lock: lock,
            file: Some(file),
            path,
            final_path: private_root.join(file_name),
            published: false,
        })
    }

    pub(in crate::preview) fn path(&self) -> &Path {
        &self.path
    }

    pub(in crate::preview) fn sha256(&mut self, limit: u64) -> io::Result<String> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| invalid("Backup staging file is unavailable."))?;
        backup_sha256(file, limit)
    }

    pub(in crate::preview) fn publish(mut self) -> io::Result<()> {
        self.publish_staged()
    }

    pub(super) fn publish_for_commit(mut self) -> io::Result<Self> {
        if let Err(error) = self.publish_staged() {
            if self.published {
                self.remove_after_rollback()?;
            }
            return Err(error);
        }
        Ok(self)
    }

    /// Remove this transaction's newly published file only after a known rollback.
    pub(super) fn remove_after_rollback(self) -> io::Result<()> {
        if !self.published {
            return Err(invalid("Backup has not been published."));
        }
        fs::remove_file(&self.final_path)?;
        self.directory.sync_all()
    }

    fn publish_staged(&mut self) -> io::Result<()> {
        self.file
            .as_ref()
            .ok_or_else(|| invalid("Backup staging file is unavailable."))?
            .sync_all()?;
        // No other backup operation can use this root while its lock is held.
        // Close the staging handle so Windows can rename it; the directory is
        // private and the managed caller controls its ancestors.
        drop(self.file.take());
        let source = wide(self.path.as_os_str())?;
        let destination = wide(self.final_path.as_os_str())?;
        // MOVEFILE_REPLACE_EXISTING is deliberately absent. The final name is
        // published atomically on the already verified same NTFS volume.
        if unsafe {
            MoveFileExW(
                source.as_ptr(),
                destination.as_ptr(),
                MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        self.published = true;
        self.directory.sync_all()
    }
}

fn remove_staging(
    root: &Path,
    directory: &BY_HANDLE_FILE_INFORMATION,
    user: PSID,
) -> io::Result<()> {
    for name in [
        "rufa-stage.tmp",
        "rufa-stage.tmp-journal",
        "rufa-stage.tmp-wal",
        "rufa-stage.tmp-shm",
    ] {
        let path = root.join(name);
        let file = match open(&path, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let found = info(&file, false)?;
        if found.dwVolumeSerialNumber != directory.dwVolumeSerialNumber {
            return Err(invalid("Staging file changed volumes."));
        }
        check_acl(&file, user, false)?;
        drop(file);
        fs::remove_file(path)?;
    }
    Ok(())
}

impl Drop for ManagedBackup {
    fn drop(&mut self) {
        if !self.published {
            drop(self.file.take());
            // If cleanup fails, the next lock owner validates and reclaims the
            // fixed staging names before it starts a new backup.
            if let (Ok(dir), Ok(user_buffer)) = (info(&self.directory, true), current_user()) {
                let user = unsafe { (*(user_buffer.as_ptr() as *const TOKEN_USER)).User.Sid };
                let _ = remove_staging(self.path.parent().unwrap_or(Path::new("")), &dir, user);
            }
        }
    }
}

#[cfg(test)]
fn create_private_directory(path: &Path) -> io::Result<()> {
    use windows_sys::Win32::{
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            },
            SECURITY_ATTRIBUTES, SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_OWNER,
            TokenOwner,
        },
        Storage::FileSystem::CreateDirectoryW,
    };
    let user_buffer = current_user()?;
    let user = unsafe { (*(user_buffer.as_ptr() as *const TOKEN_USER)).User.Sid };
    // Elevated Windows runners can assign new files to Administrators. Exercise
    // the same owner-only directory, lock and staging files as a desktop user.
    // Only the test process changes its default owner, never the backup checks.
    let mut token = ptr::null_mut();
    // SAFETY: the handle belongs to this process and user_buffer keeps the SID alive.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_DEFAULT, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { File::from_raw_handle(token) };
    let owner = TOKEN_OWNER { Owner: user };
    if unsafe {
        SetTokenInformation(
            token.as_raw_handle(),
            TokenOwner,
            ptr::from_ref(&owner).cast(),
            size_of::<TOKEN_OWNER>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut sid_string = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(user, &mut sid_string) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let sid_owner = LocalDescriptor(sid_string.cast());
    let mut len = 0;
    unsafe {
        while *sid_string.add(len) != 0 {
            len += 1;
        }
    }
    let sid = String::from_utf16(unsafe { std::slice::from_raw_parts(sid_string, len) })
        .map_err(|_| invalid("Invalid current user SID."))?;
    drop(sid_owner);
    let sddl = wide(OsStr::new(&format!("D:P(A;OICI;FA;;;{sid})")))?;
    let mut descriptor = ptr::null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let _descriptor = LocalDescriptor(descriptor);
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let path = wide(path.as_os_str())?;
    if unsafe { CreateDirectoryW(path.as_ptr(), &attributes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
pub(in crate::preview) fn provision_test_root(path: &Path) -> io::Result<()> {
    create_private_directory(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn backup_requires_private_root_and_flushes_verified_handles() {
        let path = std::env::temp_dir().join(format!(
            "rufa-private-backup-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        provision_test_root(&path).unwrap();
        let backup = ManagedBackup::create(&path, OsStr::new("rufa-backup.db")).unwrap();
        {
            let db = rusqlite::Connection::open(backup.path()).unwrap();
            db.execute("CREATE TABLE saved(value TEXT)", []).unwrap();
            db.execute("INSERT INTO saved VALUES ('durable')", [])
                .unwrap();
        }
        assert!(!path.join("rufa-backup.db").exists());
        assert!(ManagedBackup::create(&path, OsStr::new("rufa-other.db")).is_err());
        backup.publish().unwrap();
        assert!(path.join("rufa-backup.db").exists());
        assert!(!path.join("rufa-stage.tmp").exists());
        let mut held = HeldBackup::open(&path, "rufa-backup.db").unwrap();
        assert_eq!(held.sha256(1024 * 1024).unwrap().len(), 64);
        assert!(held.sha256(1).is_err());
        assert!(HeldBackup::open(&path, "../rufa-backup.db").is_err());
        assert!(HeldBackup::open(&path, "rufa-backup.db:stream").is_err());
        assert!(fs::write(path.join("rufa-backup.db"), b"changed").is_err());
        assert!(fs::remove_file(path.join("rufa-backup.db")).is_err());
        drop(held);
        let collision = ManagedBackup::create(&path, OsStr::new("rufa-backup.db")).unwrap();
        assert!(collision.publish().is_err());
        assert!(!path.join("rufa-stage.tmp").exists());
        let saved = rusqlite::Connection::open(path.join("rufa-backup.db")).unwrap();
        assert_eq!(
            saved
                .query_row("SELECT value FROM saved", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "durable"
        );
        drop(saved);
        assert!(ManagedBackup::create(&path, OsStr::new("../escape.db")).is_err());
        assert!(ManagedBackup::create(&path, OsStr::new("rufa-backup.db:stream")).is_err());
        assert!(
            ManagedBackup::create(&std::env::temp_dir(), OsStr::new("rufa-not-created.db"))
                .is_err()
        );
        fs::remove_file(path.join("rufa-backup.db")).unwrap();
        fs::remove_file(path.join("rufa-backup.lock")).unwrap();
        fs::remove_dir(path).unwrap();
    }

    #[test]
    fn abandoned_staging_is_reclaimed_under_the_root_lock() {
        let root = std::env::temp_dir().join(format!(
            "rufa-stage-recovery-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        provision_test_root(&root).unwrap();
        for suffix in ["", "-journal", "-wal", "-shm"] {
            fs::write(root.join(format!("rufa-stage.tmp{suffix}")), b"abandoned").unwrap();
        }
        let backup = ManagedBackup::create(&root, OsStr::new("rufa-recovery.db")).unwrap();
        assert_eq!(fs::metadata(backup.path()).unwrap().len(), 0);
        for suffix in ["-journal", "-wal", "-shm"] {
            assert!(!root.join(format!("rufa-stage.tmp{suffix}")).exists());
        }
        drop(backup);
        assert!(!root.join("rufa-stage.tmp").exists());
        fs::remove_file(root.join("rufa-backup.lock")).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    #[ignore = "requires permission to change a disposable Windows DACL"]
    fn rejects_an_extra_directory_access_rule_before_creating_a_file() {
        let path = std::env::temp_dir().join(format!(
            "rufa-backup-acl-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        provision_test_root(&path).unwrap();
        let status = std::process::Command::new("icacls.exe")
            .arg(&path)
            .arg("/grant")
            .arg("*S-1-1-0:(R)")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        assert!(ManagedBackup::create(&path, OsStr::new("rufa-test.db")).is_err());
        assert!(!path.join("rufa-test.db").exists());
        fs::remove_dir(path).unwrap();
    }

    #[test]
    #[ignore = "requires permission to create a disposable Windows junction"]
    fn rejects_a_reparse_point_for_the_managed_root() {
        let root = std::env::temp_dir().join(format!(
            "rufa-backup-reparse-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let target = root.join("target");
        let link = root.join("link");
        provision_test_root(&target).unwrap();
        // A junction is a reparse point and does not require symlink privilege.
        let status = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", "New-Item -ItemType Junction -Path $env:RUFA_TEST_LINK -Target $env:RUFA_TEST_TARGET | Out-Null"])
            .env("RUFA_TEST_LINK", &link)
            .env("RUFA_TEST_TARGET", &target)
            .status().unwrap();
        assert!(status.success());
        assert!(ManagedBackup::create(&link, OsStr::new("rufa-test.db")).is_err());
        assert!(!target.join("rufa-test.db").exists());
        fs::remove_dir(&link).unwrap();
        fs::remove_dir(&target).unwrap();
        fs::remove_dir(&root).unwrap();
    }
}
