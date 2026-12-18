//! Fit-wide Class 5 Pulsar comparison for the qualified capacitor Kestrel.

use refine_core::{
    Fit as RefineFit, ItemCommon,
    OptionExt::EnabledExtended,
    UnitInterval,
    stats::{StatCapDeltaRegen, StatCapDeltaSrcKinds},
};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{EvaluationError, Fit, Resonance, refine_data, refine_scenario, refine_tank};

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct C5PulsarEvaluation {
    /// Class 5 Pulsar Effects (30868).
    pub effect_type_id: crate::TypeId,
    pub ordinary: EnvironmentSnapshot,
    pub affected: EnvironmentSnapshot,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct EnvironmentSnapshot {
    pub shield_hp: f64,
    /// Fractions of incoming EM, thermal, kinetic and explosive damage taken.
    pub armor_resonance: Resonance,
    pub signature_radius_m: f64,
    pub capacitor_capacity_gj: f64,
    /// Natural recharge at 25% capacitor.
    pub capacitor_peak_recharge_gj_per_s: f64,
}

pub(crate) fn check_kestrel(fit: &Fit) -> Result<(), EvaluationError> {
    let scope = |field: &str| {
        EvaluationError::new(
            "unsupported_pulsar_fit",
            field,
            "Use the unmodified capacitor example Kestrel from describe_environment.",
        )
    };
    if fit.ship_type_id != refine_data::KESTREL {
        return Err(scope("fit.ship_type_id"));
    }
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(scope(&format!("fit.{field}")));
    }
    let exact = refine_scenario::check_kestrel_module_layout(fit, false)
        .map_err(|error| scope(&error.field))?;
    if !exact {
        return Err(scope("fit.modules"));
    }
    Ok(())
}

pub(crate) fn compare(fit: &mut RefineFit<'_>) -> Result<C5PulsarEvaluation, EvaluationError> {
    let ordinary = measure(fit)?;
    apply_pulsar(fit)?;
    Ok(C5PulsarEvaluation {
        effect_type_id: refine_data::C5_PULSAR,
        ordinary,
        affected: measure(fit)?,
    })
}

pub(crate) fn apply_pulsar(fit: &mut RefineFit<'_>) -> Result<(), EvaluationError> {
    let effect_type_id = refine_data::C5_PULSAR;
    if !fit
        .add_fw_effect(refine_data::item_id(effect_type_id))
        .iter_effects()
        .map_err(|err| error("effect_type_id", err))?
        .any(|(_, effect)| effect.running)
    {
        return Err(error(
            "effect_type_id",
            "Refine did not activate the Class 5 Pulsar",
        ));
    }
    Ok(())
}

fn measure(fit: &mut RefineFit<'_>) -> Result<EnvironmentSnapshot, EvaluationError> {
    let mut stats = fit.stats();
    let (hp, resonance) = refine_tank::hp_and_resonance(&mut stats)?;
    let peak = StatCapDeltaSrcKinds::new(false).with_regen(EnabledExtended(StatCapDeltaRegen {
        cap_perc: UnitInterval::from_f64_clamped(0.25),
    }));
    Ok(EnvironmentSnapshot {
        shield_hp: hp.shield,
        armor_resonance: resonance.armor,
        signature_radius_m: stats
            .get_stat_sig_radius()
            .map_err(|err| error("signature_radius_m", err))?
            .into_f64(),
        capacitor_capacity_gj: stats
            .get_stat_cap_amount()
            .map_err(|err| error("capacitor_capacity_gj", err))?
            .into_f64(),
        capacitor_peak_recharge_gj_per_s: stats
            .get_stat_cap_delta(peak, Default::default(), &[])
            .map_err(|err| error("capacitor_peak_recharge_gj_per_s", err))?
            .into_f64(),
    })
}

fn error(field: &str, err: impl std::fmt::Display) -> EvaluationError {
    EvaluationError::new(
        "refine_engine_error",
        format!("metrics.{field}"),
        err.to_string(),
    )
}
