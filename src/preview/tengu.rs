//! Physical rack views and edits for qualified Tengu subsystem fits.

use std::collections::BTreeMap;

use crate::{
    Evaluation, Fit, ModuleState, Resource, Slot,
    refine_tengu::{SubsystemKind, charged_defensive, subsystem_kind, supports_charged_assembly},
};

use super::{Change, FitEdit, FittedModule, Issue, module_position, module_view};

#[derive(Clone, Copy)]
pub(super) struct Racks {
    ordinary_widths: [u8; 4],
    pub(super) subsystem_width: usize,
}

impl Racks {
    pub(super) fn new(evaluation: &Evaluation, subsystem_width: usize) -> Self {
        let ordinary_widths = [
            Resource::HighSlots,
            Resource::MedSlots,
            Resource::LowSlots,
            Resource::RigSlots,
        ]
        .map(|resource| evaluation.resources[&resource][1] as u8);
        Self {
            ordinary_widths,
            subsystem_width,
        }
    }

    pub(super) fn capacities(self) -> [(Slot, usize); 5] {
        let [high, med, low, rig] = self.ordinary_widths;
        [
            (Slot::High, usize::from(high)),
            (Slot::Med, usize::from(med)),
            (Slot::Low, usize::from(low)),
            (Slot::Rig, usize::from(rig)),
            (Slot::Subsystem, self.subsystem_width),
        ]
    }

    pub(super) fn view(self) -> BTreeMap<Slot, Vec<Option<FittedModule>>> {
        self.capacities()
            .into_iter()
            .map(|(slot, width)| (slot, vec![None; width]))
            .collect()
    }
}

pub(super) fn edit(
    fit: &mut Fit,
    edit: FitEdit,
    field: impl Fn(&str) -> String,
) -> Result<Change, Issue> {
    let charged = supports_charged_assembly(fit);
    let outside_scope = |name| {
        Issue::new(
            "unsupported_subsystem_edit",
            field(name),
            if charged {
                "Replace the fitted Supplemental Screening or Covert Reconfiguration subsystem with the other."
            } else {
                "Replace one fitted Tengu defensive subsystem with another, or remove the offensive subsystem."
            },
            false,
        )
    };
    let (slot_index, replace) = match edit {
        FitEdit::InstallModule {
            slot: Slot::Subsystem,
            slot_index,
            type_id,
        } if subsystem_kind(type_id) == Some(SubsystemKind::Defensive)
            && (!charged || charged_defensive(type_id)) =>
        {
            (slot_index, Some(type_id))
        }
        FitEdit::RemoveModule {
            slot: Slot::Subsystem,
            slot_index,
        } if !charged => (slot_index, None),
        _ => return Err(outside_scope("edit")),
    };
    let position = module_position(fit, Slot::Subsystem, slot_index).ok_or_else(|| {
        Issue::new(
            "empty_slot",
            field("slot_index"),
            "Select a fitted subsystem position.",
            false,
        )
    })?;
    let module = &mut fit.modules[position];
    let kind = subsystem_kind(module.type_id);
    let before = module_view(module);
    let after = if let Some(type_id) = replace {
        if kind != Some(SubsystemKind::Defensive) {
            return Err(outside_scope("slot_index"));
        }
        if module.type_id == type_id {
            return Err(Issue::new(
                "unchanged_subsystem",
                field("type_id"),
                "The same defensive subsystem is already fitted.",
                false,
            ));
        }
        module.type_id = type_id;
        module.state = Some(ModuleState::Online);
        Some(module_view(module))
    } else {
        if kind != Some(SubsystemKind::Offensive) {
            return Err(outside_scope("slot_index"));
        }
        fit.modules.remove(position);
        None
    };
    Ok(Change::Slot {
        slot: Slot::Subsystem,
        slot_index,
        before: Some(before),
        after,
        adjusted_states: Vec::new(),
    })
}
