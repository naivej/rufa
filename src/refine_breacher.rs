//! All 5 Tholos paper damage against a target specified only by its total HP.
use refine_core::{ItemCommon, ItemId, MinionState, Mutation, SolOwned, Value};

use crate::refine_data::{aid, item_id};
use crate::refine_evaluation::engine_error;
use crate::{EvaluationError, Fit, ModuleState, Scenario, SystemSecurity, TypeId};

pub(crate) const THOLOS: TypeId = 85087;
pub(crate) const LAUNCHER: TypeId = 85084;
pub(crate) const POD: TypeId = 85088;
#[cfg(feature = "mcp-preview")]
pub(crate) const LAUNCHER_SUPPORT: crate::refine_data::ModuleSupport =
    crate::refine_data::ModuleSupport::new(LAUNCHER, refine_core::ModuleRack::High, true, &[POD]);
pub(crate) const SKILLS: [TypeId; 5] = [86260, 86261, 86262, 86263, 86264];
pub(crate) const MAX_TARGET_HP: u32 = 100_000;

// Private source items model a stationary target with only a hull HP attribute.
// A Refine mutation sets the hull HP without changing or rebuilding the shared source.
pub(super) const TARGET: TypeId = 901_020;
pub(super) const TARGET_MUTATED: TypeId = 901_021;
pub(super) const TARGET_MUTATOR: TypeId = 901_022;
pub(super) const HULL_HP: i32 = 9;

pub(super) fn uses_catalog_effects(id: TypeId) -> bool {
    matches!(id, THOLOS | LAUNCHER | POD) || SKILLS.contains(&id)
}

pub(crate) fn has_launcher(fit: &Fit) -> bool {
    fit.ship_type_id == THOLOS && fit.modules.iter().any(|module| module.type_id == LAUNCHER)
}

pub(crate) fn check_fit(fit: &Fit) -> Result<(), EvaluationError> {
    let [module] = fit.modules.as_slice() else {
        return Err(scope(
            "fit.modules",
            "Fit exactly one Small Breacher Pod Launcher.",
        ));
    };
    if fit.ship_type_id != THOLOS || module.type_id != LAUNCHER {
        return Err(scope(
            "fit.modules",
            "Use the Small Breacher Pod Launcher on Tholos.",
        ));
    }
    if !matches!(module.charge_type_id, None | Some(POD)) {
        return Err(scope(
            "fit.modules[0].charge_type_id",
            "Use SCARAB Breacher Pod S or leave the launcher unloaded.",
        ));
    }
    if module.state == Some(ModuleState::Overheated) {
        return Err(scope(
            "fit.modules[0].state",
            "Use active, online or offline.",
        ));
    }
    if module.slot_index.is_some_and(|pos| pos != 0) {
        return Err(scope(
            "fit.modules[0].slot_index",
            "Use high slot zero or omit the position.",
        ));
    }
    if module.range_m.is_some() || module.spool.is_some() || module.mutation.is_some() {
        return Err(scope(
            "fit.modules[0]",
            "Use the launcher without range, spool or mutation overrides.",
        ));
    }
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(scope(
            format!("fit.{field}"),
            "Use the Tholos with the launcher as its only equipment.",
        ));
    }
    Ok(())
}

pub(crate) fn check_scenario(scenario: &Scenario) -> Result<(), EvaluationError> {
    if scenario.pilot.default_skill_level != 5 || !scenario.pilot.skill_levels.is_empty() {
        return Err(scope(
            "scenario.pilot",
            "Use All 5 for the qualified Tholos.",
        ));
    }
    if scenario.factor_reload
        || scenario.implant_source != crate::ImplantSource::Fit
        || scenario.damage_pattern != [25.0; 4]
        || scenario.system_security != SystemSecurity::Hisec
    {
        return Err(scope(
            "scenario",
            "Use the local default settings with reload off.",
        ));
    }
    if scenario.target_hp.is_some_and(|hp| hp > MAX_TARGET_HP) {
        return Err(EvaluationError::new(
            "invalid_target_hp",
            "target_hp",
            format!("Use an integer from 0 to {MAX_TARGET_HP} HP."),
        ));
    }
    Ok(())
}

fn scope(field: impl Into<String>, detail: &'static str) -> EvaluationError {
    EvaluationError::new("unsupported_breacher_fit", field, detail)
}

pub(crate) fn add_target(sol: &mut SolOwned, hp: u32) -> Result<ItemId, EvaluationError> {
    let mut fit = sol.add_fit();
    let mut target = fit.add_drone(item_id(TARGET), MinionState::Engaging, None, None);
    let mut mutation = match target
        .mutate(item_id(TARGET_MUTATOR))
        .map_err(|error| engine_error("target_hp", error))?
    {
        Mutation::Effective(mutation) => mutation,
        Mutation::Dormant(_) => {
            return Err(engine_error("target_hp", "Refine could not set target HP."));
        }
    };
    mutation
        .get_full_mattr(aid(HULL_HP))
        .map_err(|error| engine_error("target_hp", error))?
        .set_value(Some(Value::from_f64_clamped(f64::from(hp))))
        .map_err(|error| engine_error("target_hp", error))?;
    Ok(target.get_item_id())
}
