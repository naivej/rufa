use super::*;
use crate::unix_files::{directory, open, verify};
use std::{
    ffi::CString,
    io::{Read, Seek},
    os::unix::io::AsRawFd,
};

pub(in crate::preview) fn verify_install_root(root: &Path) -> io::Result<()> {
    let dir = directory(root)?;
    for name in INSTALL_FILES {
        open(&dir, &root.join(name), libc::O_RDONLY)?;
    }
    verify(root, &dir)
}

fn lock_root(root: &Path, create: bool) -> io::Result<(File, File)> {
    let dir = directory(root)?;
    let path = root.join("rufa-backup.lock");
    let lock = open(
        &dir,
        &path,
        libc::O_RDWR | if create { libc::O_CREAT } else { 0 },
    )?;
    lock.try_lock()
        .map_err(|e| io::Error::other(format!("Backup root is busy: {e}")))?;
    verify(root, &dir)?;
    verify(&path, &lock)?;
    Ok((dir, lock))
}

impl HeldBackup {
    pub(super) fn open_validated(root: &Path, name: &str) -> io::Result<Self> {
        let (dir, _lock) = lock_root(root, false)?;
        let file = open(&dir, &root.join(name), libc::O_RDONLY)?;
        Ok(Self {
            _directory: dir,
            file,
            #[cfg(test)]
            path: root.join(name),
        })
    }

    // An open Unix descriptor pins the inode but cannot deny concurrent
    // modification. Hash and deserialize one bounded snapshot from that fd.
    pub(in crate::preview) fn snapshot(
        &mut self,
        limit: u64,
        expected_sha256: &str,
    ) -> io::Result<rusqlite::serialize::OwnedData> {
        use rusqlite::{ffi::sqlite3_malloc64, serialize::OwnedData};
        use sha2::{Digest, Sha256};
        use std::ptr::NonNull;

        let len = self.file.metadata()?.len();
        if len == 0 || len > limit || len > isize::MAX as u64 {
            return Err(invalid("Empty or oversized backup."));
        }
        self.file.rewind()?;
        // Fill SQLite's buffer directly. At the size limit a separate Vec
        // would retain a second 128 MiB copy. OwnedData frees on all errors.
        // SAFETY: the non-null allocation belongs to SQLite, has exactly
        // len writable bytes and is initialized before making a byte slice.
        // The slice is used only here, while the sole owner is still live.
        let (image, bytes) = unsafe {
            let ptr = NonNull::new(sqlite3_malloc64(len).cast::<u8>())
                .ok_or_else(|| io::Error::from(io::ErrorKind::OutOfMemory))?;
            let image = OwnedData::from_raw_nonnull(ptr, len as usize);
            ptr.as_ptr().write_bytes(0, len as usize);
            (
                image,
                std::slice::from_raw_parts_mut(ptr.as_ptr(), len as usize),
            )
        };
        self.file.read_exact(bytes)?;
        if self.file.read(&mut [0])? != 0 {
            return Err(invalid("The backup length changed during recovery."));
        }
        if format!("{:x}", Sha256::digest(&*bytes)) != expected_sha256 {
            return Err(invalid("The backup digest differs from its receipt."));
        }
        // SQLite's backup already includes all committed WAL pages.
        // sqlite3_deserialize requires a rollback-mode image. Change only
        // the authenticated, in-memory header, never the protected file.
        if bytes.get(18..20) == Some(&[2, 2]) {
            bytes[18..20].copy_from_slice(&[1, 1]);
        }
        Ok(image)
    }
}

fn unlink(dir: &File, path: &Path) -> io::Result<()> {
    let leaf = path
        .file_name()
        .ok_or_else(|| invalid("Missing backup name."))?;
    let name = CString::new(leaf.as_encoded_bytes())?;
    // SAFETY: only a validated leaf is resolved beneath the held directory.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn cleanup(root: &Path, dir: &File) -> io::Result<()> {
    verify(root, dir)?;
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let path = root.join(format!("rufa-stage.tmp{suffix}"));
        match open(dir, &path, libc::O_RDONLY) {
            Ok(file) => {
                verify(&path, &file)?;
                unlink(dir, &path)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

impl ManagedBackup {
    pub(in crate::preview) fn validate_root(root: &Path) -> io::Result<()> {
        directory(root).map(drop)
    }

    pub(super) fn create_validated(root: &Path, name: &OsStr) -> io::Result<Self> {
        let (dir, lock) = lock_root(root, true)?;
        cleanup(root, &dir)?;
        let path = root.join("rufa-stage.tmp");
        let file = open(&dir, &path, libc::O_RDWR | libc::O_CREAT | libc::O_EXCL)?;
        Ok(Self {
            directory: dir,
            _lock: lock,
            file: Some(file),
            path,
            final_path: root.join(name),
            published: false,
        })
    }

    fn check(&self, path: &Path) -> io::Result<&File> {
        let root = path
            .parent()
            .ok_or_else(|| invalid("Missing backup directory."))?;
        verify(root, &self.directory)?;
        verify(&root.join("rufa-backup.lock"), &self._lock)?;
        let file = self
            .file
            .as_ref()
            .ok_or_else(|| invalid("Missing backup file."))?;
        verify(path, file)?;
        Ok(file)
    }

    pub(super) fn publish_staged(&mut self) -> io::Result<()> {
        self.check(&self.path)?.sync_all()?;
        let fd = self.directory.as_raw_fd();
        let source = c"rufa-stage.tmp".as_ptr();
        let target = CString::new(self.final_path.file_name().unwrap().as_encoded_bytes())?;
        // SAFETY: both names are validated leaves in the held directory.
        // Fail closed on filesystems without atomic no-replace support.
        let status = unsafe {
            #[cfg(target_os = "linux")]
            {
                libc::renameat2(fd, source, fd, target.as_ptr(), libc::RENAME_NOREPLACE)
            }
            #[cfg(target_os = "macos")]
            {
                libc::renameatx_np(fd, source, fd, target.as_ptr(), libc::RENAME_EXCL)
            }
        };
        if status != 0 {
            return Err(io::Error::last_os_error());
        }
        self.published = true;
        self.check(&self.final_path)?;
        self.sync_directory()
    }

    pub(super) fn remove_published(&self) -> io::Result<()> {
        self.check(&self.final_path)?;
        unlink(&self.directory, &self.final_path)?;
        self.sync_directory()
    }

    fn sync_directory(&self) -> io::Result<()> {
        // SAFETY: fsync operates on the held directory descriptor.
        if unsafe { libc::fsync(self.directory.as_raw_fd()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for ManagedBackup {
    fn drop(&mut self) {
        if !self.published && self.check(&self.path).is_ok() {
            let _ = cleanup(self.path.parent().unwrap(), &self.directory);
        }
    }
}

#[cfg(test)]
pub(in crate::preview) fn provision_test_root(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}
