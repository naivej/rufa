//! The archived Tengu subsystem assembly and its qualified edits.

use crate::{Fit, ModuleState, TypeId};

pub(crate) const TENGU: TypeId = 29_984;
#[cfg(feature = "mcp-preview")]
pub(crate) const SUBSYSTEM_CAPACITY: usize = 4;
pub(crate) const MAX_SUBSYSTEM_POSITIONS: u32 = 7;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubsystemKind {
    Defensive,
    Offensive,
    Propulsion,
}

pub(crate) const SUBSYSTEMS: &[(TypeId, SubsystemKind)] = &[
    (45_589, SubsystemKind::Defensive),
    (45_590, SubsystemKind::Defensive),
    (45_591, SubsystemKind::Defensive),
    (45_601, SubsystemKind::Offensive),
    (45_615, SubsystemKind::Propulsion),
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
                    .is_some_and(|kind| !std::mem::replace(&mut equipped[kind as usize], true))
        })
}
