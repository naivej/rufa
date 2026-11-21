//! The audited powergrid limit for onlining shield extenders on a Rifter.

use crate::{
    Evaluation, Fit, ModuleState, Resource,
    refine_data::{
        LARGE_SHIELD_EXTENDER_I, is_rifter_shield_extender, supports_rifter_extender_fit,
    },
    refine_resources::is_over_capacity,
};

use super::model::{Change, FittingLimit, Issue};

pub(super) fn is_online_transition(fit: &Fit, change: &Change) -> bool {
    // Both extenders add powergrid use at a fixed output in the audited fit.
    matches!(change, Change::Slot { before: Some(before), after: Some(after), .. }
        if before.state == ModuleState::Offline
            && after.state == ModuleState::Online
            && before.type_id == after.type_id
            && is_rifter_shield_extender(after.type_id))
        && supports_rifter_extender_fit(fit)
}

pub(super) fn has_online_large_extender(fit: &Fit) -> bool {
    supports_rifter_extender_fit(fit)
        && fit.modules.iter().any(|module| {
            module.type_id == LARGE_SHIELD_EXTENDER_I && module.state != Some(ModuleState::Offline)
        })
}

pub(super) fn diagnostic(fit: &Fit, metrics: &Evaluation) -> Option<Issue> {
    if has_online_large_extender(fit) {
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
