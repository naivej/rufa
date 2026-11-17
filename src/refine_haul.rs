//! Bounded hauling equipment translated from pinned Pyfa v2.70.0.
use super::{ACTIVE, EffectTiming, Mod, ModRack, ModuleSupport, ONLINE, PASSIVE, TypeId, modifier};
use crate::{Fit, Pilot};
use refine_core::ed;

pub(super) const MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(10998, ModRack::Low, true, &[]), // Warp Core Stabilizer I
    ModuleSupport::new(11640, ModRack::Low, true, &[]), // Warp Core Stabilizer II
    ModuleSupport::new(11578, ModRack::High, true, &[]), // Covert Ops Cloaking Device II
    ModuleSupport::new(34489, ModRack::Low, false, &[]), // ORE Expanded Cargohold
    ModuleSupport::new(35656, ModRack::Mid, true, &[]), // 10MN Y-S8 Compact Afterburner
    ModuleSupport::new(5839, ModRack::Low, false, &[]), // IFFA Compact Damage Control
    ModuleSupport::new(11370, ModRack::High, true, &[]), // Prototype Cloaking Device I
    ModuleSupport::new(6005, ModRack::Mid, true, &[]),  // 10MN Monopropellant Enduring Afterburner
    ModuleSupport::new(6001, ModRack::Mid, true, &[]),  // 1MN Y-S8 Compact Afterburner
    ModuleSupport::new(12052, ModRack::Mid, true, &[]), // 50MN Microwarpdrive I
    ModuleSupport::new(11577, ModRack::High, true, &[]), // Improved Cloaking Device II
    ModuleSupport::new(2553, ModRack::Mid, false, &[]), // EM Shield Amplifier II
    ModuleSupport::new(2539, ModRack::Mid, false, &[]), // Thermal Shield Amplifier II
    ModuleSupport::new(16303, ModRack::Low, true, &[]), // 'Halcyon' Core Equalizer I
    ModuleSupport::new(3841, ModRack::Mid, false, &[]), // Large Shield Extender II
];

pub(super) const RIGS: &[TypeId] = &[31117, 31119, 31125, 31161, 31167];
pub(super) const ITEM_EFFECTS: &[(i32, i32)] = &[
    (92284, 5647),
    (34590, 5647),
    (12729, 5266),
    (12735, 5266),
    (12743, 5266),
    (5839, 2302),
    (3841, 21),
];
pub(super) const EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(836, PASSIVE),
    EffectTiming::new(856, PASSIVE),
    // Pyfa applies 854 even when the module is offline.
    EffectTiming::new(854, PASSIVE),
    EffectTiming::new(5945, ACTIVE),
    EffectTiming::new(607, ACTIVE),
    EffectTiming::new(980, ACTIVE),
    EffectTiming::new(2052, ONLINE),
    EffectTiming::new(2645, ONLINE),
    EffectTiming::new(2646, ONLINE),
    EffectTiming::new(8121, ACTIVE).capacitor(6).duration(73),
    EffectTiming::new(8123, ONLINE),
    // Pyfa has no nonzero CPU addition for this cloak.
    EffectTiming::new(5261, ONLINE),
];
pub(super) const DEFAULT_EFFECTS: &[i32] = &[607, 980, 5945, 8121];

pub(super) fn modifiers(effect: i32) -> Vec<Mod> {
    let ship = |from, to, op| modifier("ItemModifier", "shipID", from, to, op, None);
    match effect {
        836 => vec![ship(614, 38, 8)],
        856 => vec![ship(624, 600, 6)],
        854 => vec![ship(565, 564, 4)],
        607 | 980 | 5945 => vec![ship(306, 37, 4)],
        2052 => [(984, 271), (985, 272), (986, 273), (987, 274)]
            .into_iter()
            .map(|(from, to)| ship(from, to, 6))
            .collect(),
        2645 => vec![ship(565, 564, 4)],
        2646 => vec![ship(309, 76, 6)],
        8121 => vec![ship(105, 104, 2)],
        8123 => vec![ship(3124, 1271, 8)],
        _ => Vec::new(),
    }
}

/// Pyfa applies the transport skill and cloak CPU bonuses early.
pub(super) fn hull_effects() -> impl Iterator<Item = (i32, i32, i32, Vec<Mod>)> {
    let mut cloak_cpu = modifier("LocationGroupModifier", "shipID", 1361, 50, 8, None);
    cloak_cpu.args.push(ed::EEffectModArg {
        name: "groupID".into(),
        value: ed::EPrimitive::Int(330),
    });
    [
        (
            5647,
            92283,
            0,
            vec![modifier(
                "LocationRequiredSkillModifier",
                "shipID",
                793,
                50,
                8,
                Some(11579),
            )],
        ),
        // Scale the hull's per-level bonus by Transport Ships before applying it.
        (
            3_011_361,
            19719,
            0,
            vec![modifier("ItemModifier", "shipID", 280, 1361, 0, None)],
        ),
        (5266, 12733, 0, vec![cloak_cpu]),
    ]
    .into_iter()
}

/// Qualified type-hull pairs; this does not imply general module support.
pub(super) fn supports(hull: TypeId, id: TypeId) -> bool {
    match id {
        31117 => hull == 16242,
        31119 => matches!(
            hull,
            651 | 1944 | 12753 | 652 | 656 | 657 | 12729 | 12733 | 12743
        ),
        31125 => matches!(hull, 651 | 1944 | 12753 | 652 | 12733),
        31161 => hull == 12735,
        10998 => matches!(hull, 655 | 3766 | 19744 | 92283 | 92284),
        11640 => matches!(
            hull,
            653 | 655 | 3766 | 19744 | 92283 | 92284 | 12735 | 34590
        ),
        11578 => matches!(
            hull,
            651 | 92283 | 92284 | 12729 | 12733 | 12735 | 12743 | 34590
        ),
        11370 => matches!(hull, 602 | 606 | 19744 | 605 | 654),
        11577 => matches!(hull, 653 | 657 | 12745),
        16303 => hull == 657,
        6001 => hull == 605,
        12052 => hull == 12733,
        3841 => matches!(hull, 653 | 12729 | 12733 | 12743),
        2553 => matches!(hull, 653 | 12729 | 12745),
        2539 => hull == 653,
        6005 => hull == 1944,
        31167 => matches!(hull, 92283 | 92284 | 34590),
        5839 => matches!(hull, 92283 | 92284),
        35656 => matches!(hull, 654 | 92283 | 92284),
        34489 => matches!(hull, 28846 | 28850),
        _ => false,
    }
}

pub(super) fn supports_alternate_pilot(fit: &Fit, pilot: &Pilot) -> bool {
    let hull = fit.ship_type_id;
    let rigs: &[TypeId] = match hull {
        651 | 652 | 1944 | 12753 => &[31119, 31125],
        656 => &[31119],
        16242 => &[31117],
        _ => &[],
    };
    let contains_only = |ids: &[TypeId]| {
        fit.modules
            .iter()
            .all(|module| ids.contains(&module.type_id))
    };
    match pilot.default_skill_level {
        0 if pilot.skill_levels.is_empty() => match hull {
            654 => contains_only(&[35656]),
            92283 | 92284 => contains_only(&[11640, 5839, 35656, 11578, 31167]),
            28846 | 28850 => contains_only(&[34489]),
            _ if !rigs.is_empty() => fit
                .modules
                .iter()
                .all(|module| module.type_id == 1319 || rigs.contains(&module.type_id)),
            _ => false,
        },
        5 if !rigs.is_empty() => {
            pilot.skill_levels.len() == 1
                && pilot.skill_levels.contains_key(&26254)
                && contains_only(rigs)
        }
        5 => {
            let modules: &[TypeId] = match hull {
                12729 | 12743 => &[11578, 31119],
                12733 => &[11578, 31119, 1319, 1405],
                12735 => &[11578, 31161],
                _ => return false,
            };
            pilot.skill_levels.len() == 1
                && pilot.skill_levels.contains_key(&19719)
                && contains_only(modules)
        }
        _ => false,
    }
}
