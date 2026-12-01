//! Qualified EWAR graph fit registration.
use super::Issue;
use crate::{EwarGraphSeries, Fit, ModuleState};

pub(super) fn applies(fit: &Fit) -> bool {
    fit.modules
        .iter()
        .any(|module| EwarGraphSeries::for_module(module.type_id).is_some())
}

pub(super) fn normalize(mut fit: Fit) -> Result<Fit, Issue> {
    let invalid = || {
        Issue::new(
            "unsupported_graph_fit",
            "fit",
            "Use a Kestrel with one or two identical qualified EWAR modules in active or online states and no other equipment. See ewar_coverage.",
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
    let series = EwarGraphSeries::for_module(fit.modules[0].type_id);
    for (index, module) in fit.modules.iter_mut().enumerate() {
        let field_issue = |field: &str, message: &str| {
            Issue::new(
                "unsupported_graph_fit",
                format!("fit.modules[{index}].{field}"),
                message,
                false,
            )
        };
        let series = series
            .filter(|series| module.type_id == series.module_type_id())
            .ok_or_else(|| {
                field_issue(
                    "type_id",
                    "Use one or two matching qualified EWAR modules. See ewar_coverage.",
                )
            })?;
        if module.charge_type_id != series.required_charge() {
            return Err(field_issue("charge_type_id", series.charge_requirement()));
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
