use refine_core::{
    DogmaEffectId, EffectId, Fit as RefineFit, ItemCommon, Lender, ModRack, SecZone,
    SecZoneCorruption, SkillLevel, SolOwned, Src, UnitInterval,
};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    CapacitorOutcome, EvaluationError, Fit, FitBooster, refine_data,
    refine_scenario::{CapacitorSchedule, MERLIN},
};

pub(crate) const SIDE_EFFECTS: [u32; 4] = [2737, 2739, 2745, 2749];
const NEUROTOXIN_CONTROL: u32 = 25538;
const SHARPSHOOTER: u32 = 3311;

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
            "Remove this equipment for the Standard Blue Pill comparison.",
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
        [booster] if booster.type_id == refine_data::STANDARD_BLUE_PILL => {
            if booster.active_side_effect_ids.len() > SIDE_EFFECTS.len()
                || !booster
                    .active_side_effect_ids
                    .iter()
                    .enumerate()
                    .all(|(index, id)| {
                        SIDE_EFFECTS.contains(id)
                            && !booster.active_side_effect_ids[..index].contains(id)
                    })
            {
                return Err(issue(
                    "fit.boosters[0].active_side_effect_ids",
                    "Select distinct Standard Blue Pill effect IDs 2737, 2739, 2745 and 2749.",
                ));
            }
            Ok(checked)
        }
        _ => Err(issue(
            "fit.boosters",
            "Use at most one Standard Blue Pill Booster (9950).",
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
) -> Result<BoosterTurretEvaluation, EvaluationError> {
    let mut sol = SolOwned::new_with_pyfa_compatibility(source);
    sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
    let mut calculation = sol.add_fit();
    calculation.set_ship(refine_data::item_id(MERLIN), None, None);
    calculation.set_character(refine_data::item_id(refine_data::LOCAL_CHARACTER));
    let level =
        SkillLevel::from_i32_checked(i32::from(pilot_level)).expect("qualified Merlin pilot level");
    for skill in [SHARPSHOOTER, NEUROTOXIN_CONTROL] {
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
    let mut modules = calculation.iter_modules(ModRack::High);
    let mut turret = modules
        .next()
        .ok_or_else(|| error("Missing the qualified railgun.".into()))?;
    let optimal = turret
        .get_attr(&refine_data::aid(54))
        .map_err(|failure| error(failure.to_string()))?;
    Ok(BoosterTurretEvaluation {
        turret_optimal_m: optimal.modified.into_f64(),
    })
}

pub(crate) fn measure(
    fit: &mut RefineFit<'_>,
    damage_pattern: [f64; 4],
) -> Result<BoosterEffectsEvaluation, EvaluationError> {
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
    let mut modules = fit.iter_modules(ModRack::High);
    let mut launcher = modules
        .next()
        .ok_or_else(|| error("Missing the qualified launcher.".into()))?;
    let explosion_velocity = launcher
        .get_charge()
        .ok_or_else(|| error("Missing the qualified launcher charge.".into()))?
        .get_attr(&refine_data::aid(653))
        .map_err(|failure| error(failure.to_string()))?
        .modified
        .into_f64();

    Ok(BoosterEffectsEvaluation {
        shield_hp,
        effective_shield_repair_hp_per_s: tank.local.into_f64(),
        effective_passive_shield_hp_per_s: tank.regen.into_f64(),
        capacitor: BoosterCapacitor {
            capacity_gj,
            outcome,
        },
        missile_explosion_velocity_m_per_s: explosion_velocity,
    })
}
