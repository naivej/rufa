#![cfg(feature = "refine-engine")]

#[path = "refine_parity/adapter.rs"]
mod adapter;

use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use adapter::{
    Case, FixtureAdapter, FixtureExport, GameData, MissileEffects, PreparedFit, aid, coordinates,
    item_id,
};
use refine_core::{
    AddMode, FitId, ItemCommon, ItemId, ModRack, ModuleState, Op, OptionExt, PValue, SkillLevel,
    SolOwned, Src,
    stats::{StatCapBlcSrcKinds, StatCapSim, StatCapSimTraceRequest},
};
use rufa::{Evaluation, EvaluationEngine};
use serde::de::DeserializeOwned;
use serde_json::{Value as Json, json};

const FOCUSED_CASES: &[&str] = &[
    "fork-kestrel-mixed-velocity-stacking",
    "kestrel-afterburner-offline",
    "kestrel-all-0",
    "kestrel-all-5",
    "kestrel-capacitor-trace",
    "kestrel-double-web",
    "kestrel-mutated-scram-in-range",
    "kestrel-out-of-range-web",
    "kestrel-point-blank-web",
    "ship-587-buffer",
    "ship-602-bare",
    "vedmak-module-spool-override",
];
const LOCAL_CASES: &str = include_str!("refine_parity/local-cases.txt");
const LIGHT_MISSILE_CASES: [(&str, f64); 2] = [("kestrel-all-0", 0.0), ("kestrel-all-5", 25.0)];

struct Inputs {
    export: Arc<GameData>,
    adapter: FixtureAdapter,
    cases: BTreeMap<String, Case>,
    probes: Json,
}

impl Inputs {
    fn load() -> &'static Self {
        static INPUTS: OnceLock<Inputs> = OnceLock::new();
        INPUTS.get_or_init(|| {
            let directory = env::var_os("RUFA_REFINE_PARITY_INPUTS")
                .map(PathBuf::from)
                .expect(
                    "set RUFA_REFINE_PARITY_INPUTS to the generated Pyfa parity input directory",
                );
            let export: FixtureExport = read_json(&directory.join("pyfa-refine-cases.json"));
            let mut cases = BTreeMap::new();
            for case in export.cases {
                if let Some(duplicate) = cases.insert(case.id.clone(), case) {
                    panic!("duplicate case {}", duplicate.id);
                }
            }
            let export = Arc::new(export.data);
            Self {
                adapter: FixtureAdapter::new(&export, MissileEffects::Pyfa),
                export,
                cases,
                probes: read_json(&directory.join("pyfa-refine-probes.json")),
            }
        })
    }

    fn case(&self, id: &str) -> &Case {
        let case = self
            .cases
            .get(id)
            .unwrap_or_else(|| panic!("missing case {id}"));
        assert_eq!(
            case.expected["status"], "calculated",
            "case {id} Pyfa status"
        );
        case
    }

    fn evaluate(&self, case: &Case) -> Evaluation {
        let engine: &dyn EvaluationEngine = &self.adapter;
        engine
            .evaluate(&case.fit, &case.scenario)
            .unwrap_or_else(|error| panic!("case {}: {error}", case.id))
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> T {
    let bytes = fs::read(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()))
}

fn compare(path: &str, expected: &Json, actual: &Json, differences: &mut Vec<String>) {
    match (expected, actual) {
        (Json::Number(expected), Json::Number(actual)) => {
            let (expected, actual) = (expected.as_f64().unwrap(), actual.as_f64().unwrap());
            if (expected - actual).abs() <= 1e-8_f64.max(1e-9 * expected.abs().max(actual.abs())) {
                return;
            }
        }
        (Json::Array(expected), Json::Array(actual)) if expected.len() == actual.len() => {
            for (index, (expected, actual)) in expected.iter().zip(actual).enumerate() {
                compare(&format!("{path}[{index}]"), expected, actual, differences);
            }
            return;
        }
        _ if expected == actual => return,
        _ => (),
    }
    differences.push(format!("{path} expected {expected}, got {actual}"));
}

fn check(path: &str, expected: &Json, actual: &Json) {
    assert!(!expected.is_null(), "missing Pyfa result {path}");
    let mut differences = Vec::new();
    compare(path, expected, actual, &mut differences);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

fn evaluation_differences(case: &Case, result: &Evaluation) -> Vec<String> {
    let expected = &case.expected;
    let actual = serde_json::to_value(result).unwrap();
    let mut differences = Vec::new();
    let path = |field: &str| format!("case {} expected.{field}", case.id);
    for key in ["cpu_tf", "powergrid_mw"] {
        compare(
            &path(&format!("resources.{key}")),
            &expected["resources"][key],
            &actual["resources"][key],
            &mut differences,
        );
    }
    for key in [
        "high_slots",
        "med_slots",
        "low_slots",
        "rig_slots",
        "turret_hardpoints",
        "launcher_hardpoints",
    ] {
        let expected = &expected["resources"][key];
        let actual = &actual["resources"][key];
        let counts = |value: &Json| serde_json::from_value::<[f64; 2]>(value.clone()).ok();
        let expected_counts = counts(expected);
        if expected_counts.is_none() || expected_counts != counts(actual) {
            differences.push(format!(
                "{} expected {expected}, got {actual}",
                path(&format!("resources.{key}"))
            ));
        }
    }
    for key in ["paper_dps", "paper_volley_hp"] {
        for part in ["em", "thermal", "kinetic", "explosive", "pure", "total"] {
            compare(
                &path(&format!("{key}.{part}")),
                &expected[key][part],
                &actual[key][part],
                &mut differences,
            );
        }
    }
    let expected_modules = expected["modules"]
        .as_array()
        .unwrap_or_else(|| panic!("{} is missing", path("modules")));
    let actual_modules = actual["modules"].as_array().unwrap();
    if expected_modules.len() != actual_modules.len() {
        differences.push(format!(
            "{} count expected {}, got {}",
            path("modules"),
            expected_modules.len(),
            actual_modules.len()
        ));
    }
    for (index, (expected, actual)) in expected_modules.iter().zip(actual_modules).enumerate() {
        for key in ["type_id", "charge_type_id", "slot", "state"] {
            if expected.get(key) != actual.get(key) {
                differences.push(format!(
                    "{} expected {}, got {}",
                    path(&format!("modules[{index}].{key}")),
                    expected
                        .get(key)
                        .map_or("<missing>".to_owned(), Json::to_string),
                    actual
                        .get(key)
                        .map_or("<missing>".to_owned(), Json::to_string),
                ));
            }
        }
    }
    for key in ["missing_skills", "fitting_issues"] {
        if expected[key] != actual[key] {
            differences.push(format!(
                "{} expected {}, got {}",
                path(key),
                expected[key],
                actual[key]
            ));
        }
    }
    differences
}

fn check_evaluation(case: &Case, result: &Evaluation) {
    let differences = evaluation_differences(case, result);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
#[ignore = "requires the pinned Pyfa parity inputs"]
fn focused_fit_results_match_pinned_pyfa() {
    let inputs = Inputs::load();
    assert_eq!(inputs.probes["required_case_ids"], json!(FOCUSED_CASES));
    assert!(
        !has_light_missiles_update_warning(&inputs.adapter.source),
        "Refine must retain Pyfa's supplied Light Missiles effect"
    );
    for id in FOCUSED_CASES {
        let case = inputs.case(id);
        let light_missile_bonus = LIGHT_MISSILE_CASES
            .iter()
            .find(|(light_missile_case, _)| light_missile_case == id)
            .map(|(_, bonus)| *bonus);
        let projected_count = match *id {
            "fork-kestrel-mixed-velocity-stacking" | "kestrel-double-web" => 2,
            "kestrel-mutated-scram-in-range"
            | "kestrel-out-of-range-web"
            | "kestrel-point-blank-web" => 1,
            _ => 0,
        };
        assert_eq!(
            case.scenario.projected_modules.len(),
            projected_count,
            "case {id} projection inputs"
        );
        let projected = projected_count > 0;
        let trace = *id == "kestrel-capacitor-trace";
        if projected || trace || light_missile_bonus.is_some() {
            let mut prepared = inputs
                .adapter
                .prepare(&case.fit, &case.scenario)
                .unwrap_or_else(|error| panic!("case {id}: {error}"));
            let result = prepared
                .evaluate()
                .unwrap_or_else(|error| panic!("case {id}: {error}"));
            check_evaluation(case, &result);
            if let Some(bonus) = light_missile_bonus {
                check_light_missiles(&mut prepared, id, bonus);
            }
            if trace {
                check_capacitor(&mut prepared, case);
            }
            if projected {
                check_projections(&mut prepared, case);
            }
            if *id == "fork-kestrel-mixed-velocity-stacking" {
                check_mixed_velocity(&mut prepared, &inputs.probes["mixed_velocity_factors"]);
            }
        } else {
            check_evaluation(case, &inputs.evaluate(case));
        }
    }
}

#[test]
#[ignore = "requires the pinned Pyfa parity inputs"]
fn fixed_local_fit_results_match_pinned_pyfa() {
    let inputs = Inputs::load();
    let differences = local_case_differences(inputs, |id| inputs.case(id));
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

fn local_case_differences<'a>(inputs: &Inputs, lookup: impl Fn(&str) -> &'a Case) -> Vec<String> {
    let ids: Vec<_> = LOCAL_CASES
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    assert_eq!(ids.len(), 79, "fixed local case count");
    let mut seen = BTreeSet::new();
    let mut differences = Vec::new();
    for id in ids {
        assert!(seen.insert(id), "duplicate fixed local case {id}");
        let case = lookup(id);
        differences.extend(evaluation_differences(case, &inputs.evaluate(case)));
    }
    differences
}

#[test]
#[ignore = "requires the pinned Pyfa parity inputs"]
fn local_replay_detects_changed_expected_cpu() {
    let inputs = Inputs::load();
    let mut case = inputs.case("kestrel-afterburner-count-0").clone();
    let output = &mut case.expected["resources"]["cpu_tf"][1];
    *output = json!(output.as_f64().unwrap() + 1.0);
    let differences = local_case_differences(inputs, |id| {
        if id == case.id {
            &case
        } else {
            inputs.case(id)
        }
    });
    assert_eq!(differences.len(), 1, "{differences:?}");
    assert!(
        differences[0].starts_with("case kestrel-afterburner-count-0 expected.resources.cpu_tf[1]"),
        "{differences:?}"
    );
}

#[test]
#[ignore = "requires the pinned Pyfa parity inputs"]
fn default_light_missiles_effect_retains_refine_behavior() {
    let inputs = Inputs::load();
    let adapter = FixtureAdapter::new(&inputs.export, MissileEffects::Refine);
    assert!(
        has_light_missiles_update_warning(&adapter.source),
        "Refine must report replacing the supplied Light Missiles modifiers"
    );
    for (id, _) in LIGHT_MISSILE_CASES {
        let case = inputs.case(id);
        let mut prepared = adapter.prepare(&case.fit, &case.scenario).unwrap();
        let result = prepared.evaluate().unwrap();
        check_light_missiles(&mut prepared, id, 5.0);
        let differences = evaluation_differences(case, &result);
        for field in ["paper_dps", "paper_volley_hp"] {
            let prefix = format!("case {id} expected.{field}.");
            assert!(
                differences
                    .iter()
                    .any(|difference| difference.starts_with(&prefix)),
                "case {id}: expected the default effect to change {field}, got {differences:?}"
            );
        }
    }
}

fn has_light_missiles_update_warning(source: &Src) -> bool {
    source
        .get_info()
        .warnings
        .adg_customization
        .iter()
        .any(|warning| warning.starts_with("effect d668:"))
}

fn check_light_missiles(prepared: &mut PreparedFit, id: &str, expected_bonus: f64) {
    let skill_id = prepared
        .skills
        .iter()
        .copied()
        .find(|id| prepared.sol.get_skill(id).unwrap().get_type_id().into_i32() == 3321)
        .unwrap();
    let skill_bonus = prepared
        .sol
        .get_skill(&skill_id)
        .unwrap()
        .get_attr(&aid(292))
        .unwrap()
        .modified
        .into_f64();
    assert_eq!(
        skill_bonus, expected_bonus,
        "case {id} Light Missiles skill"
    );

    let module_id = prepared
        .modules
        .iter()
        .find(|(_, module)| module.charge_type_id == Some(210))
        .unwrap()
        .0;
    let mut module = prepared.sol.get_module(&module_id).unwrap();
    let mut charge = module.get_charge().unwrap();
    let bonuses: Vec<_> = charge
        .iter_modifiers()
        .unwrap()
        .filter(|(id, _)| *id == aid(117))
        .flat_map(|(_, mods)| mods)
        .filter(|modifier| {
            modifier
                .affectors
                .iter()
                .any(|affector| affector.item_id == skill_id)
        })
        .map(|modifier| {
            (
                modifier.initial_str.into_f64(),
                modifier.applied_str.into_f64(),
            )
        })
        .collect();
    let expected = if expected_bonus == 0.0 {
        vec![]
    } else {
        vec![(expected_bonus, expected_bonus)]
    };
    assert_eq!(
        bonuses, expected,
        "case {id} Light Missiles charge modifiers"
    );
}

fn check_mixed_velocity(prepared: &mut PreparedFit, expected: &Json) {
    let mut ship = prepared.sol.get_ship(&prepared.ship).unwrap();
    let mut factors: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for modifier in ship
        .iter_modifiers()
        .unwrap()
        .filter(|(id, _)| *id == aid(37))
        .flat_map(|(_, modifiers)| modifiers)
    {
        let strength = modifier.initial_str.into_f64();
        let (stacking_group, factor) = match modifier.op {
            Op::PostPerc => ("default", 1.0 + strength / 100.0),
            Op::PostMul => ("postMul", strength),
            _ => panic!("unexpected velocity modifier operation"),
        };
        let group = if modifier.stacking_mult.is_none() {
            "immune"
        } else {
            stacking_group
        };
        factors.entry(group).or_default().push(factor);
    }
    let expected = expected.as_object().expect("Pyfa velocity modifier groups");
    assert_eq!(expected.len(), factors.len());
    for (group, mut values) in factors {
        values.sort_unstable_by(f64::total_cmp);
        check(group, &expected[group], &json!(values));
    }
}

fn check_projections(prepared: &mut PreparedFit, case: &Case) {
    let speed = prepared
        .sol
        .get_fit(&prepared.fit_id)
        .unwrap()
        .stats()
        .get_stat_speed()
        .unwrap();
    let scramble = prepared
        .sol
        .get_ship(&prepared.ship)
        .unwrap()
        .get_attr(&aid(104))
        .unwrap()
        .modified;
    for (key, value) in [
        ("speed_m_per_s", speed.into_f64()),
        ("warp_scramble_status", scramble.into_f64()),
    ] {
        check(
            &format!("case {} expected.{key}", case.id),
            &case.expected[key],
            &json!(value),
        );
    }

    let requested = &case.scenario.projected_modules;
    assert_eq!(
        requested.len(),
        prepared.projections.len(),
        "case {} projection count",
        case.id
    );
    for (module, (id, resolved, range)) in requested.iter().zip(&prepared.projections) {
        let meters = module.range_m.unwrap();
        assert_eq!(
            range.c2c.into_f64(),
            meters,
            "case {} projected center range",
            case.id
        );
        assert_eq!(
            range.s2s.into_f64(),
            meters,
            "case {} projected surface range",
            case.id
        );
        assert_eq!(
            resolved.type_id, module.type_id,
            "case {} projected type",
            case.id
        );
        assert_eq!(
            resolved.charge_type_id, module.charge_type_id,
            "case {} projected charge",
            case.id
        );
        if let Some(state) = module.state {
            assert_eq!(resolved.state, state, "case {} projected state", case.id);
        }
        if let Some(optimal) = module
            .mutation
            .as_ref()
            .and_then(|mutation| mutation.attribute_values.get(&54))
        {
            let actual = prepared
                .sol
                .get_module(id)
                .unwrap()
                .get_attr(&aid(54))
                .unwrap()
                .modified
                .into_f64();
            check("mutated optimal range", &json!(optimal), &json!(actual));
        }
    }
}

fn check_capacitor(prepared: &mut PreparedFit, case: &Case) {
    let request = case
        .scenario
        .capacitor_trace
        .expect("pinned capacitor trace request");
    let mut fit = prepared.sol.get_fit(&prepared.fit_id).unwrap();
    let mut stats = fit.stats();
    let result = stats
        .get_stat_cap_sim_pyfa(
            case.scenario.factor_reload,
            Some(StatCapSimTraceRequest {
                start_cap_gj: request.starting_cap_gj,
                end_time_s: request.through_s,
            }),
        )
        .unwrap();
    let expected = &case.expected["capacitor"];
    let (kind, summary, stable) = match result.summary {
        StatCapSim::Stable(factor) => ("equilibrium_pct", factor.into_f64() * 100.0, true),
        StatCapSim::Time(duration) => ("duration_s", duration.into_f64(), false),
    };
    let check_capacitor = |key, actual: Json| {
        check(
            &format!("case {} expected.capacitor.{key}", case.id),
            &expected[key],
            &actual,
        );
    };
    check_capacitor("stable", json!(stable));
    check_capacitor(kind, json!(summary));
    let balance = |stats: &mut refine_core::stats::FitStats<'_>, sources| {
        stats
            .get_stat_cap_balance(sources, Default::default())
            .unwrap()
            .into_f64()
    };
    let natural = StatCapBlcSrcKinds::new(false).with_regen(OptionExt::Enabled);
    let recharge = natural
        .with_cap_injectors(true)
        .with_nosfs(OptionExt::Enabled)
        .with_incoming_transfers(true);
    let use_only = StatCapBlcSrcKinds::new(false)
        .with_consumers(true)
        .with_incoming_neuts(true);
    for (key, value) in [
        (
            "capacity_gj",
            stats.get_stat_cap_amount().unwrap().into_f64(),
        ),
        (
            "peak_natural_recharge_gj_per_s",
            balance(&mut stats, natural),
        ),
        ("total_recharge_gj_per_s", balance(&mut stats, recharge)),
        ("use_gj_per_s", -balance(&mut stats, use_only)),
    ] {
        check_capacitor(key, json!(value));
    }
    let events = result.trace.expect("Refine returned the requested trace");
    assert_eq!(events.len(), 37);
    check_capacitor("events", json!(events));
}

#[test]
#[ignore = "requires the pinned Pyfa parity inputs"]
fn directed_web_ranges_recalculate_after_edits() {
    fn participant(sol: &mut SolOwned, x: f64) -> (FitId, ItemId, ItemId) {
        let mut fit = sol.add_fit();
        let ship = fit
            .set_ship(item_id(602), Some(coordinates(x)), None)
            .get_item_id();
        fit.add_skill(item_id(3449), SkillLevel::MAX).unwrap();
        let web = fit
            .add_module(
                ModRack::Mid,
                AddMode::Append,
                item_id(527),
                ModuleState::Active,
            )
            .unwrap()
            .get_item_id();
        (fit.get_fit_id(), ship, web)
    }

    let inputs = Inputs::load();
    let expected = &inputs.probes["cycle_speed_m_per_s"];
    let mut sol = SolOwned::new(&inputs.adapter.source);
    let (left, left_ship, left_web) = participant(&mut sol, 0.0);
    let (right, right_ship, right_web) = participant(&mut sol, 2000.0);
    let check_speeds = |sol: &mut SolOwned, state: &str| {
        let speeds = [left, right].map(|id| {
            sol.get_fit(&id)
                .unwrap()
                .stats()
                .get_stat_speed()
                .unwrap()
                .into_f64()
        });
        check(
            &format!("cycle_speed_m_per_s.{state}"),
            &expected[state],
            &json!(speeds),
        );
    };
    let distance = |meters| PValue::from_f64_checked(meters).unwrap();
    for (module, target, meters) in [
        (left_web, right_ship, 1000.0),
        (right_web, left_ship, 12000.0),
    ] {
        let mut projector = sol.get_module(&module).unwrap();
        let mut edge = projector.add_proj(&target).unwrap();
        edge.set_range(distance(meters));
        assert_eq!(edge.get_range().c2c.into_f64(), meters);
        assert_eq!(edge.get_range().s2s.into_f64(), meters);
    }
    check_speeds(&mut sol, "initial");
    for (module, target, meters) in [
        (left_web, right_ship, 12000.0),
        (right_web, left_ship, 1000.0),
    ] {
        sol.get_module(&module)
            .unwrap()
            .get_proj(&target)
            .unwrap()
            .set_range(distance(meters));
    }
    check_speeds(&mut sol, "swapped");
    {
        let mut projector = sol.get_module(&left_web).unwrap();
        let mut edge = projector.get_proj(&right_ship).unwrap();
        edge.clear_range();
        assert_eq!(edge.get_range().c2c.into_f64(), 2000.0);
    }
    check_speeds(&mut sol, "both_in_range");
    sol.get_module(&left_web)
        .unwrap()
        .set_state(ModuleState::Online);
    check_speeds(&mut sol, "left_web_online");
}

#[test]
#[ignore = "requires the pinned Pyfa parity inputs"]
fn structure_hit_points_match_pinned_pyfa() {
    let inputs = Inputs::load();
    let mut sol = SolOwned::new(&inputs.adapter.source);
    let mut structure = sol.add_fit();
    assert_eq!(
        structure
            .set_ship(item_id(35832), None, None)
            .get_type_id()
            .into_i32(),
        35832
    );
    let hp = structure.stats().get_stat_hp().unwrap();
    let actual = [hp.shield.buffer, hp.armor.buffer, hp.hull.buffer].map(|value| value.into_f64());
    check(
        "structure_hp",
        &inputs.probes["structure_hp"],
        &json!(actual),
    );
}
