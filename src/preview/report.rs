use std::fmt::Write;

use serde_json::{Value, json};

use super::{EftCatalog, Issue, PilotPreset, Revision, RevisionSource};
use crate::{
    CapacitorOutcome, Fit, ModuleState, Slot, refine_data, refine_report::FitReport,
    refine_tank::Resonance,
};

pub(super) fn validate(
    revision: &Revision,
    pilot: Option<PilotPreset>,
) -> Result<PilotPreset, Issue> {
    let pilot = pilot.ok_or_else(|| {
        Issue::new(
            "missing_export_pilot",
            "pilot",
            "Supply all_0 or all_5, or captured on an ordinary saved Kestrel.",
            false,
        )
    })?;
    if pilot == PilotPreset::Captured && !matches!(revision.source, RevisionSource::Saved(_)) {
        return Err(Issue::new(
            "unsupported_export_pilot",
            "pilot",
            "Use all_0 or all_5, or select an ordinary saved Kestrel to use its captured pilot.",
            false,
        ));
    }
    let supported_origin = match &revision.source {
        RevisionSource::Eft(_)
        | RevisionSource::EftCfg(_)
        | RevisionSource::EftCfgFile { .. }
        | RevisionSource::Dna(_)
        | RevisionSource::Xml(_)
        | RevisionSource::XmlFile { .. }
        | RevisionSource::Esi(_)
        | RevisionSource::Created => true,
        RevisionSource::Saved(source) => source.provenance.combat_profiles.is_none(),
        RevisionSource::Typed => has_mwd(&revision.fit),
        _ => false,
    };
    if !supported_origin {
        return Err(Issue::new(
            "unsupported_export_origin",
            "revision",
            "Use a qualified created, imported or saved Kestrel, or the typed Microwarpdrive example. Saved reports use an ordinary capture without combat profiles.",
            false,
        ));
    }
    validate_fit(&revision.fit)?;
    Ok(pilot)
}

pub(super) fn render(
    catalog: &EftCatalog,
    revision: &Revision,
    pilot: PilotPreset,
    calculated: &FitReport,
) -> Result<String, Issue> {
    if let Some(body) = &calculated.efs {
        let name = match (pilot, &revision.source) {
            (PilotPreset::All0, _) => "All 0",
            (PilotPreset::All5, _) => "All 5",
            (PilotPreset::Captured, RevisionSource::Saved(source)) => &source.provenance.pilot_name,
            _ => unreachable!("captured EFS requires a validated saved origin"),
        };
        return efs(body.clone(), &revision.fit, &revision.title, name, catalog);
    }
    Ok(stats(calculated, &revision.title))
}

pub(super) fn has_mwd(fit: &Fit) -> bool {
    fit.ship_type_id == refine_data::KESTREL
        && fit
            .modules
            .iter()
            .any(|module| module.type_id == refine_data::REPORT_MWD)
}

pub(super) fn normalize_mwd(mut fit: Fit) -> Result<Fit, Issue> {
    validate_fit(&fit)?;
    let mut positions = [0; 3];
    for module in &mut fit.modules {
        let support = module_support(module.type_id).expect("validated report module");
        let rack = support.slot() as usize;
        module.slot_index = Some(positions[rack]);
        module.state = Some(module.state.unwrap_or_else(|| support.default_state()));
        positions[rack] += 1;
    }
    Ok(fit)
}

fn module_support(type_id: crate::TypeId) -> Option<&'static refine_data::ModuleSupport> {
    if type_id == refine_data::REPORT_MWD {
        Some(&refine_data::REPORT_MWD_SUPPORT)
    } else {
        refine_data::find_module(type_id, false)
    }
}

fn validate_fit(fit: &Fit) -> Result<(), Issue> {
    let invalid = || {
        Issue::new(
            "unsupported_export_fit",
            "fit",
            "Use a bare Kestrel, a Kestrel with one active Light Missile Launcher I in high slot 0, or the Kestrel from describe_environment.capacitor.example_eft. Load every launcher with Scourge Light Missile or unload every launcher. The afterburner and booster can be active or online. A typed fit can replace the afterburner with an active 5MN Microwarpdrive I. Cargo is outside the qualified report scope.",
            false,
        )
    };
    if fit.ship_type_id != refine_data::KESTREL || fit.unsupported_equipment(false).is_some() {
        return Err(invalid());
    }
    if fit.modules.is_empty() {
        return Ok(());
    }
    let propulsion = if has_mwd(fit) {
        refine_data::REPORT_MWD
    } else {
        439
    };
    let medium = [propulsion, 399, 1195, 377];
    let expected = if fit.modules.len() == 1 {
        [
            (Slot::High, &[499][..]),
            (Slot::Med, &[][..]),
            (Slot::Low, &[][..]),
        ]
    } else {
        [
            (Slot::High, &[499, 499, 499, 499][..]),
            (Slot::Med, &medium),
            (Slot::Low, &[12274, 2046][..]),
        ]
    };
    let loaded = fit
        .modules
        .iter()
        .find(|module| module.type_id == 499)
        .is_some_and(|module| module.charge_type_id.is_some());
    let mut seen = 0;
    for (rack, types) in expected {
        let mut modules = fit.modules.iter().filter_map(|module| {
            let spec = module_support(module.type_id)?;
            (spec.slot() == rack).then_some((module, spec.default_state()))
        });
        for (position, &expected_type) in types.iter().enumerate() {
            let Some((module, default_state)) = modules.next() else {
                return Err(invalid());
            };
            let state = module.state.unwrap_or(default_state);
            if module.type_id != expected_type
                || module
                    .slot_index
                    .is_some_and(|value| value as usize != position)
                || module.charge_type_id != (loaded && expected_type == 499).then_some(210)
                || module.range_m.is_some()
                || module.spool.is_some()
                || module.mutation.is_some()
                || (state != default_state
                    && !(matches!(expected_type, 439 | 399) && state == ModuleState::Online))
            {
                return Err(invalid());
            }
            seen += 1;
        }
        if modules.next().is_some() {
            return Err(invalid());
        }
    }
    if seen != fit.modules.len() {
        return Err(invalid());
    }
    Ok(())
}

fn stats(report: &FitReport, title: &str) -> String {
    let amount = |value| format_amount(value, false);
    let ehp = |value| format_amount(value, true);
    let mut text = format!("{title} (Kestrel)\n\n");
    if report.dps != 0.0 || report.volley != 0.0 {
        let dps = amount(report.dps);
        writeln!(
            text,
            "DPS: {dps} (Weapon: {dps}, Drone: 0, Volley: {})\n",
            amount(report.volley)
        )
        .unwrap();
    }
    let layers = [
        (
            "Shield",
            report.tank.hp.shield,
            report.tank.ehp.shield,
            &report.tank.resonance.shield,
        ),
        (
            "Armor",
            report.tank.hp.armor,
            report.tank.ehp.armor,
            &report.tank.resonance.armor,
        ),
        (
            "Hull",
            report.tank.hp.hull,
            report.tank.ehp.hull,
            &report.tank.resonance.hull,
        ),
    ];
    let channels = |resonance: &Resonance| {
        [
            resonance.em,
            resonance.thermal,
            resonance.kinetic,
            resonance.explosive,
        ]
    };
    let mut total = 0.0;
    let mut by_damage = [0.0; 4];
    for (_, hp, effective, resonance) in &layers {
        total += effective.unwrap_or(*hp);
        for (total, ratio) in by_damage.iter_mut().zip(channels(resonance)) {
            *total += if ratio == 0.0 { *hp } else { hp / ratio };
        }
    }
    let [em, th, kin, exp] = by_damage.map(ehp);
    writeln!(
        text,
        "EHP: {} (Em: {em}, Th: {th}, Kin: {kin}, Exp: {exp})",
        ehp(total)
    )
    .unwrap();
    for (name, hp, effective, resonance) in layers {
        let [em, th, kin, exp] = channels(resonance).map(|ratio| (1.0 - ratio) * 100.0);
        writeln!(
            text,
            "{name}: {} (Em: {em:.0}%, Th: {th:.0}%, Kin: {kin:.0}%, Exp: {exp:.0}%)",
            ehp(effective.unwrap_or(hp))
        )
        .unwrap();
    }
    if report.shield_repair != 0.0 {
        write!(
            text,
            "\nSelf shield repair: {} EHP/s",
            ehp(report.shield_repair)
        )
        .unwrap();
        if report.shield_repair != report.sustained_shield_repair {
            write!(
                text,
                " (Sustained: {} EHP/s)",
                ehp(report.sustained_shield_repair)
            )
            .unwrap();
        }
        text.push('\n');
    }
    writeln!(
        text,
        "\nSpeed: {} m/s\nSignature: {} m",
        amount(report.speed),
        ehp(report.signature)
    )
    .unwrap();
    let cap_state = match report.capacitor.as_ref().expect("requested Stats report") {
        CapacitorOutcome::Stable {
            equilibrium_fraction,
        } => format!("Stable at {:.0}%", 100.0 * equilibrium_fraction),
        CapacitorOutcome::Depletes { duration_s } => {
            let seconds = duration_s.trunc() as u64;
            if *duration_s <= 60.0 {
                format!("Lasts {seconds}s")
            } else {
                format!("Lasts {}m{}s", seconds / 60, seconds % 60)
            }
        }
    };
    writeln!(text, "Capacitor: {} GJ ({cap_state})\nTargeting range: {} km\nScan resolution: {:.0} mm\nSensor strength: {}",
        ehp(report.capacity), amount(report.targeting_range / 1000.0), report.scan_resolution,
        amount(report.sensor_strength)).unwrap();
    text
}

fn format_amount(value: f64, suffixes: bool) -> String {
    let mut value = value;
    let mut suffix = "";
    if suffixes {
        for (size, unit) in [(1e9, "G"), (1e6, "M"), (1e3, "k")] {
            if value.abs() >= size || (unit != "k" && value.abs() >= size - size / 2000.0) {
                value /= size;
                suffix = unit;
                break;
            }
        }
    }
    let precision = if value == 0.0 || value.fract() == 0.0 {
        0
    } else {
        (2 - value.abs().log10().floor() as i32).max(0) as usize
    };
    let number = format!("{value:.precision$}");
    let number = match number.split_once('.') {
        Some((whole, fractional)) if fractional.trim_end_matches('0').is_empty() => whole,
        Some(_) => number.trim_end_matches('0'),
        None => number.as_str(),
    };
    format!("{number}{suffix}")
}

fn efs(
    mut body: Value,
    fit: &Fit,
    title: &str,
    pilot_name: &str,
    catalog: &EftCatalog,
) -> Result<String, Issue> {
    let mut ids = Vec::new();
    let mut names = Vec::new();
    for ((rack, capacity), label) in
        super::KESTREL_RACKS
            .iter()
            .zip(["High Slots:", "Med Slots:", "Low Slots:", "Rig Slots:"])
    {
        if !names.is_empty() {
            names.push(String::new());
        }
        names.push(label.to_owned());
        let mut fitted = 0;
        for module in fit.modules.iter().filter(|module| {
            module_support(module.type_id).is_some_and(|spec| spec.slot() == *rack)
        }) {
            let mut name = if module.type_id == refine_data::REPORT_MWD {
                "5MN Microwarpdrive I"
            } else {
                catalog.export_name(module.type_id)
            }
            .to_owned();
            if let Some(charge) = module.charge_type_id {
                write!(name, ":  {}", catalog.export_name(charge)).unwrap();
                ids.push(json!([module.type_id, charge]));
            } else {
                ids.push(json!(module.type_id));
            }
            names.push(name);
            fitted += 1;
        }
        names.extend(std::iter::repeat_n(
            "Empty Slot".to_owned(),
            *capacity - fitted,
        ));
    }
    if pilot_name != "All 5" {
        names.extend([
            String::new(),
            "Character:".to_owned(),
            pilot_name.to_owned(),
        ]);
    }
    body["name"] = json!(format!("Kestrel: {title}"));
    body["modTypeIDs"] = json!(ids);
    body["moduleNames"] = json!(names);
    body["cargoItemIDs"] = json!([]);
    body["pyfaVersion"] = json!(crate::PYFA_BUILD.pyfa_release);
    body["efsExportVersion"] = json!(0.06);
    serde_json::to_string(&body)
        .map_err(|error| Issue::new("report_encoding", "fit", error.to_string(), false))
}
