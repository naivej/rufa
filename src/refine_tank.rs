//! Development-only tank statistics for the bounded Kestrel comparison.
use crate::EvaluationError;
use refine_core::{Fit, stats::StatResistsLayer};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct LayerValues<T> {
    pub shield: T,
    pub armor: T,
    pub hull: T,
}

#[derive(Debug, Serialize)]
pub struct Resonance {
    pub em: f64,
    pub thermal: f64,
    pub kinetic: f64,
    pub explosive: f64,
}

pub type ResonanceLayers = LayerValues<Resonance>;

#[derive(Debug, Serialize)]
pub struct TankEvaluation {
    pub hp: LayerValues<f64>,
    pub resonance: ResonanceLayers,
    pub ehp: LayerValues<Option<f64>>,
}

pub(crate) fn measure(fit: &mut Fit<'_>) -> Result<TankEvaluation, EvaluationError> {
    let mut stats = fit.stats();
    let hp = stats.get_stat_hp().map_err(|e| error("hp", e))?;
    let res = stats
        .get_stat_resists()
        .map_err(|e| error("resonance", e))?;
    // The caller guards the uniform damage pattern, Refine's default profile.
    let ehp = stats.get_stat_ehp(None).map_err(|e| error("ehp", e))?;
    let layer = |r: StatResistsLayer| Resonance {
        em: 1.0 - r.em.into_f64(),
        thermal: 1.0 - r.thermal.into_f64(),
        kinetic: 1.0 - r.kinetic.into_f64(),
        explosive: 1.0 - r.explosive.into_f64(),
    };
    let value = |v: Option<refine_core::stats::StatEhpLayer>| v.map(|x| x.buffer.into_f64());
    Ok(TankEvaluation {
        hp: LayerValues {
            shield: hp.shield.buffer.into_f64(),
            armor: hp.armor.buffer.into_f64(),
            hull: hp.hull.buffer.into_f64(),
        },
        resonance: LayerValues {
            shield: layer(res.shield),
            armor: layer(res.armor),
            hull: layer(res.hull),
        },
        ehp: LayerValues {
            shield: value(ehp.shield),
            armor: value(ehp.armor),
            hull: value(ehp.hull),
        },
    })
}
fn error(field: &str, error: impl std::fmt::Display) -> EvaluationError {
    EvaluationError::new(
        "refine_engine_error",
        format!("metrics.{field}"),
        error.to_string(),
    )
}
