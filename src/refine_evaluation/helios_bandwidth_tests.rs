use std::{collections::BTreeSet, env, fs, path::PathBuf};

use refine_core::{
    FitId, ItemCommon, ItemId, MinionState,
    OptionExt::Enabled,
    SecZone, SecZoneCorruption, SkillLevel, SolOwned,
    val::{ValItemStatus, ValOptions, ValResult},
};
use serde_json::{Value, json};

use crate::{EvaluationEngine, Fit, Resource, Scenario, refine_data};

use super::{RefineEvaluator, add_module, item_id};

const BANDWIDTH: &str = "drone_bandwidth_mbit_per_s";

fn bandwidth_matches(actual: f64, expected: f64, context: &str) {
    assert!(
        (actual - expected).abs() <= 1e-8_f64.max(1e-9 * actual.abs().max(expected.abs())),
        "{context}: {BANDWIDTH} expected {expected}, got {actual}"
    );
}

fn prepare_native(
    evaluator: &RefineEvaluator,
    fit: &Fit,
    scenario: &Scenario,
) -> (SolOwned, FitId, ItemId) {
    let mut sol = SolOwned::new_with_pyfa_compatibility(&evaluator.source);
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
    for (index, module) in fit.modules.iter().enumerate() {
        add_module(
            &mut native,
            index,
            module,
            &mut occupied,
            true,
            false,
            evaluator.catalog_modules.get(&module.type_id).copied(),
        )
        .unwrap();
    }
    let native_fit_id = native.get_fit_id();
    let stack = &fit.drones[0];
    assert_eq!(
        stack.quantity, 1,
        "the Helios launch-limit comparison uses a single drone"
    );
    let drone_id = native
        .add_drone(item_id(stack.type_id), MinionState::InBay, None, None)
        .get_item_id();
    (sol, native_fit_id, drone_id)
}

// Compares both native validations and the catalog response with the exact
// stowed, toggled, and restored revisions from the pinned Pyfa GUI command.
#[test]
#[ignore = "requires the pinned Pyfa eve.db and activation fixture"]
fn catalog_helios_bandwidth_matches_pinned_pyfa_toggle_states() {
    let fixtures = env::var_os("RUFA_FIXTURES").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures"),
        PathBuf::from,
    );
    let recorded =
        fs::read_to_string(fixtures.join("expected/pyfa-v2.70.0/activation-mechanics.jsonl"))
            .unwrap();
    let case = recorded
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|row| row["id"] == "helios-travel-activation")
        .expect("missing Helios fixture");
    let inputs = &case["inputs"];
    let scenario: Scenario = serde_json::from_value(inputs["scenario"].clone()).unwrap();
    let eve_db = env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB to the pinned v2.70.0 eve.db");
    let evaluator = RefineEvaluator::open_catalog(eve_db).unwrap();
    let validation_options = ValOptions::new(false)
        .with_drone_bandwidth(Enabled)
        .with_unlaunchable_drone_bandwidth(Enabled);
    for control in ["empty_bare", "stabilizer_offline", "stabilizer_online"] {
        let (group, state) = control.rsplit_once('_').unwrap();
        let modules: Vec<_> = inputs["module_controls"][group]
            .as_array()
            .unwrap()
            .iter()
            .map(|type_id| json!({"type_id": type_id, "state": state}))
            .collect();
        let mut fit: Fit = serde_json::from_value(json!({
            "ship_type_id": inputs["ship_type_id"],
            "modules": modules,
            "drones": [inputs["drone"]],
        }))
        .unwrap();
        let toggle = &case["expected"][control]["drone_toggle"];
        assert_eq!(toggle["do_succeeded"], true, "{control} toggle");
        assert_eq!(toggle["undo_succeeded"], true, "{control} undo");
        assert_eq!(toggle["undone"], toggle["before"], "{control} undo");
        assert_eq!(
            toggle["before"]["active_quantity"],
            fit.drones[0].active_quantity
        );
        assert_eq!(toggle["after"]["active_quantity"], fit.drones[0].quantity);
        let unlaunchable = case["expected"][control]["drone_release_limit"]
            .as_u64()
            .unwrap()
            == 0;
        let drone_used = toggle["after"]["resources"][BANDWIDTH][0].as_f64().unwrap();
        let (mut sol, native_fit_id, drone_id) = prepare_native(&evaluator, &fit, &scenario);

        for phase in ["before", "after", "undone"] {
            let context = format!("{control}/{phase}");
            let expected = &toggle[phase];
            let active = serde_json::from_value(expected["active_quantity"].clone()).unwrap();
            fit.drones[0].active_quantity = active;
            let result = evaluator
                .evaluate(&fit, &scenario)
                .unwrap_or_else(|error| panic!("{context}: {error}"));
            assert_eq!(
                result.resources[&Resource::DronesActive][0],
                f64::from(active),
                "{context}: active drones"
            );
            assert!(
                result
                    .modules
                    .iter()
                    .map(|module| module.state)
                    .eq(fit.modules.iter().map(|module| module.state.unwrap())),
                "{context}: effective module states"
            );
            let [used, total]: [f64; 2] =
                serde_json::from_value(expected["resources"][BANDWIDTH].clone()).unwrap();
            let actual = result.resources[&Resource::DroneBandwidthMbitPerS];
            bandwidth_matches(actual[0], used, &context);
            bandwidth_matches(actual[1], total, &context);
            let expected_issues = &expected["fitting_issues"];
            assert_eq!(
                &json!(result.fitting_issues),
                expected_issues,
                "{context}: fitting issues"
            );

            let state = if active == 0 {
                MinionState::InBay
            } else {
                MinionState::Engaging
            };
            sol.get_drone(&drone_id).unwrap().set_state(state);
            let mut native = sol.get_fit(&native_fit_id).unwrap();
            let stat = native.stats().get_stat_drone_bandwidth();
            bandwidth_matches(stat.used.into_f64(), used, &context);
            bandwidth_matches(stat.output.unwrap().into_f64(), total, &context);
            let validation = native.validate_verbose(&validation_options);
            // Native active-load validation must track the same overage as
            // the normalized Pyfa resource issue for these revisions.
            let over_bandwidth = expected_issues
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue == BANDWIDTH);
            match (over_bandwidth, validation.drone_bandwidth) {
                (false, ValResult::Passed) => (),
                (true, ValResult::Failed(failure)) => {
                    bandwidth_matches(failure.used.into_f64(), used, &context);
                    bandwidth_matches(failure.max.unwrap().into_f64(), total, &context);
                    let [user] = failure.users.as_slice() else {
                        panic!("{context}: expected one bandwidth user")
                    };
                    assert_eq!(user.item_id, drone_id, "{context}: over-bandwidth drone");
                    assert!(
                        user.status == ValItemStatus::Failed,
                        "{context}: over-bandwidth drone status"
                    );
                    bandwidth_matches(user.used.into_f64(), drone_used, &context);
                }
                _ => panic!("{context}: wrong active drone bandwidth validation"),
            }
            // Pyfa divides rounded bandwidth by rounded drone volume. For this
            // Hobgoblin I, 5 m³ and 5 Mbit/s are numerically equal. The toggle
            // can still succeed at a zero release limit.
            match (unlaunchable, validation.unlaunchable_drone_bandwidth) {
                (false, ValResult::Passed) => (),
                (true, ValResult::Failed(failure)) => {
                    bandwidth_matches(failure.max.unwrap().into_f64(), total, &context);
                    let [user] = failure.users.as_slice() else {
                        panic!("{context}: expected one unlaunchable drone")
                    };
                    assert_eq!(user.item_id, drone_id, "{context}: unlaunchable drone");
                    assert!(
                        user.status == ValItemStatus::Failed,
                        "{context}: unlaunchable drone status"
                    );
                    bandwidth_matches(user.used.into_f64(), drone_used, &context);
                }
                _ => panic!("{context}: wrong unlaunchable drone bandwidth validation"),
            }
        }
    }
}
