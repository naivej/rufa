//! Pinned Pyfa data translation shared with the parity fixtures.
#[cfg(feature = "mcp-preview")]
use crate::ModuleState;
use crate::catalog::CatalogError;
use crate::refine_drones;
use crate::{Fit, Pilot, Slot, TypeId};
use refine_core::{
    AttrId, EveAttrId, ItemTypeId, ModRack, Src,
    ed::{self, err::EveDataHandlerError},
};
use rusqlite::{Connection, OptionalExtension, Statement};
use serde::Deserialize;
use std::{
    collections::{BTreeSet, HashMap, HashSet, hash_map::Entry},
    sync::Arc,
};

#[path = "catalog_dogma.rs"]
mod catalog;
#[path = "refine_common.rs"]
mod common;
#[path = "refine_haul.rs"]
mod haul;
#[path = "refine_industry.rs"]
mod industry;
#[path = "refine_mixed.rs"]
mod mixed;
#[path = "refine_scout.rs"]
mod scout;
#[path = "refine_weapon.rs"]
mod weapon;

pub(crate) use catalog::CatalogModule;

#[derive(Debug, Deserialize)]
pub struct GameData {
    pub items: Vec<(i32, i32)>,
    pub groups: Vec<(i32, i32)>,
    pub attrs: Vec<AttributeRow>,
    pub item_attrs: Vec<(i32, i32, f64)>,
    pub effects: Vec<EffectRow>,
    pub item_effects: Vec<(i32, i32, bool)>,
    pub mutations: Vec<(i32, i32, i32)>,
    pub mutation_attrs: Vec<(i32, i32, f64, f64)>,
    #[serde(skip)]
    local: bool,
    #[serde(skip)]
    bare_cargo: Vec<(i32, i32, i32)>,
    #[serde(skip)]
    bare_drone: Vec<i32>,
    #[serde(skip)]
    industrial_drone: Vec<i32>,
    catalog: Option<catalog::CatalogDogma>,
    #[serde(skip)]
    catalog_item_effects: Vec<(i32, i32)>,
}

// The exporter writes positional rows in this field order.
#[derive(Debug, Deserialize)]
pub struct AttributeRow {
    id: i32,
    name: String,
    default: Option<f64>,
    high_is_good: Option<bool>,
    min: Option<i32>,
    max: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct EffectRow {
    id: i32,
    assistance: bool,
    offensive: bool,
    resist: Option<i32>,
    category: i32,
    cap: Option<i32>,
    duration: Option<i32>,
    optimal: Option<i32>,
    falloff: Option<i32>,
    tracking: Option<i32>,
}

#[derive(Debug)]
struct Handler(Arc<GameData>);

#[derive(Debug)]
struct PyfaMissileHandler(Handler);

#[derive(Clone, Copy, Debug)]
pub enum MissileEffects {
    Pyfa,
    Refine,
}

pub fn item_id(id: TypeId) -> ItemTypeId {
    ItemTypeId::from_i32(i32::try_from(id).expect("IDs in the catalog slice fit in i32"))
}
pub fn aid(id: i32) -> AttrId {
    AttrId::Eve(EveAttrId::from_i32(id))
}
fn attr_id(id: i32) -> ed::EAttrId {
    ed::EAttrId::from_i32(id)
}
fn db_item_id(id: i32) -> ed::EItemId {
    ed::EItemId::from_i32(id)
}
fn effect_id(id: i32) -> ed::EEffectId {
    ed::EEffectId::from_i32(id)
}
fn float(value: f64) -> ed::EFloat {
    ed::EFloat::from_f64(value)
}
fn group_id(id: i32) -> ed::EItemGrpId {
    ed::EItemGrpId::from_i32(id)
}

type Mod = ed::EEffectMod;

fn modifier(func: &str, domain: &str, from: i32, to: i32, op: i32, skill: Option<i32>) -> Mod {
    let mut args = vec![ed::EEffectModArg {
        name: "domain".into(),
        value: ed::EPrimitive::String(domain.into()),
    }];
    for (name, value) in [
        ("modifyingAttributeID", from),
        ("modifiedAttributeID", to),
        ("operation", op),
    ]
    .into_iter()
    .chain(skill.map(|id| ("skillTypeID", id)))
    {
        args.push(ed::EEffectModArg {
            name: name.into(),
            value: ed::EPrimitive::Int(value),
        });
    }
    Mod {
        func: func.into(),
        args,
    }
}

impl ed::EveDataHandlerCore for Handler {
    fn get_data_version(&self) -> Result<String, EveDataHandlerError> {
        Ok("Pyfa v2.70.0 build 3682781 parity fixtures".into())
    }

    fn get_data(&self) -> Result<ed::EData, EveDataHandlerError> {
        let e = &self.0;
        let mut data = ed::EData::new();
        let raw_attrs: HashMap<(i32, i32), f64> = e
            .item_attrs
            .iter()
            .map(|&(item, attr, value)| ((item, attr), value))
            .collect();
        let names: HashMap<&str, i32> = e
            .attrs
            .iter()
            .map(|attr| (attr.name.as_str(), attr.id))
            .collect();
        let dynamic_ids: HashSet<_> = e.mutations.iter().map(|tuple| tuple.2).collect();
        data.items.data = e
            .items
            .iter()
            .map(|&(id, group)| ed::EItem {
                id: db_item_id(id),
                group_id: group_id(group),
                is_dynamic: dynamic_ids.contains(&id),
                capacity: raw_attrs.get(&(id, 38)).copied().map(float),
                mass: raw_attrs.get(&(id, 4)).copied().map(float),
                radius: raw_attrs.get(&(id, names["radius"])).copied().map(float),
                volume: raw_attrs.get(&(id, 161)).copied().map(float),
            })
            .collect();
        data.groups.data = e
            .groups
            .iter()
            .map(|&(id, category)| ed::EItemGroup {
                id: group_id(id),
                category_id: ed::EItemCatId::from_i32(category),
            })
            .collect();
        data.attrs.data = e
            .attrs
            .iter()
            .map(|attr| ed::EAttr {
                id: attr_id(attr.id),
                default_value: float(attr.default.unwrap_or_default()),
                high_is_good: attr.high_is_good.unwrap_or_default(),
                // Pyfa's boost calls identify the stacking rules for these fixtures.
                stackable: !(e.catalog.is_some() && matches!(attr.id, 114 | 116 | 117 | 118))
                    && e.catalog
                        .as_ref()
                        .and_then(|data| data.stackable(attr.id))
                        .unwrap_or_else(|| {
                            !(matches!(
                                attr.name.as_str(),
                                "speed"
                                    | "maxVelocity"
                                    | "emDamage"
                                    | "kineticDamage"
                                    | "thermalDamage"
                                    | "explosiveDamage"
                            ) || (e.local
                                && matches!(
                                    attr.name.as_str(),
                                    "speedFactor"
                                        | "shieldBonus"
                                        | "agility"
                                        | "damageMultiplier"
                                        | "signatureRadius"
                                        | "shieldEmDamageResonance"
                                        | "shieldThermalDamageResonance"
                                        | "shieldKineticDamageResonance"
                                        | "shieldExplosiveDamageResonance"
                                )))
                        }),
                min_attr_id: attr.min.map(attr_id),
                max_attr_id: attr.max.map(attr_id),
            })
            .collect();
        data.item_attrs.data = e
            .item_attrs
            .iter()
            .map(|&(item, attr, value)| ed::EItemAttr {
                item_id: db_item_id(item),
                attr_id: attr_id(attr),
                value: float(value),
            })
            .collect();
        if e.local {
            // Pyfa groups the reactor multiplier with Power Grid Management
            // before applying the combined factor once to the base.
            let percent = attr_id(common::REACTOR_POWERGRID_PERCENT);
            data.attrs.data.push(ed::EAttr {
                id: percent,
                default_value: float(0.0),
                high_is_good: true,
                stackable: true,
                min_attr_id: None,
                max_attr_id: None,
            });
            if e.catalog.is_none()
                && let Some(&factor) = raw_attrs.get(&(common::REACTOR_CONTROL_UNIT_I as i32, 145))
            {
                data.item_attrs.data.push(ed::EItemAttr {
                    item_id: db_item_id(common::REACTOR_CONTROL_UNIT_I as i32),
                    attr_id: percent,
                    value: float((factor - 1.0) * 100.0),
                });
            }
            for &(item, effect) in &e.catalog_item_effects {
                if effect == 56
                    && let Some(factor) = raw_attrs.get(&(item, 145))
                {
                    data.item_attrs.data.push(ed::EItemAttr {
                        item_id: db_item_id(item),
                        attr_id: percent,
                        value: float((factor - 1.0) * 100.0),
                    });
                }
            }
        }
        data.effects.data = e
            .effects
            .iter()
            .map(|effect| ed::EEffect {
                id: effect_id(effect.id),
                category_id: ed::EEffectCatId::from_i32(effect.category),
                is_assistance: effect.assistance,
                is_offensive: effect.offensive,
                discharge_attr_id: effect.cap.map(attr_id),
                duration_attr_id: effect.duration.map(attr_id),
                range_attr_id: effect.optimal.map(attr_id),
                falloff_attr_id: effect.falloff.map(attr_id),
                tracking_attr_id: effect.tracking.map(attr_id),
                usage_chance_attr_id: None,
                resist_attr_id: effect.resist.map(attr_id),
                mods: match effect.id {
                    // Scale a drone skill's per-level value before Refine's
                    // native self-skill modifier (effect 1730) applies it.
                    146 => vec![modifier("ItemModifier", "itemID", 280, 292, 0, None)],
                    // Phobos build 3682781 modifierInfo, checked against Pyfa's handlers.
                    59 => vec![modifier("ItemModifier", "shipID", 149, 38, 4, None)],
                    60 | 3047 => vec![modifier("ItemModifier", "shipID", 150, 9, 4, None)],
                    657 => vec![modifier("ItemModifier", "shipID", 169, 70, 6, None)],
                    3046 => vec![modifier("ItemModifier", "shipID", 306, 37, 4, None)],
                    6426 => vec![modifier("ItemModifier", "targetID", 20, 37, 6, None)],
                    5934 => vec![modifier("ItemModifier", "targetID", 105, 104, 2, None)],
                    2865 => vec![modifier("ItemModifier", "shipID", 1076, 37, 6, None)],
                    3001 => vec![modifier("ItemModifier", "itemID", 1205, 51, 6, None)],
                    3175 => vec![modifier("ItemModifier", "itemID", 1223, 20, 6, None)],
                    3201 => vec![
                        modifier("ItemModifier", "itemID", 1206, 73, 6, None),
                        modifier("ItemModifier", "itemID", 1231, 68, 6, None),
                    ],
                    6556 => vec![modifier(
                        "OwnerRequiredSkillModifier",
                        "charID",
                        1255,
                        64,
                        6,
                        Some(3436),
                    )],
                    _ if e.local => common::modifiers(effect.id)
                        .into_iter()
                        .chain(haul::modifiers(effect.id))
                        .chain(industry::modifiers(effect.id))
                        .chain(scout::modifiers(effect.id))
                        .collect(),
                    _ => Vec::new(),
                },
            })
            .collect();
        data.item_effects.data = e
            .item_effects
            .iter()
            .map(|&(item, effect, default)| ed::EItemEffect {
                item_id: db_item_id(item),
                effect_id: effect_id(effect),
                is_default: default,
            })
            .collect();
        let bonus = |source, target| modifier("ItemModifier", "shipID", source, target, 8, None);
        let scope = |source, target, skill| {
            modifier(
                "LocationRequiredSkillModifier",
                "shipID",
                source,
                target,
                8,
                Some(skill),
            )
        };
        let group = |source, target, group| {
            let mut m = modifier("LocationGroupModifier", "shipID", source, target, 8, None);
            m.args.push(ed::EEffectModArg {
                name: "groupID".into(),
                value: ed::EPrimitive::Int(group),
            });
            m
        };
        // Each skill handler scales the per-level attribute and then creates a stacking-immune boost.
        let translated = [
            // Pyfa HP skills apply an unpenalized per-level percentage.
            (271, 3394, 335, vec![bonus(335, 265)]),
            (392, 3392, 327, vec![bonus(327, 9)]),
            (
                if e.local { 3_000_446 } else { 446 },
                3419,
                337,
                vec![bonus(337, 263)],
            ),
            // Small Shield Extender I adds capacity before the skill percentage.
            (
                21,
                377,
                0,
                vec![modifier("ItemModifier", "shipID", 72, 263, 2, None)],
            ),
            // Damage Control has its own pre-multiply penalty group in Pyfa.
            (
                2302,
                2046,
                0,
                [
                    (267, 267),
                    (268, 268),
                    (269, 269),
                    (270, 270),
                    (271, 271),
                    (272, 272),
                    (273, 273),
                    (274, 274),
                    (974, 113),
                    (975, 111),
                    (976, 109),
                    (977, 110),
                ]
                .into_iter()
                .map(|(from, to)| modifier("ItemModifier", "shipID", from, to, 0, None))
                .collect(),
            ),
            (397, 3426, 424, vec![bonus(424, 48)]),
            (490, 3413, 313, vec![bonus(313, 11)]),
            (
                if e.local { 3_000_394 } else { 394 },
                3449,
                315,
                vec![bonus(315, 37)],
            ),
            (1176, 3452, 318, vec![group(318, 20, 46)]),
            (
                if e.local { 3_000_485 } else { 485 },
                3417,
                314,
                vec![bonus(314, 55)],
            ),
            (2432, 3418, 1079, vec![bonus(1079, 482)]),
            (230, 3450, 66, vec![scope(66, 73, 3450)]),
            (506, 3451, 317, vec![scope(317, 6, 3450)]),
            (1500, 21059, 851, vec![scope(851, 6, 3416)]),
            (273, 3425, 323, vec![scope(323, 30, 3425)]),
            (
                1638,
                11207,
                323,
                vec![
                    scope(323, 30, 3300),
                    scope(323, 30, 3319),
                    scope(323, 30, 55033),
                ],
            ),
            (
                677,
                3318,
                310,
                vec![
                    scope(310, 50, 3319),
                    scope(310, 50, 3300),
                    scope(310, 50, 55033),
                ],
            ),
            (396, 3424, 310, vec![scope(310, 50, 3424)]),
            (414, 3300, 441, vec![scope(441, 51, 3300)]),
            (582, 3310, 293, vec![scope(293, 51, 3300)]),
            (174, 3302, 292, vec![scope(292, 64, 3302)]),
            (7072, 47871, 292, vec![scope(292, 64, 47871)]),
            (
                7097,
                3315,
                292,
                vec![group(292, 64, 55), group(292, 64, 1986)],
            ),
            (1763, 3319, 293, vec![scope(293, 51, 3319)]),
            (
                51,
                1195,
                0,
                vec![modifier("ItemModifier", "shipID", 144, 55, 4, None)],
            ),
            (
                763,
                12274,
                0,
                [117, 114, 116, 118]
                    .into_iter()
                    .flat_map(|attribute| {
                        [3319, 3323].into_iter().map(move |skill| {
                            modifier(
                                "LocationRequiredSkillModifier",
                                "shipID",
                                213,
                                attribute,
                                4,
                                Some(skill),
                            )
                        })
                    })
                    .collect(),
            ),
            (
                889,
                12274,
                0,
                vec![modifier(
                    "LocationRequiredSkillModifier",
                    "shipID",
                    204,
                    51,
                    4,
                    Some(3319),
                )],
            ),
            (7248, 587, 0, vec![scope(460, 51, 3302)]),
            (7085, 47270, 0, vec![scope(2764, 64, 47871)]),
            (
                5237,
                602,
                0,
                vec![scope(588, 117, 3321), scope(588, 117, 3320)],
            ),
            (
                453,
                3329,
                0,
                vec![modifier("ItemModifier", "shipID", 280, 460, 0, None)],
            ),
            (
                7067,
                47868,
                0,
                vec![modifier("ItemModifier", "shipID", 280, 2764, 0, None)],
            ),
            (
                761,
                3330,
                0,
                vec![modifier("ItemModifier", "shipID", 280, 588, 0, None)],
            ),
            (668, 3321, 292, vec![scope(292, 117, 3321)]),
            (1597, 20315, 292, vec![scope(292, 117, 3319)]),
        ];
        // The three non-kinetic modifiers read the same once-scaled skill
        // attribute as their kinetic counterpart on the same skill.
        let non_kinetic_damage = [
            (114, 660, 1595, 5243),
            (116, 661, 1596, 5234),
            (118, 662, 1657, 5240),
        ]
        .into_iter()
        .flat_map(|(attribute, light_missiles, warhead_upgrades, kestrel)| {
            [
                (light_missiles, 3321, 0, vec![scope(292, attribute, 3321)]),
                (
                    warhead_upgrades,
                    20315,
                    0,
                    vec![scope(292, attribute, 3319)],
                ),
                (
                    kestrel,
                    602,
                    0,
                    vec![scope(588, attribute, 3321), scope(588, attribute, 3320)],
                ),
            ]
        });
        // Pyfa filters each skill modifier by the source skill. Refine's supplied
        // modifiers use a fixed required skill, so give Rockets its own effect rows.
        // These IDs are internal to the prepared Refine catalog.
        let rocket_damage = [(660, 114), (661, 116), (662, 118), (668, 117)]
            .into_iter()
            .map(|(effect, attribute)| {
                (
                    1_000_000 + effect,
                    3320,
                    if effect == 668 { 292 } else { 0 },
                    vec![scope(292, attribute, 3320)],
                )
            });
        // Pyfa Effect315 adds Drones level * maxActiveDroneBonus to the fit's
        // maxActiveDrones. Refine stores that limit on its character instead.
        let drone_limit = e.local.then(|| {
            (
                315,
                3436,
                353,
                vec![modifier("ItemModifier", "charID", 353, 352, 2, None)],
            )
        });
        // Skill Effect395 applies the same unpenalized per-level agility bonus
        // to both navigation skills. Give each source its own catalog effect.
        let local_fitting_skills = e
            .local
            .then_some([
                (3_000_395, 3327, 151, vec![bonus(151, 70)]),
                (3_000_396, 3453, 151, vec![bonus(151, 70)]),
                (6698, 26254, 1139, vec![group(1139, 1138, 782)]),
                (6705, 26261, 1139, vec![group(1139, 1138, 774)]),
                (6704, 26260, 1139, vec![group(1139, 1138, 779)]),
                (244, 3454, 317, vec![scope(317, 6, 3454)]),
                (1410, 3435, 317, vec![scope(317, 6, 3435)]),
                // Effect 7097 already scales the same skill attribute.
                (587, 3315, 0, vec![group(292, 64, 53)]),
            ])
            .into_iter()
            .flatten();
        // Pyfa Effect6570 and Effect918: fighter hangar skill and the
        // Guardian-Vexor drone limit. Refine holds the latter on the character.
        let bare_effects = e
            .local
            .then_some([(6570, 24613, 2340, vec![bonus(2340, 2055)])])
            .into_iter()
            .flatten();
        let drone_effects = e
            .local
            .then(|| {
                // Drones are owned by the pilot. The ship-location skill
                // selector used by fitted modules does not match them.
                let drone_damage = |source| {
                    modifier(
                        "OwnerRequiredSkillModifier",
                        "charID",
                        source,
                        64,
                        8,
                        Some(3436),
                    )
                };
                [
                    (6663, 3442, 292, vec![drone_damage(292)]),
                    (2187, 645, 0, vec![drone_damage(561)]),
                    (2188, 626, 0, vec![drone_damage(658)]),
                    (
                        2_000_561,
                        3336,
                        0,
                        vec![modifier("ItemModifier", "shipID", 280, 561, 0, None)],
                    ),
                    (
                        2_000_658,
                        3332,
                        0,
                        vec![modifier("ItemModifier", "shipID", 280, 658, 0, None)],
                    ),
                ]
            })
            .into_iter()
            .flatten();
        for (effect, item, source, mut mods) in translated
            .into_iter()
            .chain(non_kinetic_damage)
            .chain(rocket_damage)
            .chain(drone_limit)
            .chain(local_fitting_skills)
            .chain(bare_effects)
            .chain(drone_effects)
            .chain(e.local.then(weapon::skill_effects).into_iter().flatten())
            .chain(e.local.then(weapon::hull_effects).into_iter().flatten())
            .chain(e.local.then(haul::hull_effects).into_iter().flatten())
            .chain(e.local.then(industry::skill_effects).into_iter().flatten())
        {
            if source != 0 {
                mods.insert(0, modifier("ItemModifier", "itemID", 280, source, 0, None));
            }
            let category = if [21, 51, 763, 889, 2302].contains(&effect) {
                4
            } else {
                0
            };
            data.effects.data.push(ed::EEffect {
                id: effect_id(effect),
                category_id: ed::EEffectCatId::from_i32(category),
                is_assistance: false,
                is_offensive: false,
                discharge_attr_id: None,
                duration_attr_id: None,
                range_attr_id: None,
                falloff_attr_id: None,
                tracking_attr_id: None,
                usage_chance_attr_id: None,
                resist_attr_id: None,
                mods,
            });
            data.item_effects.data.push(ed::EItemEffect {
                item_id: db_item_id(item),
                effect_id: effect_id(effect),
                is_default: false,
            });
        }
        if !e.industrial_drone.is_empty() {
            data.effects.data.push(ed::EEffect {
                id: effect_id(6789),
                category_id: ed::EEffectCatId::from_i32(0),
                is_assistance: false,
                is_offensive: false,
                discharge_attr_id: None,
                duration_attr_id: None,
                range_attr_id: None,
                falloff_attr_id: None,
                tracking_attr_id: None,
                usage_chance_attr_id: None,
                resist_attr_id: None,
                mods: vec![modifier(
                    "OwnerRequiredSkillModifier",
                    "charID",
                    2580,
                    64,
                    8,
                    Some(3436),
                )],
            });
            for &item in &e.industrial_drone {
                data.item_effects.data.push(ed::EItemEffect {
                    item_id: db_item_id(item),
                    effect_id: effect_id(6789),
                    is_default: false,
                });
            }
        }
        for (item, effect) in [(21071, 1763), (3450, 506)] {
            data.item_effects.data.push(ed::EItemEffect {
                item_id: db_item_id(item),
                effect_id: effect_id(effect),
                is_default: false,
            });
        }
        if e.local {
            for (item, effect) in [(3829, 21), (3839, 21), (2048, 2302)]
                .into_iter()
                .chain(haul::ITEM_EFFECTS.iter().copied())
                .chain(scout::ITEM_EFFECTS.iter().copied())
            {
                data.item_effects.data.push(ed::EItemEffect {
                    item_id: db_item_id(item),
                    effect_id: effect_id(effect),
                    is_default: false,
                });
            }
        }
        if e.local {
            for &ship in &e.bare_drone {
                let effect = 5_000_000 + ship;
                data.effects.data.push(ed::EEffect {
                    id: effect_id(effect),
                    category_id: ed::EEffectCatId::from_i32(0),
                    is_assistance: false,
                    is_offensive: false,
                    discharge_attr_id: None,
                    duration_attr_id: None,
                    range_attr_id: None,
                    falloff_attr_id: None,
                    tracking_attr_id: None,
                    usage_chance_attr_id: None,
                    resist_attr_id: None,
                    mods: vec![modifier("ItemModifier", "charID", 658, 352, 2, None)],
                });
                data.item_effects.data.push(ed::EItemEffect {
                    item_id: db_item_id(ship),
                    effect_id: effect_id(effect),
                    is_default: false,
                });
            }
        }
        // Pyfa effects 529, 726–728, 1668–1671 and 8279 use different
        // ship attributes and skills for the same cargo-capacity operation.
        let mut cargo_skills = BTreeSet::new();
        for (index, &(ship, attr, skill)) in e.bare_cargo.iter().enumerate() {
            cargo_skills.insert((attr, skill));
            let effect = 4_000_000 + i32::try_from(index).expect("bounded cargo mappings");
            data.effects.data.push(ed::EEffect {
                id: effect_id(effect),
                category_id: ed::EEffectCatId::from_i32(0),
                is_assistance: false,
                is_offensive: false,
                discharge_attr_id: None,
                duration_attr_id: None,
                range_attr_id: None,
                falloff_attr_id: None,
                tracking_attr_id: None,
                usage_chance_attr_id: None,
                resist_attr_id: None,
                mods: vec![bonus(attr, 38)],
            });
            data.item_effects.data.push(ed::EItemEffect {
                item_id: db_item_id(ship),
                effect_id: effect_id(effect),
                is_default: false,
            });
        }
        // A generated ID belongs to the full (attribute, skill) pair. Two
        // skills can therefore scale the same attribute without an ID clash.
        for (index, (attr, skill)) in cargo_skills.into_iter().enumerate() {
            let effect = 3_000_000 + i32::try_from(index).expect("bounded cargo mappings");
            data.effects.data.push(ed::EEffect {
                id: effect_id(effect),
                category_id: ed::EEffectCatId::from_i32(0),
                is_assistance: false,
                is_offensive: false,
                discharge_attr_id: None,
                duration_attr_id: None,
                range_attr_id: None,
                falloff_attr_id: None,
                tracking_attr_id: None,
                usage_chance_attr_id: None,
                resist_attr_id: None,
                mods: vec![modifier("ItemModifier", "shipID", 280, attr, 0, None)],
            });
            data.item_effects.data.push(ed::EItemEffect {
                item_id: db_item_id(skill),
                effect_id: effect_id(effect),
                is_default: false,
            });
        }
        data.muta_items.data = e
            .mutations
            .iter()
            .map(|&(muta, input, output)| ed::EMutaItem {
                muta_id: db_item_id(muta),
                in_item_id: db_item_id(input),
                out_item_id: db_item_id(output),
            })
            .collect();
        data.muta_attrs.data = e
            .mutation_attrs
            .iter()
            .map(|&(muta, attr, min, max)| ed::EMutaAttr {
                muta_id: db_item_id(muta),
                attr_id: attr_id(attr),
                min_attr_mult: float(min),
                max_attr_mult: float(max),
            })
            .collect();
        if let Some(catalog) = &e.catalog {
            catalog.augment(&mut data, &e.catalog_item_effects);
            // Pyfa applies effect 4464 with its forced stacking penalty.
            for &(item, effect) in &e.catalog_item_effects {
                if effect == 4464
                    && !data.item_effects.data.iter().any(|row| {
                        row.item_id.into_i32() == item && row.effect_id.into_i32() == effect
                    })
                {
                    data.item_effects.data.push(ed::EItemEffect {
                        item_id: db_item_id(item),
                        effect_id: effect_id(effect),
                        is_default: false,
                    });
                }
            }
            for effect in data
                .effects
                .data
                .iter_mut()
                .filter(|row| row.id.into_i32() == 4464)
            {
                for modifier in &mut effect.mods {
                    for argument in &mut modifier.args {
                        if argument.name == "operation"
                            && matches!(argument.value, ed::EPrimitive::Int(6))
                        {
                            argument.value = ed::EPrimitive::Int(100);
                        }
                    }
                }
            }
        }
        Ok(data)
    }
}

impl ed::EveDataHandlerCore for PyfaMissileHandler {
    fn get_data_version(&self) -> Result<String, EveDataHandlerError> {
        self.0.get_data_version()
    }

    fn get_data(&self) -> Result<ed::EData, EveDataHandlerError> {
        self.0.get_data()
    }

    fn use_built_in_effect_update(&self, effect_id: ed::EEffectId) -> bool {
        !matches!(effect_id.into_i32(), 660 | 661 | 662 | 668)
    }
}

/// Creates the source used by the existing fixture replay.
pub fn fixture_source(export: &Arc<GameData>, missile_effects: MissileEffects) -> Src {
    make_source(export.clone(), missile_effects).expect("adapt the Pyfa parity catalog")
}

fn make_source(
    export: Arc<GameData>,
    missile_effects: MissileEffects,
) -> Result<Src, CatalogError> {
    let handler = Handler(export);
    let handler = match missile_effects {
        MissileEffects::Pyfa => ed::EveDataHandler::from(PyfaMissileHandler(handler)),
        MissileEffects::Refine => ed::EveDataHandler::from(handler),
    };
    Src::new(&handler, None).map_err(|error| CatalogError::Refine(format!("{error:?}")))
}

// Pyfa v2.70.0 eos/effects.py defines effect behavior and active/passive timing
// (for example Effect4 and Effect101). Attribute IDs come from the pinned
// eve.db dgmattribs table. The fixture exporter uses the same mapping and
// default-effect set: tools/refine_parity/pyfa_slice.py.
const PASSIVE: i32 = 0;
const ACTIVE: i32 = 1;
const TARGET: i32 = 2;
const ONLINE: i32 = 4;
const OVERLOAD: i32 = 5;

struct EffectTiming {
    id: i32,
    category: i32,
    capacitor: Option<i32>,
    duration: Option<i32>,
    optimal: Option<i32>,
    falloff: Option<i32>,
    tracking: Option<i32>,
}

impl EffectTiming {
    const fn new(id: i32, category: i32) -> Self {
        Self {
            id,
            category,
            capacitor: None,
            duration: None,
            optimal: None,
            falloff: None,
            tracking: None,
        }
    }
    const fn capacitor(mut self, id: i32) -> Self {
        self.capacitor = Some(id);
        self
    }
    const fn duration(mut self, id: i32) -> Self {
        self.duration = Some(id);
        self
    }
    const fn optimal(mut self, id: i32) -> Self {
        self.optimal = Some(id);
        self
    }
    const fn falloff(mut self, id: i32) -> Self {
        self.falloff = Some(id);
        self
    }
    const fn tracking(mut self, id: i32) -> Self {
        self.tracking = Some(id);
        self
    }
}

const EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(4, ACTIVE).capacitor(6).duration(73),
    EffectTiming::new(9, ACTIVE),
    EffectTiming::new(11, PASSIVE),
    EffectTiming::new(12, PASSIVE),
    EffectTiming::new(13, PASSIVE),
    EffectTiming::new(16, ONLINE),
    EffectTiming::new(34, ACTIVE)
        .capacitor(6)
        .duration(51)
        .optimal(54)
        .falloff(158)
        .tracking(160),
    EffectTiming::new(40, PASSIVE),
    EffectTiming::new(42, PASSIVE),
    EffectTiming::new(101, ACTIVE).duration(51),
    EffectTiming::new(2663, PASSIVE),
    EffectTiming::new(5230, ACTIVE).capacitor(6).duration(73),
    EffectTiming::new(5934, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54)
        .falloff(158),
    EffectTiming::new(6426, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54)
        .falloff(2044),
    EffectTiming::new(6730, ACTIVE).capacitor(6).duration(73),
    EffectTiming::new(6731, ACTIVE).capacitor(6).duration(73),
    EffectTiming::new(6995, ACTIVE)
        .capacitor(6)
        .duration(51)
        .optimal(54)
        .tracking(160),
];
const DEFAULT_EFFECTS: &[i32] = &[
    4, 9, 34, 39, 101, 2255, 2670, 2757, 2857, 5230, 5934, 6426, 6730, 6731, 6995,
];
// Heat effects and source attributes follow Pyfa v2.70.0 eos/effects.py
// Effect3001, Effect3175 and Effect3201. None is a default cycle effect.
const LOCAL_EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(10, TARGET)
        .duration(51)
        .optimal(54)
        .falloff(158)
        .tracking(160),
    // Effect3047 is online in Pyfa, although the Phobos category is passive.
    EffectTiming::new(59, ONLINE),
    EffectTiming::new(60, ONLINE),
    EffectTiming::new(146, PASSIVE),
    EffectTiming::new(657, ONLINE),
    EffectTiming::new(1730, PASSIVE),
    EffectTiming::new(2865, ONLINE),
    EffectTiming::new(3046, PASSIVE),
    EffectTiming::new(3047, ONLINE),
    EffectTiming::new(3001, OVERLOAD),
    EffectTiming::new(3175, OVERLOAD),
    EffectTiming::new(3201, OVERLOAD),
    // Pyfa's Drone Damage Amplifier effect runs while the module is online.
    EffectTiming::new(6556, ONLINE),
];
pub(crate) const KESTREL: TypeId = 602;
pub(crate) const CARACAL: TypeId = 621;
pub(crate) const MJOLNIR_ROCKET: TypeId = 2512;
pub(crate) const DRONE_DAMAGE_AMPLIFIER_II: TypeId = 4405;
pub(crate) const LOCAL_LIGHT_CHARGES: &[TypeId] =
    &[210, 211, 212, 213, 27353, 27371, 27375, 27387, 32463];
pub(crate) const LOCAL_CHARACTER: TypeId = 1373;

pub(crate) struct ModuleSupport {
    pub id: TypeId,
    pub rack: ModRack,
    pub has_active_state: bool,
    pub charges: &'static [TypeId],
}

pub(crate) const PASSIVE_HULL_MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(1317, ModRack::Low, false, &[]),
    ModuleSupport::new(2603, ModRack::Low, false, &[]),
];

pub(crate) const MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(499, ModRack::High, true, &[210, 211]),
    ModuleSupport::new(10629, ModRack::High, true, &[266]),
    ModuleSupport::new(399, ModRack::Mid, true, &[]),
    ModuleSupport::new(439, ModRack::Mid, true, &[]),
    ModuleSupport::new(377, ModRack::Mid, false, &[]),
    ModuleSupport::new(1195, ModRack::Mid, false, &[]),
    ModuleSupport::new(2046, ModRack::Low, false, &[]),
    ModuleSupport::new(12274, ModRack::Low, false, &[]),
];

pub(crate) fn find_module(id: TypeId, local: bool) -> Option<&'static ModuleSupport> {
    MODULES
        .iter()
        .chain(local_modules().filter(|_| local))
        .find(|spec| spec.id == id)
}

pub(crate) fn is_mixed_module(hull: TypeId, id: TypeId) -> bool {
    matches!(id, 377 | 439 | 499 | 1195 | 2046)
        || (id == 399 && scout::supports(hull, id))
        || is_local_rig(id)
        || local_modules().any(|module| module.id == id)
}

fn local_modules() -> impl Iterator<Item = &'static ModuleSupport> {
    PASSIVE_HULL_MODULES
        .iter()
        .chain(mixed::MODULES)
        .chain(scoped_local_modules())
        .chain(weapon::MODULES)
}

fn scoped_local_modules() -> impl Iterator<Item = &'static ModuleSupport> {
    common::MODULES
        .iter()
        .chain(haul::MODULES)
        .chain(industry::MODULES)
        .chain(scout::MODULES)
}

fn local_rigs() -> impl Iterator<Item = TypeId> {
    common::RIGS
        .iter()
        .chain(haul::RIGS)
        .chain(scout::RIGS)
        .copied()
}

pub(crate) fn is_local_rig(id: TypeId) -> bool {
    local_rigs().any(|rig| rig == id)
}

pub(crate) fn is_common_module(id: TypeId) -> bool {
    common::RIGS.contains(&id) || common::MODULES.iter().any(|spec| spec.id == id)
}

pub(crate) fn is_scoped_local_module(id: TypeId) -> bool {
    is_local_rig(id) || scoped_local_modules().any(|spec| spec.id == id)
}

pub(crate) fn supports_local_module(hull: TypeId, id: TypeId) -> bool {
    common::supports(hull, id)
        || haul::supports(hull, id)
        || industry::supports(hull, id)
        || scout::supports(hull, id)
}

pub(crate) fn supports_loss_family_pilot(fit: &Fit, pilot: &Pilot) -> bool {
    !fit.modules.is_empty()
        && (haul::supports_alternate_pilot(fit, pilot)
            || scout::supports_alternate_pilot(fit, pilot))
}

pub(crate) fn is_local_weapon(id: TypeId) -> bool {
    id == 499 || weapon::MODULES.iter().any(|spec| spec.id == id)
}

pub(crate) fn supports_weapon(hull: TypeId, id: TypeId) -> bool {
    weapon::supports(hull, id)
}

impl ModuleSupport {
    #[cfg(feature = "mcp-preview")]
    pub(crate) fn slot(&self) -> Slot {
        slot_for_rack(self.rack)
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn default_state(&self) -> ModuleState {
        if self.has_active_state {
            ModuleState::Active
        } else {
            ModuleState::Online
        }
    }

    const fn new(
        id: TypeId,
        rack: ModRack,
        has_active_state: bool,
        charges: &'static [TypeId],
    ) -> Self {
        Self {
            id,
            rack,
            has_active_state,
            charges,
        }
    }
}

pub(crate) fn slot_for_rack(rack: ModRack) -> Slot {
    match rack {
        ModRack::High => Slot::High,
        ModRack::Mid => Slot::Med,
        ModRack::Low => Slot::Low,
    }
}

// Pilot skills that can change the qualified metrics. The loader adds the
// requirements of the supported hull, equipment, charges and skills.
const EFFECT_SKILLS: &[TypeId] = &[
    3318, 3319, 3320, 3321, 3330, 3413, 3424, 3425, 3426, 11207, 20315, 21071,
];
pub(crate) const TANK_SKILLS: &[TypeId] = &[3392, 3394, 3419];

pub(crate) fn prepare(db: &Connection) -> Result<(Src, Vec<TypeId>), CatalogError> {
    prepare_slice(db, false)
}

pub(crate) struct PreparedLocal {
    pub source: Src,
    pub skills: Vec<TypeId>,
    pub bare_skills: HashMap<TypeId, Vec<TypeId>>,
    pub drone_skills: HashMap<TypeId, Vec<TypeId>>,
    pub ordinary_drone_hulls: HashSet<TypeId>,
    pub mixed_skills: Vec<TypeId>,
    pub catalog_modules: HashMap<TypeId, CatalogModule>,
}

pub(crate) fn prepare_local(db: &Connection) -> Result<PreparedLocal, CatalogError> {
    prepare_slice_inner(db, true, false)
}

fn prepare_slice(db: &Connection, local: bool) -> Result<(Src, Vec<TypeId>), CatalogError> {
    let prepared = prepare_slice_inner(db, local, false)?;
    Ok((prepared.source, prepared.skills))
}

fn collect_required_skills(
    query: &mut Statement<'_>,
    requirements: &mut HashMap<TypeId, Vec<TypeId>>,
    mut pending: Vec<TypeId>,
    skills: &mut BTreeSet<TypeId>,
) -> Result<(), rusqlite::Error> {
    while let Some(id) = pending.pop() {
        let required = match requirements.entry(id) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(
                query
                    .query_map([id], |row| row.get(0))?
                    .collect::<Result<_, _>>()?,
            ),
        };
        for &skill in required.iter() {
            if skills.insert(skill) {
                pending.push(skill);
            }
        }
    }
    Ok(())
}

pub(crate) fn prepare_catalog(db: &Connection) -> Result<PreparedLocal, CatalogError> {
    prepare_slice_inner(db, true, true)
}

fn prepare_slice_inner(
    db: &Connection,
    local: bool,
    catalog_profile: bool,
) -> Result<PreparedLocal, CatalogError> {
    let catalog = catalog_profile.then(catalog::CatalogDogma::open);
    let catalog_modules = catalog
        .as_ref()
        .map(|data| data.modules.clone())
        .unwrap_or_default();
    let mut skills: BTreeSet<_> = EFFECT_SKILLS.iter().copied().collect();
    if local {
        skills.insert(3436); // Drones: a fixture override and the active-drone limit.
    }
    let mut ids = skills.clone();
    ids.insert(KESTREL);
    for module in MODULES {
        ids.insert(module.id);
        ids.extend(module.charges);
    }
    if local {
        ids.extend(LOCAL_LIGHT_CHARGES);
        // Antimatter Charge S is the pinned focused incompatible-charge input.
        ids.insert(222);
    }
    let local_ids = ids.clone();
    let mut mixed_skills = BTreeSet::new();
    let mut drones = HashMap::new();
    let mut bare = HashMap::new();
    let mut bare_cargo = Vec::new();
    let mut bare_drone = Vec::new();
    let mut industrial_drone = Vec::new();
    let mut ordinary_drone_hulls = HashSet::new();
    let mut req = db.prepare(
        "SELECT CAST(value AS INTEGER) FROM dgmtypeattribs
         WHERE typeID = ?1 AND attributeID IN (182,183,184,1285,1289,1290)",
    )?;
    let mut requirements = HashMap::new();
    if local {
        let mixed_ids: Vec<_> = local_modules()
            .flat_map(|module| std::iter::once(module.id).chain(module.charges.iter().copied()))
            .chain(local_rigs())
            .chain([377, 399, 439, 499, 1195, 2046])
            .collect();
        ids.extend(&mixed_ids);
        ids.insert(MJOLNIR_ROCKET);
        mixed_skills.extend([3327, 3453, 3394]);
        mixed_skills.extend(common::EFFECT_SKILLS);
        mixed_skills.extend(weapon::EFFECT_SKILLS);
        mixed_skills.extend(industry::EFFECT_SKILLS);
        mixed_skills.extend(scout::EFFECT_SKILLS);
        mixed_skills.extend(EFFECT_SKILLS);
        collect_required_skills(&mut req, &mut requirements, mixed_ids, &mut mixed_skills)?;
        ids.extend(&mixed_skills);

        ids.insert(refine_drones::DRONE_INTERFACING);
        // The pinned schema makes resultingTypeID non-null. SQLite can build
        // the exclusion set once instead of rescanning it for each type.
        let mut drone_types = db.prepare(
            "SELECT t.typeID FROM invtypes t JOIN invgroups g USING(groupID)
             WHERE g.categoryID = 18
               AND t.typeID NOT IN (SELECT resultingTypeID FROM mutaplasmids)
             ORDER BY t.typeID",
        )?;
        for drone in drone_types.query_map([], |row| row.get(0))? {
            let drone = drone?;
            let mut relevant = BTreeSet::new();
            collect_required_skills(&mut req, &mut requirements, vec![drone], &mut relevant)?;
            ids.insert(drone);
            ids.extend(&relevant);
            drones.insert(drone, relevant.into_iter().collect());
        }

        let hulls: Vec<(TypeId, bool)> = db.prepare("SELECT t.typeID, COALESCE(t.published, 0) FROM invtypes t JOIN invgroups g USING(groupID) WHERE g.categoryID=6 ORDER BY t.typeID")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<Result<_,_>>()?;
        let mut eff = db.prepare("SELECT effectID FROM dgmtypeeffects WHERE typeID=?1")?;
        let mut has_attr =
            db.prepare("SELECT 1 FROM dgmtypeattribs WHERE typeID=?1 AND attributeID=496")?;
        for (hull, published) in hulls {
            let mut relevant: BTreeSet<TypeId> = [3413, 3426, 3436, 24613].into_iter().collect();
            collect_required_skills(&mut req, &mut requirements, vec![hull], &mut relevant)?;
            let mut ordinary_drone = published;
            for effect in eff.query_map([hull], |r| r.get::<_, i32>(0))? {
                let effect = effect?;
                if effect == 6789 {
                    industrial_drone.push(hull as i32);
                }
                ordinary_drone &= !refine_drones::UNQUALIFIED_DAMAGE_EFFECTS.contains(&effect);
                if effect == 918 {
                    bare_drone.push(hull as i32);
                    relevant.insert(3332);
                }
                let pair = match effect {
                    529 => Some((494, 3343)),
                    726 => Some((if has_attr.exists([hull])? { 496 } else { 813 }, 3340)),
                    727 => Some((495, 3342)),
                    728 => Some((493, 3341)),
                    1668 => Some((887, 20524)),
                    1669 => Some((889, 20526)),
                    1670 => Some((890, 20527)),
                    1671 => Some((893, 20528)),
                    8279 => Some((3211, 29637)),
                    _ => None,
                };
                if let Some((attr, skill)) = pair {
                    bare_cargo.push((hull as i32, attr, skill));
                    relevant.insert(skill as TypeId);
                }
            }
            if ordinary_drone {
                ordinary_drone_hulls.insert(hull);
            }
            ids.insert(hull);
            ids.extend(relevant.iter().copied());
            bare.insert(hull, relevant.into_iter().collect());
        }
    }
    collect_required_skills(
        &mut req,
        &mut requirements,
        local_ids.into_iter().collect(),
        &mut skills,
    )?;
    if catalog_profile {
        let mut all_items =
            db.prepare("SELECT typeID, categoryID FROM invtypes JOIN invgroups USING(groupID)")?;
        for row in all_items.query_map([], |row| {
            Ok((row.get::<_, TypeId>(0)?, row.get::<_, Option<u32>>(1)?))
        })? {
            let (id, category) = row?;
            if category == Some(16) {
                skills.insert(id);
            }
            ids.insert(id);
        }
    }
    ids.extend(skills.iter().copied());
    // Prepare these types without adding them to the ordinary pilot skill set.
    ids.extend(TANK_SKILLS.iter().copied());
    let mut export = GameData {
        items: Vec::new(),
        groups: Vec::new(),
        attrs: Vec::new(),
        item_attrs: Vec::new(),
        effects: Vec::new(),
        item_effects: Vec::new(),
        mutations: Vec::new(),
        mutation_attrs: Vec::new(),
        local,
        bare_cargo,
        bare_drone,
        industrial_drone,
        catalog,
        catalog_item_effects: Vec::new(),
    };
    if local {
        // Pyfa uses a fit-level bonus with a default of zero (saveddata/ship.py
        // and Effect315); its database omits character type 1373. Refine uses
        // a character item (lib.rs, item_character/fit_set_character.rs) for
        // this limit, so supply only that minimal synthetic item and value.
        export.items.push((LOCAL_CHARACTER as i32, 1));
        export.item_attrs.push((LOCAL_CHARACTER as i32, 352, 0.0));
    }
    let mut item = db.prepare("SELECT typeID,groupID FROM invtypes WHERE typeID=?1")?;
    let mut attrs = db.prepare(
        "SELECT typeID,attributeID,value FROM dgmtypeattribs WHERE typeID=?1 ORDER BY attributeID",
    )?;
    let mut effects =
        db.prepare("SELECT effectID FROM dgmtypeeffects WHERE typeID=?1 ORDER BY effectID")?;
    let timings = || {
        EFFECTS.iter().chain(
            LOCAL_EFFECTS
                .iter()
                .chain(common::EFFECTS)
                .chain(haul::EFFECTS)
                .chain(industry::EFFECTS)
                .chain(scout::EFFECTS)
                .filter(|_| local),
        )
    };
    let effect_ids: HashSet<_> = timings().map(|effect| effect.id).collect();
    for id in ids {
        let item_row = item
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or(CatalogError::Missing(id))?;
        export.items.push(item_row);
        export.item_attrs.extend(
            attrs
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<Vec<_>, _>>()?,
        );
        for effect in effects.query_map([id], |r| r.get::<_, i32>(0))? {
            let effect = effect?;
            if catalog_profile {
                export.catalog_item_effects.push((item_row.0, effect));
            }
            if (effect == 10
                && !refine_drones::ACTIVE_TYPES.contains(&id)
                && !scout::uses_intrinsic_turret_damage(id))
                || (matches!(effect, 146 | 1730) && !refine_drones::DAMAGE_SKILLS.contains(&id))
                || (matches!(effect, 394 | 395 | 446 | 485) && !is_local_rig(id))
            {
                continue;
            }
            if effect_ids.contains(&effect) {
                export.item_effects.push((
                    item_row.0,
                    effect,
                    effect == 10
                        || DEFAULT_EFFECTS.contains(&effect)
                        || (local
                            && [
                                haul::DEFAULT_EFFECTS,
                                industry::DEFAULT_EFFECTS,
                                scout::DEFAULT_EFFECTS,
                            ]
                            .iter()
                            .any(|effects| effects.contains(&effect))),
                ));
            }
        }
    }
    export.groups = db.prepare("SELECT groupID,categoryID FROM invgroups WHERE categoryID IS NOT NULL ORDER BY groupID")?.query_map([], |r| Ok((r.get(0)?,r.get(1)?)))?.collect::<Result<_,_>>()?;
    export.attrs = db.prepare("SELECT attributeID,attributeName,defaultValue,highIsGood,minAttributeID,maxAttributeID FROM dgmattribs ORDER BY attributeID")?.query_map([], |r| Ok(AttributeRow { id:r.get(0)?, name:r.get(1)?, default:r.get(2)?, high_is_good:r.get(3)?, min:r.get(4)?, max:r.get(5)? }))?.collect::<Result<_,_>>()?;
    let mut query = db.prepare(
        "SELECT isAssistance,isOffensive,resistanceID FROM dgmeffects WHERE effectID=?1",
    )?;
    for timing in timings() {
        let id = timing.id;
        export.effects.push(query.query_row([id], |r| {
            Ok(EffectRow {
                id,
                assistance: r.get::<_, Option<bool>>(0)?.unwrap_or(false),
                offensive: r.get::<_, Option<bool>>(1)?.unwrap_or(false),
                resist: r.get(2)?,
                category: timing.category,
                cap: timing.capacitor,
                duration: timing.duration,
                optimal: timing.optimal,
                falloff: timing.falloff,
                tracking: timing.tracking,
            })
        })?);
    }
    let source = make_source(Arc::new(export), MissileEffects::Pyfa)?;
    Ok(PreparedLocal {
        ordinary_drone_hulls,
        source,
        skills: skills.into_iter().collect(),
        bare_skills: bare,
        drone_skills: drones,
        mixed_skills: mixed_skills.into_iter().collect(),
        catalog_modules,
    })
}
