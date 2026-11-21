//! Local type identities and cargo volumes from the verified Pyfa game database.
use std::collections::HashMap;

use rusqlite::Connection;

use crate::{CargoStack, EvaluationError, TypeId, catalog::CatalogError};

// The largest pinned loss has 91 stacks.
pub(crate) const MAX_CARGO_STACKS: usize = 128;

#[derive(Debug)]
struct LocalType {
    volume: f64,
    category: u16,
}

/// Immutable, bounded catalog shared by all local evaluations.
#[derive(Debug)]
pub(crate) struct LocalTypeCatalog(HashMap<TypeId, LocalType>);

impl LocalTypeCatalog {
    pub(crate) fn load(db: &Connection) -> Result<Self, CatalogError> {
        // Pyfa's getModifiedItemAttr("volume") uses attribute 161 and its
        // default when the type has no value. This database's default is zero.
        let default: f64 = db.query_row(
            "SELECT COALESCE(defaultValue, 0) FROM dgmattribs WHERE attributeID = 161",
            [],
            |row| row.get(0),
        )?;
        let mut types =
            db.prepare("SELECT typeID, categoryID FROM invtypes JOIN invgroups USING(groupID)")?;
        let mut items = types
            .query_map([], |row| {
                Ok((
                    row.get::<_, TypeId>(0)?,
                    LocalType {
                        volume: default,
                        category: row.get(1)?,
                    },
                ))
            })?
            .collect::<Result<HashMap<_, _>, _>>()?;
        // One sequential scan avoids a separate attribute lookup for each type.
        let mut attributes = db.prepare(
            "SELECT typeID, value FROM dgmtypeattribs WHERE attributeID = 161 AND value IS NOT NULL",
        )?;
        for entry in attributes.query_map([], |row| Ok((row.get::<_, TypeId>(0)?, row.get(1)?)))? {
            let (id, volume) = entry?;
            if let Some(item) = items.get_mut(&id) {
                item.volume = volume;
            }
        }
        Ok(Self(items))
    }

    pub(crate) fn category(&self, id: TypeId) -> Option<u16> {
        self.0.get(&id).map(|item| item.category)
    }

    pub(crate) fn identities(&self) -> impl Iterator<Item = (TypeId, u16)> + '_ {
        self.0.iter().map(|(&id, item)| (id, item.category))
    }

    pub(crate) fn cargo_used(&self, cargo: &[CargoStack]) -> Result<f64, EvaluationError> {
        if cargo.len() > MAX_CARGO_STACKS {
            return Err(EvaluationError::new(
                "unsupported_cargo",
                "fit.cargo",
                format!("The local comparison supports up to {MAX_CARGO_STACKS} cargo stacks"),
            ));
        }
        let mut used = 0.0;
        for (index, stack) in cargo.iter().enumerate() {
            let item = self.0.get(&stack.type_id).ok_or_else(|| {
                EvaluationError::new(
                    "unsupported_cargo",
                    format!("fit.cargo[{index}].type_id"),
                    format!(
                        "Cargo type {} is not in the pinned game database",
                        stack.type_id
                    ),
                )
            })?;
            // Preserve Pyfa's per-stack order; do not combine duplicate types.
            used += item.volume * f64::from(stack.quantity);
        }
        Ok(used)
    }
}
