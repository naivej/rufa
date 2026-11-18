//! Development-only tank statistics for the bounded Kestrel comparison.
use crate::EvaluationError;
use refine_core::{
    DpsProfile, Fit, PValue,
    stats::{FitStats, StatResistsLayer},
};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct LayerValues<T> {
    pub shield: T,
    pub armor: T,
    pub hull: T,
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct Resonance {
    pub em: f64,
    pub thermal: f64,
    pub kinetic: f64,
    pub explosive: f64,
}

pub type ResonanceLayers = LayerValues<Resonance>;

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct TankEvaluation {
    pub hp: LayerValues<f64>,
    pub resonance: ResonanceLayers,
    pub ehp: LayerValues<Option<f64>>,
}

pub(crate) fn damage_profile(weights: [f64; 4]) -> Result<DpsProfile, EvaluationError> {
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
    let [em, thermal, kinetic, explosive] = weights.map(|weight| {
        PValue::from_f64_checked(if scale == 0.0 { 0.0 } else { weight / scale })
            .expect("validated weight")
    });
    Ok(DpsProfile {
        em,
        thermal,
        kinetic,
        explosive,
        breacher: None,
    })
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
