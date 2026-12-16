pub(crate) mod mutation;

use std::collections::{BTreeSet, HashMap, HashSet};

use refine_core::{Fit as RefineFit, ItemCommon, ItemId, Lender, MinionState};

use crate::{
    DroneStack, EvaluationError, Fit, ModuleState, Pilot, TravelMetrics, TypeId,
    refine_data::{aid, item_id},
    refine_evaluation::engine_error,
    refine_scenario::WARP_CORE_STABILIZER,
};

pub(crate) const HELIOS: TypeId = 11172;
pub(crate) const DOMINIX: TypeId = 645;
pub(crate) const HOBGOBLIN_I: TypeId = 2454;
pub(crate) const COVERT_OPS_CLOAK: TypeId = 11578;
pub(crate) const INTERDICTION_NULLIFIER: TypeId = 58919;
pub(crate) const HELIOS_HIGH_SLOTS: usize = 3;
pub(crate) const HELIOS_LOW_SLOTS: usize = 3;
pub(crate) const HELIOS_TRAVEL_SKILLS: [TypeId; 3] = [3428, 3431, 3449];

fn travel_module_index(type_id: TypeId) -> Option<usize> {
    match type_id {
        COVERT_OPS_CLOAK => Some(0),
        INTERDICTION_NULLIFIER => Some(1),
        WARP_CORE_STABILIZER => Some(2),
        _ => None,
    }
}

pub(crate) fn is_travel_module(type_id: TypeId) -> bool {
    travel_module_index(type_id).is_some()
}

pub(crate) fn check_helios(fit: &Fit) -> Result<[u32; 3], EvaluationError> {
    let unsupported = |field, detail| EvaluationError::new("unsupported_helios_fit", field, detail);
    if fit.ship_type_id != HELIOS {
        return Err(unsupported("fit.ship_type_id", "Use a Helios."));
    }
    if let Some(field) = fit.unsupported_equipment(true) {
        return Err(EvaluationError::new(
            "unsupported_helios_fit",
            format!("fit.{field}"),
            "The Helios travel fit supports travel modules and one Hobgoblin I.",
        ));
    }
    if !fit.cargo.is_empty() || fit.mode_type_id.is_some() {
        return Err(unsupported(
            "fit",
            "The Helios workflow has no cargo or mode.",
        ));
    }
    if fit.modules.len() > 3 {
        return Err(unsupported(
            "fit.modules",
            "Fit at most one each of Covert Ops Cloaking Device II, Interdiction Nullifier I and Warp Core Stabilizer I.",
        ));
    }
    let mut seen = [false; 3];
    let mut racks = [0_u8; 2];
    let mut module_racks = [0; 3];
    let mut slots = [0; 3];
    for (index, module) in fit.modules.iter().enumerate() {
        let issue = |name, detail| {
            EvaluationError::new(
                "unsupported_helios_fit",
                format!("fit.modules[{index}].{name}"),
                detail,
            )
        };
        let kind = travel_module_index(module.type_id).ok_or_else(|| issue(
            "type_id",
            "Use Covert Ops Cloaking Device II, Interdiction Nullifier I or Warp Core Stabilizer I.",
        ))?;
        if std::mem::replace(&mut seen[kind], true) {
            return Err(issue("type_id", "Fit at most one of each travel module."));
        }
        if !matches!(
            module.state,
            Some(ModuleState::Offline | ModuleState::Online | ModuleState::Active)
        ) {
            return Err(issue(
                "state",
                "Select offline, online or active for the travel module.",
            ));
        }
        for (present, name) in [
            (module.charge_type_id.is_some(), "charge_type_id"),
            (module.range_m.is_some(), "range_m"),
            (module.spool.is_some(), "spool"),
            (module.mutation.is_some(), "mutation"),
        ] {
            if present {
                return Err(issue(
                    name,
                    "Use unmodified, unloaded travel modules without range or spool settings.",
                ));
            }
        }
        let rack = usize::from(kind == 2);
        module_racks[index] = rack;
        if let Some(position) = module.slot_index {
            let capacity = [HELIOS_HIGH_SLOTS, HELIOS_LOW_SLOTS][rack];
            if position as usize >= capacity || racks[rack] & (1 << position) != 0 {
                return Err(issue(
                    "slot_index",
                    "Choose a distinct physical position within the module's rack.",
                ));
            }
            racks[rack] |= 1 << position;
            slots[index] = position;
        }
    }
    for (index, module) in fit.modules.iter().enumerate() {
        if module.slot_index.is_none() {
            let rack = &mut racks[module_racks[index]];
            let position = rack.trailing_ones();
            slots[index] = position;
            *rack |= 1 << position;
        }
    }
    match fit.drones.as_slice() {
        []
        | [
            DroneStack {
                mutation: None,
                type_id: HOBGOBLIN_I,
                quantity: 1,
                active_quantity: 0 | 1,
            },
        ] => Ok(slots),
        _ => Err(unsupported(
            "fit.drones",
            "Use one Hobgoblin I with an active quantity of zero or one.",
        )),
    }
}

pub(crate) fn measure_travel(
    fit: &mut RefineFit<'_>,
    bandwidth: f64,
) -> Result<TravelMetrics, EvaluationError> {
    let mut stats = fit.stats();
    let max_speed_m_per_s = stats
        .get_stat_speed()
        .map_err(|error| engine_error("metrics.travel.max_speed_m_per_s", error))?
        .into_f64();
    let target_range_m = stats
        .get_stat_lock_range()
        .map_err(|error| engine_error("metrics.travel.target_range_m", error))?
        .into_f64();
    let scan_resolution_mm = stats
        .get_stat_scan_res()
        .map_err(|error| engine_error("metrics.travel.scan_resolution_mm", error))?
        .into_f64();
    let drone_release_limit = if let Some(mut drone) = fit.iter_drones().next() {
        let field = "metrics.travel.drone_release_limit";
        let volume = drone
            .get_attr(&aid(161))
            .map_err(|error| engine_error(field, error))?
            .base
            .into_f64()
            .round_ties_even();
        if volume <= 0.0 {
            return Err(engine_error(
                field,
                "Refine supplied no positive drone volume",
            ));
        }
        // Pyfa rounds both operands before truncating its per-type release limit.
        Some((bandwidth.round_ties_even() / volume).trunc() as u32)
    } else {
        None
    };
    let mut ship = fit
        .get_ship()
        .ok_or_else(|| engine_error("metrics.travel", "Refine supplied no fitted ship"))?;
    let mut attr = |id, field| {
        ship.get_attr(&aid(id))
            .map(|entry| entry.modified.into_f64())
            .map_err(|error| engine_error(field, error))
    };
    Ok(TravelMetrics {
        max_speed_m_per_s,
        target_range_m,
        scan_resolution_mm,
        drone_release_limit,
        warp_scramble_status: attr(104, "metrics.travel.warp_scramble_status")?,
        bubble_immune: attr(1538, "metrics.travel.bubble_immune")? != 0.0,
    })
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
                || (fit.ship_type_id == HELIOS && is_travel_module(module.type_id)))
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
        mutation::check_stack(fit, index, pilot, catalog_profile)?;
        if stack.type_id == mutation::RESULT && stack.mutation.is_none() {
            return Err(EvaluationError::new(
                "unsupported_drone",
                field("type_id"),
                "Supply the base drone type, mutaplasmid and rolls for a Light Mutated Drone.",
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
                || !(ACTIVE_TYPES.contains(&stack.type_id) || stack.mutation.is_some())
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

pub(crate) fn add(
    fit: &mut RefineFit<'_>,
    drones: &[DroneStack],
    mut row_ids: Option<&mut Vec<ItemId>>,
) -> Result<(), EvaluationError> {
    for (row, stack) in drones.iter().enumerate() {
        let item = item_id(
            stack
                .mutation
                .as_ref()
                .map_or(stack.type_id, |m| m.base_type_id),
        );
        for index in 0..stack.quantity {
            let state = if index < stack.active_quantity {
                MinionState::Engaging
            } else {
                MinionState::InBay
            };
            let mut drone = fit.add_drone(item, state, None, None);
            if let Some(mutation) = &stack.mutation {
                mutation::apply(&mut drone, mutation, row)?;
            }
            if index == 0
                && let Some(ids) = row_ids.as_deref_mut()
            {
                ids.push(drone.get_item_id());
            }
        }
    }
    Ok(())
}
