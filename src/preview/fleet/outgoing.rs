//! Pyfa Remote Reps, evaluated on a single fitted source before projection.
use refine_core::{
    Count, OptionalReload, Spool,
    stats::{FitStats, StatTimeOptions, StatTimeOptionsBurst, StatTimeOptionsSim},
};
use schemars::JsonSchema;
use serde::Serialize;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use super::{RemoteOutgoing, install_fleet, normalize_fit};
use crate::{
    EvaluationError, Fit, LayerValues, ModuleState, RefineEvaluator, Scenario, SpoolKind,
    preview::Issue,
    refine_data::{
        ANCILLARY_REMOTE_SHIELD_BOOSTER, BASILISK, KESTREL, LARGE_REMOTE_ARMOR_REPAIRER_I,
        MUTADAPTIVE_ARMOR_REPAIRER, NAVY_CAP_BOOSTER_200, ZARMAZD,
    },
    refine_drones::DOMINIX,
    refine_scenario::native_spool,
};

pub(in crate::preview) const MAX_CYCLES: u32 = 15;

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct OutgoingRepairs {
    /// Capacitor in GJ/s and shield, armor and hull in HP/s, before range or recipient effects.
    pub remote_outgoing_per_s: RemoteOutgoing,
    /// Fitted mutadaptive armor repairer in high slot zero. Equal endpoints have no spool marker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub armor_spool: Option<ArmorSpool>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct ArmorSpool {
    pub override_cycles: Option<u32>,
    pub effective_cycles: u32,
    pub maximum_cycles: u32,
    pub minimum_hp_per_s: f64,
    pub maximum_hp_per_s: f64,
}

pub(super) fn rates(stats: &mut FitStats<'_>, time: StatTimeOptions) -> RemoteOutgoing {
    let outgoing = stats.get_stat_outgoing_rps(Default::default(), time);
    RemoteOutgoing {
        repair: LayerValues {
            shield: outgoing.shield.into_f64(),
            armor: outgoing.armor.into_f64(),
            hull: outgoing.hull.into_f64(),
        },
        capacitor: stats.get_stat_outgoing_cps(time).into_f64(),
    }
}

// These additional source shapes do not relax the fleet or time-graph checks.
pub(in crate::preview) fn additional_source(fit: &Fit) -> bool {
    match (fit.ship_type_id, fit.modules.as_slice()) {
        (ZARMAZD, [m]) => {
            m.type_id == MUTADAPTIVE_ARMOR_REPAIRER
                && (m.state == Some(ModuleState::Online)
                    || m.spool.is_some_and(|s| s.kind == SpoolKind::Cycles))
        }
        (BASILISK, [m]) => {
            m.type_id == ANCILLARY_REMOTE_SHIELD_BOOSTER && m.charge_type_id.is_none()
        }
        (DOMINIX, [a, b]) => a.type_id == LARGE_REMOTE_ARMOR_REPAIRER_I && b.type_id == a.type_id,
        _ => false,
    }
}

pub(in crate::preview) fn normalize(mut fit: Fit) -> Result<Fit, Issue> {
    let invalid = |field, detail| Issue::new("unsupported_outgoing_fit", field, detail, false);
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(invalid(
            format!("fit.{field}"),
            "Use only the fitted modules listed for outgoing_repairs.",
        ));
    }
    let ancillary =
        matches!(fit.modules.as_slice(), [m] if m.type_id == ANCILLARY_REMOTE_SHIELD_BOOSTER);
    match (fit.ship_type_id, fit.modules.as_slice()) {
        (KESTREL, []) => return Ok(fit),
        (KESTREL, _) | (BASILISK, _) if !ancillary => {
            return normalize_fit(fit).map_err(|issue| invalid(issue.field,
                "Use the fleet Kestrel or Basilisk example, or a Kestrel with one Small Remote Hull Repairer I (27932)."));
        }
        (BASILISK, [_]) if ancillary => {}
        (ZARMAZD, [m]) if m.type_id == MUTADAPTIVE_ARMOR_REPAIRER => {}
        (DOMINIX, _) if additional_source(&fit) => {}
        _ => {
            return Err(invalid(
                "fit.modules".into(),
                "Use the Remote Reps Basilisk, Kestrel, Zarmazd or Dominix loadout in describe_environment.local_fitting.",
            ));
        }
    }
    for (index, module) in fit.modules.iter_mut().enumerate() {
        let position = index as u32;
        if *module.slot_index.get_or_insert(position) != position
            || module.range_m.is_some()
            || module.mutation.is_some()
        {
            return Err(invalid(
                format!("fit.modules[{index}]"),
                "Fit the repairers in order from high slot 0 without range or mutation.",
            ));
        }
        if module.charge_type_id.is_some()
            && !(ancillary && module.charge_type_id == Some(NAVY_CAP_BOOSTER_200))
        {
            return Err(invalid(
                format!("fit.modules[{index}].charge_type_id"),
                "Only the ancillary booster can load Navy Cap Booster 200 (31998).",
            ));
        }
        let state = *module.state.get_or_insert(ModuleState::Active);
        if !(state == ModuleState::Active
            || state == ModuleState::Online && fit.ship_type_id != DOMINIX)
        {
            return Err(invalid(
                format!("fit.modules[{index}].state"),
                "Use active repairers on the Dominix, or active or online on the Basilisk and Zarmazd.",
            ));
        }
        if let Some(spool) = module.spool
            && (fit.ship_type_id != ZARMAZD
                || state != ModuleState::Active
                || spool.force
                || spool.kind != SpoolKind::Cycles
                || spool.amount.fract() != 0.0
                || !(0.0..=f64::from(MAX_CYCLES)).contains(&spool.amount))
        {
            return Err(invalid(
                format!("fit.modules[{index}].spool"),
                "Use 0 through 15 whole cycles without force on the active Zarmazd repairer. Set spool_scale on the request.",
            ));
        }
    }
    Ok(fit)
}

pub(in crate::preview) fn evaluate(
    engine: &RefineEvaluator,
    fit: &Fit,
    scenario: &Scenario,
    cancellation: &CancellationToken,
) -> Result<OutgoingRepairs, EvaluationError> {
    let pilot = &scenario.pilot;
    let ancillary = matches!(fit.modules.as_slice(),
        [module] if module.type_id == ANCILLARY_REMOTE_SHIELD_BOOSTER);
    if !(pilot.default_skill_level == 5
        || pilot.default_skill_level == 0 && fit.ship_type_id == BASILISK && !ancillary)
        || !pilot.skill_levels.is_empty()
    {
        return Err(EvaluationError::new(
            "unsupported_outgoing_pilot",
            "pilot",
            "Use All 5, or All 0 for the two-module Basilisk. Omit individual skills.",
        ));
    }
    if scenario.spool.force
        || scenario.spool.kind != SpoolKind::SpoolScale
        || !matches!(scenario.spool.amount, 0.0 | 0.5 | 1.0)
    {
        return Err(EvaluationError::new(
            "unsupported_spool",
            "spool",
            "Use an unforced spool_scale of 0, 0.5 or 1 for Remote Reps.",
        ));
    }
    if scenario.factor_reload && !ancillary {
        return Err(EvaluationError::new(
            "unsupported_reload",
            "factor_reload",
            "Use reload factoring with the ancillary Basilisk for Remote Reps.",
        ));
    }
    let normalized = normalize(fit.clone())
        .map_err(|issue| EvaluationError::new(issue.code, issue.field, issue.detail))?;
    let (mut sol, ships) = install_fleet(
        engine,
        &[Arc::new(normalized)],
        &[pilot.default_skill_level],
        cancellation,
    )?;
    sol.set_default_spool(native_spool(scenario.spool));
    let source = &ships[0];
    let spool = if fit.ship_type_id == ZARMAZD {
        let mut module = sol
            .get_module(&source.repair.expect("qualified repairer"))
            .expect("installed repairer");
        Some(
            module
                .get_spool_info_effective()
                .and_then(crate::refine_scenario::single_spool_effect)
                .ok_or_else(|| {
                    EvaluationError::new(
                        "refine_engine_error",
                        "fit.modules[0]",
                        "The fitted repairer has no spool data.",
                    )
                })?,
        )
    } else {
        None
    };
    let mut fitted = sol.get_fit(&source.fit).expect("installed source");
    let mut stats = fitted.stats();
    // Only a loaded ancillary booster has a magazine to reload.
    let time = if scenario.factor_reload && fit.modules[0].charge_type_id.is_some() {
        StatTimeOptions::Sim(StatTimeOptionsSim {
            optional_reloads: Some(OptionalReload::OnEmpty),
            ..Default::default()
        })
    } else {
        StatTimeOptions::default()
    };
    let current = rates(&mut stats, time);
    let armor_spool = spool.map(|info| {
        // A forced stat request bypasses the stored override, as in Pyfa's tooltip.
        // Reuse the selected rate at either endpoint.
        let mut armor = |cycles| {
            if cycles == info.current {
                return current.repair.armor;
            }
            let options = StatTimeOptions::Burst(StatTimeOptionsBurst {
                spool: Some(Spool::Cycles(cycles)),
            });
            stats
                .get_stat_outgoing_rps(Default::default(), options)
                .armor
                .into_f64()
        };
        ArmorSpool {
            override_cycles: fit.modules[0].spool.map(|s| s.amount as u32),
            effective_cycles: info.current.into_u32(),
            maximum_cycles: info.max.into_u32(),
            minimum_hp_per_s: armor(Count::from_u32(0)),
            maximum_hp_per_s: armor(info.max),
        }
    });
    Ok(OutgoingRepairs {
        remote_outgoing_per_s: current,
        armor_spool,
    })
}
