//! Files owned by setup, outside the player database.
use super::{Context, ManagedBackup, Result, error, live_client};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

pub(super) fn present(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

fn unsafe_path(path: &Path) -> super::Error {
    error(
        "unsafe_path",
        format!(
            "Use a trusted local path without aliases or untrusted writers: {}",
            path.display()
        ),
    )
}
pub(super) fn is_link(data: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        data.file_attributes() & 0x400 != 0
    }
    #[cfg(unix)]
    {
        data.is_symlink()
    }
}

pub(super) fn check_path(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path.to_str().is_none()
        || path.components().any(|p| matches!(p, Component::ParentDir))
    {
        return Err(unsafe_path(path));
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        let Some(Component::Prefix(p)) = path.components().next() else {
            return Err(unsafe_path(path));
        };
        let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = p.kind() else {
            return Err(unsafe_path(path));
        };
        let root = [drive as u16, 58, 92, 0];
        // SAFETY: root is a terminated drive specifier.
        let local = matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6);
        let alias = path.components().any(|part| match part {
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                name.contains(':') || name.ends_with([' ', '.'])
            }
            _ => false,
        });
        if !local || alias {
            return Err(unsafe_path(path));
        }
    }
    for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let data = match fs::symlink_metadata(part) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
        };
        if is_link(&data) || (!data.is_dir() && part != path) {
            return Err(unsafe_path(part));
        }
        #[cfg(windows)]
        super::super::profile_storage::managed_backup::trusted_path(
            part,
            data.is_dir(),
            part == path,
        )
        .map_err(|e| error("unsafe_path", format!("{}: {e}", part.display())))?;
        #[cfg(unix)]
        if data.uid() != 0 && !crate::unix_files::owner(&data)
            || data.mode() & 0o022 != 0 && !(data.is_dir() && data.mode() & 0o1000 != 0)
        {
            return Err(unsafe_path(part));
        }
    }
    Ok(())
}

pub(super) fn single_link(file: &File) -> Result<()> {
    #[cfg(windows)]
    let count = {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: The file remains open, and info is writable.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        info.nNumberOfLinks
    };
    #[cfg(unix)]
    let count = file.metadata()?.nlink();
    if count != 1 {
        return Err(error(
            "unsafe_path",
            "Use a regular file with a single link.",
        ));
    }
    Ok(())
}

pub(super) fn regular(path: &Path) -> Result<()> {
    let data = fs::symlink_metadata(path)?;
    if !data.is_file() || is_link(&data) {
        return Err(unsafe_path(path));
    }
    #[cfg(unix)]
    if data.nlink() != 1 {
        return Err(unsafe_path(path));
    }
    #[cfg(windows)]
    drop(live_client::hold_runtime(path)?);
    Ok(())
}

// Compare resolved ancestors too, including paths that have yet to be created.
fn resolved(path: &Path) -> Result<PathBuf> {
    let ancestor = path
        .ancestors()
        .find(|p| present(p))
        .ok_or_else(|| unsafe_path(path))?;
    let path = ancestor
        .canonicalize()?
        .join(path.strip_prefix(ancestor).unwrap());
    #[cfg(windows)]
    let path = PathBuf::from(path.to_string_lossy().to_lowercase());
    Ok(path)
}
pub(super) fn separate(a: &Path, b: &Path) -> Result<()> {
    let (a, b) = (resolved(a)?, resolved(b)?);
    if a.starts_with(&b) || b.starts_with(&a) {
        return Err(error(
            "overlapping_roots",
            format!(
                "Use separate directories for {} and {}.",
                a.display(),
                b.display()
            ),
        ));
    }
    Ok(())
}
pub(super) fn same_volume(a: &Path, b: &Path) -> Result<()> {
    #[cfg(unix)]
    let same = fs::metadata(a)?.dev()
        == fs::metadata(
            b.ancestors()
                .find(|p| present(p))
                .ok_or_else(|| unsafe_path(b))?,
        )?
        .dev();
    #[cfg(windows)]
    let same = resolved(a)?.components().next() == resolved(b)?.components().next();
    if !same {
        return Err(error(
            "backup_volume",
            "Use --backup on the profile's local drive.",
        ));
    }
    Ok(())
}

pub(super) fn private_dir(path: &Path, ctx: &mut Context) -> Result<()> {
    check_path(path)?;
    if !present(path) {
        if let Some(parent) = path.parent().filter(|p| !present(p)) {
            private_dir(parent, ctx)?;
        }
        #[cfg(windows)]
        let result = super::super::profile_storage::managed_backup::create_private_directory(path);
        #[cfg(unix)]
        let result = fs::DirBuilder::new().mode(0o700).create(path);
        match result {
            Ok(()) => {
                ctx.created.push(path.to_owned());
                sync_dir(path.parent().unwrap())?;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    ManagedBackup::validate_root(path)
        .map_err(|e| error("unmanaged_directory", format!("{}: {e}", path.display())))
}

pub(super) fn create(path: &Path, executable: bool) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    #[cfg(unix)]
    opts.mode(if executable { 0o700 } else { 0o600 })
        .custom_flags(libc::O_NOFOLLOW);
    #[cfg(windows)]
    {
        let _ = executable;
        opts.custom_flags(0x0020_0000).share_mode(0);
    }
    opts.create_new(true).write(true).open(path)
}

pub(super) fn lease_zero(mut file: &File) -> io::Result<bool> {
    let mut byte = [1];
    file.read_exact(&mut byte)?;
    Ok(byte == [0])
}

pub(super) fn write(path: &Path, data: &[u8]) -> Result<()> {
    let mut file = create(path, false)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

pub(super) fn read_private(path: &Path, max: u64) -> Result<Vec<u8>> {
    #[cfg(windows)]
    let file = super::super::profile_storage::managed_backup::private_file(path)?;
    #[cfg(unix)]
    let file = {
        let dir = crate::unix_files::directory(path.parent().ok_or_else(|| unsafe_path(path))?)?;
        crate::unix_files::open(&dir, path, libc::O_RDONLY)?
    };
    bounded(file, path, max)
}

pub(super) fn read(path: &Path, max: u64) -> Result<Vec<u8>> {
    regular(path)?;
    bounded(File::open(path)?, path, max)
}

fn bounded(file: File, path: &Path, max: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    file.take(max + 1).read_to_end(&mut data)?;
    if data.len() as u64 > max {
        return Err(error(
            "oversized_file",
            format!("Oversized {}", path.display()),
        ));
    }
    Ok(data)
}

pub(super) fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    write(&tmp, data)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        // SAFETY: Both NUL-terminated paths are valid until the call completes.
        if unsafe {
            MoveFileExW(
                wide(&tmp).as_ptr(),
                wide(path).as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
    }
    #[cfg(unix)]
    fs::rename(tmp, path)?;
    sync_dir(path.parent().unwrap())?;
    Ok(())
}

pub(super) fn digest(path: &Path) -> Result<String> {
    Ok(live_client::hash(&mut File::open(path)?)?)
}

pub(super) fn sync_dir(_path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(_path)?.sync_all()?;
    Ok(())
}

pub(super) fn owned_directory(path: &Path, _publishing: bool) -> Result<()> {
    #[cfg(unix)]
    {
        if _publishing {
            private_mode(path, 0o700)?;
        }
        crate::unix_files::directory(path)?;
    }
    #[cfg(windows)]
    super::super::profile_storage::managed_backup::trusted_path(path, true, true)?;
    Ok(())
}

#[cfg(unix)]
fn private_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let data = fs::symlink_metadata(path)?;
    if !crate::unix_files::owner(&data) || is_link(&data) || data.is_file() && data.nlink() != 1 {
        return Err(unsafe_path(path));
    }
    if data.mode() & 0o7777 != mode {
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

pub(super) fn runtime_hash(path: &Path, publishing: bool) -> Result<String> {
    #[cfg(unix)]
    let mut file = {
        if publishing {
            let mode = if fs::symlink_metadata(path)?.mode() & 0o111 != 0 {
                0o700
            } else {
                0o600
            };
            private_mode(path, mode)?;
        }
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        crate::unix_files::verify(path, &file)?;
        file
    };
    #[cfg(windows)]
    let mut file = {
        if publishing {
            File::options().write(true).open(path)?.sync_all()?;
        }
        super::super::profile_storage::managed_backup::private_file(path)?
    };
    #[cfg(unix)]
    if publishing {
        file.sync_all()?;
    }
    Ok(live_client::hash(&mut file)?)
}
