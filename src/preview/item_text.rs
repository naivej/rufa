//! Item descriptions and traits account for most of the catalog text.
//! Store adjacent translations of one language together. Inspection inflates
//! at most one small block per requested field, without reopening eve.db.

use std::sync::Arc;

use crate::{CatalogError, TypeId, catalog::VerifiedDb};
use lz4_flex::block::{compress_prepend_size, decompress_size_prepended};
use rusqlite::Connection;

const MAX_BLOCK: usize = u16::MAX as usize;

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
            if self.pending[language].len() + value.len() > MAX_BLOCK {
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
            entries.push((row.get(0)?, builder.append(row)?));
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
