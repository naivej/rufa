use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

#[cfg(feature = "refine-engine")]
use rufa::RefineEvaluator;
use rufa::{Build, Catalog, EvaluationEngine, Evaluator, Fit, PYFA_BUILD, Scenario};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const ABSOLUTE_TOLERANCE: f64 = 1e-8;
const RELATIVE_TOLERANCE: f64 = 1e-9;
const ORACLE_SOURCE_SHA256: &str =
    "e9f1640036d1977985098c3b65ec29070b621c8450b1c4cf1d31bd64aed3f9b2";
const CALCULATED_FIELDS: &[&str] = &[
    "resources",
    "modules",
    "fitting_issues",
    "missing_skills",
    "paper_dps",
    "paper_volley_hp",
];
const MODULE_FIELDS: &[&str] = &["type_id", "charge_type_id", "slot", "state"];

struct Options {
    eve_db: PathBuf,
    manifest: PathBuf,
    inputs: PathBuf,
    expected: PathBuf,
    cases: BTreeSet<String>,
    engine: Engine,
    #[cfg(feature = "refine-engine")]
    metrics: BTreeSet<String>,
}

#[derive(Clone, Copy, Default)]
enum Engine {
    #[default]
    Native,
    Refine,
}

#[derive(Deserialize)]
struct Manifest {
    provenance: Value,
    fixture_schema: u32,
    input_files: BTreeMap<String, Artifact>,
    files: BTreeMap<String, Artifact>,
}

#[derive(Deserialize)]
struct Artifact {
    rows: usize,
    sha256: String,
}

#[derive(Deserialize)]
struct Case {
    fit: Fit,
    scenario: Scenario,
}

pub(crate) fn run(args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let options = parse_args(args)?;
    let build = build_label(PYFA_BUILD);
    run_checked(&options).map_err(|errors| {
        errors
            .lines()
            .map(|error| format!("{build}: {error}"))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn parse_args(mut args: impl Iterator<Item = OsString>) -> Result<Options, String> {
    let mut paths = BTreeMap::new();
    let mut cases = BTreeSet::new();
    let mut engine = None;
    let mut metrics = BTreeSet::new();
    while let Some(flag) = args.next() {
        let flag = flag.to_str().ok_or("flags must be UTF-8")?;
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag {
            "--case" => {
                let id = value.into_string().map_err(|_| "case IDs must be UTF-8")?;
                if id.is_empty() || id.starts_with("--") || !cases.insert(id.clone()) {
                    return Err(format!("invalid or duplicate case ID {id:?}"));
                }
            }
            "--engine" => {
                if engine.is_some() {
                    return Err("duplicate flag --engine".into());
                }
                engine = Some(match value.to_str() {
                    Some("native") => Engine::Native,
                    Some("refine") => Engine::Refine,
                    _ => return Err("expected native or refine for --engine".into()),
                });
            }
            "--metric" => {
                let field = value
                    .into_string()
                    .map_err(|_| "metric fields must be UTF-8")?;
                if field.is_empty() || field.starts_with("--") || !metrics.insert(field.clone()) {
                    return Err(format!("invalid or duplicate metric field {field:?}"));
                }
            }
            "--eve-db" | "--manifest" | "--inputs" | "--expected" => {
                if paths
                    .insert(flag.to_owned(), PathBuf::from(value))
                    .is_some()
                {
                    return Err(format!("duplicate flag {flag}"));
                }
            }
            _ => return Err(format!("unknown argument {flag}")),
        }
    }
    let mut path = |flag: &str| paths.remove(flag).ok_or_else(|| format!("missing {flag}"));
    if cases.is_empty() {
        return Err("select at least one case with --case".into());
    }
    let engine = engine.unwrap_or_default();
    if matches!(engine, Engine::Native) && !metrics.is_empty() {
        return Err("--metric requires --engine refine".into());
    }
    Ok(Options {
        eve_db: path("--eve-db")?,
        manifest: path("--manifest")?,
        inputs: path("--inputs")?,
        expected: path("--expected")?,
        cases,
        engine,
        #[cfg(feature = "refine-engine")]
        metrics,
    })
}

fn build_label(build: Build) -> String {
    format!(
        "Pyfa {} eve.db build {} schema {} sha256 {}",
        build.pyfa_release, build.eve_client_build, build.eve_db_schema, build.eve_db_sha256
    )
}

fn run_checked(options: &Options) -> Result<(), String> {
    match options.engine {
        Engine::Native => {
            let catalog = Catalog::open(&options.eve_db)
                .map_err(|error| format!("{}: {error}", options.eve_db.display()))?;
            run_cases(options, &Evaluator::new(&catalog), CALCULATED_FIELDS, None)
        }
        Engine::Refine => run_refine(options),
    }
}

#[cfg(not(feature = "refine-engine"))]
fn run_refine(_options: &Options) -> Result<(), String> {
    Err("build Rufa with --features refine-engine to use --engine refine".into())
}

#[cfg(feature = "refine-engine")]
fn run_refine(options: &Options) -> Result<(), String> {
    for metric in &options.metrics {
        RefineEvaluator::check_metric(metric).map_err(|issue| issue.to_string())?;
    }
    let fields: Vec<_> = options.metrics.iter().map(String::as_str).collect();
    let fields = if fields.is_empty() {
        RefineEvaluator::METRIC_FIELDS
    } else {
        &fields
    };
    let evaluator = RefineEvaluator::open(&options.eve_db)
        .map_err(|error| format!("{}: {error}", options.eve_db.display()))?;
    run_cases(
        options,
        &evaluator,
        fields,
        Some(RefineEvaluator::RESOURCE_FIELDS),
    )
}

fn run_cases(
    options: &Options,
    evaluator: &dyn EvaluationEngine,
    fields: &[&str],
    resource_fields: Option<&[&str]>,
) -> Result<(), String> {
    let manifest = read_manifest(&options.manifest, PYFA_BUILD)?;
    let input_name = file_name(&options.inputs)?;
    let expected_name = file_name(&options.expected)?;
    let input_pin = manifest.input_files.get(input_name).ok_or_else(|| {
        format!(
            "{}: missing input_files entry for {input_name}",
            options.manifest.display()
        )
    })?;
    let expected_pin = manifest.files.get(expected_name).ok_or_else(|| {
        format!(
            "{}: missing files entry for {expected_name}",
            options.manifest.display()
        )
    })?;
    let mut inputs = selected_rows(&options.inputs, input_pin, &options.cases)?;
    let expected = selected_rows(&options.expected, expected_pin, &options.cases)?;
    let mut failures = Vec::new();
    for id in &options.cases {
        let case: Case = serde_json::from_value(inputs.remove(id).unwrap())
            .map_err(|error| format!("case {id} input: {error}"))?;
        let expected = expected[id]
            .get("expected")
            .ok_or_else(|| format!("case {id} is missing expected"))?;
        let actual = match evaluator.evaluate(&case.fit, &case.scenario) {
            Ok(result) => {
                let mut result = serde_json::to_value(result)
                    .map_err(|error| format!("case {id} result: {error}"))?;
                result["status"] = json!("calculated");
                result
            }
            Err(error)
                if error.code.starts_with("unsupported_")
                    || error.code == "refine_engine_error" =>
            {
                failures.push(format!("case {id} {error}"));
                continue;
            }
            Err(error) => json!({"status": "fixture_input_rejected", "code": error.code}),
        };
        failures.extend(
            compare_case(expected, &actual, fields, resource_fields)
                .into_iter()
                .map(|difference| format!("case {id} {difference}")),
        );
    }
    if failures.is_empty() {
        println!(
            "Matched {} case(s) against {}",
            options.cases.len(),
            build_label(PYFA_BUILD)
        );
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

fn read_manifest(path: &Path, build: Build) -> Result<Manifest, String> {
    let reader = open(path)?;
    let manifest: Manifest =
        serde_json::from_reader(reader).map_err(|error| format!("{}: {error}", path.display()))?;
    if manifest.fixture_schema != 2 {
        return Err(format!(
            "{}: fixture_schema {} is unsupported",
            path.display(),
            manifest.fixture_schema
        ));
    }
    let mut declared = serde_json::to_value(build).map_err(|error| error.to_string())?;
    declared["oracle_source_sha256"] = json!(ORACLE_SOURCE_SHA256);
    for (key, value) in declared.as_object().unwrap() {
        if manifest.provenance.get(key) != Some(value) {
            return Err(format!(
                "{}: provenance.{key} mismatch: expected {value}, found {}",
                path.display(),
                manifest
                    .provenance
                    .get(key)
                    .map_or("<missing>".into(), Value::to_string)
            ));
        }
    }
    Ok(manifest)
}

fn file_name(path: &Path) -> Result<&str, String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{}: expected a UTF-8 fixture file name", path.display()))
}

fn open(path: &Path) -> Result<BufReader<File>, String> {
    File::open(path)
        .map(BufReader::new)
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn selected_rows(
    path: &Path,
    pin: &Artifact,
    selection: &BTreeSet<String>,
) -> Result<BTreeMap<String, Value>, String> {
    let mut reader = open(path)?;
    let mut rows = BTreeMap::new();
    let mut digest = Sha256::new();
    let mut line = Vec::new();
    let mut count = 0;
    loop {
        line.clear();
        if reader
            .read_until(b'\n', &mut line)
            .map_err(|error| format!("{}: {error}", path.display()))?
            == 0
        {
            break;
        }
        count += 1;
        digest.update(&line);
        let location = || format!("{}:{count}", path.display());
        let row: Value =
            serde_json::from_slice(&line).map_err(|error| format!("{}: {error}", location()))?;
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{}: missing string id", location()))?;
        if selection.contains(id) {
            if rows.contains_key(id) {
                return Err(format!("{}: duplicate case {id}", location()));
            }
            rows.insert(id.to_owned(), row);
        }
    }
    let actual = format!("{:x}", digest.finalize());
    if actual != pin.sha256 {
        return Err(format!(
            "{}: SHA-256 mismatch: expected {}, found {actual}",
            path.display(),
            pin.sha256
        ));
    }
    if count != pin.rows {
        return Err(format!(
            "{}: row count mismatch: expected {}, found {count}",
            path.display(),
            pin.rows
        ));
    }
    if let Some(missing) = selection.iter().find(|id| !rows.contains_key(*id)) {
        return Err(format!("{}: missing case {missing}", path.display()));
    }
    Ok(rows)
}

fn compare_case(
    expected: &Value,
    actual: &Value,
    calculated_fields: &[&str],
    resource_fields: Option<&[&str]>,
) -> Vec<String> {
    let mut differences = Vec::new();
    let status = actual.get("status");
    let fields = match status.and_then(Value::as_str) {
        Some("calculated") => calculated_fields,
        Some("fixture_input_rejected") => &["code"],
        _ => {
            return vec![format!(
                "expected.status: invalid actual status {}",
                shown(status)
            )];
        }
    };
    compare(
        "expected.status",
        expected.get("status"),
        status,
        &mut differences,
    );
    if differences.is_empty() {
        for key in fields {
            if *key == "resources"
                && let Some(resources) = resource_fields
            {
                for field in resources {
                    compare(
                        &format!("expected.resources.{field}"),
                        expected.get(key).and_then(|value| value.get(field)),
                        actual.get(key).and_then(|value| value.get(field)),
                        &mut differences,
                    );
                }
                continue;
            }
            compare(
                &format!("expected.{key}"),
                expected.get(key),
                actual.get(key),
                &mut differences,
            );
        }
    }
    differences
}

fn shown(value: Option<&Value>) -> String {
    value.map_or("<missing>".into(), Value::to_string)
}

fn compare(
    path: &str,
    expected: Option<&Value>,
    actual: Option<&Value>,
    differences: &mut Vec<String>,
) {
    let mismatch = || {
        format!(
            "{path}: expected {}, found {}",
            shown(expected),
            shown(actual)
        )
    };
    let (Some(expected), Some(actual)) = (expected, actual) else {
        differences.push(mismatch());
        return;
    };
    match (expected, actual) {
        (Value::Object(expected), Value::Object(actual)) => {
            // The Pyfa module rows also contain measurements outside this calculation slice.
            if path.starts_with("expected.modules[") {
                for key in MODULE_FIELDS
                    .iter()
                    .copied()
                    .chain(expected.contains_key("slot_index").then_some("slot_index"))
                {
                    compare(
                        &format!("{path}.{key}"),
                        expected.get(key),
                        actual.get(key),
                        differences,
                    );
                }
                return;
            }
            for (key, value) in expected
                .iter()
                .filter(|(key, _)| !actual.contains_key(*key))
            {
                differences.push(format!("{path}.{key}: expected {value}, found <missing>"));
            }
            for (key, value) in actual {
                compare(
                    &format!("{path}.{key}"),
                    expected.get(key),
                    Some(value),
                    differences,
                );
            }
        }
        (Value::Array(expected), Value::Array(actual)) => {
            if expected.len() != actual.len() {
                differences.push(format!(
                    "{path}: expected {} entries, found {}",
                    expected.len(),
                    actual.len()
                ));
            }
            for (index, (expected, actual)) in expected.iter().zip(actual).enumerate() {
                compare(
                    &format!("{path}[{index}]"),
                    Some(expected),
                    Some(actual),
                    differences,
                );
            }
        }
        (Value::Number(expected), Value::Number(actual)) => {
            let expected = expected.as_f64().unwrap();
            let actual = actual.as_f64().unwrap();
            let tolerance = if approximate(path) {
                ABSOLUTE_TOLERANCE.max(RELATIVE_TOLERANCE * expected.abs().max(actual.abs()))
            } else {
                0.0
            };
            if (expected - actual).abs() > tolerance {
                differences.push(mismatch());
            }
        }
        (expected, actual) if expected != actual => differences.push(mismatch()),
        _ => {}
    }
}

fn approximate(path: &str) -> bool {
    [
        "expected.paper_dps.",
        "expected.paper_volley_hp.",
        "expected.resources.cpu_tf[",
        "expected.resources.powergrid_mw[",
        "expected.resources.calibration[",
        "expected.resources.cargo_m3[",
        "expected.resources.drone_bay_m3[",
        "expected.resources.fighter_bay_m3[",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_requires_volley_and_resolved_module_fields_in_the_actual_result() {
        let expected = json!({
            "status": "calculated",
            "resources": {"cpu_tf": [15, 225]},
            "modules": [{
                "type_id": 439, "charge_type_id": null, "state": "active", "slot": "med",
                "cycle_ms": 7500
            }],
            "fitting_issues": [],
            "missing_skills": {},
            "paper_dps": {"total": 0},
            "paper_volley_hp": {"total": 0}
        });
        let mut actual = expected.clone();
        let module = actual["modules"][0].as_object_mut().unwrap();
        module.remove("cycle_ms");
        assert!(compare_case(&expected, &actual, CALCULATED_FIELDS, None).is_empty());

        let module = actual["modules"][0].as_object_mut().unwrap();
        module.remove("state");
        module.remove("charge_type_id");
        actual.as_object_mut().unwrap().remove("paper_volley_hp");
        let differences = compare_case(&expected, &actual, CALCULATED_FIELDS, None);
        for field in [
            "modules[0].state",
            "modules[0].charge_type_id",
            "paper_volley_hp",
        ] {
            assert!(
                differences.iter().any(|difference| {
                    difference.starts_with(&format!("expected.{field}:"))
                        && difference.ends_with("found <missing>")
                }),
                "{differences:?}"
            );
        }
    }
}
