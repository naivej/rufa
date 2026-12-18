//! Pinned Pyfa data translation shared with the parity fixtures.
use crate::catalog::CatalogError;
use crate::refine_cargo::LocalTypeCatalog;
use crate::{Fit, Module, ModuleState, Pilot, Slot, TypeId};
use crate::{refine_breacher, refine_drones, refine_fighters};
use refine_core::{
    AttrId, EveAttrId, ItemTypeId, ModuleRack, Src,
    ed::{self, err::EveDataHandlerError},
};
use rusqlite::{Connection, OptionalExtension, Statement};
use serde::Deserialize;
use std::{
    collections::{BTreeSet, HashMap, HashSet, hash_map::Entry},
    sync::Arc,
};

mod archived_missile;
mod catalog;
mod common;
pub(crate) mod fleet_bursts;
pub(crate) mod golem;
mod haul;
mod industry;
mod mixed;
pub(crate) mod rupture;
mod scout;
pub(crate) mod tempest;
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
    fleet: bool,
    #[serde(skip)]
    crossover: bool,
    #[serde(skip)]
    target_damage_graph: Option<DamageGraphCatalog>,
    #[serde(skip)]
    bare_cargo: Vec<(i32, i32, i32)>,
    #[serde(skip)]
    bare_drone: Vec<i32>,
    #[serde(skip)]
    industrial_drone: Vec<i32>,
    catalog: Option<catalog::CatalogDogma>,
    #[serde(default)]
    catalog_item_effects: Vec<(i32, i32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DamageGraphCatalog {
    Projected,
    Vedmak,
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
struct PyfaMissileHandler(Handler, Vec<AttributeValue>);

/// Base values applied before Refine calculates fitted resources and damage.
pub(crate) type AttributeValue = (TypeId, u32, f64);

#[cfg(feature = "mcp-preview")]
struct AppliedSource {
    values: Vec<AttributeValue>,
    source: Arc<Src>,
}

/// Retain the compact verified input only. Fits with the same effective values
/// can share one prepared source even when the ammunition or pilot changes.
#[cfg(feature = "mcp-preview")]
pub(crate) struct OverrideSources {
    export: Arc<GameData>,
    last: std::sync::Mutex<Option<AppliedSource>>,
}

#[cfg(feature = "mcp-preview")]
impl OverrideSources {
    pub(crate) fn resolve(&self, values: &[AttributeValue]) -> Result<Arc<Src>, CatalogError> {
        let mut last = self.last.lock().map_err(|_| {
            CatalogError::Refine("The Attribute Editor comparison is unavailable.".to_string())
        })?;
        if let Some(applied) = &*last
            && applied.values == values
        {
            return Ok(applied.source.clone());
        }
        let handler = ed::EveDataHandler::from(PyfaMissileHandler(
            Handler(self.export.clone()),
            values.to_vec(),
        ));
        let source = Arc::new(
            Src::new(&handler, None).map_err(|error| CatalogError::Refine(format!("{error:?}")))?,
        );
        *last = Some(AppliedSource {
            values: values.to_vec(),
            source: source.clone(),
        });
        Ok(source)
    }
}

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

fn owner_skill(source: i32, target: i32, operation: i32, skill: i32) -> Mod {
    modifier(
        "OwnerRequiredSkillModifier",
        "charID",
        source,
        target,
        operation,
        Some(skill),
    )
}

// Fighter missile, turret and primary attack multipliers in Pyfa's damage effects.
const FIGHTER_DAMAGE_MULTIPLIERS: [i32; 3] = [2130, 2178, 2226];
pub(crate) const DRONE_NAVIGATION_SKILL: TypeId = 12305;
pub(crate) const DRONE_DURABILITY_SKILL: TypeId = 23618;
pub(crate) const DRONE_SHARPSHOOTING: TypeId = 23606;
const LIGHT_FIGHTERS_SKILL: TypeId = 40572;
const GALLENTE_FIGHTER_SPECIALIZATION: i32 = 92398;

fn fighter_damage(source: i32, operation: i32) -> impl Iterator<Item = Mod> {
    FIGHTER_DAMAGE_MULTIPLIERS
        .into_iter()
        .map(move |target| owner_skill(source, target, operation, 23069))
}

impl ed::EveDataHandlerCore for Handler {
    fn get_data_version(&self) -> Result<String, EveDataHandlerError> {
        Ok(format!(
            "Pyfa {} build {} parity fixtures",
            crate::PYFA_BUILD.pyfa_release,
            crate::PYFA_BUILD.eve_client_build
        ))
    }

    fn get_data(&self) -> Result<ed::EData, EveDataHandlerError> {
        let e = &self.0;
        let bay_survival_effects =
            e.local && e.catalog.is_none() && e.catalog_item_effects.contains(&(24313, 6585));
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
                    && (!e.local || !matches!(attr.id, 109..=111 | 113 | 267..=270))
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
                                        | "maxTargetRange"
                                        | "scanResolution"
                                        | "damageMultiplier"
                                        | "signatureRadius"
                                        | "shieldEmDamageResonance"
                                        | "shieldThermalDamageResonance"
                                        | "shieldKineticDamageResonance"
                                        | "shieldExplosiveDamageResonance"
                                ))
                                || ((e.local || e.fleet)
                                    && FIGHTER_DAMAGE_MULTIPLIERS.contains(&attr.id)))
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
                    // Pyfa scales the skill's bonus, then adds it to the character.
                    213 => vec![modifier("ItemModifier", "itemID", 280, 311, 0, None)],
                    // shieldBoostAmplifierPassive affects modules that require Shield Operation.
                    1395 => vec![modifier(
                        "LocationRequiredSkillModifier",
                        "shipID",
                        548,
                        68,
                        6,
                        Some(3416),
                    )],
                    1397 => {
                        // setBonusGuristas multiplies shieldBoostMultiplier on Cyber implant items.
                        let mut set_bonus =
                            modifier("LocationGroupModifier", "charID", 838, 548, 0, None);
                        set_bonus.args.push(ed::EEffectModArg {
                            name: "groupID".into(),
                            value: ed::EPrimitive::Int(300),
                        });
                        vec![set_bonus]
                    }
                    // Pyfa implantVelocityBonus modifies the fitted ship's maxVelocity.
                    2422 => vec![modifier("ItemModifier", "shipID", 1076, 37, 6, None)],
                    214 => vec![modifier("ItemModifier", "charID", 311, 192, 2, None)],
                    448 => vec![modifier("ItemModifier", "itemID", 280, 459, 0, None)],
                    504 => vec![modifier("ItemModifier", "charID", 459, 458, 2, None)],
                    // Scale a drone skill's per-level value before Refine's
                    // native self-skill modifier (effect 1730) applies it.
                    146 => vec![modifier("ItemModifier", "itemID", 280, 292, 0, None)],
                    // Phobos modifierInfo, checked against Pyfa's handlers.
                    58 => vec![modifier("ItemModifier", "shipID", 147, 482, 4, None)],
                    59 => vec![modifier("ItemModifier", "shipID", 149, 38, 4, None)],
                    60 | 3047 => vec![modifier("ItemModifier", "shipID", 150, 9, 4, None)],
                    657 => vec![modifier("ItemModifier", "shipID", 169, 70, 6, None)],
                    2029 => vec![modifier("ItemModifier", "shipID", 983, 552, 2, None)],
                    // Pyfa effect 804 applies a charge's cap-use percentage
                    // to the module which holds it.
                    804 if !e.local || e.catalog.is_none() => {
                        vec![modifier("ItemModifier", "otherID", 317, 6, 8, None)]
                    }
                    3046 => vec![modifier("ItemModifier", "shipID", 306, 37, 4, None)],
                    // The pinned Thermodynamics effects scale the skill bonus by level
                    // and apply the resulting percent to fitted module heat damage.
                    THERMODYNAMICS_LEVEL_EFFECT => {
                        vec![modifier("ItemModifier", "itemID", 280, 1229, 0, None)]
                    }
                    THERMODYNAMICS_DAMAGE_EFFECT => {
                        vec![modifier("LocationModifier", "shipID", 1229, 1211, 6, None)]
                    }
                    3597 if e.local && e.catalog.is_none() => {
                        vec![modifier("ItemModifier", "otherID", 1314, 566, 8, None)]
                    }
                    3598 if e.local && e.catalog.is_none() => {
                        vec![modifier("ItemModifier", "otherID", 1313, 309, 8, None)]
                    }
                    3599 => vec![modifier("ItemModifier", "otherID", 1316, 767, 8, None)],
                    3600 => vec![modifier("ItemModifier", "otherID", 1315, 351, 8, None)],
                    3686 => vec![modifier("ItemModifier", "otherID", 1332, 349, 8, None)],
                    6426 => vec![modifier("ItemModifier", "targetID", 20, 37, 6, None)],
                    // Pyfa Effect6582 applies the fitted Siege assistance
                    // attributes and its local Capital Armor Repairer modifiers.
                    6582 if e.fleet => vec![
                        modifier("ItemModifier", "shipID", 2342, 2116, 6, None),
                        modifier("ItemModifier", "shipID", 2352, 2135, 6, None),
                        modifier("ItemModifier", "shipID", 6464, 6463, 6, None),
                        modifier(
                            "LocationRequiredSkillModifier",
                            "shipID",
                            2347,
                            84,
                            6,
                            Some(21803),
                        ),
                        modifier(
                            "LocationRequiredSkillModifier",
                            "shipID",
                            2346,
                            73,
                            6,
                            Some(21803),
                        ),
                    ],
                    5934 => vec![modifier("ItemModifier", "targetID", 105, 104, 2, None)],
                    2865 => vec![modifier("ItemModifier", "shipID", 1076, 37, 6, None)],
                    3001 => vec![modifier("ItemModifier", "itemID", 1205, 51, 6, None)],
                    3175 => vec![modifier("ItemModifier", "itemID", 1223, 20, 6, None)],
                    3201 => vec![
                        modifier("ItemModifier", "itemID", 1206, 73, 6, None),
                        modifier("ItemModifier", "itemID", 1231, 68, 6, None),
                    ],
                    CYCLONE_SHIELD_SKILL_EFFECT => {
                        vec![modifier("ItemModifier", "shipID", 280, 748, 0, None)]
                    }
                    CYCLONE_SHIELD_BONUS => vec![modifier(
                        "LocationRequiredSkillModifier",
                        "shipID",
                        748,
                        68,
                        6,
                        Some(crate::refine_tank::SHIELD_OPERATION as i32),
                    )],
                    6556 => std::iter::once(owner_skill(1255, 64, 6, 3436))
                        .chain(fighter_damage(1255, 6))
                        .collect(),
                    _ if e.local => common::modifiers(effect.id)
                        .into_iter()
                        .chain(archived_missile::modifiers(effect.id))
                        .chain(tempest::modifiers(effect.id))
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
        let ewar_range = |source, target| {
            let mut mods = vec![scope(source, target, 3433)];
            if cfg!(feature = "mcp-preview") {
                mods.extend([201, 291, 379].map(|id| group(source, target, id)));
            }
            mods
        };
        // Each skill handler scales the per-level attribute and then creates a stacking-immune boost.
        // Pyfa's charge modifiers check Missile Launcher Operation on the
        // missile. Keep the skill mappings separate from implants and rigs
        // which use the same effects. The full catalog loads its own effects.
        let missile_application = (!e.local && e.catalog.is_none())
            .then(|| {
                [
                    // Controlled Bursts scales its cap-use bonus by skill level.
                    (3_000_287, 3316, 317, vec![scope(317, 6, 3300)]),
                    (3_100_784, 12441, 557, vec![scope(557, 281, 3319)]),
                    (3_101_764, 12442, 20, vec![scope(20, 37, 3319)]),
                    (3_101_472, 20312, 848, vec![scope(848, 654, 3319)]),
                    (3_101_590, 20314, 847, vec![scope(847, 653, 3319)]),
                    (
                        3_100_460,
                        3330,
                        0,
                        vec![modifier("ItemModifier", "shipID", 280, 463, 0, None)],
                    ),
                    (3_105_080, 602, 0, vec![scope(463, 37, 3319)]),
                    // Long Range Targeting affects the lock limit on missile and repair graphs.
                    (3_000_507, 3428, 309, vec![bonus(309, 76)]),
                ]
            })
            .into_iter()
            .flatten();
        let translated = [
            // Signature Analysis improves the ship's scan resolution per level.
            (699, 3431, 566, vec![bonus(566, 564)]),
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
                // Pyfa Effect 494 applies the Warp Drive Operation level to warp capacitor need.
                (3_000_494, 3455, 319, vec![bonus(319, 153)]),
                (6698, 26254, 1139, vec![group(1139, 1138, 782)]),
                (6705, 26261, 1139, vec![group(1139, 1138, 774)]),
                (6704, 26260, 1139, vec![group(1139, 1138, 779)]),
                (1410, 3435, 317, vec![scope(317, 6, 3435)]),
                // Effect 7097 already scales the same skill attribute.
                (587, 3315, 0, vec![group(292, 64, 53)]),
            ])
            .into_iter()
            .flatten();
        let report_skills = (e.local || cfg!(feature = "mcp-preview"))
            .then_some([
                (3_000_395, 3327, 151, vec![bonus(151, 70)]),
                (3_000_396, 3453, 151, vec![bonus(151, 70)]),
                (244, 3454, 317, vec![scope(317, 6, 3454)]),
            ])
            .into_iter()
            .flatten()
            .chain(
                (!e.local && cfg!(feature = "mcp-preview"))
                    .then_some([
                        (486, 3416, 338, vec![bonus(338, 479)]),
                        (5180, 33000, 1851, vec![bonus(1851, 211)]),
                    ])
                    .into_iter()
                    .flatten(),
            );
        // Pyfa Effect6570 and Effect918: fighter hangar skill and the
        // Guardian-Vexor drone limit. Refine holds the latter on the character.
        let bare_effects = e
            .local
            .then_some([(6570, 24613, 2340, vec![bonus(2340, 2055)])])
            .into_iter()
            .flatten();
        // Pyfa Effect6663 applies Drone Interfacing to both owned drones and fighters.
        let drone_interfacing =
            (e.local || e.fleet || e.target_damage_graph.is_some()).then(|| {
                (
                    6663,
                    refine_drones::DRONE_INTERFACING as i32,
                    292,
                    std::iter::once(owner_skill(292, 64, 8, 3436))
                        .chain(fighter_damage(292, 8))
                        // The catalog's Effect389 already scales miningAmountBonus by the skill level.
                        .chain(e.local.then(|| owner_skill(434, 77, 6, 3438)))
                        .collect(),
                )
            });
        let drone_effects = e
            .local
            .then(|| {
                // Drones are owned by the pilot. The ship-location skill
                // selector used by fitted modules does not match them.
                let drone_damage = |source| owner_skill(source, 64, 8, 3436);
                [
                    (
                        2187,
                        refine_drones::DOMINIX as i32,
                        0,
                        vec![drone_damage(561)],
                    ),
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
        let fighter_effects = (e.local || e.fleet).then(|| {
            // Pyfa applies the Fighters and Gallente Carrier percentages without
            // stacking penalties. The Gallente Carrier level scales a ship attribute.
            [
                (6560, 23069, 292, fighter_damage(292, 8).collect()),
                // Pyfa effect 12847 applies the specialization percentage only
                // to fighters requiring this skill (Firbolg II in this family).
                (
                    12847,
                    GALLENTE_FIGHTER_SPECIALIZATION,
                    292,
                    FIGHTER_DAMAGE_MULTIPLIERS
                        .into_iter()
                        .map(|target| owner_skill(292, target, 8, GALLENTE_FIGHTER_SPECIALIZATION))
                        .collect(),
                ),
                (6601, 23911, 0, fighter_damage(2367, 8).collect()),
            ]
        });
        // Pyfa effects 1048 and 6370 apply the Caldari Cruiser-scaled hull
        // bonus to shield modules and effect 1184 applies the capacitor range bonus.
        let fleet_effects = (!e.local && e.items.iter().any(|&(id, _)| id == BASILISK as i32))
            .then_some([
                (
                    3_015_131,
                    3334,
                    0,
                    vec![modifier("ItemModifier", "shipID", 280, 487, 0, None)],
                ),
                (
                    3_015_132,
                    3334,
                    0,
                    vec![modifier("ItemModifier", "shipID", 280, 657, 0, None)],
                ),
                (1184, 11985, 0, vec![group(657, 54, 67)]),
                (1048, 11985, 0, vec![scope(487, 54, 3422)]),
                (6370, 11985, 0, vec![scope(487, 2044, 3422)]),
            ])
            .into_iter()
            .flatten();
        for (effect, item, source, mut mods) in translated
            .into_iter()
            .chain(
                (e.local && e.catalog.is_none())
                    .then_some([
                        (3_101_445, 19759, 294, ewar_range(294, 54)),
                        (3_101_449, 19760, 349, ewar_range(349, 2044)),
                        (
                            3_103_591,
                            19766,
                            828,
                            vec![group(828, 309, 208), group(828, 566, 208)],
                        ),
                    ])
                    .into_iter()
                    .flatten(),
            )
            .chain(
                (cfg!(feature = "mcp-preview") && e.local && e.catalog.is_none())
                    .then(|| {
                        [
                            // Pyfa EWAR skill effects 1318, 1550, 3561, 5793 and 6386.
                            (
                                3_101_318,
                                19761,
                                828,
                                [238, 239, 240, 241]
                                    .into_iter()
                                    .map(|attr| group(828, attr, 201))
                                    .collect(),
                            ),
                            (3_101_550, 19922, 832, vec![group(832, 554, 379)]),
                            (
                                3_105_793,
                                19767,
                                828,
                                [351, 349, 767, 547, 596, 847, 848]
                                    .into_iter()
                                    .map(|attr| scope(828, attr, 3434))
                                    .collect(),
                            ),
                        ]
                    })
                    .into_iter()
                    .flatten(),
            )
            .chain(non_kinetic_damage)
            .chain(missile_application.filter(|_| !e.local))
            // Pyfa Effect1851: only the isolated T2 source includes the
            // specialization skill and its level-scaled launcher cycle bonus.
            .chain(
                e.crossover
                    .then(|| (3_101_851, 20210, 293, vec![scope(293, 51, 20210)])),
            )
            .chain(
                (e.local && e.catalog.is_none())
                    .then(|| (3_000_507, 3428, 309, vec![bonus(309, 76)])),
            )
            .chain((e.local && e.catalog.is_none()).then(|| {
                (
                    3_000_287,
                    crate::refine_scenario::CONTROLLED_BURSTS as i32,
                    317,
                    vec![scope(317, 6, 3300)],
                )
            }))
            .chain(rocket_damage)
            .chain(
                (e.local && e.catalog.is_none())
                    .then_some([
                        // Pyfa effects 1851 and 668, scoped to the Cruise skills.
                        (
                            3_100_185,
                            golem::CRUISE_SPECIALIZATION as i32,
                            293,
                            vec![scope(293, 51, golem::CRUISE_SPECIALIZATION as i32)],
                        ),
                        (
                            3_100_668,
                            golem::CRUISE_MISSILES as i32,
                            292,
                            vec![scope(292, 117, golem::CRUISE_MISSILES as i32)],
                        ),
                        // Pyfa effect 4974 scales the hull's repair bonus by Marauders.
                        (
                            3_100_497,
                            golem::MARAUDERS as i32,
                            0,
                            vec![modifier("ItemModifier", "shipID", 280, 1266, 0, None)],
                        ),
                        (4974, golem::GOLEM as i32, 0, vec![scope(1266, 68, 3416)]),
                    ])
                    .into_iter()
                    .flatten(),
            )
            .chain(drone_limit)
            .chain(local_fitting_skills)
            .chain(report_skills)
            .chain(bare_effects)
            .chain(drone_interfacing)
            .chain(drone_effects)
            .chain(fighter_effects.into_iter().flatten())
            .chain(
                (e.fleet || e.local && e.catalog.is_none())
                    .then_some([
                        // Pyfa applies Drone Navigation to drones and fighters, and
                        // the Light Fighters bonus to fighters requiring that skill.
                        (
                            6667,
                            DRONE_NAVIGATION_SKILL as i32,
                            2603,
                            vec![
                                owner_skill(2603, 37, 8, 3436),
                                owner_skill(2603, 37, 8, 23069),
                            ],
                        ),
                        (
                            6561,
                            LIGHT_FIGHTERS_SKILL as i32,
                            2603,
                            vec![owner_skill(2603, 37, 8, LIGHT_FIGHTERS_SKILL as i32)],
                        ),
                    ])
                    .into_iter()
                    .flatten(),
            )
            .chain(
                ((e.fleet || e.local && e.catalog.is_none()) && !bay_survival_effects).then(|| {
                    // The compact bay table already supplies this skill effect.
                    (
                        6585,
                        24313,
                        0,
                        vec![modifier("ItemModifier", "shipID", 280, 2367, 0, None)],
                    )
                }),
            )
            .chain(fleet_effects)
            .chain(
                e.fleet
                    .then_some([
                        // Pyfa effects 7171 through 7173 scale the Zarmazd's bonuses
                        // before applying them to Mutadaptive repairers.
                        (
                            3_017_171,
                            47868,
                            0,
                            vec![modifier("ItemModifier", "shipID", 280, 2764, 0, None)],
                        ),
                        (
                            3_017_172,
                            12096,
                            0,
                            vec![
                                modifier("ItemModifier", "shipID", 280, 678, 0, None),
                                modifier("ItemModifier", "shipID", 280, 679, 0, None),
                            ],
                        ),
                        (7171, 49713, 0, vec![group(2764, 54, 2018)]),
                        (7172, 49713, 0, vec![group(678, 6, 2018)]),
                        (7173, 49713, 0, vec![group(679, 84, 2018)]),
                        // Capital Repair Systems and the Moros hull both reduce cycle time.
                        (1635, 21803, 312, vec![scope(312, 73, 21803)]),
                        (
                            3_016_508,
                            20531,
                            0,
                            vec![modifier("ItemModifier", "shipID", 280, 2291, 0, None)],
                        ),
                        (6508, 19724, 0, vec![scope(2291, 73, 21803)]),
                    ])
                    .into_iter()
                    .flatten(),
            )
            .chain(e.local.then(weapon::skill_effects).into_iter().flatten())
            .chain(e.local.then(weapon::hull_effects).into_iter().flatten())
            .chain(
                (e.local && e.catalog.is_none())
                    .then(weapon::drake_effects)
                    .into_iter()
                    .flatten(),
            )
            .chain(
                (e.local && e.catalog.is_none())
                    .then(|| {
                        tempest::skill_effects()
                            .chain(rupture::skill_effects())
                            .chain(weapon::vexor_effects())
                    })
                    .into_iter()
                    .flatten(),
            )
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
                .chain(
                    archived_missile::ITEM_EFFECTS
                        .iter()
                        .copied()
                        .filter(|_| e.catalog.is_none()),
                )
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
        } else if !e.catalog_item_effects.is_empty() {
            let mut compact = match e.target_damage_graph {
                Some(DamageGraphCatalog::Projected) => catalog::CatalogDogma::open_target_damage(),
                Some(DamageGraphCatalog::Vedmak) => catalog::CatalogDogma::open_vedmak_damage(),
                None => catalog::CatalogDogma::open_local(),
            };
            if e.catalog_item_effects
                .iter()
                .any(|&(type_id, _)| COMPARISON_BOOSTERS.contains(&(type_id as TypeId)))
            {
                compact.include_blue_pill();
            }
            if e.catalog_item_effects
                .iter()
                .any(|&(type_id, _)| type_id == C5_PULSAR as i32)
            {
                compact.include_c5_pulsar();
            }
            #[cfg(feature = "mcp-preview")]
            if e.catalog_item_effects
                .iter()
                .any(|&(id, _)| id == crate::refine_incoming_ecm::HORNET_EC_300 as i32)
            {
                compact.include_incoming_ecm();
                crate::refine_incoming_ecm::add_abilities(&mut data);
            }
            #[cfg(feature = "mcp-preview")]
            if e.catalog_item_effects
                .iter()
                .any(|&(id, _)| id == crate::refine_activation::BIFROST as i32)
            {
                compact.include_activation();
            }
            #[cfg(feature = "mcp-preview")]
            if e.catalog_item_effects
                .iter()
                .any(|&(id, _)| id == crate::refine_structure_targeting::ASTRAHUS as i32)
            {
                compact.include_structure_targeting();
            }
            #[cfg(feature = "mcp-preview")]
            if e.catalog_item_effects
                .iter()
                .any(|&(id, _)| id == crate::refine_structure_service::MANUFACTURING_PLANT as i32)
            {
                compact.include_structure_service();
            }
            if bay_survival_effects {
                compact.include_bay_survival();
            }
            compact.augment(&mut data, &e.catalog_item_effects);
        }
        if e.fleet {
            fleet_bursts::add_buffs(&mut data);
        } else if e.local && e.catalog.is_none() {
            fleet_bursts::add_ordinary_hull_defense(&mut data);
        }
        if e.local || e.fleet {
            refine_fighters::add_abilities(&mut data);
        }
        Ok(data)
    }
}

impl ed::EveDataHandlerCore for PyfaMissileHandler {
    fn get_data_version(&self) -> Result<String, EveDataHandlerError> {
        self.0.get_data_version()
    }

    fn get_data(&self) -> Result<ed::EData, EveDataHandlerError> {
        let mut data = self.0.get_data()?;
        if !self.1.is_empty() {
            // Only CPU, power and charge damage change. These values feed
            // Refine as base attributes and do not define effect metadata.
            let mut pending = self.1.clone();
            for row in &mut data.item_attrs.data {
                if let Some(index) = pending.iter().position(|&(item, attribute, _)| {
                    row.item_id == db_item_id(item as i32)
                        && row.attr_id == attr_id(attribute as i32)
                }) {
                    row.value = float(pending.swap_remove(index).2);
                    if pending.is_empty() {
                        break;
                    }
                }
            }
            if !pending.is_empty() {
                return Err(EveDataHandlerError::new(std::io::Error::other(
                    "A saved attribute is missing from the verified fitting data.",
                )));
            }
        }
        Ok(data)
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
        MissileEffects::Pyfa => ed::EveDataHandler::from(PyfaMissileHandler(handler, Vec::new())),
        MissileEffects::Refine => ed::EveDataHandler::from(handler),
    };
    Src::new(&handler, None).map_err(|error| CatalogError::Refine(format!("{error:?}")))
}

// Pyfa eos/effects.py defines effect behavior and active/passive timing
// (for example Effect4 and Effect101). Attribute IDs come from the pinned
// eve.db dgmattribs table. The fixture exporter uses the same mapping and
// default-effect set: tools/refine_parity/pyfa_slice.py.
const PASSIVE: i32 = 0;
const ACTIVE: i32 = 1;
const TARGET: i32 = 2;
const ONLINE: i32 = 4;
const OVERLOAD: i32 = 5;
const THERMODYNAMICS_LEVEL_EFFECT: i32 = 3195;
const THERMODYNAMICS_DAMAGE_EFFECT: i32 = 3196;
const RACK_HEAT_EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(THERMODYNAMICS_LEVEL_EFFECT, PASSIVE),
    EffectTiming::new(THERMODYNAMICS_DAMAGE_EFFECT, PASSIVE),
];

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
    EffectTiming::new(58, ONLINE),
    EffectTiming::new(101, ACTIVE).duration(51),
    EffectTiming::new(2029, ONLINE),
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
    4, 9, 34, 39, 101, 2255, 2670, 2757, 2857, 5230, 5934, 6187, 6426, 6730, 6731, 6995,
];
const ENERGY_NEUTRALIZER_EFFECT: EffectTiming = EffectTiming::new(6187, TARGET)
    .capacitor(6)
    .duration(73)
    .optimal(54)
    .falloff(2044);
const ANCILLARY_SHIELD_EFFECT: i32 = 4936;
const CYCLONE_SHIELD_BONUS: i32 = 5351;
const CYCLONE_SHIELD_SKILL_EFFECT: i32 = 5290;
const CYCLONE_SHIELD_EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(ANCILLARY_SHIELD_EFFECT, ACTIVE)
        .capacitor(6)
        .duration(73),
    EffectTiming::new(CYCLONE_SHIELD_BONUS, PASSIVE),
    // Minmatar Battlecruiser skill scales the hull's shield boost bonus.
    EffectTiming::new(CYCLONE_SHIELD_SKILL_EFFECT, PASSIVE),
];
const MUTADAPTIVE_EFFECT: EffectTiming = EffectTiming::new(7166, TARGET)
    .capacitor(6)
    .duration(73)
    .optimal(54);
const FLEET_EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(213, PASSIVE),
    EffectTiming::new(214, PASSIVE),
    EffectTiming::new(448, PASSIVE),
    EffectTiming::new(504, PASSIVE),
    EffectTiming::new(27, ACTIVE).capacitor(6).duration(73),
    EffectTiming::new(6582, ACTIVE).duration(73),
    MUTADAPTIVE_EFFECT,
    ENERGY_NEUTRALIZER_EFFECT,
    EffectTiming::new(6652, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54)
        .falloff(2044),
    EffectTiming::new(6184, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54)
        .falloff(2044),
    EffectTiming::new(6185, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54)
        .falloff(2044),
    EffectTiming::new(6188, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54)
        .falloff(2044),
    EffectTiming::new(6186, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54)
        .falloff(2044),
];
const CAPACITOR_SCHEDULE_EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(804, PASSIVE),
    EffectTiming::new(2971, ACTIVE),
    EffectTiming::new(6184, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54)
        .falloff(2044),
    EffectTiming::new(6197, TARGET)
        .duration(73)
        .optimal(54)
        .falloff(2044),
];
// Heat effects and source attributes follow Pyfa eos/effects.py
// Effect3001, Effect3175 and Effect3201. None is a default cycle effect.
const EWAR_DAMP_EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(3597, PASSIVE),
    EffectTiming::new(3598, PASSIVE),
    EffectTiming::new(6422, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54)
        .falloff(2044),
];
const EWAR_GRAPH_EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(3599, PASSIVE),
    EffectTiming::new(3600, PASSIVE),
    EffectTiming::new(3686, PASSIVE),
    EffectTiming::new(6423, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54)
        .falloff(2044),
    EffectTiming::new(6424, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54)
        .falloff(2044),
    EffectTiming::new(6470, TARGET)
        .capacitor(6)
        .duration(73)
        .optimal(54)
        .falloff(2044),
];
const TARGET_PAINTER_EFFECT: EffectTiming = EffectTiming::new(6425, TARGET)
    .capacitor(6)
    .duration(73)
    .optimal(54)
    .falloff(2044);
const CRYSTAL_EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(1395, PASSIVE),
    EffectTiming::new(1397, PASSIVE),
];
const ROGUE_NAVIGATION_EFFECT: EffectTiming = EffectTiming::new(2422, PASSIVE);
const LOCAL_EFFECTS: &[EffectTiming] = &[
    ENERGY_NEUTRALIZER_EFFECT,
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
    DRONE_AMPLIFIER_EFFECT,
];
const DRONE_AMPLIFIER_EFFECT: EffectTiming = EffectTiming::new(6556, ONLINE);
// Pyfa supplies distinct timing attributes for each Firbolg ability.
const FIRBOLG_EFFECTS: &[EffectTiming] = &[
    EffectTiming::new(refine_fighters::MISSILES, TARGET)
        .duration(2182)
        .optimal(2149),
    EffectTiming::new(refine_fighters::MICROWARPDRIVE, ACTIVE).duration(2157),
    EffectTiming::new(refine_fighters::PRIMARY_ATTACK, TARGET)
        .duration(2233)
        .optimal(2236)
        .falloff(2237),
];
pub(crate) const KESTREL: TypeId = 602;
pub(crate) const PACIFIER: TypeId = 44993;
pub(crate) const DRAKE: TypeId = 24698;
pub(crate) const MAGNATE: TypeId = 29248;
pub(crate) const TEMPEST: TypeId = 639;
pub(crate) const LARGE_ARMOR_REPAIRER_II: TypeId = 3540;
pub(crate) const HOWITZER_ARTILLERY_II: TypeId = 2961;
pub(crate) const EMP_L: TypeId = 201;
pub(crate) const COMPACT_5MN_MICROWARPDRIVE: TypeId = 5973;
pub(crate) const VEXOR: TypeId = 626;
pub(crate) const DUAL_150MM_RAILGUN_I: TypeId = 567;
pub(crate) const ANTIMATTER_CHARGE_M: TypeId = 230;
pub(crate) const VEXOR_RACKS: [(crate::Slot, usize); 4] = [
    (crate::Slot::High, 4),
    (crate::Slot::Med, 4),
    (crate::Slot::Low, 5),
    (crate::Slot::Rig, 3),
];
pub(crate) const HEAVY_MISSILE_LAUNCHER_I: TypeId = 501;
pub(crate) const HEAVY_MISSILE_LAUNCHER_II: TypeId = 2410;
pub(crate) const SCOURGE_HEAVY_MISSILE: TypeId = 209;
#[cfg(feature = "mcp-preview")]
pub(crate) const TENGU_CHARGED_LAUNCHER: ModuleSupport = ModuleSupport::new(
    HEAVY_MISSILE_LAUNCHER_II,
    ModuleRack::High,
    true,
    &[SCOURGE_HEAVY_MISSILE],
);
pub(crate) const SCOURGE_FURY_HEAVY_MISSILE: TypeId = 2629;
pub(crate) const MULTISPECTRUM_SHIELD_HARDENER_II: TypeId = 2281;
pub(crate) const AFTERBURNER_10MN_II: TypeId = 12058;
pub(crate) const HIGH_GRADE_CRYSTALS: [TypeId; 6] = [20121, 20157, 20158, 20159, 20160, 20161];
pub(crate) const LOW_GRADE_CRYSTAL_OMEGA: TypeId = 33928;
// Physical implant slots 1 through 6. Pyfa's preset order differs for Mid and Low.
pub(crate) const CRYSTAL_GRADES: [[TypeId; 6]; 3] = [
    HIGH_GRADE_CRYSTALS,
    [22107, 22108, 22111, 22109, 22110, 22112],
    [33923, 33924, 33927, 33925, 33926, LOW_GRADE_CRYSTAL_OMEGA],
];
pub(crate) const CRYSTAL_PREREQUISITES: [TypeId; 2] = [3402, 3411]; // Science and Cybernetics.
pub(crate) const BASILISK: TypeId = 11985;
pub(crate) const VULTURE: TypeId = 22446;
pub(crate) const DRAKE_EFT_MODULES: &[TypeId] = &[
    HEAVY_MISSILE_LAUNCHER_II,
    MULTISPECTRUM_SHIELD_HARDENER_II,
    archived_missile::MISSILE_GUIDANCE_COMPUTER_II,
    AFTERBURNER_10MN_II,
    archived_missile::SHIELD_POWER_RELAY,
    2553, // EM Shield Amplifier II
    archived_missile::MEDIUM_THERMAL_SHIELD_REINFORCER_II,
];
pub(crate) const VULTURE_EFT_MODULES: &[TypeId] = &[HEAVY_MISSILE_LAUNCHER_I];
pub(crate) const MAGNATE_EFT_MODULES: &[TypeId] = &[
    10998, // Warp Core Stabilizer I
    11640, // Warp Core Stabilizer II
    2605,  // Nanofiber Internal Structure II
    COMPACT_5MN_MICROWARPDRIVE,
];
pub(crate) const TEMPEST_EFT_MODULES: &[TypeId] = &[LARGE_ARMOR_REPAIRER_II, HOWITZER_ARTILLERY_II];
pub(crate) const REMOTE_SHIELD_BOOSTER: TypeId = 3608;
pub(crate) const SMALL_REMOTE_HULL_REPAIRER_I: TypeId = 27932;
pub(crate) const LARGE_REMOTE_ARMOR_REPAIRER_I: TypeId = 11359;
pub(crate) const ZARMAZD: TypeId = 49713;
pub(crate) const MOROS: TypeId = 19724;
pub(crate) const MUTADAPTIVE_ARMOR_REPAIRER: TypeId = 49770;
pub(crate) const SIEGE_MODULE_I: TypeId = 20280;
pub(crate) const CAPITAL_ARMOR_REPAIRER_I: TypeId = 20701;
// Slot 1 choices offered by Pyfa from a Blue Pill. AIR has no reverse menu.
pub(crate) const AIR_OVERCLOCKER_III: TypeId = 63821;
pub(crate) const COMPARISON_BOOSTERS: [TypeId; 6] =
    [9950, 10155, 10156, 28670, 32248, AIR_OVERCLOCKER_III];
// Target Navigation Prediction gives the charge's baseline velocity. Neurotoxin
// Control modifies the selected penalties before they are applied.
pub(crate) const BLUE_PILL_SKILLS: [TypeId; 2] = [20314, 25538];
pub(crate) const BIOLOGY: TypeId = 3405;
pub(crate) const C5_PULSAR: TypeId = 30868;
pub(crate) const ANCILLARY_REMOTE_SHIELD_BOOSTER: TypeId = 41482;
pub(crate) const NAVY_CAP_BOOSTER_200: TypeId = 31998;
pub(crate) const REMOTE_CAPACITOR_TRANSMITTER: TypeId = 12102;
pub(crate) const WEBIFIER_II: TypeId = 527;
pub(crate) const NEUTRALIZER_II: TypeId = 12267;
#[cfg(feature = "mcp-preview")]
pub(crate) const SHIELD_COMMAND_BURST: TypeId = 43555;
#[cfg(feature = "mcp-preview")]
pub(crate) const SHIELD_MINDLINK: TypeId = 21888;
pub(crate) const CARACAL: TypeId = 621;
pub(crate) const CARACAL_HIGH_SLOTS: u32 = 5;
// Caldari Cruiser and its destroyer prerequisite supplement the missile report skills.
pub(crate) const CARACAL_REPORT_SKILLS: &[TypeId] = &[3334, 33092];
pub(crate) const RIFTER: TypeId = 587;
pub(crate) const RIFTER_HIGH_SLOTS: u32 = 3;
pub(crate) const SMALL_CORE_DEFENSE_FIELD_EXTENDER_I: TypeId = 31788;
pub(crate) const SMALL_SHIELD_EXTENDER_I: TypeId = 377;
pub(crate) const LARGE_SHIELD_EXTENDER_I: TypeId = 3839;
pub(crate) const LARGE_SHIELD_EXTENDER_SUPPORT: ModuleSupport =
    ModuleSupport::new(LARGE_SHIELD_EXTENDER_I, ModuleRack::Mid, false, &[]);
pub(crate) const ROCKET_LAUNCHER_I: TypeId = 10629;
pub(crate) const MJOLNIR_ROCKET: TypeId = 2512;
pub(crate) const SCOURGE_ROCKET: TypeId = 266;
pub(crate) const DRONE_DAMAGE_AMPLIFIER_II: TypeId = 4405;
pub(crate) const LOCAL_LIGHT_CHARGES: &[TypeId] =
    &[210, 211, 212, 213, 27353, 27371, 27375, 27387, 32463];
pub(crate) const LOCAL_CHARACTER: TypeId = 1373;

pub(crate) fn is_rifter_shield_extender(id: TypeId) -> bool {
    matches!(id, SMALL_SHIELD_EXTENDER_I | LARGE_SHIELD_EXTENDER_I)
}

pub(crate) fn supports_rifter_extender_fit(fit: &Fit) -> bool {
    fit.ship_type_id == RIFTER
        && fit.cargo.is_empty()
        && fit.drones.is_empty()
        && fit.fighters.is_empty()
        && fit.implants.is_empty()
        && fit.boosters.is_empty()
        && fit.mode_type_id.is_none()
        && match fit.modules.as_slice() {
            [module] => is_rifter_shield_extender(module.type_id),
            [first, second] => {
                first.type_id != second.type_id
                    && is_rifter_shield_extender(first.type_id)
                    && is_rifter_shield_extender(second.type_id)
            }
            _ => false,
        }
}

pub(crate) fn rifter_extender_scope_issue(
    fit: &Fit,
    constrain_small_extender: bool,
) -> Option<&'static str> {
    (fit.ship_type_id == RIFTER
        && fit.modules.iter().any(|module| {
            module.type_id == LARGE_SHIELD_EXTENDER_I
                || (constrain_small_extender && module.type_id == SMALL_SHIELD_EXTENDER_I)
        })
        && !supports_rifter_extender_fit(fit))
    .then_some("Use a Small Shield Extender I, a Large Shield Extender I, or one of each on an otherwise empty Rifter.")
}

pub(crate) fn local_rocket_high_slots(hull: TypeId) -> Option<u32> {
    match hull {
        CARACAL => Some(CARACAL_HIGH_SLOTS),
        RIFTER => Some(RIFTER_HIGH_SLOTS),
        _ => None,
    }
}

pub(crate) fn supports_local_rocket_module(
    module: &Module,
    high_slots: u32,
    allow_unloaded: bool,
) -> bool {
    module.type_id == ROCKET_LAUNCHER_I
        && module.slot_index.is_none_or(|index| index < high_slots)
        && (module.charge_type_id == Some(MJOLNIR_ROCKET)
            || allow_unloaded && module.charge_type_id.is_none())
        && module.state != Some(ModuleState::Overheated)
}

pub(crate) struct ModuleSupport {
    pub id: TypeId,
    pub rack: ModuleRack,
    pub has_active_state: bool,
    pub charges: &'static [TypeId],
}

pub(crate) const PASSIVE_HULL_MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(1317, ModuleRack::Low, false, &[]),
    ModuleSupport::new(2603, ModuleRack::Low, false, &[]),
];

#[cfg(feature = "mcp-preview")]
pub(crate) const COMPACT_LIGHT_LAUNCHER: ModuleSupport =
    ModuleSupport::new(8089, ModuleRack::High, true, &[210, 211]);

pub(crate) const SAVED_LIGHT_MISSILES: &[TypeId] = &[210, 211];

pub(crate) const MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(499, ModuleRack::High, true, SAVED_LIGHT_MISSILES),
    ModuleSupport::new(ROCKET_LAUNCHER_I, ModuleRack::High, true, &[SCOURGE_ROCKET]),
    ModuleSupport::new(399, ModuleRack::Mid, true, &[]),
    ModuleSupport::new(439, ModuleRack::Mid, true, &[]),
    ModuleSupport::new(SMALL_SHIELD_EXTENDER_I, ModuleRack::Mid, false, &[]),
    ModuleSupport::new(1195, ModuleRack::Mid, false, &[]),
    ModuleSupport::new(2046, ModuleRack::Low, false, &[]),
    ModuleSupport::new(12274, ModuleRack::Low, false, &[]),
];

// Explicitly excluded from saved-profile and ordinary fitting module support.
pub(crate) const APPLICATION_T2_MODULES: &[ModuleSupport] =
    &[ModuleSupport::new(2404, ModuleRack::High, true, &[210])];

#[cfg(feature = "mcp-preview")]
pub(crate) const CAPACITOR_SCHEDULE_MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(
        crate::refine_scenario::WARP_CORE_STABILIZER,
        ModuleRack::Low,
        true,
        &[],
    ),
    ModuleSupport::new(
        crate::refine_scenario::RAILGUN,
        ModuleRack::High,
        true,
        &[crate::refine_scenario::RAILGUN_CHARGE],
    ),
    ModuleSupport::new(
        crate::refine_scenario::DISINTEGRATOR,
        ModuleRack::High,
        true,
        &[crate::refine_scenario::PLASMA],
    ),
    ModuleSupport::new(
        crate::refine_scenario::NOSFERATU,
        ModuleRack::High,
        true,
        &[],
    ),
];

#[cfg(feature = "mcp-preview")]
pub(crate) const EWAR_MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(527, ModuleRack::Mid, true, &[]),
    ModuleSupport::new(1969, ModuleRack::Mid, true, &[29013, 29015]),
    ModuleSupport::new(NEUTRALIZER_II, ModuleRack::High, true, &[]),
    ModuleSupport::new(2575, ModuleRack::Mid, true, &[]),
    ModuleSupport::new(2109, ModuleRack::Mid, true, &[29005]),
    ModuleSupport::new(37546, ModuleRack::Mid, true, &[40334]),
    ModuleSupport::new(
        crate::refine_incoming_targeting::PAINTER,
        ModuleRack::Mid,
        true,
        &[],
    ),
];

#[cfg(feature = "mcp-preview")]
pub(crate) const FLEET_MODULES: &[ModuleSupport] = &[
    ModuleSupport::new(MUTADAPTIVE_ARMOR_REPAIRER, ModuleRack::High, true, &[]),
    ModuleSupport::new(SIEGE_MODULE_I, ModuleRack::High, true, &[]),
    ModuleSupport::new(CAPITAL_ARMOR_REPAIRER_I, ModuleRack::Low, true, &[]),
    ModuleSupport::new(REMOTE_SHIELD_BOOSTER, ModuleRack::High, true, &[]),
    ModuleSupport::new(SMALL_REMOTE_HULL_REPAIRER_I, ModuleRack::High, true, &[]),
    ModuleSupport::new(LARGE_REMOTE_ARMOR_REPAIRER_I, ModuleRack::High, true, &[]),
    ModuleSupport::new(
        ANCILLARY_REMOTE_SHIELD_BOOSTER,
        ModuleRack::High,
        true,
        &[NAVY_CAP_BOOSTER_200],
    ),
    ModuleSupport::new(REMOTE_CAPACITOR_TRANSMITTER, ModuleRack::High, true, &[]),
    ModuleSupport::new(
        SHIELD_COMMAND_BURST,
        ModuleRack::High,
        true,
        &[42695, 42696],
    ),
];

pub(crate) fn find_module(id: TypeId, local: bool) -> Option<&'static ModuleSupport> {
    MODULES
        .iter()
        .chain(local_modules().filter(|_| local))
        .find(|spec| spec.id == id)
}

pub(crate) fn archived_eft_modules(hull: TypeId) -> &'static [TypeId] {
    match hull {
        DRAKE => DRAKE_EFT_MODULES,
        VULTURE => VULTURE_EFT_MODULES,
        MAGNATE => MAGNATE_EFT_MODULES,
        TEMPEST => TEMPEST_EFT_MODULES,
        VEXOR => &[2046, 12056, DUAL_150MM_RAILGUN_I],
        _ => &[],
    }
}

pub(crate) fn vexor_eft_scope_issue(fit: &crate::Fit) -> Option<(&'static str, &'static str)> {
    use crate::ModuleState::{Offline, Online, Overheated};
    use crate::refine_drones::HOBGOBLIN_I;

    if fit.ship_type_id != VEXOR {
        return Some(("fit.ship_type_id", "Use a Vexor for this EFT workflow."));
    }
    if fit.mode_type_id.is_some() {
        return Some(("fit.mode_type_id", "Vexor has no tactical mode."));
    }
    if fit.unsupported_equipment(true).is_some() {
        return Some(("fit", "Use the Vexor's fitted modules, drones, and cargo."));
    }
    if !matches!(
        fit.drones.as_slice(),
        [] | [crate::DroneStack {
            type_id: HOBGOBLIN_I,
            mutation: None,
            ..
        }]
    ) {
        return Some(("fit.drones", "Use one merged Hobgoblin I stack."));
    }
    if fit
        .drones
        .iter()
        .any(|stack| stack.active_quantity > stack.quantity || stack.active_quantity > 5)
    {
        return Some((
            "fit.drones",
            "Deploy up to five Hobgoblin I from the carried stack.",
        ));
    }
    if fit
        .cargo
        .iter()
        .any(|stack| !matches!(stack.type_id, ANTIMATTER_CHARGE_M | HOBGOBLIN_I))
    {
        return Some((
            "fit.cargo",
            "Carried types are Antimatter Charge M and Hobgoblin I.",
        ));
    }
    let mut used_racks = [false; 3];
    for module in &fit.modules {
        let (rack, charge_supported) = match module.type_id {
            DUAL_150MM_RAILGUN_I => (
                0,
                module
                    .charge_type_id
                    .is_none_or(|charge| charge == ANTIMATTER_CHARGE_M),
            ),
            12056 => (1, module.charge_type_id.is_none()),
            2046 => (2, module.charge_type_id.is_none()),
            _ => {
                return Some((
                    "fit.modules",
                    "Use Damage Control I, 10MN Afterburner I, and Dual 150mm Railgun I.",
                ));
            }
        };
        if std::mem::replace(&mut used_racks[rack], true) {
            return Some((
                "fit.modules",
                "Use at most one of each qualified Vexor module.",
            ));
        }
        if !charge_supported
            || module.state == Some(Overheated)
            || (module.type_id == 2046 && !matches!(module.state, None | Some(Offline | Online)))
            || module
                .slot_index
                .is_some_and(|slot| slot as usize >= VEXOR_RACKS[rack].1)
            || module.range_m.is_some()
            || module.spool.is_some()
            || module.mutation.is_some()
        {
            return Some((
                "fit.modules",
                "Use valid Vexor rack positions and module states. Antimatter Charge M is the qualified railgun charge.",
            ));
        }
    }
    None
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
        .chain(archived_missile::MODULES)
        .chain(haul::MODULES)
        .chain(industry::MODULES)
        .chain(scout::MODULES)
        .chain(tempest::MODULES)
        .chain(rupture::MODULES)
}

fn local_rigs() -> impl Iterator<Item = TypeId> {
    common::RIGS
        .iter()
        .chain(haul::RIGS)
        .chain(scout::RIGS)
        .copied()
        .chain([archived_missile::MEDIUM_THERMAL_SHIELD_REINFORCER_II])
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
        || archived_missile::supports(hull, id)
        || haul::supports(hull, id)
        || industry::supports(hull, id)
        || scout::supports(hull, id)
        || (hull == TEMPEST && id == LARGE_ARMOR_REPAIRER_II)
        || (hull == rupture::RUPTURE && rupture::MODULES.iter().any(|module| module.id == id))
}

pub(crate) fn supports_tempest_artillery_fit(fit: &Fit) -> bool {
    fit.ship_type_id == TEMPEST
        && fit.unsupported_equipment(false).is_none()
        && fit.modules.iter().all(|module| {
            TEMPEST_EFT_MODULES.contains(&module.type_id)
                && !matches!(module.state, Some(crate::ModuleState::Overheated))
        })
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

    pub(crate) const fn new(
        id: TypeId,
        rack: ModuleRack,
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

pub(crate) fn slot_for_rack(rack: ModuleRack) -> Slot {
    match rack {
        ModuleRack::High => Slot::High,
        ModuleRack::Mid => Slot::Med,
        ModuleRack::Low => Slot::Low,
    }
}

// Pilot skills that can change the qualified metrics. The loader adds the
// requirements of the supported hull, equipment, charges and skills.
const EFFECT_SKILLS: &[TypeId] = &[
    3318, 3319, 3320, 3321, 3330, 3413, 3424, 3425, 3426, 11207, 20315, 21071,
];
pub(crate) const SHIELD_MANAGEMENT: TypeId = 3419;
pub(crate) const TANK_SKILLS: &[TypeId] = &[3392, 3394, SHIELD_MANAGEMENT];
#[cfg(feature = "mcp-preview")]
pub(crate) const PROPULSION_SPEED_SKILLS: &[TypeId] = &[3449, 3452];
pub(crate) const WARP_GRAPH_SKILLS: &[TypeId] = &[3449, 3455];
pub(crate) const CAPACITOR_SKILLS: &[TypeId] = &[3417, 3418, 3451, 21059];
pub(crate) const THERMODYNAMICS: TypeId = 28164;
#[cfg(feature = "mcp-preview")]
pub(crate) const REPORT_SKILLS: &[TypeId] = &[
    3327, 3416, 3428, 3431, 3449, 3452, 3453, 3454, 12441, 12442, 20312, 20314, 33000,
];
#[cfg(feature = "mcp-preview")]
pub(crate) fn extra_report_skills() -> impl Iterator<Item = TypeId> {
    REPORT_SKILLS
        .iter()
        .chain(CAPACITOR_SKILLS)
        .chain(TANK_SKILLS)
        .copied()
}
#[cfg(feature = "mcp-preview")]
pub(crate) const REPORT_MWD: TypeId = 434;
#[cfg(feature = "mcp-preview")]
pub(crate) const EFS_CHARACTER_SKILLS: &[TypeId] = &[3429, 3430, 3437, 23566];
#[cfg(feature = "mcp-preview")]
pub(crate) const REPORT_MWD_SUPPORT: ModuleSupport =
    ModuleSupport::new(REPORT_MWD, ModuleRack::Mid, true, &[]);

pub(crate) fn prepare(db: &Connection) -> Result<PreparedLocal, CatalogError> {
    prepare_slice_inner(db, false, None, false, false, false, None)
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn prepare_missile_graph(db: &Connection) -> Result<PreparedLocal, CatalogError> {
    prepare_slice_inner(db, false, None, true, false, false, None)
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn prepare_t2_crossover(db: &Connection) -> Result<PreparedLocal, CatalogError> {
    prepare_slice_inner(db, false, None, true, true, false, None)
}

const MISSILE_PROFILE_TARGETS: [(i32, f64, f64, f64); 2] =
    [(901_000, 25.0, 38.0, 350.0), (901_001, 250.0, 400.0, 60.0)];
#[cfg(feature = "mcp-preview")]
pub(crate) const MISSILE_SWEEP_TARGETS: [[TypeId; 3]; 2] =
    [[901_023, 901_024, 901_025], [901_026, 901_027, 901_028]];
pub(crate) const SIGNATURE_RADIUS: i32 = 552;

#[cfg(feature = "mcp-preview")]
fn add_missile_sweep_targets(db: &Connection, export: &mut GameData) -> Result<(), CatalogError> {
    for id in MISSILE_SWEEP_TARGETS
        .into_iter()
        .flatten()
        .map(|id| id as i32)
    {
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM invtypes WHERE typeID=?1)",
            [id],
            |row| row.get::<_, bool>(0),
        )? || export.items.iter().any(|(existing, _)| *existing == id)
        {
            return Err(CatalogError::Refine(format!(
                "Private missile sweep target type {id} collides with game data"
            )));
        }
    }
    // Refine exposes arbitrary fitted attributes on mutated drones. Give the
    // target-only types the same physical values as the existing graph profiles.
    if !export.groups.iter().any(|&(group, _)| group == 100) {
        export.groups.push((100, 18));
    }
    for (ids, (_, radius, signature, speed)) in MISSILE_SWEEP_TARGETS
        .into_iter()
        .zip(MISSILE_PROFILE_TARGETS)
    {
        let [base, mutated, mutator] = ids.map(|id| id as i32);
        export
            .items
            .extend([(base, 100), (mutated, 100), (mutator, 100)]);
        export.item_attrs.extend([
            (base, 162, radius),
            (base, SIGNATURE_RADIUS, signature),
            (base, 37, speed),
        ]);
        export.mutations.push((mutator, base, mutated));
        export.mutation_attrs.push((
            mutator,
            SIGNATURE_RADIUS,
            0.0,
            crate::refine_missile_graph::MAX_TARGET_AXIS / signature,
        ));
    }
    Ok(())
}

pub(crate) struct PreparedLocal {
    pub source: Src,
    #[cfg(feature = "mcp-preview")]
    pub override_sources: Option<OverrideSources>,
    pub skills: Vec<TypeId>,
    #[cfg(feature = "mcp-preview")]
    pub fleet_skills: Vec<TypeId>,
    #[cfg(feature = "mcp-preview")]
    pub dna_charges: HashMap<(TypeId, TypeId), u32>,
    #[cfg(feature = "mcp-preview")]
    pub saved_missile_volumes: HashMap<TypeId, f64>,
    pub bare_skills: HashMap<TypeId, Vec<TypeId>>,
    pub drone_skills: HashMap<TypeId, Vec<TypeId>>,
    pub fighter_skills: Vec<TypeId>,
    pub ordinary_drone_hulls: HashSet<TypeId>,
    pub mixed_skills: Vec<TypeId>,
    pub catalog_modules: HashMap<TypeId, CatalogModule>,
    pub scrambler_bounds: Option<crate::refine_scrambler::OptimalBounds>,
}

pub(crate) const CONFESSOR: TypeId = 34317;
pub(crate) const CONFESSOR_MODES: &[TypeId] = &[34319, 34321, 34323];

pub(crate) fn bare_confessor(fit: &Fit) -> bool {
    fit.ship_type_id == CONFESSOR
        && fit.modules.is_empty()
        && fit.drones.is_empty()
        && fit.cargo.is_empty()
        && fit.fighters.is_empty()
        && fit.implants.is_empty()
        && fit.boosters.is_empty()
}

pub(crate) fn confessor_mode(fit: &Fit) -> TypeId {
    fit.mode_type_id.unwrap_or(CONFESSOR_MODES[0])
}

pub(crate) fn prepare_local(db: &Connection) -> Result<PreparedLocal, CatalogError> {
    prepare_slice_inner(db, true, None, false, false, false, None)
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

pub(crate) fn prepare_catalog(
    db: &Connection,
    types: &LocalTypeCatalog,
) -> Result<PreparedLocal, CatalogError> {
    prepare_slice_inner(db, true, Some(types), false, false, false, None)
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn prepare_vedmak_spool_graph(db: &Connection) -> Result<PreparedLocal, CatalogError> {
    prepare_slice_inner(db, true, None, false, false, true, None)
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn prepare_target_damage_graph(db: &Connection) -> Result<PreparedLocal, CatalogError> {
    prepare_slice_inner(
        db,
        false,
        None,
        false,
        false,
        false,
        Some(DamageGraphCatalog::Projected),
    )
}

#[cfg(feature = "mcp-preview")]
pub(crate) fn prepare_vedmak_damage_graph(db: &Connection) -> Result<PreparedLocal, CatalogError> {
    prepare_slice_inner(
        db,
        false,
        None,
        false,
        false,
        false,
        Some(DamageGraphCatalog::Vedmak),
    )
}

const ISHTAR_GRAPH_ITEMS: &[TypeId] = &[12005, 2446, DRONE_DAMAGE_AMPLIFIER_II];
const ISHTAR_GRAPH_SKILLS: &[TypeId] = &[
    3332,
    16591,
    3428,
    3436,
    3437,
    3441,
    3442,
    3449,
    12305,
    12486,
    23566,
    DRONE_SHARPSHOOTING,
];
pub(crate) const STORMBRINGER: TypeId = 54732;
pub(crate) const VORTON_PROJECTOR: TypeId = 54745;
pub(crate) const VORTON_CHARGE: TypeId = 54773;
const STORMBRINGER_GRAPH_ITEMS: &[TypeId] = &[STORMBRINGER, VORTON_PROJECTOR, VORTON_CHARGE];
const STORMBRINGER_GRAPH_SKILLS: &[TypeId] = &[54840, 54841, 55032, 55033, 55035, 55511];
const VEDMAK_GRAPH_ITEMS: &[TypeId] = &[
    crate::refine_scenario::VEDMAK,
    crate::refine_scenario::DISINTEGRATOR,
    crate::refine_scenario::PLASMA,
];
const VEDMAK_GRAPH_SKILLS: &[TypeId] = &[
    3300, 3310, 3311, 3312, 3315, 3317, 3428, 3437, 3449, 23566, 47868, 47871,
];
const VEDMAK_GRAPH_CATALOG_SKILLS: &[TypeId] = &[3311, 3312, 3317, 3437, 23566, 47868];

fn prepare_slice_inner(
    db: &Connection,
    local: bool,
    catalog_types: Option<&LocalTypeCatalog>,
    missile_graph: bool,
    crossover: bool,
    vedmak_spool: bool,
    target_damage_graph: Option<DamageGraphCatalog>,
) -> Result<PreparedLocal, CatalogError> {
    let catalog_profile = catalog_types.is_some();
    let projected_damage_graph = target_damage_graph == Some(DamageGraphCatalog::Projected);
    let vedmak_damage_graph = target_damage_graph == Some(DamageGraphCatalog::Vedmak);
    let fleet =
        cfg!(feature = "mcp-preview") && !local && !missile_graph && target_damage_graph.is_none();
    let crystal_repair = local && !catalog_profile && !vedmak_spool;
    let local_catalog_effects = local && !catalog_profile && !vedmak_spool;
    let local_mcp_effects = cfg!(feature = "mcp-preview") && local_catalog_effects;
    let catalog = catalog_profile.then(catalog::CatalogDogma::open);
    let catalog_modules = catalog
        .as_ref()
        .map(|data| data.modules.clone())
        .unwrap_or_default();
    let mut skills: BTreeSet<_> = EFFECT_SKILLS.iter().copied().collect();
    if missile_graph {
        skills.extend([12441, 12442, 20312, 20314, 3428, 3449, 3452]);
    }
    if local {
        skills.insert(3436); // Drones: a fixture override and the active-drone limit.
    }
    if projected_damage_graph {
        skills.extend(ISHTAR_GRAPH_SKILLS);
        skills.extend(STORMBRINGER_GRAPH_SKILLS);
    }
    if vedmak_damage_graph {
        skills.extend(VEDMAK_GRAPH_SKILLS);
    }
    let mut ids = skills.clone();
    if projected_damage_graph {
        ids.extend(ISHTAR_GRAPH_ITEMS);
        ids.extend(STORMBRINGER_GRAPH_ITEMS);
    }
    if vedmak_damage_graph {
        ids.extend(VEDMAK_GRAPH_ITEMS);
    }
    ids.insert(KESTREL);
    if missile_graph {
        ids.insert(WEBIFIER_II);
    }
    for module in MODULES {
        ids.insert(module.id);
        ids.extend(module.charges);
    }
    #[cfg(feature = "mcp-preview")]
    if local_mcp_effects {
        ids.insert(COMPACT_LIGHT_LAUNCHER.id);
    }
    if crossover {
        for module in APPLICATION_T2_MODULES {
            ids.insert(module.id);
            ids.extend(module.charges);
        }
    }
    if local {
        ids.extend(LOCAL_LIGHT_CHARGES);
        if local_catalog_effects {
            ids.extend([refine_breacher::LAUNCHER, refine_breacher::POD]);
            ids.extend(refine_breacher::SKILLS);
        }
        ids.extend(CONFESSOR_MODES);
        // Antimatter Charge S is the pinned focused incompatible-charge input.
        ids.insert(222);
    }
    let local_ids = ids.clone();
    let mut mixed_skills = BTreeSet::new();
    let mut drones = HashMap::new();
    let mut bare = HashMap::new();
    let mut fighter_skills = BTreeSet::new();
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
        ids.extend(refine_drones::HELIOS_TRAVEL_SKILLS);
        collect_required_skills(&mut req, &mut requirements, mixed_ids, &mut mixed_skills)?;
        ids.extend(&mixed_skills);
        if !catalog_profile {
            ids.extend(tempest::EFFECT_SKILLS);
            ids.extend(rupture::SKILLS);
        }

        ids.insert(refine_drones::DRONE_INTERFACING);
        if local_mcp_effects {
            ids.extend([
                DRONE_DURABILITY_SKILL,
                DRONE_NAVIGATION_SKILL,
                DRONE_SHARPSHOOTING,
            ]);
        }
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
        ids.extend(refine_fighters::FIRBOLGS);
        if !catalog_profile {
            collect_required_skills(
                &mut req,
                &mut requirements,
                refine_fighters::FIRBOLGS.to_vec(),
                &mut fighter_skills,
            )?;
            fighter_skills.insert(DRONE_NAVIGATION_SKILL);
            ids.extend(&fighter_skills);
        }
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
    let mut fleet_skills = BTreeSet::new();
    if fleet {
        ids.extend([CARACAL, MJOLNIR_ROCKET, THERMODYNAMICS]);
        ids.extend(CARACAL_REPORT_SKILLS);
        let fleet_ids: Vec<_> = [
            BASILISK,
            ZARMAZD,
            MUTADAPTIVE_ARMOR_REPAIRER,
            MOROS,
            SIEGE_MODULE_I,
            CAPITAL_ARMOR_REPAIRER_I,
            REMOTE_SHIELD_BOOSTER,
            SMALL_REMOTE_HULL_REPAIRER_I,
            refine_drones::DOMINIX,
            LARGE_REMOTE_ARMOR_REPAIRER_I,
            ANCILLARY_REMOTE_SHIELD_BOOSTER,
            NAVY_CAP_BOOSTER_200,
            REMOTE_CAPACITOR_TRANSMITTER,
            WEBIFIER_II,
            NEUTRALIZER_II,
        ]
        .into_iter()
        .chain(fleet_bursts::ITEMS.iter().copied())
        .collect();
        fleet_skills.extend(&skills);
        fleet_skills.extend(TANK_SKILLS);
        fleet_skills.insert(3428);
        // Navigation and Acceleration Control determine the qualified Kestrels' maximum speeds.
        fleet_skills.extend([3449, 3452]);
        fleet_skills.extend(fleet_bursts::SKILLS);
        collect_required_skills(
            &mut req,
            &mut requirements,
            fleet_ids.clone(),
            &mut fleet_skills,
        )?;
        ids.extend(fleet_ids);
        ids.extend(&fleet_skills);

        let mut fighter_ids = vec![refine_fighters::THANATOS, DRONE_DAMAGE_AMPLIFIER_II];
        fighter_ids.extend(refine_fighters::FIRBOLGS);
        ids.extend(&fighter_ids);
        collect_required_skills(
            &mut req,
            &mut requirements,
            fighter_ids,
            &mut fighter_skills,
        )?;
        fighter_skills.insert(DRONE_NAVIGATION_SKILL);
        fighter_skills.retain(|skill| !fleet_skills.contains(skill));
        ids.extend(&fighter_skills);
    }
    if let Some(types) = catalog_types {
        for (id, category) in types.identities() {
            if category == 16 {
                skills.insert(id);
            }
            ids.insert(id);
        }
    }
    ids.extend(skills.iter().copied());
    // Prepare these types without adding them to the ordinary pilot skill set.
    ids.extend(TANK_SKILLS.iter().copied());
    #[cfg(feature = "mcp-preview")]
    if !local {
        ids.extend(REPORT_SKILLS);
        ids.extend(EFS_CHARACTER_SKILLS);
        ids.extend(CAPACITOR_SKILLS);
        ids.insert(REPORT_MWD);
    }
    if local {
        ids.extend(CAPACITOR_SKILLS.iter().copied());
        ids.extend(WARP_GRAPH_SKILLS.iter().copied());
        ids.extend([527, 12267, 3428]);
        if !catalog_profile {
            ids.extend([1969, 29013, 29015, 19759, 19760, 19766]);
        }
        ids.insert(3431);
        ids.extend([3327, 3449, 3452, 3453]);
        if !catalog_profile {
            ids.extend([
                crate::refine_scenario::RAILGUN_CHARGE,
                crate::refine_scenario::CONTROLLED_BURSTS,
                crate::refine_scenario::DISINTEGRATOR,
                crate::refine_scenario::PLASMA,
                crate::refine_scenario::BOMB_LAUNCHER,
                crate::refine_scenario::VOID_BOMB,
                crate::refine_scenario::TRANSFER,
                crate::refine_scenario::NEUTRALIZER,
                crate::refine_scenario::NOSFERATU,
            ]);
            ids.extend(crate::refine_scenario::DISINTEGRATOR_SKILLS);
        }
    }
    if local_catalog_effects {
        ids.extend([
            crate::refine_tank::ANCILLARY_SHIELD_BOOSTER,
            crate::refine_tank::NAVY_CAP_BOOSTER_400,
            crate::refine_tank::SHIELD_OPERATION,
        ]);
    }
    if crystal_repair {
        // Crystal prerequisites are installed only for a requested fit with implants.
        ids.extend(CRYSTAL_GRADES.into_iter().flatten());
        ids.extend(CRYSTAL_PREREQUISITES);
    }
    #[cfg(feature = "mcp-preview")]
    if local_mcp_effects {
        ids.insert(crate::refine_propulsion::ROGUE_NAVIGATION);
    }
    if local_catalog_effects {
        let result = refine_drones::mutation::RESULT;
        let mut relevant = BTreeSet::new();
        collect_required_skills(&mut req, &mut requirements, vec![result], &mut relevant)?;
        ids.extend(&relevant);
        ids.insert(result);
        drones.insert(result, relevant.into_iter().collect());
        ids.extend(refine_drones::mutation::MUTATORS);
        ids.extend([
            crate::refine_scrambler::ABYSSAL,
            crate::refine_scrambler::MUTAPLASMID,
        ]);
        ids.extend(crate::refine_tengu::SUBSYSTEMS.iter().map(|&(id, _)| id));
        ids.extend(crate::refine_procurer::catalog_types());
        ids.extend(golem::MODULES.iter().map(|module| module.id));
        ids.extend(golem::SKILLS);
        ids.insert(golem::SCOURGE_FURY);
    }
    if local_mcp_effects {
        ids.extend(COMPARISON_BOOSTERS);
        ids.extend([C5_PULSAR, THERMODYNAMICS, BIOLOGY]);
        ids.extend(BLUE_PILL_SKILLS);
        ids.extend([2109, 2575, 29005, 37546, 40334, 19761, 19767, 19922]);
        #[cfg(feature = "mcp-preview")]
        {
            ids.insert(MUTADAPTIVE_ARMOR_REPAIRER);
            ids.extend(crate::refine_incoming_targeting::PAINTERS);
            ids.extend(crate::refine_incoming_targeting::DAMPENERS);
            ids.extend(crate::refine_activation::CATALOG_TYPES);
            ids.extend(crate::refine_structure_targeting::CATALOG_TYPES);
            ids.insert(crate::refine_structure_service::MANUFACTURING_PLANT);
        }
    }
    #[cfg(feature = "mcp-preview")]
    let incoming_ecm_types = {
        use crate::refine_incoming_ecm::{DRONES, GRAVIMETRIC_COMPENSATION, SCARABS};
        let [hornet, vespa, wasp] = DRONES;
        let [scarab, scarab_ii, navy] = SCARABS;
        [
            hornet,
            vespa,
            wasp,
            scarab,
            scarab_ii,
            navy,
            GRAVIMETRIC_COMPENSATION,
        ]
    };
    #[cfg(feature = "mcp-preview")]
    if local_mcp_effects {
        ids.extend(incoming_ecm_types);
    }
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
        fleet,
        crossover,
        target_damage_graph,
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
    if fleet || target_damage_graph.is_some() {
        // Pyfa ship.extraAttributes supplies these character defaults. The
        // matching game database has the skill bonuses but omits character 1373.
        export.items.push((LOCAL_CHARACTER as i32, 1));
        export.item_attrs.extend([
            (LOCAL_CHARACTER as i32, 192, 2.0),
            (LOCAL_CHARACTER as i32, 458, 20_000.0),
        ]);
    }
    let mut item = db.prepare("SELECT typeID,groupID FROM invtypes WHERE typeID=?1")?;
    let mut attrs = db.prepare(
        "SELECT typeID,attributeID,value FROM dgmtypeattribs WHERE typeID=?1 ORDER BY attributeID",
    )?;
    let mut effects =
        db.prepare("SELECT effectID FROM dgmtypeeffects WHERE typeID=?1 ORDER BY effectID")?;
    let timings =
        || {
            EFFECTS
                .iter()
                .chain(FLEET_EFFECTS.iter().filter(|_| fleet))
                .chain(local_mcp_effects.then_some(&TARGET_PAINTER_EFFECT))
                .chain(local_mcp_effects.then_some(&MUTADAPTIVE_EFFECT))
                .chain(EWAR_GRAPH_EFFECTS.iter().filter(|_| local_mcp_effects))
                .chain(
                    RACK_HEAT_EFFECTS
                        .iter()
                        .filter(|_| local_mcp_effects || fleet),
                )
                .chain(
                    EWAR_DAMP_EFFECTS
                        .iter()
                        .filter(|_| local && !catalog_profile),
                )
                .chain(
                    CAPACITOR_SCHEDULE_EFFECTS
                        .iter()
                        .filter(|_| local && !catalog_profile),
                )
                .chain(
                    FIRBOLG_EFFECTS
                        .iter()
                        .filter(|_| fleet || local && !catalog_profile),
                )
                .chain(
                    CYCLONE_SHIELD_EFFECTS
                        .iter()
                        .filter(|_| local_catalog_effects),
                )
                .chain((fleet || projected_damage_graph).then_some(&DRONE_AMPLIFIER_EFFECT))
                .chain(LOCAL_EFFECTS.iter().filter(|effect| {
                    projected_damage_graph && matches!(effect.id, 10 | 146 | 1730)
                }))
                .chain(CRYSTAL_EFFECTS.iter().filter(|_| crystal_repair))
                .chain(local_mcp_effects.then_some(&ROGUE_NAVIGATION_EFFECT))
                .chain(
                    LOCAL_EFFECTS
                        .iter()
                        .chain(
                            archived_missile::EFFECTS
                                .iter()
                                .filter(|_| !catalog_profile),
                        )
                        .chain(common::EFFECTS)
                        .chain(haul::EFFECTS)
                        .chain(industry::EFFECTS)
                        .chain(scout::EFFECTS)
                        .chain(tempest::EFFECTS.iter().filter(|_| !catalog_profile))
                        .chain((!catalog_profile).then_some(&rupture::HARDENER_EFFECT))
                        .filter(|_| local),
                )
        };
    let effect_ids: HashSet<_> = timings().map(|effect| effect.id).collect();
    #[cfg(feature = "mcp-preview")]
    let mut dna_attrs = HashMap::new();
    for id in ids {
        let item_row = item
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or(CatalogError::Missing(id))?;
        export.items.push(item_row);
        let item_attrs = attrs
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<(i32, i32, f64)>, _>>()?;
        #[cfg(feature = "mcp-preview")]
        if fleet {
            for &(_, attr, value) in &item_attrs {
                if (attr == 38 && MODULES.iter().any(|m| m.id == id && !m.charges.is_empty()))
                    || (attr == 161
                        && (id == MJOLNIR_ROCKET
                            || MODULES.iter().any(|m| m.charges.contains(&id))))
                {
                    dna_attrs.insert((id, attr), value);
                }
            }
        }
        export.item_attrs.extend(item_attrs);
        let catalog_effects = projected_damage_graph
            && (ISHTAR_GRAPH_ITEMS.contains(&id)
                || (ISHTAR_GRAPH_SKILLS.contains(&id) && id != 3428)
                || STORMBRINGER_GRAPH_ITEMS.contains(&id)
                || STORMBRINGER_GRAPH_SKILLS.contains(&id))
            || vedmak_damage_graph
                && (VEDMAK_GRAPH_ITEMS.contains(&id) || VEDMAK_GRAPH_CATALOG_SKILLS.contains(&id))
            || catalog_profile
            || local_catalog_effects
                && (refine_breacher::uses_catalog_effects(id)
                    || crate::refine_tengu::uses_catalog_effects(id)
                    || CONFESSOR_MODES.contains(&id)
                    || matches!(id, golem::GOLEM | golem::BASTION)
                    || crate::refine_procurer::catalog_types()
                        .any(|mining_type| mining_type == id))
            || local_mcp_effects
                && (matches!(id, C5_PULSAR | BIOLOGY)
                    || COMPARISON_BOOSTERS.contains(&id)
                    || BLUE_PILL_SKILLS.contains(&id));
        #[cfg(feature = "mcp-preview")]
        let catalog_effects = catalog_effects
            || local_mcp_effects
                && (incoming_ecm_types.contains(&id)
                    || crate::refine_activation::CATALOG_TYPES.contains(&id)
                    || id == crate::refine_structure_service::MANUFACTURING_PLANT
                    || crate::refine_structure_targeting::CATALOG_TYPES.contains(&id));
        let fighter = refine_fighters::FIRBOLGS.contains(&id);
        #[cfg(feature = "mcp-preview")]
        let fighter =
            fighter || local_mcp_effects && crate::refine_incoming_ecm::SCARABS.contains(&id);
        for effect in effects.query_map([id], |r| r.get::<_, i32>(0))? {
            let effect = effect?;
            if catalog_effects
                // The CONCORD chain caps the fit's pilot security bonus before
                // applying it to modules requiring Shield Operation (Pyfa Effect6871).
                || local_catalog_effects && id == PACIFIER && matches!(effect, 6869..=6871)
                || local_mcp_effects
                    && matches!(
                        (id, effect),
                        (refine_drones::DOMINIX, 2186 | 5427 | 5428)
                            | (3336, 611) // Gallente Battleship scales the Dominix range and tracking bonus.
                            | (DRONE_SHARPSHOOTING, 167 | 6664)
                            | (refine_fighters::THANATOS, 6662)
                            | (DRONE_DURABILITY_SKILL, 251 | 270 | 280 | 6665)
                            | (24313, 6585)
                    )
            {
                export.catalog_item_effects.push((item_row.0, effect));
            }
            if (effect == 10
                && !refine_drones::ACTIVE_TYPES.contains(&id)
                && id != refine_drones::mutation::RESULT
                && !(projected_damage_graph && id == 2446)
                && !scout::uses_intrinsic_turret_damage(id))
                || (matches!(effect, 146 | 1730)
                    && !refine_drones::DAMAGE_SKILLS.contains(&id)
                    && !(local_catalog_effects && id == 60515)
                    && !(projected_damage_graph && id == 3441))
                // AIR uses the same passive agility and capacitor recharge modifiers as rigs.
                // The catalog loader skips effects already defined in common::EFFECTS.
                || (matches!(effect, 394 | 395 | 446 | 485)
                    && !is_local_rig(id)
                    && !(local_mcp_effects && id == AIR_OVERCLOCKER_III && matches!(effect, 395 | 485)))
                || (matches!(
                    effect,
                    refine_fighters::MISSILES
                        | refine_fighters::MICROWARPDRIVE
                        | refine_fighters::PRIMARY_ATTACK
                ) && !fighter)
            {
                continue;
            }
            if (effect == ANCILLARY_SHIELD_EFFECT
                && id != crate::refine_tank::ANCILLARY_SHIELD_BOOSTER)
                || (effect == CYCLONE_SHIELD_BONUS && id != crate::refine_tank::CYCLONE)
            {
                continue;
            }
            if effect_ids.contains(&effect)
                && (effect != 804
                    || matches!(
                        id,
                        crate::refine_scenario::RAILGUN_CHARGE | crate::refine_scenario::PLASMA
                    ))
            {
                export.item_effects.push((
                    item_row.0,
                    effect,
                    effect == 10
                        || effect == refine_fighters::PRIMARY_ATTACK
                        || (local && !catalog_profile && effect == 6422)
                        || (local_mcp_effects
                            && (effect == TARGET_PAINTER_EFFECT.id
                                || effect == MUTADAPTIVE_EFFECT.id))
                        || (local_mcp_effects && matches!(effect, 6423 | 6424 | 6470))
                        || (local
                            && !catalog_profile
                            && effect == archived_missile::MISSILE_GUIDANCE_EFFECT)
                        || (local && !catalog_profile && effect == tempest::ARMOR_REPAIR_EFFECT)
                        || (local && !catalog_profile && effect == rupture::HARDENER_EFFECT.id)
                        || effect == ANCILLARY_SHIELD_EFFECT
                        || DEFAULT_EFFECTS.contains(&effect)
                        || (local
                            && !catalog_profile
                            && effect == 6184
                            && id == crate::refine_scenario::TRANSFER)
                        || (local
                            && !catalog_profile
                            && effect == 6197
                            && id == crate::refine_scenario::NOSFERATU)
                        || (local
                            && !catalog_profile
                            && effect == 2971
                            && id == crate::refine_scenario::VOID_BOMB)
                        || (fleet
                            && matches!(
                                effect,
                                27 | 6184 | 6185 | 6186 | 6188 | 6582 | 6652 | 7166
                            ))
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
    if missile_graph || projected_damage_graph {
        // Target-only types are private to this focused source. Never insert
        // them into Rufa's public catalog or ordinary fitting sources.
        for (id, radius, signature, speed) in MISSILE_PROFILE_TARGETS {
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM invtypes WHERE typeID=?1)",
                [id],
                |row| row.get::<_, bool>(0),
            )? || export.items.iter().any(|(existing, _)| *existing == id)
            {
                return Err(CatalogError::Refine(format!(
                    "Private missile target type {id} collides with game data"
                )));
            }
            export.items.push((id, 25));
            export.item_attrs.extend([
                (id, 162, radius),
                (id, SIGNATURE_RADIUS, signature),
                (id, 37, speed),
            ]);
        }
    }
    #[cfg(feature = "mcp-preview")]
    if missile_graph && !crossover {
        add_missile_sweep_targets(db, &mut export)?;
    }
    #[cfg(feature = "mcp-preview")]
    let mut dna_charges = HashMap::new();
    #[cfg(feature = "mcp-preview")]
    if fleet {
        let pairs = MODULES
            .iter()
            .flat_map(|module| {
                module
                    .charges
                    .iter()
                    .map(move |&charge| (module.id, charge))
            })
            .chain([(ROCKET_LAUNCHER_I, MJOLNIR_ROCKET)]);
        for (module, charge) in pairs {
            let ratio = dna_attrs
                .get(&(module, 38))
                .zip(dna_attrs.get(&(charge, 161)))
                .filter(|(capacity, volume)| {
                    capacity.is_finite() && **capacity > 0.0 && volume.is_finite() && **volume > 0.0
                })
                .map(|(capacity, volume)| capacity / volume)
                .filter(|ratio| ratio.is_finite() && *ratio > 0.0);
            let count = ratio
                .map(crate::evaluation::pyfa_charge_count)
                .unwrap_or(0.0) as u32;
            dna_charges.insert((module, charge), count.max(1));
        }
        // The archived Vexor's rail and charge are outside this evaluator slice.
        let rail_magazine = (DUAL_150MM_RAILGUN_I, ANTIMATTER_CHARGE_M);
        let (capacity, volume): (f64, f64) = db.query_row(
            "SELECT capacity.value, volume.value
             FROM dgmtypeattribs capacity
             JOIN dgmtypeattribs volume ON volume.typeID = ?2 AND volume.attributeID = 161
             WHERE capacity.typeID = ?1 AND capacity.attributeID = 38
               AND capacity.value > 0 AND volume.value > 0",
            [rail_magazine.0, rail_magazine.1],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let count = crate::evaluation::pyfa_charge_count(capacity / volume);
        if !(1.0..=f64::from(u32::MAX)).contains(&count) {
            return Err(CatalogError::Refine(
                "Invalid Dual 150mm Railgun I magazine capacity in eve.db.".to_owned(),
            ));
        }
        dna_charges.insert(rail_magazine, count as u32);
    }
    if local_catalog_effects {
        use crate::refine_breacher::{
            HULL_HP, MAX_TARGET_HP, TARGET, TARGET_MUTATED, TARGET_MUTATOR,
        };
        let [target, mutated, mutator] =
            [TARGET, TARGET_MUTATED, TARGET_MUTATOR].map(|id| id as i32);
        for id in [target, mutated, mutator] {
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM invtypes WHERE typeID=?1)",
                [id],
                |row| row.get::<_, bool>(0),
            )? {
                return Err(CatalogError::Refine(format!(
                    "Private breacher target type {id} collides with game data"
                )));
            }
        }
        export
            .items
            .extend([(target, 100), (mutated, 100), (mutator, 100)]);
        export.item_attrs.extend([
            (target, HULL_HP, 1.0),
            (target, 263, 0.0),
            (target, 265, 0.0),
        ]);
        export.mutations.push((mutator, target, mutated));
        export
            .mutation_attrs
            .push((mutator, HULL_HP, 0.0, f64::from(MAX_TARGET_HP)));
    }
    if local_catalog_effects {
        refine_drones::mutation::Rolls::load(db)?.add_dogma(&mut export);
    }
    let scrambler_bounds = local_catalog_effects
        .then(|| crate::refine_scrambler::add_dogma(db, &mut export))
        .transpose()?;
    let export = Arc::new(export);
    let source = make_source(export.clone(), MissileEffects::Pyfa)?;
    Ok(PreparedLocal {
        #[cfg(feature = "mcp-preview")]
        override_sources: fleet.then(|| OverrideSources {
            export,
            last: std::sync::Mutex::new(None),
        }),
        ordinary_drone_hulls,
        source,
        skills: skills.into_iter().collect(),
        #[cfg(feature = "mcp-preview")]
        fleet_skills: fleet_skills.into_iter().collect(),
        #[cfg(feature = "mcp-preview")]
        dna_charges,
        #[cfg(feature = "mcp-preview")]
        saved_missile_volumes: SAVED_LIGHT_MISSILES
            .iter()
            .filter_map(|&id| {
                dna_attrs
                    .get(&(id, 161))
                    .copied()
                    .map(|volume| (id, volume))
            })
            .collect(),
        bare_skills: bare,
        drone_skills: drones,
        fighter_skills: fighter_skills.into_iter().collect(),
        mixed_skills: mixed_skills.into_iter().collect(),
        catalog_modules,
        scrambler_bounds,
    })
}
