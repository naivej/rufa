//! Read-only raw game-data discovery; does not assert fitting support.
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};

use super::Issue;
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
    /// Raw translations from the pinned database, supplied by exact-ID inspection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub localized_names: Option<LocalizedNames>,
    /// English-locale Pyfa variation family for this type, sorted by type ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variation_type_ids: Option<Vec<u32>>,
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
    /// Case-insensitive literal substring of the English name, at least 3 characters.
    pub text: String,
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
#[serde(deny_unknown_fields)]
pub struct InspectCatalogItem {
    pub type_id: u32,
}

pub(super) struct BrowseIndex {
    items: Vec<CatalogItem>,
    folded_names: Vec<String>,
    localized_names: Vec<[(u32, u32); 5]>,
    localized_text: String,
    variation_edges: Vec<(u32, u32)>,
    variation_groups: HashMap<u32, Vec<u32>>,
    booster_slots: HashMap<u32, f64>,
}

// Pinned Pyfa v2.70.0 Market.ITEMS_FORCEDMETAGROUP, resolved against eve.db.
const FORCED_VARIATION_PARENTS: [(u32, u32); 5] = [
    (22921, 483),
    (22923, 483),
    (28513, 503),
    (46577, 35940),
    (46575, 35925),
];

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
        let mut query = db.prepare("SELECT t.typeID, t.typeName, t.groupID, g.categoryID, COALESCE(t.published, 0), t.marketGroupID, t.metaGroupID, t.variationParentTypeID, t.typeName_fr, t.typeName_ja, t.typeName_ko, t.typeName_ru, t.typeName_zh FROM invtypes t JOIN invgroups g USING(groupID) WHERE t.typeName IS NOT NULL ORDER BY t.typeID")?;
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
                    localized_names: None,
                    variation_type_ids: None,
                },
                [
                    r.get::<_, Option<String>>(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                ],
            ))
        })?;
        let mut items = Vec::new();
        let mut localized_names = Vec::new();
        let mut localized_text = String::new();
        let mut variation_groups: HashMap<u32, Vec<u32>> = HashMap::new();
        for row in rows {
            let (item, names) = row?;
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
        Ok(Self {
            items,
            folded_names,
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
        if request.text.chars().count() < 3 || request.text.len() > 256 {
            return Err(Issue::new(
                "invalid_text",
                "text",
                "Supply 3 or more characters and at most 256 UTF-8 bytes.",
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
        let needle = request.text.to_lowercase();
        let mut total = 0;
        let mut items = Vec::new();
        for (item, folded_name) in self.items.iter().zip(&self.folded_names) {
            if request.category_id.is_some_and(|id| id != item.category_id)
                || request.group_id.is_some_and(|id| id != item.group_id)
                || request.published.is_some_and(|v| v != item.published)
                || !folded_name.contains(&needle)
            {
                continue;
            }
            if total >= request.offset && items.len() < request.limit {
                items.push(item.clone());
            }
            total += 1;
        }
        let next = request.offset.saturating_add(items.len());
        Ok(CatalogPage {
            items,
            total,
            next_offset: (next < total && next <= 10000).then_some(next),
        })
    }
    pub(super) fn inspect(&self, request: InspectCatalogItem) -> Result<CatalogItem, Issue> {
        self.items
            .binary_search_by_key(&request.type_id, |item| item.type_id)
            .map(|index| {
                let mut item = self.items[index].clone();
                let mut names = self.localized_names[index].iter().map(|&(start, end)| {
                    (end != u32::MAX)
                        .then(|| Arc::from(&self.localized_text[start as usize..end as usize]))
                });
                item.localized_names = Some(LocalizedNames {
                    fr: names.next().flatten(),
                    ja: names.next().flatten(),
                    ko: names.next().flatten(),
                    ru: names.next().flatten(),
                    zh: names.next().flatten(),
                });
                item.variation_type_ids = Some(self.variation_family(&item));
                item
            })
            .map_err(|_| {
                Issue::new(
                    "unknown_type",
                    "type_id",
                    format!(
                        "Type {} is absent from the pinned catalog.",
                        request.type_id
                    ),
                    false,
                )
            })
    }

    pub(super) fn item(&self, id: u32) -> Option<&CatalogItem> {
        self.items
            .binary_search_by_key(&id, |item| item.type_id)
            .ok()
            .map(|i| &self.items[i])
    }

    fn variation_family(&self, item: &CatalogItem) -> Vec<u32> {
        let parent = FORCED_VARIATION_PARENTS
            .iter()
            .find_map(|&(child, parent)| (child == item.type_id).then_some(parent))
            .or(item.variation_parent_type_id)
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
            FORCED_VARIATION_PARENTS
                .iter()
                .filter_map(|&(child, forced_parent)| {
                    (parent.type_id == forced_parent).then_some(child)
                }),
        );
        family.sort_unstable();
        family.dedup();
        family
    }
}
