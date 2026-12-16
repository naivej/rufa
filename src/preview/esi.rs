//! Fitting JSON for Pyfa’s Copy and Export to EVE dialogs and EVE’s named locations.

use std::{borrow::Cow, collections::HashMap, fmt::Write};

use super::{Issue, dna::add_quantity};
use crate::{Fit, Module, Slot, TypeId};

pub(super) const CARGO_FLAG: u32 = 5;
pub(super) const DRONE_BAY_FLAG: u32 = 87;
const FIRST_MODULE_FLAGS: [u32; 3] = [11, 19, 27];

#[derive(Clone, Copy)]
pub(super) enum Locations {
    Pyfa,
    #[cfg(windows)]
    Eve,
}

pub(super) fn export(
    admitted: &[(Slot, &Module)],
    fit: &Fit,
    title: &str,
    notes: &str,
    magazines: Option<&HashMap<(TypeId, TypeId), u32>>,
    locations: Locations,
) -> Result<String, Issue> {
    if admitted.is_empty() && fit.cargo.is_empty() && fit.drones.is_empty() {
        return Err(Issue::new(
            "unsupported_export_fit",
            "fit",
            "ESI export requires at least one fitted module, cargo stack or drone bay stack.",
            false,
        ));
    }
    #[cfg(windows)]
    if matches!(locations, Locations::Eve) && title.trim().is_empty() {
        return Err(Issue::new(
            "invalid_fitting",
            "revision",
            "Choose a fitting with a nonempty name before posting to EVE.",
            false,
        ));
    }
    let mut text = String::from("{\"name\": ");
    push_json_string(&mut text, &truncate(title, 50));
    write!(
        text,
        ", \"ship_type_id\": {}, \"description\": ",
        fit.ship_type_id,
    )
    .expect("writing to String cannot fail");
    push_json_string(&mut text, &truncate(notes, 400));
    text.push_str(", \"items\": [");
    let mut flags = FIRST_MODULE_FLAGS;
    let modules = admitted.iter().map(|(slot, module)| {
        let index = match slot {
            Slot::Low => 0,
            Slot::Med => 1,
            Slot::High => 2,
            Slot::Rig | Slot::Subsystem | Slot::Service => {
                unreachable!("ESI export admits low, medium and high racks")
            }
        };
        let flag = flags[index];
        flags[index] += 1;
        (flag, 1, module.type_id)
    });
    // Port groups only fitted magazines, in the module traversal order.
    // An existing loose stack of the same type keeps its own cargo row.
    let mut loaded = Vec::new();
    if let Some(quantities) = magazines {
        for (_, module) in admitted {
            if let Some(charge) = module.charge_type_id {
                let count = quantities.get(&(module.type_id, charge)).ok_or_else(|| {
                    Issue::new(
                        "unsupported_export_fit",
                        "fit.modules.charge_type_id",
                        "Unqualified magazine capacity.",
                        false,
                    )
                })?;
                add_quantity(&mut loaded, charge, u64::from((*count).max(1)));
            }
        }
    }
    let magazines = loaded
        .into_iter()
        .map(|(id, count)| (CARGO_FLAG, count, id));
    let cargo = fit
        .cargo
        .iter()
        .map(|stack| (CARGO_FLAG, u64::from(stack.quantity), stack.type_id));
    let drones = fit
        .drones
        .iter()
        .map(|stack| (DRONE_BAY_FLAG, u64::from(stack.quantity), stack.type_id));
    let items = modules.chain(cargo).chain(magazines).chain(drones);
    for (index, (flag, quantity, type_id)) in items.enumerate() {
        if index != 0 {
            text.push_str(", ");
        }
        text.push_str("{\"flag\": ");
        match locations {
            Locations::Pyfa => write!(text, "{flag}"),
            #[cfg(windows)]
            Locations::Eve => {
                if quantity == 0 || index >= 512 {
                    return Err(Issue::new("invalid_fitting", "revision",
                        "EVE posting supports up to 512 item rows with positive quantities. Remove empty stacks or reduce the fit.", false));
                }
                match flag {
                    CARGO_FLAG => write!(text, "\"Cargo\""),
                    DRONE_BAY_FLAG => write!(text, "\"DroneBay\""),
                    11..=18 => write!(text, "\"LoSlot{}\"", flag - FIRST_MODULE_FLAGS[0]),
                    19..=26 => write!(text, "\"MedSlot{}\"", flag - FIRST_MODULE_FLAGS[1]),
                    27..=34 => write!(text, "\"HiSlot{}\"", flag - FIRST_MODULE_FLAGS[2]),
                    _ => return Err(Issue::new("invalid_fitting", "revision",
                        "The fitting contains a location that cannot be posted to EVE.", false)),
                }
            }
        }.expect("writing to String cannot fail");
        write!(text, ", \"quantity\": {quantity}, \"type_id\": {type_id}}}")
            .expect("writing to String cannot fail");
    }
    text.push_str("]}");
    Ok(text)
}

fn truncate(value: &str, limit: usize) -> Cow<'_, str> {
    if value.chars().nth(limit).is_none() {
        return Cow::Borrowed(value);
    }
    let end = value
        .char_indices()
        .nth(limit - 3)
        .expect("value exceeds the character limit")
        .0;
    Cow::Owned(format!("{}...", &value[..end]))
}

// Match Python's default json.dumps spacing and ensure_ascii behavior.
fn push_json_string(text: &mut String, value: &str) {
    let quoted = serde_json::to_string(value).expect("a string serializes to JSON");
    for c in quoted.chars() {
        if c < '\u{7f}' {
            text.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                write!(text, "\\u{unit:04x}").expect("writing to String cannot fail");
            }
        }
    }
}
