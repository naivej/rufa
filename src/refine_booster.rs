use refine_core::{
    DogmaEffectId, EffectId, Fit as RefineFit, ItemCommon, Lender, ModuleRack, SecZone,
    SecZoneCorruption, SkillLevel, SolOwned, Src, UnitInterval,
};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    CapacitorOutcome, EvaluationError, Fit, FitBooster, TypeId, refine_data,
    refine_scenario::{CapacitorSchedule, MERLIN},
};

const NEUROTOXIN_CONTROL: u32 = 25538;
const SHARPSHOOTER: u32 = 3311;

// Pyfa displays these effects in this order, with their English display names.
const SIDE_EFFECTS: [(u32, i32, &str); 4] = [
    (2737, 1143, "Shield Capacity"),
    (2739, 1144, "Turret Optimal Range"),
    (2745, 1150, "Cap Capacity"),
    (2749, 1147, "Missile Explosion Velocity"),
];

fn side_effects(type_id: TypeId) -> &'static [(u32, i32, &'static str)] {
    match type_id {
        9950 | 10155 | 10156 => &SIDE_EFFECTS,
        _ => &[],
    }
}

pub(crate) fn supports_side_effect(type_id: TypeId, effect_id: u32) -> bool {
    side_effects(type_id)
        .iter()
        .any(|&(id, _, _)| id == effect_id)
}

pub(crate) fn effect_choices(type_id: TypeId) -> &'static str {
    if side_effects(type_id).is_empty() {
        "This booster has no selectable side effects."
    } else {
        "Select distinct effect IDs from 2737, 2739, 2745 and 2749."
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct BoosterEffectsEvaluation {
    pub shield_hp: f64,
    /// Recharge from the active shield booster after resistance, in EHP/s.
    pub effective_shield_repair_hp_per_s: f64,
    /// Passive regeneration at 25% shield after resistance, in EHP/s.
    pub effective_passive_shield_hp_per_s: f64,
    pub capacitor: BoosterCapacitor,
    pub missile_explosion_velocity_m_per_s: f64,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct BoosterTurretEvaluation {
    /// The Merlin's fitted railgun optimal range with its loaded charge, in metres.
    pub turret_optimal_m: f64,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct FittedBoosterEvaluation<T> {
    #[serde(flatten)]
    pub metrics: T,
    /// The fitted booster row, or an empty list.
    pub fitted_boosters: Vec<FittedBooster>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct FittedBooster {
    pub type_id: TypeId,
    pub active: bool,
    /// The booster slot number displayed in Pyfa, starting at one.
    pub slot: i32,
    /// All selectable effects in stock display order, including disabled effects.
    pub side_effects: Vec<FittedBoosterSideEffect>,
    /// Duration in milliseconds as modified by the pilot's Biology skill.
    pub duration_ms: f64,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct FittedBoosterSideEffect {
    pub effect_id: u32,
    pub display_name: &'static str,
    /// A selected effect remains selected while the parent booster is inactive.
    pub selected: bool,
    /// The signed penalty in percentage points after Neurotoxin Control.
    pub penalty_percent: f64,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct BoosterCapacitor {
    pub capacity_gj: f64,
    pub outcome: CapacitorOutcome,
}

pub(crate) enum CheckedBoosterFit<'a> {
    Kestrel(&'a Fit),
    Merlin(&'a Fit),
}

pub(crate) fn check_fit(fit: &Fit) -> Result<CheckedBoosterFit<'_>, EvaluationError> {
    let issue = |field, detail| EvaluationError::new("unsupported_booster_fit", field, detail);
    let checked = match fit.ship_type_id {
        refine_data::KESTREL => CheckedBoosterFit::Kestrel(fit),
        MERLIN => CheckedBoosterFit::Merlin(fit),
        _ => {
            return Err(issue(
                "fit.ship_type_id",
                "Use the example Kestrel or the Merlin from describe_environment.capacitor.",
            ));
        }
    };
    if let Some(field) = [
        ("fit.mode_type_id", fit.mode_type_id.is_some()),
        ("fit.cargo", !fit.cargo.is_empty()),
        ("fit.drones", !fit.drones.is_empty()),
        ("fit.fighters", !fit.fighters.is_empty()),
        ("fit.implants", !fit.implants.is_empty()),
    ]
    .into_iter()
    .find_map(|(field, present)| present.then_some(field))
    {
        return Err(issue(
            field,
            "Remove this equipment for the booster comparison.",
        ));
    }
    let booster_fit_error = |error: EvaluationError| {
        EvaluationError::new("unsupported_booster_fit", error.field, error.detail)
    };
    match checked {
        CheckedBoosterFit::Kestrel(_) => {
            if !crate::refine_scenario::check_kestrel_module_layout(fit, false)
                .map_err(booster_fit_error)?
            {
                return Err(issue(
                    "fit.modules",
                    "Use the slots and charges in describe_environment.capacitor.example_eft.",
                ));
            }
        }
        CheckedBoosterFit::Merlin(_) => CapacitorSchedule::Railgun
            .check_module_layout(fit)
            .map_err(booster_fit_error)?,
    }
    match fit.boosters.as_slice() {
        [] => Ok(checked),
        [booster] if refine_data::COMPARISON_BOOSTERS.contains(&booster.type_id) => {
            if booster.active_side_effect_ids.len() > side_effects(booster.type_id).len()
                || !booster
                    .active_side_effect_ids
                    .iter()
                    .enumerate()
                    .all(|(index, id)| {
                        supports_side_effect(booster.type_id, *id)
                            && !booster.active_side_effect_ids[..index].contains(id)
                    })
            {
                return Err(issue(
                    "fit.boosters[0].active_side_effect_ids",
                    effect_choices(booster.type_id),
                ));
            }
            Ok(checked)
        }
        _ => Err(issue(
            "fit.boosters",
            "Use at most one Blue Pill Booster or AIR Overclocker Booster III (63821).",
        )),
    }
}

pub(crate) fn install(fit: &mut RefineFit<'_>, state: &FitBooster) -> Result<(), EvaluationError> {
    let mut booster = fit.add_booster(refine_data::item_id(state.type_id));
    booster.set_state(state.active);
    for &id in &state.active_side_effect_ids {
        let effect = EffectId::Dogma(DogmaEffectId::from_i32(id as i32));
        booster
            .get_side_effect(&effect)
            .map_err(|error| {
                EvaluationError::new(
                    "refine_engine_error",
                    "fit.boosters[0].active_side_effect_ids",
                    error.to_string(),
                )
            })?
            .set_state(true);
    }
    Ok(())
}

pub(crate) fn evaluate_merlin(
    source: &Src,
    fit: &Fit,
    pilot_level: u8,
    include_fitted_boosters: bool,
) -> Result<FittedBoosterEvaluation<BoosterTurretEvaluation>, EvaluationError> {
    let mut sol = SolOwned::new_with_pyfa_compatibility(source);
    sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
    let mut calculation = sol.add_fit();
    calculation.set_ship(refine_data::item_id(MERLIN), None, None);
    calculation.set_character(refine_data::item_id(refine_data::LOCAL_CHARACTER));
    let level =
        SkillLevel::from_i32_checked(i32::from(pilot_level)).expect("qualified Merlin pilot level");
    let biology =
        (include_fitted_boosters && !fit.boosters.is_empty()).then_some(refine_data::BIOLOGY);
    for skill in [SHARPSHOOTER, NEUROTOXIN_CONTROL]
        .into_iter()
        .chain(biology)
    {
        calculation
            .add_skill(refine_data::item_id(skill), level)
            .map_err(|error| {
                EvaluationError::new("refine_engine_error", "scenario.pilot", error.to_string())
            })?;
    }
    CapacitorSchedule::Railgun.add_module(&mut calculation, None)?;
    if let Some(booster) = fit.boosters.first() {
        install(&mut calculation, booster)?;
    }
    let error = |detail: String| {
        EvaluationError::new("refine_engine_error", "metrics.turret_optimal_m", detail)
    };
    let optimal = calculation
        .iter_modules(ModuleRack::High)
        .next()
        .ok_or_else(|| error("Missing the qualified railgun.".into()))?
        .get_attr(&refine_data::aid(54))
        .map_err(|failure| error(failure.to_string()))?;
    Ok(FittedBoosterEvaluation {
        metrics: BoosterTurretEvaluation {
            turret_optimal_m: optimal.modified.into_f64(),
        },
        fitted_boosters: fitted_boosters(&mut calculation, include_fitted_boosters)?,
    })
}

pub(crate) fn measure(
    fit: &mut RefineFit<'_>,
    damage_pattern: [f64; 4],
    include_fitted_boosters: bool,
) -> Result<FittedBoosterEvaluation<BoosterEffectsEvaluation>, EvaluationError> {
    let error = |detail: String| {
        EvaluationError::new("refine_engine_error", "metrics.booster_effects", detail)
    };
    let mut stats = fit.stats();
    let shield_hp = stats
        .get_stat_hp()
        .map_err(|failure| error(failure.to_string()))?
        .shield
        .buffer
        .into_f64();
    let tank = stats
        .get_stat_erps(
            Some(crate::refine_tank::damage_profile(damage_pattern)?),
            Default::default(),
            UnitInterval::from_f64_clamped(0.25),
        )
        .map_err(|failure| error(failure.to_string()))?
        .shield
        .ok_or_else(|| error("Missing shield repair and recharge.".into()))?;
    let capacity_gj = stats
        .get_stat_cap_amount()
        .map_err(|failure| error(failure.to_string()))?
        .into_f64();
    let outcome = crate::refine_scenario::measure(fit, false, None)?.outcome;
    let explosion_velocity = fit
        .iter_modules(ModuleRack::High)
        .next()
        .ok_or_else(|| error("Missing the qualified launcher.".into()))?
        .get_charge()
        .ok_or_else(|| error("Missing the qualified launcher charge.".into()))?
        .get_attr(&refine_data::aid(653))
        .map_err(|failure| error(failure.to_string()))?
        .modified
        .into_f64();

    Ok(FittedBoosterEvaluation {
        metrics: BoosterEffectsEvaluation {
            shield_hp,
            effective_shield_repair_hp_per_s: tank.local.into_f64(),
            effective_passive_shield_hp_per_s: tank.regen.into_f64(),
            capacitor: BoosterCapacitor {
                capacity_gj,
                outcome,
            },
            missile_explosion_velocity_m_per_s: explosion_velocity,
        },
        fitted_boosters: fitted_boosters(fit, include_fitted_boosters)?,
    })
}

fn fitted_boosters(
    fit: &mut RefineFit<'_>,
    include_fitted_boosters: bool,
) -> Result<Vec<FittedBooster>, EvaluationError> {
    if !include_fitted_boosters {
        return Ok(Vec::new());
    }
    let error = |detail: String| {
        EvaluationError::new(
            "refine_engine_error",
            "metrics.fitted_booster_effects",
            detail,
        )
    };
    let mut boosters = fit.iter_boosters();
    let Some(mut booster) = boosters.next() else {
        return Ok(Vec::new());
    };
    let type_id = booster.get_type_id().into_i32() as TypeId;
    let side_effects = side_effects(type_id)
        .iter()
        .map(|&(effect_id, penalty_attr, display_name)| {
            let effect = EffectId::Dogma(DogmaEffectId::from_i32(effect_id as i32));
            Ok(FittedBoosterSideEffect {
                effect_id,
                display_name,
                selected: booster
                    .get_side_effect(&effect)
                    .map_err(|failure| error(failure.to_string()))?
                    .get_state(),
                penalty_percent: booster
                    .get_attr(&refine_data::aid(penalty_attr))
                    .map_err(|failure| error(failure.to_string()))?
                    .modified
                    .into_f64(),
            })
        })
        .collect::<Result<Vec<_>, EvaluationError>>()?;
    Ok(vec![FittedBooster {
        type_id,
        active: booster.get_state(),
        slot: booster
            .get_slot()
            .ok_or_else(|| error("Missing the fitted booster slot.".into()))?
            .into_i32(),
        side_effects,
        duration_ms: booster
            .get_attr(&refine_data::aid(330))
            .map_err(|failure| error(failure.to_string()))?
            .modified
            .into_f64(),
    }])
}
