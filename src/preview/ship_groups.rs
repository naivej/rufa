use std::{collections::BTreeMap, sync::Arc};

use rusqlite::Connection;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Issue, catalog_browse::CatalogItem};
use crate::catalog::CatalogError;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseShipGroups {
    /// Omit to list visible Pyfa groups. Supply a returned ID to list its hulls.
    pub group_id: Option<i64>,
}

#[derive(Clone, Serialize, JsonSchema)]
pub struct ShipGroupPage {
    pub groups: Arc<[ShipGroupSummary]>,
    /// Present when the request selects a group. Hulls are ordered by type ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hulls: Option<Arc<[ShipGroupHull]>>,
}

#[derive(Clone, Serialize, JsonSchema)]
pub struct ShipGroupSummary {
    pub group_id: i64,
    pub category_id: u32,
    pub name: Arc<str>,
    pub hull_count: usize,
}

#[derive(Serialize, JsonSchema)]
pub struct ShipGroupHull {
    pub type_id: u32,
    pub name: Arc<str>,
}

pub(super) struct ShipGroups {
    root: ShipGroupPage,
    groups: BTreeMap<i64, ShipGroupPage>,
    raw_names: BTreeMap<i64, Arc<str>>,
}

impl ShipGroups {
    pub(super) fn load<'a>(
        db: &Connection,
        hulls: impl Iterator<Item = (i64, &'a CatalogItem)>,
    ) -> Result<Self, CatalogError> {
        // Pinned Market hides Prototype Exploration Ship and creates its own limited-issue group.
        let mut query = db.prepare(
            "SELECT groupID, categoryID, name, COALESCE(published, 0) FROM invgroups
             WHERE categoryID IN (6,65) UNION ALL SELECT -1, 6, 'Limited Issue Ships', 1",
        )?;
        let mut rows = BTreeMap::new();
        let mut raw_names = BTreeMap::new();
        for row in query.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, u32>(1)?,
                Arc::<str>::from(row.get::<_, String>(2)?),
                row.get::<_, bool>(3)?,
            ))
        })? {
            let (group_id, category_id, name, published) = row?;
            if group_id >= 0 {
                raw_names.insert(group_id, name.clone());
            }
            if published && name.as_ref() != "Prototype Exploration Ship" {
                rows.insert(
                    group_id,
                    (
                        ShipGroupSummary {
                            group_id,
                            category_id,
                            name,
                            hull_count: 0,
                        },
                        Vec::new(),
                    ),
                );
            }
        }
        for (group_id, item) in hulls {
            if let Some((_, members)) = rows.get_mut(&group_id) {
                members.push(ShipGroupHull {
                    type_id: item.type_id,
                    name: item.name.clone(),
                });
            }
        }
        let mut summaries = Vec::with_capacity(rows.len());
        let mut groups = BTreeMap::new();
        for (id, (mut summary, members)) in rows {
            summary.hull_count = members.len();
            summaries.push(summary.clone());
            groups.insert(
                id,
                ShipGroupPage {
                    groups: Arc::new([summary]),
                    hulls: Some(members.into()),
                },
            );
        }
        Ok(Self {
            root: ShipGroupPage {
                groups: summaries.into(),
                hulls: None,
            },
            groups,
            raw_names,
        })
    }

    pub(super) fn raw_name(&self, id: u32) -> Option<Arc<str>> {
        self.raw_names.get(&i64::from(id)).cloned()
    }

    pub(super) fn browse(&self, request: BrowseShipGroups) -> Result<ShipGroupPage, Issue> {
        match request.group_id {
            None => Ok(self.root.clone()),
            Some(id) => self.groups.get(&id).cloned().ok_or_else(|| {
                Issue::new(
                    "unknown_ship_group",
                    "group_id",
                    format!("Group {id} is absent from Pyfa's ship browser."),
                    false,
                )
            }),
        }
    }
}
