use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::File,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

#[cfg(feature = "refine-engine")]
use rufa::EvaluationEngine;
#[cfg(feature = "refine-engine")]
use rufa::RefineEvaluator;
use rufa::{
    Build, Catalog, Evaluation, EvaluationError, Evaluator, Fit, PYFA_BUILD,
    PYFA_ORACLE_SOURCE_SHA256, Scenario,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const ABSOLUTE_TOLERANCE: f64 = 1e-8;
const RELATIVE_TOLERANCE: f64 = 1e-9;
const MAX_BATCH_ARTIFACT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_BATCH_CASES: usize = 8_192;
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
    all: bool,
    engine: Engine,
    #[cfg(feature = "refine-engine")]
    metrics: BTreeSet<String>,
}

#[derive(Clone, Copy, Default)]
enum Engine {
    #[default]
    Native,
    Refine,
    RefineLocal,
    RefineCatalog,
}

#[derive(Deserialize)]
struct Manifest {
    provenance: Value,
    fixture_schema: u32,
    comparison: ComparisonPolicy,
    input_files: BTreeMap<String, Artifact>,
    files: BTreeMap<String, Artifact>,
}

#[derive(Deserialize)]
struct ComparisonPolicy {
    absolute_tolerance: f64,
    relative_tolerance: f64,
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
    let mut all = false;
    let mut engine = None;
    let mut metrics = BTreeSet::new();
    while let Some(flag) = args.next() {
        let flag = flag.to_str().ok_or("flags must be UTF-8")?;
        if flag == "--all" {
            if all {
                return Err("duplicate flag --all".into());
            }
            all = true;
            continue;
        }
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
                engine =
                    Some(match value.to_str() {
                        Some("native") => Engine::Native,
                        Some("refine") => Engine::Refine,
                        Some("refine-local") => Engine::RefineLocal,
                        Some("refine-catalog") => Engine::RefineCatalog,
                        _ => return Err(
                            "expected native, refine, refine-local, or refine-catalog for --engine"
                                .into(),
                        ),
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
    if all && !cases.is_empty() {
        return Err("--all cannot be combined with --case".into());
    }
    if !all && cases.is_empty() {
        return Err("select at least one case with --case or use --all".into());
    }
    let engine = engine.unwrap_or_default();
    if matches!(engine, Engine::Native) && !metrics.is_empty() {
        return Err("--metric requires --engine refine, refine-local, or refine-catalog".into());
    }
    Ok(Options {
        eve_db: path("--eve-db")?,
        manifest: path("--manifest")?,
        inputs: path("--inputs")?,
        expected: path("--expected")?,
        cases,
        all,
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
            let (catalog, cases) =
                prepare_comparison(options, CALCULATED_FIELDS, |path| Catalog::open(path))?;
            let evaluator = Evaluator::new(&catalog);
            let evaluate = |fit: &Fit, scenario: &Scenario| {
                evaluator
                    .evaluate(fit, scenario)
                    .map(|result| (result, None))
            };
            run_cases(options, cases, &evaluate, CALCULATED_FIELDS, None)
        }
        Engine::Refine | Engine::RefineLocal | Engine::RefineCatalog => run_refine(options),
    }
}

#[cfg(not(feature = "refine-engine"))]
fn run_refine(_options: &Options) -> Result<(), String> {
    Err("build Rufa with --features refine-engine to use a Refine engine".into())
}

#[cfg(feature = "refine-engine")]
fn run_refine(options: &Options) -> Result<(), String> {
    for metric in &options.metrics {
        RefineEvaluator::check_metric(metric).map_err(|issue| issue.to_string())?;
        if matches!(options.engine, Engine::RefineCatalog)
            && !RefineEvaluator::METRIC_FIELDS.contains(&metric.as_str())
            && !matches!(
                metric.as_str(),
                RefineEvaluator::FIGHTER_SQUADRONS_METRIC
                    | RefineEvaluator::SHIELD_REPAIR_METRIC
                    | RefineEvaluator::SUSTAINED_SHIELD_REPAIR_METRIC
                    | RefineEvaluator::ARMOR_REPAIR_METRIC
                    | RefineEvaluator::SUBSYSTEM_ATTRIBUTES_METRIC
                    | "tactical_mode"
            )
        {
            return Err(EvaluationError {
                code: "unsupported_metric",
                field: format!("metrics.{metric}"),
                detail: "This metric is outside the catalog comparison".into(),
            }
            .to_string());
        }
    }
    let fields: Vec<_> = options.metrics.iter().map(String::as_str).collect();
    let fields = if fields.is_empty() {
        RefineEvaluator::METRIC_FIELDS
    } else {
        &fields
    };
    let local = matches!(options.engine, Engine::RefineLocal | Engine::RefineCatalog);
    let resource_fields = (!local).then_some(RefineEvaluator::RESOURCE_FIELDS);
    let wants_tank = fields
        .iter()
        .any(|field| matches!(*field, "hp" | "resonance" | "ehp"));
    let wants_shield_repair = fields.contains(&RefineEvaluator::SHIELD_REPAIR_METRIC)
        || fields.contains(&RefineEvaluator::SUSTAINED_SHIELD_REPAIR_METRIC);
    if fields.contains(&"tactical_mode") && (wants_tank || wants_shield_repair) {
        return Err("Compare tactical_mode separately from tank or shield repair metrics.".into());
    }
    let (evaluator, cases) = prepare_comparison(options, fields, |path| match options.engine {
        Engine::RefineLocal => RefineEvaluator::open_local(path),
        Engine::RefineCatalog => RefineEvaluator::open_catalog(path),
        Engine::Refine => RefineEvaluator::open(path),
        Engine::Native => unreachable!("native uses its own evaluator"),
    })?;
    let evaluate: Box<EvaluationFn<'_>> = if fields.contains(&"tactical_mode") {
        Box::new(|fit, scenario| {
            evaluator
                .evaluate_tactical_mode(fit, scenario)
                .map(|result| (result, None))
        })
    } else if wants_shield_repair {
        Box::new(|fit, scenario| {
            evaluator
                .evaluate_shield_repair(fit, scenario, wants_tank)
                .map(|(result, tank)| {
                    (
                        result,
                        tank.map(|value| {
                            serde_json::to_value(value).expect("tank values serialize")
                        }),
                    )
                })
        })
    } else if wants_tank {
        Box::new(|fit, scenario| {
            evaluator
                .evaluate_with_tank(fit, scenario)
                .map(|(result, tank)| {
                    (
                        result,
                        Some(serde_json::to_value(tank).expect("tank values serialize")),
                    )
                })
        })
    } else {
        Box::new(|fit, scenario| {
            evaluator
                .evaluate(fit, scenario)
                .map(|result| (result, None))
        })
    };
    run_cases(options, cases, &*evaluate, fields, resource_fields)
}

struct Cases {
    inputs: BTreeMap<String, Result<Case, serde_json::Error>>,
    expected: BTreeMap<String, Option<Value>>,
}

// A differential run has two independent inputs. Verify and decode the
// selected cases during game-data initialization, joining before any
// comparison. Keep the engine's error precedence and a serial fallback.
fn prepare_comparison<T>(
    options: &Options,
    fields: &[&str],
    open_engine: impl FnOnce(&Path) -> Result<T, rufa::CatalogError>,
) -> Result<(T, Cases), String> {
    std::thread::scope(|scope| {
        let reader = std::thread::Builder::new()
            .name("rufa-fixtures".into())
            .spawn_scoped(scope, || read_cases(options, fields));
        let engine = open_engine(&options.eve_db)
            .map_err(|error| format!("{}: {error}", options.eve_db.display()))?;
        let cases = match reader {
            Ok(worker) => worker.join().map_err(|_| "fixture reader failed")??,
            Err(_) => read_cases(options, fields)?,
        };
        Ok((engine, cases))
    })
}

// A fixture contains Pyfa observations for many unrelated workflows. Retain only
// the requested fields and module identity/state, while parsing every JSON row.
fn expected_field(metric: &str) -> (&str, Option<&str>) {
    match metric {
        "effective_shield_repair_hp_per_s" => ("effective_tank_hp_per_s", Some("shieldRepair")),
        "effective_sustained_shield_repair_hp_per_s" => {
            ("effective_sustainable_tank_hp_per_s", Some("shieldRepair"))
        }
        "effective_armor_repair_hp_per_s" => ("effective_tank_hp_per_s", Some("armorRepair")),
        _ => (metric, None),
    }
}

fn read_cases(options: &Options, fields: &[&str]) -> Result<Cases, String> {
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
    let selection = (!options.all).then_some(&options.cases);
    let inputs = selected_rows(
        &options.inputs,
        input_pin,
        selection,
        serde_json::from_value,
    )?;
    let mut keys: Vec<_> = fields.iter().map(|key| expected_field(key).0).collect();
    keys.extend(["status", "code"]);
    let expected = selected_rows(&options.expected, expected_pin, selection, |mut row| {
        let mut expected = row.as_object_mut()?.remove("expected")?;
        if let Some(values) = expected.as_object_mut() {
            values.retain(|key, _| keys.contains(&key.as_str()));
            if let Some(modules) = values.get_mut("modules").and_then(Value::as_array_mut) {
                for module in modules {
                    if let Some(data) = module.as_object_mut() {
                        data.retain(|key, _| {
                            MODULE_FIELDS.contains(&key.as_str()) || key == "slot_index"
                        });
                    }
                }
            }
        }
        Some(expected)
    })?;
    let case_count = inputs.len();
    if case_count == 0 {
        return Err("fixture contains no input cases".into());
    }
    if let Some(id) = inputs.keys().find(|id| !expected.contains_key(*id)) {
        return Err(format!("expected results are missing case {id}"));
    }
    if let Some(id) = expected.keys().find(|id| !inputs.contains_key(*id)) {
        return Err(format!(
            "expected results contain case {id} without an input"
        ));
    }
    Ok(Cases { inputs, expected })
}

type EvaluationFn<'a> =
    dyn Fn(&Fit, &Scenario) -> Result<(Evaluation, Option<Value>), EvaluationError> + 'a;

fn run_cases(
    options: &Options,
    cases: Cases,
    evaluate: &EvaluationFn<'_>,
    fields: &[&str],
    resource_fields: Option<&[&str]>,
) -> Result<(), String> {
    let Cases { inputs, expected } = cases;
    let case_count = inputs.len();
    let mut failures = Vec::new();
    let label = options.all.then(|| build_label(PYFA_BUILD));
    let mut report = |failure: String| {
        if let Some(label) = &label {
            eprintln!("{label}: {failure}");
        } else {
            failures.push(failure);
        }
    };
    let mut matched = 0;
    let mut unreadable = 0;
    let mut unsupported = 0;
    let mut engine_failures = 0;
    for (id, row) in inputs {
        let case = match row {
            Ok(case) => case,
            Err(error) => {
                unreadable += 1;
                report(format!("case {id} input: {error}"));
                continue;
            }
        };
        let expected = expected[&id]
            .as_ref()
            .ok_or_else(|| format!("case {id} is missing expected"))?;
        let evaluated = evaluate(&case.fit, &case.scenario);
        let actual = match evaluated {
            Ok((result, tank)) => {
                let mut result = serde_json::to_value(result)
                    .map_err(|error| format!("case {id} result: {error}"))?;
                result["status"] = json!("calculated");
                if let Some(Value::Object(tank)) = tank {
                    for (key, value) in tank {
                        result[key] = value;
                    }
                }
                result
            }
            Err(error)
                if error.code.starts_with("unsupported_")
                    || error.code == "refine_engine_error" =>
            {
                if error.code == "refine_engine_error" {
                    engine_failures += 1;
                } else {
                    unsupported += 1;
                }
                report(format!("case {id} {error}"));
                continue;
            }
            Err(error) => json!({"status": "fixture_input_rejected", "code": error.code}),
        };
        let implicit_slots = matches!(options.engine, Engine::RefineLocal | Engine::RefineCatalog)
            && case
                .fit
                .modules
                .iter()
                .all(|module| module.slot_index.is_none());
        let differences = compare_case(expected, &actual, fields, resource_fields, implicit_slots);
        if differences.is_empty() {
            matched += 1;
        } else {
            for difference in differences {
                report(format!("case {id} {difference}"));
            }
        }
    }
    if matched == case_count {
        println!(
            "Matched {} case(s) against {}",
            matched,
            build_label(PYFA_BUILD)
        );
        Ok(())
    } else if options.all {
        let mismatched = case_count - matched - unreadable - unsupported - engine_failures;
        Err(format!(
            "Matched {matched} of {case_count} cases. {mismatched} differed, {unsupported} were unsupported, {unreadable} inputs could not be decoded, and {engine_failures} engine calls failed."
        ))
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
    if manifest.comparison.absolute_tolerance != ABSOLUTE_TOLERANCE
        || manifest.comparison.relative_tolerance != RELATIVE_TOLERANCE
    {
        return Err(format!(
            "{}: unsupported comparison tolerances. Expected absolute {ABSOLUTE_TOLERANCE:e} and relative {RELATIVE_TOLERANCE:e}.",
            path.display(),
        ));
    }
    // Schema 2 manifests predate the About metadata. Keep the required pins
    // explicit so adding an environment field cannot invalidate old fixtures.
    let mut declared = json!({
        "pyfa_release": build.pyfa_release,
        "pyfa_commit": build.pyfa_commit,
        "eve_client_build": build.eve_client_build,
        "eve_db_schema": build.eve_db_schema,
        "eve_db_sha256": build.eve_db_sha256,
        "oracle_source_sha256": PYFA_ORACLE_SOURCE_SHA256,
    });
    if manifest.provenance.get("eve_dump_unix_s").is_some() {
        declared["eve_dump_unix_s"] = json!(build.eve_dump_unix_s);
    }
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

fn selected_rows<T>(
    path: &Path,
    pin: &Artifact,
    selection: Option<&BTreeSet<String>>,
    keep: impl Fn(Value) -> T,
) -> Result<BTreeMap<String, T>, String> {
    let batch = selection.is_none();
    if batch && pin.rows > MAX_BATCH_CASES {
        return Err(format!(
            "{}: --all supports up to {MAX_BATCH_CASES} cases per artifact",
            path.display()
        ));
    }
    let limit = if batch {
        MAX_BATCH_ARTIFACT_BYTES + 1
    } else {
        u64::MAX
    };
    let mut reader = open(path)?.take(limit);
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
        if batch && reader.limit() == 0 {
            return Err(format!(
                "{}: --all supports up to {MAX_BATCH_ARTIFACT_BYTES} bytes per artifact",
                path.display()
            ));
        }
        count += 1;
        if batch && count > MAX_BATCH_CASES {
            return Err(format!(
                "{}: --all supports up to {MAX_BATCH_CASES} cases per artifact",
                path.display()
            ));
        }
        digest.update(&line);
        let location = || format!("{}:{count}", path.display());
        let row: Value =
            serde_json::from_slice(&line).map_err(|error| format!("{}: {error}", location()))?;
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{}: missing string id", location()))?;
        if selection.is_none_or(|ids| ids.contains(id)) {
            if rows.contains_key(id) {
                return Err(format!("{}: duplicate case {id}", location()));
            }
            rows.insert(id.to_owned(), keep(row));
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
    if let Some(missing) = selection.and_then(|ids| ids.iter().find(|id| !rows.contains_key(*id))) {
        return Err(format!("{}: missing case {missing}", path.display()));
    }
    Ok(rows)
}

fn compare_case(
    expected: &Value,
    actual: &Value,
    calculated_fields: &[&str],
    resource_fields: Option<&[&str]>,
    implicit_slots: bool,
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
            if *key == "fighter_squadrons"
                && expected.get(key).is_none()
                && actual.get(key).is_none()
            {
                continue;
            }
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
            let (source, nested) = expected_field(key);
            let value = expected.get(source);
            compare(
                &format!("expected.{key}"),
                match nested {
                    Some(field) => value.and_then(|tank| tank.get(field)),
                    None => value,
                },
                actual.get(key),
                &mut differences,
            );
            if *key == "modules" && implicit_slots {
                compare_implicit_slots(expected, actual, &mut differences);
            }
        }
    }
    differences
}

fn compare_implicit_slots(expected: &Value, actual: &Value, differences: &mut Vec<String>) {
    let (Some(expected), Some(actual)) =
        (expected["modules"].as_array(), actual["modules"].as_array())
    else {
        return;
    };
    let mut next_position = BTreeMap::<&str, u64>::new();
    for (row, (expected, actual)) in expected.iter().zip(actual).enumerate() {
        // The normalized Pyfa oracle appends modules without empty positions.
        // Its recorded order therefore determines the position within each rack.
        let Some(rack) = expected["slot"].as_str() else {
            differences.push(format!("expected.modules[{row}].slot is missing"));
            continue;
        };
        let position = next_position.entry(rack).or_default();
        let inferred = json!(*position);
        compare(
            &format!("expected.modules[{row}].slot_index"),
            Some(expected.get("slot_index").unwrap_or(&inferred)),
            actual.get("slot_index"),
            differences,
        );
        *position += 1;
    }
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
    if path == "expected.tactical_mode.signature_radius_m" {
        return true;
    }
    if path.starts_with("expected.fighter_squadrons[") {
        return path.ends_with(".max_velocity_m_per_s") || path.ends_with(".signature_radius_m");
    }
    [
        "expected.hp.",
        "expected.subsystem_attributes.",
        "expected.resonance.",
        "expected.tactical_mode.armor_resonance.",
        "expected.ehp.",
        "expected.paper_dps.",
        "expected.paper_volley_hp.",
        "expected.effective_shield_repair_hp_per_s",
        "expected.effective_sustained_shield_repair_hp_per_s",
        "expected.effective_armor_repair_hp_per_s",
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
    fn all_cases_and_explicit_cases_are_mutually_exclusive() {
        let error = parse_args(
            ["--all", "--case", "example"]
                .into_iter()
                .map(OsString::from),
        )
        .err()
        .unwrap();
        assert_eq!(error, "--all cannot be combined with --case");
    }

    #[test]
    fn all_cases_checks_the_row_budget_before_loading_input() {
        let pin = Artifact {
            rows: MAX_BATCH_CASES + 1,
            sha256: String::new(),
        };
        let error = selected_rows(Path::new("unopened.jsonl"), &pin, None, |row| row).unwrap_err();
        assert!(error.contains("supports up to 8192 cases per artifact"));
    }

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
        assert!(compare_case(&expected, &actual, CALCULATED_FIELDS, None, false).is_empty());

        let module = actual["modules"][0].as_object_mut().unwrap();
        module.remove("state");
        module.remove("charge_type_id");
        actual.as_object_mut().unwrap().remove("paper_volley_hp");
        let differences = compare_case(&expected, &actual, CALCULATED_FIELDS, None, false);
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

    #[test]
    fn compares_shield_repair_with_the_recorded_numeric_tolerances() {
        for (field, source) in [
            (
                "effective_shield_repair_hp_per_s",
                "effective_tank_hp_per_s",
            ),
            (
                "effective_sustained_shield_repair_hp_per_s",
                "effective_sustainable_tank_hp_per_s",
            ),
        ] {
            // Include the Pyfa last-place difference which originally failed the repair gate.
            for recorded in [
                0.0_f64,
                0.001,
                1.0,
                10.0,
                25.0,
                25.936357371264965,
                1e5,
                1e10,
            ] {
                let expected = json!({
                    "status": "calculated",
                    source: {"shieldRepair": recorded},
                });
                let tolerance = 1e-8_f64.max(1e-9 * recorded);
                for factor in [-2.0_f64, -0.5, 0.0, 1e-7, 0.5, 2.0] {
                    let observed = recorded + tolerance * factor;
                    let actual = json!({"status": "calculated", field: observed});
                    let differences = compare_case(&expected, &actual, &[field], None, false);
                    assert_eq!(
                        differences.is_empty(),
                        factor.abs() < 1.0,
                        "{field}: {recorded} vs {observed}: {differences:?}"
                    );
                }
                for actual in [
                    json!({"status": "calculated"}),
                    json!({"status": "calculated", field: null}),
                ] {
                    assert_eq!(
                        compare_case(&expected, &actual, &[field], None, false).len(),
                        1
                    );
                }
            }
        }
    }

    #[test]
    fn tolerances_never_mask_changes_in_module_identity_or_position() {
        for field in ["type_id", "charge_type_id", "slot_index"] {
            for value in [0.0_f64, 1.0, 7.0, 1045.0, 99999.0] {
                let mut expected = json!({
                    "status": "calculated",
                    "modules": [{"type_id": 1, "charge_type_id": 2, "slot_index": 3,
                                 "state": "active", "slot": "high"}],
                });
                expected["modules"][0][field] = json!(value);
                let mut actual = expected.clone();
                actual["modules"][0][field] = json!(value + 1e-10);
                let differences = compare_case(&expected, &actual, &["modules"], None, false);
                assert_eq!(differences.len(), 1);
                assert!(differences[0].contains(&format!("modules[0].{field}")));
            }
        }
    }

    #[test]
    fn implicit_positions_follow_the_recorded_pyfa_order_within_each_rack() {
        let expected = json!({"modules": [
            {"slot":"high"},{"slot":"low"},{"slot":"high"}
        ]});
        let mut actual = json!({"modules": [
            {"slot_index":0},{"slot_index":0},{"slot_index":1}
        ]});
        let mut differences = Vec::new();
        compare_implicit_slots(&expected, &actual, &mut differences);
        assert!(differences.is_empty());
        actual["modules"][2]["slot_index"] = json!(0);
        compare_implicit_slots(&expected, &actual, &mut differences);
        assert_eq!(
            differences,
            ["expected.modules[2].slot_index: expected 1, found 0"]
        );
    }
}
