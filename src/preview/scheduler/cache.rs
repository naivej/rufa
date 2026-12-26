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
const REUSED_FITS: usize = MAX_FITS / 4;
const REUSED_BYTES: usize = FIT_BYTES / 4;

#[derive(Default)]
pub(super) struct Results {
    recent_fits: History,
    reused_fits: History,
    other: History,
}

#[derive(Default)]
struct History {
    entries: LinkedHashMap<Key, (Product, usize)>,
    bytes: usize,
}

impl History {
    fn remove(&mut self, key: &Key) -> Option<(Product, usize)> {
        let entry = self.entries.remove(key)?;
        self.bytes -= entry.1;
        Some(entry)
    }

    fn insert(&mut self, key: Key, value: Product, cost: usize) {
        if let Some((_, old)) = self.entries.insert(key, (value, cost)) {
            self.bytes -= old;
        }
        self.bytes += cost;
    }

    fn pop_oldest(&mut self) -> (Key, Product, usize) {
        let (key, (value, cost)) = self.entries.pop_front().expect("history over capacity");
        self.bytes -= cost;
        (key, value, cost)
    }

    fn trim(&mut self, count: usize, bytes: usize) {
        while self.entries.len() > count || self.bytes > bytes {
            self.pop_oldest();
        }
    }
}

impl Results {
    // Keep a regularly compared shortlist available across one-off scans.
    // Protect up to one batch after a second use, charging both lists to the
    // same budget. A newer shortlist can demote the old one at any time.
    fn fitting(&mut self, key: Key) -> Option<Product> {
        if let Some((value, _)) = self.reused_fits.entries.to_back(&key) {
            return Some(value.clone());
        }
        let (value, cost) = self.recent_fits.remove(&key)?;
        if cost > REUSED_BYTES {
            self.recent_fits.insert(key, value.clone(), cost);
        } else {
            self.reused_fits.insert(key, value.clone(), cost);
            while self.reused_fits.entries.len() > REUSED_FITS
                || self.reused_fits.bytes > REUSED_BYTES
            {
                let (old, value, cost) = self.reused_fits.pop_oldest();
                self.recent_fits.insert(old, value, cost);
            }
        }
        Some(value)
    }

    pub(super) fn get(&mut self, key: Key) -> Option<Product> {
        if matches!(key, Key::Fit(_, _, MetricKey::Fitting)) {
            return self.fitting(key);
        }
        let (product, _) = self.other.entries.to_back(&key)?;
        if product.failed() {
            self.other.remove(&key);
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
            if cost <= FIT_BYTES - self.reused_fits.bytes {
                self.reused_fits.remove(&key);
                self.recent_fits.insert(key, value, cost);
                self.recent_fits.trim(
                    MAX_FITS - self.reused_fits.entries.len(),
                    FIT_BYTES - self.reused_fits.bytes,
                );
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
        // Count one slot per pair of native ships. A six-ship formation
        // replaces three pair preparations, keeping the same overall bound.
        let mut used = value.system_slots();
        if used > 0 {
            let mut evict = Vec::new();
            for (old, (v, _)) in self.other.entries.iter().rev() {
                let cost = v.system_slots();
                if cost > 0 {
                    used += cost;
                    if used > MAX_SYSTEMS {
                        evict.push(*old);
                    }
                }
            }
            for old in evict {
                self.other.remove(&old);
            }
        }
        self.other.insert(key, value, cost);
        self.other.trim(MAX_OTHER, OTHER_BYTES);
    }

    #[cfg(test)]
    pub(super) fn values(&self) -> impl Iterator<Item = &Product> {
        self.recent_fits
            .entries
            .values()
            .chain(self.reused_fits.entries.values())
            .chain(self.other.entries.values())
            .map(|(p, _)| p)
    }
}

impl Product {
    fn system_slots(&self) -> usize {
        use super::graphs::Prepared;
        match self {
            Self::Formation(fleet) => fleet.participants().div_ceil(2),
            Self::Prepared(v)
                if matches!(
                    v.as_ref(),
                    Prepared::Passive(_) | Prepared::Remote(_) | Prepared::Fighters(_)
                ) =>
            {
                1
            }
            _ => 0,
        }
    }

    // A panic poisons the system and forces a fresh solve on the next request.
    fn failed(&self) -> bool {
        use super::graphs::Prepared;
        match self {
            Self::Formation(fleet) => fleet.failed(),
            Self::Prepared(v) => match v.as_ref() {
                Prepared::Passive(fit) => fit.failed(),
                Prepared::Remote(pair) => pair.failed(),
                Prepared::Fighters(pair) => pair.failed(),
                _ => false,
            },
            _ => false,
        }
    }
}
