use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::Path,
};

use refine_core::{
    AbilityId, DogmaEffectId, EffectId, EffectMode, ItemCommon, MinionState, RearmMinion, SecZone,
    SecZoneCorruption, SkillLevel, SolOwned,
    stats::{StatCritOptions, StatTimeOptions, StatTimeOptionsSim},
};
use serde_json::{Value, json};

use super::{RefineEvaluator, add_module, item_id, paper_damage};
use crate::{EvaluationEngine, Fit, Resource, Scenario, refine_data, refine_fighters};

fn read_fixtures(path: &Path) -> BTreeMap<String, Value> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| {
            let row: Value = serde_json::from_str(line).unwrap();
            (row["id"].as_str().unwrap().to_owned(), row)
        })
        .collect()
}

fn check_number(actual: f64, expected: &Value, context: &str) {
    let expected = expected.as_f64().unwrap();
    let tolerance = 1e-8_f64.max(1e-9 * actual.abs().max(expected.abs()));
    assert!(
        (actual - expected).abs() <= tolerance,
        "{context}: expected {expected}, got {actual}"
    );
}

#[test]
#[ignore = "requires pinned Pyfa eve.db and replayed Thanatos fixtures"]
fn catalog_stowed_fighter_fallback_counts_each_carried_fighter() {
    let fixtures = env::var_os("RUFA_FIXTURES").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures"),
        Into::into,
    );
    let cases = read_fixtures(&fixtures.join("expected/pyfa-v2.70.0/activation-mechanics.jsonl"));
    let id = "thanatos-mixed-stowed-fighter-volume";
    let case = &cases[id];
    let mut fit: Fit = serde_json::from_value(case["inputs"]["fit"].clone()).unwrap();
    let scenario: Scenario = serde_json::from_value(case["inputs"]["scenario"].clone()).unwrap();
    assert!(refine_fighters::fit_shape_issue(&fit).is_some());
    assert_eq!(
        json!(
            fit.fighters
                .iter()
                .map(|stack| stack.quantity)
                .collect::<Vec<_>>()
        ),
        case["expected"]["quantities"]
    );

    let database = env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB to pinned Pyfa eve.db");
    let catalog = RefineEvaluator::open_catalog(database).unwrap();
    let actual = catalog.evaluate(&fit, &scenario).unwrap();
    for resource in [
        Resource::FighterBayM3,
        Resource::FighterTubes,
        Resource::FLightSlots,
        Resource::FSupportSlots,
        Resource::FHeavySlots,
    ] {
        let [used, total] = actual.resources[&resource];
        let expected = &case["expected"]["resources"][resource.issue()];
        check_number(used, &expected[0], id);
        check_number(total, &expected[1], id);
    }
    assert!(actual.fighter_squadrons.is_empty());

    fit.fighters[3].type_id = 987_654_321;
    let error = catalog.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "unsupported_cargo");
    assert_eq!(error.field, "fit.cargo[3].type_id");

    fit.fighters[3].quantity = 1;
    let error = catalog.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "refine_engine_error");
    assert_eq!(error.field, "fit");

    fit.fighters[3].type_id = u32::MAX;
    let error = catalog.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "refine_engine_error");
    assert_eq!(error.field, "fit");

    let mut oversized = fit.clone();
    oversized.fighters.resize(
        crate::refine_cargo::MAX_CARGO_STACKS + 1,
        fit.fighters[0].clone(),
    );
    let error = catalog.evaluate(&oversized, &scenario).unwrap_err();
    assert_eq!(error.code, "unsupported_cargo");
    assert_eq!(error.field, "fit.cargo");

    // The earlier catalog path carried known non-fighter types as stowed rows.
    fit.fighters.truncate(1);
    fit.fighters[0].type_id = 2454; // Hobgoblin I, 5 m³ per unit.
    fit.fighters[0].quantity = 3;
    let result = catalog.evaluate(&fit, &scenario).unwrap();
    assert_eq!(result.resources[&Resource::FighterBayM3], [15.0, 93750.0]);
}

// A squadron counts towards bay volume while launched, takes one light slot
// and tube, and fires both attacks with its pilot, carrier and amplifier bonuses.
#[test]
#[ignore = "requires pinned Pyfa eve.db and replayed Thanatos fixtures"]
fn catalog_and_native_thanatos_fighter_resources_match_pinned_pyfa() {
    let fixtures = env::var_os("RUFA_FIXTURES").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures"),
        Into::into,
    );
    let inputs = read_fixtures(&fixtures.join("inputs/scenarios.jsonl"));
    let expected_dir = fixtures.join("expected/pyfa-v2.70.0");
    let expectations = read_fixtures(&expected_dir.join("scenarios.jsonl"));
    let abilities = read_fixtures(&expected_dir.join("equipment-mechanics.jsonl"));
    let commands = read_fixtures(&expected_dir.join("fighter-ability-commands.jsonl"));
    let mobility = &commands["thanatos-firbolg-local-ability-commands"]["expected"]["states"];
    let stowed = "thanatos-fighter-in-bay";
    let launched = "thanatos-fighter-active";
    let unamplified = "thanatos-fighter-application-small";
    let scenario: Scenario = serde_json::from_value(inputs[stowed]["scenario"].clone()).unwrap();
    let input: Fit = serde_json::from_value(inputs[stowed]["fit"].clone()).unwrap();
    let mut launched_input = inputs[stowed]["fit"].clone();
    launched_input["fighters"][0]["active"] = true.into();
    assert_eq!(launched_input, inputs[launched]["fit"]);
    assert_eq!(inputs[stowed]["scenario"], inputs[launched]["scenario"]);
    let mut application_scenario = inputs[unamplified]["scenario"].clone();
    application_scenario
        .as_object_mut()
        .unwrap()
        .remove("application");
    assert_eq!(inputs[stowed]["scenario"], application_scenario);

    let database = env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB to pinned Pyfa eve.db");
    let catalog = RefineEvaluator::open_catalog(&database).unwrap();
    let local = RefineEvaluator::open_local(&database).unwrap();
    for (label, evaluator) in [("catalog", &catalog), ("local", &local)] {
        for id in [stowed, launched, stowed, unamplified] {
            let fit = serde_json::from_value(inputs[id]["fit"].clone()).unwrap();
            let actual = evaluator.evaluate(&fit, &scenario).unwrap();
            let expected = &expectations[id]["expected"];
            let context = format!("{label} {id}");
            assert_eq!(expected["status"], "calculated", "{context}");
            let resources: BTreeMap<Resource, [Value; 2]> =
                serde_json::from_value(expected["resources"].clone()).unwrap();
            assert_eq!(actual.resources.len(), resources.len(), "{context}");
            for (resource, pair) in resources {
                for (actual, expected) in actual.resources[&resource].into_iter().zip(&pair) {
                    check_number(actual, expected, &format!("{context} {resource:?}"));
                }
            }
            for (field, damage) in [
                ("paper_dps", actual.paper_dps),
                ("paper_volley_hp", actual.paper_volley_hp),
            ] {
                let damage = serde_json::to_value(damage).unwrap();
                for (kind, actual) in damage.as_object().unwrap() {
                    check_number(
                        actual.as_f64().unwrap(),
                        &expected[field][kind],
                        &format!("{context} {field}.{kind}"),
                    );
                }
            }
            assert_eq!(
                json!(actual.fitting_issues),
                expected["fitting_issues"],
                "{context}"
            );
            assert_eq!(
                json!(actual.missing_skills),
                expected["missing_skills"],
                "{context}"
            );
            let modules = expected["modules"].as_array().unwrap();
            assert_eq!(actual.modules.len(), modules.len(), "{context}");
            for (position, (actual, expected)) in actual.modules.iter().zip(modules).enumerate() {
                let actual = json!(actual);
                for field in ["type_id", "charge_type_id", "slot", "state"] {
                    assert_eq!(actual[field], expected[field], "{context} module {field}");
                }
                assert_eq!(actual["slot_index"], position, "{context}");
            }
        }

        // MWD must use the pilot's movement skills, stay suppressed in the bay,
        // and affect only the selected row, with both source profiles.
        for name in [
            "initial",
            "mwd_only",
            "all_abilities",
            "stowed_missiles_and_mwd",
        ] {
            let expected = &mobility[name];
            let rows = expected["squadrons"].as_object().unwrap();
            let fit = Fit {
                modules: vec![],
                fighters: rows
                    .values()
                    .map(|row| {
                        serde_json::from_value(json!({
                            "type_id": row["type_id"],
                            "quantity": row["quantity"],
                            "active": row["active"],
                            "active_effect_ids": row["active_effect_ids"],
                        }))
                        .unwrap()
                    })
                    .collect(),
                ..input.clone()
            };
            let actual = evaluator.evaluate(&fit, &scenario).unwrap();
            assert_eq!(actual.fighter_squadrons.len(), rows.len());
            for (row, expected) in actual.fighter_squadrons.iter().zip(rows.values()) {
                let context = format!("{label} {name} row {}", row.stack_index);
                assert_eq!(json!(row.stack_index), expected["position"], "{context}");
                assert_eq!(
                    json!(row.effective_active_effect_ids),
                    expected["effective_active_effect_ids"],
                    "{context}"
                );
                check_number(
                    row.max_velocity_m_per_s,
                    &expected["max_velocity_m_per_s"],
                    &context,
                );
                check_number(
                    row.signature_radius_m,
                    &expected["signature_radius_m"],
                    &context,
                );
            }
            check_number(actual.paper_dps.total, &expected["burst_dps"], name);
            check_number(actual.paper_volley_hp.total, &expected["volley_hp"], name);
        }

        let mut outside_scope: Fit =
            serde_json::from_value(inputs[launched]["fit"].clone()).unwrap();
        outside_scope.fighters[0].quantity = 7;
        let error = evaluator.evaluate(&outside_scope, &scenario).unwrap_err();
        assert_eq!(error.code, "unsupported_fighter", "{label}");
        assert_eq!(error.field, "fit.fighters", "{label}");

        // The development catalog's stowed storage path must never discard explicit abilities.
        let mut stowed = input.clone();
        for invalid in [vec![6442], vec![6465, 6441, 6465]] {
            stowed.fighters[0].active_effect_ids = Some(invalid);
            let error = evaluator.evaluate(&stowed, &scenario).unwrap_err();
            assert_eq!(error.code, "unsupported_fighter", "{label}");
            assert_eq!(error.field, "fit.fighters[0].active_effect_ids", "{label}");
        }
        stowed.fighters[0].active_effect_ids = Some(vec![6441]);
        let mut with_reload = scenario.clone();
        with_reload.factor_reload = true;
        let sustained = evaluator.evaluate(&stowed, &with_reload).unwrap();
        assert_eq!(sustained.paper_dps.total, 0.0, "{label}");
        assert_eq!(sustained.paper_volley_hp.total, 0.0, "{label}");
        with_reload.pilot.default_skill_level = 0;
        let error = evaluator.evaluate(&stowed, &with_reload).unwrap_err();
        assert_eq!(error.code, "unsupported_reload", "{label}");
        assert_eq!(error.field, "scenario.pilot.default_skill_level", "{label}");
        assert_eq!(error.detail, "Set the default skill level to 5.", "{label}");
        with_reload.pilot.default_skill_level = 5;
        stowed.fighters[0].quantity = 7;
        let error = evaluator.evaluate(&stowed, &with_reload).unwrap_err();
        assert_eq!(error.code, "unsupported_fighter", "{label}");
        assert_eq!(error.field, "fit.fighters[0].quantity", "{label}");
        assert_eq!(error.detail, "Supply one to six fighters.", "{label}");
    }

    for (id, amplified) in [
        ("thanatos-fighter-abilities", false),
        ("thanatos-fighter-abilities-full", false),
        ("thanatos-fighter-abilities-full-amplifier", true),
    ] {
        let expected = &abilities[id]["expected"];
        let mut sol = SolOwned::new_with_pyfa_compatibility(&catalog.source);
        sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
        let mut fit = sol.add_fit();
        fit.set_ship(item_id(input.ship_type_id), None, None);
        fit.set_character(item_id(refine_data::LOCAL_CHARACTER));
        for &skill in &catalog.skills {
            fit.add_skill(item_id(skill), SkillLevel::from_i32_checked(5).unwrap())
                .unwrap();
        }
        if amplified {
            let module = &input.modules[0];
            add_module(
                &mut fit,
                0,
                module,
                &mut BTreeSet::new(),
                true,
                false,
                catalog.catalog_modules.get(&module.type_id).copied(),
            )
            .unwrap();
        }
        let fit_id = fit.get_fit_id();
        let mut squadron = input.fighters[0].clone();
        squadron.quantity = expected["squadron_size"]
            .as_u64()
            .unwrap()
            .try_into()
            .unwrap();
        let fighter_id = refine_fighters::add(&mut fit, &squadron);
        let missiles = EffectId::Dogma(DogmaEffectId::from_i32(refine_fighters::MISSILES));
        let mut enabled_volley = 0.0;
        for (state, change, snapshot) in [
            (MinionState::InBay, None, None),
            (MinionState::Engaging, None, Some("missiles_enabled")),
            (
                MinionState::Engaging,
                Some(EffectMode::ForceStop),
                Some("missiles_disabled"),
            ),
            (MinionState::InBay, None, None),
            (MinionState::Engaging, None, Some("missiles_disabled")),
            (
                MinionState::Engaging,
                Some(EffectMode::StateCompliance),
                Some("missiles_enabled"),
            ),
        ] {
            let mut squadron = sol.get_fighter(&fighter_id).unwrap();
            squadron.set_state(state);
            if let Some(mode) = change {
                squadron.set_effect_mode(&missiles, mode);
            }
            let count = squadron.get_count().unwrap();
            assert_eq!(
                json!(count.current.into_u32()),
                expected["squadron_size"],
                "{id}"
            );
            assert_eq!(json!(count.max.into_u32()), expected["max_size"], "{id}");
            check_number(
                squadron
                    .get_attr(&refine_data::aid(2182))
                    .unwrap()
                    .modified
                    .into_f64(),
                &expected["missile_cycle_ms"],
                id,
            );
            let missile_data = squadron
                .get_ability(&AbilityId::from_i32(refine_fighters::MISSILE_ABILITY_ID))
                .unwrap();
            assert_eq!(
                json!(missile_data.get_charge_count().unwrap().into_u32()),
                expected["missile_salvos"],
                "{id}"
            );
            let mut running = squadron
                .iter_effects()
                .unwrap()
                .filter_map(|(effect, info)| match effect {
                    EffectId::Dogma(effect) if info.running => Some(effect.into_i32()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            running.sort_unstable();
            let mut fit = sol.get_fit(&fit_id).unwrap();
            let mut stats = fit.stats();
            if amplified {
                let reference = if state == MinionState::InBay {
                    stowed
                } else {
                    launched
                };
                let resources = &expectations[reference]["expected"]["resources"];
                let bay = stats.get_stat_fighter_bay_volume();
                let tubes = stats.get_stat_launched_fighters();
                let light = stats.get_stat_launched_light_fighters();
                for (kind, [used, total]) in [
                    (
                        Resource::FighterBayM3,
                        [bay.used_all.into_f64(), bay.output.unwrap().into_f64()],
                    ),
                    (
                        Resource::FighterTubes,
                        [tubes.used, tubes.total.unwrap()].map(|count| f64::from(count.into_u32())),
                    ),
                    (
                        Resource::FLightSlots,
                        [light.used, light.total.unwrap()].map(|count| f64::from(count.into_u32())),
                    ),
                ] {
                    check_number(used, &resources[kind.issue()][0], reference);
                    check_number(total, &resources[kind.issue()][1], reference);
                }
                let in_bay = if state == MinionState::InBay {
                    &resources[Resource::FighterBayM3.issue()][0]
                } else {
                    &json!(0.0)
                };
                check_number(bay.used_inbay.into_f64(), in_bay, reference);
            }
            let damage = stats.get_stat_dmg(
                Default::default(),
                Default::default(),
                StatCritOptions::Exclude,
            );
            let dps = paper_damage(damage.dps, "paper_dps").unwrap().total;
            let volley = paper_damage(damage.volley, "paper_volley_hp")
                .unwrap()
                .total;
            let sustained = stats.get_stat_dmg(
                Default::default(),
                StatTimeOptions::Sim(StatTimeOptionsSim {
                    rearm_minions: Some(RearmMinion::OnFirstEmpty),
                    ..Default::default()
                }),
                StatCritOptions::Exclude,
            );
            let sustained_dps = paper_damage(sustained.dps, "paper_dps").unwrap().total;
            let sustained_volley = paper_damage(sustained.volley, "paper_volley_hp")
                .unwrap()
                .total;
            if let Some(key) = snapshot {
                let state = &expected[key];
                assert_eq!(json!(running), state["active_effect_ids"], "{id} {key}");
                check_number(dps, &state["burst_dps"], id);
                check_number(volley, &state["squadron_volley_hp"], id);
                check_number(sustained_dps, &state["sustained_dps"], id);
                check_number(sustained_volley, &state["squadron_volley_hp"], id);
                if key == "missiles_disabled" {
                    check_number(
                        enabled_volley - volley,
                        &expected["missiles_enabled"]["missile_volley_hp"],
                        id,
                    );
                } else {
                    enabled_volley = volley;
                }
            } else {
                assert!(running.is_empty(), "{id} {state:?}");
                assert_eq!(dps, 0.0, "{id} {state:?}");
                assert_eq!(volley, 0.0, "{id} {state:?}");
                assert_eq!(sustained_dps, 0.0, "{id} {state:?}");
                assert_eq!(sustained_volley, 0.0, "{id} {state:?}");
            }
        }
    }
}
