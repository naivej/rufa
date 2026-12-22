use std::{env, fs, path::PathBuf};

use refine_core::{
    AddMode, ItemCommon, ModuleRack, ModuleState, OrderedPos, SecZone, SecZoneCorruption,
    SkillLevel, SolOwned,
};
use serde_json::Value;

use super::{RefineEvaluator, item_id};
use crate::refine_data::{KESTREL, LOCAL_CHARACTER, aid};

const LIGHT_MISSILE_LAUNCHER_I: u32 = 499;
const SCOURGE_LIGHT_MISSILE: u32 = 210;

#[test]
#[ignore = "requires the pinned Pyfa eve.db and equipment fixtures"]
fn kestrel_rack_burnout_matches_pinned_pyfa() {
    let fixtures =
        env::var_os("RUFA_FIXTURES").expect("set RUFA_FIXTURES to the fixture directory");
    let path = PathBuf::from(fixtures)
        .join("expected")
        .join("equipment-mechanics.jsonl");
    let case = fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|row| row["id"] == "kestrel-rack-burnout")
        .expect("the pinned Kestrel burnout fixture is required");
    assert_eq!(case["pilot"], "All 5");
    assert_eq!(
        case["eft"],
        format!(
            "[Kestrel, Heat]\n{}",
            "Light Missile Launcher I, Scourge Light Missile\n".repeat(3)
        )
    );
    let database = env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB to pinned Pyfa eve.db");
    let evaluator = RefineEvaluator::open_catalog(database).unwrap();
    let mut sol = SolOwned::new_with_pyfa_compatibility(evaluator.source.raw());
    sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
    let mut fit = sol.add_fit();
    let fit_id = fit.get_fit_id();
    fit.set_ship(item_id(KESTREL), None, None);
    fit.set_character(item_id(LOCAL_CHARACTER));
    for &skill in &evaluator.skills {
        fit.add_skill(item_id(skill), SkillLevel::from_i32_checked(5).unwrap())
            .unwrap();
    }
    let launchers = [0, 1, 2].map(|position| {
        let mut module = fit
            .add_module(
                ModuleRack::High,
                AddMode::Replace(OrderedPos::from_usize_checked(position).unwrap()),
                item_id(LIGHT_MISSILE_LAUNCHER_I),
                ModuleState::Active,
            )
            .unwrap();
        module.set_charge_type_id(item_id(SCOURGE_LIGHT_MISSILE));
        module.get_item_id()
    });

    let expected = &case["expected"];
    for control in ["active", "adjacent", "separated", "active"] {
        let hot = expected[control]["hot_launcher_indices"].as_array();
        for (position, launcher) in launchers.iter().enumerate() {
            let mut module = sol.get_module(launcher).unwrap();
            let overheated =
                hot.is_some_and(|positions| positions.contains(&Value::from(position)));
            module.set_state(if overheated {
                ModuleState::Overload
            } else {
                ModuleState::Active
            });
        }
        for (position, launcher) in launchers.iter().enumerate() {
            let mut module = sol.get_module(launcher).unwrap();
            assert_eq!(module.get_rack(), ModuleRack::High);
            assert_eq!(module.get_pos().into_usize(), position);
            assert_eq!(module.get_type_id(), item_id(LIGHT_MISSILE_LAUNCHER_I));
            assert_eq!(
                module.get_charge().unwrap().get_type_id(),
                item_id(SCOURGE_LIGHT_MISSILE)
            );
            let overheated =
                hot.is_some_and(|positions| positions.contains(&Value::from(position)));
            let state = module.get_state();
            let cycle_ms = module.get_attr(&aid(51)).unwrap().modified.into_f64();
            let estimator = module.get_pyfa_heat();
            if !overheated {
                assert_eq!(state, ModuleState::Active, "{control} position {position}");
                assert!((cycle_ms - 12_240.0).abs() < 1e-8);
                assert!(
                    estimator.is_none(),
                    "{control} position {position} has no Heat cell"
                );
                continue;
            }
            assert_eq!(
                state,
                ModuleState::Overload,
                "{control} position {position}"
            );
            let expected_cycle = expected[control]["cycle_ms"].as_f64().unwrap();
            assert!((cycle_ms - expected_cycle).abs() < 1e-8);
            assert!(
                estimator.is_some(),
                "{control} position {position} has heat inputs"
            );
            if position != 0 {
                continue;
            }
            let estimator = estimator.unwrap();
            for (seconds, field) in [
                (10.0, "damage_probability_at_10s"),
                (60.0, "damage_probability_at_60s"),
            ] {
                let actual = estimator.damage_probability(seconds).unwrap();
                let target = expected[control][field].as_f64().unwrap();
                assert!(
                    (actual - target).abs() < 1e-12,
                    "{control} {field}: expected {target}, got {actual}"
                );
            }
            let burnout = estimator.burnout().unwrap();
            let target_cycles = expected[control]["burn_cycles"].as_u64().unwrap();
            assert_eq!(burnout.cycles, target_cycles, "{control} cycles");
            assert!((burnout.time_s - target_cycles as f64 * expected_cycle / 1000.0).abs() < 1e-8);
            let seconds = burnout.time_s as u64;
            assert_eq!(
                expected[control]["burnout_display"],
                format!("{:02}:{:02}", seconds / 60, seconds % 60),
                "{control} Heat cell"
            );
        }
    }
    assert_eq!(expected["active_display"], "");

    for launcher in &launchers[..2] {
        sol.get_module(launcher)
            .unwrap()
            .set_state(ModuleState::Overload);
    }
    let damage_control = sol
        .get_fit(&fit_id)
        .unwrap()
        .add_module(
            ModuleRack::Low,
            AddMode::Equip,
            item_id(2046),
            ModuleState::Online,
        )
        .unwrap()
        .get_item_id();
    // The stock Kestrel still divides by thirteen slots if a rig is fitted.
    for fitted_rig in [false, true] {
        if fitted_rig {
            let mut fit = sol.get_fit(&fit_id).unwrap();
            let mut rig = fit
                .add_rig(refine_core::AddMode::Append, item_id(31788))
                .unwrap();
            assert!(rig.get_attr(&aid(1153)).unwrap().modified.into_f64() > 0.0);
        }
        for (state, p10, p60, cycles) in [
            (
                ModuleState::Online,
                0.08895365258652743,
                0.3213515795344051,
                35,
            ),
            (
                ModuleState::Offline,
                expected["adjacent"]["damage_probability_at_10s"]
                    .as_f64()
                    .unwrap(),
                expected["adjacent"]["damage_probability_at_60s"]
                    .as_f64()
                    .unwrap(),
                expected["adjacent"]["burn_cycles"].as_u64().unwrap(),
            ),
        ] {
            sol.get_module(&damage_control).unwrap().set_state(state);
            let estimator = sol
                .get_module(&launchers[0])
                .unwrap()
                .get_pyfa_heat()
                .unwrap();
            assert!(
                (estimator.damage_probability(10.0).unwrap() - p10).abs() < 1e-12,
                "rig {fitted_rig}, damage control {state:?} at 10 s"
            );
            assert!(
                (estimator.damage_probability(60.0).unwrap() - p60).abs() < 1e-12,
                "rig {fitted_rig}, damage control {state:?} at 60 s"
            );
            assert_eq!(estimator.burnout().unwrap().cycles, cycles);
        }
    }
}
