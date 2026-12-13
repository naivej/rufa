//! Fitted per-unit readouts for the qualified Pyfa drone and fighter bays.

use refine_core::{DpsProfile, ItemCommon, ItemId, SolOwned, UnitInterval, stats::StatTimeOptions};

use crate::{
    EvaluationError, Fit, TypeId, refine_data::aid, refine_evaluation::engine_error,
    refine_fighters,
};

#[derive(Clone, Debug, serde::Serialize, schemars::JsonSchema)]
pub struct BaySurvivalMetrics {
    pub calculation_source: &'static str,
    /// One result for each stack in the input fit's bay order.
    pub bay_survival: Vec<BaySurvivalRow>,
}

#[derive(Clone, Debug, serde::Serialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BaySurvivalRow {
    Drone {
        stack_index: usize,
        type_id: TypeId,
        quantity: u32,
        active_quantity: u32,
        /// Fitted optimal range in metres, before falloff.
        optimal_m: f64,
        falloff_m: f64,
        /// Pyfa's Miscellanea score, normalized to 40,000 m signature resolution.
        normalized_tracking: f64,
        #[serde(flatten)]
        stats: BaySurvivalStats,
    },
    Fighter {
        stack_index: usize,
        type_id: TypeId,
        quantity: u32,
        active: bool,
        /// Ability IDs selected in the fit.
        active_effect_ids: Vec<u32>,
        /// Ability IDs running in the calculation.
        effective_active_effect_ids: Vec<u32>,
        #[serde(flatten)]
        stats: BaySurvivalStats,
    },
}

#[derive(Clone, Debug, serde::Serialize, schemars::JsonSchema)]
pub struct BaySurvivalStats {
    /// Fitted shield, armor and hull HP added together for one unit.
    pub hp: f64,
    /// Fitted effective shield, armor and hull HP added together for one unit.
    pub ehp: f64,
    /// Passive shield regeneration in HP/s at 25% shield for one unit.
    pub shield_regen_hp_per_s: f64,
    /// Passive shield regeneration in EHP/s at 25% shield for one unit.
    pub effective_shield_regen_ehp_per_s: f64,
    pub max_velocity_m_per_s: f64,
}

pub(crate) fn measure(
    sol: &mut SolOwned,
    fit: &Fit,
    drone_ids: &[ItemId],
    fighter_ids: &[ItemId],
    damage: DpsProfile,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<BaySurvivalMetrics, EvaluationError> {
    let mut bay_survival = Vec::with_capacity(drone_ids.len() + fighter_ids.len());
    for (stack_index, (stack, id)) in fit.drones.iter().zip(drone_ids).enumerate() {
        check_cancelled(is_cancelled)?;
        let field = format!("fit.drones[{stack_index}]");
        let mut drone = sol
            .get_drone(id)
            .map_err(|error| engine_error(&field, error))?;
        let mut attribute = |id| {
            drone
                .get_attr(&aid(id))
                .map(|attr| attr.modified.into_f64())
                .map_err(|error| engine_error(&field, error))
        };
        let resolution = attribute(620)?;
        if resolution <= 0.0 {
            return Err(engine_error(
                &field,
                "Drone signature resolution must be positive",
            ));
        }
        bay_survival.push(BaySurvivalRow::Drone {
            stack_index,
            type_id: stack.type_id,
            quantity: stack.quantity,
            active_quantity: stack.active_quantity,
            optimal_m: attribute(54)?,
            falloff_m: attribute(158)?,
            normalized_tracking: attribute(160)? * 40_000.0 / resolution,
            stats: measure_unit(&mut drone, damage, &field)?,
        });
    }
    for (stack_index, (stack, id)) in fit.fighters.iter().zip(fighter_ids).enumerate() {
        check_cancelled(is_cancelled)?;
        let field = format!("fit.fighters[{stack_index}]");
        let mut fighter = sol
            .get_fighter(id)
            .map_err(|error| engine_error(&field, error))?;
        let (active_effect_ids, effective_active_effect_ids) =
            refine_fighters::observe_abilities(&mut fighter, stack)
                .map_err(|error| engine_error(&field, error))?;
        bay_survival.push(BaySurvivalRow::Fighter {
            stack_index,
            type_id: stack.type_id,
            quantity: stack.quantity,
            active: stack.active,
            active_effect_ids,
            effective_active_effect_ids,
            stats: measure_unit(&mut fighter, damage, &field)?,
        });
    }
    Ok(BaySurvivalMetrics {
        calculation_source: "refine",
        bay_survival,
    })
}

fn check_cancelled(is_cancelled: &dyn Fn() -> bool) -> Result<(), EvaluationError> {
    if is_cancelled() {
        return Err(EvaluationError::new(
            "cancelled",
            "evaluation",
            "The evaluation request was cancelled.",
        ));
    }
    Ok(())
}

fn measure_unit(
    item: &mut impl ItemCommon,
    damage: DpsProfile,
    field: &str,
) -> Result<BaySurvivalStats, EvaluationError> {
    const PEAK_SHIELD: UnitInterval = UnitInterval::from_f64_clamped(0.25);
    let max_velocity_m_per_s = item
        .get_attr(&aid(37))
        .map_err(|error| engine_error(field, error))?
        .modified
        .into_f64();
    let mut stats = item.stats();
    let hp = stats
        .get_stat_hp()
        .map_err(|error| engine_error(field, error))?;
    let ehp = stats
        .get_stat_ehp(Some(damage))
        .map_err(|error| engine_error(field, error))?;
    let recharge = stats
        .get_stat_rps(StatTimeOptions::default(), PEAK_SHIELD)
        .map_err(|error| engine_error(field, error))?
        .shield
        .regen;
    let effective_recharge = stats
        .get_stat_erps(Some(damage), StatTimeOptions::default(), PEAK_SHIELD)
        .map_err(|error| engine_error(field, error))?
        .shield;
    Ok(BaySurvivalStats {
        hp: hp.shield.buffer.into_f64() + hp.armor.buffer.into_f64() + hp.hull.buffer.into_f64(),
        // Pyfa falls back to the raw value when the damage divisor is zero.
        ehp: ehp
            .shield
            .map_or(hp.shield.buffer, |layer| layer.buffer)
            .into_f64()
            + ehp
                .armor
                .map_or(hp.armor.buffer, |layer| layer.buffer)
                .into_f64()
            + ehp
                .hull
                .map_or(hp.hull.buffer, |layer| layer.buffer)
                .into_f64(),
        shield_regen_hp_per_s: recharge.into_f64(),
        effective_shield_regen_ehp_per_s: effective_recharge
            .map_or(recharge, |layer| layer.regen)
            .into_f64(),
        max_velocity_m_per_s,
    })
}
