//! Pinned Pyfa catalog metadata for differential replay.
use std::collections::{BTreeMap, HashMap, HashSet};

use refine_core::ed;
use serde::Deserialize;

use super::{attr_id, db_item_id, effect_id, modifier};

#[derive(Debug, Deserialize)]
pub(super) struct CatalogDogma {
    effects: BTreeMap<i32, RawEffect>,
    #[serde(rename = "default_effects")]
    defaults: HashMap<i32, i32>,
    pub(super) modules: HashMap<u32, CatalogModule>,
    stackable: HashMap<i32, bool>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub(crate) struct CatalogModule {
    pub(crate) rack: u16,
    pub(crate) active: bool,
}

#[derive(Debug, Deserialize)]
struct RawEffect {
    #[serde(rename = "effectCategory")]
    category: i32,
    #[serde(rename = "isAssistance")]
    assists: u8,
    #[serde(rename = "isOffensive")]
    offensive: u8,
    #[serde(rename = "dischargeAttributeID")]
    discharge: Option<i32>,
    #[serde(rename = "durationAttributeID")]
    duration: Option<i32>,
    #[serde(rename = "rangeAttributeID")]
    range: Option<i32>,
    #[serde(rename = "falloffAttributeID")]
    falloff: Option<i32>,
    #[serde(rename = "trackingSpeedAttributeID")]
    tracking: Option<i32>,
    #[serde(rename = "resistanceAttributeID")]
    resist: Option<i32>,
    #[serde(rename = "fittingUsageChanceAttributeID")]
    chance: Option<i32>,
    #[serde(rename = "modifierInfo", default)]
    modifiers: Vec<RawModifier>,
}

#[derive(Debug, Deserialize)]
struct RawModifier {
    func: String,
    #[serde(flatten)]
    args: BTreeMap<String, serde_json::Value>,
}

impl CatalogDogma {
    pub(super) fn open() -> Self {
        #[cfg(feature = "mcp-preview")]
        {
            crate::catalog::packed_table(include_bytes!(concat!(
                env!("OUT_DIR"),
                "/catalog_dogma.lz4"
            )))
        }
        #[cfg(not(feature = "mcp-preview"))]
        {
            serde_json::from_str(include_str!("../catalog_dogma.json"))
                .expect("valid pinned catalog metadata")
        }
    }

    pub(super) fn open_target_damage() -> Self {
        let mut graph: Self = serde_json::from_str(include_str!("../catalog_ishtar_dogma.json"))
            .expect("valid pinned Ishtar graph metadata");
        let stormbringer: Self =
            serde_json::from_str(include_str!("../catalog_stormbringer_dogma.json"))
                .expect("valid pinned Stormbringer graph metadata");
        graph.effects.extend(stormbringer.effects);
        graph.defaults.extend(stormbringer.defaults);
        graph.modules.extend(stormbringer.modules);
        graph
    }

    pub(super) fn open_vedmak_damage() -> Self {
        serde_json::from_str(include_str!("../catalog_vedmak_dogma.json"))
            .expect("valid pinned Vedmak graph metadata")
    }

    pub(super) fn open_local() -> Self {
        let mut local: Self = serde_json::from_str(include_str!("../catalog_tengu_dogma.json"))
            .expect("valid pinned Tengu catalog metadata");
        let procurer: Self = serde_json::from_str(include_str!("../catalog_procurer_dogma.json"))
            .expect("valid pinned Procurer catalog metadata");
        local.effects.extend(procurer.effects);
        local.defaults.extend(procurer.defaults);
        local.modules.extend(procurer.modules);
        let golem: Self = serde_json::from_str(include_str!("../catalog_golem_dogma.json"))
            .expect("valid pinned Golem catalog metadata");
        local.effects.extend(golem.effects);
        local.defaults.extend(golem.defaults);
        let pacifier: Self = serde_json::from_str(include_str!("../catalog_pacifier_dogma.json"))
            .expect("valid pinned Pacifier tank metadata");
        local.effects.extend(pacifier.effects);
        let confessor: Self = serde_json::from_str(include_str!("../catalog_confessor_dogma.json"))
            .expect("valid pinned Confessor stance metadata");
        local.effects.extend(confessor.effects);
        let tholos: Self = serde_json::from_str(include_str!("../catalog_tholos_dogma.json"))
            .expect("valid pinned Tholos catalog metadata");
        local.effects.extend(tholos.effects);
        local.defaults.extend(tholos.defaults);
        local.modules.extend(tholos.modules);
        local
    }

    #[cfg(feature = "mcp-preview")]
    pub(super) fn include_activation(&mut self) {
        let activation: Self =
            serde_json::from_str(include_str!("../catalog_activation_dogma.json"))
                .expect("valid pinned Bifrost and Orca catalog metadata");
        self.effects.extend(activation.effects);
        self.defaults.extend(activation.defaults);
        self.modules.extend(activation.modules);
    }

    #[cfg(feature = "mcp-preview")]
    pub(super) fn include_structure_targeting(&mut self) {
        let mut structure: Self =
            serde_json::from_str(include_str!("../catalog_structure_targeting_dogma.json"))
                .expect("valid pinned Astrahus targeting metadata");
        // Pyfa treats these shipID modifiers as structure effects. Refine
        // distinguishes the domains, so use its structure location.
        for effect_id in [6409, 6565, 7021] {
            for modifier in &mut structure.effects.get_mut(&effect_id).unwrap().modifiers {
                if let Some(domain) = modifier.args.get_mut("domain")
                    && domain.as_str() == Some("shipID")
                {
                    *domain = serde_json::Value::String("structureID".into());
                }
            }
        }
        self.effects.extend(structure.effects);
        self.defaults.extend(structure.defaults);
    }

    #[cfg(feature = "mcp-preview")]
    pub(super) fn include_structure_service(&mut self) {
        let service: Self =
            serde_json::from_str(include_str!("../catalog_structure_service_dogma.json"))
                .expect("valid pinned Standup Manufacturing Plant I metadata");
        self.effects.extend(service.effects);
        self.defaults.extend(service.defaults);
    }

    pub(super) fn include_bay_survival(&mut self) {
        let bay: Self = serde_json::from_str(include_str!("../catalog_bay_survival_dogma.json"))
            .expect("valid pinned bay survivability metadata");
        self.effects.extend(bay.effects);
    }

    pub(super) fn include_blue_pill(&mut self) {
        let booster: Self = serde_json::from_str(include_str!("../catalog_blue_pill_dogma.json"))
            .expect("valid pinned booster catalog metadata");
        self.effects.extend(booster.effects);
        self.defaults.extend(booster.defaults);
        self.modules.extend(booster.modules);
        self.stackable.extend(booster.stackable);
    }

    pub(super) fn include_c5_pulsar(&mut self) {
        let pulsar: Self = serde_json::from_str(include_str!("../catalog_c5_pulsar_dogma.json"))
            .expect("valid pinned Class 5 Pulsar metadata");
        self.effects.extend(pulsar.effects);
    }

    #[cfg(feature = "mcp-preview")]
    pub(super) fn include_incoming_ecm(&mut self) {
        let ecm: Self = serde_json::from_str(include_str!("../catalog_incoming_ecm_dogma.json"))
            .expect("valid pinned drone, Scarab and gravimetric skill metadata");
        self.effects.extend(ecm.effects);
        self.defaults.extend(ecm.defaults);
    }

    pub(super) fn stackable(&self, id: i32) -> Option<bool> {
        self.stackable.get(&id).copied()
    }

    pub(super) fn augment(&self, data: &mut ed::EData, item_effects: &[(i32, i32)]) {
        let mut present: HashSet<i32> = data
            .effects
            .data
            .iter()
            .map(|row| row.id.into_i32())
            .collect();
        let mut ingested = HashSet::new();
        for (&id, raw) in &self.effects {
            if matches!(
                id,
                529 | 726 | 727 | 728 | 918 | 1668 | 1669 | 1670 | 1671 | 8279
            ) {
                continue;
            }
            if !present.insert(id) {
                continue;
            }
            ingested.insert(id);
            data.effects.data.push(ed::EEffect {
                id: effect_id(id),
                category_id: ed::EEffectCatId::from_i32(raw.category),
                is_assistance: raw.assists != 0,
                is_offensive: raw.offensive != 0,
                discharge_attr_id: raw.discharge.map(attr_id),
                duration_attr_id: raw.duration.map(attr_id),
                range_attr_id: raw.range.map(attr_id),
                falloff_attr_id: raw.falloff.map(attr_id),
                tracking_attr_id: raw.tracking.map(attr_id),
                usage_chance_attr_id: raw.chance.map(attr_id),
                resist_attr_id: raw.resist.map(attr_id),
                mods: raw.modifiers.iter().map(RawModifier::to_effect).collect(),
            });
        }

        let mut assigned: HashSet<_> = data
            .item_effects
            .data
            .iter()
            .map(|row| (row.item_id.into_i32(), row.effect_id.into_i32()))
            .collect();
        let with_default: HashSet<_> = data
            .item_effects
            .data
            .iter()
            .filter(|row| row.is_default)
            .map(|row| row.item_id.into_i32())
            .collect();
        for &(item, effect) in item_effects {
            if item == 3318 && matches!(effect, 211 | 581) {
                // The curated 677 override includes both scopes and skill scaling.
                continue;
            }
            if item == 3315 && effect == 588 {
                // The curated 7097 override also covers the projectile group.
                continue;
            }
            let missile_damage = match effect {
                660 => Some((114, 0)),
                661 => Some((116, 1)),
                662 => Some((118, 2)),
                668 => Some((117, 3)),
                _ => None,
            };
            if let Some((attribute, index)) = missile_damage {
                if !matches!(item, 3320 | 3321) {
                    add_scoped_effect(
                        data,
                        item,
                        6_000_000 + item * 4 + index,
                        0,
                        vec![modifier(
                            "LocationRequiredSkillModifier",
                            "shipID",
                            292,
                            attribute,
                            8,
                            Some(item),
                        )],
                    );
                }
                continue;
            }
            let unscaled = match (effect, item) {
                (490, id) if id != 3413 => Some((313, 11)),
                (397, id) if id != 3426 => Some((424, 48)),
                _ => None,
            };
            if let Some((source, target)) = unscaled {
                add_scoped_effect(
                    data,
                    item,
                    7_000_000 + effect * 100_000 + item,
                    0,
                    vec![modifier("ItemModifier", "shipID", source, target, 8, None)],
                );
                continue;
            }
            let turret_attack =
                effect == 10 && u32::try_from(item).is_ok_and(|id| self.modules.contains_key(&id));
            let common_module_effect = matches!(effect, 56 | 763 | 889)
                && u32::try_from(item).is_ok_and(|id| self.modules.contains_key(&id));
            let shared_hull_effect = matches!(
                effect,
                2187 | 2188 | 5131 | 5234 | 5237 | 5240 | 5243 | 5266 | 5647 | 7085
            );
            if (!turret_attack
                && !common_module_effect
                && !shared_hull_effect
                && !ingested.contains(&effect))
                || !assigned.insert((item, effect))
            {
                continue;
            }
            data.item_effects.data.push(ed::EItemEffect {
                item_id: db_item_id(item),
                effect_id: effect_id(effect),
                is_default: !with_default.contains(&item)
                    && self.defaults.get(&item) == Some(&effect),
            });
        }
    }
}

fn add_scoped_effect(
    data: &mut ed::EData,
    item: i32,
    effect: i32,
    category: i32,
    mods: Vec<ed::EEffectMod>,
) {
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

impl RawModifier {
    fn to_effect(&self) -> ed::EEffectMod {
        let args = self
            .args
            .iter()
            .map(|(name, value)| {
                let value = match value {
                    serde_json::Value::Null => ed::EPrimitive::Null,
                    serde_json::Value::Bool(value) => ed::EPrimitive::Bool(*value),
                    serde_json::Value::Number(value) => value
                        .as_i64()
                        .and_then(|num| i32::try_from(num).ok())
                        .map_or_else(
                            || ed::EPrimitive::Float(value.as_f64().unwrap()),
                            ed::EPrimitive::Int,
                        ),
                    serde_json::Value::String(value) => ed::EPrimitive::String(value.clone()),
                    _ => panic!("Unexpected modifier field {name}"),
                };
                ed::EEffectModArg {
                    name: name.clone(),
                    value,
                }
            })
            .collect();
        ed::EEffectMod {
            func: self.func.clone(),
            args,
        }
    }
}
