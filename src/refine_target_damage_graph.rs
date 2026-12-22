//! Scoped Damage Stats distance markers for the registered Ishtar, Stormbringer and Vedmak.
use refine_core::{
    AddMode, Count, Direction, ItemCommon, MinionState, ModuleRack, ModuleState as NativeState,
    Movement, PValue, SecZone, SecZoneCorruption, SkillLevel, SolOwned, Spool, UnitInterval, Value,
    pyfa_graph::{PyfaDamageGraphMotion, PyfaDisintegrator, PyfaDisintegratorGraph},
    stats::{StatCritOptions, StatTimeOptions, StatTimeOptionsBurst},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(crate) use crate::refine_data::STORMBRINGER;
use crate::refine_data::{VORTON_CHARGE, VORTON_PROJECTOR};
use crate::{
    Damage, DroneStack, EvaluationError, Fit, ModuleState, TypeId,
    refine_data::{self, PreparedLocal, item_id},
    refine_evaluation::paper_damage,
    refine_missile_graph::{MAX_TARGET_AXIS, MissileTarget},
    refine_scenario::{CapacitorSchedule, DISINTEGRATOR_MAX_CYCLES, VEDMAK},
    refine_spool_graph::VedmakSpoolTimePrepared,
};

pub(crate) const ISHTAR: TypeId = 12005;
pub(crate) const OGRE_II: TypeId = 2446;
const FIELD: &str = "metrics.target_damage_graph";
pub(crate) const VORTON_PROJECTOR_SUPPORT: refine_data::ModuleSupport =
    refine_data::ModuleSupport::new(VORTON_PROJECTOR, ModuleRack::High, true, &[VORTON_CHARGE]);

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetDamageGraphRequest {
    /// Ishtar accepts either target at 0 to 10000 m/s and -180 to 180 degrees.
    /// Other sources use the recorded speed at 90 degrees.
    pub target: MissileTarget,
    /// Ishtar only. Omit for 120 m/s at 25 degrees. Pyfa starts at 0% and 90 degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attacker: Option<AttackerVector>,
    /// From 1 to 201 strictly increasing ship-to-ship distances, 0 through 100000 m.
    pub distances_m: Vec<f64>,
    /// Ishtar only. Omit for Auto with both the lock and control ranges enforced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drone_options: Option<DroneGraphOptions>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttackerVector {
    /// Percentage of fitted maximum speed, from 0 through 100.
    pub speed_percent: f64,
    /// Direction relative to the line to the target, from -180 through 180 degrees.
    pub angle_deg: f64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DroneGraphOptions {
    pub mode: DroneGraphMode,
    pub ignore_lock_range: bool,
    pub ignore_drone_control_range: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DroneGraphMode {
    #[default]
    Auto,
    StickToAttacker,
    StickToTarget,
}

impl TargetDamageGraphRequest {
    pub(crate) fn target_kind(&self, ishtar: bool) -> Result<TargetKind, EvaluationError> {
        let target = &self.target;
        let allowed = |speed| {
            if ishtar {
                (0.0..=MAX_TARGET_AXIS).contains(&target.speed_m_per_s)
                    && (-180.0..=180.0).contains(&target.angle_deg)
            } else {
                target.speed_m_per_s == speed && target.angle_deg == 90.0
            }
        };
        match (target.radius_m, target.signature_m) {
            (25.0, 38.0) if allowed(350.0) => Ok(TargetKind::Small),
            (250.0, 400.0) if allowed(60.0) => Ok(TargetKind::Large),
            _ => Err(EvaluationError::new(
                "unsupported_graph_target",
                format!("{FIELD}.target"),
                "Use radius/signature/speed 25 m/38 m/350 m/s or 250 m/400 m/60 m/s at 90 degrees. The Ishtar accepts either geometry at 0 through 10000 m/s and -180 through 180 degrees.",
            )),
        }
    }

    pub(crate) fn validate(&self, has_ishtar: bool) -> Result<(), EvaluationError> {
        self.target_kind(has_ishtar)?;
        if let Some(attacker) = self.attacker {
            if !(0.0..=100.0).contains(&attacker.speed_percent) {
                return Err(EvaluationError::new(
                    "invalid_graph_request",
                    format!("{FIELD}.attacker.speed_percent"),
                    "Supply a percentage of fitted speed from 0 through 100.",
                ));
            }
            if !(-180.0..=180.0).contains(&attacker.angle_deg) {
                return Err(EvaluationError::new(
                    "invalid_graph_request",
                    format!("{FIELD}.attacker.angle_deg"),
                    "Supply an attacker angle from -180 through 180 degrees.",
                ));
            }
        }
        if self.distances_m.is_empty()
            || self.distances_m.len() > 201
            || self
                .distances_m
                .iter()
                .any(|distance| !(0.0..=100_000.0).contains(distance))
            || self.distances_m.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(EvaluationError::new(
                "invalid_graph_samples",
                format!("{FIELD}.distances_m"),
                "Supply 1 to 201 strictly increasing finite distances from 0 through 100000 m.",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) enum TargetKind {
    Small,
    Large,
}

impl TargetKind {
    fn type_id(self) -> TypeId {
        match self {
            Self::Small => 901_000,
            Self::Large => 901_001,
        }
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct TargetDamagePoint {
    pub distance_m: f64,
    pub dps: Damage,
}

/// Fitted turret attributes used by the Damage Stats distance graph.
#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct TargetDamageTurret {
    pub optimal_m: f64,
    pub falloff_m: f64,
    pub tracking: f64,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct TargetDamageGraphEvaluation {
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    pub paper_dps: Damage,
    pub active_drones: u32,
    pub lock_range_m: f64,
    pub drone_control_range_m: f64,
    /// Selected percentage of fitted Ishtar speed, in m/s. Present for an explicit attacker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attacker_speed_m_per_s: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weapon_range_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turret: Option<TargetDamageTurret>,
    pub points: Vec<TargetDamagePoint>,
}

#[derive(Clone, Copy)]
pub(crate) enum GraphFit {
    Projected(ProjectedFit),
    Vedmak(Option<u32>),
}

#[derive(Clone, Copy)]
pub(crate) enum ProjectedFit {
    Ishtar(u32),
    Stormbringer,
}

impl ProjectedFit {
    pub(crate) const CACHE_ENTRIES: usize = 7;

    pub(crate) fn cache_index(self) -> usize {
        match self {
            Self::Ishtar(count) => count as usize,
            Self::Stormbringer => 6,
        }
    }
}

pub(crate) fn check_fit(fit: &Fit) -> Result<GraphFit, EvaluationError> {
    let unsupported = |field, detail| EvaluationError::new("unsupported_graph_fit", field, detail);
    if fit.ship_type_id == VEDMAK {
        CapacitorSchedule::Disintegrator
            .check_fit(fit)
            .map_err(|error| {
                EvaluationError::new("unsupported_graph_fit", error.field, error.detail)
            })?;
        // The schedule validates that overrides are unforced whole cycles from 0 through 31.
        return Ok(GraphFit::Vedmak(
            fit.modules[0].spool.map(|spool| spool.amount as u32),
        ));
    }
    if !matches!(fit.ship_type_id, ISHTAR | STORMBRINGER) {
        return Err(unsupported(
            "fit.ship_type_id",
            "Use a registered Ishtar, Stormbringer or Vedmak.",
        ));
    }
    if let Some(field) = fit.unsupported_equipment(true) {
        return Err(EvaluationError::new(
            "unsupported_graph_fit",
            format!("fit.{field}"),
            "Use only the equipment in the qualified graph fit.",
        ));
    }
    if fit.mode_type_id.is_some() || !fit.cargo.is_empty() {
        return Err(unsupported(
            "fit",
            "The qualified graph fits use no mode or cargo.",
        ));
    }
    let [module] = fit.modules.as_slice() else {
        return Err(unsupported(
            "fit.modules",
            "Use the single module in the qualified graph fit.",
        ));
    };
    if fit.ship_type_id == STORMBRINGER {
        if module.type_id != VORTON_PROJECTOR
            || module.charge_type_id != Some(VORTON_CHARGE)
            || !matches!(module.state, None | Some(ModuleState::Active))
            || !matches!(module.slot_index, None | Some(0))
            || module.mutation.is_some()
            || module.range_m.is_some()
            || module.spool.is_some()
            || !fit.drones.is_empty()
        {
            return Err(unsupported(
                "fit.modules",
                "Fit one active Medium Vorton Projector I in high slot 0, loaded with GalvaSurge Condenser Pack M, with no drones.",
            ));
        }
        return Ok(GraphFit::Projected(ProjectedFit::Stormbringer));
    }
    if module.type_id != refine_data::DRONE_DAMAGE_AMPLIFIER_II
        || module.charge_type_id.is_some()
        || !matches!(module.state, None | Some(ModuleState::Online))
        || !matches!(module.slot_index, None | Some(0))
        || module.mutation.is_some()
        || module.range_m.is_some()
        || module.spool.is_some()
    {
        return Err(unsupported(
            "fit.modules",
            "Use an online Drone Damage Amplifier II in low slot 0.",
        ));
    }
    let [
        DroneStack {
            mutation: None,
            type_id: OGRE_II,
            quantity: 5,
            active_quantity,
        },
    ] = fit.drones.as_slice()
    else {
        return Err(unsupported(
            "fit.drones",
            "Use one stack of five Ogre II drones.",
        ));
    };
    if *active_quantity > 5 {
        return Err(unsupported(
            "fit.drones[0].active_quantity",
            "Deploy zero through five drones.",
        ));
    }
    Ok(GraphFit::Projected(ProjectedFit::Ishtar(*active_quantity)))
}

fn engine_error(error: &dyn std::fmt::Display) -> EvaluationError {
    EvaluationError::new("refine_engine_error", FIELD, error.to_string())
}

fn add_source<'s>(
    sol: &'s mut SolOwned,
    hull: TypeId,
    skills: impl IntoIterator<Item = &'s TypeId>,
    cancelled: &dyn Fn() -> bool,
) -> Result<refine_core::Fit<'s>, EvaluationError> {
    let mut fit = sol.add_fit();
    fit.set_ship(item_id(hull), None, None);
    fit.set_character(item_id(refine_data::LOCAL_CHARACTER));
    let all_five = SkillLevel::from_i32_checked(5).expect("valid skill level");
    for &skill in skills {
        check_cancelled(cancelled)?;
        fit.add_skill(item_id(skill), all_five)
            .map_err(|e| engine_error(&e))?;
    }
    Ok(fit)
}

pub(crate) fn calculate(
    source: &PreparedLocal,
    graph_fit: ProjectedFit,
    target_kind: TargetKind,
    cancelled: &dyn Fn() -> bool,
) -> Result<PreparedDamage, EvaluationError> {
    check_cancelled(cancelled)?;
    let mut sol = SolOwned::new_with_pyfa_compatibility(&source.source);
    sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
    let target = sol
        .add_fit()
        .set_ship(
            item_id(target_kind.type_id()),
            None,
            Some(Movement {
                direction: Direction {
                    // Only Vorton uses this fixed motion. Following drones are
                    // collocated with the target and tracking uses the sampled vectors.
                    azimuth: Value::from_f64_checked(90.0).expect("valid azimuth"),
                    elevation: Value::default(),
                },
                speed: PValue::from_f64_checked(1.0).expect("valid speed fraction"),
            }),
        )
        .get_item_id();
    let (hull, active_drones) = match graph_fit {
        ProjectedFit::Ishtar(count) => (ISHTAR, count),
        ProjectedFit::Stormbringer => (STORMBRINGER, 0),
    };
    let mut fit = add_source(&mut sol, hull, &source.skills, cancelled)?;
    let weapon_range_m = match graph_fit {
        ProjectedFit::Ishtar(_) => {
            fit.add_module(
                ModuleRack::Low,
                AddMode::Append,
                item_id(refine_data::DRONE_DAMAGE_AMPLIFIER_II),
                NativeState::Online,
            )
            .map_err(|e| engine_error(&e))?;
            None
        }
        ProjectedFit::Stormbringer => {
            let mut projector = fit
                .add_module(
                    ModuleRack::High,
                    AddMode::Append,
                    item_id(VORTON_PROJECTOR),
                    NativeState::Active,
                )
                .map_err(|e| engine_error(&e))?;
            projector.set_charge_type_id(item_id(VORTON_CHARGE));
            projector
                .add_proj(&target)
                .map_err(|e| engine_error(&e))?
                .set_range(PValue::from_f64_checked(0.0).expect("valid zero distance"));
            Some(
                projector
                    .get_attr(&refine_data::aid(54))
                    .map_err(|e| engine_error(&e))?
                    .modified
                    .into_f64(),
            )
        }
    };
    // Prepare both trajectories once. The same cached fit serves every mode and range choice.
    let (ship_radius, ship_speed) = if matches!(graph_fit, ProjectedFit::Ishtar(_)) {
        let mut ship = fit
            .get_ship()
            .ok_or_else(|| engine_error(&"Ishtar hull is missing"))?;
        (attribute(&mut ship, 162)?, attribute(&mut ship, 37)?)
    } else {
        (0.0, 0.0)
    };
    let mut deployed = None;
    for index in 0..active_drones {
        let mut drone = fit.add_drone(item_id(OGRE_II), MinionState::Engaging, None, None);
        if index == 0 {
            let speed = attribute(&mut drone, 37)?;
            // For Stick to Attacker, Pyfa puts the drone at the ship's centre.
            // Tracking uses centre distance and falloff uses drone surface distance.
            let radius_m = attribute(&mut drone, 162)?;
            deployed = Some(DeployedDrones {
                max_speed_m_per_s: speed,
                at_attacker: FittedTurret {
                    gun: turret_attributes(&mut drone)?,
                    source: PyfaDamageGraphMotion {
                        radius_m,
                        speed_m_per_s: speed.min(120.0),
                        angle_deg: 25.0,
                    },
                    distance_offset_m: ship_radius - radius_m,
                },
            });
        }
        // A following drone has zero transversal and zero weapon range at any target speed.
        // Decide whether it follows at sample time, after the shared fit has been prepared.
        drone.add_proj(&target).map_err(|e| engine_error(&e))?;
    }
    let mut stats = fit.stats();
    let lock_range_m = stats
        .get_stat_lock_range()
        .map_err(|e| engine_error(&e))?
        .into_f64();
    let drone_control_range_m = stats
        .get_stat_drone_control_range()
        .map_err(|e| engine_error(&e))?
        .into_f64();
    let paper_dps = paper_damage(
        stats
            .get_stat_dmg(
                Default::default(),
                Default::default(),
                StatCritOptions::Exclude,
            )
            .dps,
        FIELD,
    )?;
    let applied = stats
        .get_stat_dmg_applied(
            Default::default(),
            Default::default(),
            StatCritOptions::Include,
            &target,
        )
        .map_err(|e| engine_error(&e))?
        .dps;
    let [em, thermal, kinetic, explosive, pure] = [
        applied.em,
        applied.thermal,
        applied.kinetic,
        applied.explosive,
        applied.breacher,
    ]
    .map(PValue::into_f64);
    let mut applied_dps = Damage {
        em,
        thermal,
        kinetic,
        explosive,
        pure,
        total: em + thermal + kinetic + explosive + pure,
    };
    if matches!(graph_fit, ProjectedFit::Stormbringer) {
        if paper_dps.em <= 0.0 {
            return Err(engine_error(
                &"The loaded Vorton projector has no paper EM damage",
            ));
        }
        // One native Vorton source shares its application factor across damage components.
        // Pyfa rounds that factor to seven significant decimal digits in Damage Stats.
        let rounded = round_application(applied_dps.em / paper_dps.em);
        applied_dps.em = paper_dps.em * rounded;
        applied_dps.kinetic = paper_dps.kinetic * rounded;
        applied_dps.total = applied_dps.em + applied_dps.kinetic;
    }
    check_cancelled(cancelled)?;
    Ok(PreparedDamage {
        active_drones,
        lock_range_m,
        drone_control_range_m,
        paper_dps,
        application: match weapon_range_m {
            Some(range_m) => Application::Vorton {
                range_m,
                applied_dps,
            },
            None => Application::Drones {
                following: applied_dps,
                ship_max_speed_m_per_s: ship_speed,
                deployed,
            },
        },
    })
}

pub(crate) fn prepare_vedmak(
    db: &refine_data::Snapshot,
    cancelled: &dyn Fn() -> bool,
) -> Result<PreparedVedmak, EvaluationError> {
    // Time and distance plots share this fitted source. The caller already
    // validated the request, so failures here describe the evaluation itself.
    fit_vedmak(db, cancelled).map_err(|error| {
        if error.code == "cancelled" {
            EvaluationError::new("cancelled", "evaluation", "Vedmak preparation cancelled.")
        } else {
            EvaluationError::new(error.code, "evaluation", error.detail)
        }
    })
}

fn fit_vedmak(
    db: &refine_data::Snapshot,
    cancelled: &dyn Fn() -> bool,
) -> Result<PreparedVedmak, EvaluationError> {
    check_cancelled(cancelled)?;
    let source =
        refine_data::prepare_vedmak_damage_graph(db).map_err(|error| engine_error(&error))?;
    let mut sol = SolOwned::new_with_pyfa_compatibility(&source.source);
    sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
    sol.set_default_spool(Spool::SpoolScale(UnitInterval::from_f64_clamped(1.0)));
    let mut fit = add_source(&mut sol, VEDMAK, &source.skills, cancelled)?;
    let radius_m = fit
        .get_ship()
        .ok_or_else(|| engine_error(&"Vedmak hull is missing"))?
        .get_attr(&refine_data::aid(162))
        .map_err(|e| engine_error(&e))?
        .modified
        .into_f64();
    let (default_cycles, cycle_s, gun) = {
        let mut module = CapacitorSchedule::Disintegrator
            .add_module(&mut fit, None)?
            .expect("disintegrator schedule has a fitted module");
        let default_cycles = module
            .get_spool_info_effective()
            .and_then(crate::refine_scenario::single_spool_effect)
            .filter(|spool| spool.max.into_u32() == DISINTEGRATOR_MAX_CYCLES)
            .map(|spool| spool.current.into_u32())
            .filter(|&cycles| cycles <= DISINTEGRATOR_MAX_CYCLES)
            .ok_or_else(|| engine_error(&"Full spool is outside the fitted Vedmak cycle range"))?;
        (
            default_cycles,
            attribute(&mut module, 51)? / 1000.0,
            turret_attributes(&mut module)?,
        )
    };
    let mut stats = fit.stats();
    let lock_range_m = stats
        .get_stat_lock_range()
        .map_err(|e| engine_error(&e))?
        .into_f64();
    let drone_control_range_m = stats
        .get_stat_drone_control_range()
        .map_err(|e| engine_error(&e))?
        .into_f64();
    let mut paper_dps_by_cycles = [Damage::default(); DISINTEGRATOR_MAX_CYCLES as usize + 1];
    let mut volleys = Vec::with_capacity(paper_dps_by_cycles.len());
    // Refine returns both values in a single burst calculation. The distance graph
    // chooses a spool cycle, while the time graph samples the entire sequence.
    for (cycles, paper_dps) in (0..=DISINTEGRATOR_MAX_CYCLES).zip(&mut paper_dps_by_cycles) {
        check_cancelled(cancelled)?;
        let damage = stats.get_stat_dmg(
            Default::default(),
            StatTimeOptions::Burst(StatTimeOptionsBurst {
                spool: Some(Spool::Cycles(Count::from_u32(cycles))),
            }),
            StatCritOptions::Exclude,
        );
        *paper_dps = paper_damage(damage.dps, FIELD)?;
        volleys.push(paper_damage(damage.volley, FIELD)?.total);
    }
    check_cancelled(cancelled)?;
    Ok(PreparedVedmak {
        time: VedmakSpoolTimePrepared::from_cycles(cycle_s, gun.optimal_m, volleys)?,
        lock_range_m,
        drone_control_range_m,
        default_cycles,
        paper_dps_by_cycles,
        gun,
        source: PyfaDamageGraphMotion {
            radius_m,
            speed_m_per_s: 120.0,
            angle_deg: 25.0,
        },
    })
}

pub(crate) struct PreparedVedmak {
    pub(crate) time: VedmakSpoolTimePrepared,
    lock_range_m: f64,
    drone_control_range_m: f64,
    default_cycles: u32,
    paper_dps_by_cycles: [Damage; DISINTEGRATOR_MAX_CYCLES as usize + 1],
    gun: PyfaDisintegrator,
    source: PyfaDamageGraphMotion,
}

impl PreparedVedmak {
    pub(crate) fn sample(
        &self,
        cycles: Option<u32>,
        request: &TargetDamageGraphRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<TargetDamageGraphEvaluation, EvaluationError> {
        let cycles = cycles.unwrap_or(self.default_cycles);
        PreparedDamage {
            active_drones: 0,
            lock_range_m: self.lock_range_m,
            drone_control_range_m: self.drone_control_range_m,
            paper_dps: self.paper_dps_by_cycles[cycles as usize],
            application: Application::Turret(FittedTurret {
                gun: self.gun,
                source: self.source,
                distance_offset_m: 0.0,
            }),
        }
        .sample(request, cancelled)
    }
}

fn round_application(factor: f64) -> f64 {
    format!("{factor:.6e}")
        .parse::<f64>()
        .expect("formatted application factor")
}

fn check_cancelled(cancelled: &dyn Fn() -> bool) -> Result<(), EvaluationError> {
    if cancelled() {
        return Err(EvaluationError::new(
            "cancelled",
            FIELD,
            "Target damage graph cancelled.",
        ));
    }
    Ok(())
}

pub(crate) struct PreparedDamage {
    active_drones: u32,
    lock_range_m: f64,
    drone_control_range_m: f64,
    paper_dps: Damage,
    application: Application,
}

fn attribute(item: &mut impl ItemCommon, id: i32) -> Result<f64, EvaluationError> {
    item.get_attr(&refine_data::aid(id))
        .map(|attr| attr.modified.into_f64())
        .map_err(|error| engine_error(&error))
}

fn turret_attributes(item: &mut impl ItemCommon) -> Result<PyfaDisintegrator, EvaluationError> {
    Ok(PyfaDisintegrator {
        optimal_m: attribute(item, 54)?,
        falloff_m: attribute(item, 158)?,
        tracking: attribute(item, 160)?,
        signature_resolution_m: attribute(item, 620)?,
    })
}

enum Application {
    Vorton {
        range_m: f64,
        applied_dps: Damage,
    },
    Drones {
        following: Damage,
        ship_max_speed_m_per_s: f64,
        deployed: Option<DeployedDrones>,
    },
    Turret(FittedTurret),
}

#[derive(Clone, Copy)]
struct DeployedDrones {
    max_speed_m_per_s: f64,
    at_attacker: FittedTurret,
}

#[derive(Clone, Copy)]
struct FittedTurret {
    gun: PyfaDisintegrator,
    source: PyfaDamageGraphMotion,
    distance_offset_m: f64,
}

impl FittedTurret {
    fn sample(
        self,
        request: &TargetDamageGraphRequest,
        range_m: f64,
        paper: Damage,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<TargetDamagePoint>, EvaluationError> {
        let target = &request.target;
        // Both the disintegrator and a drone following its attacker use Pyfa's
        // turret chance-to-hit, wrecking hits and final multiplier rounding.
        let graph = PyfaDisintegratorGraph::new(
            self.gun,
            self.source,
            PyfaDamageGraphMotion {
                radius_m: target.radius_m,
                speed_m_per_s: target.speed_m_per_s,
                angle_deg: target.angle_deg,
            },
            target.signature_m,
        )
        .ok_or_else(|| engine_error(&"Invalid fitted turret or target geometry"))?;
        sample_points(&request.distances_m, range_m, cancelled, |distance_m| {
            let factor = graph
                .application_at(distance_m + self.distance_offset_m)
                .ok_or_else(|| engine_error(&"Invalid turret sample"))?;
            let [em, thermal, kinetic, explosive, pure] = [
                paper.em,
                paper.thermal,
                paper.kinetic,
                paper.explosive,
                paper.pure,
            ]
            .map(|component| component * factor);
            Ok(Damage {
                em,
                thermal,
                kinetic,
                explosive,
                pure,
                total: em + thermal + kinetic + explosive + pure,
            })
        })
    }
}

impl PreparedDamage {
    pub(crate) fn sample(
        &self,
        request: &TargetDamageGraphRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<TargetDamageGraphEvaluation, EvaluationError> {
        let mut attacker_speed_m_per_s = None;
        let (points, weapon_range_m, turret) = match self.application {
            Application::Vorton {
                range_m,
                applied_dps,
            } => (
                sample_points(
                    &request.distances_m,
                    self.lock_range_m.min(range_m),
                    cancelled,
                    |_| Ok(applied_dps),
                )?,
                Some(range_m),
                None,
            ),
            Application::Drones {
                following,
                ship_max_speed_m_per_s,
                deployed,
            } => {
                let motion = request.attacker.map(|attacker| {
                    (
                        attacker.speed_percent / 100.0 * ship_max_speed_m_per_s,
                        attacker.angle_deg,
                    )
                });
                attacker_speed_m_per_s = motion.map(|(speed, _)| speed);
                let options = request.drone_options.unwrap_or_default();
                let mut range_m = f64::INFINITY;
                if !options.ignore_lock_range {
                    range_m = self.lock_range_m;
                }
                if !options.ignore_drone_control_range {
                    range_m = range_m.min(self.drone_control_range_m);
                }
                let at_attacker = deployed.filter(|drones| match options.mode {
                    DroneGraphMode::Auto => request.target.speed_m_per_s > drones.max_speed_m_per_s,
                    DroneGraphMode::StickToAttacker => true,
                    DroneGraphMode::StickToTarget => false,
                });
                let points = if let Some(drones) = at_attacker {
                    let mut turret = drones.at_attacker;
                    if let Some((speed, angle)) = motion {
                        turret.source.speed_m_per_s = speed.min(drones.max_speed_m_per_s);
                        turret.source.angle_deg = angle;
                    }
                    turret.sample(request, range_m, self.paper_dps, cancelled)?
                } else {
                    sample_points(&request.distances_m, range_m, cancelled, |_| Ok(following))?
                };
                (points, None, None)
            }
            Application::Turret(turret) => (
                turret.sample(request, self.lock_range_m, self.paper_dps, cancelled)?,
                None,
                Some(TargetDamageTurret {
                    optimal_m: turret.gun.optimal_m,
                    falloff_m: turret.gun.falloff_m,
                    tracking: turret.gun.tracking,
                }),
            ),
        };
        Ok(TargetDamageGraphEvaluation {
            x_unit: "m",
            y_unit: "HP/s",
            paper_dps: self.paper_dps,
            active_drones: self.active_drones,
            lock_range_m: self.lock_range_m,
            drone_control_range_m: self.drone_control_range_m,
            attacker_speed_m_per_s,
            weapon_range_m,
            turret,
            points,
        })
    }
}

fn sample_points(
    distances_m: &[f64],
    range_m: f64,
    cancelled: &dyn Fn() -> bool,
    apply: impl Fn(f64) -> Result<Damage, EvaluationError>,
) -> Result<Vec<TargetDamagePoint>, EvaluationError> {
    let mut points = Vec::with_capacity(distances_m.len());
    for &distance_m in distances_m {
        check_cancelled(cancelled)?;
        let dps = if distance_m <= range_m {
            apply(distance_m)?
        } else {
            Damage::default()
        };
        points.push(TargetDamagePoint { distance_m, dps });
    }
    Ok(points)
}
