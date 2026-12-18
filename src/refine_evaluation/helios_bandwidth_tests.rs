use std::{env, fs, path::PathBuf};

use refine_core::{
    FitId, ItemCommon, ItemId, MinionState,
    OptionExt::Enabled,
    SolOwned,
    stats::StatCtlAffectors,
    val::{ValKind, ValOptions, ValResult},
};
use serde_json::{Value, json};

use crate::{EvaluationEngine, Fit, Resource, Scenario};

use super::{RefineEvaluator, fitted_ship_tests::prepare_ship, item_id};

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
    let (mut sol, native_fit_id, _) = prepare_ship(evaluator, fit, scenario);
    let mut native = sol.get_fit(&native_fit_id).unwrap();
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

// Compare the fast and verbose native validators across the stowed, toggled
// and restored states exercised by the pinned Pyfa command pilots.
#[test]
#[ignore = "requires the pinned Pyfa eve.db and activation fixture"]
fn catalog_helios_bandwidth_matches_pinned_pyfa_toggle_states() {
    let fixtures = env::var_os("RUFA_FIXTURES").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures"),
        PathBuf::from,
    );
    let recorded =
        fs::read_to_string(fixtures.join("expected").join("activation-mechanics.jsonl")).unwrap();
    let case = recorded
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|row| row["id"] == "helios-travel-activation")
        .expect("missing Helios fixture");
    let inputs = &case["inputs"];
    let scenario: Scenario = serde_json::from_value(inputs["scenario"].clone()).unwrap();
    let eve_db = env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB to the pinned Pyfa eve.db");
    let evaluator = RefineEvaluator::open_catalog(eve_db).unwrap();
    let potential_options = ValOptions::new(false)
        .with_override(ValKind::DroneBandwidthPotential, Enabled)
        .with_override(ValKind::UnlaunchableDroneBandwidth, Enabled);
    let validation_options = potential_options
        .clone()
        .with_override(ValKind::DroneBandwidthCurrent, Enabled);
    let offline = &case["expected"]["stabilizer_offline"];
    let potential_total = offline["drone_toggle"]["before"]["resources"][BANDWIDTH][1]
        .as_f64()
        .unwrap();
    assert!(offline["drone_release_limit"].as_u64().unwrap() > 0);
    let drone_used = case["expected"]["empty_bare"]["drone_toggle"]["after"]["resources"]
        [BANDWIDTH][0]
        .as_f64()
        .unwrap();
    for (control, recorded_toggle) in [
        ("empty_bare", true),
        ("stabilizer_offline", true),
        ("stabilizer_online", true),
        ("nullifier_online", false),
        ("nullifier_active", false),
        ("combined_online", false),
        ("combined_active", false),
    ] {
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
        let control_expected = &case["expected"][control];
        let total = control_expected["bandwidth_mbit_s"].as_f64().unwrap();
        let toggle = &control_expected["drone_toggle"];
        if recorded_toggle {
            assert_eq!(toggle["do_succeeded"], true, "{control} toggle");
            assert_eq!(toggle["undo_succeeded"], true, "{control} undo");
            assert_eq!(toggle["undone"], toggle["before"], "{control} undo");
        }
        let (mut sol, native_fit_id, drone_id) = prepare_native(&evaluator, &fit, &scenario);

        for (phase, active) in [("before", 0), ("after", 1), ("undone", 0)] {
            let context = format!("{control}/{phase}");
            let used = drone_used * f64::from(active);
            let over_bandwidth = used > total;
            let issues = if over_bandwidth {
                vec![BANDWIDTH]
            } else {
                Vec::new()
            };
            if recorded_toggle {
                let recorded = &toggle[phase];
                assert_eq!(recorded["active_quantity"], active, "{context}");
                assert_eq!(
                    recorded["resources"][BANDWIDTH],
                    json!([used, total]),
                    "{context}"
                );
                assert_eq!(recorded["fitting_issues"], json!(issues), "{context}");
            }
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
            let actual = result.resources[&Resource::DroneBandwidthMbitPerS];
            bandwidth_matches(actual[0], used, &context);
            bandwidth_matches(actual[1], total, &context);
            assert_eq!(result.fitting_issues, issues, "{context}: fitting issues");

            let state = if active == 0 {
                MinionState::InBay
            } else {
                MinionState::Engaging
            };
            sol.get_drone(&drone_id).unwrap().set_state(state);
            let mut native = sol.get_fit(&native_fit_id).unwrap();
            let potential = native
                .stats()
                .get_stat_drone_bandwidth(StatCtlAffectors::Offline);
            bandwidth_matches(potential.used.into_f64(), used, &context);
            bandwidth_matches(
                potential.output.unwrap().into_f64(),
                potential_total,
                &context,
            );
            let stat = native
                .stats()
                .get_stat_drone_bandwidth(StatCtlAffectors::Unmodified);
            bandwidth_matches(stat.used.into_f64(), used, &context);
            bandwidth_matches(stat.output.unwrap().into_f64(), total, &context);
            assert_eq!(
                native.validate_fast(&validation_options),
                !over_bandwidth,
                "{context}: fast current validation"
            );
            assert!(
                native.validate_fast(&potential_options),
                "{context}: fast potential validation"
            );
            let validation = native.validate_verbose(&validation_options);
            // Native active-load validation must track the same overage as
            // the normalized Pyfa resource issue for these revisions.
            match (over_bandwidth, validation.drone_bandwidth_current) {
                (false, ValResult::Passed) => (),
                (true, ValResult::Failed(failure)) => {
                    bandwidth_matches(failure.used.into_f64(), used, &context);
                    bandwidth_matches(failure.max.unwrap().into_f64(), total, &context);
                    let [user] = failure.users.as_slice() else {
                        panic!("{context}: expected one bandwidth user")
                    };
                    assert_eq!(user.item_id, drone_id, "{context}: over-bandwidth drone");
                    bandwidth_matches(user.used.into_f64(), drone_used, &context);
                }
                _ => panic!("{context}: wrong active drone bandwidth validation"),
            }
            // Disabling the bandwidth reducer in Pyfa lets the same drone launch.
            assert!(
                matches!(validation.drone_bandwidth_potential, ValResult::Passed),
                "{context}: wrong potential bandwidth validation"
            );
            assert!(
                matches!(validation.unlaunchable_drone_bandwidth, ValResult::Passed),
                "{context}: wrong unlaunchable drone bandwidth validation"
            );
            let restored = native
                .stats()
                .get_stat_drone_bandwidth(StatCtlAffectors::Unmodified);
            bandwidth_matches(restored.output.unwrap().into_f64(), total, &context);
        }
    }
}
