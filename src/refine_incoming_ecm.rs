//! Incoming Hornet EC-300 comparison for the charged capacitor Kestrel.

use refine_core::{FitId, ItemCommon, MinionState, PValue, SolOwned, stats::StatSensorsKind};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{EvaluationError, Fit, TypeId, refine_data, refine_scenario};

pub(crate) const HORNET_EC_300: TypeId = 23707;
pub(crate) const GRAVIMETRIC_COMPENSATION: TypeId = 33000;

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct IncomingEcmEvaluation {
    pub drone_type_id: TypeId,
    pub active_drones: u8,
    pub range_m: f64,
    pub sensor_type: SensorType,
    pub sensor_strength: f64,
    /// Probability from one jam attempt per active drone, as a percentage.
    pub jam_chance_pct: f64,
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SensorType {
    Radar,
    Magnetometric,
    Gravimetric,
    Ladar,
}

pub(crate) fn validate_request(active_drones: u8, range_m: f64) -> Result<(), EvaluationError> {
    if active_drones > 5 {
        return Err(EvaluationError::new(
            "invalid_incoming_ecm_count",
            "metrics.active_drones",
            "Supply zero to five active Hornet EC-300 drones.",
        ));
    }
    if !range_m.is_finite() || range_m < 0.0 {
        return Err(EvaluationError::new(
            "invalid_incoming_ecm_range",
            "metrics.range_m",
            "Supply a finite, nonnegative range in meters.",
        ));
    }
    Ok(())
}

pub(crate) fn check_kestrel(fit: &Fit) -> Result<(), EvaluationError> {
    let scope = |field: &str| {
        EvaluationError::new(
            "unsupported_incoming_ecm_fit",
            field,
            "Use the charged capacitor example Kestrel from describe_environment.",
        )
    };
    if fit.ship_type_id != refine_data::KESTREL {
        return Err(scope("fit.ship_type_id"));
    }
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(scope(&format!("fit.{field}")));
    }
    if !refine_scenario::check_kestrel_module_layout(fit, false)
        .map_err(|error| scope(&error.field))?
    {
        return Err(scope("fit.modules"));
    }
    Ok(())
}

pub(crate) fn measure(
    sol: &mut SolOwned,
    recipient: FitId,
    active_drones: u8,
    range_m: f64,
) -> Result<IncomingEcmEvaluation, EvaluationError> {
    let range = PValue::from_f64_checked(range_m).map_err(|err| error("range_m", err))?;
    let mut target = sol
        .get_fit(&recipient)
        .map_err(|err| error("sensor_strength", err))?;
    let ship_id = target
        .get_ship()
        .ok_or_else(|| error("sensor_strength", "Refine did not fit the Kestrel"))?
        .get_item_id();
    if active_drones != 0 {
        let mut source = sol.add_fit();
        for _ in 0..active_drones {
            source
                .add_drone(
                    refine_data::item_id(HORNET_EC_300),
                    MinionState::Engaging,
                    None,
                    None,
                )
                .add_proj(&ship_id)
                .map_err(|err| error("jam_chance_pct", err))?
                .set_range(range);
        }
    }
    let mut target = sol
        .get_fit(&recipient)
        .map_err(|err| error("sensor_strength", err))?;
    let mut stats = target.stats();
    let sensors = stats
        .get_stat_sensors()
        .map_err(|err| error("sensor_strength", err))?;
    let jam = stats
        .get_stat_incoming_jam(Default::default())
        .map_err(|err| error("jam_chance_pct", err))?;
    Ok(IncomingEcmEvaluation {
        drone_type_id: HORNET_EC_300,
        active_drones,
        range_m,
        sensor_type: match sensors.kind {
            StatSensorsKind::Radar => SensorType::Radar,
            StatSensorsKind::Magnetometric => SensorType::Magnetometric,
            StatSensorsKind::Gravimetric => SensorType::Gravimetric,
            StatSensorsKind::Ladar => SensorType::Ladar,
        },
        sensor_strength: sensors.strength.into_f64(),
        jam_chance_pct: jam.chance.into_f64() * 100.0,
    })
}

fn error(field: &str, err: impl std::fmt::Display) -> EvaluationError {
    EvaluationError::new(
        "refine_engine_error",
        format!("metrics.{field}"),
        err.to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_nonfinite_ranges_before_caching_or_projecting() {
        for range in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let error = validate_request(5, range).unwrap_err();
            assert_eq!(error.code, "invalid_incoming_ecm_range");
            assert_eq!(error.field, "metrics.range_m");
        }
    }
}
