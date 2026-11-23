use refine_core::{ItemCommon, ItemId, Sol};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    EvaluationError, Fit, ModuleState, ResolvedModule, Slot, TypeId,
    refine_data::{KESTREL, aid},
    refine_evaluation::engine_error,
};

const LIGHT_MISSILE_LAUNCHER_I: TypeId = 499;
const SCOURGE_LIGHT_MISSILE: TypeId = 210;
const SPEED: i32 = 51;

pub(crate) const COVERAGE: &str = "All 5 Kestrel with only three Light Missile Launcher I loaded with Scourge Light Missile in high slots 0 through 2. Use active or overheated on each launcher.";

pub(crate) fn is_heat_launcher(type_id: TypeId, charge_type_id: Option<TypeId>) -> bool {
    type_id == LIGHT_MISSILE_LAUNCHER_I && charge_type_id == Some(SCOURGE_LIGHT_MISSILE)
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RackHeatEvaluation {
    pub modules: Vec<RackHeatModule>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RackHeatModule {
    pub slot: Slot,
    pub slot_index: u32,
    pub type_id: TypeId,
    pub charge_type_id: TypeId,
    pub state: ModuleState,
    /// Fitted launcher cycle in milliseconds.
    pub cycle_ms: f64,
    /// The Pyfa Heat cell. Null for an active launcher.
    pub heat: Option<HeatEstimate>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct HeatEstimate {
    /// Probability of heat damage, as a fraction, 10 seconds after a cold start.
    pub damage_probability_at_10s: f64,
    /// Probability of heat damage, as a fraction, 60 seconds after a cold start.
    pub damage_probability_at_60s: f64,
    /// Pyfa's floored estimate of cycles until burnout.
    pub burnout_cycles: u64,
    /// Estimated elapsed seconds until burnout.
    pub burnout_time_s: f64,
}

fn unsupported_fit(field: &'static str) -> EvaluationError {
    EvaluationError::new("unsupported_rack_heat_fit", field, COVERAGE)
}

pub(crate) fn check_fit(fit: &Fit) -> Result<(), EvaluationError> {
    if fit.ship_type_id != KESTREL {
        return Err(unsupported_fit("fit.ship_type_id"));
    }
    if fit.mode_type_id.is_some()
        || !fit.cargo.is_empty()
        || !fit.drones.is_empty()
        || !fit.fighters.is_empty()
        || !fit.implants.is_empty()
        || !fit.boosters.is_empty()
    {
        return Err(unsupported_fit("fit"));
    }
    if fit.modules.len() != 3
        || fit.modules.iter().any(|module| {
            !is_heat_launcher(module.type_id, module.charge_type_id)
                || module.range_m.is_some()
                || module.spool.is_some()
                || module.mutation.is_some()
        })
    {
        return Err(unsupported_fit("fit.modules"));
    }
    Ok(())
}

pub(crate) fn check_saved_fit(fit: &Fit) -> Result<(), EvaluationError> {
    check_fit(fit)?;
    if !(0..3).all(|index| {
        fit.modules.iter().any(|module| {
            module.slot_index == Some(index)
                && matches!(
                    module.state,
                    Some(ModuleState::Active | ModuleState::Overheated)
                )
        })
    }) {
        return Err(unsupported_fit("fit.modules"));
    }
    Ok(())
}

pub(crate) fn measure(
    sol: &mut Sol,
    modules: Vec<ResolvedModule>,
    module_ids: Vec<ItemId>,
) -> Result<RackHeatEvaluation, EvaluationError> {
    let mut fitted: Vec<_> = modules.into_iter().zip(module_ids).collect();
    fitted.sort_unstable_by_key(|(module, _)| module.slot_index);
    if fitted.iter().enumerate().any(|(index, (module, _))| {
        module.slot != Slot::High
            || module.slot_index != Some(index as u32)
            || !matches!(module.state, ModuleState::Active | ModuleState::Overheated)
    }) {
        return Err(unsupported_fit("fit.modules"));
    }
    let mut rows = Vec::with_capacity(fitted.len());
    for (slot_index, (resolved, id)) in fitted.into_iter().enumerate() {
        let mut module = sol
            .get_module(&id)
            .map_err(|error| engine_error("fit.modules", error))?;
        let cycle_ms = module
            .get_attr(&aid(SPEED))
            .map_err(|error| engine_error("fit.modules", error))?
            .modified
            .into_f64();
        let heat = module.get_pyfa_heat().and_then(|heat| {
            let burnout = heat.burnout()?;
            Some(HeatEstimate {
                damage_probability_at_10s: heat.damage_probability(10.0)?,
                damage_probability_at_60s: heat.damage_probability(60.0)?,
                burnout_cycles: burnout.cycles,
                burnout_time_s: burnout.time_s,
            })
        });
        if resolved.state == ModuleState::Overheated && heat.is_none() {
            return Err(engine_error(
                "fit.modules",
                "Refine could not calculate the overheated launcher's Heat estimate",
            ));
        }
        let charge_type_id = resolved.charge_type_id.ok_or_else(|| {
            engine_error("fit.modules", "Refine did not load the launcher's charge")
        })?;
        rows.push(RackHeatModule {
            slot: resolved.slot,
            slot_index: slot_index as u32,
            type_id: resolved.type_id,
            charge_type_id,
            state: resolved.state,
            cycle_ms,
            heat,
        });
    }
    Ok(RackHeatEvaluation { modules: rows })
}
