#![cfg(feature = "refine-engine")]
use rufa::{CapacitorTrace, Fit, PYFA_BUILD, PYFA_ORACLE_SOURCE_SHA256, RefineEvaluator, Scenario};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{env, fs};

#[test]
#[ignore = "requires the pinned Pyfa eve.db and fixtures"]
fn kestrel_capacitor_trace_matches_pinned_pyfa() {
    let root = env::var("RUFA_FIXTURES").unwrap();
    let db = env::var("RUFA_EVE_DB").unwrap();
    let expected_root = format!("{root}/expected");
    let read = |path: &str| -> Vec<Value> {
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect()
    };
    let manifest: Value = serde_json::from_slice(
        &fs::read(format!("{expected_root}/capacitor-kestrel-manifest.json")).unwrap(),
    )
    .unwrap();
    let canonical: Value =
        serde_json::from_slice(&fs::read(format!("{expected_root}/manifest.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["fixture_schema"], 2);
    assert_eq!(manifest["provenance"], canonical["provenance"]);
    assert_eq!(
        manifest["provenance"]["pyfa_commit"],
        PYFA_BUILD.pyfa_commit
    );
    assert_eq!(
        manifest["provenance"]["eve_db_sha256"],
        PYFA_BUILD.eve_db_sha256
    );
    assert_eq!(
        manifest["provenance"]["oracle_source_sha256"],
        PYFA_ORACLE_SOURCE_SHA256
    );
    for (path, section) in [
        (
            format!("{root}/inputs/capacitor-kestrel.jsonl"),
            "input_files",
        ),
        (format!("{expected_root}/capacitor-kestrel.jsonl"), "files"),
    ] {
        let data = fs::read(path).unwrap();
        let pin = &manifest[section]["capacitor-kestrel.jsonl"];
        assert_eq!(pin["sha256"], format!("{:x}", Sha256::digest(&data)));
        assert_eq!(
            pin["rows"].as_u64().unwrap() as usize,
            data.split(|&b| b == b'\n')
                .filter(|line| !line.is_empty())
                .count()
        );
    }
    let inputs = read(&format!("{root}/inputs/capacitor-kestrel.jsonl"));
    let expected = read(&format!("{expected_root}/capacitor-kestrel.jsonl"));
    assert!(!inputs.is_empty(), "The capacitor fixture shard is empty");
    assert_eq!(
        inputs.len(),
        expected.len(),
        "The capacitor shard lost rows"
    );
    let evaluator = RefineEvaluator::open_local(db).unwrap();
    for (input, expected) in inputs.iter().zip(&expected) {
        assert_eq!(input["id"], expected["id"]);
        let mut fit: Fit = serde_json::from_value(input["fit"].clone()).unwrap();
        let mut scenario: Scenario = serde_json::from_value(input["scenario"].clone()).unwrap();
        let trace = scenario.capacitor_trace.take();
        let result = serde_json::to_value(
            evaluator
                .evaluate_capacitor(&fit, &scenario, trace)
                .unwrap(),
        )
        .unwrap();
        let mut positions = [0_u32; 3];
        for module in &mut fit.modules {
            let rack = match module.type_id {
                499 => 0,
                439 | 399 | 1195 | 377 => 1,
                _ => 2,
            };
            module.slot_index = Some(positions[rack]);
            positions[rack] += 1;
            if module.state.is_none() {
                module.state = Some(if matches!(module.type_id, 499 | 439 | 399) {
                    rufa::ModuleState::Active
                } else {
                    rufa::ModuleState::Online
                });
            }
        }
        let explicit = serde_json::to_value(
            evaluator
                .evaluate_capacitor(&fit, &scenario, trace)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(result, explicit);
        let summary =
            serde_json::to_value(evaluator.evaluate_capacitor(&fit, &scenario, None).unwrap())
                .unwrap();
        assert_eq!(summary["outcome"], result["outcome"]);
        assert!(summary["events"].is_null());
        let error = evaluator
            .evaluate_capacitor(
                &fit,
                &scenario,
                Some(CapacitorTrace {
                    starting_cap_gj: 200.0,
                    through_s: 601.0,
                }),
            )
            .unwrap_err();
        assert_eq!(error.code, "resource_limit");
        let cap = &expected["expected"]["capacitor"];
        let close = |a: &Value, b: &Value| {
            assert!(
                (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() < 1e-7,
                "{}: {a} != {b}",
                input["id"]
            )
        };
        if cap["stable"] == true {
            assert_eq!(result["outcome"]["kind"], "stable");
            assert!(
                (result["outcome"]["equilibrium_fraction"].as_f64().unwrap()
                    - cap["equilibrium_pct"].as_f64().unwrap() / 100.0)
                    .abs()
                    < 1e-9
            );
        } else {
            assert_eq!(result["outcome"]["kind"], "depletes");
            close(&result["outcome"]["duration_s"], &cap["duration_s"]);
        }
        let actual = result["events"].as_array().unwrap();
        let points = cap["events"].as_array().unwrap();
        assert_eq!(actual.len(), points.len(), "{}", input["id"]);
        for (a, b) in actual.iter().zip(points) {
            close(&a[0], &b[0]);
            close(&a[1], &b[1]);
        }
        assert!(
            evaluator
                .evaluate_capacitor(
                    &fit,
                    &scenario,
                    Some(CapacitorTrace {
                        starting_cap_gj: -1.0,
                        through_s: 1.0
                    })
                )
                .is_err()
        );
    }
}
