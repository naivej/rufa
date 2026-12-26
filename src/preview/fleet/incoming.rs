//! Read the effects that can vary with projection distance. Baselines and
//! curves use the same options, units and error fields.
use super::{EvaluationError, LayerValues};
use refine_core::{
    UnitInterval,
    stats::{FitStats, StatCapDeltaSrcKinds},
};

fn failure(index: usize, cause: impl ToString) -> EvaluationError {
    EvaluationError::new(
        "refine_engine_error",
        format!("fleet.ships[{index}]"),
        cause.to_string(),
    )
}

pub(super) fn repairs(
    stats: &mut FitStats<'_>,
    index: usize,
    pyfa: bool,
) -> Result<LayerValues<f64>, EvaluationError> {
    let threshold = UnitInterval::from_f64_clamped(0.25);
    let incoming = if pyfa {
        stats.get_stat_rps_pyfa(Default::default(), threshold)
    } else {
        stats.get_stat_rps(Default::default(), threshold)
    }
    .map_err(|cause| failure(index, cause))?;
    Ok(LayerValues {
        shield: incoming.shield.remote_penalized.into_f64(),
        armor: incoming.armor.remote_penalized.into_f64(),
        hull: incoming.hull.remote_penalized.into_f64(),
    })
}

pub(super) fn transfer(
    stats: &mut FitStats<'_>,
    index: usize,
    moros: bool,
) -> Result<f64, EvaluationError> {
    let sources = StatCapDeltaSrcKinds::new(false)
        .with_incoming_transfers(true)
        .with_uncapped_incoming_transfers(true)
        .with_exact_incoming_transfer_resistance(moros);
    Ok(stats
        .get_stat_cap_delta(sources, Default::default(), &[])
        .map_err(|cause| failure(index, cause))?
        .into_f64())
}

pub(super) fn drain(stats: &mut FitStats<'_>, index: usize) -> Result<f64, EvaluationError> {
    let debit = stats
        .get_stat_cap_delta(
            StatCapDeltaSrcKinds::new(false).with_incoming_neuts(true),
            Default::default(),
            &[],
        )
        .map_err(|cause| failure(index, cause))?;
    Ok((-debit.into_f64()).max(0.0))
}

pub(super) fn speed(stats: &mut FitStats<'_>, index: usize) -> Result<f64, EvaluationError> {
    Ok(stats
        .get_stat_speed()
        .map_err(|cause| failure(index, cause))?
        .into_f64())
}
