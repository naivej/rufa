//! Local Tempest repair and projectile attributes from pinned Pyfa v2.70.0.

use super::{ACTIVE, EffectTiming, Mod, ModRack, ModuleSupport, PASSIVE, TypeId, modifier};

pub(super) const MODULES: &[ModuleSupport] = &[ModuleSupport::new(
    super::LARGE_ARMOR_REPAIRER_II,
    ModRack::Low,
    true,
    &[],
)];

pub(super) const ARMOR_REPAIR_EFFECT: i32 = 27;
pub(super) const EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(ARMOR_REPAIR_EFFECT, ACTIVE)
        .capacitor(6)
        .duration(73),
    EffectTiming::new(596, PASSIVE), // Ammunition range multiplier.
    EffectTiming::new(600, PASSIVE), // Ammunition tracking multiplier.
];

// Load these skills only for the qualified Tempest fitting rather than changing
// the reported tracking, range and repair results of every existing local fit.
pub(crate) const EFFECT_SKILLS: &[TypeId] = &[3311, 3312, 3317, 3308, 12203, 3393, 3337];

pub(super) fn modifiers(effect: i32) -> Vec<Mod> {
    match effect {
        596 => vec![modifier("ItemModifier", "otherID", 120, 54, 0, None)],
        600 => vec![modifier("ItemModifier", "otherID", 244, 160, 4, None)],
        _ => Vec::new(),
    }
}

pub(super) fn skill_effects() -> impl Iterator<Item = (i32, i32, i32, Vec<Mod>)> {
    let required = |source, target, skill| {
        modifier(
            "LocationRequiredSkillModifier",
            "shipID",
            source,
            target,
            6,
            Some(skill),
        )
    };
    let hull = super::TEMPEST as i32;
    [
        (290, 3311, 294, vec![required(294, 54, 3300)]),
        (2847, 3312, 767, vec![required(767, 160, 3300)]),
        (298, 3317, 349, vec![required(349, 158, 3300)]),
        (408, 3308, 292, vec![required(292, 64, 3308)]),
        (1020, 12203, 292, vec![required(292, 64, 12203)]),
        (272, 3393, 312, vec![required(312, 73, 3393)]),
        // Minmatar Battleship scales each hull bonus once.
        (
            548,
            3337,
            0,
            vec![modifier("ItemModifier", "shipID", 280, 490, 0, None)],
        ),
        (
            605,
            3337,
            0,
            vec![modifier("ItemModifier", "shipID", 280, 518, 0, None)],
        ),
        (549, hull, 0, vec![required(490, 64, 3308)]),
        (604, hull, 0, vec![required(518, 51, 3308)]),
    ]
    .into_iter()
}
