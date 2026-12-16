//! EVE XML for qualified fit revisions and fit files.

use std::{borrow::Cow, collections::HashMap, fmt::Write};

use roxmltree::{Document, Node, ParsingOptions};
use rusqlite::Connection;

use super::{EftCatalog, Issue, append_imported_module, catalog_browse::BrowseIndex, dna, eft};
use crate::{
    CargoStack, DroneStack, Fit, Module, Slot, TypeId,
    catalog::CatalogError,
    refine_cargo::MAX_CARGO_STACKS,
    refine_data::{
        self, CARACAL, KESTREL, MJOLNIR_ROCKET, ModuleSupport, RIFTER, ROCKET_LAUNCHER_I,
    },
};

pub(super) const MAX_BYTES: usize = 4096;
const MAX_NODES: u32 = MAX_BYTES as u32;
pub(super) const HOBGOBLIN_I: TypeId = 2454;
pub(super) const MAX_DRONE_STACKS: usize = 64;
pub(super) const FILE_HULLS: [TypeId; 3] = [KESTREL, RIFTER, CARACAL];
const CHARGE_CATEGORY: u32 = 8;
const DRONE_CATEGORY: u32 = 18;
const FIGHTER_CATEGORY: u32 = 87;

#[cfg_attr(test, derive(Default))]
pub(super) struct FileRules {
    pub hulls: HashMap<TypeId, FileHull>,
    hardpoints: HashMap<TypeId, usize>,
}

pub(super) struct FileHull {
    pub racks: &'static [(Slot, usize)],
    hardpoints: [usize; 2],
}

impl FileRules {
    pub(super) fn load(db: &Connection) -> Result<Self, CatalogError> {
        let mut attribute = db.prepare(
            "SELECT CAST(a.value AS INTEGER) FROM dgmtypeattribs a JOIN dgmattribs d USING(attributeID)
             WHERE a.typeID = ?1 AND d.attributeName = ?2",
        )?;
        let mut count = |hull, name: &str| {
            let value: i64 = attribute.query_row((hull, name), |row| row.get(0))?;
            usize::try_from(value).map_err(|_| {
                CatalogError::Refine(format!("Invalid {name} count {value} on hull {hull}"))
            })
        };
        let mut hulls = HashMap::with_capacity(FILE_HULLS.len() + eft::ARCHIVED_HULLS.len());
        for hull in FILE_HULLS.into_iter().chain(eft::ARCHIVED_HULLS) {
            let racks = super::fleet::racks(hull);
            for (&(rack, expected), name) in racks
                .iter()
                .zip(["hiSlots", "medSlots", "lowSlots", "rigSlots"])
            {
                let actual = count(hull, name)?;
                if actual != expected {
                    return Err(CatalogError::Refine(format!(
                        "Hull {hull} has {actual} {rack:?} slots in the pinned database, expected {expected}"
                    )));
                }
            }
            let turrets = count(hull, "turretSlotsLeft")?;
            let launchers = count(hull, "launcherSlotsLeft")?;
            hulls.insert(
                hull,
                FileHull {
                    racks,
                    hardpoints: [turrets, launchers],
                },
            );
        }
        let mut effects = db.prepare(
            "SELECT e.effectName FROM dgmtypeeffects t JOIN dgmeffects e USING(effectID)
             WHERE t.typeID = ?1 AND e.effectName IN ('turretFitted', 'launcherFitted')",
        )?;
        let mut hardpoints = HashMap::new();
        let module_ids = refine_data::MODULES
            .iter()
            .map(|support| support.id)
            .chain(eft::archived_module_type_ids());
        for id in module_ids {
            let mut rows = effects.query([id])?;
            if let Some(row) = rows.next()? {
                let effect: String = row.get(0)?;
                hardpoints.insert(id, usize::from(effect == "launcherFitted"));
            }
        }
        Ok(Self { hulls, hardpoints })
    }

    pub(super) fn hardpoint(&self, hull: TypeId, module: TypeId) -> Option<(usize, usize)> {
        let &kind = self.hardpoints.get(&module)?;
        let capacity = self.hulls.get(&hull)?.hardpoints[kind];
        Some((kind, capacity))
    }

    pub(super) fn has_free_hardpoint(&self, fit: &Fit, module: TypeId) -> bool {
        self.hardpoint(fit.ship_type_id, module)
            .is_none_or(|(kind, capacity)| {
                fit.modules
                    .iter()
                    .filter(|fitted| self.hardpoints.get(&fitted.type_id) == Some(&kind))
                    .take(capacity)
                    .count()
                    < capacity
            })
    }
}

pub(super) fn supports_drone(hull: TypeId, id: TypeId) -> bool {
    matches!(hull, RIFTER | CARACAL) && id == HOBGOBLIN_I
}

pub(super) fn supports_charge(hull: TypeId, module: &ModuleSupport, id: TypeId) -> bool {
    module.charges.contains(&id)
        || (hull == CARACAL && module.id == ROCKET_LAUNCHER_I && id == MJOLNIR_ROCKET)
}

pub(super) fn supports_ammunition(hull: TypeId, id: TypeId) -> bool {
    refine_data::MODULES
        .iter()
        .any(|module| supports_charge(hull, module, id))
}

pub(super) struct ParsedFitting {
    pub title: String,
    pub notes: String,
    pub fit: Fit,
    pub issues: Vec<Issue>,
}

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
    let xml = normalize_declaration(raw);
    if !supported_declaration(&xml) {
        return Err(invalid(
            "Use an EVE XML 1.0 declaration with double quotes and optional UTF-8 encoding.",
        ));
    }
    let document = parse_document(&xml, &input, MAX_NODES)?;
    let root = document.root_element();
    let mut fittings = fitting_nodes(root, &input)?;
    let Some(fitting) = fittings.next() else {
        return Err(invalid("Supply a fitting under the fittings element."));
    };
    if fittings.next().is_some() {
        return Err(invalid(
            "Supply exactly one fitting under the fittings element.",
        ));
    }
    let parsed = import_fitting(catalog, fitting, &input, None)?;
    Ok((parsed.title, parsed.fit, parsed.issues))
}

pub(super) fn import_file(
    catalog: &EftCatalog,
    browse: &BrowseIndex,
    raw: &str,
    field: &str,
    remaining: usize,
) -> Result<Vec<Result<ParsedFitting, Issue>>, Issue> {
    let xml = normalize_declaration(raw);
    if !xml.starts_with("<?xml ") {
        return Err(Issue::new(
            "invalid_xml",
            field,
            "Start the XML file with its declaration.",
            false,
        ));
    }
    let document = parse_document(&xml, field, 16_384)?;
    let nodes: Vec<_> = fitting_nodes(document.root_element(), field)?
        .take(remaining + 1)
        .collect();
    if nodes.len() > remaining {
        return Err(Issue::new(
            "resource_limit",
            field,
            "The files exceed the total fitting limit. Split them across calls.",
            false,
        ));
    }
    Ok(nodes
        .into_iter()
        .enumerate()
        .map(|(index, fitting)| {
            import_fitting(
                catalog,
                fitting,
                &format!("{field}.fittings[{index}]"),
                Some(browse),
            )
        })
        .collect())
}

fn normalize_declaration(raw: &str) -> Cow<'_, str> {
    let xml = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    // roxmltree expects a literal space after <?xml. XML and Pyfa also accept a tab.
    match xml.strip_prefix("<?xml\t") {
        Some(rest) => Cow::Owned(format!("<?xml {rest}")),
        None => Cow::Borrowed(xml),
    }
}

fn fitting_nodes<'a, 'input>(
    root: Node<'a, 'input>,
    field: &str,
) -> Result<impl Iterator<Item = Node<'a, 'input>>, Issue> {
    let fittings = root.children().filter(Node::is_element);
    if !root.has_tag_name("fittings")
        || !has_only_attributes(root, &["count"])
        || has_nonblank_text(root)
        || fittings.clone().any(|node| !node.has_tag_name("fitting"))
    {
        return Err(Issue::new(
            "invalid_xml",
            field,
            "Supply fitting elements under the fittings element.",
            false,
        ));
    }
    Ok(fittings)
}

fn import_fitting(
    catalog: &EftCatalog,
    fitting: Node<'_, '_>,
    input: &str,
    file_catalog: Option<&BrowseIndex>,
) -> Result<ParsedFitting, Issue> {
    let from_file = file_catalog.is_some();
    let invalid = |detail: &str| Issue::new("invalid_xml", input, detail, false);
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
    let type_id = |name| {
        catalog.type_id(if from_file {
            eft::port_type_name(name)
        } else {
            name
        })
    };
    let hull = match type_id(ship) {
        Some(hull) if hull == KESTREL || (from_file && FILE_HULLS.contains(&hull)) => hull,
        _ => {
            return Err(Issue::new(
                "unsupported_ship",
                input,
                format!(
                    "'{ship}' is outside this XML import scope. Use the canonical supported hull name."
                ),
                false,
            ));
        }
    };
    let description =
        one_leaf("description").ok_or_else(|| invalid("Supply one description element."))?;
    let notes = description.attribute("value").unwrap_or_default();
    if !from_file && !notes.is_empty() {
        return Err(Issue::new(
            "unsupported_xml",
            input,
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
    let file_hull = from_file.then(|| &catalog.xml_files.hulls[&hull]);
    let capacities = file_hull.map_or(&super::KESTREL_RACKS[..], |rules| rules.racks);
    let mut used_hardpoints = [0; 2];
    let mut cargo = Vec::new();
    let mut drones = Vec::new();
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
        let Some(id) = type_id(name) else {
            let issue = issue(
                "unknown_item",
                format!(
                    "'{name}' is not a canonical name in the pinned catalog. Check the name or replace a legacy alias."
                ),
            );
            if !from_file {
                return Err(issue);
            }
            issues.push(Issue {
                detail: format!("{} This hardware row was omitted.", issue.detail),
                ..issue
            });
            continue;
        };
        let category = if let Some(browse) = file_catalog {
            let item = browse
                .item(id)
                .expect("name came from the same pinned catalog");
            if !item.published {
                issues.push(issue(
                    "unpublished_item",
                    format!("Pyfa omits unpublished hardware '{name}' (type {id})."),
                ));
                continue;
            }
            Some(item.category_id)
        } else {
            None
        };
        if matches!(category, Some(DRONE_CATEGORY | FIGHTER_CATEGORY)) {
            // Pyfa dispatches Drone-category hardware before inspecting its slot flag.
            if !supports_drone(hull, id) {
                return Err(issue(
                    "unsupported_item",
                    format!(
                        "'{name}' resolves to type {id}, outside the supported XML bay equipment."
                    ),
                ));
            }
            if drones.len() == MAX_DRONE_STACKS {
                return Err(issue(
                    "resource_limit",
                    format!("Use at most {MAX_DRONE_STACKS} drone stacks."),
                ));
            }
            let quantity = stack_quantity(hardware).ok_or_else(|| {
                issue(
                    "invalid_quantity",
                    "Use a nonnegative ASCII decimal drone quantity within the u32 range.".into(),
                )
            })?;
            drones.push(DroneStack {
                mutation: None,
                type_id: id,
                quantity,
                active_quantity: 0,
            });
            continue;
        }
        let is_cargo = hardware
            .attribute("slot")
            .is_some_and(|slot| slot.eq_ignore_ascii_case("cargo"));
        let is_ammunition =
            category.map_or_else(|| supports_ammunition(hull, id), |id| id == CHARGE_CATEGORY);
        if is_cargo {
            if !from_file && !is_ammunition {
                return Err(issue(
                    "unsupported_item",
                    format!(
                        "'{name}' resolves to type {id}, outside the supported XML ammunition cargo."
                    ),
                ));
            }
            if cargo.len() == MAX_CARGO_STACKS {
                return Err(issue(
                    "resource_limit",
                    format!("Use at most {MAX_CARGO_STACKS} cargo stacks."),
                ));
            }
            let quantity = stack_quantity(hardware).ok_or_else(|| {
                issue(
                    "invalid_quantity",
                    "Use a nonnegative ASCII decimal cargo quantity within the u32 range.".into(),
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
        let spec = refine_data::find_module(id, false)
            .or_else(|| {
                (from_file && hull == RIFTER && id == refine_data::LARGE_SHIELD_EXTENDER_I)
                    .then_some(&refine_data::LARGE_SHIELD_EXTENDER_SUPPORT)
            })
            .ok_or_else(|| {
                issue(
                    "unsupported_item",
                    format!(
                        "'{name}' resolves to type {id}, outside the supported ordinary XML modules."
                    ),
                )
            })?;
        if let Some(omission) =
            append_imported_module(&mut racks, capacities, spec, &field, name, None, false)
        {
            issues.push(omission);
            continue;
        }
        if from_file && let Some((index, capacity)) = catalog.xml_files.hardpoint(hull, id) {
            if used_hardpoints[index] == capacity {
                racks[spec.slot() as usize].pop();
                issues.push(issue(
                    "hardpoint_limit",
                    format!("'{name}' was omitted because no matching hardpoint is free."),
                ));
            } else {
                used_hardpoints[index] += 1;
            }
        }
    }
    let mut fit = Fit::from_modules(hull, racks.into_iter().rev().flatten().collect());
    fit.cargo = cargo;
    fit.drones = drones;
    if let Some(detail) = refine_data::rifter_extender_scope_issue(&fit, false) {
        return Err(Issue::new(
            "unsupported_fit_shape",
            format!("{input}.fit.modules"),
            detail,
            false,
        ));
    }
    Ok(ParsedFitting {
        title,
        notes: import_notes(notes),
        fit,
        issues,
    })
}

fn stack_quantity(hardware: Node<'_, '_>) -> Option<u32> {
    hardware
        .attribute("qty")
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse().ok())
}

fn import_notes(value: &str) -> String {
    // Pyfa replaces <br> and <BR>, strips other tags, then unescapes literal lt and gt.
    let breaks = value.replace("<br>", "\n").replace("<BR>", "\n");
    let mut notes = String::with_capacity(breaks.len());
    let mut pending = None;
    for (offset, c) in breaks.char_indices() {
        match c {
            '<' => {
                if let Some(start) = pending.replace(offset) {
                    notes.push_str(&breaks[start..offset]);
                }
            }
            '>' if pending.is_some_and(|start| start + 1 < offset) => pending = None,
            '>' if pending.is_some() => {
                notes.push_str("<>");
                pending = None;
            }
            _ if pending.is_none() => notes.push(c),
            _ => {}
        }
    }
    if let Some(start) = pending {
        notes.push_str(&breaks[start..]);
    }
    notes.replace("&lt;", "<").replace("&gt;", ">")
}

fn parse_document<'a>(raw: &'a str, input: &str, nodes_limit: u32) -> Result<Document<'a>, Issue> {
    let invalid = |detail: &str| Issue::new("invalid_xml", input, detail, false);
    let document = Document::parse_with_options(
        raw,
        ParsingOptions {
            nodes_limit,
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

pub(super) fn invalid_reference(suffix: &str) -> bool {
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
    entry: ExportFitting<'_>,
) -> Result<String, Issue> {
    let mut xml = start_collection(1);
    append_collection_fit(&mut xml, catalog, admitted, quantities, entry)?;
    finish_collection(&mut xml, 1);
    Ok(xml)
}

pub(super) fn start_collection(count: usize) -> String {
    let mut xml = format!("<?xml version=\"1.0\" ?>\n<fittings count=\"{count}\"");
    xml.push_str(if count == 0 { "/>\n" } else { ">\n" });
    xml
}

pub(super) fn finish_collection(xml: &mut String, count: usize) {
    if count != 0 {
        xml.push_str("</fittings>\n");
    }
}

pub(super) struct ExportFitting<'a> {
    pub title: &'a str,
    pub notes: &'a str,
    pub hull: TypeId,
    pub cargo: &'a [CargoStack],
    pub drones: &'a [DroneStack],
    pub cargo_names: CargoNames<'a>,
}

pub(super) enum CargoNames<'a> {
    QualifiedEquipment,
    PinnedCatalog(&'a BrowseIndex),
    RestoreChecked(&'a BrowseIndex),
}

pub(super) fn append_collection_fit(
    xml: &mut String,
    catalog: &EftCatalog,
    admitted: &[(Slot, &Module)],
    quantities: &HashMap<(TypeId, TypeId), u32>,
    entry: ExportFitting<'_>,
) -> Result<(), Issue> {
    let ExportFitting {
        title,
        notes,
        hull,
        cargo,
        drones,
        cargo_names,
    } = entry;
    let notes = export_notes(notes);
    for (field, value) in [("fit.title", title), ("fit.notes", notes.as_str())] {
        if value.chars().any(|c| !is_xml_char(c)) {
            return Err(Issue::new(
                "unsupported_export_fit",
                field,
                "The fit text contains a character forbidden by XML 1.0.",
                false,
            ));
        }
    }

    xml.push_str("\t<fitting name=\"");
    write_attribute(xml, title);
    xml.push_str("\">\n\t\t<description value=\"");
    write_attribute(xml, &notes);
    xml.push_str("\"/>\n\t\t<shipType value=\"");
    write_attribute(xml, catalog.export_name(hull));
    xml.push_str("\"/>\n");

    let mut charges = Vec::new();
    let mut rack_counts = [0; 3];
    for (slot, module) in admitted {
        let (rack, label) = match slot {
            Slot::Low => (0, "low"),
            Slot::Med => (1, "med"),
            Slot::High => (2, "hi"),
            _ => {
                return Err(Issue::new(
                    "unsupported_export_fit",
                    "fit.modules",
                    "The module rack is outside the supported XML output.",
                    false,
                ));
            }
        };
        xml.push_str("\t\t<hardware type=\"");
        write_attribute(xml, catalog.export_name(module.type_id));
        writeln!(xml, "\" slot=\"{label} slot {}\"/>", rack_counts[rack])
            .expect("writing to String cannot fail");
        rack_counts[rack] += 1;
        if let Some(charge) = module.charge_type_id {
            let quantity = quantities.get(&(module.type_id, charge)).ok_or_else(|| {
                Issue::new(
                    "unsupported_export_fit",
                    "fit.modules",
                    format!(
                        "No charge capacity is available for type {charge} in module {}.",
                        module.type_id
                    ),
                    false,
                )
            })?;
            dna::add_quantity(&mut charges, charge, u64::from(*quantity));
        }
    }
    for stack in drones {
        write!(
            xml,
            "\t\t<hardware qty=\"{}\" slot=\"drone bay\" type=\"",
            stack.quantity
        )
        .expect("writing to String cannot fail");
        write_attribute(xml, catalog.export_name(stack.type_id));
        xml.push_str("\"/>\n");
    }
    for stack in cargo {
        dna::add_quantity(&mut charges, stack.type_id, u64::from(stack.quantity));
    }
    let mut restored_drone_stacks = drones.len();
    let mut restored_cargo_stacks = 0;
    for (id, count) in charges {
        let name = if let CargoNames::RestoreChecked(browse) = cargo_names {
            let invalid = |detail| Issue::new("unsupported_backup_fit", "fit.cargo", detail, false);
            if count > u64::from(u32::MAX) {
                return Err(invalid(format!(
                    "Consolidated cargo type {id} has quantity {count}, above the XML file import limit of {}.",
                    u32::MAX
                )));
            }
            let item = browse.item(id).filter(|item| {
                item.published && catalog.type_id(eft::port_type_name(&item.name)) == Some(id)
            }).ok_or_else(|| invalid(format!(
                "Saved cargo type {id} has no published name that resolves to the same type on XML import."
            )))?;
            if matches!(item.category_id, DRONE_CATEGORY | FIGHTER_CATEGORY) {
                if !supports_drone(hull, id) {
                    return Err(invalid(format!(
                        "Saved cargo type {id} restores to unsupported bay equipment."
                    )));
                }
                restored_drone_stacks += 1;
                if restored_drone_stacks > MAX_DRONE_STACKS {
                    return Err(invalid(format!(
                        "Saved cargo type {id} would exceed the limit of {MAX_DRONE_STACKS} restored drone stacks."
                    )));
                }
            } else {
                restored_cargo_stacks += 1;
                if restored_cargo_stacks > MAX_CARGO_STACKS {
                    return Err(invalid(format!(
                        "Consolidated cargo would exceed the limit of {MAX_CARGO_STACKS} restored cargo stacks."
                    )));
                }
            }
            &item.name
        } else if let CargoNames::PinnedCatalog(browse) = cargo_names {
            browse
                .item(id)
                .map(|item| item.name.as_ref())
                .ok_or_else(|| {
                    Issue::new(
                        "unsupported_export_fit",
                        "fit.cargo",
                        format!("Cargo type {id} has no name in the pinned catalog."),
                        false,
                    )
                })?
        } else {
            catalog.export_name(id)
        };
        write!(xml, "\t\t<hardware qty=\"{count}\" slot=\"cargo\" type=\"")
            .expect("writing to String cannot fail");
        write_attribute(xml, name);
        xml.push_str("\"/>\n");
    }
    xml.push_str("\t</fitting>\n");
    Ok(())
}

fn export_notes(value: &str) -> String {
    let end = if value.chars().nth(400).is_some() {
        value
            .char_indices()
            .nth(397)
            .map_or(value.len(), |(i, _)| i)
    } else {
        value.len()
    };
    let mut output = String::new();
    let mut in_break = false;
    for c in value[..end].chars() {
        if matches!(c, '\n' | '\r') {
            if !in_break {
                output.push_str("<br>");
            }
            in_break = true;
        } else {
            in_break = false;
            output.push(c);
        }
    }
    if end != value.len() {
        output.push_str("...");
    }
    output
}

pub(super) fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}')
}

pub(super) fn write_attribute(xml: &mut String, value: &str) {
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
