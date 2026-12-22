//! Repeat calls through the synchronous EvaluationEngine interface have no
//! workspace or scheduler. Keep a small window of successful, owned results.
//! MCP already shares complete and in-progress work in its scheduler.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock},
};

use crate::{Evaluation, EvaluationError, Fit, Scenario};

const MAX_RECENT: usize = 16;

#[derive(Default)]
pub(super) struct Recent(Mutex<VecDeque<Arc<Entry>>>);

struct Entry {
    fit: Fit,
    scenario: Scenario,
    result: OnceLock<Result<Evaluation, EvaluationError>>,
}

impl Recent {
    pub(super) fn evaluate(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        calculate: impl FnOnce() -> Result<Evaluation, EvaluationError>,
    ) -> Result<Evaluation, EvaluationError> {
        // This is a retention budget, never an admission limit. Large inputs
        // still go through the evaluator's normal checks in their usual order.
        if !cacheable(fit, scenario) {
            return calculate();
        }
        let Some(entry) = self.entry(fit, scenario) else {
            return calculate();
        };
        let result = entry.result.get_or_init(calculate);
        if result.is_err() {
            self.0
                .lock()
                .unwrap()
                .retain(|other| !Arc::ptr_eq(other, &entry));
        }
        result.clone()
    }

    fn entry(&self, fit: &Fit, scenario: &Scenario) -> Option<Arc<Entry>> {
        let mut recent = self.0.lock().unwrap();
        let entry = if let Some(index) = recent
            .iter()
            .position(|e| e.fit == *fit && e.scenario == *scenario)
        {
            recent.remove(index).unwrap()
        } else {
            if recent.len() == MAX_RECENT {
                // Never evict active work or hold the list lock during a solve.
                // An unwound producer can leave an empty slot. The window is
                // its sole owner once all producers and waiters have left.
                let index = recent
                    .iter()
                    .rposition(|e| e.result.get().is_some() || Arc::strong_count(e) == 1)?;
                recent.remove(index);
            }
            Arc::new(Entry {
                fit: fit.clone(),
                scenario: scenario.clone(),
                result: OnceLock::new(),
            })
        };
        recent.push_front(Arc::clone(&entry));
        Some(entry)
    }
}

fn cacheable(fit: &Fit, scenario: &Scenario) -> bool {
    // The common comparison inputs have simple, bounded equipment rows.
    // Leave projected modules, custom rolls and per-module options uncached.
    fit.modules.len() <= 64
        && fit.cargo.len() <= 128
        && fit.drones.len() <= 32
        && fit.fighters.len() <= 16
        && fit.implants.len() <= 16
        && fit.boosters.len() <= 8
        && scenario.pilot.skill_levels.len() <= 128
        && scenario.projected_modules.is_empty()
        && scenario.capacitor_trace.is_none()
        && scenario
            .damage_pattern
            .iter()
            .chain([&scenario.spool.amount])
            .all(|x| x.is_finite() && x.to_bits() != (-0.0f64).to_bits())
        && fit
            .modules
            .iter()
            .all(|m| m.mutation.is_none() && m.spool.is_none() && m.range_m.is_none())
        && fit.drones.iter().all(|d| d.mutation.is_none())
        && fit.fighters.iter().all(|f| {
            f.active_effect_ids
                .as_deref()
                .is_none_or(|ids| ids.len() <= 3)
        })
        && fit
            .boosters
            .iter()
            .all(|b| b.active_side_effect_ids.len() <= 8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json};

    fn inputs() -> (Fit, Scenario) {
        let fit = from_value(json!({"ship_type_id":602})).unwrap();
        let scenario = from_value(json!({
            "pilot":{"default_skill_level":5,"skill_levels":{}},
            "damage_pattern":[25,25,25,25], "implant_source":"fit", "factor_reload":false,
            "spool":{"kind":"spool_scale","amount":1}, "system_security":"hisec"
        }))
        .unwrap();
        (fit, scenario)
    }

    #[test]
    fn active_entries_remain_shared_but_abandoned_initializers_cannot_fill_the_window() {
        let recent = Recent::default();
        let (fit, mut scenario) = inputs();
        let mut active = Vec::new();
        for i in 0..MAX_RECENT {
            scenario.target_hp = Some(i as u32);
            let shared = recent.entry(&fit, &scenario).unwrap();
            assert!(Arc::ptr_eq(
                &shared,
                &recent.entry(&fit, &scenario).unwrap()
            ));
            active.push(shared);
        }
        scenario.target_hp = None;
        assert!(recent.entry(&fit, &scenario).is_none());
        while let Some(entry) = active.pop() {
            // If a caller unwinds, OnceLock is uninitialized with no reader.
            drop(entry);
            let failure = recent.evaluate(&fit, &scenario, || {
                Err(EvaluationError::new("unavailable", "fit", "retry"))
            });
            assert_eq!(failure.unwrap_err().code, "unavailable");
            assert!(recent.0.lock().unwrap().len() < MAX_RECENT);
            for solving in &active {
                assert!(Arc::ptr_eq(
                    solving,
                    &recent.entry(&fit, &solving.scenario).unwrap()
                ));
            }
        }
    }
}
