//! SQLite adapter for a single verified game database.
//!
//! This VFS is never the default. It has no path lookup and cannot open
//! sidecars, backups, profiles or additional databases. Only a synchronous
//! connection open on the initiating thread can take the supplied reader.

use std::{
    cell::Cell,
    ffi::{c_char, c_void},
    mem::MaybeUninit,
    ptr,
    sync::OnceLock,
};

use rusqlite::{Connection, OpenFlags, ffi};

use super::{PINNED_DB_BYTES, Reader};

thread_local! {
    static OPENING: Cell<Option<Box<Reader>>> = const { Cell::new(None) };
}

pub(super) fn connect(reader: Reader) -> rusqlite::Result<Connection> {
    static REGISTERED: OnceLock<i32> = OnceLock::new();
    let rc = *REGISTERED.get_or_init(register);
    if rc != ffi::SQLITE_OK {
        return Err(rusqlite::Error::SqliteFailure(ffi::Error::new(rc), None));
    }
    // SQLite invokes xOpen synchronously. Dispose of an unclaimed reader
    // even if SQLite failed before opening the file.
    OPENING.set(Some(Box::new(reader)));
    let db = Connection::open_with_flags_and_vfs(
        "file:rufa.db?immutable=1",
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
        "rufa-verified",
    );
    OPENING.take();
    let db = db?;
    db.execute_batch("PRAGMA temp_store=MEMORY; PRAGMA query_only=ON; PRAGMA cache_size=-512;")?;
    Ok(db)
}

fn register() -> i32 {
    // SAFETY: bundled SQLite owns the platform VFS for the lifetime of the
    // library. An embedding application can replace the default, so request
    // the platform implementation explicitly. All optional hooks start null.
    unsafe {
        let name = if cfg!(windows) { c"win32" } else { c"unix" };
        let native = ffi::sqlite3_vfs_find(name.as_ptr());
        if native.is_null() {
            return ffi::SQLITE_ERROR;
        }
        let vfs = Box::new(ffi::sqlite3_vfs {
            iVersion: 1,
            szOsFile: size_of::<Handle>() as i32,
            mxPathname: 128,
            zName: c"rufa-verified".as_ptr(),
            xOpen: Some(open),
            xFullPathname: Some(full_path),
            xAccess: Some(access),
            xDelete: Some(delete),
            pAppData: native.cast(),
            xRandomness: Some(randomness),
            xSleep: Some(sleep),
            xCurrentTime: Some(current_time),
            ..std::mem::zeroed()
        });
        // The registry stores the address rather than copying the struct.
        // One static registration for this bundled SQLite library owns no file.
        let registered = Box::into_raw(vfs);
        let result = ffi::sqlite3_vfs_register(registered, 0);
        if result != ffi::SQLITE_OK {
            drop(Box::from_raw(registered));
        }
        result
    }
}

// SAFETY: these callbacks receive the registered VFS. Pass the original
// platform VFS, including its private data, to each platform function.
unsafe extern "C" fn randomness(vfs: *mut ffi::sqlite3_vfs, n: i32, out: *mut c_char) -> i32 {
    unsafe {
        let native = (*vfs).pAppData.cast::<ffi::sqlite3_vfs>();
        (*native).xRandomness.map_or(0, |call| call(native, n, out))
    }
}

unsafe extern "C" fn sleep(vfs: *mut ffi::sqlite3_vfs, micros: i32) -> i32 {
    unsafe {
        let native = (*vfs).pAppData.cast::<ffi::sqlite3_vfs>();
        (*native).xSleep.map_or(0, |call| call(native, micros))
    }
}

unsafe extern "C" fn current_time(vfs: *mut ffi::sqlite3_vfs, out: *mut f64) -> i32 {
    unsafe {
        let native = (*vfs).pAppData.cast::<ffi::sqlite3_vfs>();
        (*native)
            .xCurrentTime
            .map_or(ffi::SQLITE_ERROR, |call| call(native, out))
    }
}

#[repr(C)]
struct Handle {
    file: ffi::sqlite3_file,
    reader: *mut Reader,
}

static IO: ffi::sqlite3_io_methods = ffi::sqlite3_io_methods {
    iVersion: 1,
    xClose: Some(close),
    xRead: Some(read),
    xWrite: Some(write),
    xTruncate: Some(truncate),
    xSync: Some(sync),
    xFileSize: Some(file_size),
    xLock: Some(lock),
    xUnlock: Some(lock),
    xCheckReservedLock: Some(reserved),
    xFileControl: Some(control),
    xSectorSize: Some(sector_size),
    xDeviceCharacteristics: Some(characteristics),
    // SAFETY: v2 shared memory and v3 mapping hooks are nullable function pointers.
    ..unsafe { std::mem::zeroed() }
};

unsafe extern "C" fn open(
    _: *mut ffi::sqlite3_vfs,
    _: *const c_char,
    file: *mut ffi::sqlite3_file,
    flags: i32,
    out: *mut i32,
) -> i32 {
    // SAFETY: SQLite supplies szOsFile bytes with sqlite3_file alignment.
    // A null methods pointer tells it that failed opens need no xClose.
    unsafe { (*file).pMethods = ptr::null() };
    if flags & ffi::SQLITE_OPEN_MAIN_DB == 0 || flags & ffi::SQLITE_OPEN_READONLY == 0 {
        return ffi::SQLITE_CANTOPEN;
    }
    let Ok(Some(reader)) = OPENING.try_with(Cell::take) else {
        return ffi::SQLITE_CANTOPEN;
    };
    // SAFETY: Handle starts with sqlite3_file and contains one pointer.
    // Ownership of this Box passes to xClose on a successful open.
    unsafe {
        file.cast::<Handle>().write(Handle {
            file: ffi::sqlite3_file { pMethods: &IO },
            reader: Box::into_raw(reader),
        });
        if !out.is_null() {
            *out = flags;
        }
    }
    ffi::SQLITE_OK
}

unsafe extern "C" fn close(file: *mut ffi::sqlite3_file) -> i32 {
    // SAFETY: called once for the file initialized by xOpen, after its final read.
    unsafe {
        (*file).pMethods = ptr::null();
        drop(Box::from_raw((*file.cast::<Handle>()).reader));
    }
    ffi::SQLITE_OK
}

unsafe extern "C" fn read(
    file: *mut ffi::sqlite3_file,
    out: *mut c_void,
    n: i32,
    offset: i64,
) -> i32 {
    if n <= 0 || offset < 0 {
        return ffi::SQLITE_IOERR_READ;
    }
    std::panic::catch_unwind(|| {
        // SAFETY: SQLite provides n writable bytes, possibly uninitialized.
        // Each connection exclusively owns its reader until xClose. A
        // rusqlite connection cannot issue simultaneous calls on this file.
        let (reader, bytes) = unsafe {
            (
                &mut *(*file.cast::<Handle>()).reader,
                std::slice::from_raw_parts_mut(out.cast::<MaybeUninit<u8>>(), n as usize),
            )
        };
        let available = PINNED_DB_BYTES.saturating_sub(offset as u64).min(n as u64) as usize;
        let (data, missing) = bytes.split_at_mut(available);
        if let Err(error) = reader.copy(offset as usize, data) {
            if let Ok(mut failure) = reader.image.failure.lock() {
                failure.get_or_insert(error);
            }
            return ffi::SQLITE_IOERR_READ;
        }
        if missing.is_empty() {
            ffi::SQLITE_OK
        } else {
            missing.fill(MaybeUninit::new(0));
            ffi::SQLITE_IOERR_SHORT_READ
        }
    })
    .unwrap_or(ffi::SQLITE_IOERR_READ)
}

unsafe extern "C" fn full_path(
    _: *mut ffi::sqlite3_vfs,
    _: *const c_char,
    cap: i32,
    out: *mut c_char,
) -> i32 {
    let path = c"/rufa.db".to_bytes_with_nul();
    if cap < path.len() as i32 {
        return ffi::SQLITE_CANTOPEN;
    }
    // SAFETY: the caller provides cap bytes independent of this literal.
    unsafe { ptr::copy_nonoverlapping(path.as_ptr().cast(), out, path.len()) }
    ffi::SQLITE_OK
}

unsafe extern "C" fn access(
    _: *mut ffi::sqlite3_vfs,
    _: *const c_char,
    _: i32,
    found: *mut i32,
) -> i32 {
    // SAFETY: xAccess supplies a writable result. No auxiliary files exist.
    unsafe { *found = 0 };
    ffi::SQLITE_OK
}

unsafe extern "C" fn file_size(_: *mut ffi::sqlite3_file, size: *mut i64) -> i32 {
    // SAFETY: xFileSize supplies a writable 64-bit result.
    unsafe { *size = PINNED_DB_BYTES as i64 };
    ffi::SQLITE_OK
}

unsafe extern "C" fn reserved(_: *mut ffi::sqlite3_file, out: *mut i32) -> i32 {
    // SAFETY: xCheckReservedLock supplies a writable result. No writer exists.
    unsafe { *out = 0 };
    ffi::SQLITE_OK
}

unsafe extern "C" fn delete(_: *mut ffi::sqlite3_vfs, _: *const c_char, _: i32) -> i32 {
    ffi::SQLITE_READONLY
}

unsafe extern "C" fn write(_: *mut ffi::sqlite3_file, _: *const c_void, _: i32, _: i64) -> i32 {
    ffi::SQLITE_READONLY
}

unsafe extern "C" fn truncate(_: *mut ffi::sqlite3_file, _: i64) -> i32 {
    ffi::SQLITE_READONLY
}

unsafe extern "C" fn sync(_: *mut ffi::sqlite3_file, _: i32) -> i32 {
    ffi::SQLITE_OK
}

unsafe extern "C" fn lock(_: *mut ffi::sqlite3_file, mode: i32) -> i32 {
    if mode <= ffi::SQLITE_LOCK_SHARED {
        ffi::SQLITE_OK
    } else {
        ffi::SQLITE_READONLY
    }
}

unsafe extern "C" fn control(_: *mut ffi::sqlite3_file, _: i32, _: *mut c_void) -> i32 {
    ffi::SQLITE_NOTFOUND
}

unsafe extern "C" fn sector_size(_: *mut ffi::sqlite3_file) -> i32 {
    4096
}

unsafe extern "C" fn characteristics(_: *mut ffi::sqlite3_file) -> i32 {
    ffi::SQLITE_IOCAP_IMMUTABLE
}
