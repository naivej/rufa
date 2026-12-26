use std::collections::{HashMap, hash_map::Entry};

use refine_core::{
    ItemCommon, MinionState, Mutation, Value, pyfa_graph::MissileMagazine, stats::StatDmgApplied,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    MissileGraphEvaluator, MissileGraphRequest, MissileTarget, MissileTimeSeries,
    missile_engine_error, missile_resists, movement, origin,
};
use crate::{
    EvaluationError, Fit, Scenario, refine_data,
    time_graph::{TimeGraphError, missile_damage_time_graph},
};

const FIELD: &str = "metrics";
const MAX_SAMPLES: usize = 201;
const PLOT_INTERVALS: usize = 50;
pub(crate) const MAX_TARGET_AXIS: f64 = 10_000.0;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MissileTargetAxis {
    SpeedMPerS,
    SpeedPercent,
    SignatureM,
    SignaturePercent,
}

impl MissileTargetAxis {
    fn is_speed(self) -> bool {
        matches!(self, Self::SpeedMPerS | Self::SpeedPercent)
    }

    fn is_percent(self) -> bool {
        matches!(self, Self::SpeedPercent | Self::SignaturePercent)
    }

    fn unit(self) -> &'static str {
        match self {
            Self::SpeedMPerS => "m/s",
            Self::SignatureM => "m",
            Self::SpeedPercent | Self::SignaturePercent => "%",
        }
    }

    fn base(self, target: MissileTarget) -> f64 {
        if self.is_speed() {
            target.speed_m_per_s
        } else {
            target.signature_m
        }
    }

    fn to_physical(self, sample: f64, base: f64) -> f64 {
        if self.is_percent() {
            sample / 100.0 * base
        } else {
            sample
        }
    }

    fn display_value(self, sample: f64, base: f64) -> f64 {
        if self.is_percent() {
            sample * 100.0 / base
        } else {
            sample
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MissileTargetGraphRequest {
    /// One of the two Kestrel graph target profiles from describe_environment.
    pub target: MissileTarget,
    /// EM, thermal, kinetic and explosive resistance fractions. Defaults to zero.
    #[serde(default)]
    pub target_resistances: [f64; 4],
    /// Extra EM, thermal, kinetic and explosive layers. At most 64 curves including
    /// the base layer across all revisions and pilots. Read by_resistance in this order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 63))]
    pub resistance_sweep: Vec<[f64; 4]>,
    pub axis: MissileTargetAxis,
    pub series: MissileTimeSeries,
    /// Up to 201 strictly increasing values in the axis unit. Their physical values must be 0 through 10000.
    #[serde(default)]
    pub samples: Vec<f64>,
    /// Optional inclusive plot range in the axis unit, with at most 201 returned points.
    pub plot_range: Option<[f64; 2]>,
    /// Held surface distance in meters. Omit to disable range cutoffs.
    pub distance_m: Option<f64>,
    /// Held time in seconds. Omit for fitted DPS or volley. Damage requires a time, including zero.
    pub time_s: Option<f64>,
    /// Held target speed for a signature sweep, as a percentage of the profile's base speed. Defaults to 100.
    pub target_speed_percent: Option<f64>,
    /// Ignore the source's lock range. Defaults to true, matching Pyfa.
    #[serde(default = "super::default_true")]
    pub ignore_lock_range: bool,
}

impl MissileTargetGraphRequest {
    pub(crate) fn validate_for(&self, variants: usize) -> Result<(), EvaluationError> {
        MissileGraphRequest {
            target: Some(self.target),
            target_resistances: Some(self.target_resistances),
            resistance_sweep: Vec::new(),
            ranges_m: vec![self.distance_m.unwrap_or_default()],
            ignore_lock_range: self.ignore_lock_range,
        }
        .validate()
        .map_err(target_graph_error)?;
        if self.samples.len() > MAX_SAMPLES
            || (self.samples.is_empty() && self.plot_range.is_none())
        {
            return Err(issue(
                "resource_limit",
                "samples",
                "Supply up to 201 markers, a plot range, or both.",
            ));
        }
        let base = self.axis.base(self.target);
        let valid = |x| (0.0..=MAX_TARGET_AXIS).contains(&self.axis.to_physical(x, base));
        if self.samples.iter().copied().any(|x| !valid(x))
            || self.samples.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(issue(
                "invalid_graph_samples",
                "samples",
                "Use increasing axis values with physical values from 0 through 10000.",
            ));
        }
        if self
            .plot_range
            .is_some_and(|[a, b]| !valid(a) || !valid(b) || a > b)
        {
            return Err(issue(
                "invalid_graph_samples",
                "plot_range",
                "Use an ordered axis range with physical values from 0 through 10000.",
            ));
        }
        if self
            .time_s
            .is_some_and(|time| !(0.0..=2500.0).contains(&time))
            || (self.time_s.is_none() && matches!(self.series, MissileTimeSeries::Damage))
        {
            return Err(issue(
                "invalid_graph_time",
                "time_s",
                "Supply a time from 0 through 2500 seconds for damage. DPS and volley can omit time.",
            ));
        }
        if self.target_speed_percent.is_some_and(|percent| {
            self.axis.is_speed()
                || !(0.0..=MAX_TARGET_AXIS).contains(&(percent / 100.0 * self.target.speed_m_per_s))
        }) {
            return Err(issue(
                "invalid_graph_target",
                "target_speed_percent",
                "Supply a held speed only for a signature sweep, from 0 through 10000 m/s after percentage conversion.",
            ));
        }
        super::validate_sweep(&self.resistance_sweep, variants)
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct MissileTargetGraphEvaluation {
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    pub source_lock_range_m: f64,
    pub time_s: Option<f64>,
    pub distance_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_speed_m_per_s: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_signature_m: Option<f64>,
    pub markers: Vec<(f64, f64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plot: Option<Vec<(f64, f64)>>,
    /// Additional curves in resistance_sweep order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub by_resistance: Vec<MissileTargetCurve>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct MissileTargetCurve {
    /// Each (count, value) covers the next count consecutive samples.
    pub markers: Vec<(usize, f64)>,
    /// The adaptive plot uses its own coordinates for this target layer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plot: Option<Vec<(f64, f64)>>,
}

fn issue(code: &'static str, field: &str, detail: &str) -> EvaluationError {
    EvaluationError::new(code, format!("{FIELD}.{field}"), detail)
}

fn target_graph_error(mut error: EvaluationError) -> EvaluationError {
    if let Some(field) = error.field.strip_prefix("metrics") {
        error.field = format!(
            "{FIELD}{}",
            if field == ".ranges_m" {
                ".distance_m"
            } else {
                field
            }
        );
    }
    error
}

/// Only physical axes and distances affect the fitted damage. A timed
/// request also needs the launchers' magazine to render the selected series.
#[derive(Serialize)]
pub(crate) struct TargetSetup {
    target: MissileTarget,
    speed_axis: bool,
    fixed_speed: f64,
    distance_m: f64,
    ignore_lock_range: bool,
    samples: Vec<f64>,
    plot_range: Option<[f64; 2]>,
    timed: bool,
}

impl MissileTargetGraphRequest {
    fn physical_plot(&self) -> Option<[f64; 2]> {
        let base = self.axis.base(self.target);
        // Pyfa's plotted range input uses percentages for both display units.
        self.plot_range.map(|range| {
            range.map(|x| {
                let percent = if self.axis.is_percent() {
                    x
                } else {
                    x * 100.0 / base
                };
                percent / 100.0 * base
            })
        })
    }

    pub(crate) fn setup(&self) -> Result<TargetSetup, EvaluationError> {
        self.validate_for(1)?;
        let base = self.axis.base(self.target);
        Ok(TargetSetup {
            target: self.target,
            speed_axis: self.axis.is_speed(),
            fixed_speed: self.target_speed_percent.unwrap_or(100.0) / 100.0,
            distance_m: self.distance_m.unwrap_or_default() / 1000.0 * 1000.0,
            ignore_lock_range: self.ignore_lock_range,
            samples: self
                .samples
                .iter()
                .map(|&x| self.axis.to_physical(x, base))
                .collect(),
            plot_range: self.physical_plot(),
            timed: self.time_s.is_some(),
        })
    }
}

pub(crate) struct TargetInputs {
    lock: f64,
    magazine: Option<MissileMagazine>,
    // Exact physical coordinates, at most 201 markers and 201 plot samples.
    damage: HashMap<u64, StatDmgApplied>,
}

fn check_cancelled(cancelled: &dyn Fn() -> bool) -> Result<(), EvaluationError> {
    if cancelled() {
        return Err(EvaluationError::new(
            "cancelled",
            FIELD,
            "Missile target graph evaluation was cancelled.",
        ));
    }
    Ok(())
}

impl MissileGraphEvaluator {
    pub(crate) fn prepare_target(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        setup: TargetSetup,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<TargetInputs, EvaluationError> {
        check_cancelled(cancelled)?;
        let mut applied = self
            .prepare_launchers(fit, scenario, None)
            .map_err(target_graph_error)?;
        let target = setup.target;
        let fixed_speed = setup.fixed_speed;
        let magazine = setup
            .timed
            .then(|| applied.magazine().map_err(target_graph_error))
            .transpose()?;
        let [small, large] = refine_data::MISSILE_SWEEP_TARGETS;
        let [kind, _, mutator] = if target.radius_m == 25.0 {
            small
        } else {
            large
        };
        let mut target_fit = applied.sol.add_fit();
        let mut drone = target_fit.add_drone(
            refine_data::item_id(kind),
            MinionState::Engaging,
            Some(origin()),
            Some(movement(target.angle_deg, fixed_speed)),
        );
        if !setup.speed_axis {
            drone
                .mutate(refine_data::item_id(mutator))
                .map_err(|error| target_graph_error(missile_engine_error(&error)))?;
        }
        let target_id = drone.get_item_id();
        applied
            .add_projections(&target_id)
            .map_err(target_graph_error)?;
        // An unset distance disables range checks in Pyfa. The supported launchers have full range application at 0 m.
        applied
            .set_range(&target_id, setup.distance_m)
            .map_err(target_graph_error)?;

        let mut inputs = TargetInputs {
            lock: applied.lock,
            magazine,
            damage: HashMap::new(),
        };
        if !setup.ignore_lock_range && setup.distance_m > applied.lock {
            return Ok(inputs);
        }

        let mut sample = |value: f64| -> Result<[[f64; 5]; 2], EvaluationError> {
            check_cancelled(cancelled)?;
            let hit = match inputs.damage.entry(value.to_bits()) {
                Entry::Occupied(row) => row.into_mut(),
                Entry::Vacant(row) => {
                    let err = |error: &dyn std::fmt::Display| {
                        target_graph_error(missile_engine_error(error))
                    };
                    let mut drone = applied
                        .sol
                        .get_drone(&target_id)
                        .map_err(|error| err(&error))?;
                    if setup.speed_axis {
                        drone
                            .set_movement(movement(target.angle_deg, value / target.speed_m_per_s));
                    } else {
                        let Some(Mutation::Effective(mut mutation)) = drone.get_mutation() else {
                            return Err(issue(
                                "refine_engine_error",
                                "target",
                                "Refine could not set the target signature.",
                            ));
                        };
                        mutation
                            .get_full_mattr(refine_data::aid(refine_data::SIGNATURE_RADIUS))
                            .map_err(|error| err(&error))?
                            .set_value(Some(Value::from_f64_clamped(value)))
                            .map_err(|error| err(&error))?;
                    }
                    row.insert(applied.damage(&target_id).map_err(target_graph_error)?)
                }
            };
            Ok([super::components(&hit.dps), super::components(&hit.volley)])
        };
        for value in setup.samples {
            sample(value)?;
        }
        if let Some(range) = setup.plot_range {
            // Equal components give the same displayed damage under every
            // resistance and schedule. Resolve every possible subdivision
            // here, then select only the ones Pyfa displays during rendering.
            smooth_plot(range, sample, |_, _| {})?;
        }
        Ok(inputs)
    }
}

impl TargetInputs {
    pub(crate) fn heap_bytes(&self) -> usize {
        // Allow for empty buckets and control bytes as well as occupied rows.
        self.damage.capacity() * (size_of::<(u64, StatDmgApplied)>() + 1) * 8 / 7
    }

    pub(crate) fn render(
        &self,
        request: &MissileTargetGraphRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<MissileTargetGraphEvaluation, EvaluationError> {
        let target = request.target;
        let axis = request.axis;
        let base = axis.base(target);
        let fixed_speed = request.target_speed_percent.unwrap_or(100.0) / 100.0;
        let time_factor = request
            .time_s
            .map(|time| {
                let magazine = self.magazine.expect("a timed sweep fits the magazine");
                // The four identical launchers use one schedule. Sample it once per volley HP.
                missile_damage_time_graph(magazine, 1.0, request.series, &[time], None, cancelled)
                    .map(|graph| graph.markers[0].1)
                    .map_err(|error| match error {
                        TimeGraphError::Cancelled => EvaluationError::new(
                            "cancelled",
                            FIELD,
                            "Missile target graph evaluation was cancelled.",
                        ),
                        TimeGraphError::PointLimit => issue(
                            "resource_limit",
                            "time_s",
                            "The magazine generates too many events.",
                        ),
                        TimeGraphError::InvalidInput => issue(
                            "refine_engine_error",
                            "time_s",
                            "The fitted missile magazine could not be sampled.",
                        ),
                    })
            })
            .transpose()?;
        let render = |layer| {
            let resists = missile_resists(layer);
            let sample = |value: f64| -> Result<f64, EvaluationError> {
                check_cancelled(cancelled)?;
                if self.damage.is_empty() || time_factor == Some(0.) {
                    return Ok(0.);
                }
                let hit = &self.damage[&value.to_bits()];
                let (dps, volley) = super::after_resists(hit, resists);
                Ok(match (request.series, time_factor) {
                    (_, Some(factor)) => volley * factor,
                    (MissileTimeSeries::Dps, None) => dps,
                    (MissileTimeSeries::Volley | MissileTimeSeries::Damage, None) => volley,
                })
            };
            let markers = request
                .samples
                .iter()
                .map(|&x| Ok((x, sample(axis.to_physical(x, base))?)))
                .collect::<Result<Vec<_>, EvaluationError>>()?;
            let plot = request
                .physical_plot()
                .map(|range| {
                    let mut points = Vec::new();
                    smooth_plot(range, sample, |x, y| {
                        points.push((axis.display_value(x, base), y))
                    })?;
                    Ok::<_, EvaluationError>(points)
                })
                .transpose()?;
            Ok::<_, EvaluationError>((markers, plot))
        };
        let (markers, plot) = render(request.target_resistances)?;
        // Full mitigation or a timing cutoff can remove subdivisions. Keep
        // Pyfa's adaptive coordinates for each layer independently.
        let by_resistance = request
            .resistance_sweep
            .iter()
            .map(|&layer| {
                let (samples, plot) = render(layer)?;
                let markers = samples
                    .chunk_by(|a, b| a.1 == b.1)
                    .map(|run| (run.len(), run[0].1))
                    .collect();
                Ok::<_, EvaluationError>(MissileTargetCurve { markers, plot })
            })
            .collect::<Result<_, _>>()?;
        Ok(MissileTargetGraphEvaluation {
            x_unit: axis.unit(),
            y_unit: if matches!(request.series, MissileTimeSeries::Dps) {
                "HP/s"
            } else {
                "HP"
            },
            source_lock_range_m: self.lock,
            time_s: request.time_s,
            distance_m: request.distance_m,
            target_speed_m_per_s: (!axis.is_speed()).then_some(fixed_speed * target.speed_m_per_s),
            target_signature_m: axis.is_speed().then_some(target.signature_m),
            markers,
            plot,
            by_resistance,
        })
    }
}

fn smooth_plot<T: Copy + PartialEq>(
    [min, max]: [f64; 2],
    mut sample: impl FnMut(f64) -> Result<T, EvaluationError>,
    mut emit: impl FnMut(f64, T),
) -> Result<(), EvaluationError> {
    let step = (max - min) / PLOT_INTERVALS as f64;
    let mut previous = (min, sample(min)?);
    emit(previous.0, previous.1);
    if step == 0.0 {
        return Ok(());
    }
    // Pyfa's Damage Stats smooth getter inserts up to three midpoints when adjacent values differ.
    for index in 1..=PLOT_INTERVALS {
        let x = min + step * index as f64;
        let y = sample(x)?;
        if previous.1 != y {
            let mid_x = (previous.0 + x) / 2.0;
            let mid_y = sample(mid_x)?;
            if previous.1 != mid_y {
                let x = (previous.0 + mid_x) / 2.0;
                emit(x, sample(x)?);
            }
            emit(mid_x, mid_y);
            if mid_y != y {
                let x = (mid_x + x) / 2.0;
                emit(x, sample(x)?);
            }
        }
        emit(x, y);
        previous = (x, y);
    }
    Ok(())
}
