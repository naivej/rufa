//! Read-only enumeration and snapshots for committed Pyfa characters.
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use rusqlite::{OptionalExtension, Row, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    catalog_browse::BrowseIndex,
    model::Issue,
    profile_storage::{db_error, level, visit_pilot_skills},
    profiles::Attachment,
    skill_text::SkillIndex,
};
use crate::{Pilot, TypeId};

const MAX_NAME_BYTES: i64 = 1024;
const MAX_SKILL_DETAILS: usize = 64;
const MAX_SAVED_IMPLANTS: i64 = 64;
// UTF-16 can use two stored bytes for every byte in the returned UTF-8 name.
const NAME_COLUMNS: &str =
    "ID, CASE WHEN octet_length(name) <= ?2 * 2 THEN name END, octet_length(name), alphaCloneID";

#[derive(Clone, Copy, Deserialize, JsonSchema, Serialize)]
pub enum CharacterPreset {
    #[serde(rename = "all_0")]
    All0,
    #[serde(rename = "all_5")]
    All5,
}

impl CharacterPreset {
    pub(super) fn for_name(name: &str) -> Option<Self> {
        match name {
            "All 0" => Some(Self::All0),
            "All 5" => Some(Self::All5),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::All0 => "All 0",
            Self::All5 => "All 5",
        }
    }

    pub(super) fn level(self) -> u8 {
        match self {
            Self::All0 => 0,
            Self::All5 => 5,
        }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseSavedCharacters {
    pub profile: u64,
    /// Continue after this character ID.
    pub after_id: Option<i64>,
    /// Return 1 through 100 characters; defaults to 50.
    #[serde(default = "default_page_size")]
    pub limit: usize,
}

fn default_page_size() -> usize {
    50
}

#[derive(Serialize, JsonSchema)]
pub struct SavedCharacterPage {
    pub source_state: &'static str,
    pub items: Vec<SavedCharacter>,
    pub next_after_id: Option<i64>,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedCharacter {
    pub character_id: i64,
    /// Saved name before Pyfa's UI decorations. Omitted above 1024 UTF-8 bytes.
    pub name: Option<String>,
    pub name_oversize: bool,
    pub preset: Option<CharacterPreset>,
    /// The raw clone ID in the saved database.
    pub alpha_clone_id: Option<i64>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillTextSelection {
    SuperCondensed,
    #[serde(untagged)]
    Include(bool),
}

impl Default for SkillTextSelection {
    fn default() -> Self {
        Self::Include(false)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, untagged)]
pub enum InspectPyfaCharacter {
    Preset {
        preset: CharacterPreset,
        /// Report missing training for an immutable fit, with an optional Pyfa text export.
        fit_requirements: Option<super::skill_text::FitTrainingRequest>,
        /// True returns full Pyfa text. Use "super_condensed" to omit implied skills.
        #[serde(default)]
        include_skill_text: SkillTextSelection,
        /// Language for skill names and text on this request. Defaults to English.
        #[serde(default)]
        game_data_language: super::GameDataLanguage,
        /// At most 64 skill type IDs.
        #[serde(default)]
        skill_type_ids: Vec<TypeId>,
    },
    Saved {
        profile: u64,
        character_id: i64,
        /// Include the character's committed implant rows.
        #[serde(default)]
        include_implants: bool,
        /// Use this saved character's effective levels for the requested fit.
        fit_requirements: Option<super::skill_text::FitTrainingRequest>,
        /// True returns full Pyfa text. Use "super_condensed" to omit implied skills.
        #[serde(default)]
        include_skill_text: SkillTextSelection,
        /// Language for skill names and text on this request. Defaults to English.
        #[serde(default)]
        game_data_language: super::GameDataLanguage,
        /// At most 64 skill type IDs.
        #[serde(default)]
        skill_type_ids: Vec<TypeId>,
    },
}

#[derive(Serialize, JsonSchema)]
pub struct PyfaCharacter {
    pub source_state: &'static str,
    pub name: Option<String>,
    pub character: Option<SavedCharacter>,
    pub preset: Option<CharacterPreset>,
    /// Effective levels for import_skill_text and supported local evaluations.
    pub pilot: Pilot,
    /// Revision of a saved candidate for select_saved_fit_pilot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implants: Option<Vec<SavedCharacterImplant>>,
    /// Stored associations across Pyfa installations. Does not check access or refresh skills.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub esi_links: Option<Vec<super::SavedEsiLink>>,
    /// The requested text from Pyfa's character editor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit_requirements: Option<super::skill_text::FitTraining>,
    /// Whether the saved Alpha ID resolves to a cap table applied by Pyfa.
    pub alpha_skill_limits_applied: bool,
    /// Skill rows outside the pinned skill catalog, omitted from the reusable pilot.
    pub unresolved_skill_type_ids: Vec<TypeId>,
    /// Detail for the requested IDs in input order.
    pub skills: Vec<CharacterSkill>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct CharacterInspectionOptions<'a> {
    pub include_security_status: bool,
    pub include_selection_revision: bool,
    pub include_esi_links: bool,
    pub cancellation: Option<&'a CancellationToken>,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedCharacterImplant {
    pub implant_id: i64,
    /// Raw saved type ID. Null for a missing implant record or type ID.
    pub type_id: Option<i64>,
    /// Raw saved enabled state. Null when the saved value is absent.
    pub active: Option<bool>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct CharacterSecurityStatus {
    /// Raw SQL value. Null for a saved NULL or a profile-free preset.
    pub stored_value: Option<f64>,
    /// The unrounded number used by the Character Editor label.
    pub effective_value: f64,
    /// The English Character Editor button label.
    pub editor_display: String,
    pub source: CharacterSecurityStatusSource,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CharacterSecurityStatusSource {
    Saved,
    NullDefault,
    Preset,
}

impl CharacterSecurityStatus {
    pub(super) fn stored(value: rusqlite::Result<Option<f64>>) -> Result<Option<f64>, Issue> {
        value
            .ok()
            .filter(|value| value.is_none_or(f64::is_finite))
            .ok_or_else(|| {
                Issue::new(
                    "invalid_security_status",
                    "character.secStatus",
                    "The saved security status must be a finite number or NULL.",
                    false,
                )
            })
    }

    pub(super) fn for_character(
        stored_value: Option<f64>,
        preset: Option<CharacterPreset>,
    ) -> Self {
        let (effective_value, source) = match (preset, stored_value) {
            (Some(preset), _) => (
                f64::from(preset.level()),
                CharacterSecurityStatusSource::Preset,
            ),
            // Pyfa uses 0.0 for either signed zero before formatting the label.
            (None, Some(value)) => (value + 0.0, CharacterSecurityStatusSource::Saved),
            (None, None) => (0.0, CharacterSecurityStatusSource::NullDefault),
        };
        Self {
            stored_value,
            effective_value,
            editor_display: format!("Sec Status: {effective_value:.2}"),
            source,
        }
    }
}

pub(super) fn check_inspection_cancelled(
    cancellation: Option<&CancellationToken>,
) -> Result<(), Issue> {
    if cancellation.is_some_and(CancellationToken::is_cancelled) {
        return Err(Issue::new(
            "cancelled",
            "profile",
            "Character inspection was cancelled.",
            true,
        ));
    }
    Ok(())
}

impl PyfaCharacter {
    pub(super) fn add_skill_text(
        &mut self,
        selection: SkillTextSelection,
        catalog: &BrowseIndex,
        skills: &SkillIndex,
        language: super::GameDataLanguage,
    ) {
        self.skill_text = match selection {
            SkillTextSelection::Include(false) => None,
            SkillTextSelection::Include(true) => {
                Some(skills.editor_text(catalog, &self.pilot, false, language))
            }
            SkillTextSelection::SuperCondensed => {
                Some(skills.editor_text(catalog, &self.pilot, true, language))
            }
        };
    }
}

#[derive(Serialize, JsonSchema)]
pub struct CharacterSkill {
    pub type_id: TypeId,
    pub name: Arc<str>,
    pub level: u8,
    /// The nullable saved or default level before Alpha clone caps, or the fixed preset level.
    pub uncapped_level: Option<u8>,
    /// Whether the saved or default level was non-null. Null for a fixed preset.
    pub learned: Option<bool>,
    pub source: CharacterSkillSource,
    pub alpha_cap: Option<u8>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CharacterSkillSource {
    Preset,
    Saved,
    Default,
}

fn character_row(row: &Row<'_>) -> rusqlite::Result<SavedCharacter> {
    let name: Option<String> = row.get(1)?;
    let stored_size: Option<i64> = row.get(2)?;
    let name_oversize = name.as_ref().map_or(stored_size.is_some(), |name| {
        name.len() > MAX_NAME_BYTES as usize
    });
    let name = name.filter(|_| !name_oversize);
    let alpha_clone_id: Option<i64> = row.get(3)?;
    // Character.name appends an Alpha suffix for any truthy clone ID.
    let preset = if alpha_clone_id.unwrap_or(0) == 0 {
        name.as_deref().and_then(CharacterPreset::for_name)
    } else {
        None
    };
    Ok(SavedCharacter {
        character_id: row.get(0)?,
        name,
        name_oversize,
        preset,
        alpha_clone_id,
    })
}

pub(super) fn requested_skills(
    ids: Vec<TypeId>,
    catalog: &BrowseIndex,
    language: super::GameDataLanguage,
) -> Result<Vec<(TypeId, Arc<str>)>, Issue> {
    if ids.len() > MAX_SKILL_DETAILS {
        return Err(Issue::new(
            "resource_limit",
            "skill_type_ids",
            "Supply at most 64 skill type IDs.",
            false,
        ));
    }
    ids.into_iter()
        .enumerate()
        .map(|(index, id)| {
            let item = catalog.item(id).filter(|item| item.category_id == 16);
            item.map(|item| (id, catalog.display_name(item, language)))
                .ok_or_else(|| {
                    Issue::new(
                        "invalid_skill_type",
                        format!("skill_type_ids[{index}]"),
                        "Use a skill type ID from the pinned game catalog.",
                        false,
                    )
                })
        })
        .collect()
}

pub(super) fn preset_character(
    preset: CharacterPreset,
    character: Option<SavedCharacter>,
    requested: Vec<(TypeId, Arc<str>)>,
) -> PyfaCharacter {
    let name = Some(preset.name().to_owned());
    let level = preset.level();
    PyfaCharacter {
        source_state: if character.is_some() {
            "persisted"
        } else {
            "preset"
        },
        name,
        character,
        preset: Some(preset),
        pilot: Pilot {
            default_skill_level: level,
            skill_levels: BTreeMap::new(),
        },
        selection_revision: None,
        esi_links: None,
        implants: None,
        skill_text: None,
        fit_requirements: None,
        alpha_skill_limits_applied: false,
        unresolved_skill_type_ids: Vec::new(),
        skills: requested
            .into_iter()
            .map(|(type_id, name)| CharacterSkill {
                type_id,
                name,
                level,
                uncapped_level: Some(level),
                learned: None,
                source: CharacterSkillSource::Preset,
                alpha_cap: None,
            })
            .collect(),
    }
}

impl Attachment {
    pub(super) fn browse_saved_characters(
        &self,
        request: BrowseSavedCharacters,
    ) -> Result<SavedCharacterPage, Issue> {
        if !(1..=100).contains(&request.limit) {
            return Err(Issue::new(
                "invalid_page",
                "limit",
                "Use a limit from 1 to 100.",
                false,
            ));
        }
        self.read_snapshot(|db| {
            let mut items = Vec::new();
            if request.after_id != Some(i64::MAX) {
                let first_id = request.after_id.map_or(i64::MIN, |id| id + 1);
                let sql = format!(
                    "SELECT {NAME_COLUMNS} FROM characters WHERE ID>=?1 ORDER BY ID LIMIT ?3"
                );
                let mut query = db.prepare(&sql).map_err(db_error)?;
                let rows = query
                    .query_map(
                        params![first_id, MAX_NAME_BYTES, request.limit as i64 + 1],
                        character_row,
                    )
                    .map_err(db_error)?;
                for row in rows {
                    items.push(row.map_err(db_error)?);
                }
            }
            let mut next_after_id = None;
            if items.len() > request.limit {
                items.pop();
                next_after_id = items.last().map(|character| character.character_id);
            }
            Ok(SavedCharacterPage {
                source_state: "persisted",
                items,
                next_after_id,
            })
        })
    }

    pub(super) fn inspect_saved_character(
        &self,
        character_id: i64,
        include_implants: bool,
        requested: Vec<(TypeId, Arc<str>)>,
        index: &SkillIndex,
        options: CharacterInspectionOptions<'_>,
    ) -> Result<(PyfaCharacter, Option<f64>), Issue> {
        let snapshot = self.read_snapshot(|db| {
            check_inspection_cancelled(options.cancellation)?;
            if let Some(token) = options.cancellation.cloned() {
                db.progress_handler(1000, Some(move || token.is_cancelled()))
                    .map_err(db_error)?;
            }
            let security_column = if options.include_security_status {
                "secStatus"
            } else {
                "NULL"
            };
            let sql = format!(
                "SELECT {NAME_COLUMNS}, defaultLevel, {security_column} FROM characters WHERE ID=?1"
            );
            let (character, saved_default, stored_security) = db
                .query_row(&sql, params![character_id, MAX_NAME_BYTES], |row| {
                    Ok((
                        character_row(row)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, Option<f64>>(5),
                    ))
                })
                .optional()
                .map_err(db_error)?
                .ok_or_else(|| {
                    Issue::new(
                        "character_not_found",
                        "character_id",
                        "The character is absent from this profile. Use browse_saved_characters.",
                        false,
                    )
                })?;
            let stored_security = CharacterSecurityStatus::stored(stored_security)?;
            let mut saved_levels = BTreeMap::new();
            let mut unresolved = Vec::new();
            if character.preset.is_none() {
                visit_pilot_skills(db, character_id, None, |id, level| {
                    if index.contains(id) {
                        saved_levels.insert(id, level);
                    } else {
                        unresolved.push(id);
                    }
                })?;
            }
            let implants = include_implants
                .then(|| read_saved_implants(db, character_id))
                .transpose()?;
            let esi_links = options
                .include_esi_links
                .then(|| {
                    super::character_links::read(db, character_id, None).map(|(links, _)| links)
                })
                .transpose()?;
            let selection_revision = options
                .include_selection_revision
                .then(|| super::profile_storage::character_selection_revision(db, character_id))
                .transpose()?;
            Ok((
                character,
                saved_default,
                saved_levels,
                unresolved,
                implants,
                selection_revision,
                esi_links,
                stored_security,
            ))
        });
        check_inspection_cancelled(options.cancellation)?;
        let (
            character,
            saved_default,
            saved_levels,
            unresolved_skill_type_ids,
            implants,
            selection_revision,
            esi_links,
            stored_security,
        ) = snapshot?;
        if let Some(preset) = character.preset {
            let mut result = preset_character(preset, Some(character), requested);
            result.implants = implants;
            result.esi_links = esi_links;
            result.selection_revision = selection_revision;
            return Ok((result, stored_security));
        }

        let default = level(saved_default, "pilot.default_skill_level")?;
        let saved_default = saved_default.map(|_| default);
        let caps = character
            .alpha_clone_id
            .filter(|&id| id != 0)
            .and_then(|id| index.alpha_clone(id));
        let pilot = effective_saved_pilot(index, &saved_levels, saved_default, caps);
        let skills = requested
            .into_iter()
            .map(|(type_id, name)| {
                let saved = saved_levels.get(&type_id);
                let uncapped_level = saved.copied().unwrap_or(saved_default);
                CharacterSkill {
                    type_id,
                    name,
                    level: pilot
                        .skill_levels
                        .get(&type_id)
                        .copied()
                        .unwrap_or(pilot.default_skill_level),
                    uncapped_level,
                    learned: Some(uncapped_level.is_some()),
                    source: if saved.is_some() {
                        CharacterSkillSource::Saved
                    } else {
                        CharacterSkillSource::Default
                    },
                    alpha_cap: caps.map(|caps| caps.get(&type_id).copied().unwrap_or(0)),
                }
            })
            .collect();
        let result = PyfaCharacter {
            source_state: "persisted",
            name: character.name.clone(),
            character: Some(character),
            preset: None,
            pilot,
            selection_revision,
            esi_links,
            implants,
            skill_text: None,
            fit_requirements: None,
            alpha_skill_limits_applied: caps.is_some(),
            unresolved_skill_type_ids,
            skills,
        };
        Ok((result, stored_security))
    }
}

pub(super) fn effective_saved_pilot(
    index: &SkillIndex,
    saved_levels: &BTreeMap<TypeId, Option<u8>>,
    saved_default: Option<u8>,
    caps: Option<&HashMap<TypeId, u8>>,
) -> Pilot {
    if let Some(caps) = caps {
        Pilot {
            default_skill_level: 0,
            skill_levels: caps
                .iter()
                .filter_map(|(&id, &cap)| {
                    let effective = saved_levels
                        .get(&id)
                        .copied()
                        .unwrap_or(saved_default)
                        .unwrap_or(0)
                        .min(cap);
                    (effective != 0).then_some((id, effective))
                })
                .collect(),
        }
    } else {
        let default = saved_default.unwrap_or(0);
        Pilot {
            default_skill_level: default,
            skill_levels: saved_levels
                .iter()
                .filter_map(|(&id, &level)| {
                    let effective = level.unwrap_or(0);
                    (effective != default && index.contains(id)).then_some((id, effective))
                })
                .collect(),
        }
    }
}

pub(super) fn read_saved_implants(
    db: &rusqlite::Connection,
    character_id: i64,
) -> Result<Vec<SavedCharacterImplant>, Issue> {
    let mut query = db
        .prepare(
            "SELECT links.implantID, implants.itemID, implants.active
         FROM charImplants AS links LEFT JOIN implants ON implants.ID=links.implantID
         WHERE links.charID=?1 ORDER BY links.implantID LIMIT ?2",
        )
        .map_err(db_error)?;
    let rows = query
        .query_map(params![character_id, MAX_SAVED_IMPLANTS + 1], |row| {
            Ok(SavedCharacterImplant {
                implant_id: row.get(0)?,
                type_id: row.get(1)?,
                active: row.get(2)?,
            })
        })
        .map_err(db_error)?;
    let implants = rows.collect::<Result<Vec<_>, _>>().map_err(db_error)?;
    if implants.len() as i64 > MAX_SAVED_IMPLANTS {
        return Err(Issue::new(
            "resource_limit",
            "implants",
            "Character inspection supports up to 64 saved implant rows.",
            false,
        ));
    }
    Ok(implants)
}
