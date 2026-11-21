//! Drone stack edits scoped to the pinned Pyfa command fixtures.

use crate::{DroneStack, Evaluation, Fit, Resource, TypeId, refine_drones};

use super::{Change, Issue, model::FittingLimit};

pub(super) const DOMINIX: TypeId = 645;
const DRONES: [TypeId; 2] = [refine_drones::HOBGOBLIN_I, 2488];
pub(super) const MAX_STACKS: usize = 64;
const MAX_DRONES: u64 = 256;

pub(super) fn applies(fit: &Fit) -> bool {
    fit.ship_type_id == DOMINIX && !fit.drones.is_empty()
}

pub(super) fn is_bare_dominix(fit: &Fit) -> bool {
    fit.ship_type_id == DOMINIX
        && fit.modules.is_empty()
        && fit.unsupported_equipment(false).is_none()
}

pub(super) fn validate(fit: &Fit) -> Result<(), Issue> {
    validate_dominix(fit, false).map(|_| ())
}

pub(super) fn validate_bay(fit: &Fit) -> Result<u64, Issue> {
    validate_dominix(fit, true)
}

fn validate_dominix(fit: &Fit, allow_empty: bool) -> Result<u64, Issue> {
    if fit.ship_type_id != DOMINIX {
        return Err(unsupported(
            "fit.ship_type_id",
            "Drone stack edits require a Dominix.",
        ));
    }
    if !allow_empty || !fit.drones.is_empty() {
        super::check_length("fit.drones", fit.drones.len(), MAX_STACKS)?;
    }
    for (empty, field) in [
        (fit.modules.is_empty(), "fit.modules"),
        (fit.cargo.is_empty(), "fit.cargo"),
        (fit.fighters.is_empty(), "fit.fighters"),
        (fit.implants.is_empty(), "fit.implants"),
        (fit.boosters.is_empty(), "fit.boosters"),
        (fit.mode_type_id.is_none(), "fit.mode_type_id"),
    ] {
        if !empty {
            return Err(unsupported(
                field,
                "Drone stack edits require a fit carrying only drones.",
            ));
        }
    }
    let mut total = 0;
    for (index, stack) in fit.drones.iter().enumerate() {
        if !DRONES.contains(&stack.type_id) {
            return Err(unsupported(
                format!("fit.drones.{index}.type_id"),
                "Use Hobgoblin I (2454) or Warrior II (2488).",
            ));
        }
        if stack.active_quantity > stack.quantity {
            return Err(unsupported(
                format!("fit.drones.{index}.active_quantity"),
                "The active count must fit inside the stack quantity.",
            ));
        }
        total += u64::from(stack.quantity);
    }
    check_total(total, || "fit.drones".into())?;
    Ok(total)
}

pub(super) fn check_total(total: u64, field: impl FnOnce() -> String) -> Result<(), Issue> {
    if total > MAX_DRONES {
        return Err(unsupported(field(), "Supply at most 256 drones in total."));
    }
    Ok(())
}

pub(super) fn stow(
    fit: &mut Fit,
    type_id: TypeId,
    quantity: u32,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    if !DRONES.contains(&type_id) {
        return Err(unsupported(
            field("type_id"),
            "Use Hobgoblin I (2454) or Warrior II (2488) in the Dominix drone bay.",
        ));
    }
    let stack_index = fit.drones.len();
    super::check_length(&field("type_id"), stack_index + 1, MAX_STACKS)?;
    let stack = DroneStack {
        type_id,
        quantity,
        active_quantity: 0,
    };
    fit.drones.push(stack.clone());
    Ok(Change::DroneStow { stack_index, stack })
}

fn unsupported(field: impl Into<String>, detail: &str) -> Issue {
    Issue::new("unsupported_drone_stack_fit", field, detail, false)
}

pub(super) fn split(
    fit: &mut Fit,
    stack_index: usize,
    quantity: u32,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    validate(fit)?;
    let stack = get(&fit.drones, stack_index, field("stack_index"))?;
    if quantity >= stack.quantity {
        return Err(Issue::new(
            "invalid_split_quantity",
            field("quantity"),
            "Split a quantity smaller than the selected stack.",
            false,
        ));
    }
    super::check_length("fit.drones", fit.drones.len() + 1, MAX_STACKS)?;
    let split = DroneStack {
        type_id: stack.type_id,
        quantity,
        active_quantity: stack.active_quantity.min(quantity),
    };
    let before = stack.clone();
    let appended_stack_index = fit.drones.len();
    let source = &mut fit.drones[stack_index];
    source.quantity -= quantity;
    source.active_quantity = source.active_quantity.min(source.quantity);
    let remaining = source.clone();
    fit.drones.push(split.clone());
    Ok(Change::DroneSplit {
        stack_index,
        appended_stack_index,
        before,
        remaining,
        appended: split,
    })
}

pub(super) fn merge(
    fit: &mut Fit,
    source_index: usize,
    target_index: usize,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    validate(fit)?;
    let source = get(&fit.drones, source_index, field("source_index"))?;
    let target = get(&fit.drones, target_index, field("target_index"))?;
    if source_index == target_index || source.type_id != target.type_id {
        return Err(Issue::new(
            "invalid_drone_merge",
            field("target_index"),
            "Choose a different target stack of the same drone type.",
            false,
        ));
    }
    if source.quantity == 0 {
        return Err(Issue::new(
            "empty_drone_merge_source",
            field("source_index"),
            "Choose a source stack with at least one drone.",
            false,
        ));
    }
    let source = source.clone();
    let target = target.clone();
    let mut merged = target.clone();
    merged.quantity += source.quantity;
    if merged.active_quantity > 0 {
        merged.active_quantity += source.quantity;
    }
    fit.drones[target_index] = merged.clone();
    fit.drones.remove(source_index);
    Ok(Change::DroneMerge {
        source_index,
        target_index,
        result_index: target_index - usize::from(source_index < target_index),
        source,
        target,
        merged,
    })
}

fn get(stacks: &[DroneStack], index: usize, field: String) -> Result<&DroneStack, Issue> {
    stacks.get(index).ok_or_else(|| {
        Issue::new(
            "unknown_drone_stack",
            field,
            "Choose an existing drone stack index.",
            false,
        )
    })
}

pub(super) fn set_active_quantity(
    fit: &mut Fit,
    stack_index: usize,
    active_quantity: u32,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    if fit.ship_type_id != crate::refine_data::VEXOR {
        refine_drones::check_helios(fit)?;
    } else if let Some((name, detail)) = crate::refine_data::vexor_eft_scope_issue(fit) {
        return Err(unsupported(name, detail));
    }
    let before = get(&fit.drones, stack_index, field("stack_index"))?.clone();
    if active_quantity > before.quantity {
        return Err(Issue::new(
            "invalid_drone_active_quantity",
            field("active_quantity"),
            "Use an active quantity that fits inside the stack.",
            false,
        ));
    }
    let stack = &mut fit.drones[stack_index];
    stack.active_quantity = active_quantity;
    Ok(Change::DroneActiveQuantity {
        stack_index,
        before,
        after: stack.clone(),
    })
}

pub(super) fn observed_stack(fit: &Fit) -> Option<&DroneStack> {
    match (fit.ship_type_id, fit.drones.as_slice()) {
        (
            refine_drones::HELIOS,
            [
                stack @ DroneStack {
                    type_id: refine_drones::HOBGOBLIN_I,
                    quantity: 1,
                    active_quantity: 1,
                },
            ],
        ) => Some(stack),
        _ => None,
    }
}

pub(super) fn bandwidth_issue(
    fit: &Fit,
    metrics: &Evaluation,
    field: impl FnOnce() -> String,
) -> Option<Issue> {
    let stack = observed_stack(fit)?;
    let resource = Resource::DroneBandwidthMbitPerS;
    let values @ [required, available] = metrics.resources[&resource];
    if !crate::refine_resources::is_over_capacity(values) {
        return None;
    }
    let unit = "Mbit/s";
    let mut issue = Issue::new(
        "drone_bandwidth_exceeded",
        field(),
        format!(
            "Active drones require {required} {unit} of bandwidth. The fit has {available} {unit} available."
        ),
        false,
    );
    issue.fitting_limit = Some(Box::new(FittingLimit::DroneBandwidthMbitPerS {
        required,
        available,
        unit,
        stack_index: 0,
        type_id: stack.type_id,
    }));
    Some(issue)
}

pub(super) fn volume_issue(metrics: &Evaluation, field: String) -> Option<Issue> {
    let values @ [required, available] = metrics.resources[&Resource::DroneBayM3];
    if !crate::refine_resources::is_over_capacity(values) {
        return None;
    }
    let unit = "m³";
    let mut issue = Issue::new(
        "drone_bay_exceeded",
        field,
        format!("Drones occupy {required} {unit} of the {available} {unit} drone bay."),
        false,
    );
    issue.fitting_limit = Some(Box::new(FittingLimit::DroneBayM3 {
        required,
        available,
        unit,
    }));
    Some(issue)
}
