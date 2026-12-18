//! Loss-derived mining equipment qualified against Pyfa.
use super::{
    ACTIVE, EffectTiming, Mod, ModuleRack, ModuleSupport, ONLINE, PASSIVE, TypeId, modifier,
};

pub(super) const MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(17482, ModuleRack::High, true, &[]), // Strip Miner I
    ModuleSupport::new(444, ModuleRack::Mid, false, &[]),   // Mining Survey Chipset I
    ModuleSupport::new(22542, ModuleRack::Low, false, &[]), // Mining Laser Upgrade I
    ModuleSupport::new(28576, ModuleRack::Low, false, &[]), // Mining Laser Upgrade II
    ModuleSupport::new(483, ModuleRack::High, true, &[]),   // Miner I
    ModuleSupport::new(1185, ModuleRack::Mid, false, &[]),  // Small Cap Battery I
    ModuleSupport::new(3651, ModuleRack::High, true, &[]),  // Civilian Miner
];

/// These pairs are represented in the pinned family fixtures.
pub(super) fn supports(hull: TypeId, module: TypeId) -> bool {
    match module {
        17482 | 444 | 28576 => matches!(hull, 17476 | 17478 | 22548),
        22542 => matches!(hull, 650 | 17476 | 17478 | 22548),
        483 => matches!(hull, 582 | 650 | 32880),
        1185 => hull == 582,
        3651 => matches!(hull, 588 | 591 | 596 | 601 | 606),
        _ => false,
    }
}

pub(super) const EFFECT_SKILLS: &[TypeId] = &[3386, 22578];
pub(super) const EFFECTS: &[EffectTiming] = &[
    // Pyfa's fitted-module passive effects run only while online. Refine's
    // PASSIVE phase also runs offline, so use ONLINE for these two effects.
    EffectTiming::new(25, ONLINE),
    EffectTiming::new(67, ACTIVE)
        .capacitor(6)
        .duration(73)
        .optimal(54),
    EffectTiming::new(2444, ONLINE),
    EffectTiming::new(8303, PASSIVE),
    EffectTiming::new(8305, PASSIVE),
];
pub(super) const DEFAULT_EFFECTS: &[i32] = &[67];

pub(super) fn modifiers(effect: i32) -> Vec<Mod> {
    match effect {
        25 => vec![modifier("ItemModifier", "shipID", 67, 482, 2, None)],
        2444 => vec![modifier(
            "LocationRequiredSkillModifier",
            "shipID",
            1082,
            50,
            8,
            Some(3386),
        )],
        // Covetor and Mackinaw role bonuses affect cycle and capacitor use.
        8303 => vec![modifier(
            "LocationRequiredSkillModifier",
            "shipID",
            3228,
            6,
            8,
            Some(3386),
        )],
        8305 => vec![modifier(
            "LocationRequiredSkillModifier",
            "shipID",
            3230,
            73,
            8,
            Some(3386),
        )],
        _ => Vec::new(),
    }
}

/// Mining Upgrades reduces the CPU penalty before it reaches each miner.
pub(super) fn skill_effects() -> impl Iterator<Item = (i32, i32, i32, Vec<Mod>)> {
    [(
        2456,
        22578,
        927,
        vec![modifier(
            "LocationRequiredSkillModifier",
            "shipID",
            927,
            1082,
            8,
            Some(22578),
        )],
    )]
    .into_iter()
}
