use std::{env, fs, path::PathBuf};

use refine_core::{
    AddMode, Fit as NativeFit, ItemCommon, MinionState, ModuleRack, ModuleState,
    OptionExt::Enabled,
    SecZone, SecZoneCorruption, SkillLevel, SolOwned,
    val::{ValKind, ValOptions, ValResult},
};
use serde_json::Value;

use super::{RefineEvaluator, item_id};
use crate::refine_data::{LOCAL_CHARACTER, aid};

fn fixture(id: &str) -> Value {
    let root = env::var_os("RUFA_FIXTURES").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures"),
        PathBuf::from,
    );
    fs::read_to_string(root.join("expected").join("activation-mechanics.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|row| row["id"] == id)
        .unwrap_or_else(|| panic!("missing fixture {id}"))
}

fn evaluator() -> RefineEvaluator {
    let database = env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB to pinned Pyfa eve.db");
    RefineEvaluator::open_catalog(database).unwrap()
}

fn new_fit<'a>(sol: &'a mut SolOwned, backend: &RefineEvaluator, hull: u32) -> NativeFit<'a> {
    let mut fit = sol.add_fit();
    fit.set_ship(item_id(hull), None, None);
    fit.set_character(item_id(LOCAL_CHARACTER));
    for &skill in &backend.skills {
        fit.add_skill(item_id(skill), SkillLevel::from_i32_checked(5).unwrap())
            .unwrap();
    }
    fit
}

fn attr(item: &mut impl ItemCommon, id: i32) -> f64 {
    item.get_attr(&aid(id))
        .unwrap_or_else(|error| panic!("missing attribute {id}: {error}"))
        .modified
        .into_f64()
}

fn matches(actual: f64, expected: &Value) -> bool {
    let expected = expected.as_f64().unwrap();
    (actual - expected).abs() <= 1e-8_f64.max(1e-9 * actual.abs().max(expected.abs()))
}

fn check_fields(
    label: &str,
    observed: &[(&str, f64)],
    expected: &Value,
    mismatches: &mut Vec<String>,
) {
    for (field, actual) in observed {
        if !matches(*actual, &expected[field]) {
            mismatches.push(format!(
                "{label}/{field}: expected {}, got {actual}",
                expected[field]
            ));
        }
    }
}

fn id(value: &Value) -> u32 {
    serde_json::from_value(value.clone()).unwrap()
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and activation fixtures"]
fn helios_travel_activation_matches_pinned_pyfa() {
    let case = fixture("helios-travel-activation");
    let input = &case["inputs"];
    let backend = evaluator();
    let mut mismatches = Vec::new();
    for (control, expected) in case["expected"].as_object().unwrap() {
        let (group, state) = control.rsplit_once('_').unwrap();
        let mut sol = SolOwned::new_with_pyfa_compatibility(backend.source.raw());
        sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
        let mut fit = new_fit(&mut sol, &backend, id(&input["ship_type_id"]));
        for module in input["module_controls"][group].as_array().unwrap() {
            let module = id(module);
            let rack = if module == 10998 {
                ModuleRack::Low
            } else {
                ModuleRack::High
            };
            let state = match state {
                "offline" => ModuleState::Offline,
                "online" => ModuleState::Online,
                "active" => ModuleState::Active,
                _ => panic!("unexpected module state {state}"),
            };
            let module = fit
                .add_module(rack, AddMode::Equip, item_id(module), state)
                .unwrap();
            assert_eq!(module.get_state(), state, "{control}");
        }
        let drone_type = item_id(id(&input["drone"]["type_id"]));
        let mut drone = fit.add_drone(drone_type, MinionState::InBay, None, None);
        let drone_volume = attr(&mut drone, 161);
        let speed = fit.stats().get_stat_speed().unwrap().into_f64();
        let mut ship = fit.get_ship().unwrap();
        let bandwidth = attr(&mut ship, 1271);
        let observed = [
            ("speed_m_per_s", speed),
            ("range_m", attr(&mut ship, 76)),
            ("scan_resolution_mm", attr(&mut ship, 564)),
            ("bandwidth_mbit_s", bandwidth),
            ("warp_scramble_status", attr(&mut ship, 104)),
            ("bubble_immunity", attr(&mut ship, 1538)),
        ];
        // Pyfa's release readout divides rounded bandwidth by the rounded drone volume.
        let release_limit = (bandwidth.round_ties_even() / drone_volume.round_ties_even()).trunc();
        assert_eq!(
            release_limit,
            expected["drone_release_limit"].as_f64().unwrap(),
            "{control}"
        );
        check_fields(control, &observed, expected, &mut mismatches);
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and activation fixtures"]
fn bifrost_orca_activation_limits_match_pinned_pyfa() {
    let case = fixture("bifrost-orca-activation-limits");
    let input = &case["inputs"];
    let backend = evaluator();
    let mut mismatches = Vec::new();
    for (family, pair) in input["hull_module_pairs"].as_object().unwrap() {
        for control in input["controls"].as_array().unwrap() {
            let control = control.as_str().unwrap();
            let label = format!("{family}/{control}");
            let expected = &case["expected"][family][control];
            let mut sol = SolOwned::new_with_pyfa_compatibility(backend.source.raw());
            sol.set_sec_zone(if control == "hisec" {
                SecZone::HiSec(SecZoneCorruption::None)
            } else {
                SecZone::NullSec
            });
            let hull = if control == "wrong_hull" {
                &input["wrong_hull"]
            } else {
                &pair[0]
            };
            let mut fit = new_fit(&mut sol, &backend, id(hull));
            let rack = if family == "jump_field" {
                ModuleRack::Mid
            } else {
                ModuleRack::High
            };
            let state = if control == "online" {
                ModuleState::Online
            } else {
                ModuleState::Active
            };
            let mut module = fit
                .add_module(rack, AddMode::Equip, item_id(id(&pair[1])), state)
                .unwrap();
            let observed_state = match module.get_state() {
                ModuleState::Online => "online",
                ModuleState::Active => "active",
                state => panic!("{label}: unexpected module state {state:?}"),
            };
            assert_eq!(observed_state, expected["effective_state"], "{label}");
            let mut observed = vec![
                ("cycle_ms", attr(&mut module, 73)),
                ("fuel_units", attr(&mut module, 714)),
                ("highsec_restriction", attr(&mut module, 1970)),
            ];
            let module_id = module.get_item_id();
            let validation = fit.validate_verbose(
                &ValOptions::new(false)
                    .with_override(ValKind::ShipLimit, Enabled)
                    .with_override(ValKind::SecZoneActive, Enabled),
            );
            match (
                expected["fits_hull"].as_bool().unwrap(),
                validation.ship_limit,
            ) {
                (true, ValResult::Passed) => (),
                (false, ValResult::Failed(failure)) => {
                    let [item] = failure.items.as_slice() else {
                        panic!("{label}: expected one incompatible module");
                    };
                    assert_eq!(item.item_id, module_id, "{label}");
                }
                _ => panic!("{label}: hull compatibility differs"),
            }
            let highsec_violation = control == "hisec" && expected["highsec_restriction"] == 1.0;
            assert!(
                matches!(
                    (highsec_violation, validation.sec_zone_active),
                    (true, ValResult::Failed(_)) | (false, ValResult::Passed)
                ),
                "{label}: highsec activation restriction differs"
            );
            let speed = fit.stats().get_stat_speed().unwrap().into_f64();
            let mut ship = fit.get_ship().unwrap();
            observed.extend([
                ("speed_m_per_s", speed),
                ("signature_m", attr(&mut ship, 552)),
                ("mass_kg", attr(&mut ship, 4)),
                ("warp_scramble_status", attr(&mut ship, 104)),
            ]);
            check_fields(&label, &observed, expected, &mut mismatches);
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
