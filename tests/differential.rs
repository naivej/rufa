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
            .expect("set RUFA_EVE_DB to the pinned v2.70.0 eve.db");
        Self { root, eve_db }
    }

    fn expected(&self, name: &str) -> PathBuf {
        self.root.join("expected/pyfa-v2.70.0").join(name)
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

#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn pinned_kestrel_fixtures_match_through_the_differential_cli() {
    let fixtures = Fixtures::load();
    for (shard, cases) in [
        ("hull-fits.jsonl", &["ship-602-bare"][..]),
        (
            "scenarios.jsonl",
            &[
                "kestrel-all-5",
                "kestrel-all-0",
                "kestrel-afterburner-offline",
                "kestrel-invalid-charge",
            ][..],
        ),
    ] {
        let output = fixtures.compare(
            &fixtures.expected("manifest.json"),
            &fixtures.inputs(shard),
            &fixtures.expected(shard),
            cases,
        );
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains(&format!("Matched {} case(s)", cases.len())));
        assert!(stdout.contains("build 3682781"));
    }
}

#[cfg(feature = "refine-engine")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and development fixtures"]
fn refine_preview_matches_pyfa_with_charge_edits_and_empty_slots() {
    let fixtures = Fixtures::load();
    let inputs = fixtures.inputs("kestrel-preview.jsonl");
    let ids = fixture_ids(&inputs);
    assert_eq!(ids.len(), 30);
    let cases: Vec<_> = ids.iter().map(String::as_str).collect();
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
    assert!(String::from_utf8_lossy(&output.stdout).contains("Matched 30 case(s)"));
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
            "build 3682781",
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
            "build 3682781",
        ],
    );
    fs::write(&inputs.0, &original_inputs).unwrap();
    fs::write(&expected.0, format!(" {original_expected}")).unwrap();
    assert_failure(
        compare(),
        &[
            "unverified-expected.jsonl",
            "SHA-256 mismatch",
            "build 3682781",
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
fn catalog_rejects_same_size_database_with_changed_bytes() {
    let fixtures = Fixtures::load();
    let mutated = TemporaryFile::new("wrong-eve.db");
    fs::copy(&fixtures.eve_db, &mutated.0).unwrap();
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&mutated.0)
        .unwrap();
    let mut byte = [0];
    file.read_exact(&mut byte).unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    file.write_all(&[byte[0] ^ 1]).unwrap();
    drop(file);
    assert!(matches!(
        Catalog::open(&mutated.0),
        Err(CatalogError::Digest {
            expected_build: 3682781,
            ..
        })
    ));
}
