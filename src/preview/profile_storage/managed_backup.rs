//! Protected backup file inside an already provisioned, private managed directory.
//!
//! This does not provision or authenticate the parent path. The caller must use
//! a managed root under its exclusive control, never an arbitrary profile path.
//! All backup operations in a root must use the held root lock. SQLite must
//! close its backup connection before publishing. Callers must still establish
//! the managed root's authority and control its ancestors.

use std::{
    ffi::OsStr,
    fs::File,
    io,
    path::{Path, PathBuf},
};

#[cfg(any(windows, test))]
use std::fs;

#[cfg(unix)]
#[path = "managed_backup/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "managed_backup/windows.rs"]
mod platform;

#[cfg(test)]
pub(in crate::preview) use platform::provision_test_root;
#[cfg(windows)]
pub(in crate::preview) const LIBRARY: &str = "rufa.dll";
#[cfg(target_os = "macos")]
pub(in crate::preview) const LIBRARY: &str = "librufa.dylib";
#[cfg(target_os = "linux")]
pub(in crate::preview) const LIBRARY: &str = "librufa.so";
pub(in crate::preview) const VERIFIER: &str = if cfg!(windows) { "rufa.exe" } else { "rufa" };
const INSTALL_FILES: [&str; 4] = [LIBRARY, VERIFIER, "registration.json", "launcher.py"];

pub(in crate::preview) use platform::verify_install_root;
#[cfg(windows)]
pub(in crate::preview) use platform::{create_private_directory, private_file, trusted_path};

fn validate_name(root: &Path, name: &str) -> io::Result<()> {
    let stem = name
        .strip_prefix("rufa-")
        .and_then(|s| s.strip_suffix(".db"));
    if root.is_absolute()
        && name.len() <= 128
        && stem.is_some_and(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    {
        Ok(())
    } else {
        Err(invalid(
            "Backup requires an absolute managed directory and a rufa-<id>.db file name.",
        ))
    }
}

pub(in crate::preview) struct ManagedBackup {
    directory: File,
    _lock: File,
    file: Option<File>,
    path: PathBuf,
    final_path: PathBuf,
    published: bool,
}

/// A validated private backup, opened once for attested recovery.
pub(in crate::preview) struct HeldBackup {
    _directory: File,
    file: File,
    #[cfg(any(windows, test))]
    path: PathBuf,
}

impl HeldBackup {
    pub(in crate::preview) fn open(root: &Path, name: &str) -> io::Result<Self> {
        validate_name(root, name)?;
        Self::open_validated(root, name)
    }

    #[cfg(any(windows, test))]
    pub(in crate::preview) fn path(&self) -> &Path {
        &self.path
    }
    #[cfg(any(windows, test))]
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

impl ManagedBackup {
    pub(in crate::preview) fn create(private_root: &Path, file_name: &OsStr) -> io::Result<Self> {
        validate_name(private_root, file_name.to_str().unwrap_or(""))?;
        Self::create_validated(private_root, file_name)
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
        self.remove_published()
    }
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
        #[cfg(windows)]
        assert!(fs::write(path.join("rufa-backup.db"), b"changed").is_err());
        #[cfg(windows)]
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
        #[cfg(windows)]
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
            let path = root.join(format!("rufa-stage.tmp{suffix}"));
            fs::write(&path, b"abandoned").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            }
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

    #[cfg(unix)]
    #[test]
    fn private_open_is_bound_to_the_held_parent_even_after_replacement() {
        use crate::unix_files;
        let root = std::env::temp_dir().join(format!("rufa-parent-{}", uuid::Uuid::new_v4()));
        let moved = root.with_extension("moved");
        provision_test_root(&root).unwrap();
        let dir = unix_files::directory(&root).unwrap();
        fs::rename(&root, &moved).unwrap();
        provision_test_root(&root).unwrap();
        let path = root.join("rufa-stage.tmp");
        let opened = unix_files::open(&dir, &path, libc::O_RDWR | libc::O_CREAT | libc::O_EXCL);
        assert!(opened.is_err());
        assert!(!path.exists());
        assert!(!moved.join("rufa-stage.tmp").exists());
        fs::remove_dir(&root).unwrap();
        fs::remove_dir(&moved).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn recovery_authenticates_the_original_wal_bytes_before_opening_a_private_image() {
        use rusqlite::Connection;
        let root = std::env::temp_dir().join(format!("rufa-image-{}", uuid::Uuid::new_v4()));
        provision_test_root(&root).unwrap();
        let stage = ManagedBackup::create(&root, OsStr::new("rufa-source.db")).unwrap();
        let db = Connection::open(stage.path()).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE saved(value); INSERT INTO saved VALUES(7);",
        )
        .unwrap();
        db.close().unwrap();
        stage.publish().unwrap();
        let mut source = HeldBackup::open(&root, "rufa-source.db").unwrap();
        let original = fs::read(source.path()).unwrap();
        assert_eq!(&original[18..20], &[2, 2]);
        let size = original.len() as u64;
        let digest = source.sha256(size).unwrap();
        let image = source.snapshot(size, &digest).unwrap();
        assert_eq!(fs::read(source.path()).unwrap(), original);
        // A change after validation must affect neither the recovered data
        // nor the connection's read-only protection.
        fs::write(source.path(), vec![0; size as usize]).unwrap();
        assert!(source.snapshot(size, &digest).is_err());
        let mut reader = Connection::open_in_memory().unwrap();
        reader.deserialize("main", image, true).unwrap();
        assert_eq!(
            reader
                .query_row("SELECT value FROM saved", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            7
        );
        assert!(reader.execute("DELETE FROM saved", []).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn private_backup_rejects_aliases_and_never_removes_a_replacement() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = std::env::temp_dir().join(format!("rufa-swap-{}", uuid::Uuid::new_v4()));
        provision_test_root(&root).unwrap();
        let stage = root.join("rufa-stage.tmp");
        let saved = root.join("rufa-copy.db");
        let other = root.join("other");
        let create = || ManagedBackup::create(&root, OsStr::new("rufa-copy.db"));
        let make_private = |path: &Path| {
            fs::write(path, b"preserve").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        };
        make_private(&other);
        for name in ["rufa-backup.lock", "rufa-stage.tmp", "rufa-stage.tmp-wal"] {
            let alias = root.join(name);
            symlink(&other, &alias).unwrap();
            assert!(create().is_err());
            fs::remove_file(&alias).unwrap();
            fs::hard_link(&other, &alias).unwrap();
            assert!(create().is_err());
            fs::remove_file(&alias).unwrap();
        }
        assert_eq!(fs::read(&other).unwrap(), b"preserve");
        let backup = create().unwrap();
        fs::rename(&stage, &other).unwrap();
        make_private(&stage);
        assert!(backup.publish().is_err());
        assert_eq!(fs::read(&stage).unwrap(), b"preserve");
        fs::remove_file(&stage).unwrap();
        let backup = create().unwrap().publish_for_commit().unwrap();
        assert_eq!(
            fs::metadata(&saved).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::rename(&saved, &other).unwrap();
        make_private(&saved);
        assert!(backup.remove_after_rollback().is_err());
        assert_eq!(fs::read(&saved).unwrap(), b"preserve");
        let mut held = HeldBackup::open(&root, "rufa-copy.db").unwrap();
        fs::rename(&saved, &other).unwrap();
        make_private(&saved);
        fs::write(&saved, b"changed").unwrap();
        let digest = held.sha256(8).unwrap();
        let image = held.snapshot(8, &digest).unwrap();
        assert_eq!(&*rusqlite::serialize::Data::Owned(image), b"preserve");
        assert!(held.snapshot(7, &digest).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(windows)]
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

    #[cfg(windows)]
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
