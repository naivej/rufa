//! Bounded hauling equipment translated from pinned Pyfa.
use super::{
    ACTIVE, EffectTiming, Mod, ModuleRack, ModuleSupport, ONLINE, PASSIVE, TypeId, modifier,
};
use crate::refine_drones::{COVERT_OPS_CLOAK, HELIOS, INTERDICTION_NULLIFIER};
use crate::{Fit, Pilot};
use refine_core::ed;

pub(super) const MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(10998, ModuleRack::Low, true, &[]), // Warp Core Stabilizer I
    ModuleSupport::new(11640, ModuleRack::Low, true, &[]), // Warp Core Stabilizer II
    ModuleSupport::new(COVERT_OPS_CLOAK, ModuleRack::High, true, &[]),
    ModuleSupport::new(INTERDICTION_NULLIFIER, ModuleRack::High, true, &[]),
    ModuleSupport::new(34489, ModuleRack::Low, false, &[]), // ORE Expanded Cargohold
    ModuleSupport::new(35656, ModuleRack::Mid, true, &[]),  // 10MN Y-S8 Compact Afterburner
    ModuleSupport::new(5839, ModuleRack::Low, false, &[]),  // IFFA Compact Damage Control
    ModuleSupport::new(11370, ModuleRack::High, true, &[]), // Prototype Cloaking Device I
    ModuleSupport::new(6005, ModuleRack::Mid, true, &[]), // 10MN Monopropellant Enduring Afterburner
    ModuleSupport::new(6001, ModuleRack::Mid, true, &[]), // 1MN Y-S8 Compact Afterburner
    ModuleSupport::new(12052, ModuleRack::Mid, true, &[]), // 50MN Microwarpdrive I
    ModuleSupport::new(11577, ModuleRack::High, true, &[]), // Improved Cloaking Device II
    ModuleSupport::new(2553, ModuleRack::Mid, false, &[]), // EM Shield Amplifier II
    ModuleSupport::new(2539, ModuleRack::Mid, false, &[]), // Thermal Shield Amplifier II
    ModuleSupport::new(16303, ModuleRack::Low, true, &[]), // 'Halcyon' Core Equalizer I
    ModuleSupport::new(2299, ModuleRack::Mid, true, &[]), // Kinetic Shield Hardener II
    ModuleSupport::new(2301, ModuleRack::Mid, true, &[]), // EM Shield Hardener II
    ModuleSupport::new(9632, ModuleRack::Mid, true, &[]), // Compact Multispectrum Shield Hardener
    ModuleSupport::new(16299, ModuleRack::Low, true, &[]), // Repose Core Compensation
    ModuleSupport::new(4027, ModuleRack::Mid, true, &[]), // Fleeting Compact Stasis Webifier
    ModuleSupport::new(8517, ModuleRack::Mid, false, &[]), // Medium F-S9 Shield Extender
    ModuleSupport::new(31928, ModuleRack::Mid, false, &[]), // Republic Fleet Medium Shield Extender
    ModuleSupport::new(35662, ModuleRack::Mid, true, &[]), // 500MN Quad LiF Restrained Microwarpdrive
    ModuleSupport::new(3841, ModuleRack::Mid, false, &[]), // Large Shield Extender II
];

pub(super) const RIGS: &[TypeId] = &[
    31117, 31119, 31125, 31161, 31167, 31159, 31177, 31716, 31718, 31754, 31802, 31810,
];
pub(super) const ITEM_EFFECTS: &[(i32, i32)] = &[
    (92284, 5647),
    (34590, 5647),
    (12729, 5266),
    (12735, 5266),
    (12743, 5266),
    (5839, 2302),
    (3841, 21),
    (8517, 21),
    (31928, 21),
];
pub(super) const EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(486, PASSIVE),
    EffectTiming::new(468, PASSIVE),
    EffectTiming::new(704, PASSIVE),
    EffectTiming::new(2795, PASSIVE),
    EffectTiming::new(3726, PASSIVE),
    EffectTiming::new(3727, PASSIVE),
    EffectTiming::new(3029, super::OVERLOAD),
    EffectTiming::new(3032, super::OVERLOAD),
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
    EffectTiming::new(5260, PASSIVE),
    EffectTiming::new(8117, ACTIVE).capacitor(6).duration(3115),
    EffectTiming::new(8121, ACTIVE).capacitor(6).duration(73),
    EffectTiming::new(8123, ONLINE),
    EffectTiming::new(8129, PASSIVE),
    // Pyfa has no nonzero CPU addition for this cloak.
    EffectTiming::new(5261, ONLINE),
];
pub(super) const DEFAULT_EFFECTS: &[i32] = &[607, 980, 5945, 8117, 8121];

pub(super) fn modifiers(effect: i32) -> Vec<Mod> {
    let ship = |from, to, op| modifier("ItemModifier", "shipID", from, to, op, None);
    let cloak = |from, to, op| {
        modifier(
            "LocationRequiredSkillModifier",
            "shipID",
            from,
            to,
            op,
            Some(11579),
        )
    };
    match effect {
        468 => vec![ship(280, 462, 0)],
        486 => vec![ship(338, 479, 8)],
        704 => vec![ship(280, 569, 0)],
        2795 => [(984, 271), (985, 272), (986, 273), (987, 274)]
            .into_iter()
            .map(|(from, to)| ship(from, to, 6))
            .collect(),
        3726 => vec![ship(151, 70, 6)],
        3727 => vec![ship(1076, 37, 6)],
        3029 => vec![modifier("ItemModifier", "itemID", 1208, 984, 8, None)],
        3032 => vec![modifier("ItemModifier", "itemID", 1208, 986, 8, None)],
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
        5260 => vec![cloak(569, 50, 6)],
        8117 => vec![ship(3120, 1538, -1)],
        8121 => vec![ship(105, 104, 2)],
        8123 => vec![ship(3124, 1271, 8)],
        8129 => vec![cloak(462, 306, 6)],
        _ => Vec::new(),
    }
}

/// Translate the transport bonus and Shield Operation source scaling.
pub(super) fn hull_effects() -> impl Iterator<Item = (i32, i32, i32, Vec<Mod>)> {
    let mut cloak_cpu = modifier("LocationGroupModifier", "shipID", 1361, 50, 8, None);
    cloak_cpu.args.push(ed::EEffectModArg {
        name: "groupID".into(),
        value: ed::EPrimitive::Int(330),
    });
    [
        // Effect 486 is shared with shield rigs. Only the skill source scales
        // its rechargeratebonus by skill level before that effect is applied.
        (
            3_000_486,
            3416,
            0,
            vec![modifier("ItemModifier", "itemID", 280, 338, 0, None)],
        ),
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
        2299 => hull == 12729,
        2301 => hull == 649,
        9632 => matches!(hull, 649 | 656 | 42685),
        16299 => hull == 11196,
        31177 => matches!(hull, 11196 | 11387 | 37456),
        4027 => hull == 11387,
        8517 => matches!(hull, 37456 | 42685),
        31928 => hull == 78367,
        35662 => hull == 47271,
        31159 => hull == 42685,
        31716 => hull == 37456,
        31718 => matches!(hull, 656 | 12745),
        31754 => hull == 656,
        31802 => hull == 16231,
        31810 => hull == 78367,
        31117 => hull == 16242,
        31119 => matches!(
            hull,
            649 | 651 | 1944 | 12753 | 652 | 656 | 657 | 12729 | 12733 | 12743
        ),
        31125 => matches!(hull, 651 | 1944 | 12753 | 652 | 12733),
        31161 => hull == 12735,
        10998 => matches!(
            hull,
            655 | 656
                | 3766
                | crate::refine_drones::HELIOS
                | 19744
                | super::MAGNATE
                | 92283
                | 92284
                | 47271
        ),
        11640 => matches!(
            hull,
            653 | 655 | 3766 | 19744 | super::MAGNATE | 92283 | 92284 | 12735 | 34590
        ),
        COVERT_OPS_CLOAK => matches!(
            hull,
            651 | 92283 | 92284 | 12729 | 12733 | 12735 | 12743 | 34590 | HELIOS
        ),
        INTERDICTION_NULLIFIER => hull == HELIOS,
        11370 => matches!(hull, 602 | 606 | 19744 | 605 | 654),
        11577 => matches!(hull, 649 | 653 | 657 | 12745 | 47271),
        16303 => hull == 657,
        6001 => hull == 605,
        12052 => matches!(hull, 12733 | 12745),
        3841 => matches!(hull, 653 | 12729 | 12733 | 12743),
        2553 => matches!(hull, 653 | super::DRAKE | 12729 | 12745),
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

#[cfg(test)]
mod tests {
    use super::super::{Snapshot, aid, item_id, prepare_local};
    use refine_core::{ItemCommon, SkillLevel, SolOwned};

    // Pinned Pyfa: tools/pyfa/shield_recharge.py --check.
    // Guards the shared rig and Shield Operation effect from applying the
    // skill bonus only once, or scaling the rig bonus by skill level.
    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn shield_operation_scales_shared_recharge_effect_only_for_the_skill() {
        let db = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB");
        let connection =
            rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        let source = prepare_local(&Snapshot::load(&connection).unwrap())
            .unwrap()
            .source;
        for (level, expected) in [
            (0, [1_400_000.0, 1_120_000.0, 896_000.0, 1_400_000.0]),
            (3, [1_190_000.0, 952_000.0, 761_600.0, 1_190_000.0]),
            (5, [1_050_000.0, 840_000.0, 672_000.0, 1_050_000.0]),
        ] {
            for (index, (count, online)) in [(0, true), (1, true), (2, true), (1, false)]
                .into_iter()
                .enumerate()
            {
                let mut sol = SolOwned::new(&source);
                let mut fit = sol.add_fit();
                fit.set_ship(item_id(16231), None, None);
                fit.set_character(item_id(1373));
                fit.add_skill(item_id(3416), SkillLevel::from_i32_checked(level).unwrap())
                    .unwrap();
                for _ in 0..count {
                    fit.add_rig(refine_core::AddMode::Append, item_id(31802))
                        .unwrap()
                        .set_state(online);
                }
                let actual = fit
                    .get_ship()
                    .unwrap()
                    .get_attr(&aid(479))
                    .unwrap()
                    .modified
                    .into_f64();
                assert!(
                    (actual - expected[index]).abs() < 1e-6,
                    "skill {level}, rigs {count}, online {online}: {actual}"
                );
            }
        }
    }
}
