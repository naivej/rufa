use refine_core::{Fit as RefineFit, ItemCommon, Lender, ModuleRack};

use crate::{EvaluationError, Fit, ModuleState, PropulsionMetrics, PropulsionModule, TypeId};

const AFTERBURNER: TypeId = 439;
pub(crate) const IMPROVED_CLOAK: TypeId = 11577;
pub(crate) const CLOAKING: TypeId = 11579;
pub(crate) const CRYSTAL_ALPHA: TypeId = 20121;
pub(crate) const ROGUE_NAVIGATION: TypeId = 13237;

pub(crate) fn supports(fit: &Fit) -> bool {
    fit.unsupported_equipment(false).is_none() && supports_modules(fit)
}

pub(crate) fn check_loadout(fit: &Fit, saved_implants: bool) -> Result<(), EvaluationError> {
    let supported = if saved_implants {
        supports_modules(fit)
            && fit.unsupported_catalog_equipment(true).is_none()
            && fit.mode_type_id.is_none()
            && fit.cargo.is_empty()
            && fit.drones.is_empty()
            && fit.implants.iter().all(|implant| {
                matches!(implant.type_id, CRYSTAL_ALPHA | ROGUE_NAVIGATION)
                    && implant.active.is_some()
            })
    } else {
        supports(fit)
    };
    if supported {
        return Ok(());
    }
    Err(EvaluationError::new(
        "unsupported_propulsion_fit",
        "fit",
        "Use a Kestrel with an active 1MN Afterburner I and online Improved Cloaking Device II in the first slots of their racks, with no other fitted modules or charges.",
    ))
}

fn supports_modules(fit: &Fit) -> bool {
    if fit.ship_type_id != crate::refine_data::KESTREL || fit.modules.len() != 2 {
        return false;
    }
    let mut afterburner = false;
    let mut cloak = false;
    for module in &fit.modules {
        if module.slot_index.unwrap_or(0) != 0
            || module.charge_type_id.is_some()
            || module.mutation.is_some()
            || module.range_m.is_some()
            || module.spool.is_some()
        {
            return false;
        }
        match (module.type_id, module.state) {
            (AFTERBURNER, None | Some(ModuleState::Active)) => afterburner = true,
            (IMPROVED_CLOAK, Some(ModuleState::Online)) => cloak = true,
            _ => return false,
        }
    }
    afterburner && cloak
}

pub(crate) fn measure(fit: &mut RefineFit<'_>) -> Result<PropulsionMetrics, EvaluationError> {
    let error =
        |detail: &str| EvaluationError::new("refine_engine_error", "metrics.propulsion", detail);
    let max_speed_m_per_s = fit
        .stats()
        .get_stat_speed()
        .map_err(|failure| error(&failure.to_string()))?
        .into_f64();
    let mut modules = fit.iter_modules(ModuleRack::Mid);
    let mut afterburner = modules
        .next()
        .ok_or_else(|| error("The fitted afterburner is absent."))?;
    let cycle_ms = afterburner
        .get_attr(&crate::refine_data::aid(73))
        .map_err(|failure| error(&failure.to_string()))?
        .modified
        .into_f64();
    Ok(PropulsionMetrics {
        max_speed_m_per_s,
        modules: vec![PropulsionModule {
            type_id: AFTERBURNER,
            slot_index: afterburner.get_pos().into_usize() as u32,
            cycle_ms,
        }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FitImplant, RefineEvaluator, Scenario};

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn saved_rogue_navigation_matches_pyfa_speed_state_and_skill_requirements() {
        let db = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let db = std::path::PathBuf::from(db);
        let evaluator = RefineEvaluator::open_local(&db).unwrap();
        let skills = crate::catalog::open_verified(&db)
            .unwrap()
            .prepare(
                "SELECT typeID FROM invtypes JOIN invgroups USING(groupID) WHERE categoryID=16",
            )
            .unwrap()
            .query_map([], |row| row.get::<_, u32>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(skills.len() > 128);
        let mut scenario: Scenario = serde_json::from_value(serde_json::json!({
            "pilot": {"default_skill_level": 5, "skill_levels": {}},
            "factor_reload": false,
            "damage_pattern": [25, 25, 25, 25],
            "implant_source": "fit",
            "spool": {"kind": "spool_scale", "amount": 1},
            "system_security": "hisec"
        }))
        .unwrap();
        let mut fit: Fit = serde_json::from_value(serde_json::json!({
            "ship_type_id": 602,
            "modules": [
                {"type_id": AFTERBURNER, "state": "active", "slot_index": 0},
                {"type_id": IMPROVED_CLOAK, "state": "online", "slot_index": 0}
            ],
        }))
        .unwrap();
        // Cross full pilots, presets and implant states. Clearing the pilot must
        // undo the previous pilot's Cybernetics restriction on the same ship.
        for size in [skills.len(), 0, 129, 127, 128, 1, skills.len()] {
            scenario.pilot.skill_levels = skills
                .iter()
                .copied()
                .filter(|&id| id != 3411)
                .take(size.saturating_sub(1))
                .map(|id| (id, 5))
                .collect();
            if size > 0 {
                scenario.pilot.skill_levels.insert(3411, 1);
            }
            for (active, speed) in [
                (true, 977.802_570_908_245_7),
                (false, 949.322_884_376_937_4),
            ] {
                fit.implants = vec![FitImplant {
                    type_id: ROGUE_NAVIGATION,
                    active: Some(active),
                }];
                let result = evaluator
                    .evaluate_propulsion(&fit, &scenario, true)
                    .unwrap();
                let metrics = result.propulsion.unwrap();
                assert!(
                    (metrics.max_speed_m_per_s - speed).abs() < 1e-8,
                    "{metrics:?}"
                );
                assert_eq!(metrics.modules[0].cycle_ms, 7500.0);
                if size == 0 {
                    assert!(result.missing_skills.is_empty());
                } else {
                    assert_eq!(result.missing_skills, [(3411, [1, 2])].into());
                }
            }
        }
        assert_eq!(evaluator.systems_built(), 1);
        assert!(
            evaluator
                .evaluate_propulsion(&fit, &scenario, false)
                .is_err()
        );
    }
}
