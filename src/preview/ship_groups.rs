use std::{collections::BTreeMap, sync::Arc};

use rusqlite::Connection;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Issue, Preview,
    catalog_browse::{BrowseIndex, CatalogItem, GameDataLanguage},
    profile_storage,
};
use crate::catalog::CatalogError;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseShipGroups {
    /// Omit to list visible Pyfa groups. Supply a returned ID to list its hulls.
    pub group_id: Option<i64>,
    /// Effective Eos language for game-data group and hull names. Defaults to en.
    pub game_data_language: Option<GameDataLanguage>,
    /// Pyfa interface locale for the synthetic group -1 label only. Defaults to en_US.
    pub ui_locale: Option<ShipBrowserUiLocale>,
    /// Supply an attached profile to include committed saved-fit counts.
    pub profile: Option<u64>,
    /// With a profile, hide groups and hulls with zero saved fits. Defaults to false.
    #[serde(default)]
    pub hide_empty: bool,
}

#[derive(Clone, Copy, Default, Deserialize, JsonSchema)]
pub enum ShipBrowserUiLocale {
    #[default]
    #[serde(rename = "en_US")]
    English,
    #[serde(rename = "es_ES")]
    Spanish,
    #[serde(rename = "fr_FR")]
    French,
    #[serde(rename = "it_IT")]
    Italian,
    #[serde(rename = "ja_JP")]
    Japanese,
    #[serde(rename = "ko_KR")]
    Korean,
    #[serde(rename = "ru_RU")]
    Russian,
    #[serde(rename = "tr_TR")]
    Turkish,
    #[serde(rename = "zh_CN")]
    Chinese,
}

impl ShipBrowserUiLocale {
    fn limited_issue_name(self) -> Option<&'static str> {
        // The installed Pyfa v2.70.0 lang.mo files translate this UI string independently of Eos.
        match self {
            Self::Spanish => Some("Nave de emision limitada"),
            Self::Japanese => Some("限定艦艇"),
            Self::Korean => Some("한정판 함선"),
            Self::Chinese => Some("限量版舰船"),
            _ => None,
        }
    }
}

#[derive(Clone, Serialize, JsonSchema)]
pub struct ShipGroupPage {
    /// Groups in group ID order.
    pub groups: Arc<[ShipGroupSummary]>,
    /// Present when the request selects a group. Hulls are ordered by type ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hulls: Option<Arc<[ShipGroupHull]>>,
    /// Present with a profile. Counts describe the persisted snapshot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_state: Option<&'static str>,
}

#[derive(Clone, Serialize, JsonSchema)]
pub struct ShipGroupSummary {
    pub group_id: i64,
    pub category_id: u32,
    pub name: Arc<str>,
    /// Number of visible hulls after applying the requested filter.
    pub hull_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_fit_count: Option<u64>,
}

#[derive(Clone, Serialize, JsonSchema)]
pub struct ShipGroupHull {
    pub type_id: u32,
    pub name: Arc<str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_fit_count: Option<u64>,
}

pub(super) struct ShipGroups {
    root: ShipGroupPage,
    groups: BTreeMap<i64, ShipGroupPage>,
    raw_names: BTreeMap<i64, Arc<str>>,
    localized_names: BTreeMap<i64, [Option<Arc<str>>; 5]>,
}

impl ShipGroups {
    pub(super) fn load<'a>(
        db: &Connection,
        hulls: impl Iterator<Item = (i64, &'a CatalogItem)>,
    ) -> Result<Self, CatalogError> {
        // Pinned Market hides Prototype Exploration Ship and creates its own limited-issue group.
        let mut query = db.prepare(
            "SELECT groupID, categoryID, name, COALESCE(published, 0),
                    name_fr, name_ja, name_ko, name_ru, name_zh
             FROM invgroups WHERE categoryID IN (6,65)
             UNION ALL SELECT -1, 6, 'Limited Issue Ships', 1, NULL, NULL, NULL, NULL, NULL",
        )?;
        let mut rows = BTreeMap::new();
        let mut raw_names = BTreeMap::new();
        let mut localized_names = BTreeMap::new();
        for row in query.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, u32>(1)?,
                Arc::<str>::from(row.get::<_, String>(2)?),
                row.get::<_, bool>(3)?,
                [
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                ],
            ))
        })? {
            let (group_id, category_id, name, published, translations) = row?;
            if group_id >= 0 {
                raw_names.insert(group_id, name.clone());
            }
            if published && name.as_ref() != "Prototype Exploration Ship" {
                if group_id >= 0 {
                    localized_names.insert(
                        group_id,
                        translations.map(|name: Option<String>| name.map(Arc::from)),
                    );
                }
                rows.insert(
                    group_id,
                    (
                        ShipGroupSummary {
                            group_id,
                            category_id,
                            name,
                            hull_count: 0,
                            saved_fit_count: None,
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
                    saved_fit_count: None,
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
                    source_state: None,
                },
            );
        }
        Ok(Self {
            root: ShipGroupPage {
                groups: summaries.into(),
                hulls: None,
                source_state: None,
            },
            groups,
            raw_names,
            localized_names,
        })
    }

    pub(super) fn raw_name(&self, id: u32) -> Option<Arc<str>> {
        self.raw_names.get(&i64::from(id)).cloned()
    }

    fn page(&self, group_id: Option<i64>) -> Result<&ShipGroupPage, Issue> {
        match group_id {
            None => Ok(&self.root),
            Some(id) => self.groups.get(&id).ok_or_else(|| {
                Issue::new(
                    "unknown_ship_group",
                    "group_id",
                    format!("Group {id} is absent from Pyfa's ship browser."),
                    false,
                )
            }),
        }
    }

    fn members(&self, group_id: i64) -> &[ShipGroupHull] {
        self.groups[&group_id]
            .hulls
            .as_deref()
            .expect("every indexed group carries its hulls")
    }

    fn localize(
        &self,
        index: &BrowseIndex,
        mut page: ShipGroupPage,
        language: GameDataLanguage,
        ui_locale: ShipBrowserUiLocale,
    ) -> ShipGroupPage {
        let limited_issue_name = ui_locale.limited_issue_name();
        let translation_index = language.translation_index();
        if limited_issue_name.is_some() || translation_index.is_some() {
            for group in Arc::make_mut(&mut page.groups) {
                if group.group_id == -1 {
                    if let Some(name) = limited_issue_name {
                        group.name = Arc::from(name);
                    }
                } else if let Some(language) = translation_index
                    && let Some(name) = &self.localized_names[&group.group_id][language]
                {
                    group.name = name.clone();
                }
            }
        }
        if translation_index.is_some()
            && let Some(hulls) = &mut page.hulls
        {
            for hull in Arc::make_mut(hulls) {
                if let Some(name) = index.translated_type_name(hull.type_id, language) {
                    hull.name = Arc::from(name);
                }
            }
        }
        page
    }

    fn with_saved_counts(
        &self,
        page: &ShipGroupPage,
        counts: &BTreeMap<u32, u64>,
        hide_empty: bool,
    ) -> ShipGroupPage {
        let mut groups = Vec::with_capacity(page.groups.len());
        let mut hulls = page
            .hulls
            .as_ref()
            .map(|page| Vec::with_capacity(page.len()));
        for summary in page.groups.iter() {
            let mut fit_count = 0;
            let mut hull_count = 0;
            for hull in self.members(summary.group_id) {
                let count = counts.get(&hull.type_id).copied().unwrap_or_default();
                if hide_empty && count == 0 {
                    continue;
                }
                fit_count += count;
                hull_count += 1;
                if let Some(items) = &mut hulls {
                    items.push(ShipGroupHull {
                        saved_fit_count: Some(count),
                        ..hull.clone()
                    });
                }
            }
            if !hide_empty || fit_count > 0 || hulls.is_some() {
                groups.push(ShipGroupSummary {
                    hull_count,
                    saved_fit_count: Some(fit_count),
                    ..summary.clone()
                });
            }
        }
        ShipGroupPage {
            groups: groups.into(),
            hulls: hulls.map(Arc::from),
            source_state: Some("persisted"),
        }
    }
}

impl Preview {
    pub async fn browse_ship_groups(
        &self,
        request: BrowseShipGroups,
        cancellation: CancellationToken,
    ) -> Result<ShipGroupPage, Issue> {
        let groups = &self.browse_index.ship_groups;
        let page = groups.page(request.group_id)?;
        let localize = |page| {
            groups.localize(
                &self.browse_index,
                page,
                request.game_data_language.unwrap_or_default(),
                request.ui_locale.unwrap_or_default(),
            )
        };
        let Some(profile) = request.profile else {
            if request.hide_empty {
                return Err(Issue::new(
                    "profile_required",
                    "profile",
                    "Attach a profile to hide groups and hulls without saved fits.",
                    false,
                ));
            }
            return Ok(localize(page.clone()));
        };
        let attachment = self.profiles()?.get(profile)?;
        let ids: Vec<_> = page
            .groups
            .iter()
            .flat_map(|group| {
                groups
                    .members(group.group_id)
                    .iter()
                    .map(|hull| hull.type_id)
            })
            .collect();
        let counts = tokio::task::spawn_blocking(move || {
            let ensure_active = || {
                if cancellation.is_cancelled() {
                    Err(Issue::new(
                        "cancelled",
                        "profile",
                        "Reading saved ship counts was cancelled.",
                        true,
                    ))
                } else {
                    Ok(())
                }
            };
            ensure_active()?;
            let result = attachment.read_snapshot(|db| {
                profile_storage::saved_ship_counts(db, &ids, cancellation.clone())
            });
            ensure_active()?;
            result
        })
        .await
        .map_err(|_| {
            Issue::new(
                "read_failed",
                "profile",
                "The saved ship counts reader stopped.",
                true,
            )
        })??;
        Ok(localize(groups.with_saved_counts(
            page,
            &counts,
            request.hide_empty,
        )))
    }
}
