//! Scoped Damage Stats distance markers for the registered Ishtar.
use refine_core::{
    AddMode, Direction, ItemCommon, MinionState, ModRack, ModuleState as NativeState, Movement,
    PValue, SecZone, SecZoneCorruption, SkillLevel, SolOwned, Value, stats::StatCritOptions,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    Damage, DroneStack, EvaluationError, Fit, ModuleState, TypeId, catalog,
    refine_data::{self, PreparedLocal, item_id},
    refine_evaluation::paper_damage,
    refine_missile_graph::MissileTarget,
};

pub(crate) const ISHTAR: TypeId = 12005;
pub(crate) const OGRE_II: TypeId = 2446;
const FIELD: &str = "metrics.target_damage_graph";

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetDamageGraphRequest {
    /// One of the recorded target geometries at a 90-degree angle.
    pub target: MissileTarget,
    /// From 1 to 201 strictly increasing ship-to-ship distances, 0 through 100000 m.
    pub distances_m: Vec<f64>,
}

impl TargetDamageGraphRequest {
    pub(crate) fn target_kind(&self) -> Result<TargetKind, EvaluationError> {
        let target = &self.target;
        match (
            target.radius_m,
            target.signature_m,
            target.speed_m_per_s,
            target.angle_deg,
        ) {
            (25.0, 38.0, 350.0, 90.0) => Ok(TargetKind::Small),
            (250.0, 400.0, 60.0, 90.0) => Ok(TargetKind::Large),
            _ => Err(EvaluationError::new(
                "unsupported_graph_target",
                format!("{FIELD}.target"),
                "Use a recorded target: radius/signature/speed 25 m/38 m/350 m/s or 250 m/400 m/60 m/s, both at 90 degrees.",
            )),
        }
    }

    pub(crate) fn validate(&self) -> Result<(), EvaluationError> {
        self.target_kind()?;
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

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct TargetDamageGraphEvaluation {
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    pub paper_dps: Damage,
    pub active_drones: u32,
    pub lock_range_m: f64,
    pub drone_control_range_m: f64,
    pub points: Vec<TargetDamagePoint>,
}

pub(crate) fn check_fit(fit: &Fit) -> Result<u32, EvaluationError> {
    let unsupported = |field, detail| EvaluationError::new("unsupported_graph_fit", field, detail);
    if fit.ship_type_id != ISHTAR {
        return Err(unsupported("fit.ship_type_id", "Use a registered Ishtar."));
    }
    if let Some(field) = fit.unsupported_equipment(true) {
        return Err(EvaluationError::new(
            "unsupported_graph_fit",
            format!("fit.{field}"),
            "The Ishtar has one amplifier and one Ogre II stack.",
        ));
    }
    if fit.mode_type_id.is_some() || !fit.cargo.is_empty() {
        return Err(unsupported(
            "fit",
            "The Ishtar graph uses no mode or cargo.",
        ));
    }
    let [module] = fit.modules.as_slice() else {
        return Err(unsupported(
            "fit.modules",
            "Fit one Drone Damage Amplifier II.",
        ));
    };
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
    Ok(*active_quantity)
}

pub(crate) fn prepare(path: &std::path::Path) -> Result<PreparedLocal, String> {
    let db = catalog::open_verified(path).map_err(|error| error.to_string())?;
    refine_data::prepare_ishtar_graph(&db).map_err(|error| error.to_string())
}

pub(crate) fn calculate(
    source: &PreparedLocal,
    active_drones: u32,
    target_kind: TargetKind,
    request: &TargetDamageGraphRequest,
    cancelled: &dyn Fn() -> bool,
) -> Result<PreparedDamage, EvaluationError> {
    let engine_error = |error: &dyn std::fmt::Display| {
        EvaluationError::new("refine_engine_error", FIELD, error.to_string())
    };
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
                    azimuth: Value::from_f64_checked(request.target.angle_deg)
                        .map_err(|e| engine_error(&e))?,
                    elevation: Value::default(),
                },
                speed: PValue::from_f64_checked(1.0).expect("valid speed fraction"),
            }),
        )
        .get_item_id();
    let mut fit = sol.add_fit();
    let fit_id = fit.get_fit_id();
    fit.set_ship(item_id(ISHTAR), None, None);
    fit.set_character(item_id(refine_data::LOCAL_CHARACTER));
    let all_five = SkillLevel::from_i32_checked(5).expect("valid skill level");
    for &skill in &source.skills {
        fit.add_skill(item_id(skill), all_five)
            .map_err(|e| engine_error(&e))?;
    }
    fit.add_module(
        ModRack::Low,
        AddMode::Append,
        item_id(refine_data::DRONE_DAMAGE_AMPLIFIER_II),
        NativeState::Online,
    )
    .map_err(|e| engine_error(&e))?;
    for _ in 0..active_drones {
        let mut drone = fit.add_drone(item_id(OGRE_II), MinionState::Engaging, None, None);
        let speed = drone
            .get_attr(&refine_core::AttrId::Eve(refine_core::EveAttrId::from_i32(
                37,
            )))
            .map_err(|e| engine_error(&e))?
            .modified
            .into_f64();
        if speed < request.target.speed_m_per_s {
            return Err(EvaluationError::new(
                "unsupported_graph_target",
                FIELD,
                "The fitted drones cannot follow this target.",
            ));
        }
        // In Pyfa automatic mode a mobile drone that can catch the target follows it.
        // Collocating the projected drone with the target gives native zero transversal
        // and zero weapon range. The source ship supplies the separate range cutoffs.
        drone.add_proj(&target).map_err(|e| engine_error(&e))?;
    }
    let mut fit = sol.get_fit(&fit_id).map_err(|e| engine_error(&e))?;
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
    let applied_dps = Damage {
        em,
        thermal,
        kinetic,
        explosive,
        pure,
        total: em + thermal + kinetic + explosive + pure,
    };
    check_cancelled(cancelled)?;
    Ok(PreparedDamage {
        active_drones,
        lock_range_m,
        drone_control_range_m,
        paper_dps,
        applied_dps,
    })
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
    applied_dps: Damage,
}

impl PreparedDamage {
    pub(crate) fn sample(
        &self,
        request: &TargetDamageGraphRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<TargetDamageGraphEvaluation, EvaluationError> {
        let range = self.lock_range_m.min(self.drone_control_range_m);
        let mut points = Vec::with_capacity(request.distances_m.len());
        for &distance_m in &request.distances_m {
            check_cancelled(cancelled)?;
            let dps = if distance_m <= range {
                self.applied_dps
            } else {
                Damage::default()
            };
            points.push(TargetDamagePoint { distance_m, dps });
        }
        Ok(TargetDamageGraphEvaluation {
            x_unit: "m",
            y_unit: "HP/s",
            paper_dps: self.paper_dps,
            active_drones: self.active_drones,
            lock_range_m: self.lock_range_m,
            drone_control_range_m: self.drone_control_range_m,
            points,
        })
    }
}
