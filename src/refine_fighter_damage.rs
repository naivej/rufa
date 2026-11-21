use refine_core::{
    Coordinates, Direction, FitId, ItemCommon, ItemId, Movement, PValue, SkillLevel, SolOwned,
    Value,
    stats::{StatCritOptions, StatDmgEntryApplied},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{EvaluationError, FighterStack, Fit, refine_data, refine_fighters};

pub(crate) const MAX_RANGE_M: f64 = 500_000.0;

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FighterRangeGraphRequest {
    /// 1–201 strictly increasing ranges, from 0 through 500000 m.
    pub ranges_m: Vec<f64>,
    /// The bare Kestrel target's speed as a percentage of its All 5 maximum speed.
    pub target_speed_percent: f64,
    /// Ignore the attacker's target lock range, as in the Pyfa Damage Stats graph.
    #[serde(default)]
    pub ignore_lock_range: bool,
    /// Apply the bare Kestrel target's shield resistances after damage application.
    #[serde(default)]
    pub apply_target_resists: bool,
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
}

pub(crate) fn measure_range(
    sol: &mut SolOwned,
    source: &Fit,
    source_id: &FitId,
    fighters: &[ItemId],
    request: &FighterRangeGraphRequest,
    cancelled: &dyn Fn() -> bool,
) -> Result<FighterRangeGraphEvaluation, EvaluationError> {
    let field = "metrics.fighter_range_graph";
    let origin = Coordinates::new(Value::default(), Value::default(), Value::default());
    let mut target = sol.add_fit();
    let target_id = target
        .set_ship(
            refine_data::item_id(refine_data::KESTREL),
            Some(origin),
            None,
        )
        .get_item_id();
    target.set_character(refine_data::item_id(refine_data::LOCAL_CHARACTER));
    let all_five = SkillLevel::from_i32_checked(5).expect("All 5 skill level");
    target
        .add_skill(refine_data::item_id(3449), all_five)
        .map_err(|error| engine_error(field, &error))?;
    let target = FighterTarget {
        ship: target_id,
        fit: target.get_fit_id(),
        speed_percent: request.target_speed_percent,
        apply_resists: request.apply_target_resists,
    };
    let application = measure_following(sol, source_id, &source.fighters, fighters, target, true)
        .map_err(|error| engine_error(field, &error))?;
    let mut points = Vec::with_capacity(request.ranges_m.len());
    for &range in &request.ranges_m {
        if cancelled() {
            return Err(EvaluationError::new(
                "cancelled",
                field,
                "Fighter graph evaluation was cancelled.",
            ));
        }
        let (dps, volley) = application.at(range, request.ignore_lock_range);
        points.push((range, dps, volley));
    }
    Ok(FighterRangeGraphEvaluation {
        source_lock_range_m: application.lock_range_m,
        target_signature_m: application.target_signature_m,
        target_speed_m_per_s: application.target_speed_m_per_s,
        x_unit: "m",
        dps_unit: "HP/s",
        volley_unit: "HP",
        points,
    })
}

pub(crate) struct FighterTarget {
    pub ship: ItemId,
    pub fit: FitId,
    pub speed_percent: f64,
    pub apply_resists: bool,
}

pub(crate) struct FighterApplication {
    pub lock_range_m: f64,
    pub target_signature_m: f64,
    pub target_speed_m_per_s: f64,
    damage: (f64, f64),
}

impl FighterApplication {
    pub(crate) fn at(&self, range_m: f64, ignore_lock_range: bool) -> (f64, f64) {
        // Pyfa's distance graph converts kilometres back to metres before checking lock.
        if ignore_lock_range || range_m / 1000.0 * 1000.0 <= self.lock_range_m {
            self.damage
        } else {
            (0.0, 0.0)
        }
    }
}

pub(crate) fn measure_following(
    sol: &mut SolOwned,
    source_id: &FitId,
    stacks: &[FighterStack],
    fighters: &[ItemId],
    target: FighterTarget,
    active: bool,
) -> Result<FighterApplication, String> {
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
    let speed_fraction = target.speed_percent / 100.0;
    let target_speed_m_per_s = speed_fraction
        * target_stats
            .get_stat_speed()
            .map_err(|error| issue(&error))?
            .into_f64();
    let resistances = if target.apply_resists {
        Some(
            target_stats
                .get_stat_resists()
                .map_err(|error| issue(&error))?
                .shield,
        )
    } else {
        None
    };
    if !active {
        return Ok(FighterApplication {
            lock_range_m,
            target_signature_m,
            target_speed_m_per_s,
            damage: (0.0, 0.0),
        });
    }
    let mut ship = sol.get_ship(&target.ship).map_err(|error| issue(&error))?;
    let target_position = ship.get_coordinates();
    ship.set_movement(Movement {
        direction: Direction {
            azimuth: Value::default(),
            elevation: Value::default(),
        },
        speed: PValue::from_f64_checked(speed_fraction).map_err(|error| issue(&error))?,
    });
    for (id, stack) in fighters.iter().zip(stacks) {
        if stack.active
            && refine_fighters::active_effect_ids(stack).iter().any(|id| {
                matches!(
                    *id as i32,
                    refine_fighters::MISSILES | refine_fighters::PRIMARY_ATTACK
                )
            })
        {
            // Mobile Firbolgs catch the qualified bare Kestrel at every requested
            // speed. Their own range is zero while the requested range controls the carrier's lock.
            let mut fighter = sol.get_fighter(id).map_err(|error| issue(&error))?;
            fighter.set_coordinates(target_position);
            fighter
                .add_proj(&target.ship)
                .map_err(|error| issue(&error))?;
        }
    }
    let mut from = sol.get_fit(source_id).map_err(|error| issue(&error))?;
    let damage = from
        .stats()
        .get_stat_dmg_applied(
            Default::default(),
            Default::default(),
            StatCritOptions::Exclude,
            &target.ship,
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
