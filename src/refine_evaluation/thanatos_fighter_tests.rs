use std::{collections::BTreeSet, env, fs, path::PathBuf};

use refine_core::{CountNz, ItemCommon, MinionState, SecZone, SecZoneCorruption, SkillLevel};
use serde_json::Value;

use super::{RefineEvaluator, SolOwned, StatCritOptions, add_module, item_id, paper_damage};
use crate::{EvaluationEngine, Fit, Resource, Scenario, refine_data};

fn read_fixture_rows(path: PathBuf) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn fixture_row<'a>(rows: &'a [Value], id: &str) -> &'a Value {
    rows.iter()
        .find(|row| row["id"] == id)
        .unwrap_or_else(|| panic!("missing fixture {id}"))
}

fn resource_pair(expected: &Value, kind: Resource) -> [f64; 2] {
    serde_json::from_value(expected["resources"][kind.issue()].clone()).unwrap()
}

fn check_volume(actual: [f64; 2], expected: [f64; 2], context: &str) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        let tolerance = 1e-8_f64.max(1e-9 * actual.abs().max(expected.abs()));
        assert!(
            (actual - expected).abs() <= tolerance,
            "{context}: expected {expected} m³, got {actual} m³"
        );
    }
}

// Launching and recovering one squadron changes tube use, while all six
// fighters still count towards the bay volume. Replay the same native fit.
#[test]
#[ignore = "requires pinned Pyfa eve.db and replayed Thanatos fixtures"]
fn catalog_and_native_thanatos_fighter_resources_match_pinned_pyfa() {
    let fixtures = env::var_os("RUFA_FIXTURES").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures"),
        PathBuf::from,
    );
    let inputs = read_fixture_rows(fixtures.join("inputs/scenarios.jsonl"));
    let expected = read_fixture_rows(fixtures.join("expected/pyfa-v2.70.0/scenarios.jsonl"));
    let stowed = fixture_row(&inputs, "thanatos-fighter-in-bay");
    let launched = fixture_row(&inputs, "thanatos-fighter-active");
    let scenario: Scenario = serde_json::from_value(stowed["scenario"].clone()).unwrap();
    let fit: Fit = serde_json::from_value(stowed["fit"].clone()).unwrap();
    assert_eq!(fit.fighters.len(), 1);
    assert_eq!(fit.fighters[0].quantity, 6);
    assert!(!fit.fighters[0].active);
    let mut stowed_input = stowed["fit"].clone();
    stowed_input["fighters"][0]["active"] = true.into();
    assert_eq!(stowed_input, launched["fit"]);
    assert_eq!(stowed["scenario"], launched["scenario"]);

    let database = env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB to pinned Pyfa eve.db");
    let evaluator = RefineEvaluator::open_catalog(database).unwrap();
    let mut sol = SolOwned::new_with_pyfa_compatibility(&evaluator.source);
    sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
    let mut native = sol.add_fit();
    native.set_ship(item_id(fit.ship_type_id), None, None);
    native.set_character(item_id(refine_data::LOCAL_CHARACTER));
    for &id in &evaluator.skills {
        let level = scenario
            .pilot
            .skill_levels
            .get(&id)
            .copied()
            .unwrap_or(scenario.pilot.default_skill_level);
        native
            .add_skill(
                item_id(id),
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
    let native_fit = native.get_fit_id();
    let squadron = &fit.fighters[0];
    let mut fighter = native.add_fighter(item_id(squadron.type_id), MinionState::InBay, None, None);
    fighter.set_count_override(Some(CountNz::from_u32_checked(squadron.quantity).unwrap()));
    assert_eq!(fighter.get_count().unwrap().current.into_u32(), 6);
    let native_fighter = fighter.get_item_id();

    for (input, state) in [
        (stowed, MinionState::InBay),
        (launched, MinionState::Engaging),
        (stowed, MinionState::InBay),
    ] {
        let id = input["id"].as_str().unwrap();
        let expected = &fixture_row(&expected, id)["expected"];
        assert_eq!(expected["status"], "calculated", "{id}");
        sol.get_fighter(&native_fighter).unwrap().set_state(state);
        let mut native = sol.get_fit(&native_fit).unwrap();
        let mut stats = native.stats();
        let bay = stats.get_stat_fighter_bay_volume();
        let tubes = stats.get_stat_launched_fighters();
        let light = stats.get_stat_launched_light_fighters();
        let bay_pair = [bay.used.into_f64(), bay.output.unwrap().into_f64()];
        let expected_bay = resource_pair(expected, Resource::FighterBayM3);
        check_volume(bay_pair, expected_bay, &format!("{id} native bay"));
        let occupied_slots = [
            (Resource::FighterTubes, tubes),
            (Resource::FLightSlots, light),
        ];
        for (kind, actual) in occupied_slots {
            let pair =
                [actual.used, actual.total.unwrap()].map(|count| f64::from(count.into_u32()));
            assert_eq!(pair, resource_pair(expected, kind), "{id} native {kind:?}");
        }
        let result = evaluator.evaluate(
            &serde_json::from_value(input["fit"].clone()).unwrap(),
            &scenario,
        );
        eprintln!(
            "{id}: native bay {}/{} m³, tubes {}/{}, light slots {}/{}",
            bay_pair[0],
            bay_pair[1],
            tubes.used,
            tubes.total.unwrap(),
            light.used,
            light.total.unwrap()
        );
        if state == MinionState::Engaging {
            // Retain the catalog guard while launched fighter damage lacks parity.
            let error = result.unwrap_err();
            assert_eq!(error.code, "unsupported_fighter", "{id}");
            assert_eq!(error.field, "fit.fighters", "{id}");
            let damage = stats.get_stat_dmg(
                Default::default(),
                Default::default(),
                StatCritOptions::Exclude,
            );
            eprintln!(
                "{id}: native {} DPS, {} HP volley; Pyfa {} DPS, {} HP volley",
                paper_damage(damage.dps, "paper_dps").unwrap().total,
                paper_damage(damage.volley, "paper_volley_hp")
                    .unwrap()
                    .total,
                expected["paper_dps"]["total"],
                expected["paper_volley_hp"]["total"],
            );
        } else {
            let actual = result.unwrap();
            check_volume(
                actual.resources[&Resource::FighterBayM3],
                expected_bay,
                &format!("{id} catalog bay"),
            );
            for (kind, _) in occupied_slots {
                assert_eq!(
                    actual.resources[&kind],
                    resource_pair(expected, kind),
                    "{id} catalog {kind:?}"
                );
            }
        }
    }
}
