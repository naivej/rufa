use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::{self, Read},
    path::Path,
};

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::TypeId;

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

pub const PYFA_BUILD: Build = Build {
    pyfa_release: "v2.70.0",
    pyfa_commit: "e5483f8666ed2eda99c98985c59a29b07e3bb844",
    eve_client_build: 3682781,
    eve_dump_unix_s: 1_794_321_139,
    eve_db_schema: 4,
    eve_db_sha256: "995cf52041ace2dadac2d21f14fe2e474ac607678def95ab4e6e38cb55fd5245",
};

const PINNED_DB_BYTES: u64 = 102_535_168;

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
        Self::from_verified(&open_verified(path.as_ref())?)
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

pub(crate) fn open_verified(path: &Path) -> Result<Connection, CatalogError> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    check_size(size)?;
    let mut bytes = Vec::with_capacity(size as usize);
    (&mut file).take(size + 1).read_to_end(&mut bytes)?;
    check_size(bytes.len() as u64)?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    if digest != PYFA_BUILD.eve_db_sha256 {
        return Err(CatalogError::Digest {
            expected_build: PYFA_BUILD.eve_client_build,
            expected: PYFA_BUILD.eve_db_sha256,
            actual: digest,
        });
    }

    // SQLite sees exactly the hashed bytes and has no access to the source path or its sidecars.
    let mut db = Connection::open_in_memory()?;
    db.deserialize_read_exact("main", bytes.as_slice(), bytes.len(), true)?;
    drop(bytes);
    check_metadata(&db, "client_build", PYFA_BUILD.eve_client_build)?;
    check_metadata(&db, "dump_time", PYFA_BUILD.eve_dump_unix_s)?;
    check_metadata(&db, "schema_version", PYFA_BUILD.eve_db_schema)?;
    Ok(db)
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
