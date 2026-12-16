//! Ship DNA import and validation for workspace interchange.
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

use super::{ExportFormat, Issue, profile_storage::SavedModulePositions};
use crate::{CargoStack, Fit, Module, Slot, TypeId, refine_cargo::MAX_CARGO_STACKS, refine_data};

pub(super) enum Signature<'a> {
    Standard,
    Alternate(&'a str),
}

/// Port checks standard DNA and fitting links before searching for an alternate payload.
pub(super) fn signature(line: &str) -> Option<Signature<'_>> {
    if standard_dna_suffix(line).is_some()
        || line.match_indices("<url=fitting:").any(|(start, prefix)| {
            standard_dna_suffix(&line[start + prefix.len()..])
                .and_then(|suffix| suffix.strip_prefix('>'))
                .and_then(|suffix| suffix.split_once("</url>"))
                .is_some_and(|(name, _)| !name.is_empty() && !name.contains(['<', '>']))
        })
    {
        return Some(Signature::Standard);
    }
    line.match_indices("DNA:").find_map(|(start, prefix)| {
        let data = &line[start + prefix.len()..];
        // Keep non-ASCII numerals in the token. The integer parser rejects the
        // whole value instead of importing a truncated ASCII prefix.
        let mut tail = after_alternate_digits(data)?;
        while let Some(rest) = tail.strip_prefix(':').and_then(after_alternate_digits) {
            tail = rest
                .strip_prefix('*')
                .and_then(after_alternate_digits)
                .unwrap_or(rest);
        }
        Some(Signature::Alternate(&data[..data.len() - tail.len()]))
    })
}

fn standard_dna_suffix(line: &str) -> Option<&str> {
    let mut tail = after_decimal_prefix(line)?;
    while let Some(rest) = tail.strip_prefix(':') {
        if let Some(suffix) = rest.strip_prefix(':') {
            return Some(suffix);
        }
        let quantity = after_decimal_prefix(rest)?.strip_prefix(';')?;
        tail = after_decimal_prefix(quantity)?;
    }
    None
}

fn after_decimal_prefix(text: &str) -> Option<&str> {
    after_digits(text, |c| c.is_ascii_digit())
}

fn after_alternate_digits(text: &str) -> Option<&str> {
    after_digits(text, |c| super::eft::decimal_value(c).is_some())
}

fn after_digits(text: &str, digit: fn(char) -> bool) -> Option<&str> {
    let tail = text.trim_start_matches(digit);
    (tail.len() < text.len()).then_some(tail)
}

pub(super) fn import(raw: &str) -> Result<(String, Fit), Issue> {
    let text = raw.trim();
    let invalid = |detail: &str| Issue::new("invalid_dna", "text", detail, false);
    let first = super::eft::first_content_line(text).unwrap_or_default();
    let alternate = match signature(first) {
        Some(Signature::Alternate(data)) => Some(data),
        _ => None,
    };
    if alternate.is_none() && (text.is_empty() || super::eft::lines(text).nth(1).is_some()) {
        return Err(invalid("DNA must be a nonempty single line."));
    }
    let (body, title) = if let Some(data) = alternate {
        (data, None)
    } else if let Some(rest) = text.strip_prefix("<url=fitting:") {
        let (dna, title) = rest
            .split_once('>')
            .ok_or_else(|| invalid("Malformed fitting link."))?;
        let title = title
            .strip_suffix("</url>")
            .ok_or_else(|| invalid("Malformed fitting link."))?;
        if title.is_empty() || title.contains(['<', '>']) {
            return Err(invalid(
                "A fitting link needs a nonempty title without angle brackets.",
            ));
        }
        (
            dna.strip_suffix("::")
                .ok_or_else(|| invalid("DNA must end in ::."))?,
            Some(title),
        )
    } else {
        (
            text.strip_suffix("::")
                .ok_or_else(|| invalid("DNA must end in ::."))?,
            None,
        )
    };
    let mut parts = body.split(':');
    let number = |s: &str| -> Result<u32, Issue> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid(
                "IDs and quantities must be ASCII decimal integers.",
            ));
        }
        s.parse()
            .map_err(|_| invalid("ID or quantity exceeds the supported u32 range."))
    };
    let hull = number(parts.next().unwrap_or_default())?;
    if !matches!(hull, refine_data::KESTREL | refine_data::CARACAL) {
        return Err(Issue::new(
            "unsupported_hull",
            "ship_type_id",
            format!("Ship type {hull} is outside the Kestrel and rocket Caracal DNA import scope."),
            false,
        ));
    }
    let name = if hull == refine_data::CARACAL {
        "Caracal"
    } else {
        "Kestrel"
    };
    let mut racks: [Vec<Module>; 3] = Default::default();
    let mut cargo = Vec::new();
    let mut seen = HashSet::new();
    for part in parts {
        let (id, quantity) = if alternate.is_some() {
            part.split_once('*').unwrap_or((part, "1"))
        } else {
            part.split_once(';').ok_or_else(|| {
                invalid("Each DNA item needs an ID and quantity separated by a semicolon.")
            })?
        };
        let id = number(id)?;
        let quantity = number(quantity)?;
        if let Some(spec) = super::ordinary_modules(hull).find(|spec| spec.id == id) {
            let rack = match spec.slot() {
                Slot::High => 0,
                Slot::Med => 1,
                Slot::Low => 2,
                _ => {
                    return Err(Issue::new(
                        "unsupported_rack",
                        "text",
                        "Module rack is outside the DNA import scope.",
                        false,
                    ));
                }
            };
            if quantity > 0 && rack != 0 && (quantity > 1 || !seen.insert(id)) {
                return Err(Issue::new(
                    "unsupported_quantity",
                    "text",
                    format!("Multiple modules of type {id} are outside the DNA import scope."),
                    false,
                ));
            }
            let remaining = super::fleet::racks(hull)[rack].1 - racks[rack].len();
            if quantity as usize > remaining {
                return Err(Issue::new(
                    "unsupported_rack",
                    "text",
                    format!("Module type {id} exceeds the {name} rack capacity."),
                    false,
                ));
            }
            for _ in 0..quantity {
                let slot_index = racks[rack].len() as u32;
                racks[rack].push(Module {
                    type_id: id,
                    charge_type_id: None,
                    slot_index: Some(slot_index),
                    state: Some(spec.default_state()),
                    range_m: None,
                    spool: None,
                    mutation: None,
                });
            }
        } else if super::ordinary_ammunition(hull, id) {
            if cargo.len() >= MAX_CARGO_STACKS {
                return Err(Issue::new(
                    "resource_limit",
                    "text",
                    format!("DNA supports up to {MAX_CARGO_STACKS} cargo stacks."),
                    false,
                ));
            }
            cargo.push(CargoStack {
                type_id: id,
                quantity,
            });
        } else {
            return Err(Issue::new(
                "unsupported_item",
                "text",
                format!("Item type {id} is outside the DNA import scope."),
                false,
            ));
        }
    }
    let mut fit = Fit::from_modules(hull, racks.into_iter().rev().flatten().collect());
    fit.cargo = cargo;
    Ok((
        title
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{name} - DNA Imported")),
        fit,
    ))
}

pub(super) enum ExportOrigin<'a> {
    Ordinary,
    Saved(&'a SavedModulePositions),
    /// Imported or live Rocket Launcher I rack in physical slot order.
    RocketCaracal,
}

pub(super) fn validate_export<'a>(
    fit: &'a Fit,
    quantities: &HashMap<(TypeId, TypeId), u32>,
    format: ExportFormat,
    origin: ExportOrigin<'_>,
) -> Result<Vec<(Slot, &'a Module)>, Issue> {
    let eft = matches!(format, ExportFormat::Eft);
    let dna = matches!(format, ExportFormat::Dna | ExportFormat::ChatLink);
    let esi = matches!(format, ExportFormat::Esi);
    let saved_positions = match origin {
        ExportOrigin::Saved(positions) => Some(positions),
        _ => None,
    };
    let rocket_caracal = matches!(origin, ExportOrigin::RocketCaracal);
    let allow_cargo = !dna || saved_positions.is_some() || rocket_caracal;
    let hull = fit.ship_type_id;
    let kestrel = hull == refine_data::KESTREL;
    let caracal = hull == refine_data::CARACAL
        && (saved_positions.is_some() || rocket_caracal)
        && (eft || dna || esi || matches!(format, ExportFormat::MultiBuy | ExportFormat::Xml));
    let vexor = hull == refine_data::VEXOR
        && (eft
            || (saved_positions.is_some()
                && matches!(format, ExportFormat::MultiBuy | ExportFormat::Esi)));
    let hull_name = match hull {
        refine_data::CARACAL => "Caracal",
        refine_data::DRAKE => "Drake",
        refine_data::VULTURE => "Vulture",
        refine_data::MAGNATE => "Magnate",
        refine_data::TEMPEST => "Tempest",
        refine_data::VEXOR => "Vexor",
        _ => "Kestrel",
    };
    if !(kestrel || caracal || vexor || eft && super::eft::ARCHIVED_HULLS.contains(&hull)) {
        let scope = match format {
            ExportFormat::Eft => {
                "Kestrel, Drake, Vulture, Magnate, Tempest, Vexor and imported, saved or live rocket Caracal"
            }
            ExportFormat::MultiBuy => {
                "Kestrel, imported, saved or live rocket Caracal and committed Vexor"
            }
            ExportFormat::Dna | ExportFormat::ChatLink => {
                "Kestrel and imported, saved or live rocket Caracal"
            }
            ExportFormat::Esi => "Kestrel, saved or imported rocket Caracal and committed Vexor",
            ExportFormat::Xml => "Kestrel and saved or imported rocket Caracal",
            _ => "Kestrel",
        };
        return Err(unsupported(
            "fit.ship_type_id",
            format!(
                "Ship type {} is outside the qualified {scope} scope.",
                fit.ship_type_id,
            ),
        ));
    }
    if vexor {
        if let Some((field, detail)) = refine_data::vexor_eft_scope_issue(fit) {
            return Err(unsupported(field, detail));
        }
    } else if let Some(field) = fit.unsupported_equipment(false)
        && !(allow_cargo && (kestrel || caracal) && field == "cargo")
    {
        return Err(unsupported(
            format!("fit.{field}"),
            format!("{field} is outside the ordinary {hull_name} scope."),
        ));
    }
    if caracal
        && fit
            .cargo
            .iter()
            .any(|stack| stack.type_id != refine_data::MJOLNIR_ROCKET)
    {
        return Err(unsupported(
            "fit.cargo",
            "Caracal export supports only carried Mjolnir Rocket.",
        ));
    }
    if dna
        && !caracal
        && let Some(stack) = fit.cargo.iter().find(|stack| {
            !refine_data::MODULES
                .iter()
                .any(|module| module.charges.contains(&stack.type_id))
        })
    {
        return Err(unsupported(
            "fit.cargo",
            format!(
                "Item type {} is outside the qualified ammunition scope.",
                stack.type_id
            ),
        ));
    }
    let rack_count = if eft { 4 } else { 3 };
    let racks = &super::fleet::racks(fit.ship_type_id)[..rack_count];
    let max_modules: usize = racks.iter().map(|(_, capacity)| capacity).sum();
    if fit.modules.len() > max_modules {
        return Err(unsupported(
            "fit.modules",
            format!("This hull supports at most {max_modules} modules in the admitted racks."),
        ));
    }
    let mut admitted = Vec::with_capacity(fit.modules.len());
    let mut previous = None;
    for (module_index, module) in fit.modules.iter().enumerate() {
        let field = format!("fit.modules[{module_index}]");
        let support = if kestrel {
            refine_data::find_module(module.type_id, false)
        } else {
            super::eft::archived_module_support(hull, module.type_id)
        };
        let slot = if caracal {
            if !refine_data::supports_local_rocket_module(
                module,
                refine_data::CARACAL_HIGH_SLOTS,
                true,
            ) {
                return Err(unsupported(
                    &field,
                    "Caracal export supports ordinary Rocket Launcher I with optional Mjolnir Rocket.",
                ));
            }
            Slot::High
        } else if eft && super::eft::supports_rig(hull, module.type_id) {
            Slot::Rig
        } else {
            support
                .map(refine_data::ModuleSupport::slot)
                .ok_or_else(|| {
                    unsupported(
                        format!("{field}.type_id"),
                        format!(
                            "Module type {} is outside this hull's qualified equipment.",
                            module.type_id
                        ),
                    )
                })?
        };
        let Some(index) = module.slot_index else {
            return Err(unsupported(
                format!("{field}.slot_index"),
                "An occupied module must have a rack position.",
            ));
        };
        let rank = super::ordinary_rack_order(slot);
        let capacity = racks[slot as usize].1;
        let position = (rank, index);
        if index as usize >= capacity
            || (saved_positions.is_none() && previous.is_some_and(|last| last >= position))
        {
            return Err(unsupported(
                format!("{field}.slot_index"),
                format!(
                    "Rack position {index} is out of bounds, duplicated or out of low-to-high order."
                ),
            ));
        }
        for (name, present) in [
            ("mutation", module.mutation.is_some()),
            ("range_m", module.range_m.is_some()),
            ("spool", module.spool.is_some()),
        ] {
            if present {
                return Err(unsupported(
                    format!("{field}.{name}"),
                    format!("Module {name} is outside the ordinary {hull_name} scope."),
                ));
            }
        }
        previous = Some(position);
        if let Some(charge) = module.charge_type_id
            && !(if kestrel || caracal || (vexor && !eft) {
                quantities.contains_key(&(module.type_id, charge))
            } else {
                support.is_some_and(|spec| spec.charges.contains(&charge))
            })
        {
            return Err(unsupported(
                format!("{field}.charge_type_id"),
                format!(
                    "Charge type {charge} on module type {} is outside the ordinary {hull_name} scope.",
                    module.type_id
                ),
            ));
        }
        admitted.push((slot, module));
    }
    if let Some(saved_positions) = saved_positions {
        // Pyfa DNA and ESI visit saved items in physical order.
        let position = |(slot, module): &(Slot, &Module)| {
            let index = module.slot_index.expect("admitted module position");
            if dna || esi {
                saved_positions.export_order(*slot, index)
            } else {
                (0, super::ordinary_rack_order(*slot), index)
            }
        };
        admitted.sort_unstable_by_key(position);
        if admitted
            .windows(2)
            .any(|pair| position(&pair[0]) == position(&pair[1]))
        {
            return Err(unsupported(
                "fit.modules",
                "Two modules occupy the same rack position.",
            ));
        }
    }
    Ok(admitted)
}

pub(super) fn export<'a>(
    fit: &Fit,
    fitted_modules: impl IntoIterator<Item = &'a Module>,
    quantities: &HashMap<(TypeId, TypeId), u32>,
) -> Result<String, Issue> {
    let mut modules = Vec::new();
    let mut charges = Vec::new();
    for module in fitted_modules {
        add_quantity(&mut modules, module.type_id, 1);
        if let Some(charge) = module.charge_type_id {
            let count = quantities.get(&(module.type_id, charge)).ok_or_else(|| {
                unsupported(
                    "fit.modules.charge_type_id",
                    "Unqualified magazine capacity.",
                )
            })?;
            add_quantity(&mut charges, charge, u64::from(*count));
        }
    }
    // Both callers admit ammunition only as cargo. Pyfa merges it with loaded
    // charges but emits one entry per local drone stack, including duplicates.
    for stack in &fit.cargo {
        add_quantity(&mut charges, stack.type_id, u64::from(stack.quantity));
    }
    let drones = fit
        .drones
        .iter()
        .map(|stack| (stack.type_id, u64::from(stack.quantity)));
    let mut text = fit.ship_type_id.to_string();
    for (id, count) in modules.into_iter().chain(drones).chain(charges) {
        write!(&mut text, ":{id};{count}").expect("writing to String cannot fail");
    }
    text.push_str("::");
    Ok(text)
}

fn unsupported(field: impl Into<String>, detail: impl Into<String>) -> Issue {
    Issue::new("unsupported_export_fit", field, detail, false)
}

pub(super) fn add_quantity(items: &mut Vec<(TypeId, u64)>, id: TypeId, quantity: u64) {
    if let Some((_, count)) = items.iter_mut().find(|(key, _)| *key == id) {
        *count += quantity;
    } else {
        items.push((id, quantity));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_caracal_dna_keeps_loose_rockets_and_adds_only_new_magazines() {
        let (_, mut fit) = import("621:10629;4:2512;1946::").unwrap();
        let capacities = HashMap::from([(
            (refine_data::ROCKET_LAUNCHER_I, refine_data::MJOLNIR_ROCKET),
            37,
        )]);
        let emit = |fit: &Fit| {
            let admitted = validate_export(
                fit,
                &capacities,
                ExportFormat::Dna,
                ExportOrigin::RocketCaracal,
            )
            .unwrap();
            export(
                fit,
                admitted.into_iter().map(|(_, module)| module),
                &capacities,
            )
            .unwrap()
        };
        assert_eq!(emit(&fit), "621:10629;4:2512;1946::");
        fit.modules[1].charge_type_id = Some(refine_data::MJOLNIR_ROCKET);
        assert_eq!(emit(&fit), "621:10629;4:2512;1983::");
        assert!(
            validate_export(&fit, &capacities, ExportFormat::Dna, ExportOrigin::Ordinary).is_err()
        );
        fit.cargo[0].type_id = 266;
        assert_eq!(
            validate_export(
                &fit,
                &capacities,
                ExportFormat::Dna,
                ExportOrigin::RocketCaracal
            )
            .unwrap_err()
            .field,
            "fit.cargo"
        );
    }
}
