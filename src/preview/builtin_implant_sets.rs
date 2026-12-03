use rusqlite::{Connection, types::Type};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Issue, Preview, catalog_browse::BrowseIndex, implant_library::IMPLANT_CATEGORY_ID};
use crate::{TypeId, catalog::CatalogError};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseBuiltinImplantSets {
    /// Exact case-sensitive preset name, 1 to 256 UTF-8 bytes. Omit for all presets.
    pub name: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct BuiltinImplantSets {
    /// Preset choices in Pyfa's order by set name and then grade.
    pub entries: Vec<BuiltinImplantSet>,
}

#[derive(Clone, Serialize, JsonSchema)]
pub struct BuiltinImplantSet {
    pub name: String,
    /// Grade as stored in the game database. Null for an ungraded set.
    pub grade: Option<String>,
    /// Resolved implant type IDs in the order Pyfa applies them.
    pub type_ids: Vec<TypeId>,
}

pub(super) fn load(
    db: &Connection,
    browse_index: &BrowseIndex,
) -> Result<Box<[BuiltinImplantSet]>, CatalogError> {
    let mut query = db.prepare(
        "SELECT setName, gradeName, implants FROM implantsets
         ORDER BY setName, CASE lower(gradeName)
             WHEN 'low-grade' THEN 0 WHEN 'mid-grade' THEN 1 WHEN 'high-grade' THEN 2 ELSE 3
         END, gradeName",
    )?;
    let entries = query
        .query_map([], |row| {
            let members: String = row.get(2)?;
            let type_ids = resolve_type_ids(&members, |type_id| {
                browse_index
                    .item(type_id)
                    .is_some_and(|item| item.category_id == IMPLANT_CATEGORY_ID)
                    && browse_index.implant_slot(type_id).is_some()
            })?;
            Ok(BuiltinImplantSet {
                name: row.get(0)?,
                grade: row.get(1)?,
                type_ids,
            })
        })?
        .collect::<Result<Box<[_]>, _>>()?;
    Ok(entries)
}

fn resolve_type_ids(
    members: &str,
    is_implant: impl Fn(TypeId) -> bool,
) -> rusqlite::Result<Vec<TypeId>> {
    let mut type_ids = Vec::new();
    for member in members.split(',') {
        let type_id = member.trim().parse::<i64>().map_err(|source| {
            rusqlite::Error::FromSqlConversionFailure(2, Type::Text, Box::new(source))
        })?;
        // Pyfa skips a missing type or an item that cannot become an Implant.
        if let Ok(type_id) = TypeId::try_from(type_id)
            && is_implant(type_id)
        {
            type_ids.push(type_id);
        }
    }
    Ok(type_ids)
}

impl Preview {
    pub fn browse_builtin_implant_sets(
        &self,
        request: BrowseBuiltinImplantSets,
    ) -> Result<BuiltinImplantSets, Issue> {
        let name = request.name.as_deref();
        if name.is_some_and(|name| name.is_empty() || name.len() > 256) {
            return Err(Issue::new(
                "invalid_implant_set_name",
                "name",
                "Use an exact preset name of 1 to 256 UTF-8 bytes.",
                false,
            ));
        }
        let entries = self
            .builtin_implant_sets
            .iter()
            .filter(|entry| name.is_none_or(|name| entry.name == name))
            .cloned()
            .collect();
        Ok(BuiltinImplantSets { entries })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_resolution_keeps_declared_order_and_repeated_implants() {
        let result = resolve_type_ids("20161,602,20121,-1,20161", |id| matches!(id, 20121 | 20161));
        assert_eq!(result.unwrap(), [20161, 20121, 20161]);
    }
}
