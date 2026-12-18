//! Private, caller-provisioned roots on local filesystems. The operator
//! controls their ancestors. Never use these open helpers on saveddata.db.
use std::{
    ffi::{CString, OsStr},
    fs::{self, File, Metadata},
    io,
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawFd, FromRawFd},
    },
    path::Path,
};

fn denied(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

pub(super) fn owner(data: &Metadata) -> bool {
    // SAFETY: geteuid has no preconditions.
    data.uid() == unsafe { libc::geteuid() }
}

fn private(data: &Metadata, directory: bool) -> io::Result<()> {
    if !owner(data)
        || data.mode() & 0o077 != 0
        || if directory {
            !data.is_dir()
        } else {
            !data.is_file() || data.nlink() != 1
        }
    {
        return Err(denied(
            "Use a private directory (0700) and single-link files (0600) owned by the current user.",
        ));
    }
    Ok(())
}

pub(super) fn verify(path: &Path, file: &File) -> io::Result<()> {
    let held = file.metadata()?;
    private(&held, held.is_dir())?;
    let named = fs::symlink_metadata(path)?;
    if (named.dev(), named.ino()) != (held.dev(), held.ino()) {
        return Err(denied("The managed path changed during use."));
    }
    #[cfg(target_os = "macos")]
    check_acl(file)?;
    Ok(())
}

pub(super) fn directory(path: &Path) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(denied("Use an absolute private directory."));
    }
    private(&fs::symlink_metadata(path)?, true)?;
    let dir = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(path)?;
    verify(path, &dir)?;
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the descriptor stays open and a successful call fills info.
    if unsafe { libc::fstatfs(dir.as_raw_fd(), info.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let info = unsafe { info.assume_init() };
    #[cfg(target_os = "macos")]
    let local = info.f_flags & libc::MNT_LOCAL as u32 != 0;
    #[cfg(target_os = "linux")]
    let local = matches!(
        info.f_type,
        libc::EXT4_SUPER_MAGIC
            | libc::XFS_SUPER_MAGIC
            | libc::BTRFS_SUPER_MAGIC
            | libc::TMPFS_MAGIC
            | libc::OVERLAYFS_SUPER_MAGIC
            | libc::F2FS_SUPER_MAGIC
            | 0x2fc12fc1 /* ZFS */
    );
    if !local {
        return Err(denied(
            "Use a supported local filesystem for managed files.",
        ));
    }
    Ok(dir)
}

// Resolve exactly one leaf beneath the pinned directory. Committed settings
// share this containment rule but need no write access or private root.
pub(super) fn child(directory: &File, name: &OsStr, flags: libc::c_int) -> io::Result<File> {
    let name = name.as_encoded_bytes();
    if name.is_empty() || name.contains(&b'/') || matches!(name, b"." | b"..") {
        return Err(denied("Expected a single filename."));
    }
    let leaf = CString::new(name)?;
    let dir = directory.as_raw_fd();
    if flags & libc::O_DIRECTORY == 0 {
        // Reject aliases before opening. Even closing a hard link to the
        // profile database can release SQLite's process-wide POSIX locks.
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: dir and leaf are live. A successful fstatat fills stat.
        if unsafe {
            libc::fstatat(
                dir,
                leaf.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } == 0
        {
            let data = unsafe { stat.assume_init() };
            if data.st_mode & libc::S_IFMT != libc::S_IFREG || data.st_nlink != 1 {
                return Err(io::Error::from_raw_os_error(libc::ELOOP));
            }
        } else {
            let error = io::Error::last_os_error();
            if flags & libc::O_CREAT == 0 || error.kind() != io::ErrorKind::NotFound {
                return Err(error);
            }
        }
    }
    let flags = flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    // SAFETY: both inputs remain valid. Success transfers one owned fd.
    let fd = unsafe { libc::openat(dir, leaf.as_ptr(), flags, 0o600 as libc::c_uint) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub(super) fn open(directory: &File, path: &Path, flags: libc::c_int) -> io::Result<File> {
    let parent = path
        .parent()
        .ok_or_else(|| denied("Missing managed directory."))?;
    let name = path
        .file_name()
        .ok_or_else(|| denied("Missing managed filename."))?;
    verify(parent, directory)?;
    match fs::symlink_metadata(path) {
        Ok(data) => private(&data, false)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let file = child(directory, name, flags)?;
    verify(parent, directory)?;
    verify(path, &file)?;
    if file.metadata()?.dev() != directory.metadata()?.dev() {
        return Err(denied("Managed file changed volumes."));
    }
    Ok(file)
}

// BSD mode bits alone do not restrict the macOS extended ACL.
#[cfg(target_os = "macos")]
fn check_acl(file: &File) -> io::Result<()> {
    use std::ffi::c_void;
    unsafe extern "C" {
        fn acl_get_fd(fd: libc::c_int) -> *mut c_void;
        fn acl_free(acl: *mut c_void) -> libc::c_int;
    }
    // SAFETY: the descriptor stays open. Each returned ACL is freed once.
    let acl = unsafe { acl_get_fd(file.as_raw_fd()) };
    if acl.is_null() {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(libc::ENOENT) {
            Ok(())
        } else {
            Err(error)
        };
    }
    unsafe {
        acl_free(acl);
    }
    Err(denied("Use a private path without an extended ACL."))
}
