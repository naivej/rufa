//! Revision-owned ECM on the imported or registered capacitor Kestrel.

use crate::refine_incoming_ecm::{
    self, DRONES, ECM, MAX_QUANTITY, MWD, ProjectedFighter, SCARABS, Sources,
};

use super::{Change, FitEdit, Issue, model::FighterReplacement};

const MAX_SQUADRONS: usize = 8;

fn selection(stack_indices: Vec<usize>, count: usize, field: String) -> Result<Vec<usize>, Issue> {
    if stack_indices.is_empty() || stack_indices.len() > MAX_SQUADRONS {
        return Err(Issue::new(
            "invalid_projected_fighter_selection",
            field,
            "Choose one to eight positions in projected_fighters.",
            false,
        ));
    }
    for (i, &index) in stack_indices.iter().enumerate() {
        if index >= count {
            return Err(unknown(format!("{field}[{i}]")));
        }
        if stack_indices[..i].contains(&index) {
            return Err(Issue::new(
                "invalid_projected_fighter_selection",
                format!("{field}[{i}]"),
                "Choose each projected squadron only once.",
                false,
            ));
        }
    }
    Ok(stack_indices)
}

fn unknown(field: String) -> Issue {
    Issue::new(
        "unknown_projected_fighter",
        field,
        "Choose an existing position in projected_fighters.",
        false,
    )
}

fn scarab(type_id: u32, field: String) -> Result<(), Issue> {
    if SCARABS.contains(&type_id) {
        return Ok(());
    }
    Err(Issue::new(
        "unsupported_projected_fighter",
        field,
        "Choose Scarab I (40345), Scarab II (40569) or Caldari Navy Scarab (83592).",
        false,
    ))
}

fn drone(type_id: u32, field: String) -> Result<(), Issue> {
    if DRONES.contains(&type_id) {
        return Ok(());
    }
    Err(Issue::new(
        "unsupported_projected_drone",
        field,
        "Choose Hornet EC-300 (23707), Vespa EC-600 (23705) or Wasp EC-900 (23473).",
        false,
    ))
}

fn range(value: Option<f64>, field: String) -> Result<(), Issue> {
    if let Some(meters) = value {
        refine_incoming_ecm::validate_range(meters)
            .map_err(|error| Issue::new(error.code, field, error.detail, false))?;
    }
    Ok(())
}

pub(super) fn apply(
    sources: &mut Sources,
    edit: FitEdit,
    index: usize,
    warnings: &mut Vec<Issue>,
) -> Result<Change, Issue> {
    let field = |name: &str| format!("edits[{index}].{name}");
    let missing = || {
        Issue::new(
            "unknown_projected_drone",
            field("edit"),
            "This revision has no projected drone stack.",
            false,
        )
    };
    let current = sources.drones;
    let mut update = |next| Change::ProjectedDrones {
        projected_drones_before: std::mem::replace(&mut sources.drones, next),
        projected_drones_after: next,
    };
    let fighters = &mut sources.fighters;
    let count = fighters.len();
    let positions = |indices| selection(indices, count, field("stack_indices"));
    let mut replacements = Vec::new();
    match edit {
        FitEdit::SetProjectedDrones(stack) => {
            drone(stack.type_id, field("type_id"))?;
            if !(1..=5).contains(&stack.active_drones) {
                return Err(Issue::new(
                    "invalid_incoming_ecm_count",
                    field("active_drones"),
                    "Use one to five active drones or remove_projected_drones.",
                    false,
                ));
            }
            range(stack.range_m, field("range_m"))?;
            return Ok(update(Some(stack)));
        }
        FitEdit::SetProjectedDroneVariation { type_id } => {
            let mut stack = current.ok_or_else(missing)?;
            drone(type_id, field("type_id"))?;
            if stack.type_id != type_id {
                stack.type_id = type_id;
                stack.range_m = None;
            }
            return Ok(update(Some(stack)));
        }
        FitEdit::RemoveProjectedDrones {} => {
            current.ok_or_else(missing)?;
            return Ok(update(None));
        }
        _ => (),
    }
    let before = fighters.clone();
    match edit {
        FitEdit::AddProjectedFighter { type_id } => {
            scarab(type_id, field("type_id"))?;
            if count >= MAX_SQUADRONS {
                return Err(Issue::new(
                    "resource_limit",
                    field("edit"),
                    "Keep up to eight projected squadrons. Set a squadron quantity to zero to remove it.",
                    false,
                ));
            }
            fighters.push(ProjectedFighter {
                type_id,
                quantity: MAX_QUANTITY,
                active: true,
                range_m: None,
                active_effect_ids: vec![ECM],
            });
        }
        FitEdit::SetProjectedFighterQuantity {
            stack_index,
            quantity,
        } => {
            if stack_index >= count {
                return Err(unknown(field("stack_index")));
            }
            if quantity == 0 {
                fighters.remove(stack_index);
            } else {
                fighters[stack_index].quantity = quantity.min(MAX_QUANTITY);
                if quantity > MAX_QUANTITY {
                    warnings.push(Issue::new(
                        "fighter_quantity_clamped", field("quantity"),
                        format!("Requested {quantity} fighters. A Scarab squadron uses its maximum of {MAX_QUANTITY}."), false,
                    ));
                }
            }
        }
        FitEdit::SetProjectedFighterRange {
            stack_indices,
            range_m,
        } => {
            range(range_m, field("range_m"))?;
            for pos in positions(stack_indices)? {
                fighters[pos].range_m = range_m;
            }
        }
        FitEdit::SetProjectedFighterActive {
            stack_indices,
            active,
        } => {
            for pos in positions(stack_indices)? {
                fighters[pos].active = active;
            }
        }
        FitEdit::ToggleProjectedFighterAbility {
            stack_indices,
            effect_id,
        } => {
            if !matches!(effect_id, ECM | MWD) {
                return Err(Issue::new(
                    "unsupported_projected_fighter_ability",
                    field("effect_id"),
                    "Choose ECM (6437) or Microwarpdrive (6441) on a projected Scarab.",
                    false,
                ));
            }
            let positions = positions(stack_indices)?;
            let enable = !fighters[positions[0]]
                .active_effect_ids
                .contains(&effect_id);
            for pos in positions {
                let selected = &mut fighters[pos].active_effect_ids;
                selected.retain(|id| *id != effect_id);
                if enable {
                    selected.push(effect_id);
                    selected.sort_unstable();
                }
            }
        }
        FitEdit::SetProjectedFighterVariation {
            stack_indices,
            type_id,
        } => {
            scarab(type_id, field("type_id"))?;
            let mut indices = positions(stack_indices)?;
            indices.retain(|&pos| fighters[pos].type_id != type_id);
            indices.sort_unstable_by(|a, b| b.cmp(a));
            // Pyfa replaces each row from FighterInfo. It retains ability choices
            // and amount but omits projectionRange. Later removals shift appended rows.
            let start = count - indices.len();
            for (offset, stack_index) in indices.into_iter().enumerate() {
                let mut stack = fighters.remove(stack_index);
                stack.type_id = type_id;
                stack.range_m = None;
                fighters.push(stack);
                replacements.push(FighterReplacement {
                    stack_index,
                    result_index: start + offset,
                });
            }
        }
        _ => unreachable!("selected projected fighter edit"),
    }
    Ok(Change::ProjectedFighters {
        projected_fighters_before: before,
        projected_fighters_after: fighters.clone(),
        replacements,
    })
}
