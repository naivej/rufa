//! Retained equipment from the pinned archived Drake EFT cases.
use super::{
    ACTIVE, DRAKE, EffectTiming, Mod, ModuleRack, ModuleSupport, ONLINE, PASSIVE, TypeId, modifier,
};

pub(super) const MISSILE_GUIDANCE_COMPUTER_II: TypeId = 35790;
pub(super) const MISSILE_RANGE_SCRIPT: TypeId = 35794;
pub(super) const SHIELD_POWER_RELAY: TypeId = 8335;
pub(super) const MEDIUM_THERMAL_SHIELD_REINFORCER_II: TypeId = 31760;
pub(super) const MISSILE_GUIDANCE_EFFECT: i32 = 6135;

pub(super) const MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(
        MISSILE_GUIDANCE_COMPUTER_II,
        ModuleRack::Mid,
        true,
        &[MISSILE_RANGE_SCRIPT],
    ),
    ModuleSupport::new(SHIELD_POWER_RELAY, ModuleRack::Low, false, &[]),
];

// The relay shares the existing capacitor recharge effect with Cap Recharger I.
pub(super) const ITEM_EFFECTS: &[(i32, i32)] = &[(SHIELD_POWER_RELAY as i32, 51)];

pub(super) const EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(5461, ONLINE),
    EffectTiming::new(6128, PASSIVE),
    EffectTiming::new(6129, PASSIVE),
    EffectTiming::new(6130, PASSIVE),
    EffectTiming::new(6131, PASSIVE),
    EffectTiming::new(MISSILE_GUIDANCE_EFFECT, ACTIVE)
        .capacitor(6)
        .duration(73),
];

pub(super) fn supports(hull: TypeId, id: TypeId) -> bool {
    hull == DRAKE
        && matches!(
            id,
            MISSILE_GUIDANCE_COMPUTER_II | SHIELD_POWER_RELAY | MEDIUM_THERMAL_SHIELD_REINFORCER_II
        )
}

pub(super) fn modifiers(effect: i32) -> Vec<Mod> {
    let item = |domain, from, to, op| modifier("ItemModifier", domain, from, to, op, None);
    match effect {
        5461 => vec![item("shipID", 338, 479, 6)],
        6128 => vec![item("otherID", 2023, 848, 6)],
        6129 => vec![item("otherID", 2024, 847, 6)],
        6130 => vec![item("otherID", 2025, 547, 6)],
        6131 => vec![item("otherID", 2026, 596, 6)],
        MISSILE_GUIDANCE_EFFECT => [(547, 37), (596, 281), (847, 653), (848, 654)]
            .into_iter()
            .map(|(from, to)| {
                modifier(
                    "LocationRequiredSkillModifier",
                    "shipID",
                    from,
                    to,
                    6,
                    Some(3319),
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}
