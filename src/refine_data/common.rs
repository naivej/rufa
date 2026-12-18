//! Common module families, checked against Pyfa and its FSD data.
use super::{
    ACTIVE, AFTERBURNER_10MN_II, COMPACT_5MN_MICROWARPDRIVE, EffectTiming, LARGE_SHIELD_EXTENDER_I,
    LARGE_SHIELD_EXTENDER_SUPPORT, Mod, ModuleRack, ModuleSupport, ONLINE, OVERLOAD, PASSIVE,
    SMALL_CORE_DEFENSE_FIELD_EXTENDER_I, TARGET, TypeId, modifier,
};
use refine_core::ed;

pub(super) const REACTOR_CONTROL_UNIT_I: TypeId = 1353;
pub(super) const REACTOR_POWERGRID_PERCENT: i32 = 3_000_145;

pub(super) const MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(REACTOR_CONTROL_UNIT_I, ModuleRack::Low, false, &[]),
    ModuleSupport::new(1403, ModuleRack::Low, false, &[]), // Inertial Stabilizers I
    ModuleSupport::new(2605, ModuleRack::Low, false, &[]), // Nanofiber Internal Structure II
    ModuleSupport::new(1333, ModuleRack::Low, false, &[]), // Reinforced Bulkheads I
    ModuleSupport::new(1335, ModuleRack::Low, false, &[]), // Reinforced Bulkheads II
    ModuleSupport::new(1973, ModuleRack::Mid, true, &[]),  // Sensor Booster I, unscripted
    ModuleSupport::new(12056, ModuleRack::Mid, true, &[]), // 10MN Afterburner I
    ModuleSupport::new(12066, ModuleRack::Mid, true, &[]), // 100MN Afterburner I
    ModuleSupport::new(25861, ModuleRack::High, true, &[]), // Salvager I
    ModuleSupport::new(24348, ModuleRack::High, true, &[]), // Small Tractor Beam I
    ModuleSupport::new(21096, ModuleRack::High, true, &[]), // Cynosural Field Generator I
    ModuleSupport::new(2048, ModuleRack::Low, false, &[]), // Damage Control II
    ModuleSupport::new(3829, ModuleRack::Mid, false, &[]), // Medium Shield Extender I
    LARGE_SHIELD_EXTENDER_SUPPORT,
    ModuleSupport::new(578, ModuleRack::Mid, true, &[]), // Multispectrum Shield Hardener I
    ModuleSupport::new(2281, ModuleRack::Mid, true, &[]), // Multispectrum Shield Hardener II
    ModuleSupport::new(11295, ModuleRack::Low, false, &[]), // 200mm Steel Plates I
    ModuleSupport::new(11297, ModuleRack::Low, false, &[]), // 400mm Steel Plates I
    ModuleSupport::new(11279, ModuleRack::Low, false, &[]), // 1600mm Steel Plates I
    ModuleSupport::new(COMPACT_5MN_MICROWARPDRIVE, ModuleRack::Mid, true, &[]),
    ModuleSupport::new(5975, ModuleRack::Mid, true, &[]), // 50MN Cold-Gas Enduring Microwarpdrive
    ModuleSupport::new(AFTERBURNER_10MN_II, ModuleRack::Mid, true, &[]),
    ModuleSupport::new(448, ModuleRack::Mid, true, &[]), // Warp Scrambler II
    ModuleSupport::new(3244, ModuleRack::Mid, true, &[]), // Warp Disruptor II
];

pub(super) const RIGS: &[TypeId] = &[
    31370,
    31372,
    25948,
    31374, // Capacitor Control Circuit I, small to capital
    31153,
    31155,
    26058,
    31157, // Low Friction Nozzle Joints I, small to capital
    SMALL_CORE_DEFENSE_FIELD_EXTENDER_I,
    31790,
    26088,
    31792, // Core Defense Field Extender I, small to capital
];

/// Hull and module pairs recorded in the pinned local fixtures.
pub(super) fn supports(hull: TypeId, id: TypeId) -> bool {
    let hulls: &[TypeId] = match id {
        448 => &[602, 621, 12743, 37456],
        3244 => &[593, 602, 621],
        578 => &[
            583, 589, 602, 615, 617, 621, 649, 652, 657, 1944, 3514, 4302, 4363, 4388, 16236,
            17703, 22852, 23757, 23911, 23913, 23915, 23917, 23919, 24483, 24698, 32811, 33083,
            34328, 42125, 72907, 73795, 78333, 81040, 92822, 92823, 92824, 92825, 95629, 95741,
        ],
        1333 => &[
            589, 602, 621, 649, 652, 657, 1944, 2863, 3514, 4302, 4363, 4388, 16236, 17703, 20183,
            20185, 20187, 20189, 22852, 23757, 23911, 23913, 23915, 23917, 23919, 24483, 28844,
            28846, 28848, 28850, 32811, 33083, 34328, 34590, 42125, 72907, 78333, 81040, 92282,
            92283, 92284, 92822, 92823, 92824, 92825, 95629, 95741,
        ],
        1335 => &[621, 20185, 20187, 28844],
        1353 => &[
            583, 589, 602, 615, 617, 621, 2863, 3514, 4302, 16236, 17703, 22852, 23757, 23911,
            23913, 23915, 23917, 23919, 24483, 24698, 34328, 34590, 42125, 72907, 73795, 78333,
            81040, 92282, 92283, 92284, 92822, 92823, 92824, 92825, 95629, 95741,
        ],
        1403 => &[
            583, 589, 602, 615, 617, 621, 649, 652, 653, 657, 1944, 2863, 3514, 4302, 4363, 4388,
            16236, 17703, 20183, 20185, 20187, 20189, 22852, 23757, 23911, 23913, 23915, 23917,
            23919, 24483, 24698, 28844, 28846, 28848, 28850, 32811, 34328, 34590, 42125, 72907,
            73795, 78333, 81040, 92282, 92283, 92284, 92822, 92823, 92824, 92825, 95629, 95741,
        ],
        1973 => &[
            583, 589, 602, 615, 617, 621, 3514, 4302, 16236, 17703, 22852, 23757, 23911, 23913,
            23915, 23917, 23919, 24483, 24698, 34328, 42125, 72907, 73795, 78333, 81040, 92822,
            92823, 92824, 92825, 95629, 95741,
        ],
        2048 => &[602, 621, 656, 3514, 12733, 19744, 24698, 42685],
        2281 => &[602, 621, 649, 651, 3514, 12729, 12743, 24698, 78367],
        2605 => &[
            593,
            621,
            2863,
            11196,
            11387,
            19744,
            20189,
            28844,
            28848,
            super::MAGNATE,
            37456,
        ],
        3829 | 11297 => &[
            621, 649, 652, 657, 1944, 4302, 4363, 4388, 32811, 34590, 92282, 92283, 92284, 95629,
            95741,
        ],
        31155 => &[
            621, 649, 652, 653, 657, 1944, 4302, 4363, 4388, 32811, 34590, 92282, 92283, 92284,
            95629, 95741,
        ],
        31790 => &[
            621, 649, 652, 654, 657, 1944, 4302, 4363, 4388, 12745, 16231, 32811, 34590, 92282,
            92283, 92284, 95629, 95741,
        ],
        LARGE_SHIELD_EXTENDER_I => &[
            587, 3514, 12745, 22852, 23757, 23911, 23913, 23915, 23917, 23919, 24483, 24698, 34328,
            42125, 81040, 92822, 92823, 92824, 92825,
        ],
        11279 | 12066 => &[
            3514, 22852, 23757, 23911, 23913, 23915, 23917, 23919, 24483, 24698, 34328, 42125,
            81040, 92822, 92823, 92824, 92825,
        ],
        COMPACT_5MN_MICROWARPDRIVE => &[593, 602, 607, 11196, 17812, super::MAGNATE, 37456],
        5975 => &[621, 12729, 12735, 12745, 12753],
        AFTERBURNER_10MN_II => &[621, 654, 12733, super::DRAKE, 34590],
        11295 => &[
            583, 589, 602, 615, 617, 2863, 16236, 17703, 33083, 72907, 73795, 78333,
        ],
        12056 => &[
            621,
            super::VEXOR,
            649,
            651,
            652,
            656,
            657,
            1944,
            4302,
            4363,
            4388,
            32811,
            34590,
            45534,
            92282,
            92283,
            92284,
            95629,
            95741,
        ],
        21096 => &[
            582, 586, 588, 590, 592, 596, 597, 598, 599, 601, 602, 607, 620, 624, 651, 1944, 2161,
            3766, 11957, 11995, 22428, 29248, 97904,
        ],
        24348 => &[
            602, 621, 649, 652, 657, 1944, 3514, 4363, 4388, 16242, 22852, 23757, 23911, 23913,
            23915, 23917, 23919, 24483, 24698, 32811, 34590, 42125, 81040, 92282, 92283, 92284,
            92822, 92823, 92824, 92825,
        ],
        25861 => &[
            583, 589, 601, 602, 615, 617, 621, 3514, 4302, 16236, 16242, 17703, 22852, 23757,
            23911, 23913, 23915, 23917, 23919, 24483, 24698, 34590, 42125, 72907, 73795, 78333,
            81040, 92282, 92283, 92284, 92822, 92823, 92824, 92825, 95629, 95741,
        ],
        25948 => &[621, 24698, 37607],
        26058 | 26088 => &[24698],
        31153 => &[
            583, 589, 602, 615, 617, 621, 16236, 17703, 72907, 73795, 78333,
        ],
        31157 | 31374 | 31792 => &[
            3514, 22852, 23757, 23911, 23913, 23915, 23917, 23919, 24483, 34328, 42125, 92822,
            92823, 92824, 92825,
        ],
        31370 => &[583, 589, 602, 615, 617, 16236, 17703, 72907, 73795, 78333],
        31372 => &[621, 4302, 34590, 92282, 92283, 92284, 95629, 95741],
        SMALL_CORE_DEFENSE_FIELD_EXTENDER_I => {
            &[583, 589, 593, 602, 16236, 17703, 37456, 72907, 73795, 78333]
        }
        _ => return false,
    };
    hulls.binary_search(&hull).is_ok()
}

// Astronautics Rigging effect 6698 reduces navigation rig drawbacks per level.
pub(super) const EFFECT_SKILLS: &[TypeId] = &[26254, 26261, 3435, 3454];

// Pyfa treats tractor and salvager as active, though FSD labels them target.
// Effect 485 also exists as a synthesized skill effect in the parent; avoid
// duplicate effect IDs when joining these rows. Effect 395 also serves skills.
pub(super) const EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(39, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54),
    EffectTiming::new(50, ONLINE),
    EffectTiming::new(56, ONLINE),
    EffectTiming::new(57, ONLINE),
    EffectTiming::new(58, ONLINE),
    EffectTiming::new(395, PASSIVE),
    EffectTiming::new(446, PASSIVE),
    EffectTiming::new(485, PASSIVE),
    EffectTiming::new(1959, ONLINE),
    EffectTiming::new(2029, ONLINE),
    EffectTiming::new(2255, ACTIVE)
        .capacitor(6)
        .duration(73)
        .optimal(54),
    EffectTiming::new(2644, ONLINE),
    EffectTiming::new(2670, ACTIVE).capacitor(6).duration(73),
    EffectTiming::new(2712, PASSIVE),
    EffectTiming::new(2716, PASSIVE),
    EffectTiming::new(2757, ACTIVE)
        .capacitor(6)
        .duration(73)
        .optimal(54),
    EffectTiming::new(2857, ACTIVE).duration(73),
    EffectTiming::new(2837, ONLINE),
    EffectTiming::new(3035, OVERLOAD),
    EffectTiming::new(3174, OVERLOAD),
    EffectTiming::new(5757, OVERLOAD),
    EffectTiming::new(5901, PASSIVE),
    EffectTiming::new(7047, PASSIVE),
];

pub(super) fn modifiers(effect: i32) -> Vec<Mod> {
    let ship = |from, to, op| modifier("ItemModifier", "shipID", from, to, op, None);
    let group = |from, to, group| {
        let mut effect = modifier("LocationGroupModifier", "shipID", from, to, 8, None);
        effect.args.push(ed::EEffectModArg {
            name: "groupID".into(),
            value: ed::EPrimitive::Int(group),
        });
        effect
    };
    match effect {
        39 => vec![modifier("ItemModifier", "targetID", 105, 104, 2, None)],
        // Pyfa supplies identity values for the unused reactor multipliers.
        50 => vec![ship(134, 479, 4)],
        56 => vec![ship(REACTOR_POWERGRID_PERCENT, 11, 8)],
        57 => vec![ship(146, 263, 4)],
        58 => vec![ship(147, 482, 4)],
        395 => vec![ship(151, 70, 6)],
        // Shared with Shield Management; its skill instance must be separate.
        446 => vec![ship(337, 263, 8)],
        485 => vec![ship(314, 55, 6)],
        1959 => vec![ship(796, 4, 2)],
        2029 => vec![ship(983, 552, 2)],
        2644 => vec![ship(554, 552, 6)],
        2670 => [
            (566, 564),
            (309, 76),
            (1027, 211),
            (1029, 210),
            (1030, 208),
            (1028, 209),
        ]
        .into_iter()
        .map(|(from, to)| ship(from, to, 6))
        .collect(),
        2712 => vec![ship(1138, 265, 6)],
        2716 => vec![ship(1138, 552, 6)],
        2837 => vec![ship(1159, 265, 2)],
        // Pyfa Effect2857 applies only an unpenalized speed bonus. The FSD
        // warp and cloak modifiers are not applied by the pinned handler.
        2857 => vec![ship(20, 37, 8)],
        3035 => [984, 985, 986, 987]
            .into_iter()
            .map(|to| modifier("ItemModifier", "itemID", 1208, to, 8, None))
            .collect(),
        3174 => vec![modifier("ItemModifier", "itemID", 1222, 54, 6, None)],
        5230 => [(984, 271), (985, 272), (986, 273), (987, 274)]
            .into_iter()
            .map(|(from, to)| ship(from, to, 6))
            .collect(),
        5757 => [309, 566, 1027, 1029, 1030, 1028]
            .into_iter()
            .map(|to| modifier("ItemModifier", "itemID", 1936, to, 6, None))
            .collect(),
        5901 => vec![group(310, 50, 78)],
        7047 => [(2753, 46), (2753, 1189), (2757, 379), (2757, 481)]
            .into_iter()
            .flat_map(|(from, target)| [group(from, 30, target), group(from, 50, target)])
            .collect(),
        _ => Vec::new(),
    }
}
