//! Powergrid diagnostics and audited offline-to-online fitting limits.

use crate::{
    Evaluation, Fit, ModuleState, Resource,
    refine_data::{
        HOWITZER_ARTILLERY_II, LARGE_ARMOR_REPAIRER_II, LARGE_SHIELD_EXTENDER_I,
        is_rifter_shield_extender, supports_rifter_extender_fit, supports_tempest_artillery_fit,
    },
    refine_resources::is_over_capacity,
};

use super::model::{Change, FittingLimit, Issue};

pub(super) fn increases_use(fit: &Fit, change: &Change) -> bool {
    // Each audited module adds powergrid use at a fixed output.
    let Change::Slot {
        before: Some(before),
        after: Some(after),
        ..
    } = change
    else {
        return false;
    };
    if before.state != ModuleState::Offline || before.type_id != after.type_id {
        return false;
    }
    (after.state == ModuleState::Online
        && is_rifter_shield_extender(after.type_id)
        && supports_rifter_extender_fit(fit))
        || (matches!(after.state, ModuleState::Online | ModuleState::Active)
            && matches!(
                after.type_id,
                LARGE_ARMOR_REPAIRER_II | HOWITZER_ARTILLERY_II
            )
            && supports_tempest_artillery_fit(fit))
}

pub(super) fn needs_diagnostics(fit: &Fit) -> bool {
    let tempest = supports_tempest_artillery_fit(fit);
    (tempest || supports_rifter_extender_fit(fit))
        && fit.modules.iter().any(|module| {
            (tempest || module.type_id == LARGE_SHIELD_EXTENDER_I)
                && module.state != Some(ModuleState::Offline)
        })
}

pub(super) fn diagnostic(fit: &Fit, metrics: &Evaluation) -> Option<Issue> {
    if needs_diagnostics(fit) {
        issue(metrics, || "fit.modules".into())
    } else {
        None
    }
}

pub(super) fn issue(metrics: &Evaluation, field: impl FnOnce() -> String) -> Option<Issue> {
    let grid @ [required, available] = metrics.resources[&Resource::PowergridMw];
    if !is_over_capacity(grid) {
        return None;
    }
    let mut issue = Issue::new(
        "powergrid_exceeded",
        field(),
        format!("Online equipment requires {required} MW. The fit has {available} MW."),
        false,
    );
    issue.fitting_limit = Some(Box::new(FittingLimit::PowergridMw {
        required,
        available,
    }));
    Some(issue)
}
