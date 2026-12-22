use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Output},
};

use rufa::{Catalog, CatalogError, EvaluationEngine, Evaluator, Fit, Scenario};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn rufa() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rufa"))
}

fn assert_failure(output: Output, messages: &[&str]) {
    assert!(!output.status.success(), "unexpected success: {output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    for message in messages {
        assert!(
            stderr.contains(message),
            "expected {message:?} in {stderr:?}"
        );
    }
}

#[test]
fn differential_requires_a_nonempty_unique_selection() {
    let empty = rufa().arg("differential").output().unwrap();
    assert_failure(empty, &["select at least one case"]);
    let duplicate = rufa()
        .args([
            "differential",
            "--case",
            "kestrel-all-5",
            "--case",
            "kestrel-all-5",
        ])
        .output()
        .unwrap();
    assert_failure(duplicate, &["duplicate case ID", "kestrel-all-5"]);
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_kestrel_tank_matches_pyfa_and_rejects_unqualified_assumptions() {
    let fixtures = Fixtures::load();
    let input_path = fixtures.inputs("kestrel-preview.jsonl");
    let expected_path = fixtures.expected("kestrel-preview/kestrel-preview.jsonl");
    let manifest = fixtures.expected("kestrel-preview/manifest.json");
    let ids = fixture_ids(&input_path);
    let selected: Vec<_> = ids.iter().map(String::as_str).collect();
    let output = fixtures
        .comparison(&manifest, &input_path, &expected_path, &selected)
        .args([
            "--engine",
            "refine",
            "--metric",
            "hp",
            "--metric",
            "resonance",
            "--metric",
            "ehp",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let input = row(&input_path, "kestrel-preview-original-all-5");
    let fit: Fit = serde_json::from_value(input["fit"].clone()).unwrap();
    let mut scenario: Scenario = serde_json::from_value(input["scenario"].clone()).unwrap();
    let evaluator = rufa::RefineEvaluator::open(&fixtures.eve_db).unwrap();
    let ordinary = evaluator.evaluate(&fit, &scenario).unwrap();
    assert!(serde_json::to_value(ordinary).unwrap().get("hp").is_none());
    scenario.damage_pattern = [100.0, 0.0, 0.0, 0.0];
    assert_eq!(
        evaluator
            .evaluate_with_tank(&fit, &scenario)
            .unwrap_err()
            .code,
        "unsupported_tank_scope"
    );
    scenario.damage_pattern = [25.0; 4];
    let mut duplicate = fit.clone();
    duplicate.modules.push(
        fit.modules
            .iter()
            .find(|module| module.type_id == 2046)
            .unwrap()
            .clone(),
    );
    assert_eq!(
        evaluator
            .evaluate_with_tank(&duplicate, &scenario)
            .unwrap_err()
            .code,
        "unsupported_tank_scope"
    );
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_local_tank_matches_every_eligible_kestrel_fixture() {
    use std::collections::{BTreeMap, BTreeSet};
    let fixtures = Fixtures::load();
    let input_path = fixtures.inputs("kestrel-local.jsonl");
    let expected_path = fixtures.expected("kestrel-local/kestrel-local.jsonl");
    let expected: BTreeMap<String, String> =
        BufReader::new(fs::File::open(&expected_path).unwrap())
            .lines()
            .map(|line| {
                let row: Value = serde_json::from_str(&line.unwrap()).unwrap();
                (
                    row["id"].as_str().unwrap().to_owned(),
                    row["expected"]["status"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
    let mut ids = Vec::new();
    let mut calculated = 0;
    let mut rejected = 0;
    let mut reload = 0;
    let mut heated = 0;
    let mut charges = BTreeSet::new();
    for line in BufReader::new(fs::File::open(&input_path).unwrap()).lines() {
        let row: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let fit: Fit = serde_json::from_value(row["fit"].clone()).unwrap();
        let scenario: Scenario = serde_json::from_value(row["scenario"].clone()).unwrap();
        if fit.ship_type_id != 602
            || !matches!(scenario.pilot.default_skill_level, 0 | 5)
            || !scenario.pilot.skill_levels.is_empty()
            || scenario.damage_pattern != [25.0; 4]
            || fit.modules.iter().filter(|m| m.type_id == 2046).count() > 1
        {
            continue;
        }
        let id = row["id"].as_str().unwrap().to_owned();
        assert_eq!(scenario.pilot.default_skill_level, 5);
        assert_eq!(scenario.system_security, rufa::SystemSecurity::Hisec);
        match expected[&id].as_str() {
            "calculated" => {
                calculated += 1;
                reload += usize::from(scenario.factor_reload);
                heated += usize::from(
                    fit.modules
                        .iter()
                        .any(|m| m.state == Some(rufa::ModuleState::Overheated)),
                );
                charges.extend(fit.modules.iter().filter_map(|m| m.charge_type_id));
            }
            "fixture_input_rejected" => rejected += 1,
            status => panic!("unexpected status {status}"),
        }
        ids.push(id);
    }
    assert_eq!(
        (ids.len(), calculated, rejected, reload, heated),
        (152, 139, 13, 40, 25)
    );
    assert_eq!(
        charges,
        BTreeSet::from([210, 211, 212, 213, 27353, 27371, 27375, 27387, 32463])
    );
    let selected: Vec<_> = ids.iter().map(String::as_str).collect();
    let output = fixtures
        .comparison(
            &fixtures.expected("kestrel-local/manifest.json"),
            &input_path,
            &expected_path,
            &selected,
        )
        .args([
            "--engine",
            "refine-local",
            "--metric",
            "hp",
            "--metric",
            "resonance",
            "--metric",
            "ehp",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

struct Fixtures {
    root: PathBuf,
    eve_db: PathBuf,
}

impl Fixtures {
    fn load() -> Self {
        let root = env::var_os("RUFA_FIXTURES").map_or_else(
            || Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures"),
            PathBuf::from,
        );
        let eve_db = env::var_os("RUFA_EVE_DB")
            .map(PathBuf::from)
            .expect("set RUFA_EVE_DB to the pinned Pyfa eve.db");
        Self { root, eve_db }
    }

    fn expected(&self, name: &str) -> PathBuf {
        self.root.join("expected").join(name)
    }

    fn inputs(&self, name: &str) -> PathBuf {
        self.root.join("inputs").join(name)
    }

    fn compare(&self, manifest: &Path, inputs: &Path, expected: &Path, cases: &[&str]) -> Output {
        self.comparison(manifest, inputs, expected, cases)
            .output()
            .unwrap()
    }

    fn comparison(
        &self,
        manifest: &Path,
        inputs: &Path,
        expected: &Path,
        cases: &[&str],
    ) -> Command {
        let mut command = rufa();
        command
            .args(["differential", "--eve-db"])
            .arg(&self.eve_db)
            .arg("--manifest")
            .arg(manifest)
            .arg("--inputs")
            .arg(inputs)
            .arg("--expected")
            .arg(expected);
        for case in cases {
            command.args(["--case", case]);
        }
        command
    }
}

fn row(path: &Path, case_id: &str) -> Value {
    BufReader::new(fs::File::open(path).unwrap())
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap())
        .find(|row| row["id"] == case_id)
        .unwrap_or_else(|| panic!("missing case {case_id} in {}", path.display()))
}

fn fixture_ids(path: &Path) -> Vec<String> {
    BufReader::new(fs::File::open(path).unwrap())
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(&line.unwrap()).unwrap()["id"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

const FOCUSED_KESTREL_CASES: &[(&str, &[&str])] = &[
    ("hull-fits.jsonl", &["ship-602-bare"]),
    (
        "scenarios.jsonl",
        &[
            "kestrel-all-5",
            "kestrel-all-0",
            "kestrel-afterburner-offline",
            "kestrel-invalid-charge",
        ],
    ),
];

#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn pinned_kestrel_fixtures_match_through_the_differential_cli() {
    let fixtures = Fixtures::load();
    for &(shard, cases) in FOCUSED_KESTREL_CASES {
        let output = fixtures.compare(
            &fixtures.expected("manifest.json"),
            &fixtures.inputs(shard),
            &fixtures.expected(shard),
            cases,
        );
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains(&format!("Matched {} case(s)", cases.len())));
        assert!(stdout.contains(&format!("build {}", rufa::PYFA_BUILD.eve_client_build)));
    }
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_local_matches_the_full_native_kestrel_regression() {
    let fixtures = Fixtures::load();
    let shard = "kestrel-local.jsonl";
    let local_ids = fixture_ids(&fixtures.inputs(shard));
    assert_eq!(local_ids.len(), 195);
    let local_cases: Vec<_> = local_ids.iter().map(String::as_str).collect();
    let mut failures = Vec::new();
    for (name, cases, directory) in FOCUSED_KESTREL_CASES
        .iter()
        .map(|&(name, cases)| (name, cases, ""))
        .chain(std::iter::once((
            shard,
            local_cases.as_slice(),
            "kestrel-local/",
        )))
    {
        let output = fixtures
            .comparison(
                &fixtures.expected(&format!("{directory}manifest.json")),
                &fixtures.inputs(name),
                &fixtures.expected(&format!("{directory}{name}")),
                cases,
            )
            .args(["--engine", "refine-local"])
            .output()
            .unwrap();
        if !output.status.success() {
            failures.push(String::from_utf8_lossy(&output.stderr).into_owned());
        } else {
            assert!(
                String::from_utf8_lossy(&output.stdout)
                    .contains(&format!("Matched {} case(s)", cases.len()))
            );
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_bare_hulls_translate_cargo_fighter_and_drone_bonuses() {
    let fixtures = Fixtures::load();
    let cases = [
        "ship-602-bare",
        "ship-11011-bare",
        "ship-12729-bare",
        "ship-12743-bare",
        "ship-20183-bare",
        "ship-22852-bare",
    ];
    let output = fixtures
        .comparison(
            &fixtures.expected("manifest.json"),
            &fixtures.inputs("hull-fits.jsonl"),
            &fixtures.expected("hull-fits.jsonl"),
            &cases,
        )
        .args(["--engine", "refine-local"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_bare_hulls_reject_equipment_and_nonfixture_pilots() {
    let fixtures = Fixtures::load();
    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    let input = row(&fixtures.inputs("hull-fits.jsonl"), "ship-12729-bare");
    let mut fit: Fit = serde_json::from_value(input["fit"].clone()).unwrap();
    let mut scenario: Scenario = serde_json::from_value(input["scenario"].clone()).unwrap();
    scenario.pilot.default_skill_level = 0;
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_scenario"
    );
    scenario.pilot.default_skill_level = 5;
    scenario.pilot.skill_levels.insert(3342, 4);
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_scenario"
    );
    scenario.pilot.skill_levels.clear();
    let module = row(&fixtures.inputs("scenarios.jsonl"), "kestrel-all-5");
    fit.modules = serde_json::from_value(module["fit"]["modules"].clone()).unwrap();
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_fit_shape"
    );
    fit.modules.clear();
    fit.ship_type_id = 499;
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "expected_ship"
    );
    for id in [34317, 89807] {
        fit.ship_type_id = id;
        assert!(evaluator.evaluate(&fit, &scenario).is_ok());
    }
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "full 424-case gate; requires the pinned Pyfa eve.db and backend rounding parity"]
fn refine_bare_hulls_match_the_full_nonmode_fixture_gate() {
    let fixtures = Fixtures::load();
    let inputs = fixtures.inputs("hull-fits.jsonl");
    let ids: Vec<String> = BufReader::new(fs::File::open(&inputs).unwrap())
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap())
        .filter(|row| {
            row["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("ship-") && id.ends_with("-bare"))
                && row["fit"].get("mode_type_id").is_none()
        })
        .map(|row| row["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids.len(), 424);
    let cases: Vec<_> = ids.iter().map(String::as_str).collect();
    let output = fixtures
        .comparison(
            &fixtures.expected("manifest.json"),
            &inputs,
            &fixtures.expected("hull-fits.jsonl"),
            &cases,
        )
        .args(["--engine", "refine-local"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_local_rejects_unknown_skill_ids_and_oversized_fits() {
    let fixtures = Fixtures::load();
    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    let input = row(&fixtures.inputs("scenarios.jsonl"), "kestrel-all-5");
    let mut fit: Fit = serde_json::from_value(input["fit"].clone()).unwrap();
    let mut scenario: Scenario = serde_json::from_value(input["scenario"].clone()).unwrap();

    scenario.pilot.skill_levels.insert(999_999, 5);
    let issue = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(issue.code, "unsupported_skill");
    assert_eq!(issue.field, "scenario.pilot.skill_levels.999999");
    scenario.pilot.skill_levels.remove(&999_999);

    // Shield Management is prepared for tank requests, but must not expand
    // the ordinary local pilot override contract.
    scenario.pilot.skill_levels.insert(3419, 5);
    let issue = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(issue.code, "unsupported_skill");
    assert_eq!(issue.field, "scenario.pilot.skill_levels.3419");
    scenario.pilot.skill_levels.remove(&3419);

    fit.modules = vec![fit.modules[0].clone(); 65];
    let issue = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(issue.code, "unsupported_fit_shape");
    assert_eq!(issue.field, "fit.modules");
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_preview_matches_pyfa_with_charge_edits_and_empty_slots() {
    let fixtures = Fixtures::load();
    let inputs = fixtures.inputs("kestrel-preview.jsonl");
    let ids = fixture_ids(&inputs);
    assert_eq!(ids.len(), 30);
    // One-shot preview selects fewer database rows than a long-running MCP session.
    // It must still resolve all magazine inputs, including archived fits outside the slice.
    for stride in [1, 3, ids.len()] {
        let cases: Vec<_> = ids.iter().step_by(stride).map(String::as_str).collect();
        let output = fixtures
            .comparison(
                &fixtures.expected("kestrel-preview/manifest.json"),
                &inputs,
                &fixtures.expected("kestrel-preview/kestrel-preview.jsonl"),
                &cases,
            )
            .args(["--engine", "refine"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains(&format!("Matched {} case(s)", cases.len()))
        );
    }
}

#[cfg(feature = "refine-engine")]
#[test]
fn differential_reports_an_unsupported_refine_metric_before_opening_data() {
    let output = rufa()
        .args([
            "differential",
            "--engine",
            "refine",
            "--metric",
            "capacitor_trace",
            "--case",
            "kestrel-preview-original-all-5",
            "--eve-db",
            "unused",
            "--manifest",
            "unused",
            "--inputs",
            "unused",
            "--expected",
            "unused",
        ])
        .output()
        .unwrap();
    assert_failure(output, &["metrics.capacitor_trace", "unsupported_metric"]);
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_rejects_overlapping_slots_and_keeps_empty_positions() {
    let fixtures = Fixtures::load();
    let evaluator = rufa::RefineEvaluator::open(&fixtures.eve_db).unwrap();
    let input = row(
        &fixtures.inputs("kestrel-preview.jsonl"),
        "kestrel-preview-unknown-middle-all-5",
    );
    let mut fit: Fit = serde_json::from_value(input["fit"].clone()).unwrap();
    let scenario: Scenario = serde_json::from_value(input["scenario"].clone()).unwrap();
    fit.modules[1].slot_index = fit.modules[0].slot_index;
    let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "duplicate_slot");
    assert_eq!(error.field, "fit.modules[1].slot_index");

    fit.modules[1].slot_index = Some(2);
    let result = evaluator.evaluate(&fit, &scenario).unwrap();
    assert_eq!(result.modules[0].slot_index, Some(0));
    assert_eq!(result.modules[1].slot_index, Some(2));
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_reports_why_unsupported_inputs_cannot_be_compared() {
    let fixtures = Fixtures::load();
    let evaluator = rufa::RefineEvaluator::open(&fixtures.eve_db).unwrap();
    let input = row(
        &fixtures.inputs("kestrel-preview.jsonl"),
        "kestrel-preview-original-all-5",
    );
    let report = |input: &Value, code: &str, field: &str| {
        let fit: Fit = serde_json::from_value(input["fit"].clone()).unwrap();
        let scenario: Scenario = serde_json::from_value(input["scenario"].clone()).unwrap();
        let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
        assert_eq!(error.code, code, "{field}: {error}");
        assert_eq!(error.field, field);
    };
    let mut case = input.clone();
    case["fit"]["ship_type_id"] = json!(587);
    report(&case, "unsupported_ship", "fit.ship_type_id");
    for (key, value, code) in [
        ("type_id", json!(527), "unsupported_module"),
        ("charge_type_id", json!(266), "unsupported_charge"),
        ("state", json!("overheated"), "unsupported_module_state"),
        ("state", json!("active"), "invalid_module_state"),
        ("slot_index", json!(1000), "invalid_slot_index"),
        ("range_m", json!(1000.0), "unsupported_module_range"),
        (
            "spool",
            input["scenario"]["spool"].clone(),
            "unsupported_module_spool",
        ),
        (
            "mutation",
            json!({"base_type_id":12274,"mutaplasmid_type_id":1,"attribute_values":{}}),
            "unsupported_mutation",
        ),
    ] {
        let mut case = input.clone();
        case["fit"]["modules"][0][key] = value;
        report(&case, code, &format!("fit.modules[0].{key}"));
    }
    for (key, value, code) in [
        ("factor_reload", json!(true), "unsupported_reload"),
        (
            "system_security",
            json!("hisec"),
            "unsupported_system_security",
        ),
        (
            "spool",
            json!({"kind":"cycles","amount":2}),
            "unsupported_spool",
        ),
        (
            "projected_modules",
            json!([{"type_id":527}]),
            "unsupported_projection",
        ),
        (
            "capacitor_trace",
            json!({"starting_cap_gj":100.0,"through_s":1.0}),
            "unsupported_capacitor_trace",
        ),
        (
            "damage_pattern",
            json!([-1, 25, 25, 25]),
            "invalid_damage_pattern",
        ),
    ] {
        let mut case = input.clone();
        case["scenario"][key] = value;
        report(&case, code, &format!("scenario.{key}"));
    }
    let mut case = input.clone();
    case["scenario"]["pilot"]["default_skill_level"] = json!(3);
    report(
        &case,
        "unsupported_pilot",
        "scenario.pilot.default_skill_level",
    );
    case["scenario"]["pilot"]["default_skill_level"] = json!(6);
    report(
        &case,
        "invalid_skill_level",
        "scenario.pilot.default_skill_level",
    );
    case["scenario"]["pilot"]["default_skill_level"] = json!(5);
    case["scenario"]["pilot"]["skill_levels"] = json!({"3321": 3});
    report(&case, "unsupported_pilot", "scenario.pilot.skill_levels");
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn kestrel_fixture_shard_pins_equipment_state_reload_stacking_and_pilot_variants() {
    let fixtures = Fixtures::load();
    let shard = "kestrel-local.jsonl";
    let inputs = fixtures.inputs(shard);
    let ids = fixture_ids(&inputs);
    assert_eq!(ids.len(), 195);
    let cases: Vec<_> = ids.iter().map(String::as_str).collect();
    let output = fixtures.compare(
        &fixtures.expected("kestrel-local/manifest.json"),
        &inputs,
        &fixtures.expected("kestrel-local/kestrel-local.jsonl"),
        &cases,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("Matched 195 case(s)")
    );
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn evaluator_keeps_pilot_and_module_state_local_to_each_case() {
    let fixtures = Fixtures::load();
    let catalog = Catalog::open(&fixtures.eve_db).unwrap();
    let evaluator = Evaluator::new(&catalog);
    let engine: &dyn EvaluationEngine = &evaluator;
    let calculate = |id| {
        let row = row(&fixtures.inputs("scenarios.jsonl"), id);
        let fit: Fit = serde_json::from_value(row["fit"].clone()).unwrap();
        let scenario: Scenario = serde_json::from_value(row["scenario"].clone()).unwrap();
        engine.evaluate(&fit, &scenario).unwrap()
    };
    let first = calculate("kestrel-all-5");
    let all_zero = calculate("kestrel-all-0");
    let offline = calculate("kestrel-afterburner-offline");
    let again = calculate("kestrel-all-5");
    assert!(!all_zero.missing_skills.is_empty());
    assert_ne!(first.resources, offline.resources);
    assert_eq!(
        serde_json::to_value(first).unwrap(),
        serde_json::to_value(again).unwrap()
    );

    let invalid = row(
        &fixtures.inputs("scenarios.jsonl"),
        "kestrel-invalid-charge",
    );
    let fit = serde_json::from_value(invalid["fit"].clone()).unwrap();
    let scenario = serde_json::from_value(invalid["scenario"].clone()).unwrap();
    let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "incompatible_charge");
    assert_eq!(error.field, "fit.modules[0].charge_type_id");
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn repeated_local_evaluations_are_independent_of_order_and_returned_edits() {
    let fixtures = Fixtures::load();
    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    let cases: Vec<_> = fs::read_to_string(fixtures.inputs("kestrel-local.jsonl"))
        .unwrap()
        .lines()
        .map(|line| {
            let case: Value = serde_json::from_str(line).unwrap();
            let fit: Fit = serde_json::from_value(case["fit"].clone()).unwrap();
            let scenario: Scenario = serde_json::from_value(case["scenario"].clone()).unwrap();
            (case["id"].as_str().unwrap().to_owned(), fit, scenario)
        })
        .collect();
    // The differential family checks each first observation against Pyfa.
    // Here the invariant is stronger: every later result must be bit-for-bit
    // identical for the same input, even after a caller mutates its own copy.
    let originals: Vec<_> = cases
        .iter()
        .map(|(_, fit, scenario)| serde_json::to_vec(&evaluator.evaluate(fit, scenario)).unwrap())
        .collect();
    for step in [1, 7, 13] {
        for i in (0..cases.len()).rev().step_by(step) {
            let (id, fit, scenario) = &cases[i];
            let result = evaluator.evaluate(fit, scenario);
            assert_eq!(serde_json::to_vec(&result).unwrap(), originals[i], "{id}");
            if let Ok(mut value) = result {
                value.modules.clear();
                value.resources.clear();
                value.fitting_issues.push("caller edit".into());
            }
            let mut invalid = scenario.clone();
            invalid.pilot.default_skill_level = 6;
            assert!(evaluator.evaluate(fit, &invalid).is_err(), "{id}");
            let again = evaluator.evaluate(fit, scenario);
            assert_eq!(serde_json::to_vec(&again).unwrap(), originals[i], "{id}");
        }
    }
    // Race independent cold requests against repeats. A thread may edit or
    // drop its ship while the same engine begins fitting the next one.
    let concurrent = &rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    let cases = &cases;
    let originals = &originals;
    let start = &std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for lane in 0..4 {
            scope.spawn(move || {
                start.wait();
                for index in 0..cases.len() {
                    let i = (index + lane * cases.len() / 4) % cases.len();
                    let (id, fit, scenario) = &cases[i];
                    let result = concurrent.evaluate(fit, scenario);
                    assert_eq!(serde_json::to_vec(&result).unwrap(), originals[i], "{id}");
                }
            });
        }
    });
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn native_evaluator_reports_unsupported_fields() {
    let fixtures = Fixtures::load();
    let catalog = Catalog::open(&fixtures.eve_db).unwrap();
    let evaluator = Evaluator::new(&catalog);
    let engine: &dyn EvaluationEngine = &evaluator;
    let load = |id| {
        let row = row(&fixtures.inputs("scenarios.jsonl"), id);
        let fit: Fit = serde_json::from_value(row["fit"].clone()).unwrap();
        let scenario: Scenario = serde_json::from_value(row["scenario"].clone()).unwrap();
        (fit, scenario)
    };
    let assert_unsupported = |fit: &Fit, scenario: &Scenario, code: &str, field: &str| {
        let error = engine.evaluate(fit, scenario).unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(error.field, field);
    };

    let (fit, web) = load("kestrel-double-web");
    assert_unsupported(
        &fit,
        &web,
        "unsupported_projection",
        "scenario.projected_modules",
    );
    let (fit, trace) = load("kestrel-capacitor-trace");
    assert_unsupported(
        &fit,
        &trace,
        "unsupported_capacitor_trace",
        "scenario.capacitor_trace",
    );

    let (mut fit, scenario) = load("kestrel-all-5");
    let (vedmak, _) = load("vedmak-module-spool-override");
    fit.modules[0].spool = vedmak.modules[0].spool;
    assert_unsupported(
        &fit,
        &scenario,
        "unsupported_module_spool",
        "fit.modules[0].spool",
    );
    fit.modules[0].spool = None;

    fit.modules[0].range_m = web.projected_modules[0].range_m;
    assert_unsupported(
        &fit,
        &scenario,
        "unsupported_module_range",
        "fit.modules[0].range_m",
    );
    fit.modules[0].range_m = None;

    let (_, scram) = load("kestrel-mutated-scram-in-range");
    fit.modules[0].mutation = scram.projected_modules[0].mutation.clone();
    assert_unsupported(
        &fit,
        &scenario,
        "unsupported_mutation",
        "fit.modules[0].mutation",
    );
}

struct TemporaryFile(PathBuf);

impl TemporaryFile {
    fn new(name: &str) -> Self {
        Self(env::temp_dir().join(format!("rufa-{}-{name}", std::process::id())))
    }

    fn name(&self) -> &str {
        self.0.file_name().unwrap().to_str().unwrap()
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn artifact_pin(contents: &str) -> Value {
    json!({"rows": contents.lines().count(), "sha256": format!("{:x}", Sha256::digest(contents))})
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn differential_joins_selected_cases_by_id_across_independent_row_orders() {
    let fixtures = Fixtures::load();
    let inputs = TemporaryFile::new("ordered-inputs.jsonl");
    let results = TemporaryFile::new("ordered-results.jsonl");
    let manifest = TemporaryFile::new("ordered-manifest.json");
    let mut pins: Value =
        serde_json::from_slice(&fs::read(fixtures.expected("manifest.json")).unwrap()).unwrap();
    let (shard, ids) = FOCUSED_KESTREL_CASES[1];
    let materialize = |path: PathBuf| {
        ids.iter()
            .map(|id| row(&path, id).to_string())
            .collect::<Vec<_>>()
    };
    let mut given = materialize(fixtures.inputs(shard));
    let mut expected = materialize(fixtures.expected(shard));
    expected.reverse();
    for offset in 0..ids.len() {
        given.rotate_left(1);
        expected.rotate_right(1);
        let selected = &ids[offset..];
        let cases = given.join("\n");
        let answers = expected.join("\r\n") + "\r\n";
        pins["input_files"][inputs.name()] = artifact_pin(&cases);
        pins["files"][results.name()] = artifact_pin(&answers);
        write_json(&manifest.0, &pins);
        fs::write(&inputs.0, &cases).unwrap();
        fs::write(&results.0, &answers).unwrap();
        let compare = || fixtures.compare(&manifest.0, &inputs.0, &results.0, selected);
        let output = compare();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains(&format!("Matched {} case(s)", selected.len()))
        );

        // The first ID is outside every partial selection, regardless of row order.
        // Even whitespace on that row must invalidate the entire file's pin.
        for (path, data, rows) in [(&inputs, &cases, &given), (&results, &answers, &expected)] {
            let changed = rows
                .iter()
                .find(|line| serde_json::from_str::<Value>(line).unwrap()["id"] == ids[0])
                .unwrap();
            fs::write(&path.0, data.replacen(changed, &format!(" {changed}"), 1)).unwrap();
            assert_failure(compare(), &[path.name(), "SHA-256 mismatch"]);
            fs::write(&path.0, data).unwrap();
        }
    }
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn differential_reports_only_repairs_outside_the_manifest_tolerances() {
    use std::collections::BTreeSet;
    let fixtures = Fixtures::load();
    let inputs = TemporaryFile::new("repair-inputs.jsonl");
    let results = TemporaryFile::new("repair-expected.jsonl");
    let manifest = TemporaryFile::new("repair-manifest.json");
    let mut pins: Value =
        serde_json::from_slice(&fs::read(fixtures.expected("manifest.json")).unwrap()).unwrap();
    let absolute = pins["comparison"]["absolute_tolerance"].as_f64().unwrap();
    let relative = pins["comparison"]["relative_tolerance"].as_f64().unwrap();
    let metrics = [
        (
            "effective_shield_repair_hp_per_s",
            "effective_tank_hp_per_s",
        ),
        (
            "effective_sustained_shield_repair_hp_per_s",
            "effective_sustainable_tank_hp_per_s",
        ),
    ];
    let mut cases = String::new();
    let mut answers = String::new();
    let mut outside = BTreeSet::new();
    for reload in [false, true] {
        let original = format!("cyclone-ancillary-shield-reload-{reload}");
        let input = row(&fixtures.inputs("scenarios.jsonl"), &original);
        let reference = row(&fixtures.expected("scenarios.jsonl"), &original);
        for state in ["active", "online", "offline"] {
            let mut given = input.clone();
            given["fit"]["modules"][0]["state"] = json!(state);
            let mut expected = json!({"status":"calculated"});
            for (_, source) in metrics {
                // Pyfa records the active repair. The other states have no active repair.
                let repair = reference["expected"][source]["shieldRepair"]
                    .as_f64()
                    .unwrap();
                assert!(repair * relative > absolute);
                expected[source] =
                    json!({"shieldRepair": if state == "active" {repair} else {0.0}});
            }
            for (metric, source) in metrics {
                let actual = expected[source]["shieldRepair"].as_f64().unwrap();
                let tolerance = absolute.max(actual * relative);
                // Avoid an exact tie where decimal round trips can cross the boundary.
                for step in (-39_i32..=39).filter(|step| step.abs() != 32) {
                    let id = format!("{reload}-{state}-{metric}-{step}");
                    given["id"] = json!(id);
                    let mut changed = expected.clone();
                    changed[source]["shieldRepair"] =
                        json!(actual + tolerance * f64::from(step) / 32.);
                    if step.abs() > 32 {
                        outside.insert(format!("{id} expected.{metric}"));
                    }
                    cases.push_str(&format!("{given}\n"));
                    answers.push_str(&format!("{}\n", json!({"id":id, "expected":changed})));
                }
            }
        }
    }
    pins["input_files"][inputs.name()] = artifact_pin(&cases);
    pins["files"][results.name()] = artifact_pin(&answers);
    write_json(&manifest.0, &pins);
    fs::write(&inputs.0, &cases).unwrap();
    fs::write(&results.0, &answers).unwrap();
    let output = fixtures
        .comparison(&manifest.0, &inputs.0, &results.0, &[])
        .args([
            "--engine",
            "refine-local",
            "--all",
            "--metric",
            metrics[0].0,
            "--metric",
            metrics[1].0,
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success());
    let count = cases.lines().count();
    assert!(
        stderr.contains(&format!(
            "Matched {} of {count} cases. {} differed",
            count - outside.len(),
            outside.len()
        )),
        "{stderr}"
    );
    let found = stderr
        .lines()
        .filter_map(|line| line.split_once(": case "))
        .map(|(_, error)| error.split_once(':').unwrap().0.to_owned())
        .collect::<BTreeSet<_>>();
    assert_eq!(found, outside);
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn differential_reports_changed_and_missing_fields_and_rows() {
    let fixtures = Fixtures::load();
    let shard = "scenarios.jsonl";
    let id = "kestrel-all-5";
    let inputs = fixtures.inputs(shard);
    let expected = TemporaryFile::new("altered-expected.jsonl");
    let manifest = TemporaryFile::new("altered-expected-manifest.json");
    let manifest_data: Value =
        serde_json::from_slice(&fs::read(fixtures.expected("manifest.json")).unwrap()).unwrap();
    let mut row = row(&fixtures.expected(shard), id);
    row["expected"]["paper_dps"]["total"] = json!(100.0);
    row["expected"]["modules"][0]["state"] = json!("offline");
    row["expected"]["resources"]
        .as_object_mut()
        .unwrap()
        .remove("cpu_tf");
    row["expected"]["fitting_issues"] = json!(["powergrid_mw"]);
    let compare = |contents: &str| {
        let mut manifest_data = manifest_data.clone();
        manifest_data["files"][expected.name()] = artifact_pin(contents);
        write_json(&manifest.0, &manifest_data);
        fs::write(&expected.0, contents).unwrap();
        fixtures.compare(&manifest.0, &inputs, &expected.0, &[id])
    };
    let output = compare(&format!("{row}\n"));
    assert_failure(
        output,
        &[
            &format!("build {}", rufa::PYFA_BUILD.eve_client_build),
            "case kestrel-all-5 expected.paper_dps.total",
            "case kestrel-all-5 expected.modules[0].state",
            "case kestrel-all-5 expected.resources.cpu_tf: expected <missing>",
            "case kestrel-all-5 expected.fitting_issues",
        ],
    );

    assert_failure(
        compare(&format!("{row}\n{row}\n")),
        &["duplicate case kestrel-all-5"],
    );
    assert_failure(compare(""), &["missing case kestrel-all-5"]);
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn differential_verifies_both_artifact_pins_and_the_oracle_source() {
    let fixtures = Fixtures::load();
    let id = "kestrel-all-5";
    let shard = "scenarios.jsonl";
    let inputs = TemporaryFile::new("unverified-inputs.jsonl");
    let expected = TemporaryFile::new("unverified-expected.jsonl");
    let manifest = TemporaryFile::new("unverified-manifest.json");
    let original_inputs = format!("{}\n", row(&fixtures.inputs(shard), id));
    let original_expected = format!("{}\n", row(&fixtures.expected(shard), id));
    let mut manifest_data: Value =
        serde_json::from_slice(&fs::read(fixtures.expected("manifest.json")).unwrap()).unwrap();
    manifest_data["input_files"][inputs.name()] = artifact_pin(&original_inputs);
    manifest_data["files"][expected.name()] = artifact_pin(&original_expected);
    write_json(&manifest.0, &manifest_data);
    let compare = || fixtures.compare(&manifest.0, &inputs.0, &expected.0, &[id]);

    // The added spaces preserve valid JSON and the row count.
    fs::write(&inputs.0, format!(" {original_inputs}")).unwrap();
    fs::write(&expected.0, &original_expected).unwrap();
    assert_failure(
        compare(),
        &[
            "unverified-inputs.jsonl",
            "SHA-256 mismatch",
            &format!("build {}", rufa::PYFA_BUILD.eve_client_build),
        ],
    );
    fs::write(&inputs.0, &original_inputs).unwrap();
    fs::write(&expected.0, format!(" {original_expected}")).unwrap();
    assert_failure(
        compare(),
        &[
            "unverified-expected.jsonl",
            "SHA-256 mismatch",
            &format!("build {}", rufa::PYFA_BUILD.eve_client_build),
        ],
    );
    fs::write(&expected.0, &original_expected).unwrap();

    manifest_data["input_files"][inputs.name()]["rows"] = json!(2);
    write_json(&manifest.0, &manifest_data);
    assert_failure(
        compare(),
        &["unverified-inputs.jsonl", "row count mismatch"],
    );
    manifest_data["input_files"][inputs.name()]["rows"] = json!(1);
    manifest_data["files"][expected.name()]["rows"] = json!(0);
    write_json(&manifest.0, &manifest_data);
    assert_failure(
        compare(),
        &["unverified-expected.jsonl", "row count mismatch"],
    );
    manifest_data["files"][expected.name()]["rows"] = json!(1);

    let provenance = manifest_data["provenance"].clone();
    manifest_data["provenance"]["oracle_source_sha256"] = json!("wrong");
    write_json(&manifest.0, &manifest_data);
    assert_failure(compare(), &["provenance.oracle_source_sha256 mismatch"]);
    manifest_data["provenance"] = provenance;
    manifest_data["provenance"]["eve_dump_unix_s"] = json!(0);
    write_json(&manifest.0, &manifest_data);
    assert_failure(compare(), &["provenance.eve_dump_unix_s mismatch"]);
    manifest_data["provenance"]
        .as_object_mut()
        .unwrap()
        .remove("eve_dump_unix_s");
    write_json(&manifest.0, &manifest_data);
    let legacy = compare();
    assert!(
        legacy.status.success(),
        "{}",
        String::from_utf8_lossy(&legacy.stderr)
    );

    manifest_data["input_files"]
        .as_object_mut()
        .unwrap()
        .remove(inputs.name());
    write_json(&manifest.0, &manifest_data);
    assert_failure(
        compare(),
        &["missing input_files entry", "unverified-inputs.jsonl"],
    );
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn concurrent_catalog_opens_keep_valid_and_invalid_files_independent() {
    let fixtures = Fixtures::load();
    let broken = TemporaryFile::new("damaged-parallel-eve.db");
    fs::copy(&fixtures.eve_db, &broken.0).unwrap();
    let mut file = fs::OpenOptions::new().write(true).open(&broken.0).unwrap();
    file.write_all(b"broken").unwrap();
    drop(file);
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(&broken.0).unwrap(), &mut hash).unwrap();
    let digest = format!("{:x}", hash.finalize());
    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for rotation in 0..4 {
            let valid = &fixtures.eve_db;
            let invalid = &broken.0;
            let expected = &digest;
            let start = &barrier;
            scope.spawn(move || {
                start.wait();
                for step in 0..4 {
                    if (rotation + step) % 2 == 0 {
                        let catalog = Catalog::open(valid).unwrap();
                        assert_eq!(
                            catalog.build().eve_db_sha256,
                            rufa::PYFA_BUILD.eve_db_sha256
                        );
                    } else {
                        assert!(matches!(
                            Catalog::open(invalid),
                            Err(CatalogError::Digest { actual, .. }) if actual == *expected
                        ));
                    }
                }
            });
        }
    });
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn catalog_rejects_same_size_database_with_changed_bytes() {
    let fixtures = Fixtures::load();
    let mutated = TemporaryFile::new("wrong-eve.db");
    fs::copy(&fixtures.eve_db, &mutated.0).unwrap();
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&mutated.0)
        .unwrap();
    // A single bit anywhere in the snapshot must fail the pin check, even
    // outside the tables read by this evaluator. Restore it between trials.
    let len = file.metadata().unwrap().len();
    for (trial, offset) in [
        0,
        99,
        4095,
        4096,
        65535,
        65536,
        65537,
        (1 << 20) - 1,
        1 << 20,
        (1 << 20) + 1,
        len / 3,
        len / 2,
        len - 4096,
        len - 1,
    ]
    .into_iter()
    .enumerate()
    {
        let bit = trial % 8;
        file.seek(SeekFrom::Start(offset)).unwrap();
        let mut byte = [0];
        file.read_exact(&mut byte).unwrap();
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.write_all(&[byte[0] ^ (1 << bit)]).unwrap();
        assert!(
            matches!(
                Catalog::open(&mutated.0),
                Err(CatalogError::Digest { expected_build, .. })
                    if expected_build == rufa::PYFA_BUILD.eve_client_build
            ),
            "bit {bit} at offset {offset}"
        );
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.write_all(&byte).unwrap();
    }
    for size in [len + 1, len - 1, 4096, 0] {
        file.set_len(size).unwrap();
        assert!(matches!(Catalog::open(&mutated.0),
            Err(CatalogError::Size { expected, actual, .. }) if expected == len && actual == size
        ));
    }
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_passive_modules_preserve_powergrid_rounding_and_tank() {
    let fixtures = Fixtures::load();
    let input = fixtures.inputs("passive-hulls.jsonl");
    let expected = fixtures.expected("passive-hulls/passive-hulls.jsonl");
    let manifest = fixtures.expected("passive-hulls/manifest.json");
    compare_local_family(&fixtures, "passive-hulls");
    let cases = [
        "passive-602-1317-offline",
        "passive-602-1317-online",
        "passive-602-2603-offline",
        "passive-602-2603-online",
    ];
    let output = fixtures
        .comparison(&manifest, &input, &expected, &cases)
        .args([
            "--engine",
            "refine-local",
            "--metric",
            "hp",
            "--metric",
            "resonance",
            "--metric",
            "ehp",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    let case = row(&input, cases[0]);
    let fit: Fit = serde_json::from_value(case["fit"].clone()).unwrap();
    let mut scenario: Scenario = serde_json::from_value(case["scenario"].clone()).unwrap();
    scenario.pilot.default_skill_level = 0;
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_scenario"
    );
    let preview = rufa::RefineEvaluator::open(&fixtures.eve_db).unwrap();
    scenario.pilot.default_skill_level = 5;
    scenario.system_security = rufa::SystemSecurity::Nullsec;
    assert_eq!(
        preview.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_fit_shape"
    );
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and Caracal fixture replay"]
fn refine_caracal_rockets_match_observed_fit_and_state_combinations() {
    let fixtures = Fixtures::load();
    let observed = fixtures
        .comparison(
            &fixtures.expected("manifest.json"),
            &fixtures.inputs("observed-fits.jsonl"),
            &fixtures.expected("observed-fits.jsonl"),
            &["everef-26232596"],
        )
        .args(["--engine", "refine-local"])
        .output()
        .unwrap();
    assert!(
        observed.status.success(),
        "{}",
        String::from_utf8_lossy(&observed.stderr)
    );
    compare_local_family(&fixtures, "caracal-rockets");

    let case = row(&fixtures.inputs("observed-fits.jsonl"), "everef-26232596");
    let fit: Fit = serde_json::from_value(case["fit"].clone()).unwrap();
    let scenario: Scenario = serde_json::from_value(case["scenario"].clone()).unwrap();
    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    let mut invalid = fit.clone();
    invalid.cargo[0].type_id = u32::MAX;
    assert_eq!(
        evaluator.evaluate(&invalid, &scenario).unwrap_err().code,
        "unsupported_cargo"
    );
    invalid = fit.clone();
    invalid.modules[0].charge_type_id = Some(266);
    assert_eq!(
        evaluator.evaluate(&invalid, &scenario).unwrap_err().code,
        "unsupported_fit_shape"
    );
    invalid = fit.clone();
    invalid.modules[0].slot_index = Some(0);
    assert_eq!(
        evaluator.evaluate(&invalid, &scenario).unwrap_err().code,
        "unsupported_fit_shape"
    );
    invalid = fit.clone();
    invalid.modules[0].state = Some(rufa::ModuleState::Overheated);
    assert_eq!(
        evaluator.evaluate(&invalid, &scenario).unwrap_err().code,
        "unsupported_fit_shape"
    );
    invalid = fit.clone();
    invalid.drones.push(
        serde_json::from_value(
            serde_json::json!({"type_id": 2183, "quantity": 1, "active_quantity": 1}),
        )
        .unwrap(),
    );
    assert_eq!(
        evaluator.evaluate(&invalid, &scenario).unwrap_err().code,
        "unsupported_active_drone"
    );
}

#[cfg(feature = "refine-engine")]
fn compare_local_family(fixtures: &Fixtures, family: &str) {
    let cases = format!("{family}.jsonl");
    let output = fixtures
        .comparison(
            &fixtures.expected(&format!("{family}/manifest.json")),
            &fixtures.inputs(&cases),
            &fixtures.expected(&format!("{family}/{cases}")),
            &[],
        )
        .args(["--engine", "refine-local", "--all"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires pinned Pyfa game data and development fixtures"]
fn refine_ordinary_light_drones_match_industrial_damage_and_stack_limits() {
    let fixtures = Fixtures::load();
    compare_local_family(&fixtures, "ordinary-drone-family");
    let case = row(
        &fixtures.inputs("ordinary-drone-family.jsonl"),
        "ordinary-drone-582-2203-2",
    );
    let mut fit: Fit = serde_json::from_value(case["fit"].clone()).unwrap();
    let mut scenario: Scenario = serde_json::from_value(case["scenario"].clone()).unwrap();
    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    fit.ship_type_id = 606; // Rookie drone damage effect 5014 is not in this slice.
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_active_drone"
    );
    fit.ship_type_id = 582;
    fit.modules
        .push(serde_json::from_value(json!({"type_id": 1319})).unwrap());
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_active_drone"
    );
    fit.modules.clear();
    scenario.pilot.default_skill_level = 0;
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_scenario"
    );
    scenario.pilot.default_skill_level = 5;
    fit.drones[0].quantity = 257;
    fit.drones[0].active_quantity = 256;
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_drone_quantity"
    );
    fit.drones[0].quantity = 1;
    fit.drones[0].active_quantity = 2;
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_drone_quantity"
    );
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires pinned Pyfa game data and development fixtures"]
fn refine_mode_hulls_match_six_pyfa_groups_and_guard_unqualified_fits() {
    let fixtures = Fixtures::load();
    compare_local_family(&fixtures, "mode-family");
    let output = fixtures
        .comparison(
            &fixtures.expected("mode-family/manifest.json"),
            &fixtures.inputs("mode-family.jsonl"),
            &fixtures.expected("mode-family/mode-family.jsonl"),
            &[
                "mode-bare-34317-default",
                "mode-bare-34317-34319",
                "mode-bare-34317-34321",
                "mode-bare-34317-34323",
            ],
        )
        .args(["--engine", "refine-local", "--metric", "tactical_mode"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let case = row(
        &fixtures.inputs("mode-family.jsonl"),
        "mode-bare-34828-default",
    );
    let mut fit: Fit = serde_json::from_value(case["fit"].clone()).unwrap();
    let scenario: Scenario = serde_json::from_value(case["scenario"].clone()).unwrap();
    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    fit.mode_type_id = Some(34319);
    let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "invalid_ship_mode");
    assert_eq!(error.field, "fit.mode_type_id");
    fit.ship_type_id = 602;
    fit.mode_type_id = Some(35676);
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "invalid_ship_mode"
    );
    fit.ship_type_id = 34828;
    fit.mode_type_id = None;
    fit.modules
        .push(serde_json::from_value(json!({"type_id": 499})).unwrap());
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_mode_fit"
    );
    fit.modules = serde_json::from_value(json!([{"type_id": 377}, {"type_id": 377}])).unwrap();
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_mode_fit"
    );
    fit.modules = serde_json::from_value(json!([{"type_id": 377, "state": "active"}])).unwrap();
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "invalid_module_state"
    );
    fit.modules = serde_json::from_value(json!([
        {"type_id": 377, "slot_index": 0}, {"type_id": 1195, "slot_index": 0}
    ]))
    .unwrap();
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "duplicate_slot"
    );
    fit.modules.clear();
    fit.drones =
        serde_json::from_value(json!([{"type_id": 2454, "quantity": 1, "active_quantity": 0}]))
            .unwrap();
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_mode_fit"
    );
    fit.drones.clear();
    fit.cargo = serde_json::from_value(json!([{"type_id": 210, "quantity": 1}])).unwrap();
    assert_eq!(
        evaluator.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_mode_fit"
    );
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires pinned Pyfa game data and development fixtures"]
fn refine_common_module_combinations_match_pyfa_states_and_fitting_issues() {
    let fixtures = Fixtures::load();
    compare_local_family(&fixtures, "common-module-families");
    let case = row(
        &fixtures.inputs("common-module-families.jsonl"),
        "everef-36247529",
    );
    let mut fit: Fit = serde_json::from_value(case["fit"].clone()).unwrap();
    let scenario: Scenario = serde_json::from_value(case["scenario"].clone()).unwrap();
    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    let actual = evaluator.evaluate(&fit, &scenario).unwrap();
    assert_eq!(actual.modules[0].state, rufa::ModuleState::Active);
    assert!(
        actual
            .fitting_issues
            .contains(&"module:0:fitting_restriction".to_owned())
    );

    fit.modules[0].charge_type_id = Some(16273);
    let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "incompatible_charge");
    assert_eq!(error.field, "fit.modules[0].charge_type_id");

    fit.modules[0].charge_type_id = None;
    fit.ship_type_id = 621;
    let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "unsupported_module_hull");
    assert_eq!(error.field, "fit.modules[0].type_id");
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires pinned Pyfa game data and development fixtures"]
fn refine_rail_and_light_missile_combinations_match_pyfa() {
    compare_local_family(&Fixtures::load(), "weapon-combinations");
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires pinned Pyfa game data and development fixtures"]
fn refine_hauling_matches_pyfa_cargo_capacity_cloak_cpu_and_legacy_limits() {
    let fixtures = Fixtures::load();
    compare_local_family(&fixtures, "haul-family");
    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    let case = row(
        &fixtures.inputs("haul-family.jsonl"),
        "haul-prorator-cloak-transport3-online",
    );
    let mut fit: Fit = serde_json::from_value(case["fit"].clone()).unwrap();
    let mut scenario: Scenario = serde_json::from_value(case["scenario"].clone()).unwrap();
    scenario.pilot.skill_levels.insert(11579, 4);
    let unqualified_pilot = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(unqualified_pilot.code, "unsupported_scenario");
    assert_eq!(unqualified_pilot.field, "scenario");

    scenario.pilot.skill_levels.remove(&11579);
    fit.ship_type_id = 602;
    let unqualified_hull = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(unqualified_hull.code, "unsupported_module_hull");
    assert_eq!(unqualified_hull.field, "fit.modules[0].type_id");

    let occator = row(
        &fixtures.inputs("haul-family.jsonl"),
        "haul-occator-cloak-and-propulsion-online",
    );
    let mut fit: Fit = serde_json::from_value(occator["fit"].clone()).unwrap();
    let scenario: Scenario = serde_json::from_value(occator["scenario"].clone()).unwrap();
    fit.modules[0].state = Some(rufa::ModuleState::Overheated);
    let invalid_cloak_state = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(invalid_cloak_state.code, "invalid_module_state");
    assert_eq!(invalid_cloak_state.field, "fit.modules[0].state");
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires pinned Pyfa game data and development fixtures"]
fn refine_industry_matches_pyfa_miner_cpu_stacking_and_hardpoints() {
    compare_local_family(&Fixtures::load(), "industry-family");
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires pinned Pyfa game data and development fixtures"]
fn refine_scout_matches_pyfa_probe_limits_intrinsic_turret_damage_and_tackle() {
    let fixtures = Fixtures::load();
    compare_local_family(&fixtures, "scout-family");
    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    let case = row(
        &fixtures.inputs("scout-family.jsonl"),
        "scout-probe-2078-active-30013",
    );
    let mut fit: Fit = serde_json::from_value(case["fit"].clone()).unwrap();
    let scenario: Scenario = serde_json::from_value(case["scenario"].clone()).unwrap();
    fit.modules[0].charge_type_id = Some(210);
    let bad_charge = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(bad_charge.code, "incompatible_charge");
    assert_eq!(bad_charge.field, "fit.modules[0].charge_type_id");
    fit.modules[0].charge_type_id = None;
    fit.modules[0].state = Some(rufa::ModuleState::Overheated);
    let bad_state = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(bad_state.code, "invalid_module_state");
    assert_eq!(bad_state.field, "fit.modules[0].state");
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_cargo_matches_pyfa_volume_and_guards_stack_count_and_types() {
    let fixtures = Fixtures::load();
    compare_local_family(&fixtures, "cargo-family");
    let case = row(
        &fixtures.inputs("cargo-family.jsonl"),
        "cargo-distinct-and-duplicate",
    );
    let mut fit: Fit = serde_json::from_value(case["fit"].clone()).unwrap();
    let mut scenario: Scenario = serde_json::from_value(case["scenario"].clone()).unwrap();
    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    fit.cargo = vec![fit.cargo[0].clone(); 128];
    assert!(evaluator.evaluate(&fit, &scenario).is_ok());
    fit.cargo.push(fit.cargo[0].clone());
    let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "unsupported_cargo");
    assert_eq!(error.field, "fit.cargo");

    fit.cargo.truncate(1);
    fit.cargo[0].type_id = u32::MAX;
    let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "unsupported_cargo");
    assert_eq!(error.field, "fit.cargo[0].type_id");

    scenario.system_security = rufa::SystemSecurity::Nullsec;
    let preview = rufa::RefineEvaluator::open(&fixtures.eve_db).unwrap();
    assert_eq!(
        preview.evaluate(&fit, &scenario).unwrap_err().code,
        "unsupported_equipment"
    );
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_drones_match_pyfa_bay_use_deployment_damage_and_skills() {
    let fixtures = Fixtures::load();
    compare_local_family(&fixtures, "drone-family");
    let case = row(&fixtures.inputs("drone-family.jsonl"), "drone-256-in-bay");
    let mut fit: Fit = serde_json::from_value(case["fit"].clone()).unwrap();
    let scenario: Scenario = serde_json::from_value(case["scenario"].clone()).unwrap();
    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    fit.drones[0].quantity = 257;
    let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "unsupported_drone_quantity");
    assert_eq!(error.field, "fit.drones");

    fit.drones[0].quantity = 1;
    fit.drones[0].active_quantity = 2;
    let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.field, "fit.drones[0].active_quantity");

    fit.drones[0].active_quantity = 0;
    fit.drones[0].type_id = 602;
    let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "unsupported_drone");
    assert_eq!(error.field, "fit.drones[0].type_id");
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_mixed_modules_cargo_and_drones_match_pyfa() {
    let fixtures = Fixtures::load();
    compare_local_family(&fixtures, "mixed-family");
    let case = row(&fixtures.inputs("mixed-family.jsonl"), "mixed-dda-depth-8");
    let mut fit: Fit = serde_json::from_value(case["fit"].clone()).unwrap();
    let scenario: Scenario = serde_json::from_value(case["scenario"].clone()).unwrap();
    fit.modules.push(fit.modules[0].clone());
    let evaluator = rufa::RefineEvaluator::open_local(&fixtures.eve_db).unwrap();
    let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
    assert_eq!(error.code, "unsupported_drone_damage_stacking");
    assert_eq!(error.field, "fit.modules");
}

// Guards subsystem inputs from being silently discarded or reported with a different state.
#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires pinned Pyfa game data and observed-fit fixtures"]
fn catalog_subsystem_rejects_unsupported_inputs_and_preserves_state() {
    let fixtures = Fixtures::load();
    let case = row(&fixtures.inputs("observed-fits.jsonl"), "everef-139925489");
    let mut fit: Fit = serde_json::from_value(case["fit"].clone()).unwrap();
    let scenario: Scenario = serde_json::from_value(case["scenario"].clone()).unwrap();
    let evaluator = rufa::RefineEvaluator::open_catalog(&fixtures.eve_db).unwrap();
    let index = fit
        .modules
        .iter()
        .position(|module| module.type_id == 45586)
        .unwrap();
    for (value, code, field) in [
        (
            json!({"type_id":45586,"charge_type_id":12826}),
            "incompatible_charge",
            "charge_type_id",
        ),
        (
            json!({"type_id":45586,"slot_index":0}),
            "unsupported_subsystem_position",
            "slot_index",
        ),
        (
            json!({"type_id":45586,"state":"active"}),
            "invalid_module_state",
            "state",
        ),
        (
            json!({"type_id":45586,"state":"overheated"}),
            "invalid_module_state",
            "state",
        ),
    ] {
        fit.modules[index] = serde_json::from_value(value).unwrap();
        let error = evaluator.evaluate(&fit, &scenario).unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(error.field, format!("fit.modules[{index}].{field}"));
    }
    for state in ["online", "offline"] {
        fit.modules[index] =
            serde_json::from_value(json!({"type_id":45586,"state":state})).unwrap();
        let result = evaluator.evaluate(&fit, &scenario).unwrap();
        assert_eq!(
            serde_json::to_value(result.modules[index].state).unwrap(),
            state
        );
    }
}

#[cfg(feature = "refine-engine")]
#[test]
fn catalog_rejects_tank_metrics_before_opening_data() {
    for metric in ["hp", "resonance", "ehp"] {
        let output = rufa()
            .args([
                "differential",
                "--engine",
                "refine-catalog",
                "--metric",
                metric,
                "--case",
                "example",
                "--eve-db",
                "unused",
                "--manifest",
                "unused",
                "--inputs",
                "unused",
                "--expected",
                "unused",
            ])
            .output()
            .unwrap();
        assert_failure(
            output,
            &["unsupported_metric", &format!("metrics.{metric}")],
        );
    }
}

// Weapon Upgrades must precede the rig drawbacks. A one-cent launcher CPU
// difference accumulates across the five launchers on each observed Jackdaw.
#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and observed-fit fixtures"]
fn jackdaw_launcher_cpu_rounds_per_module_independently_of_fit_and_rig_order() {
    let fixtures = Fixtures::load();
    let engine = rufa::RefineEvaluator::open_catalog(&fixtures.eve_db).unwrap();
    let shard = "observed-fits.jsonl";
    let cases = ["everef-139926188", "everef-89629915"].map(|id| {
        let input = row(&fixtures.inputs(shard), id);
        let expected = row(&fixtures.expected(shard), id);
        let fit: Fit = serde_json::from_value(input["fit"].clone()).unwrap();
        let scenario: Scenario = serde_json::from_value(input["scenario"].clone()).unwrap();
        let cpu: [f64; 2] =
            serde_json::from_value(expected["expected"]["resources"]["cpu_tf"].clone()).unwrap();
        assert_eq!(fit.modules.iter().filter(|m| m.type_id == 2404).count(), 5);
        (id, fit, scenario, cpu)
    });
    for offset in 0..cases[0].1.modules.len() {
        for (id, fit, scenario, expected) in &cases {
            let mut permuted = fit.clone();
            permuted.modules.rotate_left(offset);
            if offset % 2 == 1 {
                permuted.modules.reverse();
            }
            let result = engine.evaluate(&permuted, scenario).unwrap();
            for (value, want) in result.resources[&rufa::Resource::CpuTf]
                .iter()
                .zip(expected)
            {
                assert!(
                    (value - want).abs() < 1e-8,
                    "{id} offset {offset}: {value} != {want}"
                );
            }
        }
    }
}

// Guards the catalog route and keeps broader observed fits outside the bounded local route.
#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and observed-fit fixtures"]
fn catalog_cli_evaluates_broad_observed_fit_while_local_rejects_it() {
    let fixtures = Fixtures::load();
    let manifest = fixtures.expected("manifest.json");
    let input = fixtures.inputs("observed-fits.jsonl");
    let expected = fixtures.expected("observed-fits.jsonl");
    let cases = &["everef-139925489"];
    let catalog = fixtures
        .comparison(&manifest, &input, &expected, cases)
        .args(["--engine", "refine-catalog"])
        .output()
        .unwrap();
    assert!(
        catalog.status.success(),
        "{}",
        String::from_utf8_lossy(&catalog.stderr)
    );
    let local = fixtures
        .comparison(&manifest, &input, &expected, cases)
        .args(["--engine", "refine-local"])
        .output()
        .unwrap();
    assert_failure(local, &["unsupported_"]);
}
