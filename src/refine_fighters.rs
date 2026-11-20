use refine_core::{
    CountNz, DogmaEffectId, EffectId, EffectMode, Fit as RefineFit, ItemCommon, ItemId, MinionState,
};

use crate::{
    FighterStack, Fit, ImplantSource, ModuleState, Scenario, SystemSecurity, TypeId, refine_data,
};

pub(crate) const THANATOS: TypeId = 23911;
pub(crate) const THANATOS_LOW_SLOTS: u32 = 6;
pub(crate) const FIRBOLG_I: TypeId = 23059;
pub(crate) const FIRBOLG_MAX_QUANTITY: u32 = 6;
pub(crate) const MISSILES: i32 = 6431;
pub(crate) const PRIMARY_ATTACK: i32 = 6465;
pub(crate) const MICROWARPDRIVE: u32 = 6441;
pub(crate) const MICROWARPDRIVE_ISSUE: &str =
    "Firbolg I Microwarpdrive (6441) is outside the qualified fighter scope.";
const DEFAULT_ACTIVE_EFFECT_IDS: [u32; 2] = [MISSILES as u32, PRIMARY_ATTACK as u32];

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
    if let Some(effect_id) = ids.iter().copied().find(|&id| !supports_ability(id)) {
        return Some(if effect_id == MICROWARPDRIVE {
            MICROWARPDRIVE_ISSUE
        } else {
            "Select Missile Attack (6431), Turret Attack (6465), both, or an empty list."
        });
    }
    if ids.len() > DEFAULT_ACTIVE_EFFECT_IDS.len()
        || matches!(ids, [first, second] if first == second)
    {
        return Some("List each enabled fighter ability at most once.");
    }
    None
}

pub(crate) fn supports_ability(effect_id: u32) -> bool {
    DEFAULT_ACTIVE_EFFECT_IDS.contains(&effect_id)
}

pub(crate) fn fit_shape_issue(fit: &Fit) -> Option<(&'static str, &'static str)> {
    if fit.ship_type_id != THANATOS {
        return Some(("fit.ship_type_id", "Use a Thanatos (23911)."));
    }
    match fit.fighters.as_slice() {
        [] => {}
        [squadron] => {
            if squadron.type_id != FIRBOLG_I {
                return Some(("fit.fighters[0].type_id", "Use Firbolg I (23059)."));
            }
            if !(1..=FIRBOLG_MAX_QUANTITY).contains(&squadron.quantity) {
                return Some(("fit.fighters[0].quantity", "Supply one to six fighters."));
            }
            if let Some(detail) = squadron
                .active_effect_ids
                .as_deref()
                .and_then(ability_selection_issue)
            {
                return Some(("fit.fighters[0].active_effect_ids", detail));
            }
        }
        _ => return Some(("fit.fighters", "Supply at most one fighter squadron.")),
    }
    for (field, present) in [
        ("fit.mode_type_id", fit.mode_type_id.is_some()),
        ("fit.cargo", !fit.cargo.is_empty()),
        ("fit.drones", !fit.drones.is_empty()),
        ("fit.implants", !fit.implants.is_empty()),
        ("fit.boosters", !fit.boosters.is_empty()),
    ] {
        if present {
            return Some((field, "Leave this field empty for the Thanatos comparison."));
        }
    }
    let module = match fit.modules.as_slice() {
        [] => return None,
        [module] => module,
        _ => return Some(("fit.modules", "Fit at most one Drone Damage Amplifier II.")),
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
    .find_map(|(invalid, field, detail)| invalid.then_some((field, detail)))
}

pub(crate) fn supports_fitting(fit: &Fit, scenario: &Scenario) -> bool {
    !fit.fighters.is_empty()
        && fit_shape_issue(fit).is_none()
        && scenario.pilot.default_skill_level == 5
        && scenario.pilot.skill_levels.is_empty()
        && scenario.system_security == SystemSecurity::Hisec
        && scenario.damage_pattern == [25.0; 4]
        && scenario.implant_source == ImplantSource::Fit
        && !scenario.factor_reload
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
    squadron.set_effect_modes([MISSILES, PRIMARY_ATTACK].map(|id| {
        let mode = if enabled.contains(&(id as u32)) {
            EffectMode::StateCompliance
        } else {
            EffectMode::ForceStop
        };
        (EffectId::Dogma(DogmaEffectId::from_i32(id)), mode)
    }));
    squadron.get_item_id()
}
