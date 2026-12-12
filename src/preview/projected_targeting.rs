use crate::{
    ModuleState,
    refine_incoming_targeting::{
        DAMPENER, MAX_PROJECTIONS, PAINTER, RANGE_M, RANGE_SCRIPT, SCAN_RESOLUTION_SCRIPT,
        TargetingProjection, TargetingProjections,
    },
};

use super::{
    Change, FitEdit, Issue,
    model::{ProjectedDrones, ProjectedTargetingModule},
};

pub(super) fn apply_drones(
    current: &mut Option<ProjectedDrones>,
    edit: FitEdit,
    index: usize,
) -> Result<Change, Issue> {
    let invalid = |code, field: &str, detail| {
        Issue::new(code, format!("edits[{index}].{field}"), detail, false)
    };
    let after = match edit {
        FitEdit::SetProjectedDrones(stack) => {
            if stack.type_id != crate::refine_incoming_ecm::HORNET_EC_300 {
                return Err(invalid(
                    "unsupported_projected_drone",
                    "type_id",
                    "Use Hornet EC-300 (23707).",
                ));
            }
            if !(1..=5).contains(&stack.active_drones) {
                return Err(invalid(
                    "invalid_incoming_ecm_count",
                    "active_drones",
                    "Use one to five active drones or remove_projected_drones.",
                ));
            }
            if let Err(error) =
                crate::refine_incoming_ecm::validate_request(stack.active_drones, stack.range_m)
            {
                return Err(Issue::new(
                    error.code,
                    format!("edits[{index}].range_m"),
                    error.detail,
                    false,
                ));
            }
            Some(stack)
        }
        FitEdit::RemoveProjectedDrones {} if current.is_some() => None,
        FitEdit::RemoveProjectedDrones {} => {
            return Err(invalid(
                "unknown_projected_drone",
                "edit",
                "This revision has no projected stack.",
            ));
        }
        _ => unreachable!("selected projected-drone edit"),
    };
    Ok(Change::ProjectedDrones {
        projected_drones_before: std::mem::replace(current, after),
        projected_drones_after: after,
    })
}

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

pub(super) fn apply(
    projections: &mut Vec<TargetingProjection>,
    edit: FitEdit,
    edit_index: usize,
) -> Result<Change, Issue> {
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
    match (projection.type_id, projection.charge_type_id) {
        (DAMPENER, None | Some(RANGE_SCRIPT | SCAN_RESOLUTION_SCRIPT)) | (PAINTER, None) => (),
        (DAMPENER, Some(_)) => {
            return Err(invalid(
                "charge_type_id",
                "Use script 29015 or 29013, or null.",
            ));
        }
        (PAINTER, Some(_)) => {
            return Err(invalid(
                "charge_type_id",
                "Use null for the target painter.",
            ));
        }
        _ => return Err(invalid("type_id", "Use module type 1969 or 19806.")),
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
