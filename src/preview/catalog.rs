//! Read-only raw game-data discovery; does not assert fitting support.
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, LazyLock},
};

use super::ship_groups::ShipGroups;
use super::{
    Issue,
    replacements::{MarketReplacements, ReplacementIndex},
};
use crate::catalog::CatalogError;
use rusqlite::Connection;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
    /// Raw translations from the pinned database.
    pub localized_names: LocalizedNames,
    /// English-locale Pyfa variation family for this type, sorted by type ID.
    pub variation_type_ids: Vec<u32>,
    /// Effective English-locale assignments used by Pyfa's Market service.
    pub pyfa_market: PyfaMarketItem,
    /// Present when replacement_rigs was supplied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacements: Option<MarketReplacements>,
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

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseCatalog {
    /// English name query. Raw lookup needs at least three characters. Ship search accepts * wildcards.
    pub text: String,
    #[serde(default)]
    pub view: CatalogView,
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

#[derive(Clone, Copy, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CatalogView {
    #[default]
    Raw,
    Ships,
}
fn default_limit() -> usize {
    50
}

#[derive(Serialize, JsonSchema)]
pub struct CatalogPage {
    pub items: Vec<CatalogItem>,
    pub total: usize,
    pub next_offset: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "Supply exactly one selector using an integer type_id or a string name. Optionally supply replacement_rigs."
)]
pub enum InspectCatalogItem {
    Id {
        type_id: u32,
        /// Supply [] for all eligible shopping alternatives or fitted Synchronizer rig type IDs to restrict them.
        replacement_rigs: Option<Vec<u32>>,
    },
    Name {
        /// Exact case-sensitive English name or Pyfa legacy name, up to 256 UTF-8 bytes.
        name: String,
        /// Supply [] for all eligible shopping alternatives or fitted Synchronizer rig type IDs to restrict them.
        replacement_rigs: Option<Vec<u32>>,
    },
}

pub(super) struct BrowseIndex {
    items: Vec<CatalogItem>,
    folded_names: Vec<String>,
    ship_indices: Vec<usize>,
    replacements: ReplacementIndex,
    pub(super) ship_groups: ShipGroups,
    localized_names: Vec<[(u32, u32); 5]>,
    localized_text: String,
    variation_edges: Vec<(u32, u32)>,
    variation_groups: HashMap<u32, Vec<u32>>,
    booster_slots: HashMap<u32, f64>,
}

/// Pinned Pyfa Market overrides and the inclusive ID ranges under its displayed roots.
#[derive(Deserialize)]
struct MarketOverrides {
    groups: BTreeMap<u32, (i64, u32)>,
    publication: BTreeMap<u32, bool>,
    debug_publication: BTreeMap<u32, bool>,
    market_groups: BTreeMap<u32, u32>,
    meta_and_parent: BTreeMap<u32, (u32, u32)>,
    shown_group_ranges: Vec<(u32, u32)>,
}

static MARKET: LazyLock<MarketOverrides> = LazyLock::new(|| {
    serde_json::from_str(include_str!("pyfa_market.json"))
        .expect("valid pinned Pyfa Market overrides")
});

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

impl BrowseIndex {
    pub(super) fn load(db: &Connection) -> Result<Self, CatalogError> {
        let mut query = db.prepare("SELECT t.typeID, t.typeName, t.groupID, g.categoryID, COALESCE(t.published, 0), t.marketGroupID, t.metaGroupID, t.variationParentTypeID, t.typeName_fr, t.typeName_ja, t.typeName_ko, t.typeName_ru, t.typeName_zh, t.replacements FROM invtypes t JOIN invgroups g USING(groupID) WHERE t.typeName IS NOT NULL ORDER BY t.typeID")?;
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
            ))
        })?;
        let mut items = Vec::new();
        let mut ship_indices = Vec::new();
        let mut localized_names = Vec::new();
        let mut localized_text = String::new();
        let mut variation_groups: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut replacement_rows = Vec::new();
        for row in rows {
            let (item, names, replacements) = row?;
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
            items.push(item);
            localized_names.push(ranges);
        }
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
        let mut slot_query = db.prepare(
            "SELECT t.typeID, a.value FROM invtypes t
            JOIN dgmtypeattribs a ON a.typeID = t.typeID AND a.attributeID = 1087
            WHERE t.groupID = 303 AND a.value IS NOT NULL",
        )?;
        let booster_slots = slot_query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let ship_groups = ShipGroups::load(
            db,
            ship_indices
                .iter()
                .map(|&index| &items[index])
                .filter(|item| market_publication(item, false))
                .map(|item| (effective_group(item).0, item)),
        )?;
        Ok(Self {
            items,
            folded_names,
            ship_indices,
            ship_groups,
            replacements: ReplacementIndex::load(db, replacement_rows)?,
            localized_names,
            localized_text,
            variation_edges,
            variation_groups,
            booster_slots,
        })
    }
    pub(super) fn names(&self) -> impl Iterator<Item = (Arc<str>, u32)> + '_ {
        self.items
            .iter()
            .map(|item| (item.name.clone(), item.type_id))
    }
    pub(super) fn browse(&self, request: BrowseCatalog) -> Result<CatalogPage, Issue> {
        if request.text.len() > 256
            || (request.view == CatalogView::Raw && request.text.chars().count() < 3)
        {
            return Err(Issue::new(
                "invalid_text",
                "text",
                "Supply at most 256 UTF-8 bytes. Raw catalog search requires at least three characters.",
                false,
            ));
        }
        if !(1..=100).contains(&request.limit) {
            return Err(Issue::new(
                "invalid_page",
                "limit",
                "Limit must be 1 to 100.",
                false,
            ));
        }
        if request.offset > 10000 {
            return Err(Issue::new(
                "invalid_page",
                "offset",
                "Offset must be at most 10000.",
                false,
            ));
        }
        if request.view != CatalogView::Raw {
            // The pinned SQLite plan scans the Ship and Structure candidates in type ID order.
            // Pyfa limits this set before applying its effective publication overrides.
            let needle = request.text.to_ascii_lowercase();
            let tokens: Vec<_> = needle.split(' ').filter(|s| !s.is_empty()).collect();
            let visible = self
                .ship_indices
                .iter()
                .filter(|&&index| {
                    tokens
                        .iter()
                        .all(|token| ship_token_matches(&self.folded_names[index], token))
                })
                .take(100)
                .map(|&index| &self.items[index])
                .filter(|item| market_publication(item, false) && request.matches_filters(item));
            return Ok(request.page(visible));
        }
        let needle = request.text.to_lowercase();
        let matches = self
            .items
            .iter()
            .zip(&self.folded_names)
            .filter_map(|(item, name)| {
                (request.matches_filters(item) && name.contains(&needle)).then_some(item)
            });
        Ok(request.page(matches))
    }
}

impl BrowseCatalog {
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
            items,
            total,
            next_offset: (next < total && next <= 10000).then_some(next),
        }
    }
}

impl BrowseIndex {
    pub(super) fn inspect(
        &self,
        type_id: u32,
        rig_ids: Option<&[u32]>,
    ) -> Result<CatalogItemDetails, Issue> {
        let fitted_sets = rig_ids
            .map(|ids| self.replacements.fitted_sets(ids))
            .transpose()?;
        self.items
            .binary_search_by_key(&type_id, |item| item.type_id)
            .map(|index| {
                let item = &self.items[index];
                let mut names = self.localized_names[index].iter().map(|&(start, end)| {
                    (end != u32::MAX)
                        .then(|| Arc::from(&self.localized_text[start as usize..end as usize]))
                });
                let localized_names = LocalizedNames {
                    fr: names.next().flatten(),
                    ja: names.next().flatten(),
                    ko: names.next().flatten(),
                    ru: names.next().flatten(),
                    zh: names.next().flatten(),
                };
                CatalogItemDetails {
                    item: item.clone(),
                    localized_names,
                    variation_type_ids: self.variation_family(item),
                    pyfa_market: self.market_item(item),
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
        self.items
            .binary_search_by_key(&id, |item| item.type_id)
            .ok()
            .map(|i| &self.items[i])
    }

    pub(super) fn saved_search_ship(&self, id: u32) -> Option<(Arc<str>, Arc<str>, bool)> {
        let item = self
            .item(id)
            .filter(|item| matches!(item.category_id, 6 | 65))?;
        let group = self.ship_groups.raw_name(item.group_id)?;
        Some((item.name.clone(), group, market_publication(item, false)))
    }

    fn variation_family(&self, item: &CatalogItem) -> Vec<u32> {
        let parent = effective_parent(item)
            .and_then(|id| self.item(id))
            .unwrap_or(item);
        let first = self
            .variation_edges
            .partition_point(|&(id, _)| id < parent.type_id);
        let last = self
            .variation_edges
            .partition_point(|&(id, _)| id <= parent.type_id);
        // EOS falls back to the parent's group only when it found no database children.
        let mut family: Vec<u32> = if first == last {
            self.variation_groups
                .get(&parent.group_id)
                .cloned()
                .unwrap_or_default()
        } else {
            self.variation_edges[first..last]
                .iter()
                .map(|&(_, child)| child)
                .collect()
        };
        if item.group_id == 303 {
            let slot = self.booster_slots.get(&item.type_id);
            family.retain(|id| {
                self.booster_slots.get(id) == slot
                    && self.item(*id).is_some_and(|candidate| {
                        candidate.market_group_id.is_none()
                            || candidate.market_group_id == item.market_group_id
                    })
            });
        } else if item.category_id == 20
            && let Some(fragment) = IMPLANT_NAME_FRAGMENTS
                .iter()
                .find(|fragment| item.name.contains(fragment.as_str()))
        {
            let stem = item.name.replace(fragment.as_str(), "");
            let matches: Vec<_> = family
                .iter()
                .copied()
                .filter(|&id| {
                    self.item(id)
                        .is_some_and(|candidate| candidate.name.contains(&stem))
                })
                .collect();
            if !matches.is_empty() {
                family = matches;
            }
        }
        // Pyfa keeps the parent and forced variations independently of the filters.
        family.push(parent.type_id);
        family.extend(
            MARKET
                .meta_and_parent
                .iter()
                .filter_map(|(&child, &(_, forced_parent))| {
                    (parent.type_id == forced_parent).then_some(child)
                }),
        );
        family.sort_unstable();
        family.dedup();
        family
    }

    fn market_item(&self, item: &CatalogItem) -> PyfaMarketItem {
        let id = item.type_id;
        let (group_id, category_id) = effective_group(item);
        let variation_parent_type_id = effective_parent(item);
        let market_group_id = MARKET
            .market_groups
            .get(&id)
            .copied()
            .or(item.market_group_id)
            .or_else(|| self.item(variation_parent_type_id?)?.market_group_id)
            .filter(|id| {
                let index = MARKET
                    .shown_group_ranges
                    .partition_point(|&(_, last)| last < *id);
                MARKET
                    .shown_group_ranges
                    .get(index)
                    .is_some_and(|&(first, _)| first <= *id)
            });
        PyfaMarketItem {
            published: market_publication(item, false),
            published_in_debug: market_publication(item, true),
            group_id,
            category_id,
            market_group_id,
            meta_group_id: MARKET
                .meta_and_parent
                .get(&id)
                .map(|pair| pair.0)
                .or(item.meta_group_id),
            variation_parent_type_id,
        }
    }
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
fn ship_token_matches(mut name: &str, token: &str) -> bool {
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
