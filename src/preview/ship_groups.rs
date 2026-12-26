use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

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

const MAX_RACES: usize = ShipRace::Upwell as usize + 1;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseShipGroups {
    /// Omit to list visible Pyfa groups. Supply a returned ID to list its hulls.
    pub group_id: Option<i64>,
    /// With group_id, return Pyfa race order and labels. Use [] to see all races.
    #[schemars(length(max = MAX_RACES))]
    pub races: Option<Vec<ShipRace>>,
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

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ShipRace {
    // Pyfa ShipBrowser.RACE_ORDER, with raceless hulls placed last separately.
    Amarr,
    Caldari,
    Gallente,
    Minmatar,
    Sisters,
    Ore,
    Concord,
    Serpentis,
    Angel,
    Blood,
    Sansha,
    Guristas,
    Mordu,
    Deathless,
    Jove,
    Triglavian,
    Upwell,
}

impl ShipRace {
    fn from_faction(id: Option<i64>) -> Option<Self> {
        Some(match id? {
            500001 => Self::Caldari,
            500002 => Self::Minmatar,
            500003 => Self::Amarr,
            500004 => Self::Gallente,
            500005 => Self::Jove,
            500010 => Self::Guristas,
            500011 => Self::Angel,
            500012 => Self::Blood,
            500014 => Self::Ore,
            500016 => Self::Sisters,
            500018 => Self::Mordu,
            500019 => Self::Sansha,
            500020 => Self::Serpentis,
            500026 => Self::Triglavian,
            500027 => Self::Upwell,
            500029 => Self::Deathless,
            _ => return None,
        })
    }

    fn from_race_id(id: i64) -> Option<Self> {
        Some(match id {
            1 => Self::Caldari,
            2 => Self::Minmatar,
            4 => Self::Amarr,
            5 | 32 => Self::Sansha,
            6 => Self::Blood,
            8 => Self::Gallente,
            9 => Self::Guristas,
            12 => Self::Sisters,
            15 => Self::Concord,
            16 => Self::Jove,
            128 => Self::Ore,
            135 => Self::Triglavian,
            168 => Self::Upwell,
            _ => return None,
        })
    }

    fn from_skill_races(skill_races: &[i64]) -> Option<Self> {
        // Angel and Serpentis share the same sum. Pyfa distinguishes their skill order.
        match skill_races.iter().sum() {
            10 if skill_races == [2, 8] => Some(Self::Angel),
            10 => Some(Self::Serpentis),
            id => Self::from_race_id(id),
        }
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, JsonSchema)]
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
        // The installed Pyfa lang.mo files translate this UI string independently of Eos.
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
    /// Present when the request selects a group. Ordered by type ID without races.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hulls: Option<Arc<[ShipGroupHull]>>,
    /// Present with races. Named races in the group before selection or hide_empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_races: Option<Arc<[ShipRace]>>,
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
    /// Present with races. Null for a raceless hull.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub race: Option<Option<ShipRace>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_fit_count: Option<u64>,
}

/// Resolve hulls after joining the type ranges. A hull can require a skill
/// from a different range, and the stored prerequisite order affects its race.
#[derive(Default)]
pub(super) struct RaceIndex {
    hulls: Vec<Hull>,
    skills: std::collections::HashMap<u32, i64>,
}

struct Hull {
    id: u32,
    structure: bool,
    faction_id: Option<i64>,
    race_id: Option<i64>,
}

impl RaceIndex {
    pub(super) fn extend(&mut self, other: Self) {
        self.hulls.extend(other.hulls);
        self.skills.extend(other.skills);
    }

    pub(super) fn insert(
        &mut self,
        id: u32,
        category: u32,
        faction_id: Option<i64>,
        race_id: Option<i64>,
    ) {
        match category {
            6 | 65 => self.hulls.push(Hull {
                id,
                structure: category == 65,
                faction_id,
                race_id,
            }),
            16 => {
                if let Some(race) = race_id.filter(|&r| r != 0) {
                    self.skills.insert(id, race);
                }
            }
            _ => {}
        }
    }

    pub(super) fn finish(self, edges: &super::skill_text::SkillEdges) -> Box<[(u32, ShipRace)]> {
        let Self { hulls, skills } = self;
        hulls
            .into_iter()
            .filter_map(|hull| {
                let race = if hull.structure {
                    Some(ShipRace::Upwell)
                } else if let Some(faction) = ShipRace::from_faction(hull.faction_id) {
                    Some(faction)
                } else {
                    let required: Vec<_> = edges
                        .prerequisites(hull.id)
                        .filter_map(|id| skills.get(&id).copied())
                        .collect();
                    ShipRace::from_skill_races(&required)
                        .or_else(|| hull.race_id.and_then(ShipRace::from_race_id))
                };
                race.map(|race| (hull.id, race))
            })
            .collect()
    }
}

pub(super) struct ShipGroups {
    root: ShipGroupPage,
    groups: BTreeMap<i64, ShipGroupPage>,
    raw_names: BTreeMap<i64, Arc<str>>,
    localized_names: BTreeMap<i64, [Option<Arc<str>>; 5]>,
    races: Box<[(u32, ShipRace)]>,
}

impl ShipGroups {
    pub(super) fn load<'a>(
        db: &Connection,
        hulls: impl Iterator<Item = (i64, &'a CatalogItem)>,
        races: Box<[(u32, ShipRace)]>,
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
                    race: None,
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
                    available_races: None,
                    source_state: None,
                },
            );
        }
        Ok(Self {
            root: ShipGroupPage {
                groups: summaries.into(),
                hulls: None,
                available_races: None,
                source_state: None,
            },
            groups,
            raw_names,
            localized_names,
            races,
        })
    }

    #[cfg(test)]
    fn load_races(db: &Connection) -> Result<Box<[(u32, ShipRace)]>, CatalogError> {
        // Visit the ship and structure groups first so SQLite uses invtypes' group index.
        let mut hull_query = db.prepare(
            "SELECT t.typeID, g.categoryID, t.factionID, t.raceID, t.reqskills
             FROM invgroups g CROSS JOIN invtypes t USING (groupID)
             WHERE g.categoryID IN (6,65) AND t.typeName IS NOT NULL",
        )?;
        // Pyfa iterates the stored reqskills object's keys in JSON order.
        let mut skill_query = db.prepare(
            "SELECT skill.raceID
             FROM json_each(?1) required
             JOIN invtypes skill ON skill.typeID = CAST(required.key AS INTEGER)
             WHERE skill.raceID != 0
             ORDER BY required.id",
        )?;
        let mut races = Vec::new();
        let mut rows = hull_query.query([])?;
        while let Some(row) = rows.next()? {
            let race = if row.get::<_, u32>(1)? == 65 {
                Some(ShipRace::Upwell)
            } else if let Some(faction) = ShipRace::from_faction(row.get(2)?) {
                Some(faction)
            } else {
                let skills = row.get::<_, Option<String>>(4)?.filter(|s| !s.is_empty());
                let skill_races = skill_query
                    .query_map([skills], |skill| skill.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                ShipRace::from_skill_races(&skill_races).or(ShipRace::from_race_id(
                    row.get::<_, Option<i64>>(3)?.unwrap_or_default(),
                ))
            };
            if let Some(race) = race {
                races.push((row.get(0)?, race));
            }
        }
        races.sort_unstable_by_key(|&(id, _)| id);
        Ok(races.into_boxed_slice())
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

    fn members<'a>(&'a self, page: &'a ShipGroupPage, group_id: i64) -> &'a [ShipGroupHull] {
        page.hulls.as_deref().unwrap_or_else(|| {
            self.groups[&group_id]
                .hulls
                .as_deref()
                .expect("every indexed group carries its hulls")
        })
    }

    fn select_races(&self, page: &mut ShipGroupPage, races: &[ShipRace]) {
        let hulls = page.hulls.as_deref().expect("races requires a group");
        let mut available = BTreeSet::new();
        let mut marked_hulls: Vec<_> = hulls
            .iter()
            .map(|hull| {
                let race = self
                    .races
                    .binary_search_by_key(&hull.type_id, |&(id, _)| id)
                    .ok()
                    .map(|index| self.races[index].1);
                available.extend(race);
                ShipGroupHull {
                    race: Some(race),
                    ..hull.clone()
                }
            })
            .collect();
        if races.iter().any(|race| available.contains(race)) {
            marked_hulls
                .retain(|hull| hull.race.flatten().is_none_or(|race| races.contains(&race)));
        }
        Arc::make_mut(&mut page.groups)[0].hull_count = marked_hulls.len();
        page.hulls = Some(marked_hulls.into());
        page.available_races = Some(available.into_iter().collect());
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
        if page.available_races.is_some()
            && let Some(hulls) = &mut page.hulls
        {
            let race_order =
                |hull: &ShipGroupHull| hull.race.flatten().map_or(MAX_RACES, |race| race as usize);
            Arc::make_mut(hulls).sort_by(|left, right| {
                race_order(left)
                    .cmp(&race_order(right))
                    .then_with(|| left.name.cmp(&right.name))
            });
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
            for hull in self.members(page, summary.group_id) {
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
            available_races: page.available_races.clone(),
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
        let mut page = groups.page(request.group_id)?.clone();
        if let Some(races) = &request.races {
            if request.group_id.is_none() {
                return Err(Issue::new(
                    "ship_group_required",
                    "races",
                    "Supply a group_id to browse its races.",
                    false,
                ));
            }
            if races.len() > MAX_RACES {
                return Err(Issue::new(
                    "too_many_races",
                    "races",
                    format!("Supply at most {MAX_RACES} race keys."),
                    false,
                ));
            }
            groups.select_races(&mut page, races);
        }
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
            return Ok(localize(page));
        };
        let attachment = self.profiles()?.get(profile)?;
        let ids: Vec<_> = page
            .groups
            .iter()
            .flat_map(|group| {
                groups
                    .members(&page, group.group_id)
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
            &page,
            &counts,
            request.hide_empty,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the pinned Pyfa eve.db"]
    fn indexed_hull_races_match_every_database_row_in_skill_order() {
        let path = std::path::PathBuf::from(std::env::var_os("RUFA_EVE_DB").unwrap());
        let db = crate::catalog::open_verified(&path).unwrap();
        let catalog = Preview::open(&path).unwrap().browse_index;
        assert_eq!(
            catalog.ship_groups.races,
            ShipGroups::load_races(&db).unwrap()
        );
    }

    #[test]
    fn ship_races_follow_faction_and_preserve_required_skill_order() {
        let mut sources = RaceIndex::default();
        let mut edges = super::super::skill_text::SkillEdges::default();
        for (id, skills) in [
            (1, r#"{"900":1,"800":1}"#),
            (2, r#"{"800":1,"900":1}"#),
            (3, r#"{"700":1,"600":1}"#),
            (4, r#"{"900":1,"800":1}"#),
        ] {
            edges.insert(id, false, Some(skills), None).unwrap();
        }
        sources.insert(1, 6, None, Some(4));
        sources.insert(2, 6, None, Some(4));
        sources.insert(3, 6, Some(500017), Some(16));
        sources.insert(4, 6, Some(500001), Some(4));
        sources.insert(5, 65, Some(500001), Some(4));
        sources.insert(6, 6, None, None);
        let mut other = RaceIndex::default();
        other.insert(700, 16, None, Some(0));
        other.insert(800, 16, None, Some(8));
        other.insert(900, 16, None, Some(2));
        sources.extend(other);
        assert_eq!(
            sources.finish(&edges).as_ref(),
            [
                (1, ShipRace::Angel),
                (2, ShipRace::Serpentis),
                (3, ShipRace::Jove),
                (4, ShipRace::Caldari),
                (5, ShipRace::Upwell),
            ]
        );
    }
}
