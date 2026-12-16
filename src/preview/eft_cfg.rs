//! Bounded EFT Config import for Kestrel and Helios.

use std::collections::HashMap;

use super::{EftCatalog, Issue, append_imported_module, catalog_browse::BrowseIndex, eft};
use crate::{
    CargoStack, DroneStack, Fit, Module, ModuleState, TypeId, refine_data, refine_drones,
    refine_scenario::WARP_CORE_STABILIZER,
};

// Pinned Pyfa conversion keys that resolve to charges absent under their legacy names.
// The Port pilot checks the complete list against the source and game database.
const LEGACY_CHARGE_NAMES: &str = include_str!("eft_cfg_charge_aliases.txt");

pub(super) fn import<'a>(
    catalog: &EftCatalog,
    browse_index: &BrowseIndex,
    raw: &'a str,
    index: usize,
    hull: TypeId,
) -> Result<(&'a str, Fit, Vec<Issue>), Issue> {
    let lines = eft::lines(raw).enumerate().skip_while(|(_, line)| {
        hull == refine_drones::HELIOS && line.trim_matches(eft::is_pyfa_whitespace).is_empty()
    });
    let parsed = import_section(
        catalog,
        browse_index,
        lines,
        &format!("inputs[{index}]"),
        hull,
        false,
    )?;
    Ok((parsed.title, parsed.fit, parsed.issues))
}

pub(super) fn supports_hull(hull: TypeId) -> bool {
    matches!(hull, refine_data::KESTREL | refine_drones::HELIOS)
}

pub(super) struct ParsedConfig<'a> {
    pub title: &'a str,
    pub fit: Fit,
    pub notes: Option<String>,
    pub issues: Vec<Issue>,
}

pub(super) fn import_file<'a>(
    catalog: &EftCatalog,
    browse_index: &BrowseIndex,
    raw: &'a str,
    field: &str,
    remaining: usize,
    hull: TypeId,
) -> Result<Vec<Result<ParsedConfig<'a>, Issue>>, Issue> {
    let lines: Vec<_> = eft::lines(raw).collect();
    let mut first_occurrence = HashMap::new();
    let mut starts = Vec::new();
    for (index, &line) in lines.iter().enumerate() {
        if line.starts_with('[') && line.ends_with(']') {
            // Pyfa's lines.index(header) returns the location of the first identical header.
            starts.push(*first_occurrence.entry(line).or_insert(index));
            if starts.len() > remaining {
                return Err(Issue::new(
                    "resource_limit",
                    field,
                    "The files exceed the total fitting limit. Split them across calls.",
                    false,
                ));
            }
        }
    }
    if starts.is_empty() {
        return Err(Issue::new(
            "invalid_eft_cfg",
            field,
            "Supply at least one exact [Fit name] line.",
            false,
        ));
    }
    starts.push(lines.len());
    Ok(starts
        .windows(2)
        .enumerate()
        .map(|(input, bounds)| {
            let field = format!("{field}.fittings[{input}]");
            let section = lines
                .get(bounds[0]..bounds[1])
                .filter(|slice| !slice.is_empty())
                .ok_or_else(|| {
                    Issue::new(
                        "empty_eft_cfg_section",
                        &field,
                        "A repeated header left this section empty in Pyfa's Config slicing.",
                        false,
                    )
                })?;
            if section.len() > super::MAX_EFT_LINES
                || section.iter().map(|row| row.len() + 1).sum::<usize>() > super::MAX_EFT_BYTES
            {
                return Err(Issue::new(
                    "resource_limit",
                    &field,
                    format!(
                        "Use at most {} UTF-8 bytes and {} lines per EFT Config section.",
                        super::MAX_EFT_BYTES,
                        super::MAX_EFT_LINES
                    ),
                    false,
                ));
            }
            import_section(
                catalog,
                browse_index,
                section.iter().copied().enumerate(),
                &field,
                hull,
                true,
            )
        })
        .collect())
}

fn import_section<'a>(
    catalog: &EftCatalog,
    browse_index: &BrowseIndex,
    mut lines: impl Iterator<Item = (usize, &'a str)>,
    field: &str,
    hull: TypeId,
    from_file: bool,
) -> Result<ParsedConfig<'a>, Issue> {
    if !supports_hull(hull) {
        return Err(Issue::new(
            "unsupported_ship",
            field,
            "EFT Config supports Kestrel and Helios.",
            false,
        ));
    }
    let helios = hull == refine_drones::HELIOS;
    let issue = |line, code, detail: String| {
        Issue::new(code, format!("{field}.line[{line}]"), detail, false)
    };
    let (offset, header) = lines.next().unwrap_or_default();
    let title = header
        .strip_prefix('[')
        .and_then(|line| line.strip_suffix(']'))
        .ok_or_else(|| {
            issue(
                offset + 1,
                "invalid_eft_cfg",
                "Start with a [Fit name] line.".into(),
            )
        })?;
    if !from_file && has_xml_declaration(title) {
        return Err(issue(
            offset + 1,
            "invalid_eft_cfg",
            "Pyfa handles a header containing an XML declaration as XML. Remove the declaration from the EFT Config title.".into(),
        ));
    }

    let mut racks: [Vec<Module>; 3] = Default::default();
    let mut cargo = Vec::new();
    let mut drones = Vec::new();
    let mut issues = Vec::new();
    let mut notes = None;
    let type_id = |name| {
        catalog.type_id(if from_file || helios {
            eft::port_type_name(name)
        } else {
            name
        })
    };
    for (offset, row) in lines {
        let line = offset + 1;
        if row.is_empty() {
            continue;
        }
        if row.starts_with('[') && row.ends_with(']') {
            if from_file {
                return Err(issue(line, "nested_eft_cfg_header", "A repeated header placed another header inside this section. Pyfa skips the fitting.".into()));
            }
            return Err(issue(
                line,
                "unsupported_eft_cfg",
                "Each EFT Config input can contain one fitting. Put each fitting in a separate input.".into(),
            ));
        }
        if from_file
            && let Some(description) = row
                .strip_prefix("Description=")
                .filter(|text| !text.is_empty())
        {
            notes = Some(description.replace('|', "\n"));
            continue;
        }
        if helios {
            let line_issue = |code, detail| issue(line, code, detail);
            if let Some((data, active)) = row
                .strip_prefix("Drones_Active=")
                .map(|data| (data, true))
                .or_else(|| {
                    row.strip_prefix("Drones_Inactive=")
                        .map(|data| (data, false))
                })
                .filter(|(data, _)| !data.is_empty())
            {
                let (name, quantity) = drone_entry(data)
                    .map_err(|detail| line_issue("invalid_quantity", detail.into()))?;
                match type_id(name) {
                    Some(refine_drones::HOBGOBLIN_I) if quantity == 1 && drones.is_empty() => {
                        drones.push(DroneStack {
                            mutation: None,
                            type_id: refine_drones::HOBGOBLIN_I,
                            quantity,
                            active_quantity: u32::from(active),
                        });
                    }
                    Some(id)
                        if browse_index
                            .item(id)
                            .is_some_and(|item| matches!(item.category_id, 18 | 87)) =>
                    {
                        return Err(line_issue(
                            "unsupported_item",
                            "The Helios workflow supports a single Hobgoblin I.".into(),
                        ));
                    }
                    Some(_) => issues.push(line_issue(
                        "omitted_drone",
                        format!("Pyfa skips '{name}' because it is neither a drone nor a fighter."),
                    )),
                    None => {
                        return Err(line_issue(
                            "unknown_drone",
                            format!(
                                "Pyfa skips this fitting because it cannot resolve drone '{name}'."
                            ),
                        ));
                    }
                }
                continue;
            }
            if row.contains('=') {
                return Err(line_issue("unsupported_eft_cfg", "Helios EFT Config supports a stabilizer and drone rows, plus descriptions in files.".into()));
            }
            let (name, charge) = row
                .match_indices(',')
                .rev()
                .find_map(|(index, _)| {
                    let (name, suffix) = row.split_at(index);
                    let charge = &suffix[1..];
                    (!name.is_empty() && !charge.is_empty()).then_some((name, Some(charge)))
                })
                .unwrap_or((row, None));
            match type_id(name) {
                Some(WARP_CORE_STABILIZER) if racks[2].is_empty() => {
                    if let Some(charge) = charge {
                        if type_id(charge)
                            .and_then(|id| browse_index.item(id))
                            .is_some_and(|item| item.category_id == 8)
                        {
                            return Err(line_issue(
                                "unsupported_charge",
                                format!(
                                    "Pyfa loads '{charge}', which is outside the qualified Helios scope."
                                ),
                            ));
                        }
                        issues.push(line_issue(
                            "omitted_charge",
                            format!(
                                "Pyfa skips '{charge}' because it does not resolve to a charge."
                            ),
                        ));
                    }
                    racks[2].push(Module {
                        type_id: WARP_CORE_STABILIZER,
                        charge_type_id: None,
                        slot_index: Some(0),
                        state: Some(ModuleState::Online),
                        range_m: None,
                        spool: None,
                        mutation: None,
                    });
                }
                Some(WARP_CORE_STABILIZER) => issues.push(line_issue(
                    "fitting_restriction",
                    format!(
                        "'{name}' was omitted because the fit already has a Warp Core Stabilizer."
                    ),
                )),
                Some(_) => {
                    return Err(line_issue(
                        "unsupported_item",
                        format!("'{name}' is outside the supported Helios EFT Config modules."),
                    ));
                }
                None => {
                    return Err(line_issue(
                        "unknown_module",
                        format!(
                            "Pyfa skips this fitting because it cannot resolve module '{name}'."
                        ),
                    ));
                }
            }
            continue;
        }
        if let Some(rest) = row.strip_prefix("Cargohold=") {
            let (name, quantity) = match rest.split_once(',') {
                Some((name, digits)) => {
                    let quantity = digits
                        .parse::<u32>()
                        .ok()
                        .filter(|_| digits.bytes().all(|digit| digit.is_ascii_digit()))
                        .ok_or_else(|| {
                            issue(
                                line,
                                "invalid_quantity",
                                "Use an ASCII decimal cargo quantity that fits in a u32.".into(),
                            )
                        })?;
                    (name, quantity)
                }
                None => (rest, 1),
            };
            let type_id = type_id(name)
                .filter(|id| refine_data::MODULES.iter().any(|m| m.charges.contains(id)))
                .ok_or_else(|| {
                    issue(
                        line,
                        "unsupported_item",
                        format!("'{name}' is outside the supported EFT Config ammunition cargo."),
                    )
                })?;
            cargo.push(CargoStack { type_id, quantity });
            continue;
        }
        if row.contains('=') {
            return Err(issue(
                line,
                "unsupported_eft_cfg",
                "EFT Config assignments are limited to Cargohold. Remove notes and special equipment.".into(),
            ));
        }
        let (name, charge) = match row.split_once(',') {
            Some((name, charge)) if !charge.is_empty() && !charge.contains(',') => {
                (name, Some(charge))
            }
            Some(_) => {
                return Err(issue(
                    line,
                    "invalid_eft_cfg",
                    "Use a module name or Module,Charge on a fitting line.".into(),
                ));
            }
            None => (row, None),
        };
        let spec = type_id(name)
            .and_then(|id| refine_data::find_module(id, false))
            .ok_or_else(|| {
                issue(
                    line,
                    "unsupported_item",
                    format!("'{name}' is outside the supported EFT Config modules."),
                )
            })?;
        let charge_type_id = match charge {
            Some(charge_name) => match type_id(charge_name) {
                Some(id) if spec.charges.contains(&id) => Some(id),
                Some(_) => {
                    return Err(issue(
                        line,
                        "unsupported_charge",
                        format!("'{charge_name}' is outside the supported charges for '{name}'."),
                    ));
                }
                None if LEGACY_CHARGE_NAMES.lines().any(|name| name == charge_name) => {
                    return Err(issue(
                        line,
                        "unsupported_charge",
                        format!(
                            "'{charge_name}' is a legacy charge name. Use a supported canonical charge name."
                        ),
                    ));
                }
                None => {
                    issues.push(issue(
                        line,
                        "unknown_charge",
                        format!("The pinned catalog has no charge named '{charge_name}'. The charge was omitted."),
                    ));
                    None
                }
            },
            None => None,
        };
        let field = format!("{field}.line[{line}]");
        // Pyfa's already-owned CFG modules can reach the fitting restriction in a full rack.
        if let Some(omission) = append_imported_module(
            &mut racks,
            &super::KESTREL_RACKS,
            spec,
            &field,
            name,
            charge_type_id,
            true,
        ) {
            if omission.code == "rack_full" {
                return Err(Issue {
                    detail: format!(
                        "The rack is full before '{name}'. Remove excess modules from that rack and retry."
                    ),
                    ..omission
                });
            }
            issues.push(omission);
        }
    }

    let mut fit = Fit::from_modules(hull, racks.into_iter().rev().flatten().collect());
    fit.cargo = cargo;
    fit.drones = drones;
    Ok(ParsedConfig {
        title,
        fit,
        notes,
        issues,
    })
}

fn drone_entry(data: &str) -> Result<(&str, u32), &'static str> {
    // Pyfa's greedy name ends at the last comma followed by ASCII digits. The
    // regex only consumes the leading digits and allows trailing text.
    for (index, _) in data.match_indices(',').rev() {
        let (name, suffix) = data.split_at(index);
        let amount = &suffix[1..];
        let length = amount.bytes().take_while(u8::is_ascii_digit).count();
        if !name.is_empty() && length > 0 {
            let amount = amount[..length]
                .parse()
                .map_err(|_| "Use a drone quantity that fits in a u32.")?;
            return Ok((name, amount));
        }
    }
    Ok((data, 1))
}

pub(super) fn has_xml_declaration(title: &str) -> bool {
    // Port.importAuto searches the entire header for RE_XML_START before checking for CFG.
    title.split("<?xml").skip(1).any(|tail| {
        let version = tail.trim_start_matches(eft::is_pyfa_whitespace);
        if version.len() == tail.len() {
            return false;
        }
        let Some(rest) = version.strip_prefix("version=\"1") else {
            return false;
        };
        let mut chars = rest.chars();
        let _ = chars.next(); // The dot in Pyfa's version regex matches any character.
        chars
            .as_str()
            .strip_prefix("0\"")
            .and_then(|head| head.split_once("?>"))
            .is_some_and(|(attrs, _)| !attrs.contains(['<', '>']))
    })
}
