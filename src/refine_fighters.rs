use refine_core::{
    CountNz, DogmaEffectId, EffectId, EffectMode, Fit as RefineFit, ItemCommon, ItemId, MinionState,
};

use crate::{
    FighterStack, Fit, ImplantSource, ModuleState, Scenario, SystemSecurity, TypeId, refine_data,
};

pub(crate) const THANATOS: TypeId = 23911;
pub(crate) const FIRBOLG_I: TypeId = 23059;
pub(crate) const MISSILES: i32 = 6431;
pub(crate) const PRIMARY_ATTACK: i32 = 6465;

pub(crate) fn supports_fitting(fit: &Fit, scenario: &Scenario) -> bool {
    let [squadron] = fit.fighters.as_slice() else {
        return false;
    };
    fit.ship_type_id == THANATOS
        && squadron.type_id == FIRBOLG_I
        && (1..=6).contains(&squadron.quantity)
        && fit.mode_type_id.is_none()
        && fit.cargo.is_empty()
        && fit.drones.is_empty()
        && fit.implants.is_empty()
        && fit.boosters.is_empty()
        && fit.modules.len() <= 1
        && fit.modules.iter().all(|module| {
            module.type_id == refine_data::DRONE_DAMAGE_AMPLIFIER_II
                && matches!(module.state, None | Some(ModuleState::Online))
                && module.slot_index.is_none_or(|position| position < 6)
                && module.charge_type_id.is_none()
                && module.mutation.is_none()
                && module.range_m.is_none()
                && module.spool.is_none()
        })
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
