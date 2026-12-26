//! Drone stack edits scoped to the pinned Pyfa command fixtures.

use std::sync::Arc;

use crate::{DroneStack, Evaluation, Fit, Resource, TypeId, refine_drones};

use super::{
    Change, Issue,
    model::{DroneReplacement, DroneStackChange, FittingLimit},
};

pub(super) use refine_drones::DOMINIX;
const VARIATIONS: [[TypeId; 2]; 2] = [[refine_drones::HOBGOBLIN_I, 2456], [2486, 2488]];
const MARKET_STACK_SIZE: u32 = 5;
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
            return Err(unsupported(field, "Use a Dominix carrying only drones."));
        }
    }
    let mut total = 0;
    for (index, stack) in fit.drones.iter().enumerate() {
        if stack.mutation.is_some() {
            if stack.type_id != refine_drones::mutation::RESULT {
                return Err(unsupported(
                    format!("fit.drones.{index}.type_id"),
                    "Use type 60478 for a rolled light drone.",
                ));
            }
        } else {
            check_type(stack.type_id, || format!("fit.drones.{index}.type_id"))?;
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

fn check_type(type_id: TypeId, field: impl FnOnce() -> String) -> Result<[TypeId; 2], Issue> {
    VARIATIONS.into_iter().find(|family| family.contains(&type_id)).ok_or_else(|| unsupported(
        field(),
        "Use Hobgoblin I or II (2454, 2456) or Warrior I or II (2486, 2488) in the Dominix drone bay.",
    ))
}

pub(super) fn add(
    fit: &mut Fit,
    type_id: TypeId,
    mutation: Option<crate::Mutation>,
    quantity: Option<u32>,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    let total = validate_bay(fit)?;
    if mutation.is_none() {
        check_type(type_id, || field("type_id"))?;
    }
    let quantity = quantity.unwrap_or(if mutation.is_some() {
        1
    } else {
        MARKET_STACK_SIZE
    });
    check_positive(quantity, &field)?;
    check_total(total + u64::from(quantity), || field("quantity"))?;
    if mutation.is_none()
        && let Some((stack_index, stack)) = fit.drones.iter_mut().enumerate().find(|(_, stack)| {
            stack.type_id == type_id
                && stack.active_quantity == 0
                && stack.quantity + quantity <= MARKET_STACK_SIZE
        })
    {
        let before = Some(stack.clone());
        stack.quantity += quantity;
        return Ok(Change::DroneStack(DroneStackChange {
            stack_index,
            before,
            after: Some(stack.clone()),
        }));
    }
    append(
        fit,
        DroneStack {
            mutation,
            type_id,
            quantity,
            active_quantity: 0,
        },
    )
}

pub(super) fn set_quantity(
    fit: &mut Fit,
    stack_index: usize,
    quantity: u32,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    let total = validate_bay(fit)?;
    let before = get(&fit.drones, stack_index, field("stack_index"))?.clone();
    check_total(
        total - u64::from(before.quantity) + u64::from(quantity),
        || field("quantity"),
    )?;
    let active_quantity = if before.active_quantity == 0 {
        0
    } else {
        quantity.saturating_sub(before.quantity - before.active_quantity)
    };
    Ok(Change::DroneStack(resize(
        &mut fit.drones,
        stack_index,
        before,
        quantity,
        active_quantity,
    )))
}

pub(super) fn clone_stack(
    fit: &mut Fit,
    stack_index: usize,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    let total = validate_bay(fit)?;
    let stack = get(&fit.drones, stack_index, field("stack_index"))?.clone();
    check_total(total + u64::from(stack.quantity), || field("stack_index"))?;
    append(fit, stack)
}

// Pyfa visits selected stacks in descending position order. Validate even
// selections that the Variations menu will later skip.
fn order_selection(
    stacks: &[DroneStack],
    indices: &mut [usize],
    field: String,
) -> Result<(), Issue> {
    indices.sort_unstable_by(|left, right| right.cmp(left));
    if indices.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(Issue::new(
            "duplicate_drone_stack",
            field,
            "Select each drone stack only once per edit.",
            false,
        ));
    }
    get(stacks, indices[0], field)?;
    Ok(())
}

pub(super) fn set_variation(
    fit: &mut Fit,
    mut stack_indices: Vec<usize>,
    type_id: TypeId,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    validate_bay(fit)?;
    super::check_length(&field("stack_indices"), stack_indices.len(), MAX_STACKS)?;
    let clicked = stack_indices[0];
    order_selection(&fit.drones, &mut stack_indices, field("stack_indices"))?;
    let family = check_type(type_id, || field("type_id"))?;
    if !family.contains(&fit.drones[clicked].type_id) {
        return Err(Issue::new(
            "unsupported_drone_variation",
            field("type_id"),
            "Choose a variation of the first selected drone stack.",
            false,
        ));
    }

    let mut other_family_indices = Vec::new();
    let mut already_selected_indices = Vec::new();
    stack_indices.retain(|&index| {
        let current = fit.drones[index].type_id;
        if !family.contains(&current) {
            other_family_indices.push(index);
        } else if current == type_id {
            already_selected_indices.push(index);
        } else {
            return true;
        }
        false
    });
    // Each removal shifts earlier appends one position to the left.
    // Pyfa forces a new stack, even if a stowed stack could accept the drones.
    let first_result = fit.drones.len() - stack_indices.len();
    let mut replacements = Vec::with_capacity(stack_indices.len());
    for (offset, stack_index) in stack_indices.into_iter().enumerate() {
        let before = fit.drones.remove(stack_index);
        let after = DroneStack {
            type_id,
            mutation: None,
            ..before
        };
        fit.drones.push(after.clone());
        replacements.push(DroneReplacement {
            stack_index,
            result_index: first_result + offset,
            before,
            after,
        });
    }
    Ok(Change::DroneVariation {
        replacements,
        other_family_indices,
        already_selected_indices,
    })
}

pub(super) fn remove(
    fit: &mut Fit,
    mut stack_indices: Vec<usize>,
    quantity: Option<u32>,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    validate_bay(fit)?;
    super::check_length(&field("stack_indices"), stack_indices.len(), MAX_STACKS)?;
    let quantity = quantity.unwrap_or(u32::MAX);
    check_positive(quantity, &field)?;
    order_selection(&fit.drones, &mut stack_indices, field("stack_indices"))?;
    let mut updates = Vec::with_capacity(stack_indices.len());
    for stack_index in stack_indices {
        let before = fit.drones[stack_index].clone();
        let remaining = before.quantity.saturating_sub(quantity);
        let active_quantity = before.active_quantity.min(remaining);
        updates.push(resize(
            &mut fit.drones,
            stack_index,
            before,
            remaining,
            active_quantity,
        ));
    }
    Ok(Change::DroneStackRemoval { updates })
}

fn check_positive(quantity: u32, field: impl FnOnce(&str) -> String) -> Result<(), Issue> {
    if quantity == 0 {
        return Err(Issue::new(
            "invalid_drone_quantity",
            field("quantity"),
            "Supply a positive drone quantity.",
            false,
        ));
    }
    Ok(())
}

fn append(fit: &mut Fit, stack: DroneStack) -> Result<Change, Issue> {
    let stack_index = fit.drones.len();
    super::check_length("fit.drones", stack_index + 1, MAX_STACKS)?;
    fit.drones.push(stack.clone());
    Ok(Change::DroneStack(DroneStackChange {
        stack_index,
        before: None,
        after: Some(stack),
    }))
}

fn resize(
    stacks: &mut Vec<DroneStack>,
    stack_index: usize,
    before: DroneStack,
    quantity: u32,
    active_quantity: u32,
) -> DroneStackChange {
    let after = if quantity == 0 {
        stacks.remove(stack_index);
        None
    } else {
        let stack = &mut stacks[stack_index];
        stack.quantity = quantity;
        stack.active_quantity = active_quantity;
        Some(stack.clone())
    };
    DroneStackChange {
        stack_index,
        before: Some(before),
        after,
    }
}

pub(super) fn stow(
    fit: &mut Fit,
    type_id: TypeId,
    mutation: Option<crate::Mutation>,
    quantity: u32,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    if mutation.is_none() {
        check_type(type_id, || field("type_id"))?;
    }
    let stack_index = fit.drones.len();
    super::check_length(&field("type_id"), stack_index + 1, MAX_STACKS)?;
    let stack = DroneStack {
        mutation,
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
        mutation: stack.mutation.clone(),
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

pub(super) fn get(
    stacks: &[DroneStack],
    index: usize,
    field: String,
) -> Result<&DroneStack, Issue> {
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
    if fit.ship_type_id == DOMINIX {
        validate_bay(fit)?;
    } else if fit.ship_type_id != crate::refine_data::VEXOR {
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

pub(super) struct HeliosDeployment {
    pub fit_hash: [u8; 32],
    pub bandwidth_issue: Option<Issue>,
}

pub(super) fn helios_drone(fit: &Fit) -> Option<&DroneStack> {
    match (fit.ship_type_id, fit.drones.as_slice()) {
        (
            refine_drones::HELIOS,
            [
                stack @ DroneStack {
                    mutation: None,
                    type_id: refine_drones::HOBGOBLIN_I,
                    quantity: 1,
                    active_quantity: 0 | 1,
                },
            ],
        ) => Some(stack),
        _ => None,
    }
}

pub(super) fn observed_stack(fit: &Fit) -> Option<&DroneStack> {
    helios_drone(fit).filter(|stack| stack.active_quantity == 1)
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

pub(super) fn without_empty_stacks(fit: &Arc<Fit>) -> (Arc<Fit>, bool) {
    if fit.drones.iter().all(|stack| stack.quantity > 0) {
        return (fit.clone(), false);
    }
    // A zero row occupies no resources. Keep it in the revision and omit it
    // only from the action's resource calculation.
    let mut measurable = fit.as_ref().clone();
    measurable.drones.retain(|stack| stack.quantity > 0);
    (Arc::new(measurable), true)
}

pub(super) fn growth_issues(
    metrics: &Evaluation,
    bay_increases: bool,
    active_increases: bool,
    field: impl Fn() -> String,
) -> impl Iterator<Item = Issue> {
    let bay = if bay_increases {
        volume_issue(metrics, field())
    } else {
        None
    };
    let values @ [required, available] = metrics.resources[&Resource::DronesActive];
    let active = if active_increases && crate::refine_resources::is_over_capacity(values) {
        let mut issue = Issue::new(
            "active_drone_limit_exceeded",
            field(),
            format!("The edit leaves {required} active drones. The fit supports {available}."),
            false,
        );
        issue.fitting_limit = Some(Box::new(FittingLimit::DronesActive {
            required,
            available,
        }));
        Some(issue)
    } else {
        None
    };
    [bay, active].into_iter().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drone_variations_append_distinct_stacks_in_reverse_position_order() {
        let mut fit = Fit::from_modules(DOMINIX, Vec::new());
        let stack = |type_id, quantity, active_quantity| DroneStack {
            mutation: None,
            type_id,
            quantity,
            active_quantity,
        };
        fit.drones = vec![
            stack(2454, 3, 2),
            stack(2488, 2, 1),
            stack(2454, 2, 0),
            stack(2456, 1, 0),
        ];
        let Change::DroneVariation {
            replacements,
            other_family_indices,
            already_selected_indices,
        } = set_variation(&mut fit, vec![2, 1, 3, 0], 2456, str::to_owned).unwrap()
        else {
            panic!("expected a drone variation")
        };
        assert_eq!(
            fit.drones
                .iter()
                .map(|d| (d.type_id, d.quantity, d.active_quantity))
                .collect::<Vec<_>>(),
            [(2488, 2, 1), (2456, 1, 0), (2456, 2, 0), (2456, 3, 2)]
        );
        assert_eq!(other_family_indices, [1]);
        assert_eq!(already_selected_indices, [3]);
        assert_eq!(
            replacements
                .iter()
                .map(|r| (r.stack_index, r.result_index))
                .collect::<Vec<_>>(),
            [(2, 2), (0, 3)]
        );
    }
}
