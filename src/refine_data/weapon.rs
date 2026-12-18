//! Narrow weapon data translated from pinned Pyfa.
use super::{
    DRAKE, HEAVY_MISSILE_LAUNCHER_I, HEAVY_MISSILE_LAUNCHER_II, Mod, ModuleSupport,
    SCOURGE_FURY_HEAVY_MISSILE, SCOURGE_HEAVY_MISSILE, TypeId, VULTURE, modifier,
};
use refine_core::{ModuleRack, ed};

pub(super) const MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(
        super::DUAL_150MM_RAILGUN_I,
        ModuleRack::High,
        true,
        &[super::ANTIMATTER_CHARGE_M],
    ),
    ModuleSupport::new(10678, ModuleRack::High, true, &[222]),
    ModuleSupport::new(572, ModuleRack::High, true, &[238]),
    ModuleSupport::new(1875, ModuleRack::High, true, &[210]),
    ModuleSupport::new(
        super::HOWITZER_ARTILLERY_II,
        ModuleRack::High,
        true,
        &[super::EMP_L],
    ),
    ModuleSupport::new(
        HEAVY_MISSILE_LAUNCHER_I,
        ModuleRack::High,
        true,
        &[SCOURGE_HEAVY_MISSILE],
    ),
    ModuleSupport::new(
        HEAVY_MISSILE_LAUNCHER_II,
        ModuleRack::High,
        true,
        &[SCOURGE_FURY_HEAVY_MISSILE],
    ),
];

// These skills affect the qualified weapons even when they are not prerequisites.
pub(super) const EFFECT_SKILLS: &[TypeId] = &[3300, 3310, 3315];

pub(super) fn skill_effects() -> impl Iterator<Item = (i32, i32, i32, Vec<Mod>)> {
    let scope = |skill| {
        modifier(
            "LocationRequiredSkillModifier",
            "shipID",
            292,
            64,
            8,
            Some(skill),
        )
    };
    let mut hybrid = modifier("LocationGroupModifier", "shipID", 292, 64, 8, None);
    hybrid.args.push(ed::EEffectModArg {
        name: "groupID".into(),
        value: ed::EPrimitive::Int(74),
    });
    [
        (173, 3301, 292, vec![scope(3301)]),
        (160, 3304, 292, vec![scope(3304)]),
        (157, 3307, 292, vec![scope(3307)]),
        // Effect 7097 already scales Surgical Strike's attribute once.
        (589, 3315, 0, vec![hybrid]),
    ]
    .into_iter()
}

/// Hull bonuses used by the narrow weapon points below.
pub(super) fn hull_effects() -> impl Iterator<Item = (i32, i32, i32, Vec<Mod>)> {
    let scale_hull_bonus = |attribute| modifier("ItemModifier", "shipID", 280, attribute, 0, None);
    let launcher_group = |group| {
        let mut m = modifier("LocationGroupModifier", "shipID", 487, 51, 8, None);
        m.args.push(ed::EEffectModArg {
            name: "groupID".into(),
            value: ed::EPrimitive::Int(group),
        });
        m
    };
    [
        // Ship attributes are multiplied once by their respective skill levels.
        (3_010_898, 3330, 0, vec![scale_hull_bonus(463)]),
        (3_015_131, 3334, 0, vec![scale_hull_bonus(487)]),
        // Condor: missile charges requiring Missile Launcher Operation.
        (
            898,
            583,
            0,
            vec![modifier(
                "LocationRequiredSkillModifier",
                "shipID",
                463,
                117,
                8,
                Some(3319),
            )],
        ),
        // Caracal: heavy, rapid light and heavy assault launcher groups.
        (
            5131,
            621,
            0,
            [510, 511, 771].into_iter().map(launcher_group).collect(),
        ),
    ]
    .into_iter()
}

pub(super) fn drake_effects() -> impl Iterator<Item = (i32, i32, i32, Vec<Mod>)> {
    const CALDARI_BATTLECRUISER: i32 = 33096;
    const HEAVY_MISSILES: i32 = 3324;
    const HEAVY_MISSILE_SPECIALIZATION: i32 = 20211;
    let hull = DRAKE as i32;
    let required = |source, target, skill| {
        modifier(
            "LocationRequiredSkillModifier",
            "shipID",
            source,
            target,
            8,
            Some(skill),
        )
    };
    let direct = |source, target, operation| {
        modifier("ItemModifier", "shipID", source, target, operation, None)
    };
    [
        (5286, CALDARI_BATTLECRUISER, 0, vec![direct(280, 743, 0)]),
        (5340, hull, 0, vec![required(743, 117, HEAVY_MISSILES)]),
        (6175, hull, 0, vec![required(2043, 37, 3319)]),
        (
            3_201_851,
            HEAVY_MISSILE_SPECIALIZATION,
            293,
            vec![required(293, 51, HEAVY_MISSILE_SPECIALIZATION)],
        ),
    ]
    .into_iter()
    // The native scope uses a fixed required skill, so Heavy Missiles needs
    // its own assignments of Pyfa's four family damage effects.
    .chain(
        [(660, 114), (661, 116), (662, 118), (668, 117)]
            .into_iter()
            .map(move |(effect, attr)| {
                (
                    2_000_000 + effect,
                    HEAVY_MISSILES,
                    if effect == 668 { 292 } else { 0 },
                    vec![required(292, attr, HEAVY_MISSILES)],
                )
            }),
    )
}

pub(super) fn vexor_effects() -> impl Iterator<Item = (i32, i32, i32, Vec<Mod>)> {
    // Pyfa Effect562 applies Gallente Cruiser's per-level damage bonus to
    // fitted weapons that require Medium Hybrid Turret.
    [
        (
            2_000_486,
            3332,
            0,
            vec![modifier("ItemModifier", "shipID", 280, 486, 0, None)],
        ),
        (
            562,
            super::VEXOR as i32,
            0,
            vec![modifier(
                "LocationRequiredSkillModifier",
                "shipID",
                486,
                64,
                8,
                Some(3304),
            )],
        ),
    ]
    .into_iter()
}

/// Exact hull and weapon combinations selected for parity replay.
pub(super) fn supports(hull: TypeId, module: TypeId) -> bool {
    matches!(
        (hull, module),
        (589, 10678) // Executioner, 125mm Railgun I
            | (super::VEXOR, super::DUAL_150MM_RAILGUN_I)
            | (583, 499) // Condor, Light Missile Launcher I
            | (602, 499) // Kestrel, Light Missile Launcher I
            | (621, 1875) // Caracal, Rapid Light Missile Launcher I
            | (DRAKE, HEAVY_MISSILE_LAUNCHER_II)
            | (VULTURE, HEAVY_MISSILE_LAUNCHER_I)
            | (super::TEMPEST, super::HOWITZER_ARTILLERY_II)
            | (615 | 617 | 16236 | 17703 | 72907 | 78333, 10678)
            | (4302 | 95629 | 95741, 572)
            | (73795, 499)
    )
}
