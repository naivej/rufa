//! Translates the pinned Pyfa parity fixtures for the product's Refine dependency.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use refine_core::{
    AddMode, AttrId, Coordinates, Count, EveAttrId, Fit as RefineFit, FitId, ItemCommon, ItemId,
    ItemTypeId, ModRack, ModuleState as RefineState, Mutation, PValue, ProjRange, SecZone,
    SecZoneCorruption, SkillLevel, SolOwned, Spool, Src, UnitInterval, Value,
    ed::{self, err::EveDataHandlerError},
    stats::{StatCritOptions, StatDmgEntry, StatResource, StatSlot},
    val::{ValOptions, ValResult},
};
use rufa::{
    Damage, Evaluation, EvaluationEngine, EvaluationError, Fit, Module, ModuleState,
    ResolvedModule, Resource, Scenario, Slot, SpoolKind, SystemSecurity, TypeId,
};
use serde::Deserialize;
use serde_json::Value as Json;

#[derive(Debug, Deserialize)]
pub(crate) struct Export {
    items: Vec<(i32, i32)>,
    groups: Vec<(i32, i32)>,
    attrs: Vec<AttributeRow>,
    item_attrs: Vec<(i32, i32, f64)>,
    effects: Vec<EffectRow>,
    item_effects: Vec<(i32, i32, bool)>,
    mutations: Vec<(i32, i32, i32)>,
    mutation_attrs: Vec<(i32, i32, f64, f64)>,
    pub(crate) cases: Vec<Case>,
}

// The exporter writes positional rows in this field order.
#[derive(Debug, Deserialize)]
struct AttributeRow {
    id: i32,
    name: String,
    default: Option<f64>,
    high_is_good: Option<bool>,
    min: Option<i32>,
    max: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct EffectRow {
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

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Case {
    pub(crate) id: String,
    pub(crate) fit: Fit,
    pub(crate) scenario: Scenario,
    pub(crate) expected: Json,
}

#[derive(Debug)]
struct Handler(Arc<Export>);

#[derive(Debug)]
struct PyfaMissileHandler(Handler);

#[derive(Clone, Copy, Debug)]
pub(crate) enum MissileEffects {
    Pyfa,
    Refine,
}

pub(crate) fn item_id(id: TypeId) -> ItemTypeId {
    ItemTypeId::from_i32(i32::try_from(id).expect("IDs in the catalog slice fit in i32"))
}
pub(crate) fn aid(id: i32) -> AttrId {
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
            (5237, 602, 0, vec![scope(588, 117, 3321)]),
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
                (kestrel, 602, 0, vec![scope(588, attribute, 3321)]),
            ]
        });
        for (effect, item, source, mut mods) in translated.into_iter().chain(non_kinetic_damage) {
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

pub(crate) struct FixtureAdapter {
    pub(crate) source: Src,
    categories: HashMap<TypeId, i32>,
    slot_effects: HashMap<TypeId, i32>,
    active_by_default: HashSet<TypeId>,
    skills: Vec<TypeId>,
}

pub(crate) struct PreparedFit {
    pub(crate) sol: SolOwned,
    pub(crate) fit_id: FitId,
    pub(crate) ship: ItemId,
    pub(crate) skills: HashSet<ItemId>,
    pub(crate) modules: Vec<(ItemId, ResolvedModule)>,
    pub(crate) projections: Vec<(ItemId, ResolvedModule, ProjRange)>,
}

fn fixture_error(field: &str, detail: impl ToString) -> EvaluationError {
    EvaluationError {
        code: "refine_parity_fixture",
        field: field.into(),
        detail: detail.to_string(),
    }
}

fn spool_option(spool: rufa::Spool) -> Result<Spool, EvaluationError> {
    if spool.force {
        return Err(fixture_error(
            "spool.force",
            "this fixture requires unforced spool settings",
        ));
    }
    let amount = spool.amount;
    match spool.kind {
        SpoolKind::Cycles
            if (0.0..=f64::from(u32::MAX)).contains(&amount) && amount.fract() == 0.0 =>
        {
            Ok(Spool::Cycles(Count::from_u32(amount as u32)))
        }
        SpoolKind::SpoolScale => UnitInterval::from_f64_checked(amount)
            .map(Spool::SpoolScale)
            .map_err(|error| fixture_error("spool.amount", error)),
        _ => Err(fixture_error(
            "spool",
            "expected a cycle count or spool scale",
        )),
    }
}

impl FixtureAdapter {
    pub(crate) fn new(export: &Arc<Export>, missile_effects: MissileEffects) -> Self {
        let groups: HashMap<_, _> = export.groups.iter().copied().collect();
        let categories: HashMap<_, _> = export
            .items
            .iter()
            .map(|&(id, group)| (u32::try_from(id).unwrap(), groups[&group]))
            .collect();
        let slot_effects = export
            .item_effects
            .iter()
            .filter(|&&(_, effect, _)| matches!(effect, 11 | 12 | 13 | 2663))
            .map(|&(id, effect, _)| (u32::try_from(id).unwrap(), effect))
            .collect();
        let active_by_default = export
            .item_effects
            .iter()
            .filter(|&&(_, _, default)| default)
            .map(|&(id, _, _)| u32::try_from(id).unwrap())
            .collect();
        let skills = export
            .items
            .iter()
            .map(|&(id, _)| u32::try_from(id).unwrap())
            .filter(|id| categories[id] == 16)
            .collect();
        let handler = Handler(export.clone());
        let handler = match missile_effects {
            MissileEffects::Pyfa => ed::EveDataHandler::from(PyfaMissileHandler(handler)),
            MissileEffects::Refine => ed::EveDataHandler::from(handler),
        };
        let source = Src::new(&handler, None).expect("adapt the Pyfa parity catalog");
        Self {
            source,
            categories,
            slot_effects,
            active_by_default,
            skills,
        }
    }

    fn add_module(
        &self,
        fit: &mut RefineFit<'_>,
        module: &Module,
    ) -> Result<(ItemId, ResolvedModule), EvaluationError> {
        let Some(slot) = self.slot_effects.get(&module.type_id) else {
            return Err(fixture_error(
                "type_id",
                format!("type {} has no slot in the parity catalog", module.type_id),
            ));
        };
        let ty = item_id(module.type_id);
        let rack = match slot {
            11 => ModRack::Low,
            12 => ModRack::High,
            13 => ModRack::Mid,
            2663 => {
                if module.charge_type_id.is_some()
                    || module.spool.is_some()
                    || module.mutation.is_some()
                    || matches!(
                        module.state,
                        Some(ModuleState::Active | ModuleState::Overheated)
                    )
                {
                    return Err(fixture_error(
                        "modules",
                        "expected a rig without a charge, spool, mutation or active state",
                    ));
                }
                let mut rig = fit.add_rig(ty);
                if module.state == Some(ModuleState::Offline) {
                    rig.set_state(false);
                }
                let state = if rig.get_state() {
                    ModuleState::Online
                } else {
                    ModuleState::Offline
                };
                return Ok((
                    rig.get_item_id(),
                    ResolvedModule {
                        type_id: u32::try_from(rig.get_type_id().into_i32()).unwrap(),
                        charge_type_id: None,
                        slot: Slot::Rig,
                        state,
                    },
                ));
            }
            _ => unreachable!(),
        };
        let state = match module.state {
            Some(ModuleState::Offline) => RefineState::Offline,
            Some(ModuleState::Online) => RefineState::Online,
            Some(ModuleState::Active) => RefineState::Active,
            Some(ModuleState::Overheated) => RefineState::Overload,
            None if self.active_by_default.contains(&module.type_id) => RefineState::Active,
            None => RefineState::Online,
        };
        let base_ty = module
            .mutation
            .as_ref()
            .map_or(module.type_id, |m| m.base_type_id);
        if !self.slot_effects.contains_key(&base_ty) {
            return Err(fixture_error(
                "mutation.base_type_id",
                "the base type is outside the parity catalog",
            ));
        }
        let mut output = fit
            .add_module(rack, AddMode::Append, item_id(base_ty), state)
            .map_err(|error| fixture_error("modules", error))?;
        if let Some(m) = &module.mutation {
            if !self.categories.contains_key(&m.mutaplasmid_type_id) {
                return Err(fixture_error(
                    "mutation.mutaplasmid_type_id",
                    "the mutaplasmid is outside the parity catalog",
                ));
            }
            let Mutation::Effective(mut mutation) =
                output
                    .mutate(item_id(m.mutaplasmid_type_id))
                    .map_err(|error| fixture_error("mutation", error))?
            else {
                return Err(fixture_error(
                    "mutation",
                    "Refine did not load the mutation",
                ));
            };
            for (&id, &value) in &m.attribute_values {
                let id = i32::try_from(id)
                    .map_err(|error| fixture_error("mutation.attribute_values", error))?;
                let value = Value::from_f64_checked(value)
                    .map_err(|error| fixture_error("mutation.attribute_values", error))?;
                mutation
                    .get_full_mattr(aid(id))
                    .map_err(|error| fixture_error("mutation.attribute_values", error))?
                    .set_value(Some(value))
                    .map_err(|error| fixture_error("mutation.attribute_values", error))?;
            }
        }
        if let Some(spool) = module.spool {
            output.set_spool_override(Some(spool_option(spool)?));
        }
        let charge_type_id = if let Some(id) = module.charge_type_id {
            if self.categories.get(&id) != Some(&8) {
                return Err(fixture_error(
                    "charge_type_id",
                    "the charge is outside the parity catalog",
                ));
            }
            let loaded = output
                .set_charge_type_id(item_id(id))
                .get_type_id()
                .into_i32();
            Some(u32::try_from(loaded).unwrap())
        } else {
            None
        };
        let slot = match output.get_rack() {
            ModRack::Low => Slot::Low,
            ModRack::Mid => Slot::Med,
            ModRack::High => Slot::High,
        };
        let state = match output.get_state() {
            RefineState::Offline => ModuleState::Offline,
            RefineState::Online => ModuleState::Online,
            RefineState::Active => ModuleState::Active,
            RefineState::Overload => ModuleState::Overheated,
            RefineState::Disabled => {
                return Err(fixture_error("modules.state", "Refine disabled the module"));
            }
        };
        Ok((
            output.get_item_id(),
            ResolvedModule {
                type_id: u32::try_from(output.get_type_id().into_i32()).unwrap(),
                charge_type_id,
                slot,
                state,
            },
        ))
    }

    pub(crate) fn prepare(
        &self,
        fit_input: &Fit,
        scenario: &Scenario,
    ) -> Result<PreparedFit, EvaluationError> {
        if scenario.factor_reload || scenario.system_security != SystemSecurity::Hisec {
            return Err(fixture_error(
                "scenario",
                "expected high security and paper damage without reloads",
            ));
        }
        if self.categories.get(&fit_input.ship_type_id) != Some(&6) {
            return Err(fixture_error(
                "ship_type_id",
                "the ship is outside the parity catalog",
            ));
        }
        if scenario
            .pilot
            .skill_levels
            .keys()
            .any(|id| !self.skills.contains(id))
        {
            return Err(fixture_error(
                "pilot.skill_levels",
                "a skill override is outside the parity catalog",
            ));
        }
        let mut sol = SolOwned::new(&self.source);
        sol.set_sec_zone(SecZone::HiSec(SecZoneCorruption::None));
        sol.set_default_spool(spool_option(scenario.spool)?);
        let mut fit = sol.add_fit();
        let ship = fit
            .set_ship(
                item_id(fit_input.ship_type_id),
                Some(coordinates(0.0)),
                None,
            )
            .get_item_id();
        let mut skills = HashSet::new();
        for &skill in &self.skills {
            let level = scenario
                .pilot
                .skill_levels
                .get(&skill)
                .copied()
                .unwrap_or(scenario.pilot.default_skill_level);
            let level = SkillLevel::from_i32_checked(i32::from(level))
                .map_err(|error| fixture_error("pilot", error))?;
            let item = fit
                .add_skill(item_id(skill), level)
                .map_err(|error| fixture_error("pilot", error))?;
            skills.insert(item.get_item_id());
        }
        let fit_id = fit.get_fit_id();
        let modules = fit_input
            .modules
            .iter()
            .map(|module| {
                if module.range_m.is_some() {
                    return Err(fixture_error(
                        "modules.range_m",
                        "range is for a projected module",
                    ));
                }
                self.add_module(&mut fit, module)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut projections = Vec::new();
        for module in &scenario.projected_modules {
            let range_m = module
                .range_m
                .filter(|value| value.is_finite() && *value >= 0.0)
                .ok_or_else(|| {
                    fixture_error(
                        "projected_modules.range_m",
                        "a finite non-negative range is required",
                    )
                })?;
            let mut origin = sol.add_fit();
            origin.set_ship(item_id(602), Some(coordinates(range_m)), None);
            let (id, resolved) = self.add_module(&mut origin, module)?;
            let mut projector = sol
                .get_module(&id)
                .map_err(|error| fixture_error("projected_modules", error))?;
            let mut projection = projector
                .add_proj(&ship)
                .map_err(|error| fixture_error("projected_modules", error))?;
            projection.set_range(PValue::from_f64_checked(range_m).unwrap());
            projections.push((id, resolved, projection.get_range()));
        }
        Ok(PreparedFit {
            sol,
            fit_id,
            ship,
            skills,
            modules,
            projections,
        })
    }
}

impl PreparedFit {
    pub(crate) fn evaluate(&mut self) -> Result<Evaluation, EvaluationError> {
        let Self {
            sol,
            fit_id,
            skills,
            modules,
            ..
        } = self;
        let mut fit = sol.get_fit(fit_id).unwrap();
        let validation = fit.validate_verbose(&ValOptions::new(true));
        let mut missing_skills = BTreeMap::<TypeId, [u8; 2]>::new();
        if let ValResult::Failed(failed) = validation.skill_reqs {
            for item in failed.items {
                if skills.contains(&item.item_id) {
                    continue;
                }
                for skill in item.missing_skills {
                    let levels = missing_skills
                        .entry(u32::try_from(skill.skill_type_id.into_i32()).unwrap())
                        .or_default();
                    levels[0] = skill.current_lvl.map_or(0, |level| level.into_u8());
                    levels[1] = levels[1].max(skill.required_lvl.into_u8());
                }
            }
        }
        let fitting_issues = [
            ("cpu_tf", validation.cpu),
            ("powergrid_mw", validation.powergrid),
        ]
        .into_iter()
        .filter(|(_, result)| result.is_failed())
        .map(|(name, _)| name.to_owned())
        .collect();
        let mut stats = fit.stats();
        let resource = |stat: StatResource| {
            stat.output
                .map(|value| [stat.used.into_f64(), value.into_f64()])
        };
        let slot = |stat: StatSlot| {
            stat.total
                .map(|value| [f64::from(stat.used.into_u32()), f64::from(value.into_u32())])
        };
        let resources = [
            (Resource::CpuTf, resource(stats.get_stat_cpu())),
            (Resource::PowergridMw, resource(stats.get_stat_powergrid())),
            (Resource::HighSlots, slot(stats.get_stat_high_slots())),
            (Resource::MedSlots, slot(stats.get_stat_mid_slots())),
            (Resource::LowSlots, slot(stats.get_stat_low_slots())),
            (Resource::RigSlots, slot(stats.get_stat_rig_slots())),
            (
                Resource::TurretHardpoints,
                slot(stats.get_stat_turret_slots()),
            ),
            (
                Resource::LauncherHardpoints,
                slot(stats.get_stat_launcher_slots()),
            ),
        ]
        .into_iter()
        .map(|(kind, pair)| {
            pair.map(|pair| (kind, pair)).ok_or_else(|| {
                fixture_error("resources", format!("Refine did not supply {kind:?}"))
            })
        })
        .collect::<Result<_, _>>()?;
        let damage = stats.get_stat_dmg(
            Default::default(),
            Default::default(),
            StatCritOptions::Exclude,
        );
        Ok(Evaluation {
            resources,
            modules: modules.iter().map(|(_, module)| module.clone()).collect(),
            missing_skills,
            fitting_issues,
            paper_dps: damage_entry(damage.dps)?,
            paper_volley_hp: damage_entry(damage.volley)?,
        })
    }
}

impl EvaluationEngine for FixtureAdapter {
    fn evaluate(&self, fit: &Fit, scenario: &Scenario) -> Result<Evaluation, EvaluationError> {
        self.prepare(fit, scenario)?.evaluate()
    }
}

pub(crate) fn coordinates(x: f64) -> Coordinates {
    Coordinates::new(
        Value::from_f64_checked(x).unwrap(),
        Value::default(),
        Value::default(),
    )
}

fn damage_entry(damage: StatDmgEntry) -> Result<Damage, EvaluationError> {
    if damage.breacher.absolute_max.into_f64() != 0.0
        || damage.breacher.relative_max.into_f64() != 0.0
    {
        return Err(fixture_error(
            "paper_damage.pure",
            "expected paper damage without breacher output",
        ));
    }
    let [em, thermal, kinetic, explosive] =
        [damage.em, damage.thermal, damage.kinetic, damage.explosive].map(|v| v.into_f64());
    Ok(Damage {
        em,
        thermal,
        kinetic,
        explosive,
        pure: 0.0,
        total: em + thermal + kinetic + explosive,
    })
}
