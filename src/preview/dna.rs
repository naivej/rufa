//! Plain Ship DNA for the bounded EFT Kestrel equipment slice.
use std::{collections::HashMap, fmt::Write};

use super::Issue;
use crate::{Fit, Slot, TypeId, refine_data};

pub(super) fn export(
    fit: &Fit,
    quantities: &HashMap<(TypeId, TypeId), u32>,
) -> Result<String, Issue> {
    if fit.ship_type_id != refine_data::KESTREL {
        return Err(unsupported(
            "fit.ship_type_id",
            format!(
                "Ship type {} is outside the Kestrel export scope.",
                fit.ship_type_id
            ),
        ));
    }
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(unsupported(
            format!("fit.{field}"),
            format!("{field} is outside the plain DNA export scope."),
        ));
    }
    let max_modules: usize = super::KESTREL_RACKS[..3]
        .iter()
        .map(|(_, capacity)| capacity)
        .sum();
    if fit.modules.len() > max_modules {
        return Err(unsupported(
            "fit.modules",
            format!("The Kestrel supports at most {max_modules} modules in the admitted racks."),
        ));
    }
    let mut modules = Vec::new();
    let mut charges = Vec::new();
    let mut previous = None;
    for (module_index, module) in fit.modules.iter().enumerate() {
        let field = format!("fit.modules[{module_index}]");
        let Some(spec) = refine_data::MODULES
            .iter()
            .find(|spec| spec.id == module.type_id)
        else {
            return Err(unsupported(
                format!("{field}.type_id"),
                format!(
                    "Module type {} is outside the ordinary Kestrel export scope.",
                    module.type_id
                ),
            ));
        };
        let Some(index) = module.slot_index else {
            return Err(unsupported(
                format!("{field}.slot_index"),
                "An occupied module must have a rack position.",
            ));
        };
        let rack = match spec.slot() {
            Slot::Low => 2,
            Slot::Med => 1,
            Slot::High => 0,
            _ => {
                return Err(unsupported(
                    format!("{field}.type_id"),
                    "The module rack is outside the export scope.",
                ));
            }
        };
        let rank = 2 - rack;
        let capacity = super::KESTREL_RACKS[rack].1;
        let position = (rank, index);
        if index as usize >= capacity || previous.is_some_and(|last| last >= position) {
            return Err(unsupported(
                format!("{field}.slot_index"),
                format!(
                    "Rack position {index} is out of bounds, duplicated or out of low-to-high order."
                ),
            ));
        }
        for (name, present) in [
            ("mutation", module.mutation.is_some()),
            ("range_m", module.range_m.is_some()),
            ("spool", module.spool.is_some()),
        ] {
            if present {
                return Err(unsupported(
                    format!("{field}.{name}"),
                    format!("Module {name} is outside the plain DNA export scope."),
                ));
            }
        }
        previous = Some(position);
        add(&mut modules, module.type_id, 1);
        if let Some(charge) = module.charge_type_id {
            let Some(&quantity) = quantities.get(&(module.type_id, charge)) else {
                return Err(unsupported(
                    format!("{field}.charge_type_id"),
                    format!(
                        "Charge type {charge} on module type {} is outside the export scope.",
                        module.type_id
                    ),
                ));
            };
            add(&mut charges, charge, quantity);
        }
    }
    let mut text = fit.ship_type_id.to_string();
    for (id, count) in modules.into_iter().chain(charges) {
        write!(&mut text, ":{id};{count}").expect("writing to String cannot fail");
    }
    text.push_str("::");
    Ok(text)
}

fn unsupported(field: impl Into<String>, detail: impl Into<String>) -> Issue {
    Issue::new("unsupported_export_fit", field, detail, false)
}

fn add(items: &mut Vec<(TypeId, u32)>, id: TypeId, quantity: u32) {
    if let Some((_, count)) = items.iter_mut().find(|(key, _)| *key == id) {
        *count += quantity;
    } else {
        items.push((id, quantity));
    }
}
