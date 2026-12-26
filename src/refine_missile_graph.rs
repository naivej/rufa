//! Draft applied missile range graph for two pinned target profiles.
mod application_profile;
mod target_sweep;

pub use application_profile::{
    ApplicationProfileEvaluation, ApplicationProfileRequest, ApplicationProfileSeries,
    ApplicationTier,
};
pub(crate) use application_profile::{
    prepare_application_candidates, prepare_crossover_candidates, sample_crossover,
    validate_crossover_scope,
};
pub(crate) use target_sweep::{MAX_TARGET_AXIS, TargetInputs, TargetSetup};
pub use target_sweep::{
    MissileTargetAxis, MissileTargetCurve, MissileTargetGraphEvaluation, MissileTargetGraphRequest,
};

use crate::time_graph::{TimeGraphError, missile_damage_time_graph};
use crate::{
    CatalogError, EvaluationError, Fit, ModuleState, Scenario, Slot, TypeId, refine_data,
    refine_evaluation::add_module,
};
use refine_core::{
    Coordinates, Direction, FitId, ItemCommon, ItemId, Movement, PValue, SecZone,
    SecZoneCorruption, SkillLevel, SolOwned, UnitInterval, Value,
    pyfa_graph::MissileMagazine,
    stats::{StatCritOptions, StatDmgApplied, StatResistsLayer},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MissileTarget {
    pub radius_m: f64,
    pub signature_m: f64,
    pub speed_m_per_s: f64,
    pub angle_deg: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MissileGraphRequest {
    /// One to 201 increasing distances from 0 to 300000 meters.
    pub ranges_m: Vec<f64>,
    /// Omit to inherit the captured target's physical values at the qualified 90-degree angle.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "MissileTarget")]
    pub target: Option<MissileTarget>,
    /// EM, thermal, kinetic and explosive fractions. Omit to inherit from the captured target.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "[f64; 4]")]
    pub target_resistances: Option<[f64; 4]>,
    /// Extra EM, thermal, kinetic and explosive layers. At most 64 curves including
    /// the base layer across all revisions and pilots. Read by_resistance in this order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 63))]
    pub resistance_sweep: Vec<[f64; 4]>,
    pub ignore_lock_range: bool,
}

// Omission requests inheritance. An explicitly present field retains its original non-null schema.
fn present_value<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn validate_sweep(layers: &[[f64; 4]], variants: usize) -> Result<(), EvaluationError> {
    if (layers.len() + 1).saturating_mul(variants) > 64 {
        return Err(EvaluationError::new(
            "resource_limit",
            "metrics.resistance_sweep",
            "Use at most 64 curves across all revisions and pilots, counting each base layer.",
        ));
    }
    if let Some(index) = layers
        .iter()
        .position(|layer| layer.iter().any(|v| !(0.0..=1.0).contains(v)))
    {
        return Err(EvaluationError::new(
            "invalid_graph_target",
            format!("metrics.resistance_sweep[{index}]"),
            "Supply four finite resistance fractions from 0 through 1.",
        ));
    }
    Ok(())
}

impl MissileGraphRequest {
    pub fn validate(&self) -> Result<(), EvaluationError> {
        self.validate_for(1)
    }

    pub(crate) fn validate_for(&self, variants: usize) -> Result<(), EvaluationError> {
        if self.ranges_m.is_empty() || self.ranges_m.len() > 201 {
            return Err(EvaluationError::new(
                "resource_limit",
                "metrics.ranges_m",
                "Supply 1 through 201 distances.",
            ));
        }
        if self.ranges_m.iter().any(|x| !(0.0..=300000.0).contains(x))
            || self.ranges_m.windows(2).any(|p| p[0] >= p[1])
        {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                "metrics.ranges_m",
                "Supply finite, strictly increasing distances from 0 through 300000 meters.",
            ));
        }
        if self.target.is_some() && self.target_id().is_none() {
            return Err(EvaluationError::new(
                "unsupported_graph_target",
                "metrics.target",
                "Use target radius 25 m, signature 38 m, speed 350 m/s, angle 90 degrees, or radius 250 m, signature 400 m, speed 60 m/s, angle 90 degrees.",
            ));
        }
        if self
            .target_resistances
            .is_some_and(|rs| rs.iter().any(|x| !(0.0..=1.0).contains(x)))
        {
            return Err(EvaluationError::new(
                "invalid_graph_target",
                "metrics.target_resistances",
                "Supply four finite resistance fractions from 0 through 1.",
            ));
        }
        validate_sweep(&self.resistance_sweep, variants)
    }
    fn target_id(&self) -> Option<u32> {
        let t = self.target?;
        match (t.radius_m, t.signature_m, t.speed_m_per_s, t.angle_deg) {
            (25.0, 38.0, 350.0, 90.0) => Some(901_000),
            (250.0, 400.0, 60.0, 90.0) => Some(901_001),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct MissileGraphEvaluation {
    pub x_unit: &'static str,
    pub dps_unit: &'static str,
    pub volley_unit: &'static str,
    pub source_lock_range_m: f64,
    /// Ordered (distance in m, applied DPS, applied volley) after target resistance.
    pub points: Vec<(f64, f64, f64)>,
    /// One curve per resistance_sweep layer. Each (count, DPS, volley) covers
    /// the next count consecutive distances in ranges_m.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub by_resistance: Vec<Vec<(usize, f64, f64)>>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MissileTimeSeries {
    Dps,
    Volley,
    Damage,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MissileTimeGraphRequest {
    pub target: MissileTarget,
    /// EM, thermal, kinetic and explosive resistance fractions.
    pub target_resistances: [f64; 4],
    /// Surface distance in metres. Omit to disable the range cutoff.
    pub distance_m: Option<f64>,
    pub ignore_lock_range: bool,
    #[serde(default = "default_true")]
    pub apply_projected: bool,
    pub series: MissileTimeSeries,
    #[serde(default)]
    pub samples_s: Vec<f64>,
    pub plot_range_s: Option<[f64; 2]>,
}

fn default_true() -> bool {
    true
}

pub(crate) fn missile_web_baseline(fit: &Fit) -> Result<Option<(Fit, usize)>, EvaluationError> {
    let mut webs = fit
        .modules
        .iter()
        .enumerate()
        .filter(|(_, m)| m.type_id == refine_data::WEBIFIER_II);
    let Some((index, module)) = webs.next() else {
        return Ok(None);
    };
    if fit.ship_type_id != refine_data::KESTREL
        || webs.next().is_some()
        || module.slot_index.is_some_and(|slot| slot != 2)
        || !matches!(module.state, None | Some(ModuleState::Active))
        || module.charge_type_id.is_some()
        || module.spool.is_some()
        || module.range_m.is_some()
        || module.mutation.is_some()
    {
        return Err(EvaluationError::new(
            "unsupported_graph_fit",
            format!("fit.modules[{index}]"),
            "Use one active Stasis Webifier II in medium slot 2 of the example Kestrel, replacing Cap Recharger I.",
        ));
    }
    let mut baseline = fit.clone();
    baseline.modules[index].type_id = 1195;
    baseline.modules[index].state = Some(ModuleState::Online);
    Ok(Some((baseline, index)))
}

impl MissileTimeGraphRequest {
    pub(crate) fn range_request(&self) -> MissileGraphRequest {
        MissileGraphRequest {
            target: Some(self.target),
            target_resistances: Some(self.target_resistances),
            resistance_sweep: Vec::new(),
            ranges_m: vec![self.distance_m.unwrap_or_default()],
            ignore_lock_range: self.ignore_lock_range,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), EvaluationError> {
        if self.samples_s.len() > 201 || (self.samples_s.is_empty() && self.plot_range_s.is_none())
        {
            return Err(EvaluationError::new(
                "resource_limit",
                "metrics.samples_s",
                "Supply up to 201 marker times, a plot range, or both.",
            ));
        }
        if self
            .samples_s
            .iter()
            .any(|value| !(0.0..=2500.0).contains(value))
            || self.samples_s.windows(2).any(|pair| pair[0] >= pair[1])
            || self
                .plot_range_s
                .is_some_and(|[a, b]| !(0.0..=2500.0).contains(&a) || !(a..=2500.0).contains(&b))
        {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                "metrics",
                "Use strictly increasing marker times and an ordered plot range from 0 through 2500 seconds.",
            ));
        }
        self.range_request().validate().map_err(|mut issue| {
            issue.field = issue.field.replace("ranges_m", "distance_m");
            issue
        })
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct MissileTimeGraphEvaluation {
    pub source_lock_range_m: f64,
    pub cycle_s: f64,
    pub magazine_cycles: u32,
    pub reload_s: f64,
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    pub markers: Vec<(f64, f64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plot: Option<Vec<(f64, f64)>>,
}

/// Refine applies target resistances to the resolved damage. Keep them out
/// of the fitted inputs, including for a one-distance magazine trace.
#[derive(Serialize)]
pub(crate) struct MissileSetup {
    target_id: TypeId,
    ranges_m: Vec<f64>,
    ignore_lock_range: bool,
    // Only the time graph accepts the fitted web and applies its switch.
    time_projection: Option<bool>,
}

impl MissileGraphRequest {
    pub(crate) fn setup(
        &self,
        time_projection: Option<bool>,
    ) -> Result<MissileSetup, EvaluationError> {
        self.validate()?;
        let target_id = self.target_id().ok_or_else(|| {
            EvaluationError::new(
                "missing_graph_target",
                "metrics.target",
                "Supply or capture one of the two qualified targets.",
            )
        })?;
        if self.target_resistances.is_none() {
            return Err(EvaluationError::new(
                "missing_graph_resistances",
                "metrics.target_resistances",
                "Supply or capture four target resistance fractions.",
            ));
        }
        Ok(MissileSetup {
            target_id,
            ranges_m: self.ranges_m.clone(),
            ignore_lock_range: self.ignore_lock_range,
            time_projection,
        })
    }
}

// No live Refine fit survives preparation. None marks a point outside the lock range.
pub(crate) struct MissileInputs {
    damage: Vec<Option<StatDmgApplied>>,
    magazine: Option<MissileMagazine>,
    lock: f64,
}

impl MissileInputs {
    pub(crate) fn heap_bytes(&self) -> usize {
        self.damage.capacity() * size_of::<Option<StatDmgApplied>>()
    }

    pub(crate) fn render_range(
        &self,
        request: &MissileGraphRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<MissileGraphEvaluation, EvaluationError> {
        let samples = |layer| {
            let resists = missile_resists(layer);
            self.damage.iter().map(move |damage| {
                check_range_cancelled(cancelled)?;
                Ok::<_, EvaluationError>(
                    damage
                        .as_ref()
                        .map_or((0., 0.), |shot| after_resists(shot, resists)),
                )
            })
        };
        let layer = request.target_resistances.expect("resolved target layer");
        let points = request
            .ranges_m
            .iter()
            .zip(samples(layer))
            .map(|(&x, hit)| hit.map(|(dps, volley)| (x, dps, volley)))
            .collect::<Result<_, _>>()?;
        let by_resistance = request
            .resistance_sweep
            .iter()
            .map(|&layer| {
                let values = samples(layer).collect::<Result<Vec<_>, _>>()?;
                Ok::<_, EvaluationError>(
                    values
                        .chunk_by(|a, b| a == b)
                        .map(|run| (run.len(), run[0].0, run[0].1))
                        .collect(),
                )
            })
            .collect::<Result<_, _>>()?;
        Ok(MissileGraphEvaluation {
            x_unit: "m",
            dps_unit: "HP/s",
            volley_unit: "HP",
            source_lock_range_m: self.lock,
            points,
            by_resistance,
        })
    }

    pub(crate) fn render_time(
        &self,
        request: &MissileTimeGraphRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<MissileTimeGraphEvaluation, EvaluationError> {
        let magazine = self.magazine.expect("time graphs prepare the magazine");
        let resists = missile_resists(request.target_resistances);
        let volley = self.damage[0]
            .as_ref()
            .map_or(0., |shot| after_resists(shot, resists).1);
        let y_unit = match request.series {
            MissileTimeSeries::Dps => "HP/s",
            MissileTimeSeries::Volley | MissileTimeSeries::Damage => "HP",
        };
        let graph = missile_damage_time_graph(
            magazine,
            volley,
            request.series,
            &request.samples_s,
            request.plot_range_s,
            cancelled,
        )
        .map_err(|failure| {
            let (code, detail) = match failure {
                TimeGraphError::Cancelled => {
                    ("cancelled", "Missile time graph evaluation was cancelled.")
                }
                TimeGraphError::PointLimit => {
                    ("resource_limit", "The magazine generates too many events.")
                }
                TimeGraphError::InvalidInput => (
                    "refine_engine_error",
                    "The fitted missile magazine could not be sampled.",
                ),
            };
            EvaluationError::new(code, "metrics", detail)
        })?;
        Ok(MissileTimeGraphEvaluation {
            source_lock_range_m: self.lock,
            cycle_s: magazine.cycle_s,
            magazine_cycles: magazine.cycles,
            reload_s: magazine.reload_s,
            x_unit: "s",
            y_unit,
            markers: graph.markers,
            plot: graph.plot,
        })
    }
}

pub(crate) struct MissileGraphEvaluator {
    source: crate::refine_data::FittingSource,
    skills: Vec<u32>,
}

struct AppliedMissiles {
    sol: SolOwned,
    fit_id: FitId,
    launchers: Vec<ItemId>,
    web: Option<ItemId>,
    lock: f64,
}

impl AppliedMissiles {
    fn add_projections(&mut self, target: &ItemId) -> Result<(), EvaluationError> {
        for id in &self.launchers {
            self.sol
                .get_module(id)
                .map_err(|e| missile_engine_error(&e))?
                .add_proj(target)
                .map_err(|e| missile_engine_error(&e))?;
        }
        Ok(())
    }

    fn set_range(&mut self, target: &ItemId, distance: f64) -> Result<(), EvaluationError> {
        let range = PValue::from_f64_checked(distance).map_err(|e| missile_engine_error(&e))?;
        if let Some(web) = &self.web {
            self.sol
                .get_module(web)
                .map_err(|e| missile_engine_error(&e))?
                .add_proj(target)
                .map_err(|e| missile_engine_error(&e))?
                .set_range(range);
        }
        for id in &self.launchers {
            self.sol
                .get_module(id)
                .map_err(|e| missile_engine_error(&e))?
                .get_proj(target)
                .map_err(|e| missile_engine_error(&e))?
                .set_range(range);
        }
        Ok(())
    }

    fn damage(&mut self, target: &ItemId) -> Result<StatDmgApplied, EvaluationError> {
        self.sol
            .get_fit(&self.fit_id)
            .map_err(|e| missile_engine_error(&e))?
            .stats()
            .get_stat_dmg_applied(
                Default::default(),
                Default::default(),
                StatCritOptions::Exclude,
                target,
            )
            .map_err(|e| missile_engine_error(&e))
    }

    fn magazine(&mut self) -> Result<MissileMagazine, EvaluationError> {
        self.sol
            .get_module(&self.launchers[0])
            .map_err(|e| missile_engine_error(&e))?
            .get_pyfa_missile_magazine()
            .ok_or_else(|| {
                EvaluationError::new(
                    "unsupported_graph_fit",
                    "fit.modules",
                    "The launchers must have a repeating, fully charged missile magazine.",
                )
            })
    }
}

fn components(entry: &refine_core::stats::StatDmgEntryApplied) -> [f64; 5] {
    [
        entry.em,
        entry.thermal,
        entry.kinetic,
        entry.explosive,
        entry.breacher,
    ]
    .map(PValue::into_f64)
}

fn after_resists(shot: &StatDmgApplied, resists: StatResistsLayer) -> (f64, f64) {
    let result = shot.after_target_resists(resists);
    (
        components(&result.dps).into_iter().sum(),
        components(&result.volley).into_iter().sum(),
    )
}

fn check_range_cancelled(cancelled: &dyn Fn() -> bool) -> Result<(), EvaluationError> {
    if cancelled() {
        return Err(EvaluationError::new(
            "cancelled",
            "metrics",
            "Missile graph evaluation was cancelled.",
        ));
    }
    Ok(())
}

fn missile_engine_error(error: &dyn std::fmt::Display) -> EvaluationError {
    EvaluationError::new("refine_engine_error", "metrics", error.to_string())
}

fn movement(angle: f64, speed: f64) -> Movement {
    Movement {
        direction: Direction {
            azimuth: Value::from_f64_checked(angle).unwrap(),
            elevation: Value::default(),
        },
        speed: PValue::from_f64_checked(speed).unwrap(),
    }
}

fn origin() -> Coordinates {
    Coordinates::new(Value::default(), Value::default(), Value::default())
}

fn missile_resists(fractions: [f64; 4]) -> StatResistsLayer {
    let [em, thermal, kinetic, explosive] = fractions.map(UnitInterval::from_f64_clamped);
    StatResistsLayer {
        em,
        thermal,
        kinetic,
        explosive,
    }
}

impl MissileGraphEvaluator {
    pub(crate) fn from_verified(db: &refine_data::Snapshot) -> Result<Self, CatalogError> {
        let prepared = refine_data::prepare_missile_graph(db)?;
        Ok(Self {
            source: prepared.source,
            skills: prepared.skills,
        })
    }

    pub(crate) fn from_verified_t2(db: &refine_data::Snapshot) -> Result<Self, CatalogError> {
        let prepared = refine_data::prepare_t2_crossover(db)?;
        Ok(Self {
            source: prepared.source,
            skills: prepared.skills,
        })
    }

    pub(crate) fn prepare(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        setup: MissileSetup,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<MissileInputs, EvaluationError> {
        let mut applied = self.prepare_launchers(fit, scenario, setup.time_projection)?;
        let target = applied
            .sol
            .add_fit()
            .set_ship(
                refine_data::item_id(setup.target_id),
                Some(origin()),
                Some(movement(90.0, 1.0)),
            )
            .get_item_id();
        applied.add_projections(&target)?;
        let mut damage = Vec::with_capacity(setup.ranges_m.len());
        for distance in setup.ranges_m {
            check_range_cancelled(cancelled)?;
            let normalized = distance / 1000.0 * 1000.0;
            if !setup.ignore_lock_range && normalized > applied.lock {
                damage.push(None);
                continue;
            }
            applied.set_range(&target, normalized)?;
            damage.push(Some(applied.damage(&target)?));
        }
        let magazine = setup
            .time_projection
            .is_some()
            .then(|| applied.magazine())
            .transpose()?;
        Ok(MissileInputs {
            damage,
            magazine,
            lock: applied.lock,
        })
    }

    fn prepare_launchers(
        &self,
        fit: &Fit,
        scenario: &Scenario,
        time_projection: Option<bool>,
    ) -> Result<AppliedMissiles, EvaluationError> {
        if let Some((index, _)) = fit
            .modules
            .iter()
            .enumerate()
            .find(|(_, module)| module.type_id == 499 && module.charge_type_id != Some(210))
        {
            return Err(EvaluationError::new(
                "unsupported_graph_fit",
                format!("fit.modules[{index}].charge_type_id"),
                "Load Scourge Light Missile (type 210) in each launcher for the qualified applied missile graph.",
            ));
        }
        let web_baseline = if time_projection.is_some() {
            missile_web_baseline(fit)?
        } else {
            None
        };
        let checked = web_baseline.as_ref().map_or(fit, |(baseline, _)| baseline);
        crate::refine_scenario::check_scope(checked, scenario, true).map_err(|e| {
            EvaluationError::new("unsupported_graph_fit", e.field, "Use the original Kestrel missile fit with active launchers, afterburner and shield booster, All 5, high security, fit implants, reload off, and no projected effects.")
        })?;
        if scenario.pilot.default_skill_level != 5 {
            return Err(EvaluationError::new(
                "unsupported_graph_pilot",
                "pilots",
                "Use All 5 for the qualified applied missile graph.",
            ));
        }
        if let Some((index, module)) =
            fit.modules.iter().enumerate().find(|(_, m)| {
                matches!(m.type_id, 439 | 399) && m.state == Some(ModuleState::Online)
            })
        {
            let detail = if module.type_id == 439 {
                "The afterburner must be active."
            } else {
                "The shield booster must be active."
            };
            return Err(EvaluationError::new(
                "unsupported_graph_fit",
                format!("fit.modules[{index}].state"),
                detail,
            ));
        }
        let mut sol = self.source.compatible();
        sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
        let mut src = sol.add_fit();
        let source_id = src
            .set_ship(refine_data::item_id(fit.ship_type_id), None, None)
            .get_item_id();
        for &skill in &self.skills {
            src.add_skill(
                refine_data::item_id(skill),
                SkillLevel::from_i32_checked(5).unwrap(),
            )
            .map_err(|e| missile_engine_error(&e))?;
        }
        let mut occupied = BTreeSet::<(Slot, u32)>::new();
        let mut launchers = Vec::with_capacity(4);
        let mut web = None;
        for (i, module) in fit.modules.iter().enumerate() {
            let is_web = web_baseline.as_ref().is_some_and(|(_, index)| *index == i);
            let support = is_web.then_some(refine_data::CatalogModule {
                rack: 13,
                active: true,
            });
            let (_, id) = add_module(&mut src, i, module, &mut occupied, false, false, support)?;
            if is_web && time_projection == Some(true) {
                web = Some(id);
            }
            if module.type_id == 499 {
                launchers.push(id);
            }
        }
        if launchers.len() != 4 {
            return Err(EvaluationError::new(
                "unsupported_graph_fit",
                "fit.modules",
                "Exactly four active launchers are required.",
            ));
        }
        let fit_id = src.get_fit_id();
        let max_speed = src
            .stats()
            .get_stat_speed()
            .map_err(|e| missile_engine_error(&e))?
            .into_f64();
        let lock = src
            .stats()
            .get_stat_lock_range()
            .map_err(|e| missile_engine_error(&e))?
            .into_f64();
        let mut source = sol
            .get_ship(&source_id)
            .map_err(|e| missile_engine_error(&e))?;
        source.set_coordinates(origin());
        source.set_movement(movement(25.0, 120.0 / max_speed));
        Ok(AppliedMissiles {
            sol,
            fit_id,
            launchers,
            web,
            lock,
        })
    }
}
