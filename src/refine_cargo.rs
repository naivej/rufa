//! Local type identities and cargo volumes from the verified Pyfa game database.
use std::collections::BTreeSet;

use rusqlite::Connection;

use crate::{
    CargoStack, EvaluationError, TypeId,
    catalog::{Attributes, CatalogError},
};

// The largest pinned loss has 91 stacks.
pub(crate) const MAX_CARGO_STACKS: usize = 128;

/// Stock Cargo Variations qualified for workspace edits, independently of fitted equipment.
pub(crate) fn workspace_variation(hull: TypeId, type_id: TypeId) -> bool {
    use crate::refine_data::{CARACAL, KESTREL};

    match hull {
        KESTREL => matches!(type_id, 8089 | 27353 | 27361),
        CARACAL => type_id == 27321,
        _ => false,
    }
}

/// Identity columns selected in the same order by the fitting and browsing queries.
#[derive(Clone, Copy, Debug)]
pub(crate) struct InventoryType {
    pub id: TypeId,
    pub category: u16,
    pub group: u16,
    pub published: bool,
}

impl InventoryType {
    pub(crate) fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            category: row.get(1)?,
            group: row.get(2)?,
            published: row.get(3)?,
        })
    }

    pub(crate) fn load(
        db: &Connection,
        selection: Option<&BTreeSet<TypeId>>,
    ) -> Result<Vec<Self>, CatalogError> {
        let query = "SELECT typeID, categoryID, groupID, COALESCE(t.published, 0)
                     FROM invtypes t JOIN invgroups USING(groupID)";
        let types = if let Some(ids) = selection {
            let mut get = db.prepare(&format!("{query} WHERE typeID = ?"))?;
            ids.iter()
                .map(|&id| get.query_row([id], Self::read))
                .collect::<Result<_, _>>()?
        } else {
            db.prepare(&format!("{query} ORDER BY typeID"))?
                .query_map([], Self::read)?
                .collect::<Result<_, _>>()?
        };
        Ok(types)
    }
}

/// Immutable, bounded catalog shared by all local evaluations.
#[derive(Debug)]
#[cfg_attr(test, derive(Default))]
pub(crate) struct LocalTypeCatalog {
    inventory: Box<[InventoryType]>,
    volumes: Box<[f64]>,
}

impl LocalTypeCatalog {
    pub(crate) fn from_inventory(
        db: &Connection,
        attributes: &Attributes,
        inventory: Vec<InventoryType>,
    ) -> Result<Self, CatalogError> {
        // Pyfa's getModifiedItemAttr("volume") uses attribute 161 and its
        // default when the type has no value. This database's default is zero.
        let default: f64 = db.query_row(
            "SELECT COALESCE(defaultValue, 0) FROM dgmattribs WHERE attributeID = 161",
            [],
            |row| row.get(0),
        )?;
        let volumes = inventory
            .iter()
            .map(|item| attributes.value(item.id, 161).unwrap_or(default))
            .collect();
        Ok(Self {
            inventory: inventory.into_boxed_slice(),
            volumes,
        })
    }

    fn position(&self, id: TypeId) -> Option<usize> {
        self.inventory
            .binary_search_by_key(&id, |item| item.id)
            .ok()
    }

    pub(crate) fn group(&self, id: TypeId) -> Option<u16> {
        self.position(id).map(|i| self.inventory[i].group)
    }

    pub(crate) fn category(&self, id: TypeId) -> Option<u16> {
        self.position(id).map(|i| self.inventory[i].category)
    }

    pub(crate) fn identities(&self) -> impl Iterator<Item = (TypeId, u16)> + '_ {
        self.inventory.iter().map(|item| (item.id, item.category))
    }

    pub(crate) fn hulls(&self) -> impl Iterator<Item = (TypeId, bool)> + '_ {
        self.inventory
            .iter()
            .filter(|item| item.category == 6)
            .map(|item| (item.id, item.published))
    }

    pub(crate) fn check_stack_count(count: usize) -> Result<(), EvaluationError> {
        if count > MAX_CARGO_STACKS {
            return Err(EvaluationError::new(
                "unsupported_cargo",
                "fit.cargo",
                format!("The local comparison supports up to {MAX_CARGO_STACKS} cargo stacks"),
            ));
        }
        Ok(())
    }

    pub(crate) fn stack_volume(
        &self,
        index: usize,
        type_id: TypeId,
    ) -> Result<f64, EvaluationError> {
        self.position(type_id)
            .map(|i| self.volumes[i])
            .ok_or_else(|| {
                EvaluationError::new(
                    "unsupported_cargo",
                    format!("fit.cargo[{index}].type_id"),
                    format!("Cargo type {type_id} is not in the pinned game database"),
                )
            })
    }

    pub(crate) fn cargo_used(&self, cargo: &[CargoStack]) -> Result<f64, EvaluationError> {
        ordered_volume(cargo, |index, id| self.stack_volume(index, id))
    }
}

/// Preserve Pyfa's per-stack arithmetic, including repeated types.
pub(crate) fn ordered_volume(
    cargo: &[CargoStack],
    volume: impl Fn(usize, TypeId) -> Result<f64, EvaluationError>,
) -> Result<f64, EvaluationError> {
    LocalTypeCatalog::check_stack_count(cargo.len())?;
    let mut used = 0.0;
    for (index, stack) in cargo.iter().enumerate() {
        used += volume(index, stack.type_id)? * f64::from(stack.quantity);
    }
    Ok(used)
}
