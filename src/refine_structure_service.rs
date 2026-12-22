use refine_core::{ItemCommon, SecZone, SecZoneCorruption, ServiceState, SolOwned, Src};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    EvaluationError, Fit, Module, ModuleState, Scenario, TypeId,
    refine_data::{aid, item_id},
    refine_evaluation::engine_error,
    refine_structure_targeting::ASTRAHUS,
};

pub(crate) const MANUFACTURING_PLANT: TypeId = 35878;
pub(crate) const SERVICE_SLOTS: usize = 3;

pub(crate) fn applies(fit: &Fit) -> bool {
    fit.ship_type_id == ASTRAHUS
        && (fit.modules.is_empty()
            || fit
                .modules
                .iter()
                .any(|module| module.type_id == MANUFACTURING_PLANT))
}

fn unsupported_fit(field: impl Into<String>) -> EvaluationError {
    EvaluationError::new(
        "unsupported_structure_service_fit",
        field,
        "Use a bare Astrahus (35832) or fit only one offline or online Standup Manufacturing Plant I (35878) in service slot zero.",
    )
}

fn checked_service(fit: &Fit) -> Result<Option<&Module>, EvaluationError> {
    if fit.ship_type_id != ASTRAHUS {
        return Err(unsupported_fit("fit.ship_type_id"));
    }
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(unsupported_fit(format!("fit.{field}")));
    }
    let module = match fit.modules.as_slice() {
        [] => return Ok(None),
        [module] => module,
        _ => return Err(unsupported_fit("fit.modules")),
    };
    if let Some(field) = [
        ("type_id", module.type_id != MANUFACTURING_PLANT),
        (
            "slot_index",
            module.slot_index.is_some_and(|index| index != 0),
        ),
        (
            "state",
            matches!(
                module.state,
                Some(ModuleState::Active | ModuleState::Overheated)
            ),
        ),
        ("charge_type_id", module.charge_type_id.is_some()),
        ("mutation", module.mutation.is_some()),
        ("range_m", module.range_m.is_some()),
        ("spool", module.spool.is_some()),
    ]
    .into_iter()
    .find_map(|(field, invalid)| invalid.then_some(field))
    {
        return Err(unsupported_fit(format!("fit.modules[0].{field}")));
    }
    Ok(Some(module))
}

pub(crate) fn normalize(mut fit: Fit) -> Result<Fit, EvaluationError> {
    checked_service(&fit)?;
    if let Some(module) = fit.modules.first_mut() {
        module.slot_index.get_or_insert(0);
        module.state.get_or_insert(ModuleState::Online);
    }
    Ok(fit)
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct ServiceMetrics {
    /// The fitted plant, or null when the service rack is empty.
    pub service: Option<FittedService>,
    pub used_service_slots: u32,
    pub total_service_slots: u32,
    pub used_cpu_tf: f64,
    pub total_cpu_tf: f64,
    pub used_powergrid_mw: f64,
    pub total_powergrid_mw: f64,
    pub power_state_hp_multiplier: f64,
    pub shield_hp: f64,
    pub armor_hp: f64,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct FittedService {
    pub type_id: TypeId,
    pub slot_index: u32,
    pub state: ModuleState,
    /// Fitted per-cycle fuel requirement, including when the service is offline.
    pub fuel_blocks_per_cycle: f64,
    /// Fitted fuel requirement for onlining the service.
    pub fuel_blocks_to_online: f64,
}

pub(crate) fn evaluate(
    source: &Src,
    fit: &Fit,
    scenario: &Scenario,
) -> Result<ServiceMetrics, EvaluationError> {
    let service = checked_service(fit)?;
    if scenario.pilot.default_skill_level != 5 || !scenario.pilot.skill_levels.is_empty() {
        return Err(EvaluationError::new(
            "unsupported_pilot",
            "pilot",
            "Use All 5 for the qualified Astrahus service comparison.",
        ));
    }
    let mut sol = SolOwned::new_with_pyfa_compatibility(source);
    sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
    let mut native = sol.add_fit();
    native.set_ship(item_id(fit.ship_type_id), None, None);
    let service = if let Some(module) = service {
        let state = if module.state == Some(ModuleState::Offline) {
            ServiceState::Offline
        } else {
            ServiceState::Online
        };
        let pos =
            refine_core::OrderedPos::from_usize_checked(module.slot_index.unwrap_or(0) as usize)
                .map_err(|error| engine_error("fit.modules[0].slot_index", error))?;
        let mut item = native
            .add_service(
                refine_core::AddMode::Replace(pos),
                item_id(module.type_id),
                state,
            )
            .map_err(|error| engine_error("fit.modules[0].slot_index", error))?;
        Some(FittedService {
            type_id: module.type_id,
            slot_index: module.slot_index.unwrap_or(0),
            state: match item.get_state() {
                ServiceState::Offline => ModuleState::Offline,
                ServiceState::Online => ModuleState::Online,
                ServiceState::Disabled => {
                    return Err(engine_error(
                        "metrics.service.state",
                        "Fitted service was disabled",
                    ));
                }
            },
            fuel_blocks_per_cycle: item
                .get_attr(&aid(2109))
                .map_err(|error| engine_error("metrics.service.fuel_blocks_per_cycle", error))?
                .modified
                .into_f64(),
            fuel_blocks_to_online: item
                .get_attr(&aid(2110))
                .map_err(|error| engine_error("metrics.service.fuel_blocks_to_online", error))?
                .modified
                .into_f64(),
        })
    } else {
        None
    };
    let power_state_hp_multiplier = native
        .get_ship()
        .expect("Astrahus was fitted")
        .get_attr(&aid(2743))
        .map_err(|error| engine_error("metrics.power_state_hp_multiplier", error))?
        .modified
        .into_f64();
    let mut stats = native.stats();
    let slots = stats.get_stat_service_slots();
    let cpu = stats.get_stat_cpu();
    let powergrid = stats.get_stat_powergrid();
    let hp = stats
        .get_stat_hp()
        .map_err(|error| engine_error("metrics", error))?;
    Ok(ServiceMetrics {
        service,
        used_service_slots: slots.used_items.into_u32(),
        total_service_slots: slots
            .total
            .ok_or_else(|| {
                engine_error(
                    "metrics.total_service_slots",
                    "Astrahus has no service slot count",
                )
            })?
            .into_u32(),
        used_cpu_tf: cpu.used.into_f64(),
        total_cpu_tf: cpu
            .output
            .ok_or_else(|| engine_error("metrics.total_cpu_tf", "Astrahus has no CPU output"))?
            .into_f64(),
        used_powergrid_mw: powergrid.used.into_f64(),
        total_powergrid_mw: powergrid
            .output
            .ok_or_else(|| {
                engine_error(
                    "metrics.total_powergrid_mw",
                    "Astrahus has no powergrid output",
                )
            })?
            .into_f64(),
        power_state_hp_multiplier,
        shield_hp: hp.shield.buffer.into_f64(),
        armor_hp: hp.armor.buffer.into_f64(),
    })
}
