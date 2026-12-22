use std::{collections::BTreeSet, env, fs, path::PathBuf};

use refine_core::{FitId, ItemId, ModuleState, SecZone, SecZoneCorruption, SkillLevel, SolOwned};
use serde::Deserialize;

use super::{RefineEvaluator, add_module, item_id};
use crate::{Fit, Scenario, SystemSecurity, refine_data, refine_tank};

pub(super) fn prepare_ship(
    evaluator: &RefineEvaluator,
    fit: &Fit,
    scenario: &Scenario,
) -> (SolOwned, FitId, Vec<ItemId>) {
    assert_eq!(scenario.system_security, SystemSecurity::Hisec);
    let mut sol = SolOwned::new_with_pyfa_compatibility(evaluator.source.raw());
    sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
    let mut native = sol.add_fit();
    native.set_ship(item_id(fit.ship_type_id), None, None);
    native.set_character(item_id(refine_data::LOCAL_CHARACTER));
    for &skill in &evaluator.skills {
        let level = scenario
            .pilot
            .skill_levels
            .get(&skill)
            .copied()
            .unwrap_or(scenario.pilot.default_skill_level);
        native
            .add_skill(
                item_id(skill),
                SkillLevel::from_i32_checked(i32::from(level)).unwrap(),
            )
            .unwrap();
    }
    let mut occupied = BTreeSet::new();
    let mut modules = Vec::new();
    for (index, module) in fit.modules.iter().enumerate() {
        let (_, id) = add_module(
            &mut native,
            index,
            module,
            &mut occupied,
            true,
            false,
            evaluator.catalog_modules.get(&module.type_id).copied(),
        )
        .unwrap();
        modules.push(id);
    }
    let fit_id = native.get_fit_id();
    (sol, fit_id, modules)
}

#[derive(Deserialize)]
struct RuptureCase {
    fit: Fit,
    scenario: Scenario,
    controls: Vec<Control>,
}

#[derive(Deserialize)]
struct Control {
    state: crate::ModuleState,
    damage_pattern: [f64; 4],
    armor_resonance: refine_tank::Resonance,
    repair: f64,
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and parity inputs"]
fn reactive_hardener_and_local_repair_follow_incoming_damage_and_state() {
    let directory = PathBuf::from(
        env::var_os("RUFA_REFINE_PARITY_INPUTS").expect("set RUFA_REFINE_PARITY_INPUTS"),
    );
    let case: RuptureCase =
        serde_json::from_slice(&fs::read(directory.join("pyfa-reactive-armor.json")).unwrap())
            .unwrap();
    let database = env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
    let evaluator = RefineEvaluator::open_catalog(database).unwrap();
    let (mut sol, fit_id, modules) = prepare_ship(&evaluator, &case.fit, &case.scenario);
    let hardener = case
        .fit
        .modules
        .iter()
        .position(|module| module.type_id == 4403)
        .unwrap();
    assert_eq!(case.controls.len(), 4);
    for control in case.controls {
        let state = match control.state {
            crate::ModuleState::Active => ModuleState::Active,
            crate::ModuleState::Online => ModuleState::Online,
            other => panic!("unexpected hardener state {other:?}"),
        };
        sol.get_module(&modules[hardener]).unwrap().set_state(state);
        sol.set_default_incoming_dps(refine_tank::damage_profile(control.damage_pattern).unwrap());
        let mut fit = sol.get_fit(&fit_id).unwrap();
        let mut stats = fit.stats();
        let (_, resonance) = refine_tank::hp_and_resonance(&mut stats).unwrap();
        let repair = refine_tank::effective_repair(
            &mut stats,
            control.damage_pattern,
            refine_tank::RepairLayer::Armor,
        )
        .unwrap();
        let actual = resonance.armor;
        let expected = control.armor_resonance;
        for (field, actual, expected) in [
            ("em", actual.em, expected.em),
            ("thermal", actual.thermal, expected.thermal),
            ("kinetic", actual.kinetic, expected.kinetic),
            ("explosive", actual.explosive, expected.explosive),
            ("effective local repair", repair, control.repair),
        ] {
            assert!(
                (actual - expected).abs() <= 1e-8_f64.max(1e-9 * expected.abs()),
                "{state:?} {:?} {field}: expected {expected}, got {actual}",
                control.damage_pattern
            );
        }
    }
}
