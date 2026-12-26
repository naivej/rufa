//! One ordered copy of the game attributes for both Item Compare and fitting.
use std::collections::{BTreeSet, HashMap};

use rusqlite::Connection;

use super::{CatalogError, TypeId};

pub(crate) struct Attributes {
    // Each type owns one contiguous run. The pinned database has fewer than
    // 5,000 distinct values over 300,000 rows. Preserve the exact f64 bits.
    starts: Box<[(TypeId, u32)]>,
    entries: Box<[(u16, u16)]>,
    values: Box<[f64]>,
}

#[derive(Default)]
struct Builder {
    starts: Vec<(TypeId, u32)>,
    entries: Vec<(u16, u16)>,
    values: Vec<f64>,
    indices: HashMap<u64, u16>,
}

impl Builder {
    // A table scan avoids a separate SQLite index lookup for every attribute.
    // The dump is nearly grouped already. Sort only the runs, keeping physical
    // row order within each type even if it appears in multiple runs.
    fn group(&mut self) -> Result<(), CatalogError> {
        if self.starts.is_sorted_by_key(|(id, _)| *id) {
            return Ok(());
        }
        let end = u32::try_from(self.entries.len())
            .map_err(|_| CatalogError::Capacity("attribute rows"))?;
        let mut runs: Vec<_> = self
            .starts
            .iter()
            .enumerate()
            .map(|(i, &(id, start))| {
                let stop = self.starts.get(i + 1).map_or(end, |row| row.1);
                (id, start, stop)
            })
            .collect();
        runs.sort_unstable_by_key(|&(id, start, _)| (id, start));
        let entries = std::mem::replace(&mut self.entries, Vec::with_capacity(end as usize));
        self.starts.clear();
        for (id, start, stop) in runs {
            if self.starts.last().is_none_or(|row| row.0 != id) {
                self.starts.push((id, self.entries.len() as u32));
            }
            self.entries
                .extend_from_slice(&entries[start as usize..stop as usize]);
        }
        Ok(())
    }

    fn append(&mut self, mut rows: rusqlite::Rows<'_>) -> Result<(), CatalogError> {
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            if self
                .starts
                .last()
                .is_none_or(|&(previous, _)| previous != id)
            {
                let offset = u32::try_from(self.entries.len())
                    .map_err(|_| CatalogError::Capacity("attribute rows"))?;
                self.starts.push((id, offset));
            }
            let value: f64 = row.get(2)?;
            let index = match self.indices.entry(value.to_bits()) {
                std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let next = u16::try_from(self.values.len())
                        .map_err(|_| CatalogError::Capacity("attribute values"))?;
                    self.values.push(value);
                    *entry.insert(next)
                }
            };
            self.entries.push((row.get(1)?, index));
        }
        Ok(())
    }
}

impl Attributes {
    pub(crate) fn load(
        db: &Connection,
        selection: Option<&BTreeSet<TypeId>>,
    ) -> Result<Self, CatalogError> {
        let mut data = Builder::default();
        // Group by type while retaining Pyfa's SQLite order within each group.
        if let Some(ids) = selection {
            let mut query = db.prepare(
                "SELECT typeID, attributeID, value FROM dgmtypeattribs WHERE typeID = ? ORDER BY rowid",
            )?;
            for &id in ids {
                data.append(query.query([id])?)?;
            }
        } else {
            let mut query =
                db.prepare("SELECT typeID, attributeID, value FROM dgmtypeattribs ORDER BY rowid")?;
            data.append(query.query([])?)?;
            data.group()?;
        }
        Ok(Self {
            starts: data.starts.into_boxed_slice(),
            entries: data.entries.into_boxed_slice(),
            values: data.values.into_boxed_slice(),
        })
    }

    fn entries(&self, id: TypeId) -> &[(u16, u16)] {
        let Ok(index) = self.starts.binary_search_by_key(&id, |row| row.0) else {
            return &[];
        };
        let start = self.starts[index].1 as usize;
        let end = self
            .starts
            .get(index + 1)
            .map_or(self.entries.len(), |row| row.1 as usize);
        &self.entries[start..end]
    }

    pub(crate) fn for_type(&self, id: TypeId) -> impl Iterator<Item = (u16, f64)> + '_ {
        self.entries(id)
            .iter()
            .map(|&(attr, index)| (attr, self.values[usize::from(index)]))
    }

    pub(crate) fn value(&self, id: TypeId, attr: u16) -> Option<f64> {
        self.for_type(id)
            .find_map(|(key, value)| (key == attr).then_some(value))
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn catalog_attributes_retain_every_type_value_bit_and_row_order() {
    let path = std::env::var_os("RUFA_EVE_DB").unwrap();
    let db = crate::catalog::open_verified(std::path::Path::new(&path)).unwrap();
    let data = Attributes::load(&db, None).unwrap();
    let mut actual = data.starts.iter().flat_map(|&(id, _)| {
        data.for_type(id)
            .map(move |(key, value)| (id, key, value.to_bits()))
    });
    let mut query = db
        .prepare("SELECT typeID, attributeID, value FROM dgmtypeattribs ORDER BY typeID, rowid")
        .unwrap();
    let mut rows = query.query([]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        let expected = (
            row.get(0).unwrap(),
            row.get(1).unwrap(),
            row.get::<_, f64>(2).unwrap().to_bits(),
        );
        assert_eq!(actual.next(), Some(expected));
    }
    assert!(actual.next().is_none());
}
