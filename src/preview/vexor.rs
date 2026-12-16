use super::{FitEdit, Issue};
use crate::{
    CargoStack, DroneStack, Fit, ModuleState,
    refine_data::{ANTIMATTER_CHARGE_M, DUAL_150MM_RAILGUN_I, vexor_eft_scope_issue},
    refine_drones::HOBGOBLIN_I,
};

pub(super) fn check_archived_shape(fit: &Fit) -> Result<(), Issue> {
    if let Some((field, detail)) = vexor_eft_scope_issue(fit) {
        return Err(Issue::new("unsupported_fit_shape", field, detail, false));
    }
    if fit.modules.len() != 3
        || fit.modules.iter().any(|module| {
            module.slot_index != Some(0)
                || module.state != Some(ModuleState::Offline)
                || (module.type_id == DUAL_150MM_RAILGUN_I
                    && module.charge_type_id != Some(ANTIMATTER_CHARGE_M))
        })
    {
        return Err(Issue::new(
            "unsupported_fit_shape",
            "fit.modules",
            "Use the archived Vexor's offline Damage Control I, 10MN Afterburner I and loaded Dual 150mm Railgun I in the first position of their racks.",
            false,
        ));
    }
    if !matches!(
        fit.drones.as_slice(),
        [DroneStack {
            mutation: None,
            type_id: HOBGOBLIN_I,
            quantity: 5,
            active_quantity: 0 | 5,
        }]
    ) {
        return Err(Issue::new(
            "unsupported_fit_shape",
            "fit.drones",
            "Use one stack of five Hobgoblin I, with all five stowed or deployed.",
            false,
        ));
    }
    if !matches!(
        fit.cargo.as_slice(),
        [CargoStack {
            type_id: ANTIMATTER_CHARGE_M,
            quantity: 200,
        }]
    ) {
        return Err(Issue::new(
            "unsupported_fit_shape",
            "fit.cargo",
            "Use one cargo stack of 200 Antimatter Charge M.",
            false,
        ));
    }
    Ok(())
}

pub(super) fn check_deployment_edit(edit: &FitEdit, index: usize) -> Result<(), Issue> {
    let (field, detail) = match edit {
        FitEdit::SetDroneActiveQuantity {
            stack_index: 0,
            active_quantity: 0 | 5,
        } => return Ok(()),
        FitEdit::SetDroneActiveQuantity { stack_index, .. } if *stack_index != 0 => (
            "stack_index",
            "Use stack index zero for the saved Vexor's Hobgoblin I.",
        ),
        FitEdit::SetDroneActiveQuantity { .. } => (
            "active_quantity",
            "Set active quantity to zero or five for the saved Vexor.",
        ),
        _ => (
            "edit",
            "Use set_drone_active_quantity to stow or deploy the saved Vexor's drone stack.",
        ),
    };
    Err(Issue::new(
        "unsupported_capture_scope",
        format!("edits[{index}].{field}"),
        detail,
        false,
    ))
}
