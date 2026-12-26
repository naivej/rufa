use std::{env, fs, path::PathBuf};

use refine_core::{
    AddMode, ModuleRack, ModuleState as NativeState,
    OptionExt::Enabled,
    SolOwned,
    val::{ValKind, ValOptions},
};
use serde_json::{Value, json};

use crate::{EvaluationEngine, Fit, Scenario};

use super::{RefineEvaluator, item_id};

#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn repeated_refits_keep_their_own_charge_state_and_pilot_without_rebuilding_the_ship() {
    let db = env::var_os("RUFA_EVE_DB").unwrap();
    let evaluator = RefineEvaluator::open_local(&db).unwrap();
    let mut scenario: Scenario = serde_json::from_value(json!({
        "pilot": {"default_skill_level": 5, "skill_levels": {}},
        "factor_reload": false, "damage_pattern": [25, 25, 25, 25],
        "implant_source": "fit", "spool": {"kind":"spool_scale", "amount":1},
        "system_security": "hisec"
    }))
    .unwrap();
    let mut fit: Fit = serde_json::from_value(json!({"ship_type_id":602,"modules":[
        {"type_id":499,"slot_index":3,"charge_type_id":210},
        {"type_id":499,"slot_index":0,"charge_type_id":210},
        {"type_id":377}
    ]}))
    .unwrap();
    // More unique edits than the result cache. Revisit in a different order.
    let mut references = Vec::new();
    for i in 0..32 {
        fit.modules[0].charge_type_id = Some(210 + i % 4);
        fit.modules[1].state = Some(if i & 4 == 0 {
            crate::ModuleState::Active
        } else {
            crate::ModuleState::Offline
        });
        fit.modules[2].type_id = if i & 8 == 0 { 377 } else { 399 };
        scenario.pilot.default_skill_level = if i & 16 == 0 { 5 } else { 0 };
        let actual = evaluator.evaluate(&fit, &scenario).unwrap();
        if i % 7 == 0 {
            let cold = RefineEvaluator::open_local(&db).unwrap();
            let expected = cold.evaluate(&fit, &scenario).unwrap();
            assert_eq!(
                serde_json::to_value(&actual).unwrap(),
                serde_json::to_value(expected).unwrap()
            );
        }
        references.push((
            fit.clone(),
            scenario.clone(),
            serde_json::to_value(actual).unwrap(),
        ));
    }
    for offset in [3, 11, 0] {
        for i in 0..references.len() {
            let (fit, scenario, expected) = &references[(i + offset) % references.len()];
            let actual = evaluator.evaluate(fit, scenario).unwrap();
            assert_eq!(&serde_json::to_value(actual).unwrap(), expected);
        }
    }
    assert_eq!(evaluator.systems_built(), 1);
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn magazine_state_and_skill_changes_in_sparse_and_implicit_racks_match_fresh_ships() {
    let db = env::var_os("RUFA_EVE_DB").unwrap();
    let evaluator = RefineEvaluator::open_local(&db).unwrap();
    let mut scenario: Scenario = serde_json::from_value(json!({
        "pilot": {"default_skill_level": 5, "skill_levels": {}},
        "factor_reload": false, "damage_pattern": [25, 25, 25, 25],
        "implant_source": "fit", "spool": {"kind":"spool_scale", "amount":1},
        "system_security": "hisec"
    }))
    .unwrap();
    // Reuse the verified data but build a completely new native ship for
    // each control. Bypass the recent-result cache on both evaluators.
    let mut control = RefineEvaluator::open_local(&db).unwrap();
    let mut fresh = |fit: &Fit, scenario: &Scenario| {
        control.refits = Default::default();
        control.evaluate_fitting(fit, scenario)
    };
    for explicit in [false, true] {
        let mut fit: Fit = serde_json::from_value(json!({"ship_type_id":602,"modules":[
            {"type_id":499, "charge_type_id":210}, {"type_id":499}, {"type_id":377}
        ]}))
        .unwrap();
        if explicit {
            fit.modules[0].slot_index = Some(3);
            fit.modules[1].slot_index = Some(0);
        }
        for (step, charge) in [Some(210), None, Some(211), Some(212), None, Some(213)]
            .into_iter()
            .enumerate()
        {
            fit.modules[0].charge_type_id = charge;
            fit.modules[1].charge_type_id = Some(213 - (step % 4) as u32);
            fit.modules[1].state = Some(
                [
                    crate::ModuleState::Offline,
                    crate::ModuleState::Active,
                    crate::ModuleState::Overheated,
                    crate::ModuleState::Online,
                ][step % 4],
            );
            scenario.pilot.default_skill_level = if step % 2 == 0 { 5 } else { 0 };
            let warm = evaluator.evaluate_fitting(&fit, &scenario).unwrap();
            let expected = fresh(&fit, &scenario).unwrap();
            assert_eq!(
                serde_json::to_value(warm).unwrap(),
                serde_json::to_value(expected).unwrap()
            );
        }
        for bad in [222, 999999] {
            let good = fit.modules[0].charge_type_id;
            fit.modules[0].charge_type_id = Some(bad);
            let warm = evaluator.evaluate_fitting(&fit, &scenario).unwrap_err();
            let expected = fresh(&fit, &scenario).unwrap_err();
            assert_eq!(
                (warm.code, warm.field, warm.detail),
                (expected.code, expected.field, expected.detail)
            );
            fit.modules[0].charge_type_id = good;
            assert_eq!(
                serde_json::to_value(evaluator.evaluate_fitting(&fit, &scenario).unwrap()).unwrap(),
                serde_json::to_value(fresh(&fit, &scenario).unwrap()).unwrap()
            );
        }
    }
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn rack_edits_keep_unaffected_fittings_and_match_fresh_ships_in_input_order() {
    let db = env::var_os("RUFA_EVE_DB").unwrap();
    let evaluator = RefineEvaluator::open_local(&db).unwrap();
    let mut control = RefineEvaluator::open_local(&db).unwrap();
    let mut scenario: Scenario = serde_json::from_value(json!({
        "pilot": {"default_skill_level": 5, "skill_levels": {}},
        "factor_reload": false, "damage_pattern": [25, 25, 25, 25],
        "implant_source": "fit", "spool": {"kind":"spool_scale", "amount":1},
        "system_security": "hisec"
    }))
    .unwrap();
    let original: Fit = serde_json::from_value(json!({"ship_type_id":602,"modules":[
        {"type_id":499,"slot_index":2,"charge_type_id":210},
        {"type_id":377,"slot_index":1}, {"type_id":12274,"slot_index":0},
        {"type_id":499,"slot_index":0,"charge_type_id":211},
        {"type_id":399,"slot_index":3}, {"type_id":2046,"slot_index":1},
        {"type_id":499,"slot_index":3,"charge_type_id":212},
        {"type_id":499,"slot_index":1,"charge_type_id":213}
    ]}))
    .unwrap();
    for step in 1..256 {
        let mask = (step * 83) % 256;
        let mut fit = original.clone();
        fit.modules = original
            .modules
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0)
            .map(|(_, m)| m.clone())
            .collect();
        if step % 3 == 0 {
            fit.modules.reverse();
        }
        // Exercise transitions within and between numbered, mixed and
        // automatic slots. A trailing automatic slot can leave a gap.
        let numbered = match step % 6 {
            0 | 1 => 0,
            2 | 3 => fit.modules.len() / 2,
            _ => fit.modules.len(),
        };
        for module in &mut fit.modules[numbered..] {
            module.slot_index = None;
        }
        scenario.pilot.default_skill_level = if step % 4 == 0 { 0 } else { 5 };
        control.refits = Default::default();
        let expected = control.evaluate_fitting(&fit, &scenario).unwrap();
        let actual = evaluator.evaluate_fitting(&fit, &scenario).unwrap();
        assert_eq!(
            serde_json::to_value(actual).unwrap(),
            serde_json::to_value(expected).unwrap(),
            "changed output after editing the rack at step {step}"
        );
    }
    assert_eq!(evaluator.systems_built(), 1);
    // The fourth module stays unchanged. A new first module taking its
    // position must still cause the error on the fourth row.
    evaluator.evaluate_fitting(&original, &scenario).unwrap();
    let mut bad = original.clone();
    bad.modules[0].slot_index = bad.modules[3].slot_index;
    let error = evaluator.evaluate_fitting(&bad, &scenario).unwrap_err();
    assert_eq!(
        (error.code, error.field.as_str()),
        ("duplicate_slot", "fit.modules[3].slot_index")
    );
    control.refits = Default::default();
    let fixed = evaluator.evaluate_fitting(&original, &scenario).unwrap();
    let fresh = control.evaluate_fitting(&original, &scenario).unwrap();
    assert_eq!(
        serde_json::to_value(fixed).unwrap(),
        serde_json::to_value(fresh).unwrap()
    );
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn refitting_across_bare_hulls_never_keeps_the_previous_ships_skills() {
    let db = env::var_os("RUFA_EVE_DB").unwrap();
    let evaluator = RefineEvaluator::open_local(&db).unwrap();
    let mut control = RefineEvaluator::open_local(&db).unwrap();
    let mut scenario: Scenario = serde_json::from_value(json!({
        "pilot": {"default_skill_level": 5, "skill_levels": {}},
        "factor_reload": false, "damage_pattern": [25, 25, 25, 25],
        "implant_source": "fit", "spool": {"kind":"spool_scale", "amount":1},
        "system_security": "hisec"
    }))
    .unwrap();
    let mut hulls: Vec<_> = evaluator.bare_skills.keys().copied().collect();
    hulls.sort_unstable_by_key(|id| id.wrapping_mul(2654435761));
    let mut compared = 0_usize;
    let switches = [
        (602, 0),
        (621, 5),
        (602, 5),
        (621, 0),
        (602, 5),
        (621, 3),
        (602, 5),
    ];
    for (id, level) in hulls
        .iter()
        .chain(hulls.iter().rev())
        .map(|&id| (id, 5))
        .chain(switches)
    {
        scenario.pilot.default_skill_level = level;
        scenario.pilot.skill_levels.clear();
        if level == 0 && id == 602 {
            scenario.pilot.skill_levels.insert(3319, 5);
        }
        let fit: Fit = serde_json::from_value(json!({"ship_type_id":id})).unwrap();
        control.refits = Default::default();
        let expected = control.evaluate_fitting(&fit, &scenario);
        let actual = evaluator.evaluate_fitting(&fit, &scenario);
        match (expected, actual) {
            (Ok(reference), Ok(value)) => {
                assert_eq!(
                    serde_json::to_value(reference).unwrap(),
                    serde_json::to_value(value).unwrap(),
                    "hull {id}"
                );
                compared += 1;
            }
            (Err(reference), Err(error))
                if level != 5 && id == 621 && error.code == "unsupported_scenario" =>
            {
                assert_eq!(
                    (reference.code, reference.field, reference.detail),
                    (error.code, error.field, error.detail),
                    "hull {id}"
                )
            }
            (reference, actual) => panic!("hull {id}: {reference:?} vs {actual:?}"),
        }
    }
    assert!(compared >= 2 * hulls.len() + switches.len() - 2);
    // Retire each system after 256 uses. The Tengu, Tempest and Helios
    // require separate preparation in each pass over the pinned hulls.
    let built = evaluator.systems_built();
    assert!(
        built <= compared.div_ceil(super::refit::MAX_USES) + 6,
        "{built} systems for {compared} hulls"
    );
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn changing_squadrons_or_drone_stacks_matches_a_fresh_ship_in_each_mode() {
    let db = env::var_os("RUFA_EVE_DB").unwrap();
    let evaluator = RefineEvaluator::open_local(&db).unwrap();
    let mut cases = Vec::new();
    // A stowed squadron must lose its deployed effects. Reload uses a
    // different Refine system, even when the rest of the fit is identical.
    for reload in [false, true] {
        for (count, active, effects) in [
            (6, true, vec![6431, 6465]),
            (2, false, vec![6441]),
            (1, true, vec![]),
        ] {
            let mut stacks = vec![
                json!({"type_id":23059,"quantity":count,"active":active,"active_effect_ids":effects}),
            ];
            if count == 2 {
                stacks.push(json!({"type_id":23059,"quantity":4,"active":true}));
            }
            cases.push((json!({"ship_type_id":23911,"fighters":stacks}), reload, 5));
        }
    }
    for (count, launched, level) in [(1, 1, 5), (7, 3, 0), (5, 5, 5), (7, 1, 5)] {
        cases.push((
            json!({"ship_type_id":645, "drones":[
                {"type_id":2454,"quantity":count,"active_quantity":launched}
            ]}),
            false,
            level,
        ));
    }
    let references = cases
        .into_iter()
        .map(|(input, reload, level)| {
            let fit: Fit = serde_json::from_value(input).unwrap();
            let scenario: Scenario = serde_json::from_value(json!({
                "pilot":{"default_skill_level":level,"skill_levels":{}},
                "factor_reload":reload,"damage_pattern":[25,25,25,25],
                "implant_source":"fit","spool":{"kind":"spool_scale","amount":1},
                "system_security":"hisec"
            }))
            .unwrap();
            let cold = RefineEvaluator::open_local(&db).unwrap();
            let result = serde_json::to_value(cold.evaluate(&fit, &scenario).unwrap()).unwrap();
            (fit, scenario, result)
        })
        .collect::<Vec<_>>();
    for stride in [1, 3, 7, 9] {
        for i in 0..references.len() {
            let (fit, scenario, expected) = &references[(i * stride) % references.len()];
            // The scheduler uses this entry point after its result-cache miss.
            let result = evaluator.evaluate_fitting(fit, scenario).unwrap();
            assert_eq!(&serde_json::to_value(result).unwrap(), expected);
        }
    }
    assert_eq!(evaluator.systems_built(), 3);
}

#[test]
fn eft_shield_rig_tank_support_keeps_other_rigs_outside_scope() {
    let scenario = serde_json::from_value(json!({
        "pilot": {"default_skill_level": 5, "skill_levels": {}},
        "factor_reload": false,
        "damage_pattern": [25, 25, 25, 25],
        "implant_source": "fit",
        "spool": {"kind": "spool_scale", "amount": 1},
        "system_security": "hisec"
    }))
    .unwrap();
    let fit_with = |type_id| -> Fit {
        serde_json::from_value(json!({"ship_type_id": 602, "modules": [{"type_id": type_id}]}))
            .unwrap()
    };
    let shield_rig = fit_with(crate::refine_data::SMALL_CORE_DEFENSE_FIELD_EXTENDER_I);
    assert!(RefineEvaluator::check_kestrel_tank_scope(&shield_rig, &scenario, true).is_ok());
    assert_eq!(
        RefineEvaluator::check_kestrel_tank_scope(&shield_rig, &scenario, false)
            .unwrap_err()
            .code,
        "unsupported_tank_scope"
    );
    for rig in [31153, 31370] {
        assert_eq!(
            RefineEvaluator::check_kestrel_tank_scope(&fit_with(rig), &scenario, true)
                .unwrap_err()
                .code,
            "unsupported_tank_scope"
        );
    }
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and activation fixture"]
fn catalog_module_charge_size_and_activation_match_pinned_pyfa() {
    let fixtures = env::var_os("RUFA_FIXTURES").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures"),
        PathBuf::from,
    );
    let recorded =
        fs::read_to_string(fixtures.join("expected").join("activation-mechanics.jsonl")).unwrap();
    let case = recorded
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|row| row["id"] == "kestrel-charge-size-and-activation")
        .expect("missing charge size and activation fixture");
    let hull: u32 = serde_json::from_value(case["inputs"]["ship_type_id"].clone()).unwrap();
    let eve_db = env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB to the pinned Pyfa eve.db");
    let evaluator = RefineEvaluator::open_catalog(eve_db).unwrap();
    let fit = |module| -> Fit {
        serde_json::from_value(json!({"ship_type_id": hull, "modules": [module]})).unwrap()
    };
    let scenario: Scenario = serde_json::from_value(case["inputs"]["scenario"].clone()).unwrap();
    let charge_size = ValOptions::new(false).with_override(ValKind::ChargeSize, Enabled);
    for row in case["expected"]["charges"].as_array().unwrap() {
        let module: u32 = serde_json::from_value(row["module_type_id"].clone()).unwrap();
        let charge: u32 = serde_json::from_value(row["charge_type_id"].clone()).unwrap();
        let mut sol = SolOwned::new_with_pyfa_compatibility(evaluator.source.raw());
        let mut native = sol.add_fit();
        native.set_ship(item_id(hull), None, None);
        native
            .add_module(
                ModuleRack::Mid,
                AddMode::Append,
                item_id(module),
                NativeState::Online,
            )
            .unwrap()
            .set_charge_type_id(item_id(charge));
        let accepted = row["accepted"].as_bool().unwrap();
        // Refine treats explicit size zero as a size requirement. Pyfa
        // applies a size comparison only when a module requires a positive size.
        let native_zero_size_mismatch = row["module_size"].as_f64() == Some(0.0)
            && row["charge_size"].as_f64().is_some_and(|size| size > 0.0);
        assert_eq!(
            native.validate_fast(&charge_size),
            accepted && !native_zero_size_mismatch,
            "native charge size {module}/{charge}"
        );
        let result = evaluator.evaluate(
            &fit(json!({"type_id": module, "charge_type_id": charge, "state": "online"})),
            &scenario,
        );
        if accepted {
            let result = result.unwrap();
            assert_eq!(result.modules[0].charge_type_id, Some(charge));
        } else {
            assert_eq!(result.unwrap_err().code, "incompatible_charge");
        }
    }

    let module_state = ValOptions::new(false).with_override(ValKind::ModuleState, Enabled);
    for row in case["expected"]["states"].as_array().unwrap() {
        let module: u32 = serde_json::from_value(row["module_type_id"].clone()).unwrap();
        let mut sol = SolOwned::new_with_pyfa_compatibility(evaluator.source.raw());
        let mut native = sol.add_fit();
        native.set_ship(item_id(hull), None, None);
        native
            .add_module(
                ModuleRack::Low,
                AddMode::Append,
                item_id(module),
                NativeState::Active,
            )
            .unwrap();
        let accepted = row["active_accepted"].as_bool().unwrap();
        assert_eq!(
            native.validate_fast(&module_state),
            accepted,
            "native state {module}"
        );
        let default = evaluator
            .evaluate(&fit(json!({"type_id": module})), &scenario)
            .unwrap();
        assert_eq!(json!(default.modules[0].state), row["default_state"]);
        let explicit = evaluator.evaluate(
            &fit(json!({"type_id": module, "state": "active"})),
            &scenario,
        );
        if accepted {
            assert_eq!(json!(explicit.unwrap().modules[0].state), "active");
        } else {
            assert_eq!(explicit.unwrap_err().code, "invalid_module_state");
        }
    }
}
