//! Raw catalog search is a literal substring search in type ID order.
//! Cache positions before publication, category, group or page selection.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock, Weak},
};

use memchr::memmem;

use super::catalog_browse::GameDataLanguage;

pub(super) struct RawSearch {
    english: Names,
    translations: Mutex<Translations>,
}

#[derive(Default)]
struct Translations {
    // Weak entries let overlapping requests join an active reader, even if a
    // different language finishes between them. Only the last use stays warm.
    active: [Weak<OnceLock<Names>>; 5],
    recent: Option<Arc<OnceLock<Names>>>,
}

struct Names {
    text: Box<[u8]>,
    ends: Box<[u32]>,
    recent: Mutex<VecDeque<(String, Arc<[usize]>)>>,
}

impl RawSearch {
    pub(super) fn new<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        Self {
            english: Names::new(names.map(Some)),
            translations: Mutex::default(),
        }
    }

    pub(super) fn english(&self, index: usize) -> &str {
        let start = if index == 0 {
            0
        } else {
            self.english.ends[index - 1] as usize
        };
        let end = self.english.ends[index] as usize - 1;
        std::str::from_utf8(&self.english.text[start..end]).expect("catalog name")
    }

    pub(super) fn find_english(&self, text: &str) -> Arc<[usize]> {
        self.english.find(text.to_lowercase())
    }

    pub(super) fn find<'a>(
        &self,
        language: GameDataLanguage,
        text: &str,
        names: impl Iterator<Item = Option<&'a str>>,
    ) -> Arc<[usize]> {
        let Some(index) = language.translation_index() else {
            return self.find_english(text);
        };
        let slot = {
            let mut translations = self.translations.lock().expect("raw catalog language");
            let active = &mut translations.active[index];
            active.upgrade().unwrap_or_else(|| {
                let slot = Arc::default();
                *active = Arc::downgrade(&slot);
                slot
            })
        };
        let result = slot
            .get_or_init(|| Names::new(names))
            .find(text.to_lowercase());
        self.translations
            .lock()
            .expect("raw catalog language")
            .recent = Some(slot);
        result
    }
}

impl Names {
    fn new<'a>(names: impl Iterator<Item = Option<&'a str>>) -> Self {
        let mut text = Vec::new();
        let mut ends = Vec::new();
        for name in names {
            if let Some(name) = name {
                text.extend_from_slice(name.to_lowercase().as_bytes());
            }
            // No UTF-8 search string can cross this boundary, even one containing NUL.
            text.push(0xff);
            ends.push(u32::try_from(text.len()).expect("pinned name bytes"));
        }
        Self {
            text: text.into_boxed_slice(),
            ends: ends.into_boxed_slice(),
            recent: Mutex::default(),
        }
    }

    fn find(&self, needle: String) -> Arc<[usize]> {
        let mut recent = self.recent.lock().expect("raw catalog matches");
        if let Some((_, matches)) = recent.iter().find(|(key, _)| key == &needle) {
            return Arc::clone(matches);
        }
        let finder = memmem::Finder::new(&needle);
        let mut matches = Vec::new();
        let mut start = 0;
        while let Some(position) = finder.find(&self.text[start..]) {
            let index = self
                .ends
                .partition_point(|&end| end as usize <= start + position);
            matches.push(index);
            // A matching item appears once, however many times it contains the text.
            start = self.ends[index] as usize;
        }
        let matches = Arc::<[usize]>::from(matches);
        recent.push_front((needle, Arc::clone(&matches)));
        recent.truncate(8);
        matches
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn switching_languages_does_not_discard_an_in_progress_search_index() {
        let catalog = RawSearch::new(["shield"].into_iter());
        let started = Barrier::new(2);
        let finish = Barrier::new(2);
        std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                let names = std::iter::once_with(|| {
                    started.wait();
                    finish.wait();
                    Some("щит")
                });
                catalog.find(GameDataLanguage::Ru, "щит", names)
            });
            started.wait();
            let other = catalog.find(GameDataLanguage::Fr, "bou", [Some("bouclier")].into_iter());
            let again = scope
                .spawn(|| catalog.find(GameDataLanguage::Ru, "щит", [Some("щит")].into_iter()));
            finish.wait();
            let a = first.join().unwrap();
            let b = again.join().unwrap();
            assert_eq!(&*other, &[0]);
            assert_eq!(&*a, &[0]);
            assert!(
                Arc::ptr_eq(&a, &b),
                "one matching set across overlapping languages"
            );
        });
    }
}
