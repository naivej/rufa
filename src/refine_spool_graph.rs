//! Bounded Vedmak Damage Stats spool time markers.
use crate::{CatalogError, EvaluationError, Fit, refine_data, refine_scenario::CapacitorSchedule};
use refine_core::{
    AddMode, ModuleRack, ModuleState, SecZone, SecZoneCorruption, SkillLevel, SolOwned,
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
            ModuleRack::High,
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

/// Prepared Vedmak-only time series for a stationary 400 m signature target at 10 km.
pub struct VedmakSpoolTimePrepared {
    cycle_s: f64,
    application: f64,
    volleys: Vec<f64>,
}
impl VedmakSpoolTimePrepared {
    pub fn from_fit(
        fit: &mut refine_core::Fit<'_>,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, SpoolTimeError> {
        use refine_core::Lender;

        use refine_core::{
            AttrId, Count, EveAttrId, ItemCommon, ItemTypeId, ModuleRack, ModuleState, Spool,
            stats::{StatCritOptions, StatTimeOptions, StatTimeOptionsBurst},
        };
        if is_cancelled() {
            return Err(SpoolTimeError::Cancelled);
        }
        let id = |x| ItemTypeId::from_i32(x);
        if fit
            .get_ship()
            .is_none_or(|ship| ship.get_type_id() != id(47270))
        {
            return Err(SpoolTimeError::InvalidInput);
        }
        for rack in [ModuleRack::Mid, ModuleRack::Low] {
            if fit.iter_modules(rack).next().is_some() {
                return Err(SpoolTimeError::InvalidInput);
            }
        }
        let (cycle_s, cap) = {
            let mut modules = fit.iter_modules(ModuleRack::High);
            let (cycle_s, cap) = {
                let mut module = modules.next().ok_or(SpoolTimeError::InvalidInput)?;
                if module.get_type_id() != id(47273)
                    || module.get_state() != ModuleState::Active
                    || module
                        .get_charge()
                        .is_none_or(|charge| charge.get_type_id() != id(47886))
                {
                    return Err(SpoolTimeError::InvalidInput);
                }
                let attr = |n| AttrId::Eve(EveAttrId::from_i32(n));
                let optimal = module
                    .get_attr(&attr(54))
                    .map_err(|_| SpoolTimeError::InvalidInput)?
                    .modified
                    .into_f64();
                let cycle_s = module
                    .get_attr(&attr(51))
                    .map_err(|_| SpoolTimeError::InvalidInput)?
                    .modified
                    .into_f64()
                    / 1000.0;
                let cap = module
                    .get_spool_info_effective()
                    .and_then(crate::refine_scenario::single_spool_effect)
                    .ok_or(SpoolTimeError::InvalidInput)?
                    .max
                    .into_u32();
                if !optimal.is_finite()
                    || optimal < 10000.0
                    || !cycle_s.is_finite()
                    || cycle_s < 1.0
                    || cap > 64
                {
                    return Err(SpoolTimeError::InvalidInput);
                }
                (cycle_s, cap)
            };
            if modules.next().is_some() {
                return Err(SpoolTimeError::InvalidInput);
            }
            (cycle_s, cap)
        };
        let mut volleys = Vec::with_capacity(cap as usize + 1);
        for index in 0..=cap {
            if is_cancelled() {
                return Err(SpoolTimeError::Cancelled);
            }
            let stats = fit.stats().get_stat_dmg(
                Default::default(),
                StatTimeOptions::Burst(StatTimeOptionsBurst {
                    spool: Some(Spool::Cycles(Count::from_u32(index))),
                }),
                StatCritOptions::Exclude,
            );
            let v = stats.volley.em.into_f64()
                + stats.volley.thermal.into_f64()
                + stats.volley.kinetic.into_f64()
                + stats.volley.explosive.into_f64();
            if !v.is_finite() || v < 0.0 {
                return Err(SpoolTimeError::InvalidInput);
            }
            volleys.push(v);
        }
        // Static within optimal: chance-to-hit is one; Pyfa includes wrecking hits.
        let wreck = 0.01;
        let application = wreck * 3.0 + (1.0 - wreck) * ((wreck + 1.0) / 2.0 + 0.49);
        Ok(Self {
            cycle_s,
            application,
            volleys,
        })
    }
    pub fn sample(
        &self,
        times: &[f64],
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<SpoolTimeMarker>, SpoolTimeError> {
        spool_time_markers(
            &self.volleys,
            self.cycle_s,
            self.application,
            times,
            is_cancelled,
        )
    }
}

/// A bounded turret time-cache sampler for one uninterrupted, immediate-volley module.
/// `volleys` contains unresisted per-cycle native paper volleys through the cap;
/// the last entry is used for all subsequent cycles. `application` is the
/// independently resolved Pyfa graph multiplier (which can exceed one).
#[derive(Debug, Clone, Copy)]
pub struct SpoolTimeMarker {
    pub dps: f64,
    pub volley: f64,
    pub damage: f64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpoolTimeError {
    InvalidInput,
    Cancelled,
}
pub fn spool_time_markers(
    volleys: &[f64],
    cycle_s: f64,
    application: f64,
    times: &[f64],
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<SpoolTimeMarker>, SpoolTimeError> {
    if volleys.is_empty()
        || volleys.len() > 65
        || volleys.iter().any(|v| !v.is_finite() || *v < 0.0)
        || !cycle_s.is_finite()
        || cycle_s < 1.0
        || !application.is_finite()
        || application < 0.0
        || times.is_empty()
        || times.len() > 201
        || times
            .iter()
            .any(|v| !v.is_finite() || !(0.0..=600.0).contains(v))
        || times.windows(2).any(|v| v[0] >= v[1])
    {
        return Err(SpoolTimeError::InvalidInput);
    }
    let unerr = |x: f64| -> f64 {
        if x == 0.0 || (x.abs() < 1_000_000.0 && x.fract() == 0.0) {
            x
        } else {
            format!("{x:.6e}").parse().expect("finite time")
        }
    };
    let mut out = Vec::with_capacity(times.len());
    let mut cycle = 0usize;
    let mut at = 0.0;
    let mut cumulative = 0.0;
    for &time in times {
        if is_cancelled() {
            return Err(SpoolTimeError::Cancelled);
        }
        while unerr(at) <= unerr(time) {
            cumulative += volleys[cycle.min(volleys.len() - 1)];
            cycle += 1;
            at += cycle_s;
        }
        let index = cycle.saturating_sub(1).min(volleys.len() - 1);
        let raw = volleys[index];
        // Pyfa computes the active segment from successive accumulated times.
        let start = at - cycle_s;
        let span = (start + cycle_s) - start;
        out.push(SpoolTimeMarker {
            dps: raw / span * application,
            volley: raw * application,
            damage: cumulative * application,
        });
    }
    Ok(out)
}
