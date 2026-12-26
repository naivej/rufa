//! Raw catalog search is a literal substring search in type ID order.
//! Cache positions before publication, category, group or page selection.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock, Weak},
};

use memchr::memmem;

use super::Issue;

const MAX_ACTIVE: usize = 8;
const MAX_RECENT: usize = 8;

#[derive(Default)]
pub(super) struct TranslatedSearch {
    translations: Mutex<Translations>,
    matches: MatchCache,
}

#[derive(Default)]
struct Translations {
    // Weak entries let overlapping requests join an active reader, even if a
    // different language finishes between them. Only the last use stays warm.
    active: [Weak<OnceLock<Names>>; 5],
    recent: Option<Arc<OnceLock<Names>>>,
}

pub(super) struct EnglishSearch {
    names: Names,
    matches: MatchCache,
}

struct Names {
    text: Box<[u8]>,
    ends: Box<[u32]>,
}

// Keep the small sets of matching positions independently of the much
// larger folded language indexes. Overlapping requests share the scan.
#[derive(Default)]
pub(super) struct MatchCache(Mutex<Queries>);

#[derive(Default)]
struct Queries {
    // A failed initializer must not keep a slot alive after its callers leave.
    active: Vec<Weak<Query>>,
    recent: VecDeque<Arc<Query>>,
}

struct Query {
    language: Option<usize>,
    needle: String,
    positions: OnceLock<Arc<[usize]>>,
}

impl Query {
    fn matches(&self, language: Option<usize>, needle: &str) -> bool {
        self.language == language && self.needle == needle
    }
}

impl Queries {
    fn start_or_join(
        &mut self,
        language: Option<usize>,
        needle: String,
    ) -> Result<Arc<Query>, Issue> {
        if let Some(running) = self
            .active
            .iter()
            .filter_map(Weak::upgrade)
            .find(|q| q.matches(language, &needle))
        {
            return Ok(running);
        }
        self.active.retain(|q| q.strong_count() > 0);
        if self.active.len() == MAX_ACTIVE {
            return Err(Issue::new(
                "resource_limit",
                "text",
                "This catalog view is busy. Retry after a search completes.",
                true,
            ));
        }
        let query = Arc::new(Query {
            language,
            needle,
            positions: OnceLock::new(),
        });
        self.active.push(Arc::downgrade(&query));
        Ok(query)
    }
}

impl MatchCache {
    pub(super) fn find(
        &self,
        language: Option<usize>,
        needle: String,
        scan: impl FnOnce(&str) -> Arc<[usize]>,
    ) -> Result<Arc<[usize]>, Issue> {
        let query = {
            let mut cache = self.0.lock().expect("raw catalog matches");
            let same = |q: &Arc<Query>| q.matches(language, &needle);
            if let Some(pos) = cache.recent.iter().position(same) {
                let query = cache.recent.remove(pos).unwrap();
                let matches = Arc::clone(query.positions.get().expect("completed scan"));
                cache.recent.push_front(query);
                return Ok(matches);
            }
            cache.start_or_join(language, needle)?
        };
        let result = Arc::clone(query.positions.get_or_init(|| scan(&query.needle)));
        // Only the first returning subscriber publishes this result. A later
        // subscriber cannot resurrect an evicted answer or replace a new scan.
        let mut cache = self.0.lock().expect("raw catalog matches");
        if let Some(pos) = cache
            .active
            .iter()
            .position(|q| q.as_ptr() == Arc::as_ptr(&query))
        {
            cache.active.swap_remove(pos);
            cache.recent.push_front(query);
            cache.recent.truncate(MAX_RECENT);
        }
        Ok(result)
    }
}

impl EnglishSearch {
    #[cfg(test)]
    pub(super) fn query_count(&self) -> usize {
        self.matches.0.lock().unwrap().recent.len()
    }

    pub(super) fn new<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        Self {
            names: Names::new(names.map(Some)),
            matches: MatchCache::default(),
        }
    }

    pub(super) fn name(&self, index: usize) -> &str {
        self.names.name(index)
    }

    pub(super) fn find(&self, text: &str) -> Result<Arc<[usize]>, Issue> {
        self.matches
            .find(None, text.to_lowercase(), |needle| self.names.scan(needle))
    }
}

impl TranslatedSearch {
    pub(super) fn find<'a>(
        &self,
        index: usize,
        text: &str,
        names: impl Iterator<Item = Option<&'a str>>,
    ) -> Result<Arc<[usize]>, Issue> {
        self.matches
            .find(Some(index), text.to_lowercase(), |needle| {
                let slot = {
                    let mut translations = self.translations.lock().expect("raw catalog language");
                    let active = &mut translations.active[index];
                    active.upgrade().unwrap_or_else(|| {
                        let slot = Arc::default();
                        *active = Arc::downgrade(&slot);
                        slot
                    })
                };
                let result = slot.get_or_init(|| Names::new(names)).scan(needle);
                self.translations
                    .lock()
                    .expect("raw catalog language")
                    .recent = Some(slot);
                result
            })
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
        }
    }

    fn name(&self, index: usize) -> &str {
        let start = if index == 0 {
            0
        } else {
            self.ends[index - 1] as usize
        };
        let end = self.ends[index] as usize - 1;
        std::str::from_utf8(&self.text[start..end]).expect("catalog name")
    }

    fn scan(&self, needle: &str) -> Arc<[usize]> {
        let finder = memmem::Finder::new(needle);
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
        matches.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn full_catalog_scan_budget_keeps_hits_and_releases_capacity_for_retries() {
        for language in [None, Some(0), Some(4)] {
            let cache = MatchCache::default();
            let ready = cache
                .find(language, "ready".into(), |_| Arc::from([19]))
                .unwrap();
            let (cached, rejected, joined) = std::thread::scope(|scope| {
                let mut workers = Vec::new();
                for index in 0..8 {
                    let cache = &cache;
                    let (start, entered) = std::sync::mpsc::channel();
                    let (release, wait) = std::sync::mpsc::channel::<()>();
                    scope.spawn(move || {
                        cache
                            .find(language, format!("query{index}"), |_| {
                                start.send(()).unwrap();
                                let _ = wait.recv();
                                Arc::from([index])
                            })
                            .unwrap();
                    });
                    entered.recv().unwrap();
                    workers.push(release);
                }
                let hit = cache.find(language, "ready".into(), |_| Arc::from([]));
                let denied = cache.find(language, "deferred".into(), |_| Arc::from([42]));
                // Hold each subscription while the worker is blocked, independent
                // of thread scheduling. Every one must see the original answer.
                let joined: Vec<_> = (0..8)
                    .map(|index| {
                        cache
                            .0
                            .lock()
                            .unwrap()
                            .start_or_join(language, format!("query{index}"))
                            .unwrap()
                    })
                    .collect();
                drop(workers);
                (hit, denied, joined)
            });
            for (index, query) in joined.iter().enumerate() {
                assert_eq!(&**query.positions.get().unwrap(), &[index]);
            }
            assert!(Arc::ptr_eq(&ready, &cached.unwrap()));
            let error = rejected.unwrap_err();
            assert_eq!(error.code, "resource_limit");
            assert!(error.retryable);
            let retry = cache
                .find(language, "deferred".into(), |_| Arc::from([42]))
                .unwrap();
            assert_eq!(&*retry, &[42]);
        }
    }

    #[test]
    fn active_scans_survive_churn_in_the_completed_result_cache() {
        for other in [8, 9, 20] {
            let cache = MatchCache::default();
            let slow = cache
                .find(None, "slow".into(), |_| {
                    for i in 0..other {
                        cache
                            .find(None, format!("fast{i}"), |_| Arc::from([i]))
                            .unwrap();
                    }
                    Arc::from([42])
                })
                .unwrap();
            let recent = cache
                .find(None, "slow".into(), |_| {
                    panic!("lost the last completed scan")
                })
                .unwrap();
            assert!(Arc::ptr_eq(&slow, &recent));
            assert_eq!(cache.0.lock().unwrap().recent.len(), 8);
        }
    }

    #[test]
    fn repeated_queries_share_positions_across_language_switches() {
        let search = TranslatedSearch::default();
        let mut hits = Vec::new();
        for lang in 0..5 {
            let names = (0..6).map(|i| (i == lang).then_some("Shield"));
            let matches = search.find(lang, "SHIELD", names).unwrap();
            assert_eq!(&*matches, &[lang]);
            hits.push(matches);
        }
        for (lang, positions) in hits.iter().enumerate().rev() {
            let names =
                std::iter::once_with(|| panic!("rebuilt language {lang} for a cached page"));
            let matches = search.find(lang, "shield", names).unwrap();
            assert!(Arc::ptr_eq(positions, &matches));
        }
    }

    #[test]
    fn a_language_switch_retains_only_eight_recent_queries_and_one_name_index() {
        let search = TranslatedSearch::default();
        let query = |i: usize| {
            search
                .find(i % 5, &format!("word{i}"), std::iter::once(Some("word1")))
                .unwrap()
        };
        let first = query(0);
        let second = query(1);
        for i in 2..8 {
            query(i);
        }
        assert!(Arc::ptr_eq(&first, &query(0)));
        query(8);
        assert!(!Arc::ptr_eq(&second, &query(1)));
        assert!(Arc::ptr_eq(&first, &query(0)));
        let active = &search.translations.lock().unwrap().active;
        assert_eq!(
            active
                .iter()
                .filter(|slot| slot.upgrade().is_some())
                .count(),
            1
        );
    }

    #[test]
    fn switching_languages_does_not_discard_an_in_progress_search_index() {
        let catalog = TranslatedSearch::default();
        let started = Barrier::new(2);
        let finish = Barrier::new(2);
        std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                let names = std::iter::once_with(|| {
                    started.wait();
                    finish.wait();
                    Some("щит")
                });
                catalog.find(0, "щит", names).unwrap()
            });
            started.wait();
            let other = catalog
                .find(1, "bou", [Some("bouclier")].into_iter())
                .unwrap();
            let again = scope.spawn(|| catalog.find(0, "щит", [Some("щит")].into_iter()).unwrap());
            finish.wait();
            let a = first.join().unwrap();
            let b = again.join().unwrap();
            let other_word = catalog
                .find(0, "щи", std::iter::once_with(|| panic!("rebuilt names")))
                .unwrap();
            assert_eq!(&*other_word, &[0]);
            assert_eq!(&*other, &[0]);
            assert_eq!(&*a, &[0]);
            assert!(
                Arc::ptr_eq(&a, &b),
                "one matching set across overlapping languages"
            );
        });
    }
}
