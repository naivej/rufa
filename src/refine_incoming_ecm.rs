//! Incoming ECM from a drone stack and independent Scarab squadrons on the capacitor Kestrel.

use refine_core::{
    CountNz, DogmaEffectId, EffectId, EffectMode, FitId, ItemCommon, MinionState, PValue, SolOwned,
    ed::{EAbil, EAbilId, EData, EInt, EItemAbil, EItemId},
    stats::StatSensorsKind,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{EvaluationError, Fit, TypeId, refine_data, refine_fighters, refine_scenario};

pub(crate) const HORNET_EC_300: TypeId = 23707;
pub(crate) const DRONES: [TypeId; 3] = [HORNET_EC_300, 23705, 23473];
pub(crate) const SCARABS: [TypeId; 3] = [40345, 40569, 83592];
pub(crate) const ECM: u32 = 6437;
pub(crate) const MWD: u32 = refine_fighters::MICROWARPDRIVE as u32;
pub(crate) const MAX_QUANTITY: u32 = 3;
pub(crate) const GRAVIMETRIC_COMPENSATION: TypeId = 33000;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectedDrones {
    /// Hornet EC-300 (23707), Vespa EC-600 (23705) or Wasp EC-900 (23473).
    pub type_id: TypeId,
    #[schemars(range(min = 1, max = 5))]
    pub active_drones: u8,
    /// Distance to the Kestrel in meters. Omit for Pyfa's unset distance.
    #[schemars(range(min = 0))]
    pub range_m: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct ProjectedFighter {
    pub type_id: TypeId,
    pub quantity: u32,
    pub active: bool,
    pub range_m: Option<f64>,
    /// Selected abilities, including any that do not affect the recipient.
    pub active_effect_ids: Vec<u32>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Sources {
    pub(crate) drones: Option<ProjectedDrones>,
    pub(crate) fighters: Vec<ProjectedFighter>,
}

impl Sources {
    pub(crate) fn is_empty(&self) -> bool {
        self.drones.is_none() && self.fighters.is_empty()
    }

    pub(crate) fn hornets(active_drones: u8, range_m: f64) -> Self {
        Self {
            drones: Some(ProjectedDrones {
                type_id: HORNET_EC_300,
                active_drones,
                range_m: Some(range_m),
            }),
            fighters: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct ProjectedSquadron {
    pub stack_index: usize,
    #[serde(flatten)]
    pub stack: ProjectedFighter,
    /// Only ECM projects onto the Kestrel. Microwarpdrive is a local ability.
    pub projected_effect_ids: Vec<u32>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct IncomingEcmEvaluation {
    pub drone_type_id: Option<TypeId>,
    pub active_drones: u8,
    /// Null when there is no stored drone distance.
    pub range_m: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub projected_fighters: Vec<ProjectedSquadron>,
    pub sensor_type: SensorType,
    pub sensor_strength: f64,
    /// Independent attempts by each drone and by each squadron using ECM.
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
            "Supply zero to five active ECM drones.",
        ));
    }
    validate_range(range_m)
}

pub(crate) fn validate_range(range_m: f64) -> Result<(), EvaluationError> {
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

pub(crate) fn add_abilities(data: &mut EData) {
    // Refine associates ability 12 with fighterAbilityECM. The shared
    // Microwarpdrive (4) was already registered for Firbolg I.
    data.abils.data.push(EAbil {
        id: EAbilId::from_i32(12),
        disallow_hisec: false,
        disallow_lowsec: false,
    });
    for id in SCARABS {
        for (slot, ability) in [(0, 12), (1, 4)] {
            data.item_abils.data.push(EItemAbil {
                item_id: EItemId::from_i32(id as i32),
                abil_id: EAbilId::from_i32(ability),
                slot: EInt::from_i32(slot),
                cooldown: None,
                charge_count: None,
                charge_rearm_duration: None,
            });
        }
    }
}

fn distance(value: Option<f64>) -> Result<PValue, EvaluationError> {
    PValue::from_f64_checked(value.unwrap_or(0.0)).map_err(|err| error("range_m", err))
}

pub(crate) fn measure(
    sol: &mut SolOwned,
    recipient: FitId,
    sources: &Sources,
) -> Result<IncomingEcmEvaluation, EvaluationError> {
    let mut target = sol
        .get_fit(&recipient)
        .map_err(|err| error("sensor_strength", err))?;
    let ship_id = target
        .get_ship()
        .ok_or_else(|| error("sensor_strength", "Refine did not fit the Kestrel"))?
        .get_item_id();
    if let Some(stack) = sources.drones.filter(|s| s.active_drones != 0) {
        let range = distance(stack.range_m)?;
        let mut source = sol.add_fit();
        for _ in 0..stack.active_drones {
            source
                .add_drone(
                    refine_data::item_id(stack.type_id),
                    MinionState::Engaging,
                    None,
                    None,
                )
                .add_proj(&ship_id)
                .map_err(|err| error("jam_chance_pct", err))?
                .set_range(range);
        }
    }
    let mut projected_fighters = Vec::with_capacity(sources.fighters.len());
    if !sources.fighters.is_empty() {
        let mut source = sol.add_fit();
        for (stack_index, stack) in sources.fighters.iter().enumerate() {
            let state = if stack.active {
                MinionState::Engaging
            } else {
                MinionState::InBay
            };
            let mut fighter =
                source.add_fighter(refine_data::item_id(stack.type_id), state, None, None);
            fighter.set_count_override(Some(
                CountNz::from_u32_checked(stack.quantity).expect("positive Scarab count"),
            ));
            // Pyfa runs only projected abilities of active squadrons here.
            fighter.set_effect_modes([ECM, MWD].map(|id| {
                let mode = if id == ECM && stack.active && stack.active_effect_ids.contains(&id) {
                    EffectMode::StateCompliance
                } else {
                    EffectMode::ForceStop
                };
                (EffectId::Dogma(DogmaEffectId::from_i32(id as i32)), mode)
            }));
            fighter
                .add_proj(&ship_id)
                .map_err(|err| error("jam_chance_pct", err))?;
            // Fighter::get_proj returns the ranged handle for this connection.
            fighter
                .get_proj(&ship_id)
                .map_err(|err| error("range_m", err))?
                .set_range(distance(stack.range_m)?);
            let projected_effect_ids = fighter
                .iter_effects()
                .map_err(|err| error("projected_fighters", err))?
                .filter_map(|(id, info)| match id {
                    EffectId::Dogma(id) if info.running && id.into_i32() == ECM as i32 => Some(ECM),
                    _ => None,
                })
                .collect();
            projected_fighters.push(ProjectedSquadron {
                stack_index,
                stack: stack.clone(),
                projected_effect_ids,
            });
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
        drone_type_id: sources.drones.map(|s| s.type_id),
        active_drones: sources.drones.map_or(0, |s| s.active_drones),
        range_m: sources.drones.and_then(|s| s.range_m),
        projected_fighters,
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
