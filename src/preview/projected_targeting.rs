use crate::{
    ModuleState,
    refine_incoming_targeting::{
        Family, MAX_PROJECTIONS, RANGE_M, RANGE_SCRIPT, SCAN_RESOLUTION_SCRIPT,
        TargetingProjection, TargetingProjections,
    },
};

use super::{
    Change, FitEdit, Issue,
    model::{ProjectedModuleReplacement, ProjectedTargetingModule},
};

pub(super) fn view(
    projections: impl IntoIterator<Item = TargetingProjection>,
) -> Vec<ProjectedTargetingModule> {
    projections
        .into_iter()
        .enumerate()
        .map(|(index, projection)| row(index, projection))
        .collect()
}

fn row(module_index: usize, projection: TargetingProjection) -> ProjectedTargetingModule {
    ProjectedTargetingModule {
        module_index,
        type_id: projection.type_id,
        charge_type_id: projection.charge_type_id,
        state: projection.state,
        range_m: projection.range_m,
    }
}

pub(super) fn calculation(rows: &[TargetingProjection]) -> TargetingProjections {
    std::array::from_fn(|index| rows.get(index).copied())
}

fn vary(
    projections: &mut Vec<TargetingProjection>,
    mut indices: Vec<usize>,
    all_similar: bool,
    type_id: crate::TypeId,
    edit_index: usize,
) -> Result<Change, Issue> {
    let selection = format!("edits[{edit_index}].module_indices");
    super::check_length(&selection, indices.len(), MAX_PROJECTIONS)?;
    let clicked = indices[0];
    indices.sort_unstable_by(|a, b| b.cmp(a));
    if indices[0] >= projections.len() {
        return Err(Issue::new(
            "unknown_projected_module",
            selection,
            "Use current zero-based positions in revision.projected_modules.",
            false,
        ));
    }
    if indices.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(Issue::new(
            "duplicate_projected_module",
            selection,
            "Select each projected module only once per edit.",
            false,
        ));
    }
    let main_type = projections[clicked].type_id;
    let family = Family::of(main_type);
    if family.is_none() || Family::of(type_id) != family {
        return Err(Issue::new(
            "unsupported_projected_module_variation",
            format!("edits[{edit_index}].type_id"),
            "Choose a variation of the first selected projected module. Read variation_type_ids with inspect_catalog_item.",
            false,
        ));
    }
    if all_similar {
        if indices.len() != 1 {
            return Err(Issue::new(
                "invalid_count",
                selection,
                "For all_similar, select only the clicked module. Otherwise list the rows to change.",
                false,
            ));
        }
        // Each supported family has one group and Market group. Faction
        // painters have additional effects and are not similar to a Tech II.
        indices = projections
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(pos, module)| {
                let id = module.type_id;
                (id == main_type
                    || Family::of(id) == family
                        && super::item_effects::indices(id)
                            == super::item_effects::indices(main_type))
                .then_some(pos)
            })
            .collect();
    }

    let mut other_family_indices = Vec::new();
    let mut already_selected_indices = Vec::new();
    indices.retain(|&pos| {
        let current = projections[pos].type_id;
        if Family::of(current) != family {
            other_family_indices.push(pos);
        } else if current == type_id {
            already_selected_indices.push(pos);
        } else {
            return true;
        }
        false
    });

    // Pyfa removes and appends in descending source order. ModuleInfo
    // retains charge and state but omits projectionRange. Later removals
    // shift each appended row, so report its final position.
    let start = projections.len() - indices.len();
    let mut replacements = Vec::with_capacity(indices.len());
    for (offset, index) in indices.into_iter().enumerate() {
        let before = projections.remove(index);
        let after = TargetingProjection {
            type_id,
            range_m: None,
            ..before
        };
        projections.push(after);
        replacements.push(ProjectedModuleReplacement {
            before: row(index, before),
            after: row(start + offset, after),
        });
    }
    Ok(Change::ProjectedModuleVariation {
        replacements,
        other_family_indices,
        already_selected_indices,
    })
}

pub(super) fn apply(
    projections: &mut Vec<TargetingProjection>,
    edit: FitEdit,
    edit_index: usize,
) -> Result<Change, Issue> {
    if let FitEdit::SetProjectedModuleVariation {
        module_indices,
        all_similar,
        type_id,
    } = edit
    {
        return vary(
            projections,
            module_indices,
            all_similar,
            type_id,
            edit_index,
        );
    }
    let module_index = match &edit {
        FitEdit::AddProjectedModule { .. } if projections.len() < MAX_PROJECTIONS => {
            projections.len()
        }
        FitEdit::AddProjectedModule { .. } => {
            return Err(Issue::new(
                "resource_limit",
                format!("edits[{edit_index}].edit"),
                "The revision can hold up to three projected targeting modules.",
                false,
            ));
        }
        FitEdit::SetProjectedModuleCharge { module_index, .. }
        | FitEdit::SetProjectedModuleState { module_index, .. }
        | FitEdit::SetProjectedModuleRange { module_index, .. }
        | FitEdit::RemoveProjectedModule { module_index } => *module_index,
        _ => unreachable!("selected projected-module edit"),
    };
    let before = projections.get(module_index).copied();
    let mut projection = match edit {
        FitEdit::AddProjectedModule {
            type_id,
            charge_type_id,
            state,
            ..
        } => TargetingProjection {
            type_id,
            charge_type_id,
            state: state.unwrap_or(ModuleState::Active),
            range_m: None,
        },
        _ => before.ok_or_else(|| {
            Issue::new(
                "unknown_projected_module",
                format!("edits[{edit_index}].module_index"),
                "Use a current zero-based index in the projected-module collection.",
                false,
            )
        })?,
    };
    let invalid = |field, detail| {
        Issue::new(
            "unsupported_targeting_projection",
            format!("edits[{edit_index}].{field}"),
            detail,
            false,
        )
    };
    match edit {
        FitEdit::AddProjectedModule { range_m, .. }
        | FitEdit::SetProjectedModuleRange { range_m, .. } => {
            projection.range_m = match range_m {
                None => None,
                Some(value) if value == f64::from(RANGE_M) => Some(RANGE_M),
                Some(_) => return Err(invalid("range_m", "Use 10000 meters or null.")),
            };
        }
        FitEdit::SetProjectedModuleCharge { charge_type_id, .. } => {
            projection.charge_type_id = charge_type_id;
        }
        FitEdit::SetProjectedModuleState { state, .. } => projection.state = state,
        FitEdit::RemoveProjectedModule { .. } => {
            projections.remove(module_index);
            return Ok(Change::ProjectedModule {
                module_index,
                before: Some(row(module_index, projection)),
                after: None,
            });
        }
        _ => unreachable!("selected projected-module edit"),
    }
    if !matches!(projection.state, ModuleState::Active | ModuleState::Offline) {
        return Err(invalid("state", "Use active or offline."));
    }
    match (Family::of(projection.type_id), projection.charge_type_id) {
        (Some(Family::Dampener), None | Some(RANGE_SCRIPT | SCAN_RESOLUTION_SCRIPT))
        | (Some(Family::Painter), None) => (),
        (Some(Family::Dampener), Some(_)) => {
            return Err(invalid(
                "charge_type_id",
                "Use script 29015 or 29013, or null.",
            ));
        }
        (Some(Family::Painter), Some(_)) => {
            return Err(invalid(
                "charge_type_id",
                "Use null for the target painter.",
            ));
        }
        _ => {
            return Err(invalid(
                "type_id",
                "Use a Remote Sensor Dampener or Target Painter variation.",
            ));
        }
    }
    if before.is_none() {
        projections.push(projection);
    } else {
        projections[module_index] = projection;
    }
    Ok(Change::ProjectedModule {
        module_index,
        before: before.map(|prior| row(module_index, prior)),
        after: Some(row(module_index, projection)),
    })
}
