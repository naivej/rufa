//! The only file is an empty advisory lock. Grant contents stay in the
//! user's native password store, including when the store is unavailable.
use super::{Issue, NAMESPACE, Zeroizing, unavailable};
use crate::unix_files;
use std::{
    ffi::{CStr, OsStr},
    fs::{DirBuilder, File},
    io::ErrorKind,
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod native;

pub(super) fn directory() -> Result<PathBuf, Issue> {
    // A per-process HOME or XDG override must not split the lock on the
    // same user's Keychain or Secret Service item.
    let mut pwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    let mut buffer = vec![0u8; 65536];
    // SAFETY: all buffers are live through the call. On success pw_dir
    // points into buffer, and is copied to an owned path before return.
    let status = unsafe {
        libc::getpwuid_r(
            libc::geteuid(),
            pwd.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    if status != 0 || result.is_null() {
        return Err(unavailable());
    }
    let dir = unsafe { pwd.assume_init() }.pw_dir;
    if dir.is_null() {
        return Err(unavailable());
    }
    let home = Path::new(OsStr::from_bytes(unsafe { CStr::from_ptr(dir) }.to_bytes()));
    if !home.is_absolute() {
        return Err(unavailable());
    }
    let root = home.join(".rufa-esi");
    match DirBuilder::new().mode(0o700).create(&root) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(_) => return Err(unavailable()),
    }
    Ok(root)
}

pub(super) struct Store {
    lock: File,
    path: PathBuf,
    account: Account,
}

// This binding outlives individual acquisitions of the advisory lock.
#[derive(Clone, Default)]
pub(super) struct Selection(Arc<OnceLock<native::Identity>>);

struct Account {
    name: String,
    selected: Selection,
}

impl Account {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            selected: Selection::default(),
        }
    }

    // Bind on the first store operation, never during MCP configuration.
    // A different default must not receive a rotated grant or a deletion.
    fn bind(&self, current: native::Identity) -> Result<&native::Identity, Issue> {
        let selected = self.selected.0.get_or_init(|| current.clone());
        if selected != &current {
            return Err(unavailable());
        }
        Ok(selected)
    }
}

impl Store {
    pub(super) fn use_selection(&mut self, selection: &Selection) {
        self.account.selected = selection.clone();
    }

    pub(super) fn open(root: &Path, account: &str, _: [u8; 32]) -> Result<Self, Issue> {
        let dir = unix_files::directory(root).map_err(|_| unavailable())?;
        let path = root.join(format!("{account}.lock"));
        let lock = unix_files::open(&dir, &path, libc::O_RDWR | libc::O_CREAT)
            .map_err(|_| unavailable())?;
        lock.try_lock().map_err(|_| unavailable())?;
        unix_files::verify(&path, &lock).map_err(|_| unavailable())?;
        // Never unlink this file. A waiter could otherwise lock an orphaned
        // inode at the same time another process locks the new file.
        Ok(Self {
            lock,
            path,
            account: Account::new(account),
        })
    }

    fn account(&self) -> Result<&Account, Issue> {
        unix_files::verify(&self.path, &self.lock).map_err(|_| unavailable())?;
        Ok(&self.account)
    }

    pub(super) fn exists(&self) -> Result<bool, Issue> {
        self.read().map(|item| item.is_some())
    }

    pub(super) fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Issue> {
        native::read(self.account()?)
    }

    pub(super) fn write(&self, plaintext: &[u8]) -> Result<(), Issue> {
        native::write(self.account()?, plaintext)
    }

    pub(super) fn clear(&self, expected: Option<&[u8]>) -> Result<bool, Issue> {
        native::clear(self.account()?, expected)
    }
}
