//! Fitting scope for the pinned Bastion tank and missile reload comparison.
use super::{CatalogModule, ModuleSupport};
use crate::{EvaluationError, Fit, ModuleState, TypeId};
use refine_core::ModuleRack;

pub(crate) const GOLEM: TypeId = 28710;
pub(super) const BASTION: TypeId = 33400;
const LAUNCHER: TypeId = 19739;
const SHIELD_BOOSTER: TypeId = 10842;
const DAMAGE_CONTROL: TypeId = 2046;
pub(super) const SCOURGE_FURY: TypeId = 24533;
pub(super) const CRUISE_SPECIALIZATION: TypeId = 20212;
pub(super) const CRUISE_MISSILES: TypeId = 3326;
pub(super) const MARAUDERS: TypeId = 28667;

pub(super) const MODULES: [ModuleSupport; 4] = [
    ModuleSupport::new(BASTION, ModuleRack::High, true, &[]),
    ModuleSupport::new(LAUNCHER, ModuleRack::High, true, &[SCOURGE_FURY]),
    ModuleSupport::new(SHIELD_BOOSTER, ModuleRack::Mid, true, &[]),
    ModuleSupport::new(DAMAGE_CONTROL, ModuleRack::Low, false, &[]),
];
pub(crate) const SKILLS: [TypeId; 7] = [
    CRUISE_SPECIALIZATION,
    CRUISE_MISSILES,
    MARAUDERS,
    21071,
    3416,
    3319,
    20315,
];

pub(crate) fn catalog_module(type_id: TypeId) -> Option<CatalogModule> {
    let module = module_support(type_id)?;
    let rack = match module.rack {
        ModuleRack::Low => 11,
        ModuleRack::Mid => 13,
        ModuleRack::High => 12,
    };
    Some(CatalogModule {
        rack,
        active: module.has_active_state,
    })
}

pub(crate) fn module_support(type_id: TypeId) -> Option<&'static ModuleSupport> {
    MODULES.iter().find(|module| module.id == type_id)
}

#[cfg(feature = "mcp-preview")]
pub(crate) const RACKS: &[(crate::Slot, usize)] = &[
    (crate::Slot::Low, 4),
    (crate::Slot::Med, 7),
    (crate::Slot::High, 8),
    (crate::Slot::Rig, 2),
];

#[cfg(feature = "mcp-preview")]
pub(crate) fn normalize(fit: &mut Fit) -> Result<(), EvaluationError> {
    check_fit(fit)?;
    let mut next_high = 0;
    for module in &mut fit.modules {
        let spec = module_support(module.type_id).expect("validated Golem module");
        let slot = module.slot_index.get_or_insert(match spec.rack {
            ModuleRack::High => next_high,
            ModuleRack::Mid | ModuleRack::Low => 0,
        });
        if spec.rack == ModuleRack::High {
            next_high = *slot + 1;
        }
        module.state.get_or_insert(spec.default_state());
    }
    Ok(())
}

pub(crate) fn applies(fit: &Fit) -> bool {
    fit.ship_type_id == GOLEM
        && fit
            .modules
            .iter()
            .any(|module| matches!(module.type_id, BASTION | LAUNCHER | SHIELD_BOOSTER))
}

pub(crate) fn check_fit(fit: &Fit) -> Result<(), EvaluationError> {
    let issue =
        |field, detail| EvaluationError::new("unsupported_shield_repair_fit", field, detail);
    if let Some(field) = [
        ("fit.implants", !fit.implants.is_empty()),
        ("fit.cargo", !fit.cargo.is_empty()),
        ("fit.drones", !fit.drones.is_empty()),
        ("fit.boosters", !fit.boosters.is_empty()),
        ("fit.fighters", !fit.fighters.is_empty()),
        ("fit.mode_type_id", fit.mode_type_id.is_some()),
    ]
    .into_iter()
    .find_map(|(field, present)| present.then_some(field))
    {
        return Err(issue(
            field,
            "Remove this equipment for the Golem comparison.",
        ));
    }

    let mut explicit_high = 0;
    let mut occupied_high = [false; 8];
    let mut module_types = [BASTION, LAUNCHER, SHIELD_BOOSTER, DAMAGE_CONTROL];
    for module in &fit.modules {
        let Some(type_id) = module_types.iter_mut().find(|id| **id == module.type_id) else {
            return Err(issue(
                "fit.modules",
                "Use one Bastion Module I, one Cruise Missile Launcher II, one X-Large Shield Booster II and optionally one Damage Control I.",
            ));
        };
        *type_id = 0;
        if module.mutation.is_some() || module.spool.is_some() || module.range_m.is_some() {
            return Err(issue(
                "fit.modules",
                "Use stock local modules without spool or range settings.",
            ));
        }
        if matches!(module.type_id, BASTION | LAUNCHER) {
            if let Some(position) = module.slot_index {
                let Some(occupied) = occupied_high.get_mut(position as usize) else {
                    return Err(issue("fit.modules", "Use high slots 0 through 7."));
                };
                if *occupied {
                    return Err(issue("fit.modules", "Use distinct high slot positions."));
                }
                *occupied = true;
                explicit_high += 1;
            }
        } else if module.slot_index.is_some_and(|position| {
            position
                >= if module.type_id == SHIELD_BOOSTER {
                    7
                } else {
                    4
                }
        }) {
            return Err(issue(
                "fit.modules",
                "Use medium slots 0 through 6 and low slots 0 through 3.",
            ));
        }
        if module.charge_type_id != (module.type_id == LAUNCHER).then_some(SCOURGE_FURY) {
            return Err(issue(
                "fit.modules",
                "Load Scourge Fury Cruise Missile in the launcher and leave the other modules without charges.",
            ));
        }
        if module.state == Some(ModuleState::Overheated)
            || module.type_id == DAMAGE_CONTROL && module.state == Some(ModuleState::Active)
        {
            return Err(issue(
                "fit.modules",
                "Use unheated modules. A Damage Control I can be online or offline.",
            ));
        }
    }
    if explicit_high == 1 {
        return Err(issue(
            "fit.modules",
            "Specify positions for both high-slot modules or omit both.",
        ));
    }
    if module_types[..3].iter().any(|&id| id != 0) {
        return Err(issue(
            "fit.modules",
            "Fit one Bastion Module I, one Cruise Missile Launcher II and one X-Large Shield Booster II.",
        ));
    }
    Ok(())
}
