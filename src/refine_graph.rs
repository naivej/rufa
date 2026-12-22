//! Samples of Pyfa's shield and capacitor graphs.
use crate::{
    EvaluationError,
    capacitor_plot::{SimulatedCapacitorGraph, SimulatedCapacitorPlotError},
};
use refine_core::{
    Fit, ItemCommon, OptionExt, UnitInterval,
    pyfa_graph::PassiveChargeSample,
    stats::StatCapSimTraceRequest,
    stats::{StatCapDeltaRegen, StatCapDeltaSrcKinds},
};
use serde::{Deserialize, Serialize};

/// The five series in Pyfa's Mobility graph.
#[cfg(feature = "mcp-preview")]
#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MobilitySeries {
    Speed,
    Distance,
    Momentum,
    BumpSpeed,
    BumpDistance,
}

#[cfg(feature = "mcp-preview")]
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobilityGraphRequest {
    pub series: MobilitySeries,
    /// 1–201 strictly increasing times from 0 through 3600 seconds.
    pub samples_s: Vec<f64>,
    /// Bump target mass in kg. Defaults to 1,300,000,000 kg. It must remain finite through Pyfa's million-kg conversion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_mass_kg: Option<f64>,
    /// Bump distance target inertia. Defaults to 0.015.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_inertia: Option<f64>,
}

#[cfg(feature = "mcp-preview")]
impl MobilityGraphRequest {
    pub(crate) fn resolved_targets(&self) -> Self {
        let mut resolved = self.clone();
        if matches!(
            self.series,
            MobilitySeries::BumpSpeed | MobilitySeries::BumpDistance
        ) {
            resolved.target_mass_kg =
                Some(self.target_mass_kg.unwrap_or(1_300_000_000.0) / 1e6 * 1e6);
        }
        if matches!(self.series, MobilitySeries::BumpDistance) {
            resolved.target_inertia = Some(self.target_inertia.unwrap_or(0.015));
        }
        resolved
    }

    pub fn validate(&self) -> Result<(), EvaluationError> {
        if self.samples_s.is_empty() || self.samples_s.len() > 201 {
            return Err(EvaluationError::new(
                "resource_limit",
                "metrics.mobility_graph.samples_s",
                "Supply 1 through 201 time samples.",
            ));
        }
        if self.samples_s.iter().any(|x| !(0.0..=3600.0).contains(x))
            || self.samples_s.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                "metrics.mobility_graph.samples_s",
                "Supply finite, strictly increasing times from 0 through 3600 seconds.",
            ));
        }
        if self
            .target_mass_kg
            .is_some_and(|x| !x.is_finite() || x < 0.0)
            || self
                .target_inertia
                .is_some_and(|x| !x.is_finite() || x < 0.0)
        {
            return Err(EvaluationError::new(
                "invalid_graph_target",
                "metrics.mobility_graph",
                "Target mass and inertia must be finite and nonnegative.",
            ));
        }
        if self
            .target_mass_kg
            .is_some_and(|mass| !(mass / 1e6 * 1e6).is_finite())
        {
            return Err(EvaluationError::new(
                "invalid_graph_target",
                "metrics.mobility_graph.target_mass_kg",
                "Target mass becomes non-finite when converted through Pyfa's million-kilogram input.",
            ));
        }
        if self.target_mass_kg.is_some()
            && !matches!(
                self.series,
                MobilitySeries::BumpSpeed | MobilitySeries::BumpDistance
            )
            || self.target_inertia.is_some() && !matches!(self.series, MobilitySeries::BumpDistance)
        {
            return Err(EvaluationError::new(
                "invalid_graph_target",
                "metrics.mobility_graph",
                "Target mass is for bump series; target inertia is for bump distance.",
            ));
        }
        Ok(())
    }
}

#[cfg(feature = "mcp-preview")]
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct MobilityGraphEvaluation {
    pub series: MobilitySeries,
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    pub max_speed_m_per_s: f64,
    pub mass_kg: f64,
    pub inertia: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_mass_kg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_inertia: Option<f64>,
    pub points: Vec<(f64, f64)>,
}

#[cfg(feature = "mcp-preview")]
#[derive(Clone, Copy, Serialize)]
pub(crate) enum NavigationKind {
    Mobility,
    Lock,
    Warp,
}

// Keep fitted scalars only. A plot or marker request never retains a Refine solar system.
#[cfg(feature = "mcp-preview")]
pub(crate) enum Navigation {
    Mobility(FittedMobility),
    Lock { scan: f64 },
    Warp(FittedWarp),
}

#[cfg(feature = "mcp-preview")]
pub(crate) struct FittedMobility {
    pub(crate) speed: f64,
    pub(crate) mass: f64,
    pub(crate) inertia: f64,
}

#[cfg(feature = "mcp-preview")]
pub(crate) struct FittedWarp {
    warp_speed: f64,
    max_range_m: f64,
    subwarp: f64,
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn navigation(
    fit: &mut Fit<'_>,
    kind: NavigationKind,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Navigation, EvaluationError> {
    match kind {
        NavigationKind::Mobility => measure_mobility(fit),
        NavigationKind::Lock => measure_lock(fit),
        NavigationKind::Warp => measure_warp(fit, is_cancelled),
    }
}

#[cfg(feature = "mcp-preview")]
fn measure_mobility(fit: &mut Fit<'_>) -> Result<Navigation, EvaluationError> {
    let speed = fit
        .stats()
        .get_stat_speed()
        .map_err(graph_error)?
        .into_f64();
    let mass = fit
        .stats()
        .get_stat_mass(refine_core::stats::StatCtlAffectors::Unmodified)
        .map_err(graph_error)?
        .into_f64();
    let inertia = fit
        .get_ship()
        .ok_or_else(|| graph_error("Refine supplied no ship"))?
        .get_attr(&crate::refine_data::aid(70))
        .map_err(graph_error)?
        .modified
        .into_f64();
    Ok(Navigation::Mobility(FittedMobility {
        speed,
        mass,
        inertia,
    }))
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn render_mobility(
    fitted: &FittedMobility,
    request: &MobilityGraphRequest,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<MobilityGraphEvaluation, EvaluationError> {
    let FittedMobility {
        speed,
        mass,
        inertia,
    } = *fitted;
    use refine_core::pyfa_graph::{BumpSample, MotionSample};
    let target_mass = matches!(
        request.series,
        MobilitySeries::BumpSpeed | MobilitySeries::BumpDistance
    )
    .then_some(request.target_mass_kg.unwrap_or(1_300_000_000.0) / 1e6 * 1e6);
    let target_inertia = matches!(request.series, MobilitySeries::BumpDistance)
        .then_some(request.target_inertia.unwrap_or(0.015));
    let unit = match request.series {
        MobilitySeries::Speed | MobilitySeries::BumpSpeed => "m/s",
        MobilitySeries::Distance | MobilitySeries::BumpDistance => "m",
        MobilitySeries::Momentum => "kg*m/s",
    };
    let points =
        sample_points(&request.samples_s, is_cancelled, |seconds| {
            let sample = MotionSample::at(seconds, speed, mass, inertia)
                .ok_or_else(|| graph_error("Invalid Mobility inputs"))?;
            Ok(match request.series {
                MobilitySeries::Speed => sample.speed_m_per_s,
                MobilitySeries::Distance => sample.distance_m,
                MobilitySeries::Momentum => sample.momentum_kg_m_per_s,
                MobilitySeries::BumpSpeed | MobilitySeries::BumpDistance => {
                    let bump = BumpSample::at(
                    sample.speed_m_per_s,
                    mass,
                    target_mass.expect("validated bump"),
                    target_inertia.unwrap_or(0.0),
                )
                .ok_or_else(|| EvaluationError::new(
                    "invalid_graph_target", "metrics.mobility_graph",
                    format!("Bump target values produce a non-finite result at {seconds} seconds."),
                ))?;
                    if matches!(request.series, MobilitySeries::BumpSpeed) {
                        bump.target_speed_m_per_s
                    } else {
                        bump.target_distance_m
                    }
                }
            })
        })?;
    Ok(MobilityGraphEvaluation {
        series: request.series,
        x_unit: "s",
        y_unit: unit,
        max_speed_m_per_s: speed,
        mass_kg: mass,
        inertia,
        target_mass_kg: target_mass,
        target_inertia,
        points,
    })
}

/// Electronic Warfare Stats graph series for the qualified Kestrel.
#[cfg(feature = "mcp-preview")]
#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EwarGraphSeries {
    Web,
    Neutralizer,
    LockRangeDamp,
    /// Sum the strongest racial sensor strength of each active ECM module.
    EcmStrength,
    /// Turret optimal-range reduction from fitted tracking disruptors.
    TrackingDisruptorOptimal,
    /// Missile flight-range reduction from fitted guidance disruptors.
    GuidanceDisruptorRange,
    /// Signature-radius increase from fitted target painters.
    TargetPainterStrength,
}

#[cfg(feature = "mcp-preview")]
impl EwarGraphSeries {
    pub(crate) fn for_module(type_id: crate::TypeId) -> Option<Self> {
        [
            Self::Web,
            Self::Neutralizer,
            Self::LockRangeDamp,
            Self::EcmStrength,
            Self::TrackingDisruptorOptimal,
            Self::GuidanceDisruptorRange,
            Self::TargetPainterStrength,
        ]
        .into_iter()
        .find(|series| series.module_type_id() == type_id)
    }

    pub(crate) fn module_type_id(self) -> crate::TypeId {
        match self {
            Self::Web => 527,
            Self::Neutralizer => 12267,
            Self::LockRangeDamp => 1969,
            Self::EcmStrength => 2575,
            Self::TrackingDisruptorOptimal => 2109,
            Self::GuidanceDisruptorRange => 37546,
            Self::TargetPainterStrength => 19806,
        }
    }

    pub(crate) fn required_charge(self) -> Option<crate::TypeId> {
        match self {
            Self::LockRangeDamp => Some(29015),
            Self::TrackingDisruptorOptimal => Some(29005),
            Self::GuidanceDisruptorRange => Some(40334),
            _ => None,
        }
    }

    pub(crate) fn charge_requirement(self) -> &'static str {
        match self {
            Self::LockRangeDamp => "Load Targeting Range Dampening Script 29015.",
            Self::TrackingDisruptorOptimal => "Load Optimal Range Disruption Script 29005.",
            Self::GuidanceDisruptorRange => "Load Missile Range Disruption Script 40334.",
            _ => "This EWAR module takes no charge.",
        }
    }

    pub(crate) fn catalog_module(self) -> crate::refine_data::CatalogModule {
        crate::refine_data::CatalogModule {
            rack: if matches!(self, Self::Neutralizer) {
                12
            } else {
                13
            },
            active: true,
        }
    }

    pub(crate) fn bonus_skill(self) -> Option<crate::TypeId> {
        match self {
            Self::EcmStrength => Some(19761), // Signal Dispersion
            Self::TrackingDisruptorOptimal | Self::GuidanceDisruptorRange => {
                Some(19767) // Weapon Destabilization
            }
            Self::TargetPainterStrength => Some(19922), // Signature Focusing
            _ => None,
        }
    }
}

#[cfg(feature = "mcp-preview")]
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EwarGraphRequest {
    pub series: EwarGraphSeries,
    /// 1–201 strictly increasing distances in meters. Lock range damp accepts 0 through 400000, target painter strength through 500000, and the other series through 300000.
    pub ranges_m: Vec<f64>,
    /// Fraction of EWAR strength resisted by the target, from 0 through 1.
    pub target_resistance: f64,
    pub ignore_lock_range: bool,
}

#[cfg(feature = "mcp-preview")]
impl EwarGraphRequest {
    pub fn validate(&self) -> Result<(), EvaluationError> {
        if self.ranges_m.is_empty() || self.ranges_m.len() > 201 {
            return Err(EvaluationError::new(
                "resource_limit",
                "metrics.ewar_graph.ranges_m",
                "Supply 1 through 201 distances.",
            ));
        }
        let max_range = match self.series {
            EwarGraphSeries::LockRangeDamp => 400000.0,
            EwarGraphSeries::TargetPainterStrength => 500000.0,
            _ => 300000.0,
        };
        if self.ranges_m.iter().any(|x| !(0.0..=max_range).contains(x))
            || self.ranges_m.windows(2).any(|p| p[0] >= p[1])
        {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                "metrics.ewar_graph.ranges_m",
                format!(
                    "Supply finite, strictly increasing distances from 0 through {max_range} m for this series."
                ),
            ));
        }
        if !(0.0..=1.0).contains(&self.target_resistance) {
            return Err(EvaluationError::new(
                "invalid_graph_target",
                "metrics.ewar_graph.target_resistance",
                "Supply finite resistance from 0 through 1.",
            ));
        }
        Ok(())
    }
}

#[cfg(feature = "mcp-preview")]
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct EwarGraphEvaluation {
    pub series: EwarGraphSeries,
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    pub source_lock_range_m: f64,
    pub points: Vec<(f64, f64)>,
}

#[cfg(feature = "mcp-preview")]
pub(crate) struct FittedEwar {
    lock_range_m: f64,
    sources: [refine_core::pyfa_graph::PyfaEwarSource; 2],
    flight_time_sources: [refine_core::pyfa_graph::PyfaEwarSource; 2],
    count: usize,
}

#[cfg(feature = "mcp-preview")]
impl FittedEwar {
    pub(crate) fn measure(
        fit: &mut Fit<'_>,
        series: EwarGraphSeries,
    ) -> Result<Self, EvaluationError> {
        use crate::refine_data::{aid, item_id};
        use EwarGraphSeries::*;
        use refine_core::pyfa_graph::PyfaEwarSource;
        use refine_core::{Lender, ModuleRack, ModuleState};

        let invalid_source = || graph_error("Could not resolve native EWAR source attributes");
        let lock_range_m = fit
            .stats()
            .get_stat_lock_range()
            .map_err(|_| invalid_source())?
            .into_f64();
        let rack = if matches!(series, Neutralizer) {
            ModuleRack::High
        } else {
            ModuleRack::Mid
        };
        let module_type = item_id(series.module_type_id());
        let blank = PyfaEwarSource {
            optimal_m: 0.0,
            falloff_m: 0.0,
            strength: 0.0,
            cycle_s: 1.0,
        };
        let mut sources = [blank; 2];
        let mut flight_time_sources = [blank; 2];
        let mut count = 0;
        let mut modules = fit.iter_modules(rack);
        while let Some(mut module) = modules.next() {
            if module.get_type_id() != module_type {
                return Err(invalid_source());
            }
            if module.get_state() != ModuleState::Active {
                continue;
            }
            let slot = sources.get_mut(count).ok_or_else(invalid_source)?;
            let mut attr = |id| {
                module
                    .get_attr(&aid(id))
                    .map(|v| v.modified.into_f64())
                    .map_err(|_| invalid_source())
            };
            let strength = match series {
                Web => attr(20)?,
                LockRangeDamp => attr(309)?,
                Neutralizer => attr(97)?,
                EcmStrength => attr(238)?.max(attr(239)?).max(attr(240)?).max(attr(241)?),
                TrackingDisruptorOptimal => attr(351)?,
                GuidanceDisruptorRange => attr(547)?,
                TargetPainterStrength => attr(554)?,
            };
            *slot = PyfaEwarSource {
                optimal_m: attr(54)?,
                falloff_m: attr(2044)?,
                strength,
                cycle_s: if matches!(series, Neutralizer) {
                    attr(73)? / 1000.0
                } else {
                    1.0
                },
            };
            if matches!(series, GuidanceDisruptorRange) {
                flight_time_sources[count] = PyfaEwarSource {
                    strength: attr(596)?,
                    ..*slot
                };
            }
            count += 1;
        }
        Ok(Self {
            lock_range_m,
            sources,
            flight_time_sources,
            count,
        })
    }

    pub(crate) fn sample(
        &self,
        request: &EwarGraphRequest,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<EwarGraphEvaluation, EvaluationError> {
        use EwarGraphSeries::*;
        use refine_core::pyfa_graph::{
            PyfaEwarSource, pyfa_ewar_neut_gj_per_s, pyfa_ewar_web_percentage,
        };
        let count = self.count;
        let lock_range_m = self.lock_range_m;
        let sources = &self.sources[..count];
        let flight_time_sources = &self.flight_time_sources[..count];
        let points = sample_points(&request.ranges_m, is_cancelled, |distance| {
            let sample = |sampler: fn(&[PyfaEwarSource], f64, f64, bool, f64) -> Option<f64>,
                          sources| {
                sampler(
                    sources,
                    distance,
                    lock_range_m,
                    request.ignore_lock_range,
                    request.target_resistance,
                )
                .ok_or_else(|| graph_error("Invalid EWAR graph source or result"))
            };
            match request.series {
                Web | LockRangeDamp | TrackingDisruptorOptimal => {
                    sample(pyfa_ewar_web_percentage, sources)
                }
                // With a unit cycle the additive sampler applies only distance and resistance.
                Neutralizer | EcmStrength => sample(pyfa_ewar_neut_gj_per_s, sources),
                GuidanceDisruptorRange => {
                    let velocity = 1.0 - sample(pyfa_ewar_web_percentage, sources)? / 100.0;
                    let time = 1.0 - sample(pyfa_ewar_web_percentage, flight_time_sources)? / 100.0;
                    Ok((1.0 - velocity * time) * 100.0)
                }
                TargetPainterStrength => {
                    let mut multipliers = [1.0; 2];
                    for (factor, source) in multipliers.iter_mut().zip(sources) {
                        *factor +=
                            sample(pyfa_ewar_neut_gj_per_s, std::slice::from_ref(source))? / 100.0;
                    }
                    Ok(
                        (crate::evaluation::stacking_multiplier(&mut multipliers[..count]) - 1.0)
                            * 100.0,
                    )
                }
            }
        })?;
        Ok(EwarGraphEvaluation {
            series: request.series,
            x_unit: "m",
            y_unit: match request.series {
                Neutralizer => "GJ/s",
                EcmStrength => "strength",
                _ => "%",
            },
            source_lock_range_m: lock_range_m,
            points,
        })
    }
}

/// Registered ECM Burst + Scanres Damps axes for the no-drone Kestrel.
#[cfg(feature = "mcp-preview")]
#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EcmBurstGraphSeries {
    LockTimeByScanResolution,
    LockUptimeByScanResolution,
    DamageByScanResolution,
    DamageByEnemyDps,
}

#[cfg(feature = "mcp-preview")]
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EcmBurstGraphRequest {
    pub series: EcmBurstGraphSeries,
    /// 1–201 increasing enemy scan resolutions (1–1000 mm), or enemy damage rates (1–600 HP/s).
    pub samples: Vec<f64>,
    /// Apply fitted dampeners to the curve (default true). source_scan_resolution_multiplier always reports the fitted strength.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apply_damps: Option<bool>,
    /// Enemy DPS for scan-resolution series. Defaults to 200.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enemy_dps: Option<f64>,
    /// Enemy scan resolution for the DPS series. Defaults to 700 mm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enemy_scan_resolution_mm: Option<f64>,
    /// Damage uptime adjustment in seconds. Defaults to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uptime_adjustment_s: Option<f64>,
    /// Maximum damage cycles. Defaults to 3.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_cycles: Option<u32>,
}
#[cfg(feature = "mcp-preview")]
impl EcmBurstGraphRequest {
    pub fn validate(&self) -> Result<(), EvaluationError> {
        for (valid, field, detail) in [
            (
                (1.0..=600.0).contains(&self.enemy_dps.unwrap_or(200.0)),
                "enemy_dps",
                "Use enemy DPS from 1 through 600.",
            ),
            (
                (1.0..=1000.0).contains(&self.enemy_scan_resolution_mm.unwrap_or(700.0)),
                "enemy_scan_resolution_mm",
                "Use enemy scan resolution from 1 through 1000 mm.",
            ),
            (
                (0.0..=30.0).contains(&self.uptime_adjustment_s.unwrap_or(1.0)),
                "uptime_adjustment_s",
                "Use an uptime adjustment from 0 through 30 seconds.",
            ),
            (
                (1..=64).contains(&self.max_cycles.unwrap_or(3)),
                "max_cycles",
                "Use 1 through 64 cycles.",
            ),
        ] {
            if !valid {
                return Err(EvaluationError::new(
                    "invalid_graph_settings",
                    format!("metrics.ecm_burst_graph.{field}"),
                    detail,
                ));
            }
        }
        let field = "metrics.ecm_burst_graph.samples";
        if self.samples.is_empty() || self.samples.len() > 201 {
            return Err(EvaluationError::new(
                "resource_limit",
                field,
                "Supply 1 through 201 samples.",
            ));
        }
        let max = if matches!(self.series, EcmBurstGraphSeries::DamageByEnemyDps) {
            600.0
        } else {
            1000.0
        };
        if self.samples.iter().any(|x| !(1.0..=max).contains(x))
            || self.samples.windows(2).any(|p| p[0] >= p[1])
        {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                field,
                format!(
                    "Supply finite, strictly increasing samples from 1 through {max} for this series."
                ),
            ));
        }
        Ok(())
    }
}

#[cfg(feature = "mcp-preview")]
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct EcmBurstGraphEvaluation {
    pub series: EcmBurstGraphSeries,
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    pub source_signature_m: f64,
    pub source_ehp: f64,
    pub source_weapon_dps: f64,
    /// Multiplier from active scripted dampeners, independent of the graph toggle.
    pub source_scan_resolution_multiplier: f64,
    /// Multiplier used for the curve, 1 when Apply Damps is off.
    pub effective_scan_resolution_multiplier: f64,
    pub apply_damps: bool,
    pub enemy_dps: f64,
    pub enemy_scan_resolution_mm: f64,
    pub uptime_adjustment_s: f64,
    pub max_cycles: u32,
    pub points: Vec<(f64, f64)>,
}

#[cfg(feature = "mcp-preview")]
pub(crate) struct FittedBurst {
    signature: f64,
    ehp: f64,
    weapon_dps: f64,
    source_multiplier: f64,
}

#[cfg(feature = "mcp-preview")]
impl FittedBurst {
    pub(crate) fn measure(fit: &mut Fit<'_>) -> Result<Self, EvaluationError> {
        use refine_core::stats::StatCritOptions;
        let mut strengths = Vec::new();
        {
            use refine_core::{Lender, ModuleRack, ModuleState};
            let mut modules = fit.iter_modules(ModuleRack::Mid);
            while let Some(mut module) = modules.next() {
                if module.get_type_id() == crate::refine_data::item_id(1969)
                    && module.get_state() == ModuleState::Active
                {
                    strengths.push(
                        module
                            .get_attr(&crate::refine_data::aid(566))
                            .map_err(graph_error)?
                            .modified
                            .into_f64(),
                    );
                }
            }
        }
        let source_multiplier = refine_core::pyfa_graph::pyfa_ewar_multiplier(&strengths)
            .ok_or_else(|| graph_error("Invalid dampener strength"))?;
        let mut stats = fit.stats();
        let signature = stats.get_stat_sig_radius().map_err(graph_error)?.into_f64();
        let damage = stats.get_stat_dmg(
            Default::default(),
            Default::default(),
            StatCritOptions::Exclude,
        );
        let weapon_dps = crate::refine_evaluation::paper_damage(&damage.dps).total;
        let damage_profile = crate::refine_tank::damage_profile([25.0; 4])?;
        let layers = stats
            .get_stat_ehp(Some(damage_profile))
            .map_err(graph_error)?;
        let layer = |hp: Option<refine_core::stats::StatEhpLayer>| {
            hp.map(|layer| layer.buffer.into_f64())
                .ok_or_else(|| graph_error("Missing source effective HP"))
        };
        let ehp = layer(layers.shield)? + layer(layers.armor)? + layer(layers.hull)?;
        Ok(Self {
            signature,
            ehp,
            weapon_dps,
            source_multiplier,
        })
    }

    pub(crate) fn sample(
        &self,
        request: &EcmBurstGraphRequest,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<EcmBurstGraphEvaluation, EvaluationError> {
        use EcmBurstGraphSeries::*;
        use refine_core::pyfa_graph::EcmBurstScenario;
        let Self {
            signature,
            ehp,
            weapon_dps,
            source_multiplier,
        } = *self;
        let apply_damps = request.apply_damps.unwrap_or(true);
        let multiplier = if apply_damps { source_multiplier } else { 1.0 };
        let scenario = EcmBurstScenario {
            source_signature_m: signature,
            source_ehp: ehp,
            source_weapon_dps: weapon_dps,
            source_drone_dps: 0.0,
            opponent_scan_resolution_mm: request.enemy_scan_resolution_mm.unwrap_or(700.0),
            opponent_scan_resolution_multiplier: multiplier,
            opponent_dps: request.enemy_dps.unwrap_or(200.0),
            uptime_adjustment_s: request.uptime_adjustment_s.unwrap_or(1.0),
            max_cycles: request.max_cycles.unwrap_or(3),
        };
        let points = sample_points(&request.samples, is_cancelled, |x| {
            let mut inputs = scenario;
            match request.series {
                DamageByEnemyDps => inputs.opponent_dps = x,
                _ => inputs.opponent_scan_resolution_mm = x,
            }
            let result = inputs
                .sample()
                .ok_or_else(|| graph_error("Could not resolve native ECM Burst sample"))?;
            Ok(match request.series {
                LockTimeByScanResolution => result.opponent_lock_time_s,
                LockUptimeByScanResolution => result.opponent_lock_uptime_s,
                DamageByScanResolution | DamageByEnemyDps => result.inflicted_damage_hp,
            })
        })?;
        let (x_unit, y_unit) = match request.series {
            DamageByEnemyDps => ("HP/s", "HP"),
            DamageByScanResolution => ("mm", "HP"),
            LockTimeByScanResolution | LockUptimeByScanResolution => ("mm", "s"),
        };
        Ok(EcmBurstGraphEvaluation {
            series: request.series,
            x_unit,
            y_unit,
            source_signature_m: signature,
            source_ehp: ehp,
            source_weapon_dps: weapon_dps,
            source_scan_resolution_multiplier: source_multiplier,
            effective_scan_resolution_multiplier: multiplier,
            apply_damps,
            enemy_dps: request.enemy_dps.unwrap_or(200.0),
            enemy_scan_resolution_mm: request.enemy_scan_resolution_mm.unwrap_or(700.0),
            uptime_adjustment_s: request.uptime_adjustment_s.unwrap_or(1.0),
            max_cycles: request.max_cycles.unwrap_or(3),
            points,
        })
    }
}

/// Target signature samples for the Lock Time graph.
#[cfg(feature = "mcp-preview")]
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LockGraphRequest {
    /// One to 201 finite, strictly increasing target signatures, in meters, at least 1 m.
    pub signatures_m: Vec<f64>,
}

#[cfg(feature = "mcp-preview")]
impl LockGraphRequest {
    pub fn validate(&self) -> Result<(), EvaluationError> {
        if self.signatures_m.is_empty() || self.signatures_m.len() > 201 {
            return Err(EvaluationError::new(
                "resource_limit",
                "metrics.lock_graph.signatures_m",
                "Supply 1 through 201 signatures.",
            ));
        }
        if self.signatures_m.iter().any(|x| !x.is_finite() || *x < 1.0)
            || self.signatures_m.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                "metrics.lock_graph.signatures_m",
                "Supply finite, strictly increasing target signatures of at least 1 meter.",
            ));
        }
        Ok(())
    }
}

#[cfg(feature = "mcp-preview")]
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct LockGraphEvaluation {
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    pub scan_resolution_mm: f64,
    pub points: Vec<(f64, f64)>,
}

#[cfg(feature = "mcp-preview")]
fn measure_lock(fit: &mut Fit<'_>) -> Result<Navigation, EvaluationError> {
    let scan = fit
        .stats()
        .get_stat_scan_res()
        .map_err(graph_error)?
        .into_f64();
    if !scan.is_finite() || scan <= 0.0 {
        return Err(graph_error("Qualified fit has no positive scan resolution"));
    }
    Ok(Navigation::Lock { scan })
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn render_lock(
    scan: f64,
    request: &LockGraphRequest,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<LockGraphEvaluation, EvaluationError> {
    let points = sample_points(&request.signatures_m, is_cancelled, |x| {
        refine_core::pyfa_graph::lock_time_s(scan, 0.0, x)
            .ok_or_else(|| graph_error("Invalid Lock Time inputs"))
    })?;
    Ok(LockGraphEvaluation {
        x_unit: "m",
        y_unit: "s",
        scan_resolution_mm: scan,
        points,
    })
}

/// Sample Warp Time markers and optionally a 500-interval plot in meters.
#[cfg(feature = "mcp-preview")]
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WarpGraphRequest {
    /// Up to 201 finite, nonnegative, strictly increasing marker distances in metres. Pyfa kilometre normalization applies.
    #[serde(default)]
    pub distances_m: Vec<f64>,
    /// Ordered finite endpoints in metres. Pyfa kilometre normalization and fit-range clipping apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plot_range_m: Option<[f64; 2]>,
}

#[cfg(feature = "mcp-preview")]
impl WarpGraphRequest {
    pub fn validate(&self) -> Result<(), EvaluationError> {
        if self.distances_m.len() > 201
            || (self.distances_m.is_empty() && self.plot_range_m.is_none())
        {
            return Err(EvaluationError::new(
                "resource_limit",
                "metrics.warp_graph",
                "Supply up to 201 distances, a plot range, or both.",
            ));
        }
        if self.distances_m.iter().any(|x| !x.is_finite() || *x < 0.0)
            || self.distances_m.windows(2).any(|p| p[0] >= p[1])
            || self
                .plot_range_m
                .is_some_and(|[a, b]| !a.is_finite() || !b.is_finite() || a > b)
        {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                "metrics.warp_graph",
                "Marker distances must be finite, nonnegative and strictly increasing; plot endpoints must be finite and ordered.",
            ));
        }
        Ok(())
    }
}

#[cfg(feature = "mcp-preview")]
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct WarpGraphEvaluation {
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    pub warp_speed_au_per_s: f64,
    pub subwarp_speed_m_per_s: f64,
    pub max_warp_range_m: f64,
    pub markers: Vec<(f64, f64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_plot_range_m: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plot: Option<Vec<(f64, f64)>>,
}

#[cfg(feature = "mcp-preview")]
fn measure_warp(
    fit: &mut Fit<'_>,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Navigation, EvaluationError> {
    use refine_core::{Lender, ModuleRack, ModuleState};
    const AU: f64 = 149_597_870_700.0;
    // Pyfa obtains range with the original active state, then disables propulsion for subwarp speed.
    let (warp_speed, max_range_m) = {
        let mut stats = fit.stats();
        (
            stats.get_stat_warp_speed().map_err(graph_error)?.into_f64(),
            stats
                .get_stat_max_warp_range()
                .map_err(graph_error)?
                .into_f64()
                * AU,
        )
    };
    if is_cancelled() {
        return Err(EvaluationError::new(
            "cancelled",
            "warp_graph",
            "Graph evaluation was cancelled.",
        ));
    }
    {
        let mut modules = fit.iter_modules(ModuleRack::Mid);
        while let Some(mut module) = modules.next() {
            if module.get_type_id() == crate::refine_data::item_id(439) {
                module.set_state(ModuleState::Online);
            }
        }
    }
    let subwarp = fit
        .stats()
        .get_stat_speed()
        .map_err(graph_error)?
        .into_f64();
    if !warp_speed.is_finite()
        || warp_speed <= 0.0
        || !subwarp.is_finite()
        || subwarp <= 0.0
        || !max_range_m.is_finite()
        || max_range_m <= 0.0
    {
        return Err(graph_error("Invalid resolved Warp Time fit statistics"));
    }
    Ok(Navigation::Warp(FittedWarp {
        warp_speed,
        max_range_m,
        subwarp,
    }))
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn render_warp(
    fitted: &FittedWarp,
    request: &WarpGraphRequest,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<WarpGraphEvaluation, EvaluationError> {
    let FittedWarp {
        warp_speed,
        max_range_m,
        subwarp,
    } = *fitted;
    let sample = |distance: f64, marker_index: Option<usize>, requested: f64| {
        refine_core::pyfa_graph::warp_time_s(distance, warp_speed, subwarp).ok_or_else(|| {
            let field = match marker_index {
                Some(index) => format!("metrics.warp_graph.distances_m[{index}]"),
                None => "metrics.warp_graph.plot_range_m".to_string(),
            };
            EvaluationError::new(
                "invalid_graph_samples", field,
                format!("Warp Time cannot represent distance {requested:?} m after kilometre normalization to {distance:?} m."),
            )
        })
    };
    let mut marker_index = 0usize;
    let markers = sample_points(&request.distances_m, is_cancelled, |distance| {
        let index = marker_index;
        marker_index += 1;
        sample(distance / 1000.0 * 1000.0, Some(index), distance)
    })?;
    let effective = request.plot_range_m.map(|[a, b]| {
        [
            (a / 1000.0 * 1000.0).clamp(0.0, max_range_m),
            (b / 1000.0 * 1000.0).clamp(0.0, max_range_m),
        ]
    });
    let plot = if let Some([a, b]) = effective {
        let step = (b - a) / 500.0;
        let last = if step == 0.0 { 0 } else { 500 };
        let positions: Vec<_> = (0..=last).map(|i| a + step * i as f64).collect();
        Some(sample_points(&positions, is_cancelled, |distance| {
            sample(distance, None, distance)
        })?)
    } else {
        None
    };
    Ok(WarpGraphEvaluation {
        x_unit: "m",
        y_unit: "s",
        warp_speed_au_per_s: warp_speed,
        subwarp_speed_m_per_s: subwarp,
        max_warp_range_m: max_range_m,
        markers,
        effective_plot_range_m: effective,
        plot,
    })
}

/// Select a shield or capacitor quantity.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GraphSeries {
    ShieldAmountHp,
    ShieldAmountEhp,
    ShieldRechargeHpPerS,
    ShieldRechargeEhpPerS,
    CapacitorAmountGj,
    CapacitorRechargeGjPerS,
}

impl GraphSeries {
    pub(crate) fn uses_incoming_damage(self) -> bool {
        matches!(self, Self::ShieldAmountEhp | Self::ShieldRechargeEhpPerS)
    }
}

/// Units for the horizontal charge axis. Percentages select the sampled positions.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GraphAxis {
    #[default]
    Percentage,
    Amount,
    Time,
}

impl GraphAxis {
    fn is_percentage(&self) -> bool {
        *self == Self::Percentage
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct GraphRequest {
    pub series: GraphSeries,
    #[serde(default, skip_serializing_if = "GraphAxis::is_percentage")]
    pub x_axis: GraphAxis,
    /// One to 201 strictly increasing charge percentages in [0, 100].
    #[serde(default)]
    pub samples_pct: Vec<f64>,
    /// Time markers in seconds. A simulated capacitor plot may omit them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples_s: Vec<f64>,
    /// Starting charge percentage, required for the passive time axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting_pct: Option<f64>,
    /// Use Pyfa's event simulator for capacitor amount over time.
    #[serde(default)]
    pub simulated: bool,
    /// Optional plot range in seconds. The marker samples remain independent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plot_range_s: Option<[f64; 2]>,
}

impl GraphRequest {
    pub const MAX_SAMPLES: usize = 201;

    pub(crate) fn allows_offline_cap_recharger(&self) -> bool {
        self.series == GraphSeries::CapacitorRechargeGjPerS && self.x_axis == GraphAxis::Percentage
    }

    pub fn validate(&self) -> Result<(), EvaluationError> {
        if self.simulated {
            if self.x_axis != GraphAxis::Time
                || self.series != GraphSeries::CapacitorAmountGj
                || self.plot_range_s.is_some_and(|[a, b]| {
                    !(0.0..=3600.0).contains(&a) || !(0.0..=3600.0).contains(&b) || a > b
                })
            {
                return Err(EvaluationError::new(
                    "invalid_graph_samples",
                    "graph",
                    "Simulated graphs require capacitor amount over time and a nondecreasing plot range within 0 through 3600 seconds",
                ));
            }
        } else if self.plot_range_s.is_some() {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                "graph.plot_range_s",
                "A plot range requires simulation",
            ));
        }
        if self.x_axis == GraphAxis::Time {
            if !self.samples_pct.is_empty()
                || (!self.simulated && self.starting_pct.is_none())
                || self
                    .starting_pct
                    .is_some_and(|x| !(0.0..=100.0).contains(&x))
            {
                return Err(EvaluationError::new(
                    "invalid_graph_samples",
                    "graph.starting_pct",
                    "For time graphs supply starting_pct from 0 through 100 and omit samples_pct",
                ));
            }
            if self.samples_s.is_empty() && self.plot_range_s.is_none() {
                return Err(EvaluationError::new(
                    "invalid_graph_samples",
                    "graph.samples_s",
                    if self.simulated {
                        "Supply time markers, a plot range, or both"
                    } else {
                        "Supply at least one time marker for a passive graph"
                    },
                ));
            }
            if self.samples_s.len() > Self::MAX_SAMPLES
                || self.samples_s.iter().any(|x| !(0.0..=3600.0).contains(x))
                || self.samples_s.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return Err(EvaluationError::new(
                    "invalid_graph_samples",
                    "graph.samples_s",
                    "Supply 1 through 201 finite, strictly increasing times from 0 through 3600 seconds",
                ));
            }
            return Ok(());
        }
        if !self.samples_s.is_empty() || self.starting_pct.is_some() {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                "graph",
                "samples_s and starting_pct require the time axis",
            ));
        }
        if self.samples_pct.is_empty() || self.samples_pct.len() > Self::MAX_SAMPLES {
            return Err(EvaluationError::new(
                "resource_limit",
                "graph.samples_pct",
                "Supply 1 through 201 sample percentages",
            ));
        }
        if self.samples_pct.iter().any(|x| !(0.0..=100.0).contains(x))
            || self.samples_pct.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                "graph.samples_pct",
                "Supply finite, strictly increasing charge percentages from 0 through 100",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct GraphEvaluation {
    pub series: GraphSeries,
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    /// Starting charge applied to a passive time graph.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub starting_pct: Option<f64>,
    /// (charge, graph value) in the declared units and request order.
    pub points: Vec<(f64, f64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub markers: Option<Vec<(f64, Option<f64>)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plot: Option<Vec<(f64, f64)>>,
}

#[cfg(feature = "mcp-preview")]
pub(crate) struct FittedCharge {
    // Stats require exclusive access, even though these requests never edit
    // the fit. The lock is per ship, outside the scheduler and catalog locks.
    sol: std::sync::Mutex<refine_core::SolOwned>,
    id: refine_core::FitId,
}

#[cfg(feature = "mcp-preview")]
impl FittedCharge {
    pub(crate) fn new(sol: &refine_core::SolOwned, id: refine_core::FitId) -> Self {
        // A fresh Refine system reserves storage for 10,000 items at this pin.
        // Its public clone keeps the populated ship without the unused slab.
        Self {
            sol: std::sync::Mutex::new(sol.clone()),
            id,
        }
    }

    pub(crate) fn failed(&self) -> bool {
        self.sol.is_poisoned()
    }

    pub(crate) fn sample(
        &self,
        request: &GraphRequest,
        weights: [f64; 4],
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<GraphEvaluation, EvaluationError> {
        let mut sol = self
            .sol
            .lock()
            .map_err(|_| graph_error("The fitted charge reader stopped. Retry the graph."))?;
        let mut fit = sol.get_fit(&self.id).map_err(graph_error)?;
        measure(&mut fit, request, weights, is_cancelled)
    }
}

pub(crate) fn measure(
    fit: &mut Fit<'_>,
    request: &GraphRequest,
    weights: [f64; 4],
    is_cancelled: &dyn Fn() -> bool,
) -> Result<GraphEvaluation, EvaluationError> {
    if request.simulated {
        return measure_simulated_time(fit, request, is_cancelled);
    }
    // These qualified ships have no reactive equipment. Pass the pattern
    // directly to Refine's EHP and ERPS readers so it stays request-local.
    let incoming = request
        .series
        .uses_incoming_damage()
        .then(|| crate::refine_tank::damage_profile(weights))
        .transpose()?;
    if request.x_axis == GraphAxis::Time {
        return measure_passive_time(fit, request, incoming, is_cancelled);
    }
    let mut stats = fit.stats();
    let amount = |capacity: refine_core::PValue| {
        sample_points(&request.samples_pct, is_cancelled, |pct| {
            Ok(pct / 100.0 * capacity.into_f64())
        })
    };
    let needs_effective_capacity = request.series == GraphSeries::ShieldAmountEhp
        || (request.x_axis == GraphAxis::Amount
            && request.series == GraphSeries::ShieldRechargeEhpPerS);
    let effective_shield = if needs_effective_capacity {
        stats.get_stat_ehp(incoming).map_err(graph_error)?.shield
    } else {
        None
    };
    let (y_unit, mut points) = match request.series {
        GraphSeries::ShieldAmountHp => (
            "HP",
            amount(stats.get_stat_hp().map_err(graph_error)?.shield.buffer)?,
        ),
        GraphSeries::ShieldAmountEhp => {
            let capacity = match effective_shield {
                Some(shield) => shield.buffer,
                None => stats.get_stat_hp().map_err(graph_error)?.shield.buffer,
            };
            ("EHP", amount(capacity)?)
        }
        GraphSeries::CapacitorAmountGj => (
            "GJ",
            amount(stats.get_stat_cap_amount().map_err(graph_error)?)?,
        ),
        GraphSeries::ShieldRechargeHpPerS | GraphSeries::ShieldRechargeEhpPerS => {
            let effective = request.series == GraphSeries::ShieldRechargeEhpPerS;
            let unit = if effective { "EHP/s" } else { "HP/s" };
            let points = recharge_samples(request, is_cancelled, |fraction| {
                if effective
                    && let Some(shield) = stats
                        .get_stat_erps(incoming, Default::default(), fraction)
                        .map_err(graph_error)?
                        .shield
                {
                    return Ok(shield.regen.into_f64());
                }
                // Pyfa displays raw recharge when the damage pattern has a zero divisor.
                Ok(stats
                    .get_stat_rps(Default::default(), fraction)
                    .map_err(graph_error)?
                    .shield
                    .regen
                    .into_f64())
            })?;
            (unit, points)
        }
        GraphSeries::CapacitorRechargeGjPerS => (
            "GJ/s",
            recharge_samples(request, is_cancelled, |fraction| {
                let sources = StatCapDeltaSrcKinds::new(false).with_regen(
                    OptionExt::EnabledExtended(StatCapDeltaRegen { cap_perc: fraction }),
                );
                Ok(stats
                    .get_stat_cap_delta(sources, Default::default(), &[])
                    .map_err(graph_error)?
                    .into_f64())
            })?,
        ),
    };
    let x_unit = if request.x_axis == GraphAxis::Percentage {
        "%"
    } else {
        let charge = match request.series {
            GraphSeries::ShieldRechargeHpPerS => Some((
                "HP",
                stats.get_stat_hp().map_err(graph_error)?.shield.buffer,
            )),
            GraphSeries::ShieldRechargeEhpPerS => Some((
                "EHP",
                match effective_shield {
                    Some(shield) => shield.buffer,
                    None => stats.get_stat_hp().map_err(graph_error)?.shield.buffer,
                },
            )),
            GraphSeries::CapacitorRechargeGjPerS => {
                Some(("GJ", stats.get_stat_cap_amount().map_err(graph_error)?))
            }
            _ => None,
        };
        if let Some((unit, capacity)) = charge {
            for (x, _) in &mut points {
                *x = *x / 100.0 * capacity.into_f64();
            }
            unit
        } else {
            for (x, y) in &mut points {
                *x = *y;
            }
            y_unit
        }
    };
    Ok(GraphEvaluation {
        series: request.series,
        x_unit,
        y_unit,
        starting_pct: None,
        points,
        markers: None,
        plot: None,
    })
}

fn measure_passive_time(
    fit: &mut Fit<'_>,
    request: &GraphRequest,
    incoming: Option<refine_core::DpsProfile>,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<GraphEvaluation, EvaluationError> {
    let shield = matches!(
        request.series,
        GraphSeries::ShieldAmountHp
            | GraphSeries::ShieldAmountEhp
            | GraphSeries::ShieldRechargeHpPerS
            | GraphSeries::ShieldRechargeEhpPerS
    );
    let effective = request.series.uses_incoming_damage();
    let rate_id = if shield { 479 } else { 55 };
    let recharge_time_s = fit
        .get_ship()
        .ok_or_else(|| graph_error("Refine supplied no ship"))?
        .get_attr(&crate::refine_data::aid(rate_id))
        .map_err(graph_error)?
        .modified
        .into_f64()
        / 1000.0;
    let mut stats = fit.stats();
    let capacity = if effective {
        match stats.get_stat_ehp(incoming).map_err(graph_error)?.shield {
            Some(shield) => shield.buffer,
            None => stats.get_stat_hp().map_err(graph_error)?.shield.buffer,
        }
    } else if shield {
        stats.get_stat_hp().map_err(graph_error)?.shield.buffer
    } else {
        stats.get_stat_cap_amount().map_err(graph_error)?
    }
    .into_f64();
    let (unit, recharge) = match request.series {
        GraphSeries::ShieldAmountHp => ("HP", false),
        GraphSeries::ShieldAmountEhp => ("EHP", false),
        GraphSeries::ShieldRechargeHpPerS => ("HP/s", true),
        GraphSeries::ShieldRechargeEhpPerS => ("EHP/s", true),
        GraphSeries::CapacitorAmountGj => ("GJ", false),
        GraphSeries::CapacitorRechargeGjPerS => ("GJ/s", true),
    };
    let start = capacity * (request.starting_pct.expect("validated graph request") / 100.0);
    let points = sample_points(&request.samples_s, is_cancelled, |seconds| {
        let sample = PassiveChargeSample::at(seconds, capacity, recharge_time_s, start)
            .ok_or_else(|| graph_error("Invalid passive charge inputs"))?;
        Ok(if recharge {
            sample.recharge_per_s
        } else {
            sample.amount
        })
    })?;
    Ok(GraphEvaluation {
        series: request.series,
        x_unit: "s",
        y_unit: unit,
        starting_pct: request.starting_pct,
        points,
        markers: None,
        plot: None,
    })
}

#[derive(Debug)]
pub(crate) struct SimulatedTimeline {
    pub(crate) capacity: f64,
    pub(crate) recharge_time_s: f64,
    pub(crate) starting_amount: f64,
    pub(crate) events: Vec<(f64, f64)>,
}

fn measure_simulated_time(
    fit: &mut Fit<'_>,
    request: &GraphRequest,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<GraphEvaluation, EvaluationError> {
    let timeline =
        measure_simulated_timeline(fit, request.starting_pct.unwrap_or(100.0), is_cancelled)?;
    render_simulated_time(&timeline, request, is_cancelled)
}

pub(crate) fn measure_simulated_timeline(
    fit: &mut Fit<'_>,
    start_pct: f64,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<SimulatedTimeline, EvaluationError> {
    if is_cancelled() {
        return Err(EvaluationError::new(
            "cancelled",
            "graph",
            "Graph evaluation was cancelled.",
        ));
    }
    let recharge_time_s = fit
        .get_ship()
        .ok_or_else(|| graph_error("Refine supplied no ship"))?
        .get_attr(&crate::refine_data::aid(55))
        .map_err(graph_error)?
        .modified
        .into_f64()
        / 1000.0;
    let mut stats = fit.stats();
    let capacity = stats.get_stat_cap_amount().map_err(graph_error)?.into_f64();
    let start = capacity * (start_pct / 100.0);
    let events = stats
        .get_stat_cap_sim_pyfa(
            false,
            Some(StatCapSimTraceRequest {
                start_cap_gj: start,
                end_time_s: 3600.0,
            }),
        )
        .map_err(graph_error)?
        .trace
        .expect("requested trace");
    if events.len() > 4096 {
        return Err(EvaluationError::new(
            "resource_limit",
            "graph",
            "Simulated capacitor graph exceeds 4096 events",
        ));
    }
    if is_cancelled() {
        return Err(EvaluationError::new(
            "cancelled",
            "graph",
            "Graph evaluation was cancelled.",
        ));
    }
    Ok(SimulatedTimeline {
        capacity,
        recharge_time_s,
        starting_amount: start,
        events,
    })
}

pub(crate) fn render_simulated_time(
    timeline: &SimulatedTimeline,
    request: &GraphRequest,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<GraphEvaluation, EvaluationError> {
    let start_pct = request.starting_pct.unwrap_or(100.0);
    let graph = SimulatedCapacitorGraph {
        capacity: timeline.capacity,
        recharge_time_s: timeline.recharge_time_s,
        starting_amount: timeline.starting_amount,
        events: &timeline.events,
    };
    let mut markers = Vec::with_capacity(request.samples_s.len());
    for &time in &request.samples_s {
        if is_cancelled() {
            return Err(EvaluationError::new(
                "cancelled",
                "graph",
                "Graph evaluation was cancelled.",
            ));
        }
        markers.push((time, graph.marker(time)));
    }
    let plot = request
        .plot_range_s
        .map(|[a, b]| {
            graph
                .plot(a, b, 8500, is_cancelled)
                .map_err(|error| match error {
                    SimulatedCapacitorPlotError::InvalidInput => graph_error("Invalid plot inputs"),
                    SimulatedCapacitorPlotError::ResolutionUnderflow => EvaluationError::new(
                        "invalid_graph_samples",
                        "graph.plot_range_s",
                        "The clipped plot interval is too small for Pyfa's 200-point resolution",
                    ),
                    SimulatedCapacitorPlotError::PointLimit => EvaluationError::new(
                        "resource_limit",
                        "graph.plot_range_s",
                        "Simulated capacitor plot exceeds 8500 points",
                    ),
                    SimulatedCapacitorPlotError::Cancelled => EvaluationError::new(
                        "cancelled",
                        "graph",
                        "Graph evaluation was cancelled.",
                    ),
                })
        })
        .transpose()?;
    if is_cancelled() {
        return Err(EvaluationError::new(
            "cancelled",
            "graph",
            "Graph evaluation was cancelled.",
        ));
    }
    Ok(GraphEvaluation {
        series: request.series,
        x_unit: "s",
        y_unit: "GJ",
        starting_pct: Some(start_pct),
        points: Vec::new(),
        markers: Some(markers),
        plot,
    })
}

fn recharge_samples(
    request: &GraphRequest,
    is_cancelled: &dyn Fn() -> bool,
    mut recharge: impl FnMut(UnitInterval) -> Result<f64, EvaluationError>,
) -> Result<Vec<(f64, f64)>, EvaluationError> {
    sample_points(&request.samples_pct, is_cancelled, |pct| {
        recharge(UnitInterval::from_f64_clamped(pct / 100.0))
    })
}

fn sample_points(
    positions: &[f64],
    is_cancelled: &dyn Fn() -> bool,
    mut measure: impl FnMut(f64) -> Result<f64, EvaluationError>,
) -> Result<Vec<(f64, f64)>, EvaluationError> {
    positions
        .iter()
        .map(|&x| {
            if is_cancelled() {
                return Err(EvaluationError::new(
                    "cancelled",
                    "graph",
                    "Graph evaluation was cancelled.",
                ));
            }
            Ok((x, measure(x)?))
        })
        .collect()
}

fn graph_error(error: impl std::fmt::Display) -> EvaluationError {
    EvaluationError::new("refine_engine_error", "graph", error.to_string())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    #[test]
    fn cancellation_stops_graph_sampling_before_the_next_point() {
        let calls = Cell::new(0);
        let result = super::sample_points(&[1.0, 2.0, 3.0, 4.0], &|| calls.get() >= 2, |x| {
            calls.set(calls.get() + 1);
            Ok(x)
        });
        assert_eq!(result.unwrap_err().code, "cancelled");
        assert_eq!(calls.get(), 2);
    }
    #[cfg(feature = "mcp-preview")]
    #[test]
    fn warp_graph_rejects_unbounded_samples_and_inverted_ranges() {
        use super::WarpGraphRequest;
        let request = |distances_m, plot_range_m| WarpGraphRequest {
            distances_m,
            plot_range_m,
        };
        assert!(request(vec![0.0, 150_000.0], None).validate().is_ok());
        assert!(request(vec![], Some([0.0, 0.0])).validate().is_ok());
        assert!(request(vec![], None).validate().is_err());
        assert!(request(vec![1.0; 202], None).validate().is_err());
        assert!(request(vec![-1.0], None).validate().is_err());
        assert!(request(vec![f64::NAN], None).validate().is_err());
        assert!(request(vec![1.0, 1.0], None).validate().is_err());
        assert!(request(vec![], Some([2.0, 1.0])).validate().is_err());
        assert!(
            request(vec![], Some([0.0, f64::INFINITY]))
                .validate()
                .is_err()
        );
    }
}
