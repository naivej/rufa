use std::collections::{BTreeSet, HashMap, HashSet};

use refine_core::{Fit as RefineFit, MinionState};

use crate::{
    DroneStack, EvaluationError, Fit, ModuleState, Pilot, TypeId, refine_data::item_id,
    refine_scenario::WARP_CORE_STABILIZER,
};

pub(crate) const HELIOS: TypeId = 11172;
pub(crate) const HOBGOBLIN_I: TypeId = 2454;
pub(crate) const HELIOS_LOW_SLOTS: usize = 3;

pub(crate) fn check_helios(fit: &Fit) -> Result<(), EvaluationError> {
    let unsupported = |field, detail| EvaluationError::new("unsupported_helios_fit", field, detail);
    if fit.ship_type_id != HELIOS {
        return Err(unsupported("fit.ship_type_id", "Use a Helios."));
    }
    if let Some(field) = fit.unsupported_equipment(true) {
        return Err(EvaluationError::new(
            "unsupported_helios_fit",
            format!("fit.{field}"),
            "This Helios workflow covers one stabilizer and one Hobgoblin I.",
        ));
    }
    if !fit.cargo.is_empty() || fit.mode_type_id.is_some() {
        return Err(unsupported(
            "fit",
            "The Helios workflow has no cargo or mode.",
        ));
    }
    if let [module] = fit.modules.as_slice() {
        if module.type_id != WARP_CORE_STABILIZER {
            return Err(unsupported(
                "fit.modules[0].type_id",
                "Use Warp Core Stabilizer I.",
            ));
        }
        if !matches!(
            module.state,
            Some(ModuleState::Offline | ModuleState::Online)
        ) {
            return Err(unsupported(
                "fit.modules[0].state",
                "Select offline or online for the stabilizer.",
            ));
        }
        if module
            .slot_index
            .is_some_and(|index| index as usize >= HELIOS_LOW_SLOTS)
            || module.range_m.is_some()
            || module.spool.is_some()
            || module.mutation.is_some()
            || module.charge_type_id.is_some()
        {
            return Err(unsupported(
                "fit.modules[0]",
                "Use a low slot for an unmodified, unloaded stabilizer.",
            ));
        }
    } else if !fit.modules.is_empty() {
        return Err(unsupported(
            "fit.modules",
            "Fit at most one Warp Core Stabilizer I.",
        ));
    }
    match fit.drones.as_slice() {
        []
        | [
            DroneStack {
                type_id: HOBGOBLIN_I,
                quantity: 1,
                active_quantity: 0 | 1,
            },
        ] => Ok(()),
        _ => Err(unsupported(
            "fit.drones",
            "Use one Hobgoblin I with an active quantity of zero or one.",
        )),
    }
}

// Light combat drones with the ordinary turret attack and no automatic charge.
pub(crate) const ACTIVE_TYPES: &[TypeId] = &[2203, 2205, 2454, 2456, 2464, 2466, 2486, 2488];
pub(crate) const DAMAGE_SKILLS: &[TypeId] = &[12484, 12485, 12486, 12487, 24241];
pub(crate) const DRONE_INTERFACING: TypeId = 3442;
const ACTIVE_HULLS: &[TypeId] = &[602, 621, 626, 627, 645, 24698];
const DRONE_LIMIT: u64 = 256;

// Hull effects that can change light combat drone damage and are not all
// translated for the broad All 5 comparison.
pub(crate) const UNQUALIFIED_DAMAGE_EFFECTS: &[i32] = &[
    2187, 2188, 2189, 4619, 5014, 5295, 5311, 5326, 5343, 5417, 5816, 6051, 8101, 8225, 8261, 8470,
    11426, 12203, 12249, 12554,
];

pub(crate) fn supports_active_drones(hull: TypeId) -> bool {
    ACTIVE_HULLS.contains(&hull)
}

pub(crate) fn collect_skills(
    fit: &Fit,
    pilot: &Pilot,
    requirements: &HashMap<TypeId, Vec<TypeId>>,
    ordinary_hulls: &HashSet<TypeId>,
    catalog_profile: bool,
    skills: &mut BTreeSet<TypeId>,
) -> Result<bool, EvaluationError> {
    let mut quantity = 0;
    let mut active = false;
    let mut equipment = BTreeSet::new();
    let ordinary_fit = !fit.drones.is_empty()
        && ordinary_hulls.contains(&fit.ship_type_id)
        && fit.cargo.is_empty()
        && fit.modules.iter().all(|module| {
            (matches!(module.type_id, 377 | 439 | 1195 | 2046)
                || (fit.ship_type_id == HELIOS && module.type_id == WARP_CORE_STABILIZER))
                && equipment.insert(module.type_id)
        })
        && pilot.default_skill_level == 5
        && pilot.skill_levels.is_empty();
    for (index, stack) in fit.drones.iter().enumerate() {
        let field = |name| format!("fit.drones[{index}].{name}");
        if stack.quantity == 0 {
            return Err(EvaluationError::new(
                "unsupported_drone_quantity",
                field("quantity"),
                "Use a positive drone stack quantity",
            ));
        }
        if stack.active_quantity > stack.quantity {
            return Err(EvaluationError::new(
                "unsupported_drone_quantity",
                field("active_quantity"),
                "The active quantity exceeds the stack quantity",
            ));
        }
        quantity += u64::from(stack.quantity);
        let limit = if catalog_profile { 4096 } else { DRONE_LIMIT };
        if quantity > limit {
            return Err(EvaluationError::new(
                "unsupported_drone_quantity",
                "fit.drones",
                format!("The local comparison supports up to {limit} drones"),
            ));
        }
        let required = requirements.get(&stack.type_id).ok_or_else(|| {
            EvaluationError::new(
                "unsupported_drone",
                field("type_id"),
                format!("Drone {} is outside the qualified workflow", stack.type_id),
            )
        })?;
        if stack.active_quantity > 0 {
            if !(catalog_profile || supports_active_drones(fit.ship_type_id) || ordinary_fit)
                || !ACTIVE_TYPES.contains(&stack.type_id)
            {
                return Err(EvaluationError::new(
                    "unsupported_active_drone",
                    field("active_quantity"),
                    "This workflow qualifies active light combat drones on selected hulls",
                ));
            }
            active = true;
        }
        skills.extend(required);
    }
    if active {
        skills.insert(DRONE_INTERFACING);
        skills.extend(
            DAMAGE_SKILLS
                .iter()
                .copied()
                .filter(|id| pilot.skill_levels.contains_key(id)),
        );
    }
    Ok(active)
}

pub(crate) fn add(fit: &mut RefineFit<'_>, drones: &[DroneStack]) {
    for stack in drones {
        let item = item_id(stack.type_id);
        for _ in 0..stack.active_quantity {
            fit.add_drone(item, MinionState::Engaging, None, None);
        }
        for _ in stack.active_quantity..stack.quantity {
            fit.add_drone(item, MinionState::InBay, None, None);
        }
    }
}
