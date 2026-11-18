//! Qualified EWAR graph fit registration.
use super::Issue;
use crate::{Fit, ModuleState};

pub(super) fn applies(fit: &Fit) -> bool {
    fit.modules
        .iter()
        .any(|m| matches!(m.type_id, 527 | 12267 | 1969))
}

pub(super) fn normalize(mut fit: Fit) -> Result<Fit, Issue> {
    let invalid = || {
        Issue::new(
            "unsupported_graph_fit",
            "fit",
            "Use a Kestrel with one or two identical Stasis Webifier II, Medium Energy Neutralizer II, or range-scripted Remote Sensor Dampener II modules, active or online, without other equipment.",
            false,
        )
    };
    if fit.ship_type_id != 602
        || !(1..=2).contains(&fit.modules.len())
        || fit.mode_type_id.is_some()
        || !fit.cargo.is_empty()
        || !fit.drones.is_empty()
        || !fit.fighters.is_empty()
        || !fit.implants.is_empty()
        || !fit.boosters.is_empty()
    {
        return Err(invalid());
    }
    let type_id = fit.modules[0].type_id;
    for (index, module) in fit.modules.iter_mut().enumerate() {
        let field_issue = |field: &str, message: &str| {
            Issue::new(
                "unsupported_graph_fit",
                format!("fit.modules[{index}].{field}"),
                message,
                false,
            )
        };
        if module.type_id != type_id || !matches!(type_id, 527 | 12267 | 1969) {
            return Err(field_issue(
                "type_id",
                "Use one or two matching 527 webs, 12267 neutralizers, or 1969 range dampeners.",
            ));
        }
        if module.charge_type_id != if type_id == 1969 { Some(29015) } else { None } {
            return Err(field_issue(
                "charge_type_id",
                "A 1969 dampener requires targeting range script 29015; webs and neutralizers take no charge.",
            ));
        }
        for (invalid, field) in [
            (module.range_m.is_some(), "range_m"),
            (module.spool.is_some(), "spool"),
            (module.mutation.is_some(), "mutation"),
        ] {
            if invalid {
                return Err(field_issue(
                    field,
                    "This EWAR graph does not support this module setting.",
                ));
            }
        }
        if !matches!(
            module.state.unwrap_or(ModuleState::Active),
            ModuleState::Active | ModuleState::Online
        ) {
            return Err(field_issue(
                "state",
                "Use active or online for an EWAR graph module.",
            ));
        }
        if module.slot_index.is_some_and(|slot| slot != index as u32) {
            return Err(Issue::new(
                "unsupported_graph_fit",
                format!("fit.modules[{index}].slot_index"),
                "EWAR modules must use consecutive zero-based slots in their rack.",
                false,
            ));
        }
        module.slot_index = Some(index as u32);
        module.state = Some(module.state.unwrap_or(ModuleState::Active));
    }
    Ok(fit)
}
