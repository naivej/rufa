//! Store comparison results by workload. A batch of quick refits should not
//! evict the fitted systems and plots that are expensive to prepare again.

use super::{ComparisonMetrics as Metrics, Key, MetricKey, Product};
use hashlink::LinkedHashMap;
use std::mem::size_of;

const MAX_FITS: usize = 512;
const MAX_OTHER: usize = 64;
const MAX_SYSTEMS: usize = 8;
pub(super) const LIMIT: usize = MAX_FITS + MAX_OTHER;

// Limit retained fitting data and variable-length samples independently.
// Opaque engine preparations have a separate hard count limit.
const FIT_BYTES: usize = 1024 * 1024;
const SAMPLE_BYTES: usize = 1024 * 1024;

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
        if cost > budget {
            return;
        }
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

    pub(super) fn remember(&mut self, key: Key, value: Product) {
        if matches!(key, Key::Fit(_, _, MetricKey::Fitting)) {
            let cost = value.fitting_bytes();
            self.fits.insert(key, value, cost, MAX_FITS, FIT_BYTES);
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
        let cost = value.sample_bytes();
        self.other.insert(key, value, cost, MAX_OTHER, SAMPLE_BYTES);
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

// Count allocated vector capacity, including spare space, without encoding a
// second copy or walking every sample while holding the scheduler lock.
fn bytes<T>(rows: &Vec<T>) -> usize {
    rows.capacity() * size_of::<T>()
}

fn optional<T>(rows: &Option<Vec<T>>) -> usize {
    rows.as_ref().map_or(0, bytes)
}

impl Product {
    fn fitting_bytes(&self) -> usize {
        let Self::Fit(result) = self else {
            return FIT_BYTES + 1;
        };
        let Metrics::Fitting(fit) = result.as_ref() else {
            return FIT_BYTES + 1;
        };
        // Estimate tree nodes, Arc and map overhead and fixed-size optional
        // readouts. The lists can vary even for fits with identical racks.
        size_of::<Key>()
            + size_of::<Metrics>()
            + 256
            + (fit.resources.len() + fit.missing_skills.len()) * 48
            + bytes(&fit.modules)
            + bytes(&fit.fitting_issues)
            + fit
                .fitting_issues
                .iter()
                .map(String::capacity)
                .sum::<usize>()
            + bytes(&fit.warp_scramblers)
            + fit.propulsion.as_ref().map_or(0, |p| bytes(&p.modules))
            + bytes(&fit.fighter_squadrons)
            + fit
                .fighter_squadrons
                .iter()
                .map(|s| bytes(&s.active_effect_ids) + bytes(&s.effective_active_effect_ids))
                .sum::<usize>()
    }

    fn sample_bytes(&self) -> usize {
        match self {
            Self::RemoteGraph(v) => bytes(&v.points),
            Self::RemoteTimeGraph(v) => bytes(&v.markers) + optional(&v.plot),
            Self::Fit(result) => match result.as_ref() {
                Metrics::Capacitor(v) => optional(&v.events),
                Metrics::Graph(v) => bytes(&v.points) + optional(&v.markers) + optional(&v.plot),
                Metrics::LockGraph(v) => bytes(&v.points),
                Metrics::EcmBurstGraph(v) => bytes(&v.points),
                Metrics::MobilityGraph(v) => bytes(&v.points),
                Metrics::EwarGraph(v) => bytes(&v.points),
                Metrics::MissileGraph(v) => bytes(&v.points),
                Metrics::TargetDamageGraph(v) => bytes(&v.points),
                Metrics::SpoolTimeGraph(v) => bytes(&v.points),
                Metrics::FighterRangeGraph(v) => bytes(&v.points) + optional(&v.plot_points),
                Metrics::MissileTargetGraph(v) => bytes(&v.markers) + optional(&v.plot),
                Metrics::MissileTimeGraph(v) => bytes(&v.markers) + optional(&v.plot),
                Metrics::WarpGraph(v) => bytes(&v.markers) + optional(&v.plot),
                Metrics::ApplicationProfile(v) => {
                    bytes(&v.markers)
                        + optional(&v.segment)
                        + optional(&v.marker_ammunition)
                        + optional(&v.transitions)
                        + optional(&v.segments)
                        + v.segments
                            .iter()
                            .flatten()
                            .map(|s| bytes(&s.points))
                            .sum::<usize>()
                }
                _ => 0,
            },
            _ => 0,
        }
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
