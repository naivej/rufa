//! Shift selected fighter squadrons in Pyfa's descending replacement order.

use crate::{FighterStack, TypeId, refine_fighters};

use super::{Change, Issue, model::FighterReplacement};

/// The caller supplies distinct, valid positions that need replacing.
/// Each later removal shifts the previously appended rows to the left.
pub(super) fn replace<T>(
    stacks: &mut Vec<T>,
    mut positions: Vec<usize>,
    set_type: impl Fn(&mut T),
) -> Vec<FighterReplacement> {
    positions.sort_unstable_by(|a, b| b.cmp(a));
    let start = stacks.len() - positions.len();
    positions
        .into_iter()
        .enumerate()
        .map(|(offset, stack_index)| {
            let mut stack = stacks.remove(stack_index);
            set_type(&mut stack);
            stacks.push(stack);
            FighterReplacement {
                stack_index,
                result_index: start + offset,
            }
        })
        .collect()
}

pub(super) fn local(
    stacks: &mut Vec<FighterStack>,
    mut positions: Vec<usize>,
    all_similar: bool,
    type_id: TypeId,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    super::check_length(
        &field("stack_indices"),
        positions.len(),
        refine_fighters::MAX_SQUADRONS,
    )?;
    for (i, &pos) in positions.iter().enumerate() {
        if pos >= stacks.len() {
            return Err(Issue::new(
                "unknown_fighter_stack",
                field(&format!("stack_indices[{i}]")),
                "Select a current squadron from revision.fighters.",
                false,
            ));
        }
        if positions[..i].contains(&pos) {
            return Err(Issue::new(
                "invalid_fighter_selection",
                field(&format!("stack_indices[{i}]")),
                "Select each squadron only once.",
                false,
            ));
        }
    }
    if !refine_fighters::FIRBOLGS.contains(&type_id) {
        return Err(Issue::new(
            "unsupported_fighter_edit",
            field("type_id"),
            refine_fighters::FIRBOLG_TYPES,
            false,
        ));
    }
    if all_similar {
        if positions.len() != 1 {
            return Err(Issue::new(
                "invalid_fighter_selection",
                field("stack_indices"),
                "Select one squadron with all_similar or list the squadrons to replace.",
                false,
            ));
        }
        // All three Firbolgs share a group and the same available abilities.
        // Pyfa ignores launch state and which of those abilities are enabled.
        positions = (0..stacks.len()).collect();
    }
    let before = stacks.clone();
    let mut already_selected_indices = Vec::new();
    positions.retain(|&pos| {
        if stacks[pos].type_id == type_id {
            already_selected_indices.push(pos);
            false
        } else {
            true
        }
    });
    let replacements = replace(stacks, positions, |stack| stack.type_id = type_id);
    Ok(Change::FighterVariation {
        fighters_before: before,
        fighters_after: stacks.clone(),
        replacements,
        already_selected_indices,
    })
}
