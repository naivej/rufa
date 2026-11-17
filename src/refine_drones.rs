use std::collections::{BTreeSet, HashMap, HashSet};

use refine_core::{Fit as RefineFit, MinionState};

use crate::{DroneStack, EvaluationError, Fit, Pilot, TypeId, refine_data::item_id};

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
            matches!(module.type_id, 377 | 439 | 1195 | 2046) && equipment.insert(module.type_id)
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
