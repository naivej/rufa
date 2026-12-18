//! Reconnaissance and small-ship module combinations from the pinned Pyfa corpus.
use super::{
    ACTIVE, EffectTiming, Mod, ModuleRack, ModuleSupport, ONLINE, OVERLOAD, PASSIVE, TypeId,
    modifier,
};
use crate::{Fit, Pilot};

pub(super) const MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(2083, ModuleRack::High, true, &[30013]), // Prototype Iris Probe Launcher
    ModuleSupport::new(17938, ModuleRack::High, true, &[30013]), // Core Probe Launcher I
    ModuleSupport::new(3581, ModuleRack::Mid, true, &[]),       // Purloined Sansha Data Analyzer
    ModuleSupport::new(27019, ModuleRack::Mid, true, &[]),      // Civilian Relic Analyzer
    ModuleSupport::new(3634, ModuleRack::High, true, &[]),      // Civilian Gatling Pulse Laser
    ModuleSupport::new(3636, ModuleRack::High, true, &[]),      // Civilian Gatling Autocannon
    ModuleSupport::new(3638, ModuleRack::High, true, &[]),      // Civilian Gatling Railgun
    ModuleSupport::new(3640, ModuleRack::High, true, &[]),      // Civilian Light Electron Blaster
    ModuleSupport::new(21857, ModuleRack::Mid, true, &[]),      // 1MN Civilian Afterburner
    ModuleSupport::new(434, ModuleRack::Mid, true, &[]),        // 5MN Microwarpdrive I
    ModuleSupport::new(5971, ModuleRack::Mid, true, &[]), // 5MN Cold-Gas Enduring Microwarpdrive
    ModuleSupport::new(526, ModuleRack::Mid, true, &[]),  // Stasis Webifier I
    ModuleSupport::new(3242, ModuleRack::Mid, true, &[]), // Warp Disruptor I
    ModuleSupport::new(5439, ModuleRack::Mid, true, &[]), // J5b Enduring Warp Scrambler
    ModuleSupport::new(11563, ModuleRack::Low, false, &[]), // Micro Auxiliary Power Core I
    ModuleSupport::new(11309, ModuleRack::Low, false, &[]), // 400mm Rolled Tungsten Compact Plates
    ModuleSupport::new(18710, ModuleRack::Low, false, &[]), // Centii A-Type Multispectrum Coating
    ModuleSupport::new(486, ModuleRack::High, true, &[185]), // 200mm AutoCannon I with EMP S
    ModuleSupport::new(440, ModuleRack::Mid, true, &[]),  // 5MN Microwarpdrive II
    ModuleSupport::new(527, ModuleRack::Mid, true, &[]),  // Stasis Webifier II
    ModuleSupport::new(380, ModuleRack::Mid, false, &[]), // Small Shield Extender II
    ModuleSupport::new(3831, ModuleRack::Mid, false, &[]), // Medium Shield Extender II
    ModuleSupport::new(8433, ModuleRack::Mid, false, &[]), // Medium Azeotropic Restrained Shield Extender
    ModuleSupport::new(5533, ModuleRack::Low, false, &[]), // Type-D Restrained Inertial Stabilizers
    ModuleSupport::new(4435, ModuleRack::Mid, false, &[]), // Eutectic Compact Cap Recharger
    ModuleSupport::new(6003, ModuleRack::Mid, true, &[]), // 1MN Monopropellant Enduring Afterburner
];

pub(super) const RIGS: &[TypeId] = &[31105, 31620];
pub(super) const EFFECT_SKILLS: &[TypeId] = &[26260, 3302];
pub(super) const EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(63, ONLINE),
    EffectTiming::new(394, PASSIVE),
    EffectTiming::new(627, ONLINE),
    EffectTiming::new(1738, ACTIVE)
        .capacitor(6)
        .duration(73)
        .optimal(54),
    EffectTiming::new(2041, ONLINE),
    EffectTiming::new(2714, PASSIVE),
    EffectTiming::new(2851, PASSIVE),
    EffectTiming::new(3025, OVERLOAD),
    EffectTiming::new(5013, PASSIVE),
];
pub(super) const DEFAULT_EFFECTS: &[i32] = &[1738];
pub(super) const ITEM_EFFECTS: &[(i32, i32)] = &[(380, 21), (3831, 21), (8433, 21), (4435, 51)];

pub(super) fn uses_intrinsic_turret_damage(id: TypeId) -> bool {
    matches!(id, 3634 | 3636 | 3638 | 3640)
}

pub(super) fn supports(hull: TypeId, id: TypeId) -> bool {
    match id {
        2083 => matches!(hull, 2078 | 583),
        17938 => matches!(hull, 605 | 12729 | 45534),
        3581 => matches!(hull, 3532 | 584),
        27019 => hull == 584,
        3634 => matches!(hull, 591 | 596),
        3636 => matches!(hull, 587 | 588),
        3638 => hull == 601,
        3640 => hull == 606,
        21857 => matches!(hull, 587 | 588 | 596 | 601),
        434 => matches!(hull, 583 | 606 | 648 | 11387 | 45534),
        399 => hull == 648, // Shared preview Small Shield Booster I
        5971 => matches!(hull, 602 | 656),
        526 | 3242 | 31620 => hull == 583,
        31105 => matches!(hull, 583 | 11387),
        5439 => hull == 17812,
        11563 => matches!(hull, 599 | 2161),
        11309 => hull == 2161,
        18710 => matches!(hull, 20183 | 28850),
        486 => hull == 653,
        440 => matches!(hull, 11387 | 12729),
        527 => hull == 11387,
        380 => matches!(hull, 654 | 11387),
        5533 => hull == 654,
        3831 => matches!(hull, 593 | 649 | 653 | 654 | 656 | 657 | 78367),
        8433 => hull == 656,
        4435 | 6003 => hull == 16242,
        _ => false,
    }
}

pub(super) fn supports_alternate_pilot(fit: &Fit, pilot: &Pilot) -> bool {
    if pilot.default_skill_level != 0 || !pilot.skill_levels.is_empty() {
        return false;
    }
    let ids: &[TypeId] = match fit.ship_type_id {
        2078 => &[2083],
        3532 => &[3581],
        596 => &[3634, 3651, 21857],
        _ => return false,
    };
    fit.modules
        .iter()
        .all(|module| ids.contains(&module.type_id))
}

pub(super) fn modifiers(effect: i32) -> Vec<Mod> {
    let ship = |from, to, op| modifier("ItemModifier", "shipID", from, to, op, None);
    match effect {
        63 => vec![ship(148, 265, 4)],
        394 => vec![ship(315, 37, 8)],
        627 => vec![ship(549, 11, 2)],
        2041 => [(984, 267), (985, 268), (986, 269), (987, 270)]
            .into_iter()
            .map(|(from, to)| ship(from, to, 6))
            .collect(),
        2714 => vec![modifier(
            "LocationRequiredSkillModifier",
            "shipID",
            1138,
            50,
            8,
            Some(3319),
        )],
        2851 => [117, 114, 116, 118]
            .into_iter()
            .map(|to| {
                modifier(
                    "LocationRequiredSkillModifier",
                    "shipID",
                    213,
                    to,
                    4,
                    Some(3319),
                )
            })
            .collect(),
        3025 => vec![modifier("ItemModifier", "itemID", 1210, 64, 6, None)],
        5013 => vec![modifier(
            "LocationRequiredSkillModifier",
            "shipID",
            1830,
            64,
            8,
            Some(3301),
        )],
        _ => Vec::new(),
    }
}
