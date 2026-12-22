//! Pyfa MultiBuy quantities and text for admitted fits.

use std::{collections::HashMap, fmt::Write};

use schemars::JsonSchema;
use serde::Serialize;

use super::{EftCatalog, eft::ExportNames};
use crate::{CargoStack, Fit, Module, Slot, TypeId};

pub(super) fn export(
    catalog: ExportNames<'_>,
    fit: &Fit,
    admitted: &[(Slot, &Module)],
    quantities: &HashMap<(TypeId, TypeId), u32>,
    loaded_charges: bool,
    cargo: &[CargoStack],
) -> String {
    let mut counts: HashMap<TypeId, u64> = HashMap::new();
    for (_, module) in admitted {
        *counts.entry(module.type_id).or_default() += 1;
        if let Some(charge) = module.charge_type_id.filter(|_| loaded_charges) {
            *counts.entry(charge).or_default() += u64::from(quantities[&(module.type_id, charge)]);
        }
    }
    for stack in &fit.drones {
        *counts.entry(stack.type_id).or_default() += u64::from(stack.quantity);
    }
    for stack in cargo {
        *counts.entry(stack.type_id).or_default() += u64::from(stack.quantity);
    }
    format_items(
        catalog,
        fit.ship_type_id,
        &ordered_items(catalog.catalog, counts),
    )
}

#[derive(Serialize, JsonSchema)]
pub(super) struct MultiBuyItem {
    pub(super) type_id: TypeId,
    pub(super) quantity: u64,
}

pub(super) fn ordered_items(
    catalog: &EftCatalog,
    counts: HashMap<TypeId, u64>,
) -> Vec<MultiBuyItem> {
    let mut items: Vec<_> = counts
        .into_iter()
        .map(|(type_id, quantity)| MultiBuyItem { type_id, quantity })
        .collect();
    items.sort_unstable_by_key(|item| catalog.multi_buy_order(item.type_id));
    items
}

pub(super) fn format_items(
    catalog: ExportNames<'_>,
    hull: TypeId,
    items: &[MultiBuyItem],
) -> String {
    let mut text = catalog.display_name(hull).to_owned();
    for &MultiBuyItem { type_id, quantity } in items {
        text.push('\n');
        text.push_str(catalog.display_name(type_id));
        if quantity != 1 {
            write!(text, " x{quantity}").expect("writing to String cannot fail");
        }
    }
    text
}
