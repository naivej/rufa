//! Raw catalog values used by Pyfa's Item Stats Attributes page.
use std::{collections::HashMap, sync::Arc};

use rusqlite::Connection;
use schemars::JsonSchema;
use serde::Serialize;

use crate::{TypeId, catalog::CatalogError};

#[derive(Debug, Serialize, JsonSchema)]
pub struct CatalogAttribute {
    pub attribute_id: u32,
    /// Internal attribute name, including for unpublished values.
    pub name: Arc<str>,
    /// English name from the game database. Null when absent.
    pub display_name: Option<Arc<str>>,
    pub published: bool,
    pub unit_id: Option<u32>,
    /// Internal unit name. Pyfa's formatted view may convert the raw value.
    pub unit_name: Option<Arc<str>>,
    pub value: f64,
}

struct Definition {
    name: Arc<str>,
    display_name: Option<Arc<str>>,
    published: bool,
    unit_id: Option<u32>,
    unit_name: Option<Arc<str>>,
}

pub(super) struct AttributeIndex {
    definitions: HashMap<u16, Definition>,
    entries: Box<[(TypeId, u16, u16)]>,
    values: Box<[f64]>,
}

impl AttributeIndex {
    pub(super) fn load(db: &Connection) -> Result<Self, CatalogError> {
        let definitions = db
            .prepare(
                "SELECT a.attributeID, a.attributeName, a.displayName, a.published, a.unitID, u.unitName
                 FROM dgmattribs a LEFT JOIN dgmunits u USING(unitID)",
            )?
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    Definition {
                        name: row.get::<_, String>(1)?.into(),
                        display_name: row.get::<_, Option<String>>(2)?.map(Arc::from),
                        published: row.get(3)?,
                        unit_id: row.get(4)?,
                        unit_name: row.get::<_, Option<String>>(5)?.map(Arc::from),
                    },
                ))
            })?
            .collect::<Result<_, _>>()?;
        // The pinned snapshot repeats fewer than 5,000 values across 300,000 rows.
        // Share exact bit patterns so each (type, attribute, value index) takes eight bytes.
        let mut indices = HashMap::new();
        let mut values = Vec::new();
        let mut entries = db
            .prepare("SELECT typeID, attributeID, value FROM dgmtypeattribs")?
            .query_map([], |row| {
                let value: f64 = row.get(2)?;
                let index = indices.entry(value.to_bits()).or_insert_with(|| {
                    let next = u16::try_from(values.len()).expect("pinned attribute value count");
                    values.push(value);
                    next
                });
                Ok((row.get(0)?, row.get(1)?, *index))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        entries.sort_unstable();
        Ok(Self {
            definitions,
            entries: entries.into_boxed_slice(),
            values: values.into_boxed_slice(),
        })
    }

    pub(super) fn for_item(&self, type_id: TypeId) -> Vec<CatalogAttribute> {
        let start = self.entries.partition_point(|row| row.0 < type_id);
        self.entries[start..]
            .iter()
            .take_while(|row| row.0 == type_id)
            .map(|&(_, attribute_id, index)| {
                let definition = &self.definitions[&attribute_id];
                CatalogAttribute {
                    attribute_id: attribute_id.into(),
                    name: definition.name.clone(),
                    display_name: definition.display_name.clone(),
                    published: definition.published,
                    unit_id: definition.unit_id,
                    unit_name: definition.unit_name.clone(),
                    value: self.values[usize::from(index)],
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_rows_keep_their_ids_and_exact_values_across_adjacent_types() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE dgmattribs(attributeID, attributeName, displayName, published, unitID);
             CREATE TABLE dgmunits(unitID, unitName);
             CREATE TABLE dgmtypeattribs(typeID, attributeID, value);
             INSERT INTO dgmattribs VALUES (10, 'first', 'Group', 1, NULL),
                                           (11, 'second', 'Group', 0, NULL);
             INSERT INTO dgmtypeattribs VALUES (9, 11, -0.125), (7, 11, 1.0),
                                               (9, 10, 0.0), (7, 10, -0.125);",
        )
        .unwrap();
        let index = AttributeIndex::load(&db).unwrap();
        assert_eq!(index.values.len(), 3);
        assert_eq!(index.for_item(7)[0].value, -0.125);
        assert!(index.for_item(8).is_empty());
        let last = index.for_item(9);
        assert_eq!(last.len(), 2);
        assert_eq!((last[0].attribute_id, last[0].value), (10, 0.0));
        assert_eq!((last[1].attribute_id, last[1].value), (11, -0.125));
        assert!(!last[1].published);
        assert!(last[1].unit_name.is_none());
        assert!(index.for_item(10).is_empty());
    }
}
