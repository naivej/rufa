//! Bounded import of the contents of an EFT Config file named Kestrel.cfg.

use super::{EftCatalog, Issue, append_imported_module, eft};
use crate::{CargoStack, Fit, Module, refine_data};

// Pinned Pyfa conversion keys that resolve to charges absent under their legacy names.
// The Port pilot checks the complete list against the source and game database.
const LEGACY_CHARGE_NAMES: &str = include_str!("eft_cfg_charge_aliases.txt");

pub(super) fn import<'a>(
    catalog: &EftCatalog,
    raw: &'a str,
    index: usize,
) -> Result<(&'a str, Fit, Vec<Issue>), Issue> {
    let mut lines = eft::lines(raw).enumerate();
    let issue = |line, code, detail: String| {
        Issue::new(code, format!("inputs[{index}].line[{line}]"), detail, false)
    };
    let title = lines
        .next()
        .and_then(|(_, line)| line.strip_prefix('[')?.strip_suffix(']'))
        .ok_or_else(|| {
            issue(
                1,
                "invalid_eft_cfg",
                "Start the contents of Kestrel.cfg with a [Fit name] line.".into(),
            )
        })?;
    if has_xml_declaration(title) {
        return Err(issue(
            1,
            "invalid_eft_cfg",
            "Pyfa handles a header containing an XML declaration as XML. Remove the declaration from the EFT Config title.".into(),
        ));
    }

    let mut racks: [Vec<Module>; 3] = Default::default();
    let mut cargo = Vec::new();
    let mut issues = Vec::new();
    for (offset, row) in lines {
        let line = offset + 1;
        if row.is_empty() {
            continue;
        }
        if row.starts_with('[') && row.ends_with(']') {
            return Err(issue(
                line,
                "unsupported_eft_cfg",
                "Each EFT Config input can contain one fitting. Put each fitting in a separate input.".into(),
            ));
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
            let type_id = catalog
                .type_id(name)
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
        let spec = catalog
            .type_id(name)
            .and_then(|id| refine_data::find_module(id, false))
            .ok_or_else(|| {
                issue(
                    line,
                    "unsupported_item",
                    format!("'{name}' is outside the supported EFT Config modules."),
                )
            })?;
        let charge_type_id = match charge {
            Some(charge_name) => match catalog.type_id(charge_name) {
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
        let field = format!("inputs[{index}].line[{line}]");
        // Pyfa's already-owned CFG modules can reach the fitting restriction in a full rack.
        if let Some(omission) =
            append_imported_module(&mut racks, spec, &field, name, charge_type_id, true)
        {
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

    let mut fit = Fit::from_modules(
        refine_data::KESTREL,
        racks.into_iter().rev().flatten().collect(),
    );
    fit.cargo = cargo;
    Ok((title, fit, issues))
}

fn has_xml_declaration(title: &str) -> bool {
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
