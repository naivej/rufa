use refine_core::{
    CountNz, DogmaEffectId, EffectId, EffectMode, Fit as RefineFit, ItemCommon, ItemId, MinionState,
};

use crate::{
    FighterStack, Fit, ImplantSource, ModuleState, Scenario, SystemSecurity, TypeId, refine_data,
};

pub(crate) const THANATOS: TypeId = 23911;
pub(crate) const THANATOS_LOW_SLOTS: u32 = 6;
pub(crate) const FIRBOLG_I: TypeId = 23059;
pub(crate) const MISSILES: i32 = 6431;
pub(crate) const PRIMARY_ATTACK: i32 = 6465;

pub(crate) fn fit_shape_issue(fit: &Fit) -> Option<(&'static str, &'static str)> {
    if fit.ship_type_id != THANATOS {
        return Some(("fit.ship_type_id", "Use a Thanatos (23911)."));
    }
    let [squadron] = fit.fighters.as_slice() else {
        return Some(("fit.fighters", "Supply exactly one fighter squadron."));
    };
    if squadron.type_id != FIRBOLG_I {
        return Some(("fit.fighters[0].type_id", "Use Firbolg I (23059)."));
    }
    if !(1..=6).contains(&squadron.quantity) {
        return Some(("fit.fighters[0].quantity", "Supply one to six fighters."));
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
    fit_shape_issue(fit).is_none()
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
    // Pyfa defaults both Firbolg attacks to enabled and leaves propulsion off.
    squadron.set_effect_mode(
        &EffectId::Dogma(DogmaEffectId::from_i32(MISSILES)),
        EffectMode::StateCompliance,
    );
    squadron.get_item_id()
}
