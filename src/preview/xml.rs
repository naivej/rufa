//! EVE XML for the qualified ordinary Kestrel equipment slice.

use std::{borrow::Cow, collections::HashMap, fmt::Write};

use roxmltree::{Document, Node, ParsingOptions};

use super::{EftCatalog, Issue, KESTREL_RACKS, dna};
use crate::{
    CargoStack, Fit, Module, Slot, TypeId,
    refine_cargo::MAX_CARGO_STACKS,
    refine_data::{self, KESTREL},
};

pub(super) const MAX_BYTES: usize = 4096;
const MAX_NODES: u32 = MAX_BYTES as u32;
// In the admitted equipment, only this module's group has maxGroupFitted set.
const DAMAGE_CONTROL_I: TypeId = 2046;

pub(super) fn import(
    catalog: &EftCatalog,
    raw: &str,
    index: usize,
) -> Result<(String, Fit, Vec<Issue>), Issue> {
    let input = format!("inputs[{index}]");
    if raw.len() > MAX_BYTES {
        return Err(Issue::new(
            "resource_limit",
            input,
            format!("Each XML input can use up to {MAX_BYTES} UTF-8 bytes."),
            false,
        ));
    }
    let invalid = |detail: &str| Issue::new("invalid_xml", &input, detail, false);
    let xml = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    // roxmltree expects a literal space after <?xml. XML and Pyfa also accept a tab.
    let xml = match xml.strip_prefix("<?xml\t") {
        Some(rest) => Cow::Owned(format!("<?xml {rest}")),
        None => Cow::Borrowed(xml),
    };
    let document = parse_document(&xml, &input)?;
    let root = document.root_element();
    let mut fittings = root.children().filter(Node::is_element);
    let fitting = fittings.next().filter(|node| node.has_tag_name("fitting"));
    let Some(fitting) = fitting else {
        return Err(invalid("Supply a fitting under the fittings element."));
    };
    if fittings.next().is_some()
        || !root.has_tag_name("fittings")
        || !has_only_attributes(root, &["count"])
        || has_nonblank_text(root)
    {
        return Err(invalid(
            "Supply exactly one fitting under the fittings element.",
        ));
    }
    if !has_only_attributes(fitting, &["name"]) || has_nonblank_text(fitting) {
        return Err(invalid(
            "Use the standard EVE XML fitting elements and attributes.",
        ));
    }
    let title = fitting
        .attribute("name")
        .unwrap_or_default()
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    let one_leaf = |name| {
        let mut nodes = fitting.children().filter(|node| node.has_tag_name(name));
        let node = nodes.next()?;
        (nodes.next().is_none() && is_leaf(node) && has_only_attributes(node, &["value"]))
            .then_some(node)
    };
    let ship = one_leaf("shipType")
        .and_then(|node| node.attribute("value"))
        .ok_or_else(|| invalid("Supply one shipType element with a value."))?;
    if ship != catalog.export_name(KESTREL) {
        return Err(Issue::new(
            "unsupported_ship",
            &input,
            format!(
                "Use the canonical Kestrel hull name. '{ship}' is outside this XML import scope."
            ),
            false,
        ));
    }
    let description =
        one_leaf("description").ok_or_else(|| invalid("Supply one description element."))?;
    if description
        .attribute("value")
        .is_some_and(|notes| !notes.is_empty())
    {
        return Err(Issue::new(
            "unsupported_xml",
            &input,
            "Fit notes are outside this XML import scope. Use an empty description.",
            false,
        ));
    }
    if fitting.children().filter(Node::is_element).any(|node| {
        !["shipType", "description", "hardware"]
            .into_iter()
            .any(|tag| node.has_tag_name(tag))
    }) {
        return Err(invalid(
            "Use only shipType, description and hardware elements in the fitting.",
        ));
    }

    let mut racks: [Vec<Module>; 3] = Default::default();
    let mut cargo = Vec::new();
    let mut issues = Vec::new();
    for (row, hardware) in fitting
        .children()
        .filter(|node| node.has_tag_name("hardware"))
        .enumerate()
    {
        let field = format!("{input}.hardware[{row}]");
        let issue = |code, detail: String| Issue::new(code, &field, detail, false);
        if !is_leaf(hardware) || !has_only_attributes(hardware, &["type", "slot", "qty"]) {
            return Err(issue("unsupported_xml", "Use ordinary hardware with type, slot and quantity attributes. Mutation and other hardware data are outside scope.".into()));
        }
        let name = hardware.attribute("type").unwrap_or_default();
        let id = catalog.type_id(name).ok_or_else(|| issue("unknown_item", format!("'{name}' is not a canonical name in the pinned catalog. Check the name or replace a legacy alias.")))?;
        let is_cargo = hardware
            .attribute("slot")
            .is_some_and(|slot| slot.eq_ignore_ascii_case("cargo"));
        let is_ammunition = refine_data::MODULES
            .iter()
            .any(|spec| spec.charges.contains(&id));
        if is_cargo {
            if !is_ammunition {
                return Err(issue(
                    "unsupported_item",
                    format!("'{name}' is outside the supported XML ammunition cargo."),
                ));
            }
            if cargo.len() == MAX_CARGO_STACKS {
                return Err(issue(
                    "resource_limit",
                    format!("Use at most {MAX_CARGO_STACKS} cargo stacks."),
                ));
            }
            let quantity = hardware
                .attribute("qty")
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| {
                    issue(
                        "invalid_quantity",
                        "Use a nonnegative ASCII decimal cargo quantity within the u32 range."
                            .into(),
                    )
                })?;
            cargo.push(CargoStack {
                type_id: id,
                quantity,
            });
            continue;
        }
        if is_ammunition {
            issues.push(issue(
                "omitted_ammunition",
                format!(
                    "'{name}' was omitted because Pyfa imports ammunition only from cargo rows."
                ),
            ));
            continue;
        }
        let spec = refine_data::find_module(id, false).ok_or_else(|| {
            issue(
                "unsupported_item",
                format!("'{name}' is outside the supported Kestrel XML modules."),
            )
        })?;
        let rack = match spec.slot() {
            Slot::High => 0,
            Slot::Med => 1,
            Slot::Low => 2,
            _ => unreachable!("ordinary Kestrel import rack"),
        };
        let modules = &mut racks[rack];
        if modules.len() == KESTREL_RACKS[rack].1 {
            issues.push(issue(
                "rack_full",
                format!("'{name}' was omitted because its rack is already full."),
            ));
        } else if id == DAMAGE_CONTROL_I && modules.iter().any(|module| module.type_id == id) {
            issues.push(issue(
                "fitting_restriction",
                format!("'{name}' was omitted because the fit already has a Damage Control."),
            ));
        } else {
            modules.push(Module {
                type_id: id,
                charge_type_id: None,
                slot_index: Some(modules.len() as u32),
                state: Some(spec.default_state()),
                range_m: None,
                spool: None,
                mutation: None,
            });
        }
    }
    let mut fit = Fit::from_modules(KESTREL, racks.into_iter().rev().flatten().collect());
    fit.cargo = cargo;
    Ok((title, fit, issues))
}

fn parse_document<'a>(raw: &'a str, input: &str) -> Result<Document<'a>, Issue> {
    let invalid = |detail: &str| Issue::new("invalid_xml", input, detail, false);
    if !supported_declaration(raw) {
        return Err(invalid(
            "Use an EVE XML 1.0 declaration with double quotes and optional UTF-8 encoding.",
        ));
    }
    let document = Document::parse_with_options(
        raw,
        ParsingOptions {
            nodes_limit: MAX_NODES,
            ..ParsingOptions::default()
        },
    )
    .map_err(|error| {
        let code = match error {
            roxmltree::Error::NodesLimitReached => "resource_limit",
            _ => "invalid_xml",
        };
        Issue::new(code, input, error.to_string(), false)
    })?;
    for node in document.descendants() {
        if node
            .pi()
            .is_some_and(|pi| pi.target.eq_ignore_ascii_case("xml"))
        {
            return Err(invalid(
                "The XML declaration must appear only at the beginning of the document.",
            ));
        }
        if !node.is_element() {
            continue;
        }
        if node.namespaces().next().is_some() {
            return Err(invalid("Use EVE XML without custom namespace bindings."));
        }
        // Some invalid numeric references are replaced by the parser. Pyfa rejects them.
        if node.attributes().any(|attribute| {
            raw[attribute.range()]
                .split("&#")
                .skip(1)
                .any(invalid_reference)
        }) {
            return Err(invalid(
                "An XML attribute contains an invalid numeric character reference.",
            ));
        }
    }
    Ok(document)
}

fn supported_declaration(raw: &str) -> bool {
    let rest = raw
        .split(['\r', '\n'])
        .next()
        .and_then(|line| line.strip_prefix("<?xml "))
        .and_then(|line| line.split_once("?>"))
        .and_then(|(head, _)| {
            head.trim_start_matches(is_xml_space)
                .strip_prefix("version=\"1.0\"")
        });
    let Some(rest) = rest else { return false };
    if rest.trim_matches(is_xml_space).is_empty() {
        return true;
    }
    rest.starts_with(is_xml_space)
        && rest.split_once('=').is_some_and(|(name, value)| {
            name.trim_matches(is_xml_space) == "encoding"
                && value
                    .trim_matches(is_xml_space)
                    .eq_ignore_ascii_case("\"UTF-8\"")
        })
}

fn has_only_attributes(node: Node<'_, '_>, names: &[&str]) -> bool {
    node.attributes()
        .all(|attribute| attribute.namespace().is_none() && names.contains(&attribute.name()))
}

fn has_nonblank_text(node: Node<'_, '_>) -> bool {
    node.children().any(|child| {
        child.is_text()
            && child
                .text()
                .is_some_and(|text| !text.trim_matches(is_xml_space).is_empty())
    })
}

fn is_xml_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn is_leaf(node: Node<'_, '_>) -> bool {
    !node.children().any(|child| child.is_element()) && !has_nonblank_text(node)
}

fn invalid_reference(suffix: &str) -> bool {
    let Some((digits, _)) = suffix.split_once(';') else {
        return true;
    };
    let value = if let Some(hex) = digits.strip_prefix('x') {
        u32::from_str_radix(hex, 16)
    } else {
        digits.parse()
    };
    !value.ok().and_then(char::from_u32).is_some_and(is_xml_char)
}

pub(super) fn export(
    catalog: &EftCatalog,
    admitted: &[(Slot, &Module)],
    quantities: &HashMap<(TypeId, TypeId), u32>,
    title: &str,
) -> Result<String, Issue> {
    if title.chars().any(|c| !is_xml_char(c)) {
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

fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}')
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
