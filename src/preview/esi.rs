//! Offline fitting JSON from Pyfa's Copy dialog.

use std::{borrow::Cow, fmt::Write};

use super::Issue;
use crate::{Fit, Module, Slot};

pub(super) const CARGO_FLAG: u32 = 5;
pub(super) const DRONE_BAY_FLAG: u32 = 87;
const FIRST_MODULE_FLAGS: [u32; 3] = [11, 19, 27];

pub(super) fn export(
    admitted: &[(Slot, &Module)],
    fit: &Fit,
    title: &str,
    notes: &str,
) -> Result<String, Issue> {
    if admitted.is_empty() && fit.cargo.is_empty() && fit.drones.is_empty() {
        return Err(Issue::new(
            "unsupported_export_fit",
            "fit",
            "ESI export requires at least one fitted module, cargo stack or drone bay stack.",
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
    let cargo = fit
        .cargo
        .iter()
        .map(|stack| (CARGO_FLAG, stack.quantity, stack.type_id));
    let drones = fit
        .drones
        .iter()
        .map(|stack| (DRONE_BAY_FLAG, stack.quantity, stack.type_id));
    for (index, (flag, quantity, type_id)) in modules.chain(cargo).chain(drones).enumerate() {
        if index != 0 {
            text.push_str(", ");
        }
        write!(
            text,
            "{{\"flag\": {flag}, \"quantity\": {quantity}, \"type_id\": {type_id}}}"
        )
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
