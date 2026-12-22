use std::{collections::VecDeque, sync::Mutex};

use refine_core::{
    Direction, FitId, ItemId, Movement, PValue, RearmMinion, SolOwned, Value,
    stats::{StatCritOptions, StatDmgEntryApplied, StatTimeOptions, StatTimeOptionsSim},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{EvaluationError, FighterStack, preview::FleetPilot, refine_fighters};

pub(crate) const MAX_RANGE_M: f64 = 500_000.0;
const PLOT_INTERVALS: usize = 50;
const GRAPH_FIELD: &str = "metrics.fighter_range_graph";

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FighterRangeGraphRequest {
    /// 1–201 strictly increasing ranges, from 0 through 500000 m.
    pub ranges_m: Vec<f64>,
    /// The Kestrel target's speed as a percentage of its maximum under the selected pilot.
    pub target_speed_percent: f64,
    /// A Kestrel revision in this workspace. The default is a bare All 5 Kestrel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_revision: Option<u64>,
    /// The registered Kestrel's pilot. Defaults to All 5.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_pilot: Option<FleetPilot>,
    /// An optional closed plot interval in metres, ordered from start to end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plot_range_m: Option<[f64; 2]>,
    /// Ignore the attacker's target lock range, as in the Pyfa Damage Stats graph.
    #[serde(default)]
    pub ignore_lock_range: bool,
    /// Apply the Kestrel target's shield resistances after damage application.
    #[serde(default)]
    pub apply_target_resists: bool,
    /// Use the attacking fit's steady DPS with Pyfa Factor Reload enabled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub factor_reload: bool,
}

impl FighterRangeGraphRequest {
    pub(crate) fn validate(&self) -> Result<(), EvaluationError> {
        if !(1..=201).contains(&self.ranges_m.len())
            || self
                .ranges_m
                .iter()
                .any(|range| !(0.0..=MAX_RANGE_M).contains(range))
            || self.ranges_m.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(EvaluationError::new(
                "invalid_graph_request",
                "metrics.fighter_range_graph.ranges_m",
                "Supply 1 to 201 strictly increasing ranges in metres from 0 through 500000.",
            ));
        }
        if !(0.0..=100.0).contains(&self.target_speed_percent) {
            return Err(EvaluationError::new(
                "invalid_graph_request",
                "metrics.fighter_range_graph.target_speed_percent",
                "Supply a percentage from 0 through 100.",
            ));
        }
        if self.target_pilot.is_some() && self.target_revision.is_none() {
            return Err(EvaluationError::new(
                "invalid_graph_request",
                "metrics.fighter_range_graph.target_pilot",
                "Select a target_revision before specifying its pilot.",
            ));
        }
        if let Some([start, end]) = self.plot_range_m
            && (!(0.0..=MAX_RANGE_M).contains(&start)
                || !(0.0..=MAX_RANGE_M).contains(&end)
                || start > end)
        {
            return Err(EvaluationError::new(
                "invalid_graph_request",
                "metrics.fighter_range_graph.plot_range_m",
                "Supply ordered plot bounds from 0 through 500000 metres.",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct FighterRangeGraphEvaluation {
    pub source_lock_range_m: f64,
    pub target_signature_m: f64,
    pub target_speed_m_per_s: f64,
    pub x_unit: &'static str,
    pub dps_unit: &'static str,
    pub volley_unit: &'static str,
    /// Each row holds range, applied DPS and applied volley in that order.
    pub points: Vec<(f64, f64, f64)>,
    /// The workspace revision used as the target, when requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_revision: Option<u64>,
    /// The effective pilot of a registered target.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_pilot: Option<FleetPilot>,
    /// Pyfa Damage Stats plot samples in the same units and column order as points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plot_points: Option<Vec<(f64, f64, f64)>>,
}

pub(crate) struct FighterTarget {
    pub ship: ItemId,
    pub fit: FitId,
}

#[derive(Clone, Copy)]
pub(crate) struct FighterApplication {
    pub lock_range_m: f64,
    pub target_signature_m: f64,
    pub target_speed_m_per_s: f64,
    damage: (f64, f64),
}

impl FighterApplication {
    pub(crate) fn at(&self, range_m: f64, ignore_lock_range: bool) -> (f64, f64) {
        // Pyfa's distance graph converts kilometres back to metres before checking lock.
        self.at_normalized_range(range_m / 1000.0 * 1000.0, ignore_lock_range)
    }

    fn at_normalized_range(&self, range_m: f64, ignore_lock_range: bool) -> (f64, f64) {
        if ignore_lock_range || range_m <= self.lock_range_m {
            self.damage
        } else {
            (0.0, 0.0)
        }
    }

    pub(crate) fn range_graph(
        &self,
        request: &FighterRangeGraphRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<FighterRangeGraphEvaluation, EvaluationError> {
        let mut points = Vec::with_capacity(request.ranges_m.len());
        for &range in &request.ranges_m {
            check_graph_cancelled(cancelled)?;
            let (dps, volley) = self.at(range, request.ignore_lock_range);
            points.push((range, dps, volley));
        }
        let plot_points = request
            .plot_range_m
            .map(|range| self.plot(range, request.ignore_lock_range, cancelled))
            .transpose()?;
        Ok(FighterRangeGraphEvaluation {
            source_lock_range_m: self.lock_range_m,
            target_signature_m: self.target_signature_m,
            target_speed_m_per_s: self.target_speed_m_per_s,
            x_unit: "m",
            dps_unit: "HP/s",
            volley_unit: "HP",
            points,
            target_revision: request.target_revision,
            target_pilot: request.target_pilot,
            plot_points,
        })
    }

    fn plot(
        &self,
        [start, end]: [f64; 2],
        ignore_lock_range: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<(f64, f64, f64)>, EvaluationError> {
        let start = start / 1000.0 * 1000.0;
        let end = end / 1000.0 * 1000.0;
        let step = (end - start) / PLOT_INTERVALS as f64;
        let sample = |range| {
            let (dps, volley) = self.at_normalized_range(range, ignore_lock_range);
            (range, dps, volley)
        };
        check_graph_cancelled(cancelled)?;
        if step == 0.0 {
            return Ok(vec![sample(start)]);
        }
        let mut points = Vec::with_capacity(PLOT_INTERVALS + 3);
        let mut previous = sample(start);
        points.push(previous);
        for index in 1..=PLOT_INTERVALS {
            check_graph_cancelled(cancelled)?;
            let current = sample(start + step * index as f64);
            if (previous.1, previous.2) != (current.1, current.2) {
                // Firbolg damage only changes at the lock cutoff. Pyfa bisects that
                // interval twice and retains the resulting two intermediate samples.
                let middle = sample((previous.0 + current.0) / 2.0);
                if (previous.1, previous.2) != (middle.1, middle.2) {
                    points.extend([sample((previous.0 + middle.0) / 2.0), middle]);
                } else {
                    points.extend([middle, sample((middle.0 + current.0) / 2.0)]);
                }
            }
            points.push(current);
            previous = current;
        }
        Ok(points)
    }
}

fn check_graph_cancelled(cancelled: &dyn Fn() -> bool) -> Result<(), EvaluationError> {
    if cancelled() {
        return Err(EvaluationError::new(
            "cancelled",
            GRAPH_FIELD,
            "Fighter graph evaluation was cancelled.",
        ));
    }
    Ok(())
}

// A mobile Firbolg follows a single fitted recipient. Marker range and lock
// policy never change the projection. Only the recipient's movement changes.
pub(crate) struct Following {
    source: FitId,
    target: FighterTarget,
    lock_range_m: f64,
    target_signature_m: f64,
    max_speed: f64,
    active: bool,
}

pub(crate) fn follow(
    sol: &mut SolOwned,
    source_id: &FitId,
    stacks: &[FighterStack],
    fighters: &[ItemId],
    target: FighterTarget,
    active: bool,
) -> Result<Following, String> {
    let issue = |error: &dyn std::fmt::Display| error.to_string();
    let mut from = sol.get_fit(source_id).map_err(|error| issue(&error))?;
    let lock_range_m = from
        .stats()
        .get_stat_lock_range()
        .map_err(|error| issue(&error))?
        .into_f64();
    let mut target_fit = sol.get_fit(&target.fit).map_err(|error| issue(&error))?;
    let mut target_stats = target_fit.stats();
    let target_signature_m = target_stats
        .get_stat_sig_radius()
        .map_err(|error| issue(&error))?
        .into_f64();
    let max_speed = target_stats
        .get_stat_speed()
        .map_err(|error| issue(&error))?
        .into_f64();
    if active {
        let target_position = sol
            .get_ship(&target.ship)
            .map_err(|error| issue(&error))?
            .get_coordinates();
        for (id, stack) in fighters.iter().zip(stacks) {
            if stack.active
                && refine_fighters::active_effect_ids(stack).iter().any(|id| {
                    matches!(
                        *id as i32,
                        refine_fighters::MISSILES | refine_fighters::PRIMARY_ATTACK
                    )
                })
            {
                // Mobile Firbolgs catch the qualified Kestrel at every requested
                // speed. Their own range is zero while the requested range controls the carrier's lock.
                let mut fighter = sol.get_fighter(id).map_err(|error| issue(&error))?;
                fighter.set_coordinates(target_position);
                fighter
                    .add_proj(&target.ship)
                    .map_err(|error| issue(&error))?;
            }
        }
    }
    Ok(Following {
        source: *source_id,
        target,
        lock_range_m,
        target_signature_m,
        max_speed,
        active,
    })
}

impl Following {
    pub(crate) fn application(
        &self,
        sol: &mut SolOwned,
        speed_percent: f64,
        apply_resists: bool,
        factor_reload: bool,
    ) -> Result<FighterApplication, String> {
        let issue = |error: &dyn std::fmt::Display| error.to_string();
        let speed_fraction = speed_percent / 100.0;
        let lock_range_m = self.lock_range_m;
        let target_signature_m = self.target_signature_m;
        let target_speed_m_per_s = speed_fraction * self.max_speed;
        if !self.active {
            return Ok(FighterApplication {
                lock_range_m,
                target_signature_m,
                target_speed_m_per_s,
                damage: (0., 0.),
            });
        }
        let resistances = if apply_resists {
            Some(
                sol.get_fit(&self.target.fit)
                    .map_err(|e| issue(&e))?
                    .stats()
                    .get_stat_resists()
                    .map_err(|error| issue(&error))?
                    .shield,
            )
        } else {
            None
        };
        let mut ship = sol
            .get_ship(&self.target.ship)
            .map_err(|error| issue(&error))?;
        ship.set_movement(Movement {
            direction: Direction {
                azimuth: Value::default(),
                elevation: Value::default(),
            },
            speed: PValue::from_f64_checked(speed_fraction).map_err(|error| issue(&error))?,
        });
        let mut from = sol.get_fit(&self.source).map_err(|error| issue(&error))?;
        let damage = from
            .stats()
            .get_stat_dmg_applied(
                Default::default(),
                time_options(factor_reload),
                StatCritOptions::Exclude,
                &self.target.ship,
            )
            .map_err(|error| issue(&error))?;
        let damage = match resistances {
            Some(resistances) => damage.after_target_resists(resistances),
            None => damage,
        };
        Ok(FighterApplication {
            lock_range_m,
            target_signature_m,
            target_speed_m_per_s,
            damage: (total(damage.dps), total(damage.volley)),
        })
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct ApplicationKey {
    speed: u64,
    apply_resists: bool,
    factor_reload: bool,
}

struct Projection {
    sol: SolOwned,
    recent: VecDeque<(ApplicationKey, FighterApplication)>,
}

pub(crate) struct FittedPair {
    following: Following,
    projection: Mutex<Projection>,
}

impl FittedPair {
    pub(crate) fn new(sol: SolOwned, following: Following) -> Self {
        Self {
            following,
            projection: Mutex::new(Projection {
                sol,
                recent: VecDeque::new(),
            }),
        }
    }

    pub(crate) fn failed(&self) -> bool {
        self.projection.is_poisoned()
    }

    pub(crate) fn render(
        &self,
        request: &FighterRangeGraphRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<FighterRangeGraphEvaluation, EvaluationError> {
        let key = ApplicationKey {
            speed: request.target_speed_percent.to_bits(),
            apply_resists: request.apply_target_resists,
            factor_reload: request.factor_reload,
        };
        let application = {
            let mut state = self
                .projection
                .lock()
                .map_err(|_| engine_error(GRAPH_FIELD, &"The fighter projection stopped."))?;
            check_graph_cancelled(cancelled)?;
            if let Some((_, application)) = state.recent.iter().find(|(cached, _)| *cached == key) {
                *application
            } else {
                let application = self
                    .following
                    .application(
                        &mut state.sol,
                        request.target_speed_percent,
                        request.apply_target_resists,
                        request.factor_reload,
                    )
                    .map_err(|error| engine_error(GRAPH_FIELD, &error))?;
                check_graph_cancelled(cancelled)?;
                // Keep both reload choices and shield settings at two recent speeds.
                state.recent.push_front((key, application));
                state.recent.truncate(8);
                application
            }
        };
        application.range_graph(request, cancelled)
    }
}

pub(crate) fn time_options(factor_reload: bool) -> StatTimeOptions {
    if factor_reload {
        StatTimeOptions::Sim(StatTimeOptionsSim {
            rearm_minions: Some(RearmMinion::OnFirstEmpty),
            ..Default::default()
        })
    } else {
        Default::default()
    }
}

fn engine_error(field: &str, error: &dyn std::fmt::Display) -> EvaluationError {
    EvaluationError::new("refine_engine_error", field, error.to_string())
}

fn total(damage: StatDmgEntryApplied) -> f64 {
    [
        damage.em,
        damage.thermal,
        damage.kinetic,
        damage.explosive,
        damage.breacher,
    ]
    .into_iter()
    .map(PValue::into_f64)
    .sum()
}
