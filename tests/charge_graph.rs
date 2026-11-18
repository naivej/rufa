#![cfg(feature = "refine-engine")]
use rufa::{Fit, GraphAxis, GraphRequest, GraphSeries, RefineEvaluator, Scenario};
use serde::Deserialize;
use std::{collections::HashMap, env, fs, path::Path};

#[derive(Deserialize)]
struct Case {
    id: String,
    fit: Fit,
    scenario: Scenario,
}

#[derive(Deserialize)]
struct Expected {
    fit_case: String,
    damage_pattern: [f64; 4],
    series: GraphSeries,
    points: Vec<(f64, f64)>,
    samples_pct: Option<Vec<f64>>,
    x_unit: String,
    y_unit: String,
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and fixtures"]
fn charge_graph_samples_match_registered_pyfa_views() {
    let root = env::var("RUFA_FIXTURES").unwrap();
    let root = Path::new(&root);
    let cases: HashMap<_, _> = fs::read_to_string(root.join("inputs/capacitor-kestrel.jsonl"))
        .unwrap()
        .lines()
        .map(|line| {
            let mut case: Case = serde_json::from_str(line).unwrap();
            case.scenario.capacitor_trace = None;
            (case.id, (case.fit, case.scenario))
        })
        .collect();
    let evaluator = RefineEvaluator::open_local(env::var("RUFA_EVE_DB").unwrap()).unwrap();
    for (file, x_axis) in [
        ("charge-graph.jsonl", GraphAxis::Percentage),
        ("charge-amount-graph.jsonl", GraphAxis::Amount),
    ] {
        let expected = fs::read_to_string(root.join("expected/pyfa-v2.70.0").join(file)).unwrap();
        assert_eq!(expected.lines().count(), 80);
        for line in expected.lines() {
            let row: Expected = serde_json::from_str(line).unwrap();
            let (fit, scenario) = &cases[&row.fit_case];
            let mut scenario = scenario.clone();
            scenario.damage_pattern = row.damage_pattern;
            let request = GraphRequest {
                series: row.series,
                x_axis,
                simulated: false,
                plot_range_s: None,
                samples_s: vec![],
                starting_pct: None,
                samples_pct: row.samples_pct.unwrap_or_else(|| {
                    row.points
                        .iter()
                        .map(|(pct, _)| (pct * 2.0).round() / 2.0)
                        .collect()
                }),
            };
            let result = evaluator.evaluate_graph(fit, &scenario, &request).unwrap();
            assert_eq!(result.series, row.series);
            assert_eq!(result.x_unit, row.x_unit);
            assert_eq!(result.y_unit, row.y_unit);
            assert_eq!(result.points.len(), row.points.len());
            for ((x, y), (expected_x, expected_y)) in result.points.iter().zip(row.points) {
                assert!((x - expected_x).abs() < 1e-10);
                assert!(
                    (y - expected_y).abs() < 1e-8,
                    "{} {:?} {x} {}: {y} vs Pyfa {expected_y}",
                    row.fit_case,
                    row.series,
                    row.x_unit,
                );
            }
        }
    }
}

#[test]
fn graph_samples_reject_overflow_and_ambiguous_order() {
    for invalid in [
        vec![],
        vec![0.0; 202],
        vec![f64::NAN],
        vec![f64::INFINITY],
        vec![-0.01],
        vec![100.01],
        vec![20.0, 20.0],
        vec![50.0, 25.0],
    ] {
        assert!(
            GraphRequest {
                series: GraphSeries::ShieldAmountHp,
                x_axis: GraphAxis::Percentage,
                simulated: false,
                plot_range_s: None,
                samples_s: vec![],
                starting_pct: None,
                samples_pct: invalid
            }
            .validate()
            .is_err()
        );
    }
}

#[test]
fn passive_time_requires_explicit_valid_start_and_ordered_seconds() {
    let request = |samples_s, starting_pct, samples_pct| GraphRequest {
        series: GraphSeries::ShieldAmountHp,
        x_axis: GraphAxis::Time,
        simulated: false,
        plot_range_s: None,
        samples_pct,
        samples_s,
        starting_pct,
    };
    assert!(
        request(vec![0.0, 300.0, 3600.0], Some(0.0), vec![])
            .validate()
            .is_ok()
    );
    for (seconds, start, percentages) in [
        (vec![0.0], None, vec![]),
        (vec![0.0], Some(100.1), vec![]),
        (vec![0.0], Some(f64::NAN), vec![]),
        (vec![], Some(0.0), vec![]),
        (vec![0.0; 202], Some(0.0), vec![]),
        (vec![3600.1], Some(0.0), vec![]),
        (vec![1.0, 1.0], Some(0.0), vec![]),
        (vec![0.0], Some(0.0), vec![0.0]),
    ] {
        assert!(request(seconds, start, percentages).validate().is_err());
    }
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db and fixtures"]
fn effective_full_start_does_not_round_above_capacity() {
    let root = env::var("RUFA_FIXTURES").unwrap();
    let input =
        fs::read_to_string(Path::new(&root).join("inputs/capacitor-kestrel.jsonl")).unwrap();
    let mut case: Case = input
        .lines()
        .map(|line| serde_json::from_str::<Case>(line).unwrap())
        .find(|case| case.id == "cap-0-off-none-start-200-through-60")
        .unwrap();
    case.scenario.capacitor_trace = None;
    case.scenario.damage_pattern = [89.0, 11.0, 0.0, 0.0];
    let evaluator = RefineEvaluator::open_local(env::var("RUFA_EVE_DB").unwrap()).unwrap();
    let request = GraphRequest {
        series: GraphSeries::ShieldAmountEhp,
        x_axis: GraphAxis::Time,
        simulated: false,
        plot_range_s: None,
        samples_pct: vec![],
        samples_s: vec![0.0, 300.0],
        starting_pct: Some(100.0),
    };
    let result = evaluator
        .evaluate_graph(&case.fit, &case.scenario, &request)
        .unwrap();
    assert_eq!(result.points.len(), 2);
    for (_, amount) in result.points {
        assert!((amount - 994.859890565412).abs() < 1e-8);
    }
}

#[test]
fn simulated_capacitor_rejects_invalid_ranges_and_incompatible_series() {
    let mut request = GraphRequest {
        series: GraphSeries::CapacitorAmountGj,
        x_axis: GraphAxis::Time,
        samples_pct: vec![],
        samples_s: vec![0.0, 3600.0],
        starting_pct: None,
        simulated: true,
        plot_range_s: Some([0.0, 3600.0]),
    };
    assert!(request.validate().is_ok());
    for range in [[1.0, 0.0], [0.0, 3600.1], [f64::NAN, 1.0]] {
        request.plot_range_s = Some(range);
        assert!(request.validate().is_err());
    }
    request.plot_range_s = Some([40.0, 40.0]);
    assert!(request.validate().is_ok());
    request.plot_range_s = None;
    request.series = GraphSeries::ShieldAmountHp;
    assert!(request.validate().is_err());
    request.series = GraphSeries::CapacitorAmountGj;
    request.x_axis = GraphAxis::Percentage;
    assert!(request.validate().is_err());
}
