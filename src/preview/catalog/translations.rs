//! Each language has a stream of names in type ID order. Store cumulative
//! ends within a block, so adjacent names share a boundary. A row with
//! an English or missing translation takes no space in the text stream.

use std::{
    hash::{BuildHasher, RandomState},
    sync::LazyLock,
};

use super::LANGUAGES;
use crate::CatalogError;

#[derive(Default)]
struct Row {
    ends: [u16; LANGUAGES],
    english: u8,
    missing: u8,
}

type Text = LazyLock<Box<str>, Box<dyn FnOnce() -> Box<str> + Send + Sync>>;

pub(super) struct NameBlock {
    pub(super) first_row: usize,
    rows: Box<[Row]>,
    text: [Text; LANGUAGES],
    aliases: Box<[(u32, u32)]>,
}

impl NameBlock {
    pub(super) fn get<'a>(&'a self, row: usize, lang: usize, english: &'a str) -> Option<&'a str> {
        let i = row - self.first_row;
        let label = &self.rows[i];
        if label.missing & (1 << lang) != 0 {
            return None;
        }
        if label.english & (1 << lang) != 0 {
            return Some(english);
        }
        let start = if i == 0 {
            0
        } else {
            self.rows[i - 1].ends[lang]
        };
        Some(&self.text[lang][usize::from(start)..usize::from(label.ends[lang])])
    }

    // A hash only narrows the search. Compare candidate strings before
    // accepting a match, even when there is only one candidate.
    pub(super) fn candidates(&self, hash: u32) -> impl Iterator<Item = (usize, usize)> + '_ {
        let first = self.aliases.partition_point(|&(key, _)| key < hash);
        self.aliases[first..]
            .iter()
            .take_while(move |&&(key, _)| key == hash)
            .map(|&(_, position)| {
                let position = position as usize;
                (self.first_row + position / LANGUAGES, position % LANGUAGES)
            })
    }

    #[cfg(test)]
    pub(super) fn index_bytes(&self) -> usize {
        size_of_val(&*self.rows) + size_of_val(&*self.aliases)
    }

    #[cfg(test)]
    pub(super) fn expanded_bytes(&self) -> usize {
        self.text
            .iter()
            .filter_map(LazyLock::get)
            .map(|text| text.len())
            .sum()
    }
}

#[derive(Default)]
pub(super) struct NameBuilder {
    blocks: Vec<NameBlock>,
    pending: [String; LANGUAGES],
    rows: Vec<Row>,
    aliases: Vec<(u32, u32)>,
}

impl NameBuilder {
    pub(super) fn append(
        &mut self,
        english: &str,
        labels: [Option<&str>; LANGUAGES],
        hasher: &RandomState,
    ) -> Result<(), CatalogError> {
        // Keep a whole row together, even if just one language fills its block.
        for (label, text) in labels.iter().zip(&self.pending) {
            if let Some(name) = label
                && *name != english
                && text.len() + name.len() > usize::from(u16::MAX)
            {
                self.flush()?;
                break;
            }
        }
        let mut row = Row::default();
        for (lang, label) in labels.into_iter().enumerate() {
            let text = &mut self.pending[lang];
            match label {
                None => row.missing |= 1 << lang,
                Some(name) if name == english => row.english |= 1 << lang,
                Some(name) if !name.is_empty() => {
                    let position = u32::try_from(self.rows.len() * LANGUAGES + lang)
                        .map_err(|_| CatalogError::Capacity("translated name positions"))?;
                    self.aliases.push((hasher.hash_one(name) as u32, position));
                    text.push_str(name);
                }
                _ => {}
            }
            row.ends[lang] =
                u16::try_from(text.len()).map_err(|_| CatalogError::Capacity("localized name"))?;
        }
        self.rows.push(row);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), CatalogError> {
        if self.rows.is_empty() {
            return Ok(());
        }
        let first_row = self
            .blocks
            .last()
            .map_or(0, |block| block.first_row + block.rows.len());
        self.aliases.sort_unstable();
        // Only an exact comparison or a display request needs the text. Drop
        // compressed bytes once expanded and keep stable addresses for readers.
        let mut compressor = zstd::bulk::Compressor::new(1)?;
        let mut packed: [Box<[u8]>; LANGUAGES] = Default::default();
        for (out, text) in packed.iter_mut().zip(&mut self.pending) {
            *out = compressor.compress(text.as_bytes())?.into_boxed_slice();
            text.clear();
        }
        let text = packed.map(|block| {
            Text::new(Box::new(move || {
                let bytes = zstd::bulk::decompress(&block, usize::from(u16::MAX))
                    .expect("in-memory snapshot names");
                String::from_utf8(bytes)
                    .expect("UTF-8 snapshot names")
                    .into_boxed_str()
            }))
        });
        self.blocks.push(NameBlock {
            first_row,
            text,
            rows: std::mem::take(&mut self.rows).into_boxed_slice(),
            aliases: std::mem::take(&mut self.aliases).into_boxed_slice(),
        });
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<Vec<NameBlock>, CatalogError> {
        self.flush()?;
        Ok(self.blocks)
    }
}

#[cfg(test)]
mod tests {
    use super::super::NameIndex;
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_hash_collision_does_not_resolve_a_different_translation() {
        let mut index = NameIndex::english_only([("Kestrel".into(), 602)].into());
        let names = Arc::get_mut(&mut index.names).unwrap();
        let mut builder = NameBuilder::default();
        builder
            .append(
                "Kestrel",
                [None, Some(""), Some("Kestrel"), None, Some("茶隼级")],
                &names.hasher,
            )
            .unwrap();
        names.text = builder.finish().unwrap();
        assert_eq!(names.translated(0, 0), None);
        assert_eq!(names.translated(0, 1), Some(""));
        assert_eq!(names.translated(0, 2), Some("Kestrel"));
        // Force a collision without depending on a particular session seed.
        let typo = "茶隼级?";
        names.text[0].aliases[0].0 = names.hasher.hash_one(typo) as u32;
        assert_eq!(index.resolve(typo), Ok(None));
    }
}
