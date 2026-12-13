//! Raw catalog values used by Pyfa's Item Stats Attributes page.
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use rusqlite::Connection;
use schemars::JsonSchema;
use serde::Serialize;

use super::{
    Issue,
    catalog_browse::{BrowseIndex, check_comparison_size},
};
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
    /// English type or group name, or internal attribute name, for a resolved ID value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_name: Option<Arc<str>>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct AttributeComparison {
    /// Differing named attributes in Pyfa's first-seen order.
    columns: Vec<ComparisonColumn>,
    /// Fresh Compare order by raw Meta Level (missing as zero), then English name.
    rows: Vec<ComparisonRow>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct ComparisonColumn {
    attribute_id: u16,
    name: Arc<str>,
    display_name: Arc<str>,
    unit_name: Option<Arc<str>>,
    /// English unit label from the database, before Pyfa display conversions.
    unit_label: Option<Arc<str>>,
    /// English names for resolvable type, group or attribute ID values, keyed by decimal ID.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    value_names: BTreeMap<u32, Arc<str>>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct ComparisonRow {
    type_id: TypeId,
    name: Arc<str>,
    /// Raw values aligned to columns. Null is a blank cell and sorts as zero.
    values: Vec<Option<f64>>,
}

struct Definition {
    name: Arc<str>,
    display_name: Option<Arc<str>>,
    published: bool,
    unit_id: Option<u32>,
    unit_name: Option<Arc<str>>,
    unit_label: Option<Arc<str>>,
}

pub(super) struct AttributeIndex {
    definitions: HashMap<u16, Definition>,
    groups: HashMap<u32, Arc<str>>,
    entries: Box<[(TypeId, u16, u16)]>,
    values: Box<[f64]>,
}

impl AttributeIndex {
    pub(super) fn load(db: &Connection) -> Result<Self, CatalogError> {
        let definitions = db
            .prepare(
                "SELECT a.attributeID, a.attributeName, a.displayName, a.published, a.unitID, u.unitName, u.displayName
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
                        unit_label: row.get::<_, Option<String>>(6)?.map(Arc::from),
                    },
                ))
            })?
            .collect::<Result<_, _>>()?;
        let groups = db
            .prepare("SELECT groupID, name FROM invgroups WHERE name IS NOT NULL")?
            .query_map([], |row| {
                Ok((row.get(0)?, Arc::from(row.get::<_, String>(1)?)))
            })?
            .collect::<Result<_, _>>()?;
        // The pinned snapshot repeats fewer than 5,000 values across 300,000 rows.
        // Share exact bit patterns so each (type, attribute, value index) takes eight bytes.
        let mut indices = HashMap::new();
        let mut values = Vec::new();
        let mut entries = db
            .prepare("SELECT typeID, attributeID, value FROM dgmtypeattribs ORDER BY rowid")?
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
        // The pinned Pyfa read visits an item's attributes in SQLite row order.
        // Keep that order for Compare, including late rows such as launcher capacity.
        entries.sort_by_key(|entry| entry.0);
        Ok(Self {
            definitions,
            groups,
            entries: entries.into_boxed_slice(),
            values: values.into_boxed_slice(),
        })
    }

    fn entries_for(&self, type_id: TypeId) -> &[(TypeId, u16, u16)] {
        let start = self.entries.partition_point(|row| row.0 < type_id);
        let rest = &self.entries[start..];
        &rest[..rest.partition_point(|row| row.0 == type_id)]
    }

    fn value_name(
        &self,
        definition: &Definition,
        value: f64,
        type_name: impl FnOnce(TypeId) -> Option<Arc<str>>,
    ) -> Option<Arc<str>> {
        let key = value as u32;
        match definition.unit_name.as_deref()? {
            "typeID" => type_name(key),
            "groupID" => self.groups.get(&key).cloned(),
            "attributeID" => self
                .definitions
                .get(&u16::try_from(key).ok()?)
                .map(|attr| attr.name.clone()),
            _ => None,
        }
    }

    pub(super) fn compare(
        &self,
        catalog: &BrowseIndex,
        family: &[TypeId],
    ) -> Result<AttributeComparison, Issue> {
        check_comparison_size(family, "compare_attributes")?;
        let mut items: Vec<_> = family
            .iter()
            .map(|&id| catalog.item_compare_identity(id))
            .collect();
        items.sort_unstable_by_key(|(item, level)| (*level, &item.name, item.type_id));

        // Keep first appearance across the initial rows. The same English label
        // can describe several attributes, and presence alone can differ.
        let mut positions = HashMap::new();
        let mut candidates: Vec<(u16, Vec<Option<f64>>)> = Vec::new();
        for (i, (item, _)) in items.iter().enumerate() {
            for &(_, id, value) in self.entries_for(item.type_id) {
                if self.definitions[&id]
                    .display_name
                    .as_deref()
                    .is_none_or(str::is_empty)
                {
                    continue;
                }
                let pos = *positions.entry(id).or_insert_with(|| {
                    candidates.push((id, vec![None; family.len()]));
                    candidates.len() - 1
                });
                candidates[pos].1[i] = Some(self.values[usize::from(value)]);
            }
        }
        candidates.retain(|(_, values)| values.iter().any(|v| *v != values[0]));
        let mut rows: Vec<_> = items
            .into_iter()
            .map(|(item, _)| ComparisonRow {
                type_id: item.type_id,
                name: item.name.clone(),
                values: Vec::with_capacity(candidates.len()),
            })
            .collect();
        let mut columns = Vec::with_capacity(candidates.len());
        for (id, values) in candidates {
            let definition = &self.definitions[&id];
            let mut value_names = BTreeMap::new();
            for (row, value) in rows.iter_mut().zip(values) {
                row.values.push(value);
                if let Some(value) = value
                    && let Some(name) = self.value_name(definition, value, |id| {
                        catalog.item(id).map(|item| item.name.clone())
                    })
                {
                    value_names.insert(value as u32, name);
                }
            }
            columns.push(ComparisonColumn {
                attribute_id: id,
                name: definition.name.clone(),
                display_name: definition.display_name.clone().expect("named attribute"),
                unit_name: definition.unit_name.clone(),
                unit_label: definition.unit_label.clone(),
                value_names,
            });
        }
        Ok(AttributeComparison { columns, rows })
    }

    /// An existing definition can be absent from this item's Attribute Editor grid.
    pub(super) fn override_base(
        &self,
        type_id: TypeId,
        attribute_id: u32,
    ) -> Option<(Arc<str>, Option<f64>)> {
        let id = u16::try_from(attribute_id).ok()?;
        let definition = self.definitions.get(&id)?;
        let base = self
            .entries_for(type_id)
            .iter()
            .find(|row| row.1 == id)
            .map(|row| self.values[usize::from(row.2)]);
        Some((definition.name.clone(), base))
    }

    // Pyfa keys an item's overrides by internal name, although the database
    // key uses the attribute ID. Never target a different same-name entry.
    #[cfg(windows)]
    pub(super) fn override_name_collision(
        &self,
        type_id: TypeId,
        attribute_id: u32,
        name: &str,
    ) -> bool {
        self.entries_for(type_id).iter().any(|row| {
            u32::from(row.1) != attribute_id && self.definitions[&row.1].name.as_ref() == name
        })
    }

    pub(super) fn for_item(
        &self,
        type_id: TypeId,
        type_name: impl Fn(TypeId) -> Option<Arc<str>>,
    ) -> Vec<CatalogAttribute> {
        let mut rows: Vec<_> = self
            .entries_for(type_id)
            .iter()
            .map(|&(_, attribute_id, index)| {
                let definition = &self.definitions[&attribute_id];
                let value = self.values[usize::from(index)];
                CatalogAttribute {
                    attribute_id: attribute_id.into(),
                    name: definition.name.clone(),
                    display_name: definition.display_name.clone(),
                    published: definition.published,
                    unit_id: definition.unit_id,
                    unit_name: definition.unit_name.clone(),
                    value,
                    value_name: self.value_name(definition, value, &type_name),
                }
            })
            .collect();
        rows.sort_unstable_by_key(|attr| attr.attribute_id);
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_the_same_numeric_id_by_its_unit_without_changing_raw_values() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE dgmattribs(attributeID, attributeName, displayName, published, unitID);
             CREATE TABLE dgmunits(unitID, unitName, displayName);
             CREATE TABLE invgroups(groupID, name);
             CREATE TABLE dgmtypeattribs(typeID, attributeID, value);
             INSERT INTO dgmunits VALUES (1, 'typeID', NULL), (2, 'groupID', NULL), (3, 'attributeID', NULL);
             INSERT INTO invgroups VALUES (7, 'Group');
             INSERT INTO dgmattribs VALUES (7, 'internalName', 'Display', 1, NULL),
                                           (8, 'type', NULL, 1, 1), (9, 'group', NULL, 1, 2),
                                           (10, 'attr', NULL, 1, 3), (11, 'missing', NULL, 1, 1);
             INSERT INTO dgmtypeattribs VALUES (20, 7, 7.0), (20, 8, 7.0), (20, 9, 7.0),
                                               (20, 10, 7.0), (20, 11, 8.0);",
        ).unwrap();
        let index = AttributeIndex::load(&db).unwrap();
        let rows = index.for_item(20, |id| (id == 7).then(|| Arc::from("Type")));
        assert_eq!(
            rows.iter()
                .map(|row| row.value_name.as_deref())
                .collect::<Vec<_>>(),
            [
                None,
                Some("Type"),
                Some("Group"),
                Some("internalName"),
                None
            ]
        );
        assert_eq!(rows[4].value, 8.0);
        assert!(
            serde_json::to_value(&rows[4])
                .unwrap()
                .get("value_name")
                .is_none()
        );
    }

    #[test]
    fn catalog_rows_keep_their_ids_and_exact_values_across_adjacent_types() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE dgmattribs(attributeID, attributeName, displayName, published, unitID);
             CREATE TABLE dgmunits(unitID, unitName, displayName);
             CREATE TABLE invgroups(groupID, name);
             CREATE TABLE dgmtypeattribs(typeID, attributeID, value);
             INSERT INTO dgmattribs VALUES (10, 'first', 'Group', 1, NULL),
                                           (11, 'second', 'Group', 0, NULL);
             INSERT INTO dgmtypeattribs VALUES (9, 11, -0.125), (7, 11, 1.0),
                                               (9, 10, 0.0), (7, 10, -0.125);",
        )
        .unwrap();
        let index = AttributeIndex::load(&db).unwrap();
        assert_eq!(index.values.len(), 3);
        // Compare sees storage order. A plain attributes request still sees ID order.
        assert_eq!(index.entries_for(9)[0].1, 11);
        assert_eq!(index.for_item(7, |_| None)[0].value, -0.125);
        assert!(index.for_item(8, |_| None).is_empty());
        let last = index.for_item(9, |_| None);
        assert_eq!(last.len(), 2);
        assert_eq!((last[0].attribute_id, last[0].value), (10, 0.0));
        assert_eq!((last[1].attribute_id, last[1].value), (11, -0.125));
        assert!(!last[1].published);
        assert!(last[1].unit_name.is_none());
        assert!(index.for_item(10, |_| None).is_empty());
    }
}
