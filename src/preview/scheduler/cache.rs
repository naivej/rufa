//! Store comparison results by workload. A batch of quick refits should not
//! evict the fitted systems and plots that are expensive to prepare again.

use super::{Key, MetricKey, Product};
use hashlink::LinkedHashMap;

const MAX_FITS: usize = 512;
const MAX_OTHER: usize = 64;
const MAX_SYSTEMS: usize = 8;
pub(super) const LIMIT: usize = MAX_FITS + MAX_OTHER;

// Budget fit and non-fit results separately, including reserved capacity.
// Opaque engine preparations have a separate hard count limit.
const FIT_BYTES: usize = 1024 * 1024;
const OTHER_BYTES: usize = 1024 * 1024;

#[derive(Default)]
pub(super) struct Results {
    fits: History,
    other: History,
}

#[derive(Default)]
struct History {
    entries: LinkedHashMap<Key, (Product, usize)>,
    bytes: usize,
}

impl History {
    fn remove(&mut self, key: &Key) {
        if let Some((_, cost)) = self.entries.remove(key) {
            self.bytes -= cost;
        }
    }

    fn insert(&mut self, key: Key, value: Product, cost: usize, limit: usize, budget: usize) {
        if let Some((_, old)) = self.entries.insert(key, (value, cost)) {
            self.bytes -= old;
        }
        self.bytes += cost;
        while self.entries.len() > limit || self.bytes > budget {
            let (_, (_, old)) = self.entries.pop_front().unwrap();
            self.bytes -= old;
        }
    }
}

impl Results {
    fn history(&mut self, key: Key) -> &mut History {
        if matches!(key, Key::Fit(_, _, MetricKey::Fitting)) {
            &mut self.fits
        } else {
            &mut self.other
        }
    }

    pub(super) fn get(&mut self, key: Key) -> Option<Product> {
        let history = self.history(key);
        let (product, _) = history.entries.to_back(&key)?;
        if product.system_failed() == Some(true) {
            history.remove(&key);
            return None;
        }
        Some(product.clone())
    }

    pub(super) fn covering(&self, key: Key) -> Option<Key> {
        self.other
            .entries
            .keys()
            .rev()
            .find(|cached| cached.covers(key))
            .copied()
    }

    pub(super) fn remember(&mut self, key: Key, value: Product, cost: usize) {
        if matches!(key, Key::Fit(_, _, MetricKey::Fitting)) {
            if cost <= FIT_BYTES {
                self.fits.insert(key, value, cost, MAX_FITS, FIT_BYTES);
            }
            return;
        }
        // An oversized result is still delivered to its subscribers. It
        // must not evict any reusable prefix or prepared system.
        if cost > OTHER_BYTES {
            return;
        }
        // Keep the longest successful trace at each starting charge even
        // when overlapping simulations finish in the opposite order.
        if matches!(key, Key::Fit(_, _, MetricKey::Capacitor { .. })) {
            if self.covering(key).is_some() {
                return;
            }
            let history = &mut self.other;
            history.entries.retain(|cached, (_, cost)| {
                if key.covers(*cached) {
                    history.bytes -= *cost;
                    return false;
                }
                true
            });
        }
        if value.system_failed().is_some()
            && let Some((&old, _)) = self
                .other
                .entries
                .iter()
                .rev()
                .filter(|(_, (v, _))| v.system_failed().is_some())
                .nth(MAX_SYSTEMS - 1)
        {
            self.other.remove(&old);
        }
        self.other.insert(key, value, cost, MAX_OTHER, OTHER_BYTES);
    }

    #[cfg(test)]
    pub(super) fn values(&self) -> impl Iterator<Item = &Product> {
        self.fits
            .entries
            .values()
            .chain(self.other.entries.values())
            .map(|(p, _)| p)
    }
}

impl Product {
    // Some preparations keep a complete Refine system behind a lock.
    // A panic poisons the system and forces a fresh solve on the next request.
    fn system_failed(&self) -> Option<bool> {
        use super::graphs::Prepared;
        let Self::Prepared(setup) = self else {
            return None;
        };
        match setup.as_ref() {
            Prepared::Passive(fit) => Some(fit.failed()),
            Prepared::Remote(pair) => Some(pair.failed()),
            Prepared::Fighters(pair) => Some(pair.failed()),
            _ => None,
        }
    }
}
