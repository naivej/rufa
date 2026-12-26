//! Read one pinned game database through private, read-only SQLite connections.
//!
//! Keep the open file descriptor through preparation. SQLite receives only bytes
//! copied from a block with the expected SHA-256. Every refill checks the bytes
//! again, even on systems where an open descriptor cannot prevent writes.
//! Preparation can overlap the whole-file check, but nothing is published
//! until that check succeeds too, including every page SQLite never requested.

mod vfs;

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    mem::MaybeUninit,
    path::Path,
    sync::{Arc, Mutex},
};

use rusqlite::Connection;
use sha2::{Digest, Sha256};

use super::{CatalogError, PINNED_DB_BYTES, PYFA_BUILD, check_metadata, check_size};

const BLOCK: usize = 64 * 1024;
const HASHES: &[u8; 32 * (PINNED_DB_BYTES as usize).div_ceil(BLOCK)] =
    include_bytes!(concat!(env!("OUT_DIR"), "/db_blocks.bin"));

// Two MiB per active reader covers the hot index pages during inventory
// scans. Release all buffers and the descriptor at the end of preparation.
const SLOTS: usize = 32;

struct Image {
    file: Mutex<File>,
    failure: Mutex<Option<io::Error>>,
}

impl Image {
    fn read(&self, offset: usize, data: &mut [u8]) -> io::Result<()> {
        let mut file = self.file.lock().unwrap();
        file.seek(SeekFrom::Start(offset as u64))?;
        file.read_exact(data)
    }

    fn verify(&self) -> Result<(), CatalogError> {
        let mut buffer = vec![0; 4 * BLOCK];
        let mut hash = Sha256::new();
        let len = PINNED_DB_BYTES as usize;
        for offset in (0..len).step_by(buffer.len()) {
            let count = (len - offset).min(buffer.len());
            self.read(offset, &mut buffer[..count])?;
            hash.update(&buffer[..count]);
        }
        check_size(self.file.lock().unwrap().metadata()?.len())?;
        let digest = format!("{:x}", hash.finalize());
        if digest != PYFA_BUILD.eve_db_sha256 {
            return Err(CatalogError::Digest {
                expected_build: PYFA_BUILD.eve_client_build,
                expected: PYFA_BUILD.eve_db_sha256,
                actual: digest,
            });
        }
        Ok(())
    }
}

struct Reader {
    image: Arc<Image>,
    // All cache blocks have the same lifetime. Release one contiguous
    // allocation when preparation closes this connection.
    bytes: Box<[u8]>,
    resident: [Option<usize>; SLOTS],
}

impl Reader {
    fn new(image: Arc<Image>) -> Self {
        Self {
            image,
            bytes: vec![0; SLOTS * BLOCK].into_boxed_slice(),
            resident: [None; SLOTS],
        }
    }

    fn block(&mut self, index: usize) -> io::Result<&[u8]> {
        let slot = index % SLOTS;
        let offset = index * BLOCK;
        let size = BLOCK.min(PINNED_DB_BYTES as usize - offset);
        let start = slot * BLOCK;
        let bytes = &mut self.bytes[start..start + size];
        if self.resident[slot] != Some(index) {
            // Never leave a failed refill visible under its previous identity.
            self.resident[slot] = None;
            self.image.read(offset, bytes)?;
            let expected = &HASHES[32 * index..32 * (index + 1)];
            if &Sha256::digest(&*bytes)[..] != expected {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "eve.db changed while preparing the catalog. Retry with the pinned database.",
                ));
            }
            self.resident[slot] = Some(index);
        }
        Ok(bytes)
    }

    // SQLite requests may straddle blocks, including the partial final block.
    fn copy(&mut self, mut offset: usize, mut out: &mut [MaybeUninit<u8>]) -> io::Result<()> {
        while !out.is_empty() {
            let index = offset / BLOCK;
            let block = self.block(index)?;
            let bytes = &block[offset % BLOCK..];
            let n = bytes.len().min(out.len());
            out[..n].write_copy_of_slice(&bytes[..n]);
            offset += n;
            out = &mut out[n..];
        }
        Ok(())
    }
}

pub(crate) struct VerifiedDb {
    db: Connection,
    #[cfg(feature = "refine-engine")]
    image: Arc<Image>,
}

impl std::ops::Deref for VerifiedDb {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.db
    }
}

impl VerifiedDb {
    fn connect(image: Arc<Image>) -> Result<Self, CatalogError> {
        let db = vfs::connect(Reader::new(image.clone()))?;
        Ok(Self {
            db,
            #[cfg(feature = "refine-engine")]
            image,
        })
    }

    #[cfg(feature = "refine-engine")]
    pub(crate) fn reader(&self) -> Result<Self, CatalogError> {
        Self::connect(self.image.clone())
    }
}

pub(crate) fn with_verified<T>(
    path: &Path,
    load: impl FnOnce(VerifiedDb) -> Result<T, CatalogError>,
) -> Result<T, CatalogError> {
    let file = File::open(path)?;
    check_size(file.metadata()?.len())?;
    let image = Arc::new(Image {
        file: Mutex::new(file),
        failure: Mutex::new(None),
    });
    let prepare = || {
        let db = VerifiedDb::connect(image.clone())?;
        check_metadata(&db, "client_build", PYFA_BUILD.eve_client_build)?;
        check_metadata(&db, "dump_time", PYFA_BUILD.eve_dump_unix_s)?;
        check_metadata(&db, "schema_version", PYFA_BUILD.eve_db_schema)?;
        load(db)
    };
    std::thread::scope(|scope| {
        let result = match std::thread::Builder::new()
            .name("rufa-verify".into())
            .spawn_scoped(scope, || image.verify())
        {
            Ok(verification) => {
                let result = prepare();
                // Report an invalid image consistently, regardless of the
                // query that first encountered the bad block.
                verification
                    .join()
                    .map_err(|_| io::Error::other("database verification stopped"))??;
                result
            }
            Err(_) => {
                image.verify()?;
                prepare()
            }
        };
        if let Some(error) = image.failure.lock().unwrap().take() {
            return Err(error.into());
        }
        result
    })
}

#[cfg(test)]
#[test]
#[ignore = "uses the SQLite build settings from tools/check_native.py"]
fn packaged_sqlite_excludes_unused_virtual_tables() {
    let db = Connection::open_in_memory().unwrap();
    let mut query = db.prepare("SELECT name FROM pragma_module_list").unwrap();
    let modules = query
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    for name in ["fts3", "fts4", "fts5", "rtree", "rtree_i32", "dbstat"] {
        assert!(
            !modules.iter().any(|m| m == name),
            "{name} linked into package"
        );
    }
}

#[cfg(all(test, feature = "refine-engine"))]
#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn verified_readers_reject_mutations_after_open_and_leave_profile_sqlite_alone() {
    use std::{env, fs, io::Write, path::PathBuf};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    let path = env::temp_dir().join(format!("rufa-reload-{}.db", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .unwrap();
    let scratch = Scratch(path);
    let mut pinned = File::open(env::var_os("RUFA_EVE_DB").unwrap()).unwrap();
    io::copy(&mut pinned, &mut file).unwrap();
    let db = super::open_verified(&scratch.0).unwrap();

    // New readers must verify their own bytes even after the entire file passed.
    // Different positions within the header block all invalidate the first page.
    let mut header = vec![0; BLOCK];
    pinned.rewind().unwrap();
    pinned.read_exact(&mut header).unwrap();
    for offset in [0, 1, 4095, 4096, BLOCK / 2, BLOCK - 1] {
        file.seek(SeekFrom::Start(offset as u64)).unwrap();
        file.write_all(&[header[offset] ^ 1]).unwrap();
        assert!(db.reader().is_err(), "accepted mutation at {offset}");
        file.seek(SeekFrom::Start(offset as u64)).unwrap();
        file.write_all(&header[offset..=offset]).unwrap();
        let fresh = db.reader().unwrap();
        assert!(fresh.is_readonly("main").unwrap());
        let ok: bool = fresh
            .query_row(
                "SELECT julianday('now') > 0 AND EXISTS(SELECT 1 FROM invtypes WHERE typeID = 602)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(ok);
        assert!(fresh.execute_batch("ATTACH 'rufa.db' AS another").is_err());
    }
    let profile = Connection::open_in_memory().unwrap();
    profile
        .execute_batch("CREATE TABLE fits (id INTEGER PRIMARY KEY); INSERT INTO fits VALUES(1);")
        .unwrap();
    drop(file);
}
