//! EVE XML for the qualified ordinary Kestrel equipment slice.

use std::{collections::HashMap, fmt::Write};

use super::{EftCatalog, Issue, dna};
use crate::{Module, Slot, TypeId, refine_data::KESTREL};

pub(super) fn export(
    catalog: &EftCatalog,
    admitted: &[(Slot, &Module)],
    quantities: &HashMap<(TypeId, TypeId), u32>,
    title: &str,
) -> Result<String, Issue> {
    if title.chars().any(|c| {
        !matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}')
    }) {
        return Err(Issue::new(
            "unsupported_export_fit",
            "fit.title",
            "The fit title contains a character forbidden by XML 1.0.",
            false,
        ));
    }

    let mut xml =
        String::from("<?xml version=\"1.0\" ?>\n<fittings count=\"1\">\n\t<fitting name=\"");
    write_attribute(&mut xml, title);
    xml.push_str("\">\n\t\t<description value=\"\"/>\n\t\t<shipType value=\"");
    write_attribute(&mut xml, catalog.export_name(KESTREL));
    xml.push_str("\"/>\n");

    let mut charges = Vec::new();
    let mut rack_counts = [0; 3];
    for (slot, module) in admitted {
        let (rack, label) = match slot {
            Slot::Low => (0, "low"),
            Slot::Med => (1, "med"),
            Slot::High => (2, "hi"),
            _ => unreachable!("ordinary Kestrel export rack"),
        };
        xml.push_str("\t\t<hardware type=\"");
        write_attribute(&mut xml, catalog.export_name(module.type_id));
        writeln!(xml, "\" slot=\"{label} slot {}\"/>", rack_counts[rack])
            .expect("writing to String cannot fail");
        rack_counts[rack] += 1;
        if let Some(charge) = module.charge_type_id {
            dna::add_quantity(&mut charges, charge, quantities[&(module.type_id, charge)]);
        }
    }
    for (id, count) in charges {
        write!(xml, "\t\t<hardware qty=\"{count}\" slot=\"cargo\" type=\"")
            .expect("writing to String cannot fail");
        write_attribute(&mut xml, catalog.export_name(id));
        xml.push_str("\"/>\n");
    }
    xml.push_str("\t</fitting>\n</fittings>\n");
    Ok(xml)
}

fn write_attribute(xml: &mut String, value: &str) {
    for c in value.chars() {
        match c {
            '&' => xml.push_str("&amp;"),
            '<' => xml.push_str("&lt;"),
            '>' => xml.push_str("&gt;"),
            '"' => xml.push_str("&quot;"),
            // Match the official Windows package's minidom attribute escaping.
            '\t' => xml.push_str("&#9;"),
            '\n' => xml.push_str("&#10;"),
            '\r' => xml.push_str("&#13;"),
            _ => xml.push(c),
        }
    }
}
