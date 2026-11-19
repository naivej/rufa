//! Offline JSON from Pyfa's Copy dialog for the ordinary Kestrel fitting slice.

use std::{borrow::Cow, fmt::Write};

use super::Issue;
use crate::{CargoStack, Module, Slot, refine_data::KESTREL};

pub(super) const CARGO_FLAG: u32 = 5;
const FIRST_MODULE_FLAGS: [u32; 3] = [11, 19, 27];

pub(super) fn export(
    admitted: &[(Slot, &Module)],
    cargo: &[CargoStack],
    title: &str,
) -> Result<String, Issue> {
    if admitted.is_empty() && cargo.is_empty() {
        return Err(Issue::new(
            "unsupported_export_fit",
            "fit",
            "ESI export requires at least one module or cargo stack.",
            false,
        ));
    }
    let title = if title.chars().nth(50).is_some() {
        let end = title
            .char_indices()
            .nth(47)
            .expect("title exceeds 50 characters")
            .0;
        Cow::Owned(format!("{}...", &title[..end]))
    } else {
        Cow::Borrowed(title)
    };
    let mut text = String::from("{\"name\": ");
    // Match Python's default json.dumps spacing and ensure_ascii behavior.
    let quoted = serde_json::to_string(title.as_ref()).expect("a string serializes to JSON");
    for c in quoted.chars() {
        if c < '\u{7f}' {
            text.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                write!(text, "\\u{unit:04x}").expect("writing to String cannot fail");
            }
        }
    }
    write!(
        text,
        ", \"ship_type_id\": {KESTREL}, \"description\": \"\", \"items\": ["
    )
    .expect("writing to String cannot fail");

    let mut flags = FIRST_MODULE_FLAGS;
    let modules = admitted.iter().map(|(slot, module)| {
        let index = match slot {
            Slot::Low => 0,
            Slot::Med => 1,
            Slot::High => 2,
            _ => unreachable!("ordinary Kestrel export rack"),
        };
        let flag = flags[index];
        flags[index] += 1;
        (flag, 1, module.type_id)
    });
    let cargo = cargo
        .iter()
        .map(|stack| (CARGO_FLAG, stack.quantity, stack.type_id));
    for (index, (flag, quantity, type_id)) in modules.chain(cargo).enumerate() {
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
