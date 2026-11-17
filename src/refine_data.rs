//! Pinned Pyfa data translation shared with the parity fixtures.
use crate::catalog::CatalogError;
use crate::{ModuleState, Slot, TypeId};
use refine_core::{
    AttrId, EveAttrId, ItemTypeId, ModRack, Src,
    ed::{self, err::EveDataHandlerError},
};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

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
                stackable: !matches!(
                    attr.name.as_str(),
                    "speed"
                        | "maxVelocity"
                        | "emDamage"
                        | "kineticDamage"
                        | "thermalDamage"
                        | "explosiveDamage"
                ),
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
                    6426 => vec![modifier("ItemModifier", "targetID", 20, 37, 6, None)],
                    5934 => vec![modifier("ItemModifier", "targetID", 105, 104, 2, None)],
                    2865 => vec![modifier("ItemModifier", "shipID", 1076, 37, 6, None)],
                    3001 => vec![modifier("ItemModifier", "itemID", 1205, 51, 6, None)],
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
            (397, 3426, 424, vec![bonus(424, 48)]),
            (490, 3413, 313, vec![bonus(313, 11)]),
            (394, 3449, 315, vec![bonus(315, 37)]),
            (1176, 3452, 318, vec![group(318, 20, 46)]),
            (485, 3417, 314, vec![bonus(314, 55)]),
            (2432, 3418, 1079, vec![bonus(1079, 482)]),
            (230, 3450, 66, vec![scope(66, 73, 3450)]),
            (506, 3451, 317, vec![scope(317, 6, 3450)]),
            (1500, 21059, 851, vec![scope(851, 6, 3416)]),
            (273, 3425, 323, vec![scope(323, 30, 3425)]),
            (
                1638,
                11207,
                323,
                vec![scope(323, 30, 3300), scope(323, 30, 3319)],
            ),
            (
                677,
                3318,
                310,
                vec![scope(310, 50, 3319), scope(310, 50, 3300)],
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
                vec![117, 114, 116, 118]
                    .into_iter()
                    .map(|a| {
                        modifier(
                            "LocationRequiredSkillModifier",
                            "shipID",
                            213,
                            a,
                            4,
                            Some(3319),
                        )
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
        for (effect, item, source, mut mods) in translated
            .into_iter()
            .chain(non_kinetic_damage)
            .chain(rocket_damage)
        {
            if source != 0 {
                mods.insert(0, modifier("ItemModifier", "itemID", 280, source, 0, None));
            }
            let category = if [51, 763, 889].contains(&effect) {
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
        for (item, effect) in [(21071, 1763), (3450, 506)] {
            data.item_effects.data.push(ed::EItemEffect {
                item_id: db_item_id(item),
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
const DEFAULT_EFFECTS: &[i32] = &[4, 9, 34, 101, 5230, 5934, 6426, 6730, 6731, 6995];
pub(crate) const KESTREL: TypeId = 602;

pub(crate) struct ModuleSupport {
    pub id: TypeId,
    pub rack: ModRack,
    pub has_active_state: bool,
    pub charges: &'static [TypeId],
}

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

impl ModuleSupport {
    pub(crate) fn slot(&self) -> Slot {
        slot_for_rack(self.rack)
    }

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

pub(crate) fn prepare(db: &Connection) -> Result<(Src, Vec<TypeId>), CatalogError> {
    let mut skills: BTreeSet<_> = EFFECT_SKILLS.iter().copied().collect();
    let mut ids = skills.clone();
    ids.insert(KESTREL);
    for module in MODULES {
        ids.insert(module.id);
        ids.extend(module.charges);
    }
    let mut req = db.prepare(
        "SELECT CAST(value AS INTEGER) FROM dgmtypeattribs
         WHERE typeID = ?1 AND attributeID IN (182,183,184,1285,1289,1290)",
    )?;
    let mut pending: Vec<_> = ids.iter().copied().collect();
    while let Some(id) = pending.pop() {
        for skill in req.query_map([id], |row| row.get::<_, TypeId>(0))? {
            let skill = skill?;
            skills.insert(skill);
            if ids.insert(skill) {
                pending.push(skill);
            }
        }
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
    };
    let mut item = db.prepare("SELECT typeID,groupID FROM invtypes WHERE typeID=?1")?;
    let mut attrs = db.prepare(
        "SELECT typeID,attributeID,value FROM dgmtypeattribs WHERE typeID=?1 ORDER BY attributeID",
    )?;
    let mut effects =
        db.prepare("SELECT effectID FROM dgmtypeeffects WHERE typeID=?1 ORDER BY effectID")?;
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
            if EFFECTS.iter().any(|row| row.id == effect) {
                export
                    .item_effects
                    .push((item_row.0, effect, DEFAULT_EFFECTS.contains(&effect)));
            }
        }
    }
    export.groups = db.prepare("SELECT groupID,categoryID FROM invgroups WHERE categoryID IS NOT NULL ORDER BY groupID")?.query_map([], |r| Ok((r.get(0)?,r.get(1)?)))?.collect::<Result<_,_>>()?;
    export.attrs = db.prepare("SELECT attributeID,attributeName,defaultValue,highIsGood,minAttributeID,maxAttributeID FROM dgmattribs ORDER BY attributeID")?.query_map([], |r| Ok(AttributeRow { id:r.get(0)?, name:r.get(1)?, default:r.get(2)?, high_is_good:r.get(3)?, min:r.get(4)?, max:r.get(5)? }))?.collect::<Result<_,_>>()?;
    let mut query = db.prepare(
        "SELECT isAssistance,isOffensive,resistanceID FROM dgmeffects WHERE effectID=?1",
    )?;
    for timing in EFFECTS {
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
    Ok((source, skills.into_iter().collect()))
}
