//! Shared tank statistics and bounded local shield comparisons.
use crate::{EvaluationError, ModuleState, ShieldRechargeMetrics, TypeId};
use refine_core::{
    DpsProfile, Fit, OptionalReload, PValue, UnitInterval,
    stats::{FitStats, StatResistsLayer, StatTimeOptions, StatTimeOptionsSim},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct LayerValues<T> {
    pub shield: T,
    pub armor: T,
    pub hull: T,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct Resonance {
    pub em: f64,
    pub thermal: f64,
    pub kinetic: f64,
    pub explosive: f64,
}

pub type ResonanceLayers = LayerValues<Resonance>;

pub(crate) const CYCLONE: TypeId = 16231;
pub(crate) const ANCILLARY_SHIELD_BOOSTER: TypeId = 32780;
pub(crate) const NAVY_CAP_BOOSTER_400: TypeId = 32006;
pub(crate) const SHIELD_OPERATION: TypeId = 3416;
const PEAK_SHIELD: UnitInterval = UnitInterval::from_f64_clamped(0.25);

pub(crate) fn check_pacifier_repair(fit: &crate::Fit) -> Result<(), EvaluationError> {
    let code = "unsupported_shield_repair_fit";
    if fit.ship_type_id != crate::refine_data::PACIFIER {
        return Err(EvaluationError::new(
            code,
            "fit.ship_type_id",
            "Pilot security applies to the Pacifier (44993) shield repair comparison.",
        ));
    }
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(EvaluationError::new(
            code,
            format!("fit.{field}"),
            "Use only the Pacifier's Small Shield Booster I.",
        ));
    }
    match fit.modules.as_slice() {
        [module]
            if module.type_id == 399
                && matches!(module.state, None | Some(ModuleState::Active))
                && matches!(module.slot_index, None | Some(0))
                && module.charge_type_id.is_none()
                && module.range_m.is_none()
                && module.spool.is_none()
                && module.mutation.is_none() =>
        {
            Ok(())
        }
        _ => Err(EvaluationError::new(
            code,
            "fit.modules",
            "Use one active Small Shield Booster I (399) in medium slot 0 without a charge, range, spool or mutation.",
        )),
    }
}

pub(crate) fn check_cyclone_repair(fit: &crate::Fit) -> Result<(), EvaluationError> {
    let issue =
        |field, detail| EvaluationError::new("unsupported_shield_repair_fit", field, detail);
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(EvaluationError::new(
            "unsupported_shield_repair_fit",
            format!("fit.{field}"),
            "Use only the Cyclone's loaded X-Large Ancillary Shield Booster.",
        ));
    }
    match fit.modules.as_slice() {
        [module]
            if module.type_id == ANCILLARY_SHIELD_BOOSTER
                && module.charge_type_id == Some(NAVY_CAP_BOOSTER_400)
                && module.state != Some(ModuleState::Overheated)
                && module.slot_index.is_none_or(|index| index < 5) =>
        {
            Ok(())
        }
        _ => Err(issue(
            "fit.modules",
            "Use one unheated X-Large Ancillary Shield Booster loaded with Navy Cap Booster 400 in medium position 0 through 4.",
        )),
    }
}

pub(crate) fn cyclone_shield_recharge(
    stats: &mut FitStats<'_>,
    scenario: &crate::Scenario,
) -> Result<(ShieldRechargeMetrics, f64, f64), EvaluationError> {
    let field = "shield_repair_hp_per_s";
    let damage = damage_profile(scenario.damage_pattern)?;
    let burst = stats
        .get_stat_rps(Default::default(), PEAK_SHIELD)
        .map_err(|e| error(field, e))?
        .shield;
    let effective = stats
        .get_stat_erps(Some(damage), Default::default(), PEAK_SHIELD)
        .map_err(|e| error(field, e))?
        .shield
        .ok_or_else(|| error(field, "Missing effective shield recovery"))?;
    // The charged booster is cap-free. Optional reload is the only sustained loss.
    let sustained = if scenario.factor_reload {
        stats
            .get_stat_rps(
                StatTimeOptions::Sim(StatTimeOptionsSim {
                    optional_reloads: Some(OptionalReload::OnEmpty),
                    ..Default::default()
                }),
                PEAK_SHIELD,
            )
            .map_err(|e| error("sustained_shield_repair_hp_per_s", e))?
            .shield
            .local
    } else {
        burst.local
    };
    Ok((
        ShieldRechargeMetrics {
            shield_repair_hp_per_s: burst.local.into_f64(),
            sustained_shield_repair_hp_per_s: sustained.into_f64(),
            shield_recharge_hp_per_s: burst.regen.into_f64(),
            shield_recharge_ehp_per_s: effective.regen.into_f64(),
        },
        effective.local.into_f64(),
        (sustained * effective.mult).into_f64(),
    ))
}

pub(crate) fn check_crystal_repair(fit: &crate::Fit) -> Result<(), EvaluationError> {
    let issue =
        |field, detail| EvaluationError::new("unsupported_shield_repair_fit", field, detail);
    if fit.ship_type_id != crate::refine_data::KESTREL {
        return Err(issue("fit.ship_type_id", "Use a Kestrel (602)."));
    }
    check_crystal_implants(&fit.implants)?;
    if let Some(field) = [
        ("fit.cargo", !fit.cargo.is_empty()),
        ("fit.drones", !fit.drones.is_empty()),
        ("fit.boosters", !fit.boosters.is_empty()),
        ("fit.fighters", !fit.fighters.is_empty()),
        ("fit.mode_type_id", fit.mode_type_id.is_some()),
    ]
    .into_iter()
    .find_map(|(field, present)| present.then_some(field))
    {
        return Err(issue(
            field,
            "Remove this equipment for the shield repair comparison.",
        ));
    }
    let mut boosters = 0;
    let mut damage_controls = 0;
    for module in &fit.modules {
        match module.type_id {
            399 => boosters += 1,
            2046 => damage_controls += 1,
            377 | 439 | 499 | 1195 | 12274 => (),
            _ => {
                return Err(issue(
                    "fit.modules",
                    "Use the qualified Crystal Kestrel modules.",
                ));
            }
        }
    }
    if boosters != 1 || damage_controls > 1 {
        return Err(issue(
            "fit.modules",
            "Use one Small Shield Booster I and at most one Damage Control I.",
        ));
    }
    Ok(())
}

pub(crate) fn crystal_slot(type_id: crate::TypeId) -> Option<usize> {
    use crate::refine_data::{HIGH_GRADE_CRYSTALS, LOW_GRADE_CRYSTAL_OMEGA};
    if type_id == LOW_GRADE_CRYSTAL_OMEGA {
        return Some(5);
    }
    HIGH_GRADE_CRYSTALS.iter().position(|&id| id == type_id)
}

pub(crate) fn check_crystal_implants(
    implants: &[crate::FitImplant],
) -> Result<(), EvaluationError> {
    let invalid = || {
        EvaluationError::new(
            "unsupported_shield_repair_fit",
            "fit.implants",
            "Use distinct High-grade Crystal implants or an inactive Low-grade Omega in slot six.",
        )
    };
    let mut occupied = [false; 6];
    for implant in implants {
        let slot = crystal_slot(implant.type_id).ok_or_else(invalid)?;
        if occupied[slot]
            || (implant.type_id == crate::refine_data::LOW_GRADE_CRYSTAL_OMEGA
                && implant.active != Some(false))
        {
            return Err(invalid());
        }
        occupied[slot] = true;
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct TankEvaluation {
    pub hp: LayerValues<f64>,
    pub resonance: ResonanceLayers,
    pub ehp: LayerValues<Option<f64>>,
}

pub(crate) fn normalized_damage_weights(weights: [f64; 4]) -> Result<[f64; 4], EvaluationError> {
    // Scale by the largest weight to avoid overflow when Refine sums the values.
    if !weights
        .iter()
        .all(|value| value.is_finite() && *value >= 0.0)
    {
        return Err(EvaluationError::new(
            "invalid_damage_pattern",
            "scenario.damage_pattern",
            "Use finite nonnegative weights.",
        ));
    }
    let scale = weights.into_iter().fold(0.0_f64, f64::max);
    Ok(weights.map(|weight| if weight == 0.0 { 0.0 } else { weight / scale }))
}

pub(crate) fn damage_profile(weights: [f64; 4]) -> Result<DpsProfile, EvaluationError> {
    let [em, thermal, kinetic, explosive] = normalized_damage_weights(weights)?
        .map(|weight| PValue::from_f64_checked(weight).expect("validated weight"));
    Ok(DpsProfile {
        em,
        thermal,
        kinetic,
        explosive,
        breacher: None,
    })
}

#[derive(Clone, Copy)]
pub(crate) enum RepairLayer {
    Shield,
    Armor,
}

pub(crate) fn effective_repair(
    stats: &mut FitStats<'_>,
    weights: [f64; 4],
    layer: RepairLayer,
) -> Result<f64, EvaluationError> {
    let field = match layer {
        RepairLayer::Shield => "effective_shield_repair_hp_per_s",
        RepairLayer::Armor => "effective_armor_repair_hp_per_s",
    };
    let profile = damage_profile(weights)?;
    let result = stats
        .get_stat_erps(
            Some(profile),
            Default::default(),
            // The recharge threshold only affects the passive component.
            PEAK_SHIELD,
        )
        .map_err(|e| error(field, e))?;
    match layer {
        RepairLayer::Shield => result.shield.map(|repair| repair.local.into_f64()),
        RepairLayer::Armor => result.armor.map(|repair| repair.local.into_f64()),
    }
    .ok_or_else(|| error(field, "Missing local repair result"))
}

pub(crate) fn measure(
    fit: &mut Fit<'_>,
    weights: [f64; 4],
) -> Result<TankEvaluation, EvaluationError> {
    let profile = damage_profile(weights)?;
    let mut stats = fit.stats();
    let (hp, resonance) = hp_and_resonance(&mut stats)?;
    let ehp = stats
        .get_stat_ehp(Some(profile))
        .map_err(|e| error("ehp", e))?;
    // Pyfa uses the raw HP when the incoming pattern yields a zero divisor.
    let value = |v: Option<refine_core::stats::StatEhpLayer>, raw| {
        Some(v.map_or(raw, |x| x.buffer.into_f64()))
    };
    let ehp = LayerValues {
        shield: value(ehp.shield, hp.shield),
        armor: value(ehp.armor, hp.armor),
        hull: value(ehp.hull, hp.hull),
    };
    Ok(TankEvaluation { hp, resonance, ehp })
}

pub(crate) fn hp_and_resonance(
    stats: &mut FitStats<'_>,
) -> Result<(LayerValues<f64>, ResonanceLayers), EvaluationError> {
    let hp = stats.get_stat_hp().map_err(|e| error("hp", e))?;
    let res = stats
        .get_stat_resists()
        .map_err(|e| error("resonance", e))?;
    let layer = |r: StatResistsLayer| Resonance {
        em: 1.0 - r.em.into_f64(),
        thermal: 1.0 - r.thermal.into_f64(),
        kinetic: 1.0 - r.kinetic.into_f64(),
        explosive: 1.0 - r.explosive.into_f64(),
    };
    Ok((
        LayerValues {
            shield: hp.shield.buffer.into_f64(),
            armor: hp.armor.buffer.into_f64(),
            hull: hp.hull.buffer.into_f64(),
        },
        LayerValues {
            shield: layer(res.shield),
            armor: layer(res.armor),
            hull: layer(res.hull),
        },
    ))
}
fn error(field: &str, error: impl std::fmt::Display) -> EvaluationError {
    EvaluationError::new(
        "refine_engine_error",
        format!("metrics.{field}"),
        error.to_string(),
    )
}
