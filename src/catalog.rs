use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::{self, Read},
    path::Path,
    sync::Arc,
};

use rusqlite::{Connection, OptionalExtension, ffi};
use serde::Serialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::TypeId;

#[cfg(feature = "refine-engine")]
mod attributes;
#[cfg(feature = "refine-engine")]
pub(crate) use attributes::Attributes;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct Build {
    pub pyfa_release: &'static str,
    pub pyfa_commit: &'static str,
    pub eve_client_build: u32,
    /// Game database dump time shown in Pyfa's About dialog, in Unix seconds.
    pub eve_dump_unix_s: u32,
    pub eve_db_schema: u32,
    pub eve_db_sha256: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/pyfa_pin.rs"));

#[cfg(feature = "mcp-preview")]
pub(crate) fn packed_table<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> T {
    let data = lz4_flex::block::decompress_size_prepended(bytes).expect("compiled catalog table");
    serde_json::from_slice(&data).expect("valid pinned catalog data")
}

#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("could not read eve.db: {0}")]
    Read(#[from] io::Error),
    #[error(
        "eve.db SHA-256 mismatch for build {expected_build}: expected {expected}, found {actual}"
    )]
    Digest {
        expected_build: u32,
        expected: &'static str,
        actual: String,
    },
    #[error("eve.db size mismatch for build {build}: expected {expected} bytes, found {actual}")]
    Size {
        build: u32,
        expected: u64,
        actual: u64,
    },
    #[error("eve.db metadata {field}: expected {expected}, found {actual:?}")]
    Metadata {
        field: &'static str,
        expected: u32,
        actual: Option<String>,
    },
    #[error("could not load eve.db catalog: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("invalid skill requirements for type {id}: {source}")]
    Skills {
        id: TypeId,
        source: serde_json::Error,
    },
    #[error("eve.db is missing supported type {0}")]
    Missing(TypeId),
    #[error("eve.db exceeds the supported catalog size for {0}")]
    Capacity(&'static str),
    #[error("could not prepare Refine game data: {0}")]
    Refine(String),
}

#[derive(Debug)]
pub(crate) struct Identity {
    pub category: u16,
    pub group: u16,
}

#[derive(Debug)]
pub(crate) struct Item {
    pub attributes: HashMap<String, f64>,
    pub effects: Vec<u32>,
    pub skills: BTreeMap<TypeId, u8>,
}

impl Item {
    pub fn attr(&self, name: &str) -> f64 {
        self.attributes.get(name).copied().unwrap_or_default()
    }

    pub fn has_effect(&self, id: u32) -> bool {
        self.effects.binary_search(&id).is_ok()
    }
}

/// An immutable game-data snapshot for the supported evaluation slice.
#[derive(Debug)]
pub struct Catalog {
    pub(crate) identities: HashMap<TypeId, Identity>,
    pub(crate) items: HashMap<TypeId, Item>,
}

impl Catalog {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, CatalogError> {
        let db = open_verified(path.as_ref())?;
        Self::from_verified(&db)
    }

    pub(crate) fn from_verified(db: &Connection) -> Result<Self, CatalogError> {
        let mut identity_query = db.prepare(
            "SELECT t.typeID, t.groupID, g.categoryID FROM invtypes t JOIN invgroups g USING(groupID)",
        )?;
        let identities = identity_query
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    Identity {
                        group: row.get(1)?,
                        category: row.get(2)?,
                    },
                ))
            })?
            .collect::<Result<HashMap<_, _>, _>>()?;

        let mut requirements = db.prepare("SELECT reqskills FROM invtypes WHERE typeID = ?1")?;
        let mut attributes = db.prepare(
            "SELECT d.attributeName, a.value FROM dgmtypeattribs a JOIN dgmattribs d USING(attributeID)
             WHERE a.typeID = ?1 AND a.value IS NOT NULL",
        )?;
        let mut effects =
            db.prepare("SELECT effectID FROM dgmtypeeffects WHERE typeID = ?1 ORDER BY effectID")?;
        let mut items = HashMap::new();
        for id in crate::evaluation::catalog_items(&identities) {
            let skills: Option<String> = requirements
                .query_row([id], |row| row.get(0))
                .optional()?
                .ok_or(CatalogError::Missing(id))?;
            let skills = skills
                .map(|value| serde_json::from_str(&value))
                .transpose()
                .map_err(|source| CatalogError::Skills { id, source })?
                .unwrap_or_default();
            let attributes = attributes
                .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?;
            let effects = effects
                .query_map([id], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            items.insert(
                id,
                Item {
                    attributes,
                    effects,
                    skills,
                },
            );
        }
        Ok(Self { identities, items })
    }

    pub fn build(&self) -> Build {
        PYFA_BUILD
    }
}

/// Each reader has its own SQLite connection. Connections borrow one immutable
/// image and cannot reopen the source path, its journal or a replacement file.
pub(crate) struct VerifiedDb {
    // Drop order is significant: SQLite must close before releasing the image.
    db: Connection,
    image: Arc<Vec<u8>>,
}

impl std::ops::Deref for VerifiedDb {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.db
    }
}

// Each byte is read once. The digest worker borrows only completed ranges
// of this same image, in order. No SQLite reader exists until verification.
fn read_image(mut file: File) -> Result<(Vec<u8>, String), CatalogError> {
    const CHUNK_SIZE: usize = 1024 * 1024;
    check_size(file.metadata()?.len())?;
    let mut bytes = vec![0; PINNED_DB_BYTES as usize];
    let digest = std::thread::scope(|scope| -> io::Result<_> {
        let (sender, receiver) = std::sync::mpsc::sync_channel::<&[u8]>(2);
        let worker = std::thread::Builder::new()
            .name("rufa-verify".into())
            .spawn_scoped(scope, move || {
                let mut hash = Sha256::new();
                for part in receiver {
                    hash.update(part);
                }
                hash.finalize()
            });
        let Ok(worker) = worker else {
            file.read_exact(&mut bytes)?;
            return Ok(Sha256::digest(&bytes));
        };
        for part in bytes.chunks_mut(CHUNK_SIZE) {
            file.read_exact(part)?;
            sender
                .send(part)
                .map_err(|_| io::Error::other("database verification stopped"))?;
        }
        drop(sender);
        worker
            .join()
            .map_err(|_| io::Error::other("database verification failed"))
    })?;
    check_size(PINNED_DB_BYTES + file.read(&mut [0])? as u64)?;
    Ok((bytes, format!("{digest:x}")))
}

pub(crate) fn open_verified(path: &Path) -> Result<VerifiedDb, CatalogError> {
    let (bytes, digest) = read_image(File::open(path)?)?;
    if digest != PYFA_BUILD.eve_db_sha256 {
        return Err(CatalogError::Digest {
            expected_build: PYFA_BUILD.eve_client_build,
            expected: PYFA_BUILD.eve_db_sha256,
            actual: digest,
        });
    }
    let db = VerifiedDb::connect(Arc::new(bytes))?;
    check_metadata(&db, "client_build", PYFA_BUILD.eve_client_build)?;
    check_metadata(&db, "dump_time", PYFA_BUILD.eve_dump_unix_s)?;
    check_metadata(&db, "schema_version", PYFA_BUILD.eve_db_schema)?;
    Ok(db)
}

impl VerifiedDb {
    #[cfg(feature = "refine-engine")]
    pub(crate) fn reader(&self) -> Result<Self, CatalogError> {
        Self::connect(Arc::clone(&self.image))
    }

    fn connect(image: Arc<Vec<u8>>) -> Result<Self, CatalogError> {
        let reader = Self {
            db: Connection::open_in_memory()?,
            image,
        };
        let len = reader.image.len() as i64;
        // SAFETY: equivalent to rusqlite's deserialize_bytes, which requires a
        // static slice. Here the private Arc outlives the connection instead.
        // No mutable or owned connection escapes. READONLY without FREEONCLOSE
        // or RESIZEABLE leaves the allocation and its contents with the Arc.
        let rc = unsafe {
            ffi::sqlite3_deserialize(
                reader.db.handle(),
                c"main".as_ptr(),
                reader.image.as_ptr().cast_mut(),
                len,
                len,
                ffi::SQLITE_DESERIALIZE_READONLY,
            )
        };
        if rc != ffi::SQLITE_OK {
            return Err(rusqlite::Error::SqliteFailure(ffi::Error::new(rc), None).into());
        }
        Ok(reader)
    }
}

fn check_size(actual: u64) -> Result<(), CatalogError> {
    if actual == PINNED_DB_BYTES {
        Ok(())
    } else {
        Err(CatalogError::Size {
            build: PYFA_BUILD.eve_client_build,
            expected: PINNED_DB_BYTES,
            actual,
        })
    }
}

fn check_metadata(db: &Connection, field: &'static str, expected: u32) -> Result<(), CatalogError> {
    let actual: Option<String> = db
        .query_row(
            "SELECT field_value FROM metadata WHERE field_name = ?1",
            [field],
            |row| row.get(0),
        )
        .optional()?;
    if actual.as_deref().and_then(|value| value.parse().ok()) == Some(expected) {
        Ok(())
    } else {
        Err(CatalogError::Metadata {
            field,
            expected,
            actual,
        })
    }
}
