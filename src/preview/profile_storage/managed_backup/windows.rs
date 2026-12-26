use super::*;
use std::os::windows::fs::OpenOptionsExt;
use std::{
    ffi::c_void,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    },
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
    for name in INSTALL_FILES {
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

fn security(file: &File) -> io::Result<(LocalDescriptor, PSID, *mut ACL)> {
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
    let descriptor = LocalDescriptor(descriptor);
    if owner.is_null() || acl.is_null() {
        return Err(invalid("Missing owner or DACL."));
    }
    Ok((descriptor, owner, acl))
}

pub(in crate::preview) fn private_file(path: &Path) -> io::Result<File> {
    let user_buffer = current_user()?;
    let user = unsafe { (*(user_buffer.as_ptr() as *const TOKEN_USER)).User.Sid };
    let file = open_validation(path, false)?;
    info(&file, false)?;
    check_acl(&file, user, false)?;
    Ok(file)
}

pub(in crate::preview) fn trusted_path(path: &Path, directory: bool, leaf: bool) -> io::Result<()> {
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    let file = fs::OpenOptions::new()
        .read(true)
        .access_mode(READ_CONTROL)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let (_descriptor, owner, acl) = security(&file)?;
    let user_buffer = current_user()?;
    // SAFETY: The token buffer and the security descriptor own the SIDs for
    // the duration of the comparisons. Do not accept a null DACL.
    let user = unsafe { (*(user_buffer.as_ptr() as *const TOKEN_USER)).User.Sid };
    let mut system = Vec::new();
    for sid in [
        "S-1-3-4", // OWNER RIGHTS applies to the verified owner.
        "S-1-5-18",
        "S-1-5-32-544",
        "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
    ] {
        let mut raw = ptr::null_mut();
        if unsafe { ConvertStringSidToSidW(wide(OsStr::new(sid))?.as_ptr(), &mut raw) } == 0 {
            return Err(io::Error::last_os_error());
        }
        system.push(LocalDescriptor(raw));
    }
    let trusted = |sid: PSID| unsafe {
        EqualSid(sid, user) != 0 || system.iter().any(|known| EqualSid(sid, known.0) != 0)
    };
    if !trusted(owner) {
        return Err(invalid("Untrusted Windows owner."));
    }
    // Protect the path against ACL changes and deletion of children. A
    // drive root may grant creation of unrelated siblings to ordinary users.
    // WRITE_DAC, WRITE_OWNER and GENERIC_ALL are never safe. Also
    // forbid DELETE_CHILD on ancestors, plus DELETE, GENERIC_WRITE and
    // add/append rights on the actual protected directory or file.
    let rights =
        0x100c_0000 | if directory { 0x40 } else { 0 } | if leaf { 0x4001_0006 } else { 0 };
    for i in 0..unsafe { (*acl).AceCount } {
        let mut raw = ptr::null_mut();
        if unsafe { GetAce(acl, i.into(), &mut raw) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let ace = unsafe { &*(raw as *const ACCESS_ALLOWED_ACE) };
        if ace.Header.AceFlags & 8 != 0 || ace.Header.AceType == 1 {
            continue;
        }
        if ace.Header.AceType != 0
            || (ace.Mask & rights != 0 && !trusted(ptr::addr_of!(ace.SidStart).cast_mut().cast()))
        {
            return Err(invalid(
                "An untrusted Windows principal can modify this path.",
            ));
        }
    }
    Ok(())
}

fn check_acl(file: &File, user: PSID, directory: bool) -> io::Result<()> {
    let (descriptor, owner, acl) = security(file)?;
    if unsafe { EqualSid(owner, user) } == 0 {
        return Err(invalid("Backup owner does not match the current user."));
    }
    let mut control = 0;
    let mut revision = 0;
    if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0 {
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

impl HeldBackup {
    pub(super) fn open_validated(root: &Path, name: &str) -> io::Result<Self> {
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
    pub(super) fn create_validated(private_root: &Path, file_name: &OsStr) -> io::Result<Self> {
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

    pub(super) fn remove_published(&self) -> io::Result<()> {
        fs::remove_file(&self.final_path)?;
        self.directory.sync_all()
    }
    pub(super) fn publish_staged(&mut self) -> io::Result<()> {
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

pub(in crate::preview) fn create_private_directory(path: &Path) -> io::Result<()> {
    use windows_sys::Win32::{
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            },
            SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::CreateDirectoryW,
    };
    let user_buffer = current_user()?;
    let user = unsafe { (*(user_buffer.as_ptr() as *const TOKEN_USER)).User.Sid };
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
    let sddl = wide(OsStr::new(&format!("O:{sid}D:P(A;OICI;FA;;;{sid})")))?;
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
    use windows_sys::Win32::Security::{
        SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_OWNER, TokenOwner,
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
    create_private_directory(path)
}
