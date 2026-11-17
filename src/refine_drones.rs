use std::collections::{BTreeSet, HashMap};

use refine_core::{Fit as RefineFit, MinionState};

use crate::{DroneStack, EvaluationError, Fit, Pilot, TypeId, refine_data::item_id};

// Light combat drones with the ordinary turret attack and no automatic charge.
pub(crate) const ACTIVE_TYPES: &[TypeId] = &[2203, 2205, 2454, 2456, 2464, 2466, 2486, 2488];
pub(crate) const DAMAGE_SKILLS: &[TypeId] = &[12484, 12485, 12486, 12487, 24241];
pub(crate) const DRONE_INTERFACING: TypeId = 3442;
const ACTIVE_HULLS: &[TypeId] = &[602, 621, 626, 627, 645, 24698];
const DRONE_LIMIT: u64 = 256;

pub(crate) fn supports_active_drones(hull: TypeId) -> bool {
    ACTIVE_HULLS.contains(&hull)
}

pub(crate) fn collect_skills(
    fit: &Fit,
    pilot: &Pilot,
    requirements: &HashMap<TypeId, Vec<TypeId>>,
    skills: &mut BTreeSet<TypeId>,
) -> Result<bool, EvaluationError> {
    let mut quantity = 0;
    let mut active = false;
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
        if quantity > DRONE_LIMIT {
            return Err(EvaluationError::new(
                "unsupported_drone_quantity",
                "fit.drones",
                format!("The local comparison supports up to {DRONE_LIMIT} drones"),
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
            if !supports_active_drones(fit.ship_type_id) || !ACTIVE_TYPES.contains(&stack.type_id) {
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
