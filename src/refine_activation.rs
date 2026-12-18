use refine_core::{
    AddMode, ItemCommon, ModuleRack, ModuleState as NativeState,
    OptionExt::Enabled,
    SecZone, SecZoneCorruption, SkillLevel, SolOwned, Src,
    val::{ValKind, ValOptions},
};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    EvaluationError, Fit, ModuleState, Scenario, Slot, SystemSecurity, TypeId,
    refine_data::{KESTREL, LOCAL_CHARACTER, ModuleSupport, aid, item_id},
    refine_evaluation::engine_error,
};

pub(crate) const BIFROST: TypeId = 37480;
pub(crate) const ORCA: TypeId = 28606;
const JUMP_FIELD_GENERATOR: TypeId = 37479;
const INDUSTRIAL_CORE: TypeId = 58945;
const NAVIGATION: TypeId = 3449;
const MICRO_JUMP_DRIVE_OPERATION: TypeId = 4385;
const INDUSTRIAL_COMMAND_SHIPS: TypeId = 29637;
const COMMAND_DESTROYERS: TypeId = 37615;
const INDUSTRIAL_RECONFIGURATION: TypeId = 58956;

pub(crate) const CATALOG_TYPES: &[TypeId] = &[
    BIFROST,
    ORCA,
    JUMP_FIELD_GENERATOR,
    INDUSTRIAL_CORE,
    MICRO_JUMP_DRIVE_OPERATION,
    INDUSTRIAL_COMMAND_SHIPS,
    COMMAND_DESTROYERS,
    INDUSTRIAL_RECONFIGURATION,
];

pub(crate) struct ActivationEquipment {
    pub(crate) hull: TypeId,
    pub(crate) module: ModuleSupport,
    pub(crate) installation_state: ModuleState,
}

const EQUIPMENT: &[ActivationEquipment] = &[
    ActivationEquipment {
        hull: BIFROST,
        module: ModuleSupport::new(JUMP_FIELD_GENERATOR, ModuleRack::Mid, true, &[]),
        installation_state: ModuleState::Online,
    },
    ActivationEquipment {
        hull: ORCA,
        module: ModuleSupport::new(INDUSTRIAL_CORE, ModuleRack::High, true, &[]),
        installation_state: ModuleState::Active,
    },
];

pub(crate) fn equipment(type_id: TypeId) -> Option<&'static ActivationEquipment> {
    EQUIPMENT
        .iter()
        .find(|equipment| equipment.module.id == type_id)
}

pub(crate) fn applies(fit: &Fit) -> bool {
    matches!(fit.ship_type_id, BIFROST | ORCA)
        || fit
            .modules
            .iter()
            .any(|module| equipment(module.type_id).is_some())
}

fn unsupported_fit(field: impl Into<String>) -> EvaluationError {
    EvaluationError::new(
        "unsupported_activation_fit",
        field,
        "Use a Bifrost with a Micro Jump Field Generator, an Orca with a Large Industrial Core I, or a supplied Kestrel with either module. Fit only that module in slot zero.",
    )
}

fn check_fit(fit: &Fit) -> Result<&'static ActivationEquipment, EvaluationError> {
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(unsupported_fit(format!("fit.{field}")));
    }
    let [module] = fit.modules.as_slice() else {
        return Err(unsupported_fit("fit.modules"));
    };
    let equipment =
        equipment(module.type_id).ok_or_else(|| unsupported_fit("fit.modules[0].type_id"))?;
    if fit.ship_type_id != KESTREL && fit.ship_type_id != equipment.hull {
        return Err(unsupported_fit("fit.ship_type_id"));
    }
    if let Some(field) = [
        (
            "slot_index",
            module.slot_index.is_some_and(|index| index != 0),
        ),
        ("state", module.state == Some(ModuleState::Overheated)),
        ("charge_type_id", module.charge_type_id.is_some()),
        ("mutation", module.mutation.is_some()),
        ("range_m", module.range_m.is_some()),
        ("spool", module.spool.is_some()),
    ]
    .into_iter()
    .find_map(|(field, present)| present.then_some(field))
    {
        return Err(unsupported_fit(format!("fit.modules[0].{field}")));
    }
    Ok(equipment)
}

pub(crate) fn normalize(mut fit: Fit) -> Result<Fit, EvaluationError> {
    if fit.modules.is_empty() && matches!(fit.ship_type_id, BIFROST | ORCA) {
        if let Some(field) = fit.unsupported_equipment(false) {
            return Err(unsupported_fit(format!("fit.{field}")));
        }
    } else {
        check_fit(&fit)?;
        let module = &mut fit.modules[0];
        module.slot_index.get_or_insert(0);
        module.state.get_or_insert(ModuleState::Active);
    }
    Ok(fit)
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct ActivationMetrics {
    /// Effective system security for this candidate.
    pub system_security: SystemSecurity,
    pub type_id: TypeId,
    pub slot: Slot,
    pub slot_index: u32,
    /// Fitted state, including supplied states with hull or security violations.
    pub effective_state: ModuleState,
    pub fits_hull: bool,
    /// Fitted value of the module's highsec restriction attribute.
    pub highsec_restriction: f64,
    /// Refine's activation validation for the effective state and system security.
    pub security_activation_restricted: bool,
    pub cycle_ms: f64,
    pub fuel_units: f64,
    pub speed_m_per_s: f64,
    pub signature_m: f64,
    pub mass_kg: f64,
    pub warp_scramble_status: f64,
}

pub(crate) fn evaluate(
    source: &Src,
    fit: &Fit,
    scenario: &Scenario,
) -> Result<ActivationMetrics, EvaluationError> {
    let equipment = check_fit(fit)?;
    if scenario.pilot.default_skill_level != 5 || !scenario.pilot.skill_levels.is_empty() {
        return Err(EvaluationError::new(
            "unsupported_pilot",
            "pilot",
            "Use All 5 for the qualified activation comparison.",
        ));
    }
    let zone = match scenario.system_security {
        SystemSecurity::Hisec => SecZone::HiSec(SecZoneCorruption::None),
        SystemSecurity::Nullsec => SecZone::NullSec,
        _ => {
            return Err(EvaluationError::new(
                "unsupported_system_security",
                "system_security",
                "Use hisec or nullsec for the qualified activation comparison.",
            ));
        }
    };
    let mut sol = SolOwned::new_with_pyfa_compatibility(source);
    sol.set_sec_zone(zone);
    let mut native = sol.add_fit();
    native.set_ship(item_id(fit.ship_type_id), None, None);
    native.set_character(item_id(LOCAL_CHARACTER));
    let level = SkillLevel::from_i32_checked(5).expect("valid skill level");
    for skill in [
        NAVIGATION,
        MICRO_JUMP_DRIVE_OPERATION,
        INDUSTRIAL_COMMAND_SHIPS,
        COMMAND_DESTROYERS,
        INDUSTRIAL_RECONFIGURATION,
    ] {
        native
            .add_skill(item_id(skill), level)
            .map_err(|error| engine_error("pilot", error))?;
    }

    let spec = &equipment.module;
    let state = match fit.modules[0].state.unwrap_or(ModuleState::Active) {
        ModuleState::Offline => NativeState::Offline,
        ModuleState::Online => NativeState::Online,
        ModuleState::Active => NativeState::Active,
        ModuleState::Overheated => unreachable!("qualified unheated state"),
    };
    let mut module = native
        .add_module(spec.rack, AddMode::Equip, item_id(spec.id), state)
        .map_err(|error| engine_error("fit.modules[0]", error))?;
    let effective_state = match module.get_state() {
        NativeState::Offline => ModuleState::Offline,
        NativeState::Online => ModuleState::Online,
        NativeState::Active => ModuleState::Active,
        _ => {
            return Err(engine_error(
                "fit.modules[0].state",
                "Refine returned an unexpected module state",
            ));
        }
    };
    let slot_index = module.get_pos().into_usize() as u32;
    let cycle_ms = attr(&mut module, 73, "cycle_ms")?;
    let fuel_units = attr(&mut module, 714, "fuel_units")?;
    let highsec_restriction = attr(&mut module, 1970, "highsec_restriction")?;
    let validation = native.validate_verbose(
        &ValOptions::new(false)
            .with_override(ValKind::ShipLimit, Enabled)
            .with_override(ValKind::SecZoneActive, Enabled),
    );
    let speed_m_per_s = native
        .stats()
        .get_stat_speed()
        .map_err(|error| engine_error("metrics.speed_m_per_s", error))?
        .into_f64();
    let mut ship = native
        .get_ship()
        .ok_or_else(|| engine_error("fit.ship_type_id", "Refine did not load the hull"))?;
    Ok(ActivationMetrics {
        system_security: scenario.system_security,
        type_id: spec.id,
        slot: spec.slot(),
        slot_index,
        effective_state,
        fits_hull: !validation.ship_limit.is_failed(),
        highsec_restriction,
        security_activation_restricted: validation.sec_zone_active.is_failed(),
        cycle_ms,
        fuel_units,
        speed_m_per_s,
        signature_m: attr(&mut ship, 552, "signature_m")?,
        mass_kg: attr(&mut ship, 4, "mass_kg")?,
        warp_scramble_status: attr(&mut ship, 104, "warp_scramble_status")?,
    })
}

fn attr(item: &mut impl ItemCommon, id: i32, field: &str) -> Result<f64, EvaluationError> {
    item.get_attr(&aid(id))
        .map(|value| value.modified.into_f64())
        .map_err(|error| engine_error(format!("metrics.{field}"), error))
}
