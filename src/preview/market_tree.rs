//! The reachable Market tree from the verified EVE catalog.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, LazyLock, OnceLock},
};

use rusqlite::Connection;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    AttributeOverrides, OverridePage, SavedOverride, catalog_browse::CatalogItem, model::Issue,
};
use crate::{TypeId, catalog::CatalogError};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseMarketGroups {
    /// Language for returned game names. Defaults to English.
    #[serde(default)]
    pub game_data_language: super::GameDataLanguage,
    /// Omit to list Pyfa's stock roots. Pass a visible group ID to list its available children.
    pub market_group_id: Option<u32>,
}

#[derive(Clone, Serialize, JsonSchema)]
pub struct MarketGroup {
    pub market_group_id: u32,
    pub name: Arc<str>,
    /// Parent in Pyfa's visible tree. Null for a root.
    pub parent_market_group_id: Option<u32>,
    pub child_group_count: usize,
    /// The database's hasTypes flag before Pyfa checks actual contents.
    pub declared_has_types: bool,
    /// The group passes Pyfa's check for a selectable group with items.
    pub has_types: bool,
}

#[derive(Serialize, JsonSchema)]
pub struct MarketGroupPage {
    pub groups: Vec<MarketGroup>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseMarketItems {
    /// Language for returned game names. Defaults to English.
    #[serde(default)]
    pub game_data_language: super::GameDataLanguage,
    /// Select a visible Pyfa Market group.
    pub market_group_id: Option<u32>,
    /// Select published charges compatible with the fitted modules on this revision.
    pub fit_charges: Option<FitMarketCharges>,
    /// List the attached profile's saved Attribute Editor overrides.
    pub attribute_overrides: Option<AttributeOverrides>,
    /// Expand eligible Market group variations. Defaults to true for a group.
    #[serde(default = "with_variations")]
    pub include_variations: bool,
    /// Use Pyfa's debug publication overrides for a Market group.
    #[serde(default)]
    pub debug: bool,
    /// Include the Omega indicator, item icon ID, base powergrid and base CPU.
    #[serde(default)]
    pub include_item_columns: bool,
    /// Return the first nine visible English Market type IDs in Pyfa shortcut order.
    #[serde(default)]
    pub include_shortcuts: bool,
    /// Selected effective meta IDs. Zero matches types without a meta group.
    /// Omit for every meta group. Supply at most 32 IDs.
    pub meta_group_ids: Option<Vec<u32>>,
    pub after_type_id: Option<TypeId>,
    /// Return 1 through 100 items; defaults to 50.
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FitMarketCharges {
    pub workspace: u64,
    pub revision: u64,
}

impl BrowseMarketItems {
    pub(super) fn validate(&self) -> Result<(), Issue> {
        let field = if self.attribute_overrides.is_some() {
            "attribute_overrides"
        } else {
            "fit_charges"
        };
        if !matches!(
            (
                self.market_group_id,
                self.fit_charges,
                self.attribute_overrides
            ),
            (Some(_), None, None) | (None, Some(_), None) | (None, None, Some(_))
        ) {
            return Err(Issue::new(
                "invalid_market_selection",
                field,
                "Supply exactly one of market_group_id, fit_charges or attribute_overrides.",
                false,
            ));
        }
        if self.include_shortcuts
            && (self.attribute_overrides.is_some() || self.debug || !self.include_variations)
        {
            return Err(Issue::new(
                "invalid_market_selection",
                "include_shortcuts",
                "Request shortcuts for a normal expanded Market group or fitted charges.",
                false,
            ));
        }
        if self.market_group_id.is_none() && (self.debug || !self.include_variations) {
            return Err(Issue::new(
                "invalid_market_selection",
                field,
                "Use debug and include_variations only with market_group_id.",
                false,
            ));
        }
        if !(1..=100).contains(&self.limit) {
            return Err(Issue::new(
                "invalid_page",
                "limit",
                "Use a limit from 1 to 100.",
                false,
            ));
        }
        if self
            .meta_group_ids
            .as_ref()
            .is_some_and(|ids| ids.len() > 32)
        {
            return Err(Issue::new(
                "resource_limit",
                "meta_group_ids",
                "Supply at most 32 meta group IDs.",
                false,
            ));
        }
        Ok(())
    }

    pub(super) fn empty_filter(&self) -> bool {
        (!self.include_shortcuts && self.after_type_id == Some(u32::MAX))
            || self.meta_group_ids.as_ref().is_some_and(Vec::is_empty)
    }
}

fn default_limit() -> usize {
    50
}

fn with_variations() -> bool {
    true
}

#[derive(Serialize, JsonSchema)]
pub struct MarketItemPage {
    pub items: Vec<MarketMember>,
    /// Alt+1 through Alt+9 type IDs for the full filtered list, independent of page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shortcuts: Option<Vec<TypeId>>,
    /// Pass this as after_type_id with the same selector and filters.
    pub next_after_type_id: Option<TypeId>,
    /// The revision used for a fit charge list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit_charges: Option<FitMarketCharges>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute_overrides: Option<OverridePage>,
}

#[derive(Serialize, JsonSchema)]
pub struct MarketMember {
    pub type_id: TypeId,
    pub name: Arc<str>,
    pub meta_group_id: u32,
    /// For a Market group, true when Pyfa includes this item without variation expansion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_member: Option<bool>,
    /// Present when include_item_columns was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_columns: Option<MarketItemColumns>,
    /// Committed rows in internal attribute name order, only for attribute_overrides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overrides: Option<Vec<SavedOverride>>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct MarketItemColumns {
    /// Whether Pyfa has an Omega indicator for this item.
    pub omega_required: bool,
    /// EVE icon ID requested by Base Icon. Null means the column requests no icon.
    pub icon_id: Option<u16>,
    /// Unmodified module powergrid requirement in MW, or null if absent.
    pub powergrid_mw: Option<f64>,
    /// Unmodified module CPU requirement in tf, or null if absent.
    pub cpu_tf: Option<f64>,
}

#[derive(Deserialize)]
struct MarketItemAttributes {
    powergrid: Box<[(TypeId, f64)]>,
    cpu: Box<[(TypeId, f64)]>,
    omega: Box<[TypeId]>,
}

// The pinned database's type/attribute index leads with type ID. Keep the
// three sorted sparse columns available without a startup scan of dogma.
static ITEM_ATTRIBUTES: LazyLock<MarketItemAttributes> = LazyLock::new(|| {
    serde_json::from_str(include_str!("pyfa_market_item_attributes.json"))
        .expect("valid pinned Pyfa Market item attributes")
});

pub(super) fn market_item_columns(type_id: TypeId, icon_id: u16) -> MarketItemColumns {
    let attributes = &*ITEM_ATTRIBUTES;
    let read = |values: &[(TypeId, f64)]| {
        values
            .binary_search_by_key(&type_id, |&(id, _)| id)
            .ok()
            .map(|index| values[index].1)
    };
    MarketItemColumns {
        omega_required: attributes.omega.binary_search(&type_id).is_ok(),
        icon_id: (icon_id != 0).then_some(icon_id),
        powergrid_mw: read(&attributes.powergrid),
        cpu_tf: read(&attributes.cpu),
    }
}

pub(super) struct MarketTree {
    roots: Vec<u32>,
    groups: BTreeMap<u32, MarketTreeGroup>,
}

pub(super) struct MarketTreeGroup {
    translations: [Option<Arc<str>>; 5],
    summary: MarketGroup,
    children: Vec<u32>,
    pub(super) direct_members: Vec<TypeId>,
    pub(super) expanded_members: OnceLock<Vec<TypeId>>,
}

struct RawGroup {
    translations: [Option<Arc<str>>; 5],
    name: Arc<str>,
    parent: Option<u32>,
    declared_has_types: bool,
    children: Vec<u32>,
    members: Vec<TypeId>,
    has_types: bool,
    valid: bool,
}

impl MarketTree {
    pub(super) fn load(
        db: &Connection,
        items: &[CatalogItem],
        roots: &[u32],
        validity: &BTreeMap<u32, bool>,
        forced_members: &BTreeMap<TypeId, u32>,
    ) -> Result<Self, CatalogError> {
        let mut query = db.prepare(
            "SELECT marketGroupID, marketGroupName, parentGroupID, hasTypes,
             marketGroupName_fr, marketGroupName_ja, marketGroupName_ko, marketGroupName_ru, marketGroupName_zh
             FROM invmarketgroups ORDER BY marketGroupID",
        )?;
        let mut raw = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, u32>(0)?,
                    RawGroup {
                        translations: [
                            row.get(4)?,
                            row.get(5)?,
                            row.get(6)?,
                            row.get(7)?,
                            row.get(8)?,
                        ],
                        name: row.get::<_, String>(1)?.into(),
                        parent: row.get(2)?,
                        declared_has_types: row.get(3)?,
                        children: Vec::new(),
                        members: Vec::new(),
                        has_types: false,
                        valid: false,
                    },
                ))
            })?
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        let parent_edges: Vec<_> = raw
            .iter()
            .filter_map(|(&id, group)| Some((id, group.parent?)))
            .collect();
        for (child, parent) in parent_edges {
            if let Some(group) = raw.get_mut(&parent) {
                group.children.push(child);
            }
        }
        for item in items {
            if let Some(group) = item.market_group_id.and_then(|id| raw.get_mut(&id)) {
                group.members.push(item.type_id);
            }
        }
        let forced_groups: BTreeSet<_> = forced_members.values().copied().collect();
        for (&id, group) in &mut raw {
            group.has_types = if forced_groups.contains(&id) {
                group.children.is_empty() || !group.members.is_empty()
            } else {
                group.children.is_empty() && !group.members.is_empty()
            };
            group.valid = validity
                .get(&id)
                .copied()
                .unwrap_or(!group.declared_has_types || group.has_types);
        }
        for (&item, &group) in forced_members {
            let group = raw.get_mut(&group).ok_or_else(|| {
                CatalogError::Refine("forced member refers to an unknown market group".into())
            })?;
            group.members.push(item);
        }
        let mut roots = roots.to_vec();
        roots.sort_unstable();
        let mut pending: Vec<_> = roots.iter().map(|&id| (id, None)).collect();
        let mut groups = BTreeMap::new();
        while let Some((id, parent)) = pending.pop() {
            let group = raw.get(&id).ok_or_else(|| {
                CatalogError::Refine("tree refers to an unknown market group".into())
            })?;
            let mut children = Vec::new();
            // Pyfa creates expanders for its roots and for groups lacking items.
            if parent.is_none() || !group.has_types {
                children.extend(
                    group
                        .children
                        .iter()
                        .copied()
                        .filter(|child| raw[child].valid),
                );
                pending.extend(children.iter().map(|&child| (child, Some(id))));
            }
            let summary = MarketGroup {
                market_group_id: id,
                name: group.name.clone(),
                parent_market_group_id: parent,
                child_group_count: children.len(),
                declared_has_types: group.declared_has_types,
                has_types: group.has_types,
            };
            let group = raw.get_mut(&id).expect("market group was resolved above");
            let mut direct_members = std::mem::take(&mut group.members);
            direct_members.sort_unstable();
            direct_members.dedup();
            if groups
                .insert(
                    id,
                    MarketTreeGroup {
                        translations: std::mem::take(&mut group.translations),
                        summary,
                        children,
                        direct_members,
                        expanded_members: OnceLock::new(),
                    },
                )
                .is_some()
            {
                return Err(CatalogError::Refine(
                    "market tree repeats a market group".into(),
                ));
            }
        }
        Ok(Self { roots, groups })
    }

    pub(super) fn group(&self, id: u32) -> Result<&MarketTreeGroup, Issue> {
        self.groups.get(&id).ok_or_else(|| {
            Issue::new(
                "market_group_unavailable",
                "market_group_id",
                "Choose a reachable group from browse_market_groups.",
                false,
            )
        })
    }

    pub(super) fn browse(&self, request: BrowseMarketGroups) -> Result<MarketGroupPage, Issue> {
        let ids = match request.market_group_id {
            Some(id) => &self.group(id)?.children,
            None => &self.roots,
        };
        Ok(MarketGroupPage {
            groups: ids
                .iter()
                .map(|id| {
                    let group = &self.groups[id];
                    let mut summary = group.summary.clone();
                    if let Some(name) = request
                        .game_data_language
                        .translation_index()
                        .and_then(|index| group.translations[index].as_ref())
                        .filter(|name| !name.is_empty())
                    {
                        summary.name = name.clone();
                    }
                    summary
                })
                .collect(),
        })
    }
}
