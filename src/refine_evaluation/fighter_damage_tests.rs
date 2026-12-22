use std::{env, fs, path::PathBuf};

use refine_core::{
    Coordinates, Direction, ItemCommon, Movement, PValue, SecZone, SecZoneCorruption, SkillLevel,
    SolOwned, Value, stats::StatCritOptions,
};
use serde::Deserialize;

use crate::{Fit, refine_data, refine_fighters};

use super::{RefineEvaluator, item_id};

#[derive(Deserialize)]
struct Case {
    case: String,
    fit: Fit,
    #[cfg(feature = "mcp-preview")]
    scenario: crate::Scenario,
    ignore_lock_range: bool,
    ignore_resists: bool,
    #[cfg(feature = "mcp-preview")]
    source_lock_range_m: f64,
    #[cfg(feature = "mcp-preview")]
    target_signature_m: f64,
    #[cfg(feature = "mcp-preview")]
    target_speed_m_per_s: f64,
    target_speed_percent: f64,
    points: Vec<(f64, f64, f64)>,
}

fn cases() -> Vec<Case> {
    let fixtures = env::var_os("RUFA_FIXTURES").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures"),
        PathBuf::from,
    );
    fs::read_to_string(fixtures.join("expected").join("firbolg-damage-range.jsonl"))
        .expect("read the registered Pyfa Firbolg graph fixtures")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn compare(context: &str, actual: f64, expected: f64) {
    let tolerance = 1e-8_f64.max(1e-9 * expected.abs().max(actual.abs()));
    assert!(
        (expected - actual).abs() <= tolerance,
        "{context}: expected {expected}, got {actual}",
    );
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and Firbolg graph fixtures"]
fn firbolg_following_a_target_uses_pyfa_application_rounding() {
    let database = env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB to pinned Pyfa eve.db");
    let evaluator = RefineEvaluator::open_catalog(database).unwrap();
    let all_five = SkillLevel::from_i32_checked(5).unwrap();
    let mut compared = 0;
    for witness in cases().into_iter().filter(|row| {
        !row.ignore_lock_range
            && row.ignore_resists
            && matches!(row.case.as_str(), "both" | "missile" | "gun" | "stowed")
    }) {
        let mut sol = SolOwned::new_with_pyfa_compatibility(evaluator.source.raw());
        sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
        let mut carrier = sol.add_fit();
        carrier.set_ship(item_id(refine_fighters::THANATOS), None, None);
        carrier.set_character(item_id(refine_data::LOCAL_CHARACTER));
        for &skill in &evaluator.skills {
            carrier.add_skill(item_id(skill), all_five).unwrap();
        }
        let carrier_id = carrier.get_fit_id();
        let [stack] = witness.fit.fighters.as_slice() else {
            panic!("expected one Firbolg squadron for {}", witness.case);
        };
        let fighter_id = refine_fighters::add(&mut carrier, stack);
        let origin = Coordinates::new(Value::default(), Value::default(), Value::default());
        let mut target = sol.add_fit();
        let target_id = target
            .set_ship(item_id(refine_data::KESTREL), Some(origin), None)
            .get_item_id();
        target.set_character(item_id(refine_data::LOCAL_CHARACTER));
        target.add_skill(item_id(3449), all_five).unwrap();
        sol.get_ship(&target_id).unwrap().set_movement(Movement {
            direction: Direction {
                azimuth: Value::default(),
                elevation: Value::default(),
            },
            speed: PValue::from_f64_checked(witness.target_speed_percent / 100.0).unwrap(),
        });
        if stack.active {
            let mut fighter = sol.get_fighter(&fighter_id).unwrap();
            fighter.set_coordinates(origin);
            fighter.add_proj(&target_id).unwrap();
        }
        let result = sol
            .get_fit(&carrier_id)
            .unwrap()
            .stats()
            .get_stat_dmg_applied(
                Default::default(),
                Default::default(),
                StatCritOptions::Exclude,
                &target_id,
            )
            .unwrap();
        let (_, dps, volley) = witness.points[0];
        compare(
            &format!("{}/DPS", witness.case),
            result.dps.thermal.into_f64(),
            dps,
        );
        compare(
            &format!("{}/volley", witness.case),
            result.volley.thermal.into_f64(),
            volley,
        );
        compared += 1;
    }
    assert_eq!(compared, 4);
}

#[cfg(feature = "mcp-preview")]
#[test]
#[ignore = "requires the pinned Pyfa eve.db and Firbolg graph fixtures"]
fn registered_firbolg_damage_graph_matches_pyfa() {
    use crate::preview::{DeriveFit, DeriveResult, Preview};
    use serde_json::json;

    let database = env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB to pinned Pyfa eve.db");
    let preview = Preview::open(std::path::Path::new(&database)).unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let mut compared = 0;
    let mut workspace = None;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            for witness in cases() {
                assert_eq!(witness.scenario.pilot.default_skill_level, 5);
                let registration = DeriveFit::Register {
                    workspace,
                    title: witness.case.clone(),
                    fit: Box::new(witness.fit),
                };
                let DeriveResult::Register {
                    workspace: id,
                    revision,
                    ..
                } = preview.derive(registration, &cancel).await.unwrap()
                else {
                    panic!("expected registered source")
                };
                workspace = Some(id);
                let request = serde_json::from_value(json!({
                    "workspace": id,
                    "revisions": [revision.id],
                    "pilots": ["all_5"],
                    "metrics": {
                        "kind": "fighter_range_graph",
                        "fighter_range_graph": {
                            "ranges_m": witness.points.iter().map(|p| p.0).collect::<Vec<_>>(),
                            "ignore_lock_range": witness.ignore_lock_range,
                            "apply_target_resists": !witness.ignore_resists,
                            "target_speed_percent": witness.target_speed_percent,
                        }
                    }
                }))
                .unwrap();
                let result = preview.evaluate(request, &cancel).await.unwrap();
                let row = serde_json::to_value(&result.variants[0]).unwrap();
                assert_eq!(row["outcome"], "complete", "{row}");
                let graph = &row["metrics"];
                let check = |field, actual, expected| {
                    compare(&format!("{}/{field}", witness.case), actual, expected)
                };
                check(
                    "lock range",
                    graph["source_lock_range_m"].as_f64().unwrap(),
                    witness.source_lock_range_m,
                );
                check(
                    "target signature",
                    graph["target_signature_m"].as_f64().unwrap(),
                    witness.target_signature_m,
                );
                check(
                    "target speed",
                    graph["target_speed_m_per_s"].as_f64().unwrap(),
                    witness.target_speed_m_per_s,
                );
                let points = graph["points"].as_array().unwrap();
                assert_eq!(points.len(), witness.points.len());
                for (actual, expected) in points.iter().zip(witness.points) {
                    check("range", actual[0].as_f64().unwrap(), expected.0);
                    check("DPS", actual[1].as_f64().unwrap(), expected.1);
                    check("volley", actual[2].as_f64().unwrap(), expected.2);
                    compared += 1;
                }
            }
        });
    assert_eq!(compared, 210);
}
