//! The archived Tengu assembly and the qualified charged defensive-swap fit.

use crate::{
    Fit, ModuleState, TypeId,
    refine_data::{HEAVY_MISSILE_LAUNCHER_II, SCOURGE_HEAVY_MISSILE},
};

pub(crate) const TENGU: TypeId = 29_984;
pub(crate) const ELECTRONIC_EFFICIENCY_GATE: TypeId = 45_625;
#[cfg(feature = "mcp-preview")]
pub(crate) const SUBSYSTEM_CAPACITY: usize = 4;
pub(crate) const MAX_SUBSYSTEM_POSITIONS: u32 = 7;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubsystemKind {
    Defensive,
    Offensive,
    Propulsion,
    Core,
}

pub(crate) const SUBSYSTEMS: &[(TypeId, SubsystemKind)] = &[
    (45_589, SubsystemKind::Defensive),
    (45_590, SubsystemKind::Defensive),
    (45_591, SubsystemKind::Defensive),
    (45_601, SubsystemKind::Offensive),
    (45_615, SubsystemKind::Propulsion),
    (ELECTRONIC_EFFICIENCY_GATE, SubsystemKind::Core),
];

const CALDARI_SUBSYSTEM_SKILLS: &[TypeId] = &[30_544, 30_548, 30_549, 30_552, 30_651];

pub(crate) fn subsystem_kind(id: TypeId) -> Option<SubsystemKind> {
    SUBSYSTEMS
        .iter()
        .find_map(|&(type_id, kind)| (id == type_id).then_some(kind))
}

pub(crate) fn uses_catalog_effects(id: TypeId) -> bool {
    id == TENGU || subsystem_kind(id).is_some() || CALDARI_SUBSYSTEM_SKILLS.contains(&id)
}

pub(crate) fn supports_assembly(fit: &Fit) -> bool {
    let mut equipped = [false; 3];
    fit.ship_type_id == TENGU
        && fit.drones.is_empty()
        && fit.cargo.is_empty()
        && fit.modules.iter().all(|module| {
            module
                .state
                .is_none_or(|state| state == ModuleState::Online)
                && subsystem_kind(module.type_id)
                    .filter(|kind| *kind != SubsystemKind::Core)
                    .is_some_and(|kind| !std::mem::replace(&mut equipped[kind as usize], true))
        })
}

pub(crate) fn charged_defensive(id: TypeId) -> bool {
    matches!(id, 45_589 | 45_590)
}

pub(crate) fn supports_charged_assembly(fit: &Fit) -> bool {
    if fit.ship_type_id != TENGU
        || fit.modules.len() != 5
        || fit.unsupported_equipment(false).is_some()
    {
        return false;
    }
    let mut equipped = [false; 4];
    let mut launcher = false;
    for module in &fit.modules {
        if module.type_id == HEAVY_MISSILE_LAUNCHER_II {
            if launcher
                || module.slot_index.unwrap_or(0) != 0
                || module.charge_type_id != Some(SCOURGE_HEAVY_MISSILE)
                || module
                    .state
                    .is_some_and(|state| state != ModuleState::Active)
            {
                return false;
            }
            launcher = true;
            continue;
        }
        if module.charge_type_id.is_some()
            || module
                .state
                .is_some_and(|state| state != ModuleState::Online)
        {
            return false;
        }
        let Some(kind) = subsystem_kind(module.type_id) else {
            return false;
        };
        if (kind == SubsystemKind::Defensive && !charged_defensive(module.type_id))
            || std::mem::replace(&mut equipped[kind as usize], true)
        {
            return false;
        }
    }
    launcher && equipped.into_iter().all(|present| present)
}
