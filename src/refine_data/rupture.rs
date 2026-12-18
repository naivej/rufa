//! Local Rupture with a Reactive Armor Hardener and Medium Armor Repairer II.

use super::{ACTIVE, EffectTiming, Mod, ModuleRack, ModuleSupport, TypeId, ed, modifier};
use crate::{EvaluationError, Fit, ModuleState, Scenario};

pub(crate) const RUPTURE: TypeId = 629;
pub(crate) const REACTIVE_ARMOR_HARDENER: TypeId = 4403;
const MEDIUM_ARMOR_REPAIRER_II: TypeId = 3530;
const RESISTANCE_PHASING: TypeId = 32797;
const REPAIR_SYSTEMS: TypeId = 3393;
pub(crate) const SKILLS: &[TypeId] = &[REPAIR_SYSTEMS, RESISTANCE_PHASING];

pub(super) const HARDENER_EFFECT: EffectTiming =
    EffectTiming::new(4928, ACTIVE).capacitor(6).duration(73);

pub(crate) const MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(REACTIVE_ARMOR_HARDENER, ModuleRack::Low, true, &[]),
    ModuleSupport::new(MEDIUM_ARMOR_REPAIRER_II, ModuleRack::Low, true, &[]),
];

pub(crate) fn applies(fit: &Fit) -> bool {
    fit.ship_type_id == RUPTURE
        && fit
            .modules
            .iter()
            .any(|module| MODULES.iter().any(|spec| module.type_id == spec.id))
}

pub(crate) fn check_fit(fit: &Fit) -> Result<(), EvaluationError> {
    let invalid = |field| {
        EvaluationError::new(
            "unsupported_reactive_armor_fit",
            field,
            "Use a Rupture with an online or active Reactive Armor Hardener in low slot 0 and an active Medium Armor Repairer II in low slot 1. Supply the modules in that order without other equipment.",
        )
    };
    if let Some(field) = fit.unsupported_equipment(false) {
        return Err(invalid(format!("fit.{field}")));
    }
    if fit.modules.len() != MODULES.len()
        || fit
            .modules
            .iter()
            .zip(MODULES)
            .enumerate()
            .any(|(index, (module, spec))| {
                module.type_id != spec.id
                    || module.slot_index.is_some_and(|slot| slot != index as u32)
                    || module.charge_type_id.is_some()
                    || module.range_m.is_some()
                    || module.spool.is_some()
                    || module.mutation.is_some()
                    || !matches!(module.state, None | Some(ModuleState::Active))
                        && !(index == 0 && module.state == Some(ModuleState::Online))
            })
    {
        return Err(invalid("fit.modules".into()));
    }
    Ok(())
}

pub(crate) fn check_scenario(scenario: &Scenario) -> Result<(), EvaluationError> {
    if !matches!(
        scenario.damage_pattern,
        [25.0, 25.0, 25.0, 25.0] | [0.0, 0.0, 100.0, 0.0]
    ) {
        return Err(EvaluationError::new(
            "unsupported_damage_pattern",
            "scenario.damage_pattern",
            "Use uniform [25,25,25,25] or kinetic [0,0,100,0] incoming damage weights.",
        ));
    }
    Ok(())
}

pub(super) fn skill_effects() -> impl Iterator<Item = (i32, i32, i32, Vec<Mod>)> {
    let group_bonus = |source, target| {
        let mut effect = modifier("LocationGroupModifier", "shipID", source, target, 6, None);
        effect.args.push(ed::EEffectModArg {
            name: "groupID".into(),
            value: ed::EPrimitive::Int(1150), // Armor Resistance Shift Hardener
        });
        vec![effect]
    };
    let skill = RESISTANCE_PHASING as i32;
    [
        (4976, skill, 66, group_bonus(66, 73)),
        (5162, skill, 317, group_bonus(317, 6)),
    ]
    .into_iter()
}
