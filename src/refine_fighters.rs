use refine_core::{
    CountNz, DogmaEffectId, EffectId, EffectMode, Fit as RefineFit, ItemCommon, ItemId,
    MinionState, SolOwned,
    ed::{EAbil, EAbilId, EData, EFloat, EInt, EItemAbil, EItemId},
};

use crate::{
    EvaluationError, FighterSquadron, FighterStack, Fit, ImplantSource, ModuleState, Scenario,
    SystemSecurity, TypeId, refine_data,
};

pub(crate) const THANATOS: TypeId = 23911;
pub(crate) const THANATOS_LOW_SLOTS: u32 = 6;
#[cfg(feature = "mcp-preview")]
pub(crate) const THANATOS_LIGHT_SLOTS: usize = 3;
pub(crate) const FIRBOLG_I: TypeId = 23059;
pub(crate) const FIRBOLGS: [TypeId; 3] = [FIRBOLG_I, 40558, 83583];
pub(crate) const FIRBOLG_TYPES: &str =
    "Use Firbolg I (23059), Firbolg II (40558) or Federation Navy Firbolg (83583).";
pub(crate) const FIRBOLG_MAX_QUANTITY: u32 = 6;
pub(crate) const MAX_SQUADRONS: usize = 4;
pub(crate) const MISSILES: i32 = 6431;
pub(crate) const MICROWARPDRIVE: i32 = 6441;
pub(crate) const PRIMARY_ATTACK: i32 = 6465;
pub(crate) const MISSILE_ABILITY_ID: i32 = 34;
const MISSILE_SALVOS: i32 = 12;
const MISSILE_REARM_SECONDS_PER_SALVO: f64 = 4.0;
pub(crate) const DEFAULT_ACTIVE_EFFECT_IDS: [u32; 2] = [MISSILES as u32, PRIMARY_ATTACK as u32];
const SUPPORTED_EFFECT_IDS: [i32; 3] = [MISSILES, MICROWARPDRIVE, PRIMARY_ATTACK];

pub(crate) fn active_effect_ids(stack: &FighterStack) -> &[u32] {
    stack
        .active_effect_ids
        .as_deref()
        .unwrap_or(&DEFAULT_ACTIVE_EFFECT_IDS)
}

pub(crate) fn has_explicit_abilities(fit: &Fit) -> bool {
    fit.fighters
        .iter()
        .any(|stack| stack.active_effect_ids.is_some())
}

pub(crate) fn ability_selection_issue(ids: &[u32]) -> Option<&'static str> {
    if ids.iter().any(|&id| !supports_ability(id)) {
        return Some("Use Missile Attack (6431), Microwarpdrive (6441), or Turret Attack (6465).");
    }
    if ids.len() > SUPPORTED_EFFECT_IDS.len()
        || ids
            .iter()
            .enumerate()
            .any(|(index, id)| ids[..index].contains(id))
    {
        return Some("List each enabled fighter ability at most once.");
    }
    None
}

pub(crate) fn supports_ability(effect_id: u32) -> bool {
    SUPPORTED_EFFECT_IDS
        .map(|id| id as u32)
        .contains(&effect_id)
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn launched_squadrons(fit: &Fit) -> usize {
    fit.fighters.iter().filter(|stack| stack.active).count()
}

pub(crate) fn fit_shape_issue(fit: &Fit) -> Option<(String, &'static str)> {
    shape_issue(fit, false)
}

pub(crate) fn local_fitting_shape_issue(fit: &Fit) -> Option<(String, &'static str)> {
    shape_issue(fit, true)
}

fn shape_issue(fit: &Fit, allow_carried_firbolgs: bool) -> Option<(String, &'static str)> {
    if fit.ship_type_id != THANATOS {
        return Some(("fit.ship_type_id".into(), "Use a Thanatos (23911)."));
    }
    if fit.fighters.len() > MAX_SQUADRONS {
        return Some((
            "fit.fighters".into(),
            "Supply at most four fighter squadrons.",
        ));
    }
    for (index, squadron) in fit.fighters.iter().enumerate() {
        if !FIRBOLGS.contains(&squadron.type_id) {
            return Some((format!("fit.fighters[{index}].type_id"), FIRBOLG_TYPES));
        }
        if !(1..=FIRBOLG_MAX_QUANTITY).contains(&squadron.quantity) {
            return Some((
                format!("fit.fighters[{index}].quantity"),
                "Supply one to six fighters.",
            ));
        }
        if let Some(detail) = squadron
            .active_effect_ids
            .as_deref()
            .and_then(ability_selection_issue)
        {
            return Some((format!("fit.fighters[{index}].active_effect_ids"), detail));
        }
    }
    for (field, present) in [
        ("fit.mode_type_id", fit.mode_type_id.is_some()),
        (
            "fit.cargo",
            !fit.cargo.is_empty() && (!allow_carried_firbolgs || fit.fighters.is_empty()),
        ),
        ("fit.drones", !fit.drones.is_empty()),
        ("fit.implants", !fit.implants.is_empty()),
        ("fit.boosters", !fit.boosters.is_empty()),
    ] {
        if present {
            return Some((
                field.into(),
                "Leave this field empty for the Thanatos comparison.",
            ));
        }
    }
    if allow_carried_firbolgs {
        if fit.cargo.len() > crate::refine_cargo::MAX_CARGO_STACKS {
            return Some((
                "fit.cargo".into(),
                "Cargo stack count exceeds the local fitting limit.",
            ));
        }
        if let Some(index) = fit
            .cargo
            .iter()
            .position(|stack| stack.type_id != FIRBOLG_I)
        {
            return Some((
                format!("fit.cargo[{index}].type_id"),
                "Use Firbolg I (23059) in cargo.",
            ));
        }
    }
    let module = match fit.modules.as_slice() {
        [] => return None,
        [module] => module,
        _ => {
            return Some((
                "fit.modules".into(),
                "Fit at most one Drone Damage Amplifier II.",
            ));
        }
    };
    [
        (
            module.type_id != refine_data::DRONE_DAMAGE_AMPLIFIER_II,
            "fit.modules[0].type_id",
            "Use Drone Damage Amplifier II (4405).",
        ),
        (
            !matches!(module.state, None | Some(ModuleState::Online)),
            "fit.modules[0].state",
            "Set the amplifier online.",
        ),
        (
            module
                .slot_index
                .is_some_and(|position| position >= THANATOS_LOW_SLOTS),
            "fit.modules[0].slot_index",
            "Use a zero-based low slot from 0 through 5.",
        ),
        (
            module.charge_type_id.is_some(),
            "fit.modules[0].charge_type_id",
            "Leave the amplifier unloaded.",
        ),
        (
            module.mutation.is_some(),
            "fit.modules[0].mutation",
            "Use an unmodified amplifier.",
        ),
        (
            module.range_m.is_some(),
            "fit.modules[0].range_m",
            "Omit range for the fitted amplifier.",
        ),
        (
            module.spool.is_some(),
            "fit.modules[0].spool",
            "Omit spool for the fitted amplifier.",
        ),
    ]
    .into_iter()
    .find_map(|(invalid, field, detail)| invalid.then(|| (field.into(), detail)))
}

pub(crate) fn fitting_scenario_issue(
    scenario: &Scenario,
    allow_damage_weights: bool,
) -> Option<(&'static str, &'static str)> {
    [
        (
            scenario.pilot.default_skill_level != 5,
            "scenario.pilot.default_skill_level",
            "Set the default skill level to 5.",
        ),
        (
            !scenario.pilot.skill_levels.is_empty(),
            "scenario.pilot.skill_levels",
            "Omit individual skill overrides.",
        ),
        (
            scenario.system_security != SystemSecurity::Hisec,
            "scenario.system_security",
            "Use high security.",
        ),
        (
            !allow_damage_weights && scenario.damage_pattern != [25.0; 4],
            "scenario.damage_pattern",
            "Use a weight of 25 for each of the four damage types.",
        ),
        (
            scenario.implant_source != ImplantSource::Fit,
            "scenario.implant_source",
            "Use fit implants.",
        ),
    ]
    .into_iter()
    .find_map(|(invalid, field, detail)| invalid.then_some((field, detail)))
}

pub(crate) fn add_abilities(data: &mut EData) {
    // The pinned Pyfa FighterAbility maps the light attack role to 12
    // missile salvos and 4000 ms of rearming per salvo. Refine takes seconds.
    for (slot, id) in [(0, 24), (1, 4), (2, MISSILE_ABILITY_ID)] {
        let ability_id = EAbilId::from_i32(id);
        let uses_ammunition = id == MISSILE_ABILITY_ID;
        data.abils.data.push(EAbil {
            id: ability_id,
            disallow_hisec: false,
            disallow_lowsec: false,
        });
        for item in FIRBOLGS {
            data.item_abils.data.push(EItemAbil {
                item_id: EItemId::from_i32(item as i32),
                abil_id: ability_id,
                slot: EInt::from_i32(slot),
                cooldown: None,
                charge_count: uses_ammunition.then_some(EInt::from_i32(MISSILE_SALVOS)),
                charge_rearm_duration: uses_ammunition
                    .then_some(EFloat::from_f64(MISSILE_REARM_SECONDS_PER_SALVO)),
            });
        }
    }
}

pub(crate) fn add(fit: &mut RefineFit<'_>, stack: &FighterStack) -> ItemId {
    let state = if stack.active {
        MinionState::Engaging
    } else {
        MinionState::InBay
    };
    let mut squadron = fit.add_fighter(refine_data::item_id(stack.type_id), state, None, None);
    squadron.set_count_override(Some(
        CountNz::from_u32_checked(stack.quantity).expect("qualified fighter count is nonzero"),
    ));
    let enabled = active_effect_ids(stack);
    squadron.set_effect_modes(SUPPORTED_EFFECT_IDS.map(|id| {
        // Refine also lets a deployed but disabled fighter run its MWD. Pyfa suppresses
        // the effect in the bay while retaining the fit's stored selection.
        let mode = if enabled.contains(&(id as u32)) && (id != MICROWARPDRIVE || stack.active) {
            EffectMode::StateCompliance
        } else {
            EffectMode::ForceStop
        };
        (EffectId::Dogma(DogmaEffectId::from_i32(id)), mode)
    }));
    squadron.get_item_id()
}

pub(crate) fn observe(
    sol: &mut SolOwned,
    item_id: &ItemId,
    stack_index: usize,
    stack: &FighterStack,
) -> Result<FighterSquadron, EvaluationError> {
    let error = |detail: String| {
        EvaluationError::new(
            "refine_engine_error",
            format!("fit.fighters[{stack_index}]"),
            detail,
        )
    };
    let mut fighter = sol
        .get_fighter(item_id)
        .map_err(|issue| error(issue.to_string()))?;
    let (active_effect_ids, effective_active_effect_ids) =
        observe_abilities(&mut fighter, stack).map_err(error)?;
    let mut attr = |id| {
        fighter
            .get_attr(&refine_data::aid(id))
            .map(|value| value.modified.into_f64())
            .map_err(|issue| error(issue.to_string()))
    };
    Ok(FighterSquadron {
        stack_index,
        type_id: stack.type_id,
        quantity: stack.quantity,
        active: stack.active,
        active_effect_ids,
        effective_active_effect_ids,
        max_velocity_m_per_s: attr(37)?,
        signature_radius_m: attr(552)?,
    })
}

pub(crate) fn observe_abilities(
    fighter: &mut refine_core::Fighter<'_>,
    stack: &FighterStack,
) -> Result<(Vec<u32>, Vec<u32>), String> {
    let mut effective_active_effect_ids = fighter
        .iter_effects()
        .map_err(|issue| issue.to_string())?
        .filter_map(|(id, info)| match id {
            EffectId::Dogma(id) if info.running && supports_ability(id.into_i32() as u32) => {
                Some(id.into_i32() as u32)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    effective_active_effect_ids.sort_unstable();
    let mut active_effect_ids = active_effect_ids(stack).to_vec();
    active_effect_ids.sort_unstable();
    Ok((active_effect_ids, effective_active_effect_ids))
}
