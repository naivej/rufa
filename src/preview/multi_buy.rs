//! Unoptimized Pyfa MultiBuy text for the bounded Kestrel equipment slice.

use std::{collections::HashMap, fmt::Write};

use super::{DAMAGE_CONTROL_I, EftCatalog, Issue};
use crate::{CargoStack, Module, Slot, TypeId, refine_data::KESTREL};

pub(super) fn export(
    catalog: &EftCatalog,
    admitted: &[(Slot, &Module)],
    quantities: &HashMap<(TypeId, TypeId), u32>,
    loaded_charges: bool,
    cargo: &[CargoStack],
) -> Result<String, Issue> {
    let mut counts: HashMap<TypeId, u64> = HashMap::new();
    for (_, module) in admitted {
        let count = counts.entry(module.type_id).or_default();
        *count += 1;
        if module.type_id == DAMAGE_CONTROL_I && *count > 1 {
            return Err(Issue::new(
                "unsupported_export_fit",
                "fit.modules",
                "MultiBuy supports at most one Damage Control I because Pyfa drops the duplicate during import.",
                false,
            ));
        }
        if let Some(charge) = module.charge_type_id.filter(|_| loaded_charges) {
            *counts.entry(charge).or_default() += u64::from(quantities[&(module.type_id, charge)]);
        }
    }
    for stack in cargo {
        *counts.entry(stack.type_id).or_default() += u64::from(stack.quantity);
    }
    let mut items: Vec<_> = counts.into_iter().collect();
    items.sort_unstable_by_key(|&(id, _)| catalog.multi_buy_order(id));
    let mut text = catalog.export_name(KESTREL).to_owned();
    for (id, quantity) in items {
        text.push('\n');
        text.push_str(catalog.export_name(id));
        if quantity != 1 {
            write!(text, " x{quantity}").expect("writing to String cannot fail");
        }
    }
    Ok(text)
}
