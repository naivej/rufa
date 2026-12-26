//! Fitting JSON for Pyfa’s Copy and Export to EVE dialogs and EVE’s named locations.

use std::{borrow::Cow, collections::HashMap, fmt::Write};

use super::{EsiPushItem, Issue, dna::add_quantity};
use crate::{Fit, Module, Slot, TypeId};

pub(super) const CARGO_FLAG: u32 = 5;
pub(super) const DRONE_BAY_FLAG: u32 = 87;
const FIRST_MODULE_FLAGS: [u32; 3] = [11, 19, 27];

#[derive(Clone, Copy)]
pub(super) enum Locations {
    Pyfa,
    Eve,
}

pub(super) struct PushExportInput<'a> {
    pub ship_name: &'a str,
    pub title: &'a str,
    pub notes: &'a str,
    pub include_notes: bool,
    pub has_private_notes: bool,
    pub magazines: Option<&'a HashMap<(TypeId, TypeId), u32>>,
}

pub(super) struct PushPayload {
    pub body: String,
    pub eft_text: String,
    pub final_name: String,
    pub name_truncated: bool,
    pub description: String,
    pub notes_truncated: bool,
    pub items: Vec<EsiPushItem>,
    pub differences: Vec<String>,
    pub warnings: Vec<String>,
}

pub(super) fn export(
    admitted: &[(Slot, &Module)],
    fit: &Fit,
    title: &str,
    notes: &str,
    magazines: Option<&HashMap<(TypeId, TypeId), u32>>,
    locations: Locations,
) -> Result<String, Issue> {
    export_inner(admitted, fit, title, notes, magazines, locations, None).map(|(text, _)| text)
}

pub(super) fn export_push(
    admitted: &[(Slot, &Module)],
    fit: &Fit,
    input: PushExportInput<'_>,
    item_name: impl Fn(TypeId) -> String,
) -> Result<PushPayload, Issue> {
    let mut items = Vec::new();
    let mut differences = Vec::new();
    let mut warnings = Vec::new();
    let effective_notes = if input.include_notes { input.notes } else { "" };
    let (body, compacted) = export_inner(
        admitted,
        fit,
        input.title,
        effective_notes,
        input.magazines,
        Locations::Eve,
        Some((&mut items, &item_name)),
    )?;
    let name_truncated = input.title.chars().nth(50).is_some();
    let final_name = truncate(input.title, 50).into_owned();
    let notes_truncated = input.include_notes && effective_notes.chars().nth(400).is_some();
    let description = truncate(effective_notes, 400).into_owned();
    if compacted {
        differences.push(
            "Empty slots were skipped; module locations were compacted to contiguous EVE slot flags."
                .into(),
        );
    }
    if name_truncated {
        differences.push(format!(
            "Fitting name truncated from {} to 50 characters.",
            input.title.chars().count()
        ));
    }
    if !input.include_notes {
        if input.has_private_notes || !input.notes.is_empty() {
            differences.push("Description left empty; private notes were not included.".into());
        }
    } else if notes_truncated {
        differences.push(format!(
            "Description truncated from {} to 400 characters.",
            effective_notes.chars().count()
        ));
    }
    let has_loaded_charges = admitted.iter().any(|(_, m)| m.charge_type_id.is_some());
    if has_loaded_charges {
        if input.magazines.is_some() {
            let total: u64 = items
                .iter()
                .filter(|item| item.is_loaded_magazine)
                .map(|item| item.quantity)
                .sum();
            differences.push(format!(
                "Loaded magazines ({total} rounds total) are sent as Cargo rows; launchers stay unloaded."
            ));
        } else {
            differences.push("Loaded magazines were omitted from this export.".into());
        }
    }
    if !fit.cargo.is_empty() {
        differences.push("Loose cargo stacks remain separate from loaded magazine totals.".into());
    }
    warnings.push(
        "EVE fittings omit per-launcher loads, module activation state and pilot skills.".into(),
    );
    let eft_text = format_eft_from_items(input.ship_name, &final_name, &items);
    Ok(PushPayload {
        body,
        eft_text,
        final_name,
        name_truncated,
        description,
        notes_truncated,
        items,
        differences,
        warnings,
    })
}

fn format_eft_from_items(ship_name: &str, final_name: &str, items: &[EsiPushItem]) -> String {
    let clean_name: String = final_name
        .chars()
        .map(|c| if matches!(c, '\r' | '\n') { ' ' } else { c })
        .collect();
    let mut out = format!("[{ship_name}, {clean_name}]");

    let mut lows = Vec::new();
    let mut mids = Vec::new();
    let mut highs = Vec::new();
    let mut drones = Vec::new();
    let mut cargo = Vec::new();

    for item in items {
        if item.flag.starts_with("LoSlot") {
            lows.push(item.name.as_str());
        } else if item.flag.starts_with("MedSlot") {
            mids.push(item.name.as_str());
        } else if item.flag.starts_with("HiSlot") {
            highs.push(item.name.as_str());
        } else if item.flag == "DroneBay" {
            drones.push((item.name.as_str(), item.quantity));
        } else if item.flag == "Cargo" {
            cargo.push((item.name.as_str(), item.quantity));
        }
    }

    let racks: Vec<String> = [lows, mids, highs]
        .into_iter()
        .filter(|rack| !rack.is_empty())
        .map(|rack| rack.join("\n"))
        .collect();
    let mut has_body = false;
    if !racks.is_empty() {
        out.push_str("\n\n");
        out.push_str(&racks.join("\n\n"));
        has_body = true;
    }
    if !drones.is_empty() {
        out.push_str(if has_body { "\n\n\n" } else { "\n\n" });
        for (idx, (name, qty)) in drones.iter().enumerate() {
            if idx != 0 {
                out.push('\n');
            }
            write!(out, "{name} x{qty}").expect("writing to String cannot fail");
        }
        has_body = true;
    }
    if !cargo.is_empty() {
        out.push_str(if has_body { "\n\n\n" } else { "\n\n" });
        for (idx, (name, qty)) in cargo.iter().enumerate() {
            if idx != 0 {
                out.push('\n');
            }
            write!(out, "{name} x{qty}").expect("writing to String cannot fail");
        }
    }
    out
}

#[allow(clippy::type_complexity)]
fn export_inner(
    admitted: &[(Slot, &Module)],
    fit: &Fit,
    title: &str,
    notes: &str,
    magazines: Option<&HashMap<(TypeId, TypeId), u32>>,
    locations: Locations,
    mut summary: Option<(&mut Vec<EsiPushItem>, &dyn Fn(TypeId) -> String)>,
) -> Result<(String, bool), Issue> {
    if admitted.is_empty() && fit.cargo.is_empty() && fit.drones.is_empty() {
        return Err(Issue::new(
            "unsupported_export_fit",
            "fit",
            "ESI export requires at least one fitted module, cargo stack or drone bay stack.",
            false,
        ));
    }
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
    let mut compacted = false;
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
        let contiguous = flag - FIRST_MODULE_FLAGS[index];
        if module.slot_index.is_some_and(|raw| raw != contiguous) {
            compacted = true;
        }
        flags[index] += 1;
        (flag, 1, module.type_id, false)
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
        .map(|(id, count)| (CARGO_FLAG, count, id, true));
    let cargo = fit
        .cargo
        .iter()
        .map(|stack| (CARGO_FLAG, u64::from(stack.quantity), stack.type_id, false));
    let drones = fit.drones.iter().map(|stack| {
        (
            DRONE_BAY_FLAG,
            u64::from(stack.quantity),
            stack.type_id,
            false,
        )
    });
    let items = modules.chain(cargo).chain(magazines).chain(drones);
    for (index, (flag, quantity, type_id, is_loaded_magazine)) in items.enumerate() {
        if index != 0 {
            text.push_str(", ");
        }
        text.push_str("{\"flag\": ");
        let flag_name = match locations {
            Locations::Pyfa => {
                write!(text, "{flag}").expect("writing to String cannot fail");
                None
            }
            Locations::Eve => {
                if quantity == 0 || index >= 512 {
                    return Err(Issue::new(
                        "invalid_fitting",
                        "revision",
                        "EVE posting supports up to 512 item rows with positive quantities. Remove empty stacks or reduce the fit.",
                        false,
                    ));
                }
                let Some(name) = eve_flag_name(flag) else {
                    return Err(Issue::new(
                        "invalid_fitting",
                        "revision",
                        "The fitting contains a location that cannot be posted to EVE.",
                        false,
                    ));
                };
                write!(text, "\"{name}\"").expect("writing to String cannot fail");
                Some(name)
            }
        };
        write!(text, ", \"quantity\": {quantity}, \"type_id\": {type_id}}}")
            .expect("writing to String cannot fail");
        if let Some((ref mut list, lookup)) = summary {
            list.push(EsiPushItem {
                flag: flag_name
                    .expect("push summary uses EVE named flags")
                    .into_owned(),
                type_id,
                name: lookup(type_id),
                quantity,
                is_loaded_magazine,
            });
        }
    }
    text.push_str("]}");
    Ok((text, compacted))
}

fn eve_flag_name(flag: u32) -> Option<Cow<'static, str>> {
    match flag {
        CARGO_FLAG => Some(Cow::Borrowed("Cargo")),
        DRONE_BAY_FLAG => Some(Cow::Borrowed("DroneBay")),
        11..=18 => Some(Cow::Owned(format!(
            "LoSlot{}",
            flag - FIRST_MODULE_FLAGS[0]
        ))),
        19..=26 => Some(Cow::Owned(format!(
            "MedSlot{}",
            flag - FIRST_MODULE_FLAGS[1]
        ))),
        27..=34 => Some(Cow::Owned(format!(
            "HiSlot{}",
            flag - FIRST_MODULE_FLAGS[2]
        ))),
        _ => None,
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CargoStack;

    #[test]
    fn export_push_compacts_slots_truncates_and_separates_notes_and_magazines() {
        let low = Module {
            type_id: 12274,
            charge_type_id: None,
            slot_index: Some(1), // gap at 0
            state: None,
            range_m: None,
            spool: None,
            mutation: None,
        };
        let high = Module {
            type_id: 499,
            charge_type_id: Some(210),
            slot_index: Some(0),
            state: None,
            range_m: None,
            spool: None,
            mutation: None,
        };
        let mut fit = Fit::from_modules(602, vec![low.clone(), high.clone()]);
        fit.cargo = vec![CargoStack {
            type_id: 210,
            quantity: 25,
        }];
        let admitted = [(Slot::Low, &low), (Slot::High, &high)];
        let quantities = HashMap::from([((499, 210), 40u32)]);
        let long_title = "K".repeat(55);
        let long_notes = "N".repeat(405);

        let omitted = export_push(
            &admitted,
            &fit,
            PushExportInput {
                ship_name: "Kestrel",
                title: &long_title,
                notes: "",
                include_notes: false,
                has_private_notes: true,
                magazines: Some(&quantities),
            },
            |id| format!("Item {id}"),
        )
        .unwrap();
        assert_eq!(omitted.final_name.len(), 50);
        assert!(omitted.final_name.ends_with("..."));
        assert!(omitted.name_truncated);
        assert_eq!(omitted.description, "");
        assert!(!omitted.notes_truncated);
        assert_eq!(omitted.items.len(), 4);
        assert_eq!(omitted.items[0].flag, "LoSlot0");
        assert_eq!(omitted.items[1].flag, "HiSlot0");
        assert_eq!(omitted.items[2].flag, "Cargo");
        assert_eq!(omitted.items[2].quantity, 25);
        assert!(!omitted.items[2].is_loaded_magazine);
        assert_eq!(omitted.items[3].flag, "Cargo");
        assert_eq!(omitted.items[3].quantity, 40);
        assert!(omitted.items[3].is_loaded_magazine);
        assert_eq!(
            omitted.eft_text,
            format!(
                "[Kestrel, {}]\n\nItem 12274\n\nItem 499\n\n\nItem 210 x25\nItem 210 x40",
                omitted.final_name
            )
        );
        assert!(!omitted.eft_text.contains("LoSlot"));
        assert!(!omitted.eft_text.contains("HiSlot"));
        assert!(omitted.differences.iter().any(|d| d.contains("compacted")));
        assert!(
            omitted
                .differences
                .iter()
                .any(|d| d.contains("private notes were not included"))
        );

        let included = export_push(
            &admitted,
            &fit,
            PushExportInput {
                ship_name: "Kestrel",
                title: "Short",
                notes: &long_notes,
                include_notes: true,
                has_private_notes: true,
                magazines: None,
            },
            |id| format!("Item {id}"),
        )
        .unwrap();
        assert_eq!(included.description.len(), 400);
        assert!(included.description.ends_with("..."));
        assert!(included.notes_truncated);
        assert_eq!(included.items.len(), 3);
        assert_eq!(
            included.eft_text,
            "[Kestrel, Short]\n\nItem 12274\n\nItem 499\n\n\nItem 210 x25"
        );
        assert!(
            included
                .differences
                .iter()
                .any(|d| d.contains("Loaded magazines were omitted"))
        );
        assert!(
            included
                .body
                .contains(&format!("\"description\": \"{}\"", included.description))
        );
    }

    #[test]
    fn format_eft_from_items_renders_drones_and_cargo_and_sanitizes_header_newlines() {
        let items = vec![
            EsiPushItem {
                flag: "LoSlot0".into(),
                type_id: 1,
                name: "Drone Damage Amplifier II".into(),
                quantity: 1,
                is_loaded_magazine: false,
            },
            EsiPushItem {
                flag: "MedSlot0".into(),
                type_id: 2,
                name: "10MN Afterburner II".into(),
                quantity: 1,
                is_loaded_magazine: false,
            },
            EsiPushItem {
                flag: "DroneBay".into(),
                type_id: 3,
                name: "Hammerhead II".into(),
                quantity: 5,
                is_loaded_magazine: false,
            },
            EsiPushItem {
                flag: "Cargo".into(),
                type_id: 4,
                name: "Nanite Repair Paste".into(),
                quantity: 50,
                is_loaded_magazine: false,
            },
        ];
        let eft = format_eft_from_items("Vexor", "Line1\nLine2", &items);
        assert_eq!(
            eft,
            "[Vexor, Line1 Line2]\n\nDrone Damage Amplifier II\n\n10MN Afterburner II\n\n\nHammerhead II x5\n\n\nNanite Repair Paste x50"
        );
    }
}
