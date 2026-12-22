//! Item descriptions and traits account for most of the catalog text.
//! Store adjacent translations of one language together. Inspection inflates
//! at most one small block per requested field, without reopening eve.db.

use std::sync::Arc;

use crate::{CatalogError, TypeId, catalog::VerifiedDb};
use lz4_flex::block::{compress_prepend_size, decompress_size_prepended};
use rusqlite::Connection;

// Keep random inspection inexpensive. A single larger field still fits in
// its own block, up to the u16 length limit.
const TARGET_BLOCK: usize = 32 * 1024;

#[derive(Clone, Copy)]
struct Location {
    block: u16,
    start: u16,
    len: u16,
}

type Translations = [Option<Location>; 6];

#[derive(Default)]
struct TextBuilder {
    blocks: [Vec<Box<[u8]>>; 6],
    pending: [Vec<u8>; 6],
    // Many adjacent variants have identical descriptions. Keep the most
    // recent location of each byte length within the open language block.
    recent: [Vec<Option<Location>>; 6],
}

struct Table {
    entries: Box<[(TypeId, Translations)]>,
    blocks: [Vec<Box<[u8]>>; 6],
}

pub(super) struct ItemText {
    descriptions: [Table; 2],
    traits: Table,
}

impl ItemText {
    pub(super) fn load(db: &VerifiedDb) -> Result<Self, CatalogError> {
        // The largest catalog field is independent for each type. Read disjoint
        // key ranges on the same verified image, keeping the text blocks local.
        let middle: TypeId =
            db.query_row("SELECT max(typeID) / 2 FROM invtypes", [], |r| r.get(0))?;
        let second = db.reader()?;
        std::thread::scope(|scope| {
            let upper = std::thread::Builder::new()
                .name("rufa-item-text-upper".into())
                .spawn_scoped(scope, move || {
                    Table::descriptions(&second, middle + 1, TypeId::MAX)
                })?;
            let lower = Table::descriptions(db, 0, middle)?;
            let traits = Table::load(
                db,
                "SELECT typeID, traitText, traitText_fr, traitText_ja,
                  traitText_ko, traitText_ru, traitText_zh FROM invtraits ORDER BY typeID",
                [],
            )?;
            let upper = upper
                .join()
                .map_err(|_| CatalogError::Refine("catalog text preparation stopped".into()))??;
            Ok(Self {
                descriptions: [lower, upper],
                traits,
            })
        })
    }

    pub(super) fn description(&self, id: TypeId, language: usize) -> Option<Arc<str>> {
        self.descriptions
            .iter()
            .find(|table| table.entries.last().is_some_and(|row| id <= row.0))?
            .get(id, language)
            .filter(|s| !s.is_empty())
    }

    pub(super) fn traits(&self, id: TypeId, language: usize) -> Option<Arc<str>> {
        self.traits.get(id, language)
    }
}

impl TextBuilder {
    fn append(&mut self, row: &rusqlite::Row<'_>) -> Result<Translations, CatalogError> {
        let mut translations = [None; 6];
        for (language, location) in translations.iter_mut().enumerate() {
            let Some(value) = row
                .get_ref(1 + language)?
                .as_str_or_null()
                .map_err(rusqlite::Error::from)?
            else {
                continue;
            };
            let len =
                u16::try_from(value.len()).map_err(|_| CatalogError::Capacity("item text"))?;
            let recent = &mut self.recent[language];
            let size = value.len();
            if recent.len() <= size {
                recent.resize(size + 1, None);
            }
            if let Some(previous) = recent[size]
                && usize::from(previous.block) == self.blocks[language].len()
                && self.pending[language][usize::from(previous.start)..]
                    .starts_with(value.as_bytes())
            {
                *location = Some(previous);
                continue;
            }
            let used = self.pending[language].len();
            if used > 0 && used + size > TARGET_BLOCK {
                self.flush(language);
            }
            let buffer = &mut self.pending[language];
            *location = Some(Location {
                block: u16::try_from(self.blocks[language].len())
                    .map_err(|_| CatalogError::Capacity("item text blocks"))?,
                start: buffer.len() as u16,
                len,
            });
            buffer.extend_from_slice(value.as_bytes());
            self.recent[language][size] = *location;
        }
        Ok(translations)
    }

    fn flush(&mut self, language: usize) {
        let buffer = &mut self.pending[language];
        self.blocks[language].push(compress_prepend_size(buffer).into_boxed_slice());
        buffer.clear();
    }
}

impl Table {
    fn descriptions(db: &Connection, from: TypeId, to: TypeId) -> Result<Self, CatalogError> {
        Self::load(
            db,
            "SELECT typeID, typeDescription, typeDescription_fr,
              typeDescription_ja, typeDescription_ko, typeDescription_ru, typeDescription_zh
              FROM invtypes WHERE typeID BETWEEN ? AND ? AND typeName IS NOT NULL ORDER BY typeID",
            [from, to],
        )
    }

    fn load(
        db: &Connection,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Self, CatalogError> {
        let mut builder = TextBuilder::default();
        let mut query = db.prepare(sql)?;
        let mut rows = query.query(params)?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            let translations = builder.append(row)?;
            if translations.iter().any(Option::is_some) {
                entries.push((row.get(0)?, translations));
            }
        }
        for language in 0..6 {
            if !builder.pending[language].is_empty() {
                builder.flush(language);
            }
        }
        Ok(Self {
            entries: entries.into_boxed_slice(),
            blocks: builder.blocks,
        })
    }

    fn get(&self, id: TypeId, language: usize) -> Option<Arc<str>> {
        let index = self
            .entries
            .binary_search_by_key(&id, |entry| entry.0)
            .ok()?;
        let texts = &self.entries[index].1;
        let location = texts[language]?;
        if location.len == 0 {
            return Some(Arc::from(""));
        }
        let block = &self.blocks[language][usize::from(location.block)];
        let bytes = decompress_size_prepended(block).expect("in-memory catalog block");
        let start = usize::from(location.start);
        let text = std::str::from_utf8(&bytes[start..start + usize::from(location.len)])
            .expect("catalog text validated on load");
        Some(Arc::from(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_descriptions_share_storage_but_equal_lengths_do_not_confuse_values() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE strings (id INTEGER PRIMARY KEY, text TEXT)")
            .unwrap();
        let mut values = vec![None, Some(String::new())];
        for len in [17, 400, 5_000, 30_000, 65_535] {
            let a = "a".repeat(len);
            let b = "b".repeat(len);
            for text in [&a, &b, &a] {
                values.extend((0..6).map(|_| Some(text.clone())));
            }
        }
        for (i, value) in values.iter().enumerate() {
            db.execute(
                "INSERT INTO strings VALUES (?1,?2)",
                rusqlite::params![i as u32, value],
            )
            .unwrap();
        }
        let table = Table::load(
            &db,
            "SELECT id, text, NULL, NULL, NULL, NULL, NULL FROM strings ORDER BY id",
            [],
        )
        .unwrap();
        for (id, value) in values.iter().enumerate().rev() {
            assert_eq!(table.get(id as u32, 0).as_deref(), value.as_deref());
            assert!(table.get(id as u32, 1).is_none());
        }
        // Each repeated 65535-byte value occupies one block.
        assert_eq!(
            table.blocks[0]
                .iter()
                .filter(|block| decompress_size_prepended(block).unwrap().len() == 65_535)
                .count(),
            3
        );
        assert_eq!(table.entries.len(), values.len() - 1);
    }
}
