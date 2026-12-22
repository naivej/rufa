//! Read-only raw game-data discovery; does not assert fitting support.
use std::{
    borrow::Cow,
    collections::{BTreeMap, BinaryHeap, HashMap, HashSet},
    sync::{Arc, LazyLock},
};

use super::market_jargon::{Dictionary, JargonSource};
use super::market_search::MarketSearch;
use super::market_tree::{
    BrowseMarketGroups, BrowseMarketItems, MarketGroupPage, MarketItemColumns, MarketItemPage,
    MarketMember, MarketTree, market_item_columns,
};
use super::ship_groups::ShipGroups;
use super::{
    Issue,
    catalog_prices::{CatalogPriceComparison, CompareCatalogPrices},
    item_attributes::{AttributeComparison, CatalogAttribute},
    item_effects::CatalogEffect,
    replacements::{MarketReplacements, ReplacementIndex},
    skill_text::{CatalogSkillInfo, InspectCatalogSkills},
};
use crate::{TypeId, catalog::CatalogError};
use rusqlite::Connection;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

pub(super) fn check_comparison_size(family: &[u32], field: &'static str) -> Result<(), Issue> {
    const MAX_COMPARE_ITEMS: usize = 512;
    if family.len() < 2 {
        return Err(Issue::new(
            "no_item_comparison",
            field,
            "Pyfa Item Compare requires at least two variations.",
            false,
        ));
    }
    if family.len() > MAX_COMPARE_ITEMS {
        return Err(Issue::new(
            "resource_limit",
            field,
            format!("Item Compare supports up to {MAX_COMPARE_ITEMS} variations."),
            false,
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct CatalogItem {
    pub type_id: u32,
    pub name: Arc<str>,
    pub group_id: u32,
    pub category_id: u32,
    pub published: bool,
    pub market_group_id: Option<u32>,
    pub meta_group_id: Option<u32>,
    pub variation_parent_type_id: Option<u32>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CatalogItemDetails {
    #[serde(flatten)]
    pub item: CatalogItem,
    /// Raw Pyfa catalog Meta Level. Null means the stored value is absent.
    pub meta_level: Option<u8>,
    /// Item text in the selected game-data language, including EVE markup. Present when requested and Pyfa has a Description page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<Arc<str>>,
    /// Bonuses from Pyfa's Traits page in the selected game-data language, including original markup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub traits: Option<Arc<str>>,
    /// Raw translations from the pinned database.
    pub localized_names: LocalizedNames,
    /// English-locale Pyfa variation family for this type, sorted by type ID.
    pub variation_type_ids: Vec<u32>,
    /// Effective English-locale assignments used by Pyfa's Market service.
    pub pyfa_market: PyfaMarketItem,
    /// Present when replacement_rigs was supplied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacements: Option<MarketReplacements>,
    /// Present when compare_prices was supplied for an attached profile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_comparison: Option<Box<CatalogPriceComparison>>,
    /// Present when skill_info was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_info: Option<CatalogSkillInfo>,
    /// Present when include_item_columns was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_columns: Option<MarketItemColumns>,
    /// Capacity per container as shown in Pyfa cargo labels, when item columns are requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo_container_capacity_m3: Option<f64>,
    /// Raw item damage in EM, thermal, kinetic, explosive order. Present when requested and at least one damage attribute has a value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damage_weights: Option<[f64; 4]>,
    /// Raw catalog attributes by ID, including zero and unpublished values. Present when requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attributes: Option<Vec<CatalogAttribute>>,
    /// Variation differences from Pyfa Item Compare. Present when compare_attributes is true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute_comparison: Option<Box<AttributeComparison>>,
    /// Pinned Pyfa Item Stats Effects sorted by name. An empty array represents an empty page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effects: Option<Vec<&'static CatalogEffect>>,
    /// Whether any effect is marked as assistance. Present with include_effects.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assistive: Option<bool>,
    /// Whether any effect is marked as offensive. Independent of assistive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offensive: Option<bool>,
    /// Slot Pyfa uses to order and fit this implant or booster, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<i64>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct PyfaMarketItem {
    pub published: bool,
    pub published_in_debug: bool,
    /// Pyfa assigns group -1 to Limited Issue Ships.
    pub group_id: i64,
    pub category_id: u32,
    /// Assigned group under Pyfa's displayed market roots, including parent fallback.
    pub market_group_id: Option<u32>,
    pub meta_group_id: Option<u32>,
    /// Null when Pyfa has no distinct variation parent.
    pub variation_parent_type_id: Option<u32>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct LocalizedNames {
    pub fr: Option<Arc<str>>,
    pub ja: Option<Arc<str>>,
    pub ko: Option<Arc<str>>,
    pub ru: Option<Arc<str>>,
    pub zh: Option<Arc<str>>,
}

/// Game-data language for this request only. Defaults to English.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum GameDataLanguage {
    #[default]
    En,
    Fr,
    Ja,
    Ko,
    Ru,
    Zh,
}

impl GameDataLanguage {
    fn item_text_index(self) -> usize {
        self.translation_index().map_or(0, |index| index + 1)
    }

    pub(super) fn translation_index(self) -> Option<usize> {
        match self {
            Self::En => None,
            Self::Fr => Some(0),
            Self::Ja => Some(1),
            Self::Ko => Some(2),
            Self::Ru => Some(3),
            Self::Zh => Some(4),
        }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseCatalog {
    /// Raw lookup needs at least three characters, or two for ja, ko and zh. Market, ship and skill queries use their Pyfa syntax.
    pub text: String,
    #[serde(default)]
    pub view: CatalogView,
    /// Market only. Use this attached profile's saved user_jargon.yaml overrides.
    pub profile: Option<u64>,
    /// Language for matching and returned names in any view. Defaults to English.
    pub game_data_language: Option<GameDataLanguage>,
    pub category_id: Option<u32>,
    pub group_id: Option<u32>,
    /// Filter raw database publication, not Pyfa's market visibility overrides.
    pub published: Option<bool>,
    /// Zero-based result offset, at most 10000.
    #[serde(default)]
    pub offset: usize,
    /// Page size, from 1 to 100; defaults to 50.
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CatalogView {
    #[default]
    Raw,
    Ships,
    Market,
    Skills,
}
fn default_limit() -> usize {
    50
}

#[derive(Serialize, JsonSchema)]
pub struct CatalogPage {
    /// Present only when a Market profile was selected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jargon: Option<JargonSource>,
    pub items: Vec<CatalogItem>,
    pub total: usize,
    pub next_offset: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "Supply exactly one selector using an integer type_id or a string name. Optional fields are game_data_language, include_description, include_traits, include_item_columns, include_damage_weights, include_attributes, compare_attributes, include_effects, replacement_rigs, compare_prices and skill_info."
)]
pub enum InspectCatalogItem {
    Id {
        type_id: u32,
        /// Include the game text used by Pyfa's Description page.
        #[serde(default)]
        include_description: bool,
        /// Include the bonus text used by Pyfa's Traits page.
        #[serde(default)]
        include_traits: bool,
        /// Game data language for Description and Traits. Defaults to English.
        game_data_language: Option<GameDataLanguage>,
        /// Include Market item columns and the capacity per cargo container when applicable.
        #[serde(default)]
        include_item_columns: bool,
        /// Include raw item damage weights in EM, thermal, kinetic, explosive order when present.
        #[serde(default)]
        include_damage_weights: bool,
        /// Include raw catalog values from Item Stats before fitting and overrides.
        #[serde(default)]
        include_attributes: bool,
        /// Compare the varying named attributes of this English variation family.
        #[serde(default)]
        compare_attributes: bool,
        /// Include the selected item's pinned Pyfa Effects page.
        #[serde(default)]
        include_effects: bool,
        /// Supply [] for all eligible shopping alternatives or fitted Synchronizer rig type IDs to restrict them.
        replacement_rigs: Option<Vec<u32>>,
        /// Read the variation family's prices from an attached Pyfa profile.
        compare_prices: Option<CompareCatalogPrices>,
        /// Read the displayed prerequisite tree and one page of direct skill dependents.
        skill_info: Option<InspectCatalogSkills>,
    },
    Name {
        /// Exact English, localized or Pyfa legacy name (case-sensitive), up to 256 UTF-8 bytes.
        name: String,
        /// Include the game text used by Pyfa's Description page.
        #[serde(default)]
        include_description: bool,
        /// Include the bonus text used by Pyfa's Traits page.
        #[serde(default)]
        include_traits: bool,
        /// Game data language for Description and Traits. Defaults to English.
        game_data_language: Option<GameDataLanguage>,
        /// Include Market item columns and the capacity per cargo container when applicable.
        #[serde(default)]
        include_item_columns: bool,
        /// Include raw item damage weights in EM, thermal, kinetic, explosive order when present.
        #[serde(default)]
        include_damage_weights: bool,
        /// Include raw catalog values from Item Stats before fitting and overrides.
        #[serde(default)]
        include_attributes: bool,
        /// Compare the varying named attributes of this English variation family.
        #[serde(default)]
        compare_attributes: bool,
        /// Include the selected item's pinned Pyfa Effects page.
        #[serde(default)]
        include_effects: bool,
        /// Supply [] for all eligible shopping alternatives or fitted Synchronizer rig type IDs to restrict them.
        replacement_rigs: Option<Vec<u32>>,
        /// Read the variation family's prices from an attached Pyfa profile.
        compare_prices: Option<CompareCatalogPrices>,
        /// Read the displayed prerequisite tree and one page of direct skill dependents.
        skill_info: Option<InspectCatalogSkills>,
    },
}

pub(super) struct BrowseIndex {
    items: Vec<CatalogItem>,
    folded_names: Vec<String>,
    meta_levels: Box<[u8]>,
    descriptions: Box<[[Option<Arc<str>>; 6]]>,
    traits: HashMap<u32, [Arc<str>; 6]>,
    ship_indices: Vec<usize>,
    skills_by_name: Box<[usize]>,
    skills_by_group: Box<[usize]>,
    replacements: ReplacementIndex,
    pub(super) ship_groups: ShipGroups,
    market_tree: MarketTree,
    category_names: BTreeMap<u32, String>,
    market_search: MarketSearch,
    market_icon_ids: Box<[u16]>,
    localized_names: Vec<[(u32, u32); 5]>,
    localized_text: Arc<str>,
    variation_edges: Vec<(u32, u32)>,
    variation_groups: HashMap<u32, Vec<u32>>,
    implant_slots: HashMap<u32, i64>,
    booster_slots: HashMap<u32, f64>,
    cargo_container_capacities: HashMap<u32, f64>,
    command_burst_ids: Vec<i64>,
}

/// Pinned Pyfa Market overrides and the inclusive ID ranges under its displayed roots.
#[derive(Deserialize)]
struct MarketOverrides {
    groups: BTreeMap<u32, (i64, u32)>,
    publication: BTreeMap<u32, bool>,
    debug_publication: BTreeMap<u32, bool>,
    market_groups: BTreeMap<u32, u32>,
    meta_and_parent: BTreeMap<u32, (u32, u32)>,
    market_roots: Vec<u32>,
    market_group_validity: BTreeMap<u32, bool>,
    shown_group_ranges: Vec<(u32, u32)>,
}

// The verified catalog's stored levels range from 0 to 17. Keep missing
// distinct from zero without widening the index used by Item Compare.
const MISSING_META_LEVEL: u8 = u8::MAX;

// Filter item groups before looking up each type and attribute through the composite index.
const ADDITION_SLOT_QUERY: &str = "
    SELECT t.typeID, a.attributeID, a.value FROM invtypes t
    JOIN dgmtypeattribs a ON a.typeID = t.typeID AND a.attributeID = 1087
    WHERE t.groupID = 303 AND a.value IS NOT NULL
    UNION ALL
    SELECT t.typeID, a.attributeID, a.value FROM invtypes t
    JOIN dgmtypeattribs a ON a.typeID = t.typeID AND a.attributeID = 331
    WHERE t.groupID IN (
        SELECT groupID FROM invgroups WHERE categoryID = 20 AND groupID != 303
    ) AND a.value IS NOT NULL";

static MARKET: LazyLock<MarketOverrides> = LazyLock::new(|| {
    serde_json::from_str(include_str!("pyfa_market.json"))
        .expect("valid pinned Pyfa Market overrides")
});

type ItemDamageWeights = (u32, [f64; 4]);

// The Market attribute generator records Pyfa's raw values in type ID order.
// Parse on the first opt-in lookup to avoid scanning dogma on startup.
static ITEM_DAMAGE_WEIGHTS: LazyLock<Box<[ItemDamageWeights]>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("pyfa_market_damage_weights.json"))
        .expect("valid pinned Pyfa Market damage weights")
});

pub(super) fn item_damage_weights(type_id: u32) -> Option<[f64; 4]> {
    let weights = &*ITEM_DAMAGE_WEIGHTS;
    weights
        .binary_search_by_key(&type_id, |&(id, _)| id)
        .ok()
        .map(|index| weights[index].1)
}

// English name fragments removed by Market.getVariationsByItems. Each implant
// in the pinned catalog matches at most one distinct fragment.
static IMPLANT_NAME_FRAGMENTS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut fragments: Vec<_> = [
        "Low-Grade ",
        "Low-grade ",
        "Mid-Grade ",
        "Mid-grade ",
        "High-Grade ",
        "High-grade ",
        "Limited ",
        " - Advanced",
        " - Basic",
        " - Elite",
        " - Improved",
        " - Standard",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    for slot in 6..=10 {
        fragments.extend((0..50).map(|bonus| format!("-{slot}{bonus:02}")));
    }
    fragments
});

struct Translation {
    start: u32,
    end: u32,
    id: TypeId,
}

impl Translation {
    fn name<'a>(&self, text: &'a str) -> &'a str {
        &text[self.start as usize..self.end as usize]
    }
}

#[derive(Default)]
pub(super) struct NameIndex {
    english: HashMap<Arc<str>, TypeId>,
    translations: Vec<Translation>,
    text: Arc<str>,
}

impl NameIndex {
    #[cfg(test)]
    pub(super) fn english_only(english: HashMap<Arc<str>, TypeId>) -> Self {
        Self {
            english,
            ..Self::default()
        }
    }

    pub(super) fn resolve(&self, name: &str) -> Result<Option<TypeId>, Vec<TypeId>> {
        if let Some(&id) = self.english.get(name) {
            return Ok(Some(id));
        }
        let start = self
            .translations
            .partition_point(|row| row.name(&self.text) < name);
        let mut ids = self.translations[start..]
            .iter()
            .take_while(|row| row.name(&self.text) == name)
            .map(|row| row.id);
        match (ids.next(), ids.next()) {
            (Some(first), Some(second)) => Err([first, second].into_iter().chain(ids).collect()),
            (id, _) => Ok(id),
        }
    }
}

impl BrowseIndex {
    pub(super) fn load(db: &Connection) -> Result<Self, CatalogError> {
        let mut query = db.prepare("SELECT t.typeID, t.typeName, t.groupID, g.categoryID, COALESCE(t.published, 0), t.marketGroupID, t.metaGroupID, t.variationParentTypeID, t.typeName_fr, t.typeName_ja, t.typeName_ko, t.typeName_ru, t.typeName_zh, t.replacements, t.metaLevel, t.iconID, t.typeDescription, t.typeDescription_fr, t.typeDescription_ja, t.typeDescription_ko, t.typeDescription_ru, t.typeDescription_zh FROM invtypes t JOIN invgroups g USING(groupID) WHERE t.typeName IS NOT NULL ORDER BY t.typeID")?;
        let rows = query.query_map([], |r| {
            Ok((
                CatalogItem {
                    type_id: r.get(0)?,
                    name: r.get::<_, String>(1)?.into(),
                    group_id: r.get(2)?,
                    category_id: r.get(3)?,
                    published: r.get(4)?,
                    market_group_id: r.get(5)?,
                    meta_group_id: r.get(6)?,
                    variation_parent_type_id: r.get(7)?,
                },
                [
                    r.get::<_, Option<String>>(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                ],
                r.get::<_, Option<String>>(13)?,
                r.get::<_, Option<u8>>(14)?,
                r.get::<_, Option<u16>>(15)?,
                [
                    r.get::<_, Option<String>>(16)?,
                    r.get(17)?,
                    r.get(18)?,
                    r.get(19)?,
                    r.get(20)?,
                    r.get(21)?,
                ],
            ))
        })?;
        let mut items = Vec::new();
        let mut meta_levels = Vec::new();
        let mut descriptions = Vec::new();
        let mut icon_ids = Vec::new();
        // Variations often share a description. Intern identical text across all language columns.
        let mut unique_descriptions = HashSet::<Arc<str>>::new();
        let mut ship_indices = Vec::new();
        let mut skills_by_name = Vec::new();
        let mut localized_names = Vec::new();
        let mut localized_text = String::new();
        let mut variation_groups: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut replacement_rows = Vec::new();
        let mut command_burst_ids = Vec::new();
        for row in rows {
            let (item, names, replacements, meta_level, icon_id, text) = row?;
            descriptions.push(text.map(|description| {
                description.filter(|text| !text.is_empty()).map(|text| {
                    if let Some(shared) = unique_descriptions.get(text.as_str()) {
                        return Arc::clone(shared);
                    }
                    let shared = Arc::<str>::from(text);
                    unique_descriptions.insert(Arc::clone(&shared));
                    shared
                })
            }));
            // Pyfa's Command Fits menu uses the raw Command Burst group.
            if item.group_id == 1770 {
                command_burst_ids.push(i64::from(item.type_id));
            }
            if let Some(text) = replacements.filter(|text| !text.is_empty()) {
                replacement_rows.push((item.type_id, text));
            }
            let mut ranges = [(0, u32::MAX); 5];
            for (range, name) in ranges.iter_mut().zip(names) {
                if let Some(name) = name {
                    let start = u32::try_from(localized_text.len()).map_err(|_| {
                        CatalogError::Refine("localized catalog exceeds index capacity".into())
                    })?;
                    localized_text.push_str(&name);
                    let end = u32::try_from(localized_text.len()).map_err(|_| {
                        CatalogError::Refine("localized catalog exceeds index capacity".into())
                    })?;
                    if end == u32::MAX {
                        return Err(CatalogError::Refine(
                            "localized catalog exceeds index capacity".into(),
                        ));
                    }
                    *range = (start, end);
                }
            }
            if matches!(item.category_id, 18 | 20 | 87) {
                variation_groups
                    .entry(item.group_id)
                    .or_default()
                    .push(item.type_id);
            }
            if matches!(item.category_id, 6 | 65) {
                ship_indices.push(items.len());
            }
            if item.category_id == 16 {
                skills_by_name.push(items.len());
            }
            items.push(item);
            icon_ids.push(icon_id.unwrap_or(0));
            if meta_level == Some(MISSING_META_LEVEL) {
                return Err(CatalogError::Refine(
                    "Catalog Meta Level uses the reserved missing value".into(),
                ));
            }
            meta_levels.push(meta_level.unwrap_or(MISSING_META_LEVEL));
            localized_names.push(ranges);
        }
        drop(unique_descriptions);
        // The pinned Character Editor query scans skill groups, then type IDs, before LIMIT 100.
        let mut skills_by_group = skills_by_name.clone();
        skills_by_group
            .sort_unstable_by_key(|&index| (items[index].group_id, items[index].type_id));
        skills_by_name.sort_unstable_by(|&left, &right| items[left].name.cmp(&items[right].name));
        let folded_names = items
            .iter()
            .map(|item: &CatalogItem| item.name.to_lowercase())
            .collect();
        let mut variation_edges: Vec<_> = items
            .iter()
            .filter_map(|item| {
                item.variation_parent_type_id
                    .map(|parent| (parent, item.type_id))
            })
            .collect();
        variation_edges.sort_unstable();
        let mut slot_query = db.prepare(ADDITION_SLOT_QUERY)?;
        let mut implant_slots = HashMap::new();
        let mut booster_slots = HashMap::new();
        let mut slots = slot_query.query([])?;
        while let Some(row) = slots.next()? {
            let type_id: u32 = row.get(0)?;
            let slot: f64 = row.get(2)?;
            if row.get::<_, u32>(1)? == 331 {
                implant_slots.insert(type_id, slot as i64);
            } else {
                booster_slots.insert(type_id, slot);
            }
        }
        // BaseName appends capacity for cargo, secure, audit-log and freight containers.
        let mut container_query = db.prepare(
            "SELECT t.typeID, a.value FROM invtypes t
             JOIN dgmtypeattribs a ON a.typeID = t.typeID AND a.attributeID = 38
             WHERE t.groupID IN (12, 340, 448, 649) AND a.value != 0",
        )?;
        let cargo_container_capacities = container_query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut traits = HashMap::new();
        let mut trait_query = db.prepare(
            "SELECT typeID, traitText, traitText_fr, traitText_ja, traitText_ko, traitText_ru, traitText_zh FROM invtraits",
        )?;
        let mut rows = trait_query.query([])?;
        while let Some(row) = rows.next()? {
            let type_id = row.get(0)?;
            if items
                .binary_search_by_key(&type_id, |item| item.type_id)
                .is_ok()
            {
                let trait_text = |column| row.get::<_, String>(column).map(Arc::from);
                traits.insert(
                    type_id,
                    [
                        trait_text(1)?,
                        trait_text(2)?,
                        trait_text(3)?,
                        trait_text(4)?,
                        trait_text(5)?,
                        trait_text(6)?,
                    ],
                );
            }
        }
        let market_tree = MarketTree::load(
            db,
            &items,
            &MARKET.market_roots,
            &MARKET.market_group_validity,
            &MARKET.market_groups,
        )?;
        let ship_groups = ShipGroups::load(
            db,
            ship_indices
                .iter()
                .map(|&index| &items[index])
                .filter(|item| market_publication(item, false))
                .map(|item| (effective_group(item).0, item)),
        )?;
        Ok(Self {
            market_search: MarketSearch::new(&items),
            items,
            folded_names,
            meta_levels: meta_levels.into_boxed_slice(),
            descriptions: descriptions.into_boxed_slice(),
            traits,
            ship_indices,
            skills_by_name: skills_by_name.into_boxed_slice(),
            skills_by_group: skills_by_group.into_boxed_slice(),
            ship_groups,
            market_tree,
            category_names: db
                .prepare("SELECT categoryID, name FROM invcategories")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?,
            market_icon_ids: icon_ids.into_boxed_slice(),
            replacements: ReplacementIndex::load(db, replacement_rows)?,
            localized_names,
            localized_text: localized_text.into(),
            variation_edges,
            variation_groups,
            implant_slots,
            booster_slots,
            cargo_container_capacities,
            command_burst_ids,
        })
    }

    pub(super) fn command_burst_ids(&self) -> &[i64] {
        &self.command_burst_ids
    }

    pub(super) fn skills_by_name(&self) -> impl Iterator<Item = &CatalogItem> {
        self.skills_by_name.iter().map(|&i| &self.items[i])
    }

    // The reverse index shares the catalog's UTF-8 buffer. A name can occur
    // in several languages for one ID, or identify different IDs across languages.
    pub(super) fn name_index(&self, skills_only: bool) -> NameIndex {
        let mut english = HashMap::new();
        let mut translations = Vec::new();
        for (item, ranges) in self.items.iter().zip(&self.localized_names) {
            if skills_only && item.category_id != 16 {
                continue;
            }
            // Canonical English names follow Pyfa's first-row rule.
            english.entry(item.name.clone()).or_insert(item.type_id);
            for &(start, end) in ranges {
                if end != u32::MAX && start != end {
                    translations.push(Translation {
                        start,
                        end,
                        id: item.type_id,
                    });
                }
            }
        }
        let text = self.localized_text.clone();
        translations
            .sort_unstable_by(|a, b| a.name(&text).cmp(b.name(&text)).then(a.id.cmp(&b.id)));
        translations.dedup_by(|a, b| a.id == b.id && a.name(&text) == b.name(&text));
        NameIndex {
            english,
            translations,
            text,
        }
    }

    pub(super) fn browse(
        &self,
        request: BrowseCatalog,
        jargon: Option<&Dictionary>,
    ) -> Result<CatalogPage, Issue> {
        let language = request.game_data_language.unwrap_or_default();
        if request.view == CatalogView::Market {
            let matches =
                self.market_search
                    .read(&request.text, language, jargon, |cancellation| {
                        self.scan_market(&request.text, language, jargon, cancellation)
                    })?;
            return Ok(self.market_page(&request, &matches, language, jargon));
        }
        if matches!(request.view, CatalogView::Ships | CatalogView::Skills) {
            let needle = request.text.to_ascii_lowercase();
            let tokens: Vec<_> = needle.split(' ').filter(|s| !s.is_empty()).collect();
            let matches = |&&index: &&usize| {
                let name = match language.translation_index() {
                    None => Cow::Borrowed(self.folded_names[index].as_str()),
                    Some(language) => {
                        let Some(name) = self.translated_name(index, language) else {
                            return false;
                        };
                        if tokens.is_empty() || !name.bytes().any(|byte| byte.is_ascii_uppercase())
                        {
                            Cow::Borrowed(name)
                        } else {
                            Cow::Owned(name.to_ascii_lowercase())
                        }
                    }
                };
                tokens
                    .iter()
                    .all(|token| catalog_token_matches(&name, token))
            };
            if request.view == CatalogView::Skills {
                let mut visible: Vec<_> = self
                    .skills_by_group
                    .iter()
                    .filter(matches)
                    .take(100)
                    .copied()
                    .filter(|&i| self.items[i].published && request.matches_filters(&self.items[i]))
                    .collect();
                visible.sort_unstable_by_key(|&i| self.localized_name(i, language));
                return Ok(self.localized_page(
                    &request,
                    visible.into_iter().map(|i| &self.items[i]),
                    language,
                ));
            }
            // Pyfa limits candidates before applying effective publication overrides.
            let visible = self
                .ship_indices
                .iter()
                .filter(matches)
                .take(100)
                .map(|&index| &self.items[index])
                .filter(|item| market_publication(item, false) && request.matches_filters(item));
            return Ok(self.localized_page(&request, visible, language));
        }
        let needle = request.text.to_lowercase();
        let caseless = needle.to_uppercase() == needle;
        let matches = self.items.iter().enumerate().filter_map(|(i, item)| {
            let found = || match language.translation_index() {
                None => self.folded_names[i].contains(&needle),
                Some(lang) => self.translated_name(i, lang).is_some_and(|name| {
                    name.contains(&needle) || (!caseless && name.to_lowercase().contains(&needle))
                }),
            };
            (request.matches_filters(item) && found()).then_some(item)
        });
        Ok(self.localized_page(&request, matches, language))
    }

    pub(super) async fn browse_market_async(
        &self,
        request: &BrowseCatalog,
        jargon: Option<&Dictionary>,
        cancellation: &CancellationToken,
        scan: impl FnOnce(&str, GameDataLanguage, &CancellationToken) -> Result<Arc<[usize]>, Issue>
        + Send
        + 'static,
    ) -> Result<CatalogPage, Issue> {
        let language = request.game_data_language.unwrap_or_default();
        let indices = self
            .market_search
            .read_async(&request.text, language, jargon, cancellation, scan)
            .await?;
        Ok(self.market_page(request, &indices, language, jargon))
    }

    pub(super) fn scan_market(
        &self,
        text: &str,
        language: GameDataLanguage,
        jargon: Option<&Dictionary>,
        cancellation: &CancellationToken,
    ) -> Result<Arc<[usize]>, Issue> {
        let translated = language.translation_index();
        self.market_search.scan(
            text,
            jargon,
            |index| match translated {
                Some(language) => self.translated_name(index, language),
                None => Some(self.items[index].name.as_ref()),
            },
            cancellation,
        )
    }

    fn market_page(
        &self,
        request: &BrowseCatalog,
        matched: &[usize],
        language: GameDataLanguage,
        jargon: Option<&Dictionary>,
    ) -> CatalogPage {
        let visible = matched
            .iter()
            .map(|&index| &self.items[index])
            .filter(|item| market_publication(item, false) && request.matches_filters(item));
        let mut page = self.localized_page(request, visible, language);
        page.jargon = request.profile.map(|profile| JargonSource {
            profile,
            file_sha256: jargon.map(|values| values.digest.clone()),
        });
        page
    }

    fn localized_page<'a>(
        &self,
        request: &BrowseCatalog,
        visible: impl Iterator<Item = &'a CatalogItem>,
        language: GameDataLanguage,
    ) -> CatalogPage {
        let mut page = request.page(visible);
        if language != GameDataLanguage::En {
            for item in &mut page.items {
                if let Some(name) = self.translated_type_name(item.type_id, language) {
                    item.name = Arc::from(name);
                }
            }
        }
        page
    }

    fn translated_name(&self, index: usize, language: usize) -> Option<&str> {
        let (start, end) = self.localized_names[index][language];
        (end != u32::MAX).then(|| &self.localized_text[start as usize..end as usize])
    }

    pub(super) fn translated_type_name(
        &self,
        type_id: u32,
        language: GameDataLanguage,
    ) -> Option<&str> {
        let language = language.translation_index()?;
        let index = self
            .items
            .binary_search_by_key(&type_id, |item| item.type_id)
            .ok()?;
        self.translated_name(index, language)
    }
}

impl BrowseCatalog {
    pub(super) fn validate(&self) -> Result<(), Issue> {
        if self.profile.is_some() && self.view != CatalogView::Market {
            return Err(Issue::new(
                "invalid_profile",
                "profile",
                "Use profile only with view=market to apply saved jargon.",
                false,
            ));
        }
        if self.view == CatalogView::Skills && self.text.is_empty() {
            return Err(Issue::new(
                "invalid_text",
                "text",
                "Enter a skill search term or * for the first 100 candidates. Clearing the editor search returns to grouped browsing.",
                false,
            ));
        }
        let minimum = match self.game_data_language.unwrap_or_default() {
            GameDataLanguage::Ja | GameDataLanguage::Ko | GameDataLanguage::Zh => 2,
            _ => 3,
        };
        if self.text.len() > 256
            || (self.view == CatalogView::Raw && self.text.chars().count() < minimum)
        {
            return Err(Issue::new(
                "invalid_text",
                "text",
                format!(
                    "Supply at most 256 UTF-8 bytes. Raw catalog search requires at least {minimum} characters."
                ),
                false,
            ));
        }
        if !(1..=100).contains(&self.limit) {
            return Err(Issue::new(
                "invalid_page",
                "limit",
                "Limit must be 1 to 100.",
                false,
            ));
        }
        if self.offset > 10000 {
            return Err(Issue::new(
                "invalid_page",
                "offset",
                "Offset must be at most 10000.",
                false,
            ));
        }
        Ok(())
    }

    fn matches_filters(&self, item: &CatalogItem) -> bool {
        self.category_id.is_none_or(|id| id == item.category_id)
            && self.group_id.is_none_or(|id| id == item.group_id)
            && self.published.is_none_or(|value| value == item.published)
    }

    fn page<'a>(&self, candidates: impl Iterator<Item = &'a CatalogItem>) -> CatalogPage {
        let mut total = 0;
        let mut items = Vec::new();
        for item in candidates {
            if total >= self.offset && items.len() < self.limit {
                items.push(item.clone());
            }
            total += 1;
        }
        let next = self.offset.saturating_add(items.len());
        CatalogPage {
            jargon: None,
            items,
            total,
            next_offset: (next < total && next <= 10000).then_some(next),
        }
    }
}

// Market.itemSort uses the English category and variation parent names.
// Only the active list's first nine items have MainFrame.ItemSelect bindings.
#[derive(Eq, PartialEq, Ord, PartialOrd)]
struct MarketShortcut<'a> {
    category: &'a str,
    market_group: Option<u32>,
    parent: &'a str,
    meta_button: u8,
    meta_level: u8,
    name: &'a str,
    type_id: TypeId,
}

impl BrowseIndex {
    fn shortcut_key(&self, index: usize, meta_group_id: u32) -> MarketShortcut<'_> {
        let item = &self.items[index];
        let market = self.market_item(item);
        let parent = market
            .variation_parent_type_id
            .and_then(|id| self.item(id))
            .unwrap_or(item);
        MarketShortcut {
            category: &self.category_names[&market.category_id],
            market_group: market.market_group_id,
            parent: &parent.name,
            meta_button: match meta_group_id {
                3 | 4 | 52 => 1, // Faction
                6 => 2,          // Complex
                5 => 3,          // Officer
                _ => 0,          // Normal
            },
            meta_level: self.meta_level(index).unwrap_or(0),
            name: &item.name,
            type_id: item.type_id,
        }
    }

    pub(super) fn browse_market_groups(
        &self,
        request: BrowseMarketGroups,
    ) -> Result<MarketGroupPage, Issue> {
        self.market_tree.browse(request)
    }

    pub(super) fn browse_market_items(
        &self,
        request: &BrowseMarketItems,
        market_group_id: u32,
    ) -> Result<MarketItemPage, Issue> {
        let group = self.market_tree.group(market_group_id)?;
        let ids = if request.empty_filter() {
            &[]
        } else if request.include_variations {
            group
                .expanded_members
                .get_or_init(|| self.market_members(&group.direct_members))
                .as_slice()
        } else {
            &group.direct_members
        };
        Ok(self.market_item_page(request, ids, Some(&group.direct_members)))
    }

    pub(super) fn market_item_page(
        &self,
        request: &BrowseMarketItems,
        ids: &[TypeId],
        direct_members: Option<&[TypeId]>,
    ) -> MarketItemPage {
        let start = request
            .after_type_id
            .map_or(0, |after| ids.partition_point(|&id| id <= after));
        let mut items = Vec::new();
        let mut next_after_type_id = None;
        // A normal page still seeks directly to the cursor. An opt-in request
        // collects the shortcut keys during the same pass as the requested page.
        let mut shortcuts = request.include_shortcuts.then(BinaryHeap::new);
        let first = if request.include_shortcuts { 0 } else { start };
        for (position, &type_id) in ids.iter().enumerate().skip(first) {
            let index = self
                .index_of(type_id)
                .expect("market members use verified catalog IDs");
            let item = &self.items[index];
            let meta_group_id = effective_meta_group(item).unwrap_or(0);
            if (request.fit_charges.is_some() && !item.published)
                || !market_publication(item, request.debug)
                || request
                    .meta_group_ids
                    .as_ref()
                    .is_some_and(|groups| !groups.contains(&meta_group_id))
            {
                continue;
            }
            if let Some(keys) = &mut shortcuts {
                keys.push(self.shortcut_key(index, meta_group_id));
                if keys.len() > 9 {
                    keys.pop();
                }
                if position < start || next_after_type_id.is_some() {
                    continue;
                }
            }
            if items.len() == request.limit {
                next_after_type_id = items.last().map(|member: &MarketMember| member.type_id);
                if shortcuts.is_none() {
                    break;
                }
                continue;
            }
            let mut member = self.market_member(
                index,
                meta_group_id,
                request.include_item_columns,
                request.game_data_language,
            );
            member.direct_member =
                direct_members.map(|members| members.binary_search(&type_id).is_ok());
            items.push(member);
        }
        MarketItemPage {
            items,
            next_after_type_id,
            fit_charges: request.fit_charges,
            shortcuts: shortcuts.map(|keys| {
                keys.into_sorted_vec()
                    .into_iter()
                    .map(|key| key.type_id)
                    .collect()
            }),
            attribute_overrides: None,
        }
    }

    pub(super) fn display_name(&self, item: &CatalogItem, language: GameDataLanguage) -> Arc<str> {
        self.translated_type_name(item.type_id, language)
            .map(Arc::from)
            .unwrap_or_else(|| item.name.clone())
    }

    fn market_member(
        &self,
        index: usize,
        meta_group_id: u32,
        columns: bool,
        language: GameDataLanguage,
    ) -> MarketMember {
        let item = &self.items[index];
        MarketMember {
            type_id: item.type_id,
            name: self.display_name(item, language),
            meta_group_id,
            direct_member: None,
            item_columns: columns
                .then(|| market_item_columns(item.type_id, self.market_icon_ids[index])),
            overrides: None,
        }
    }

    // The editor resolves stored items directly, without Market publication or variation filters.
    pub(super) fn override_item(
        &self,
        id: TypeId,
        columns: bool,
        language: GameDataLanguage,
    ) -> Option<MarketMember> {
        let index = self.index_of(id)?;
        let meta = effective_meta_group(&self.items[index]).unwrap_or(0);
        Some(self.market_member(index, meta, columns, language))
    }

    pub(super) fn inspect(
        &self,
        type_id: u32,
        rig_ids: Option<&[u32]>,
        include_description: bool,
        include_traits: bool,
        game_data_language: GameDataLanguage,
        include_item_columns: bool,
    ) -> Result<CatalogItemDetails, Issue> {
        let fitted_sets = rig_ids
            .map(|ids| self.replacements.fitted_sets(ids))
            .transpose()?;
        self.items
            .binary_search_by_key(&type_id, |item| item.type_id)
            .map(|index| {
                let item = &self.items[index];
                let mut names =
                    (0..5).map(|language| self.translated_name(index, language).map(Arc::from));
                let localized_names = LocalizedNames {
                    fr: names.next().flatten(),
                    ja: names.next().flatten(),
                    ko: names.next().flatten(),
                    ru: names.next().flatten(),
                    zh: names.next().flatten(),
                };
                let language = game_data_language.item_text_index();
                CatalogItemDetails {
                    item: item.clone(),
                    meta_level: self.meta_level(index),
                    description: if include_description {
                        self.descriptions[index][language].clone()
                    } else {
                        None
                    },
                    traits: if include_traits {
                        self.traits
                            .get(&type_id)
                            .map(|text| Arc::clone(&text[language]))
                    } else {
                        None
                    },
                    localized_names,
                    variation_type_ids: self.variation_family(item),
                    pyfa_market: self.market_item(item),
                    slot: self
                        .implant_slots
                        .get(&type_id)
                        .copied()
                        .or_else(|| self.booster_slots.get(&type_id).map(|&slot| slot as i64)),
                    price_comparison: None,
                    skill_info: None,
                    item_columns: include_item_columns
                        .then(|| market_item_columns(type_id, self.market_icon_ids[index])),
                    cargo_container_capacity_m3: if include_item_columns {
                        self.cargo_container_capacities.get(&type_id).copied()
                    } else {
                        None
                    },
                    damage_weights: None,
                    attributes: None,
                    attribute_comparison: None,
                    effects: None,
                    assistive: None,
                    offensive: None,
                    replacements: fitted_sets.map(|sets| {
                        let mut result = MarketReplacements {
                            type_ids: Vec::new(),
                            debug_type_ids: Vec::new(),
                        };
                        for alternative in self.replacement_items(type_id, sets) {
                            if market_publication(alternative, false) {
                                result.type_ids.push(alternative.type_id);
                            }
                            if market_publication(alternative, true) {
                                result.debug_type_ids.push(alternative.type_id);
                            }
                        }
                        result
                    }),
                }
            })
            .map_err(|_| {
                Issue::new(
                    "unknown_type",
                    "type_id",
                    format!("Type {type_id} is absent from the pinned catalog."),
                    false,
                )
            })
    }

    pub(super) fn synchronizer_module_count(
        &self,
        rig_id: u32,
        fitted: &HashMap<u32, u64>,
    ) -> Result<u64, Issue> {
        let set = self.replacements.fitted_sets(&[rig_id])?;
        Ok(fitted
            .iter()
            .filter(|(id, _)| self.replacements.membership(**id, set) != 0)
            .map(|(_, quantity)| quantity)
            .sum())
    }

    pub(super) fn purchase_alternatives(
        &self,
        id: u32,
        rig_ids: &[u32],
    ) -> Result<Vec<u32>, Issue> {
        let sets = self.replacements.fitted_sets(rig_ids)?;
        Ok(self
            .replacement_items(id, sets)
            .filter(|item| market_publication(item, false))
            .map(|item| item.type_id)
            .collect())
    }

    fn replacement_items(&self, source: u32, sets: u16) -> impl Iterator<Item = &CatalogItem> {
        self.replacements
            .candidates(source, sets)
            .filter_map(|id| self.item(id))
    }

    pub(super) fn item(&self, id: u32) -> Option<&CatalogItem> {
        self.index_of(id).map(|i| &self.items[i])
    }

    pub(super) fn implant_slot(&self, id: u32) -> Option<i64> {
        self.implant_slots.get(&id).copied()
    }

    fn index_of(&self, id: u32) -> Option<usize> {
        self.items
            .binary_search_by_key(&id, |item| item.type_id)
            .ok()
    }

    pub(super) fn item_compare_identity(&self, id: u32) -> (&CatalogItem, u8) {
        let index = self.index_of(id).expect("verified variation family member");
        (&self.items[index], self.meta_level(index).unwrap_or(0))
    }

    fn meta_level(&self, index: usize) -> Option<u8> {
        let level = self.meta_levels[index];
        (level != MISSING_META_LEVEL).then_some(level)
    }

    pub(super) fn saved_fit_type_name(&self, id: u32, language: GameDataLanguage) -> Option<&str> {
        self.index_of(id)
            .map(|index| self.localized_name(index, language))
    }

    fn localized_name(&self, index: usize, language: GameDataLanguage) -> &str {
        language
            .translation_index()
            .and_then(|language| self.translated_name(index, language))
            .unwrap_or(self.items[index].name.as_ref())
    }

    pub(super) fn saved_search_ship(
        &self,
        id: u32,
        language: GameDataLanguage,
    ) -> Option<(&str, Arc<str>, bool)> {
        let index = self.index_of(id)?;
        let item = &self.items[index];
        if !matches!(item.category_id, 6 | 65) {
            return None;
        }
        let group = self.ship_groups.raw_name(item.group_id)?;
        let name = self.localized_name(index, language);
        Some((name, group, market_publication(item, false)))
    }

    fn variation_candidates(&self, parents: &[&CatalogItem]) -> Vec<u32> {
        let mut candidates = Vec::new();
        for parent in parents {
            let first = self
                .variation_edges
                .partition_point(|&(id, _)| id < parent.type_id);
            let last = self
                .variation_edges
                .partition_point(|&(id, _)| id <= parent.type_id);
            candidates.extend(
                self.variation_edges[first..last]
                    .iter()
                    .map(|&(_, child)| child),
            );
        }
        // EOS only uses the group fallback when the entire direct-edge query is empty.
        if candidates.is_empty() {
            let groups: std::collections::BTreeSet<_> = parents
                .iter()
                .filter_map(|item| {
                    matches!(item.category_id, 18 | 20 | 87).then_some(item.group_id)
                })
                .collect();
            for group in groups {
                if let Some(ids) = self.variation_groups.get(&group) {
                    candidates.extend(ids);
                }
            }
        }
        candidates
    }

    fn add_forced_variations(&self, ids: &mut Vec<u32>, parents: &[&CatalogItem]) {
        ids.extend(
            MARKET
                .meta_and_parent
                .iter()
                .filter_map(|(&child, &(_, forced_parent))| {
                    parents
                        .iter()
                        .any(|parent| parent.type_id == forced_parent)
                        .then_some(child)
                }),
        );
    }

    fn market_members(&self, direct: &[u32]) -> Vec<u32> {
        if direct.is_empty() {
            return Vec::new();
        }
        let parents: Vec<_> = direct
            .iter()
            .filter_map(|&id| self.item(id))
            .filter(|item| {
                effective_parent(item)
                    .and_then(|id| self.item(id))
                    .is_none()
            })
            .collect();
        let mut variants = self.variation_candidates(&parents);
        // The pinned Pyfa batch uses one implant stem. Different hash seeds
        // produce the same final visible membership under the stock roots.
        if let Some(stem) = parents.iter().filter_map(|item| implant_stem(item)).max() {
            self.trim_implant_variations(&mut variants, &stem);
        }
        if let Some(first) = parents
            .first()
            .filter(|_| parents.iter().all(|item| item.group_id == 303))
        {
            // The pinned booster groups each have one explicit slot. Cerebral
            // Accelerators also has forced slot-four rows; its observed batch
            // expansion uses the explicit slot-ten members.
            let explicit = parents
                .iter()
                .find(|item| item.market_group_id.is_some_and(|id| id != 0))
                .unwrap_or(first);
            self.trim_booster_variations(&mut variants, explicit.type_id, explicit.market_group_id);
        }
        self.add_forced_variations(&mut variants, &parents);
        variants.retain(|id| {
            self.item(*id)
                .is_some_and(|item| explicit_shown_market_group(item).is_none())
        });
        variants.extend_from_slice(direct);
        variants.sort_unstable();
        variants.dedup();
        variants
    }

    fn trim_booster_variations(
        &self,
        ids: &mut Vec<u32>,
        slot_type: u32,
        allowed_group: Option<u32>,
    ) {
        let slot = self.booster_slots.get(&slot_type);
        ids.retain(|id| {
            self.booster_slots.get(id) == slot
                && self.item(*id).is_some_and(|item| {
                    item.market_group_id.is_none() || item.market_group_id == allowed_group
                })
        });
    }

    fn trim_implant_variations(&self, ids: &mut Vec<u32>, stem: &str) {
        let matches: Vec<_> = ids
            .iter()
            .copied()
            .filter(|&id| self.item(id).is_some_and(|item| item.name.contains(stem)))
            .collect();
        if !matches.is_empty() {
            *ids = matches;
        }
    }

    fn variation_family(&self, item: &CatalogItem) -> Vec<u32> {
        let parent = effective_parent(item)
            .and_then(|id| self.item(id))
            .unwrap_or(item);
        let mut family = self.variation_candidates(&[parent]);
        if item.group_id == 303 {
            self.trim_booster_variations(&mut family, item.type_id, item.market_group_id);
        } else if let Some(stem) = implant_stem(item) {
            self.trim_implant_variations(&mut family, &stem);
        }
        // Pyfa keeps the parent and forced variations independently of the filters.
        family.push(parent.type_id);
        self.add_forced_variations(&mut family, &[parent]);
        family.sort_unstable();
        family.dedup();
        family
    }

    fn market_item(&self, item: &CatalogItem) -> PyfaMarketItem {
        let (group_id, category_id) = effective_group(item);
        let variation_parent_type_id = effective_parent(item);
        let market_group_id = explicit_market_group(item)
            .or_else(|| self.item(variation_parent_type_id?)?.market_group_id)
            .filter(|id| market_group_is_shown(*id));
        PyfaMarketItem {
            published: market_publication(item, false),
            published_in_debug: market_publication(item, true),
            group_id,
            category_id,
            market_group_id,
            meta_group_id: effective_meta_group(item),
            variation_parent_type_id,
        }
    }
}

fn implant_stem(item: &CatalogItem) -> Option<String> {
    if item.category_id == 20 && item.group_id != 303 {
        let fragment = IMPLANT_NAME_FRAGMENTS
            .iter()
            .find(|fragment| item.name.contains(fragment.as_str()))?;
        Some(item.name.replace(fragment.as_str(), ""))
    } else {
        None
    }
}

fn explicit_market_group(item: &CatalogItem) -> Option<u32> {
    MARKET
        .market_groups
        .get(&item.type_id)
        .copied()
        .or(item.market_group_id)
}

fn explicit_shown_market_group(item: &CatalogItem) -> Option<u32> {
    explicit_market_group(item).filter(|&id| market_group_is_shown(id))
}

fn market_group_is_shown(id: u32) -> bool {
    let index = MARKET
        .shown_group_ranges
        .partition_point(|&(_, last)| last < id);
    MARKET
        .shown_group_ranges
        .get(index)
        .is_some_and(|&(first, _)| first <= id)
}

fn effective_meta_group(item: &CatalogItem) -> Option<u32> {
    MARKET
        .meta_and_parent
        .get(&item.type_id)
        .map(|pair| pair.0)
        .or(item.meta_group_id)
}

fn effective_group(item: &CatalogItem) -> (i64, u32) {
    MARKET
        .groups
        .get(&item.type_id)
        .copied()
        .unwrap_or((i64::from(item.group_id), item.category_id))
}

fn market_publication(item: &CatalogItem, debug: bool) -> bool {
    if debug && let Some(&visible) = MARKET.debug_publication.get(&item.type_id) {
        return visible;
    }
    MARKET
        .publication
        .get(&item.type_id)
        .copied()
        .unwrap_or(item.published)
}

// Pyfa escapes SQL wildcards, translates '*' and surrounds each token with '%'.
// SQLite stops reading a LIKE pattern at NUL, which can leave a literal suffix anchored.
fn catalog_token_matches(mut name: &str, token: &str) -> bool {
    let (pattern, anchored) = token
        .split_once('\0')
        .map_or((token, false), |(prefix, _)| (prefix, true));
    let mut pieces = pattern.split('*');
    if anchored && let Some(suffix) = pieces.next_back() {
        let Some(prefix) = name.strip_suffix(suffix) else {
            return false;
        };
        name = prefix;
    }
    pieces.filter(|part| !part.is_empty()).all(|part| {
        if let Some((_, rest)) = name.split_once(part) {
            name = rest;
            true
        } else {
            false
        }
    })
}

fn effective_parent(item: &CatalogItem) -> Option<u32> {
    MARKET
        .meta_and_parent
        .get(&item.type_id)
        .map(|pair| pair.1)
        .or(item.variation_parent_type_id)
}

#[cfg(test)]
mod tests {
    use std::{env, path::PathBuf};

    use super::*;

    // Guards the startup query with the same bundled SQLite and verified bytes as the server.
    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn addition_slots_use_indexed_attribute_lookups_with_identical_rows() {
        let path =
            PathBuf::from(env::var_os("RUFA_EVE_DB").expect("Set RUFA_EVE_DB to pinned eve.db"));
        let db = crate::catalog::open_verified(&path).unwrap();
        let mut explain = db
            .prepare(&format!("EXPLAIN QUERY PLAN {ADDITION_SLOT_QUERY}"))
            .unwrap();
        let steps: Vec<String> = explain
            .query_map([], |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            steps.iter().all(|step| !step.starts_with("SCAN a")),
            "slot query scanned dgmtypeattribs: {steps:?}"
        );
        assert_eq!(
            steps
                .iter()
                .filter(|step| {
                    step.starts_with("SEARCH a ") && step.contains("typeID=? AND attributeID=?")
                })
                .count(),
            2,
            "{steps:?}"
        );

        let read = |query| {
            let mut statement = db.prepare(query).unwrap();
            let mut rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, u32>(0)?,
                        row.get::<_, u32>(1)?,
                        row.get::<_, f64>(2)?.to_bits(),
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            rows.sort_unstable();
            rows
        };
        let reference = read(
            "SELECT t.typeID, a.attributeID, a.value FROM invtypes t
            JOIN invgroups g ON g.groupID = t.groupID
            JOIN dgmtypeattribs a ON a.typeID = t.typeID
            WHERE a.value IS NOT NULL AND (
                (t.groupID = 303 AND a.attributeID = 1087) OR
                (g.categoryID = 20 AND t.groupID != 303 AND a.attributeID = 331)
            )",
        );
        assert_eq!(read(ADDITION_SLOT_QUERY), reference);
    }
}
