//! Bounded Vedmak Damage Stats spool time markers.
use crate::{CatalogError, EvaluationError, Fit, refine_data, refine_scenario::CapacitorSchedule};
use refine_core::{
    AddMode, ModRack, ModuleState, SecZone, SecZoneCorruption, SkillLevel, SolOwned,
    pyfa_graph::{SpoolTimeError, VedmakSpoolTimePrepared},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpoolTimeSeries {
    Dps,
    Volley,
    Damage,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpoolTimeTarget {
    pub radius_m: f64,
    pub signature_m: f64,
    pub speed_m_per_s: f64,
    pub angle_deg: f64,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpoolTimeRequest {
    pub series: SpoolTimeSeries,
    /// 1–201 strictly increasing times from 0 to 600 seconds.
    pub samples_s: Vec<f64>,
    /// The qualified stationary target has radius 100 m, signature 400 m and angle 0.
    pub target: SpoolTimeTarget,
    /// Only 10000 m is qualified.
    pub distance_m: f64,
    /// Only zero EM, thermal, kinetic and explosive resistance is qualified.
    pub target_resistances: [f64; 4],
    /// Only true is qualified.
    pub ignore_lock_range: bool,
}
impl SpoolTimeRequest {
    pub fn validate(&self) -> Result<(), EvaluationError> {
        if self.samples_s.is_empty() || self.samples_s.len() > 201 {
            return Err(EvaluationError::new(
                "resource_limit",
                "metrics.spool_time_graph.samples_s",
                "Supply 1 through 201 time samples.",
            ));
        }
        if self.samples_s.iter().any(|x| !(0.0..=600.0).contains(x))
            || self.samples_s.windows(2).any(|p| p[0] >= p[1])
        {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                "metrics.spool_time_graph.samples_s",
                "Supply finite, strictly increasing times from 0 through 600 seconds.",
            ));
        }
        let t = self.target;
        if (t.radius_m, t.signature_m, t.speed_m_per_s, t.angle_deg) != (100.0, 400.0, 0.0, 0.0) {
            return Err(EvaluationError::new(
                "unsupported_graph_target",
                "metrics.spool_time_graph.target",
                "Use the qualified stationary target: radius 100 m, signature 400 m, speed 0 and angle 0.",
            ));
        }
        if self.distance_m != 10000.0 {
            return Err(EvaluationError::new(
                "unsupported_graph_target",
                "metrics.spool_time_graph.distance_m",
                "Use 10000 m.",
            ));
        }
        if self.target_resistances != [0.0; 4] {
            return Err(EvaluationError::new(
                "unsupported_graph_target",
                "metrics.spool_time_graph.target_resistances",
                "Use zero target resistances.",
            ));
        }
        if !self.ignore_lock_range {
            return Err(EvaluationError::new(
                "unsupported_graph_settings",
                "metrics.spool_time_graph.ignore_lock_range",
                "Set ignore_lock_range to true.",
            ));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct SpoolTimeEvaluation {
    pub series: SpoolTimeSeries,
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    pub points: Vec<(f64, f64)>,
    pub attacker_speed_m_per_s: f64,
    pub applies_projected_effects: bool,
    pub reload_in_window: bool,
}
pub fn validate_fit(fit: &Fit) -> Result<(), EvaluationError> {
    if fit.ship_type_id != 47270 {
        return Err(EvaluationError::new(
            "unsupported_graph_fit",
            "fit.ship_type_id",
            "Use the qualified Vedmak.",
        ));
    }
    CapacitorSchedule::Disintegrator
        .check_fit(fit)
        .map_err(|e| EvaluationError::new("unsupported_graph_fit", e.field, e.detail))?;
    if fit.modules[0].spool.is_some() {
        return Err(EvaluationError::new(
            "unsupported_graph_fit",
            "fit.modules[0].spool",
            "Omit the module spool override; the time graph starts from zero.",
        ));
    }
    Ok(())
}
fn native_error(e: SpoolTimeError) -> EvaluationError {
    match e {
        SpoolTimeError::Cancelled => {
            EvaluationError::new("cancelled", "evaluation", "Spool graph cancelled.")
        }
        SpoolTimeError::InvalidInput => EvaluationError::new(
            "unsupported_graph_fit",
            "fit",
            "The native fitted spool graph is outside its qualified scope.",
        ),
    }
}
pub fn prepare(
    db: &rusqlite::Connection,
    cancel: &dyn Fn() -> bool,
) -> Result<VedmakSpoolTimePrepared, EvaluationError> {
    let source = refine_data::prepare_vedmak_spool_graph(db).map_err(|e: CatalogError| {
        EvaluationError::new("local_engine_unavailable", "evaluation", e.to_string())
    })?;
    let mut sol = SolOwned::new_with_pyfa_compatibility(&source.source);
    sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
    let mut fit = sol.add_fit();
    fit.set_ship(refine_data::item_id(47270), None, None);
    fit.set_character(refine_data::item_id(refine_data::LOCAL_CHARACTER));
    let mut skills = std::collections::BTreeSet::new();
    skills.extend(source.skills.iter().copied());
    skills.extend(source.mixed_skills.iter().copied());
    skills.extend(refine_data::CAPACITOR_SKILLS.iter().copied());
    skills.extend([3300, 3310, 3316, 47868, 47870, 47871]);
    if let Some(bare) = source.bare_skills.get(&47270) {
        skills.extend(bare.iter().copied());
    }
    for skill in skills {
        if cancel() {
            return Err(native_error(SpoolTimeError::Cancelled));
        }
        fit.add_skill(
            refine_data::item_id(skill),
            SkillLevel::from_i32_checked(5).unwrap(),
        )
        .map_err(|e| {
            EvaluationError::new("refine_engine_error", "scenario.pilot", e.to_string())
        })?;
    }
    let mut module = fit
        .add_module(
            ModRack::High,
            AddMode::Append,
            refine_data::item_id(47273),
            ModuleState::Active,
        )
        .map_err(|e| EvaluationError::new("refine_engine_error", "fit.modules", e.to_string()))?;
    module.set_charge_type_id(refine_data::item_id(47886));
    VedmakSpoolTimePrepared::from_fit(&mut fit, cancel).map_err(native_error)
}
pub fn sample(
    prepared: &VedmakSpoolTimePrepared,
    request: &SpoolTimeRequest,
    cancel: &dyn Fn() -> bool,
) -> Result<SpoolTimeEvaluation, EvaluationError> {
    let points = prepared
        .sample(&request.samples_s, cancel)
        .map_err(native_error)?
        .into_iter()
        .zip(request.samples_s.iter().copied())
        .map(|(p, t)| {
            (
                t,
                match request.series {
                    SpoolTimeSeries::Dps => p.dps,
                    SpoolTimeSeries::Volley => p.volley,
                    SpoolTimeSeries::Damage => p.damage,
                },
            )
        })
        .collect();
    Ok(SpoolTimeEvaluation {
        series: request.series,
        x_unit: "s",
        y_unit: match request.series {
            SpoolTimeSeries::Dps => "HP/s",
            _ => "HP",
        },
        points,
        attacker_speed_m_per_s: 0.0,
        applies_projected_effects: false,
        reload_in_window: false,
    })
}
