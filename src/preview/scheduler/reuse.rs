//! Reuse a more detailed result only when it contains the complete requested
//! answer. A failed superset must never turn a supported request into an error.

use std::sync::Arc;

use super::{ComparisonMetrics, Key, MAX_CACHED_RESULTS, MetricKey, Product, State};
use crate::{CapacitorEvaluation, CapacitorTrace};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) struct Window {
    start: u64,
    end: u64,
}

impl From<CapacitorTrace> for Window {
    fn from(trace: CapacitorTrace) -> Self {
        Self {
            start: trace.starting_cap_gj.to_bits(),
            end: trace.through_s.to_bits(),
        }
    }
}

impl Window {
    fn covers(self, wanted: Self) -> bool {
        self.start == wanted.start
            && (0.0..=f64::from_bits(self.end)).contains(&f64::from_bits(wanted.end))
    }
}

impl MetricKey {
    pub(super) fn accepts_superset(self) -> bool {
        matches!(
            self,
            Self::BoosterEffects {
                include_fitted_boosters: false
            } | Self::Capacitor { .. }
        )
    }

    fn covers(self, wanted: Self) -> bool {
        match (self, wanted) {
            (
                Self::BoosterEffects {
                    include_fitted_boosters: true,
                },
                Self::BoosterEffects {
                    include_fitted_boosters: false,
                },
            ) => true,
            (
                Self::Capacitor {
                    setup,
                    window: Some(long),
                },
                Self::Capacitor {
                    setup: requested,
                    window,
                },
            ) => {
                // Refine computes the full-charge summary independently of trace start.
                setup == requested && window.is_none_or(|short| long.covers(short))
            }
            _ => false,
        }
    }

    pub(super) fn project(self, value: &ComparisonMetrics) -> Arc<ComparisonMetrics> {
        use ComparisonMetrics as Metrics;
        Arc::new(match (self, value) {
            (Self::BoosterEffects { .. }, Metrics::FittedBoosterEffects(value)) => {
                Metrics::BoosterEffects(Box::new(value.metrics.clone()))
            }
            (Self::BoosterEffects { .. }, Metrics::FittedBoosterTurret(value)) => {
                Metrics::BoosterTurret(value.metrics.clone())
            }
            (Self::Capacitor { window, .. }, Metrics::Capacitor(value)) => {
                Metrics::Capacitor(CapacitorEvaluation {
                    outcome: value.outcome.clone(),
                    events: window.map(|window| {
                        let events = value
                            .events
                            .as_ref()
                            .expect("covering simulation includes events");
                        let end = f64::from_bits(window.end);
                        let count = events.partition_point(|(seconds, _)| *seconds <= end);
                        events[..count].to_vec()
                    }),
                    nosferatu: value.nosferatu.clone(),
                })
            }
            _ => unreachable!("only covering results are projected"),
        })
    }
}

impl Key {
    fn covers(self, wanted: Self) -> bool {
        matches!((self, wanted), (Self::Fit(fit, pilot, metrics), Self::Fit(other, who, requested))
                 if fit == other && pilot == who && metrics.covers(requested))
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

impl State {
    pub(super) fn touch(&mut self, index: usize) -> Product {
        let item = self.cache.remove(index).unwrap();
        let result = item.1.clone();
        self.cache.push_back(item);
        result
    }

    pub(super) fn lookup(&mut self, key: Key, allow_superset: bool) -> (Key, Option<usize>) {
        if let Some(index) = self.cache.iter().position(|(cached, _)| *cached == key) {
            if self.cache[index].1.system_failed() == Some(true) {
                // A panicking statistics reader invalidates this Refine state.
                // Rebuild through the ordinary queue on the next request.
                self.cache.remove(index);
            } else {
                return (key, Some(index));
            }
        }
        if !allow_superset || self.entries.contains_key(&key) {
            return (key, None);
        }
        if let Some(index) = self
            .cache
            .iter()
            .rposition(|(candidate, _)| candidate.covers(key))
        {
            return (self.cache[index].0, Some(index));
        }
        let pending = self.entries.keys().find(|candidate| candidate.covers(key));
        (pending.copied().unwrap_or(key), None)
    }

    pub(super) fn remember(&mut self, key: Key, value: Product) {
        // Overlapping traces can also finish out of order. Keep at most one
        // successful window per starting charge, regardless of finish order.
        if matches!(key, Key::Fit(_, _, MetricKey::Capacitor { .. })) {
            if self.cache.iter().any(|(cached, _)| cached.covers(key)) {
                return;
            }
            self.cache.retain(|(cached, _)| !key.covers(*cached));
        }
        // Keep the same limit for fitted systems across all plot families.
        const MAX_SYSTEMS: usize = 8;
        if value.system_failed().is_some()
            && let Some((index, _)) = self
                .cache
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, (_, item))| item.system_failed().is_some())
                .nth(MAX_SYSTEMS - 1)
        {
            self.cache.remove(index);
        }
        self.cache.push_back((key, value));
        if self.cache.len() > MAX_CACHED_RESULTS {
            self.cache.pop_front();
        }
    }
}
