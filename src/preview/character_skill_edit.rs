//! Plan an ordered skill edit on a committed local Pyfa character.
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::Arc,
};

use rusqlite::{Connection, OptionalExtension, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Issue, Preview,
    characters::{CharacterPreset, effective_saved_pilot},
    content_hash,
    preferences::value,
    profile_settings::{EOS, STRICT_SKILL_LEVELS, Value, read_primitive_settings},
    profile_storage::{
        db_error, level,
        managed_save::{
            character_skill_raw_revision, check_character_skill_schema, inspect_profile_generation,
            validate_operation_id,
        },
        visit_pilot_skills,
    },
    skill_text::{SkillIndex, SkillLevels},
};
use crate::{Pilot, TypeId};

const MAX_CHANGES: usize = 64;

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(extend("type" = "object"))]
pub enum EditSavedCharacterSkills {
    Preview {
        profile: u64,
        character_id: i64,
        /// Apply 1 through 64 edits in array order as in the Pyfa editor.
        changes: Vec<CharacterSkillEdit>,
    },
    Commit {
        profile: u64,
        character_id: i64,
        changes: Vec<CharacterSkillEdit>,
        /// From the managed offline attachment.
        profile_generation: String,
        /// A unique ID for this write. Reuse it for an identical retry.
        operation_id: String,
        /// The character_revision returned by the same preview.
        expected_character_revision: String,
    },
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CharacterSkillEdit {
    pub type_id: TypeId,
    /// Give 0 through 5, or null for Not learned.
    pub level: CharacterSkillLevel,
}

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum CharacterSkillLevel {
    Numeric(#[schemars(range(max = 5))] u8),
    Unlearned,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CharacterSkillEditOutcome {
    Preview,
    Committed,
    Unchanged,
}

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
pub struct EditedCharacterSkills {
    pub character_id: i64,
    pub outcome: CharacterSkillEditOutcome,
    /// Preimage token for the selected character, ordered changes and Strict Skill Levels.
    pub character_revision: String,
    pub strict_skill_levels: bool,
    /// Saved rows changed by one or more choices, including prerequisites and strict clearing.
    pub changes: Vec<ChangedCharacterSkill>,
    /// Effective levels for supported local fit evaluations.
    pub pilot: Pilot,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<CharacterSkillEditReceipt>,
}

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
pub struct ChangedCharacterSkill {
    pub type_id: TypeId,
    pub before: StoredCharacterSkillLevel,
    pub after: StoredCharacterSkillLevel,
    /// True when a later choice restored the original level of this existing row.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resaved: bool,
}

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
pub struct StoredCharacterSkillLevel {
    pub source: SavedSkillSource,
    /// Nullable raw saved level, or the character's default when no row exists.
    pub level: Option<u8>,
}

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SavedSkillSource {
    Default,
    Saved,
}

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
pub struct CharacterSkillEditReceipt {
    pub operation_id: String,
    pub profile_generation: String,
    pub backup_id: String,
    pub backup_sha256: String,
}

#[derive(Clone, Copy)]
pub(super) struct SkillEditRequest<'a> {
    pub generation: &'a str,
    pub character_id: i64,
    pub changes: &'a [CharacterSkillEdit],
}

#[derive(Clone, Copy)]
pub(super) enum SkillSource<'a> {
    Manual(&'a [CharacterSkillEdit]),
    Refresh {
        eve_character_id: i64,
        prepared: Option<&'a super::PreparedSkillRefresh>,
    },
}

pub(super) struct SkillEditCommit<'a> {
    pub generation: &'a str,
    pub character_id: i64,
    pub source: SkillSource<'a>,
    pub expected_revision: &'a str,
    pub operation_id: &'a str,
}

#[derive(Clone)]
pub(super) struct SkillEditPlan {
    pub result: EditedCharacterSkills,
    pub refresh: Option<super::SkillRefresh>,
    pub stored: BTreeMap<TypeId, Option<u8>>,
    pub raw_preimage: String,
    /// True when the row received a modification stamp, even if also inserted.
    pub writes: BTreeMap<TypeId, bool>,
}

struct SavedSkillLevels<'a> {
    default: Option<u8>,
    caps: Option<&'a HashMap<TypeId, u8>>,
    stored: BTreeMap<TypeId, Option<u8>>,
    before_step: BTreeMap<TypeId, Option<Option<u8>>>,
}

impl SkillLevels for SavedSkillLevels<'_> {
    fn current(&self, id: TypeId) -> u8 {
        let trained = self
            .stored
            .get(&id)
            .copied()
            .unwrap_or(self.default)
            .unwrap_or(0);
        // Pyfa compares effective levels for direct choices and prerequisites,
        // but saves the requested training even when it exceeds the Alpha cap.
        self.caps.map_or(trained, |caps| {
            trained.min(caps.get(&id).copied().unwrap_or(0))
        })
    }

    fn set_level(&mut self, id: TypeId, level: Option<u8>) {
        let previous = self.stored.insert(id, level);
        self.before_step.entry(id).or_insert(previous);
    }
}

impl SavedSkillLevels<'_> {
    fn record_step(&mut self, writes: &mut BTreeMap<TypeId, bool>) {
        for (id, previous) in std::mem::take(&mut self.before_step) {
            if previous != Some(self.stored[&id]) {
                // A direct choice commits once. A later choice can update a row
                // inserted in this request or return an existing row to its start.
                writes
                    .entry(id)
                    .and_modify(|modified| *modified = true)
                    .or_insert(previous.is_some());
            }
        }
    }
}

pub(super) fn apply_choice(
    levels: &mut impl SkillLevels,
    change: &CharacterSkillEdit,
    strict: bool,
    index: &SkillIndex,
    work: &mut usize,
    field: &str,
) -> Result<bool, Issue> {
    let level = match change.level {
        CharacterSkillLevel::Numeric(level) => Some(level),
        CharacterSkillLevel::Unlearned => None,
    };
    index
        .change_level(levels, change.type_id, level, strict, work)
        .map_err(|issue| Issue::new("invalid_skill_changes", field, issue.detail, false))
}

impl Preview {
    pub(super) fn skill_permit(&self) -> Result<tokio::sync::OwnedSemaphorePermit, Issue> {
        self.library_imports
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                Issue::new(
                    "profile_busy",
                    "profile",
                    "Other library operations are running. Retry shortly.",
                    true,
                )
            })
    }

    pub async fn edit_saved_character_skills(
        self: &Arc<Self>,
        request: EditSavedCharacterSkills,
        cancellation: &CancellationToken,
    ) -> Result<EditedCharacterSkills, Issue> {
        check_cancelled(cancellation)?;
        let (profile, changes) = match &request {
            EditSavedCharacterSkills::Preview {
                profile, changes, ..
            }
            | EditSavedCharacterSkills::Commit {
                profile, changes, ..
            } => (*profile, changes),
        };
        check_changes(changes, &self.skill_index, "changes")?;
        let attachment = self.profiles()?.get(profile)?;
        let coordinator = match &request {
            EditSavedCharacterSkills::Preview { .. } => None,
            EditSavedCharacterSkills::Commit { operation_id, .. } => {
                validate_operation_id(operation_id)?;
                Some(
                    self.offline_registration_for(&attachment)?
                        .coordinator
                        .clone(),
                )
            }
        };
        let permit = self.skill_permit()?;
        let preview = self.clone();
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match request {
                EditSavedCharacterSkills::Preview {
                    character_id,
                    changes,
                    ..
                } => attachment.read_snapshot(|db| {
                    let directory = attachment.directory_checked()?;
                    let generation = inspect_profile_generation(directory)?;
                    let strict = strict_levels(directory)?;
                    check_character_skill_schema(db)?;
                    let plan = plan_edit(
                        db,
                        SkillEditRequest {
                            generation: &generation,
                            character_id,
                            changes: &changes,
                        },
                        None,
                        strict,
                        &preview.skill_index,
                        &cancellation,
                    )?;
                    check_strict_levels(directory, strict, character_conflict)?;
                    Ok(plan.result)
                }),
                EditSavedCharacterSkills::Commit {
                    character_id,
                    changes,
                    profile_generation,
                    operation_id,
                    expected_character_revision,
                    ..
                } => coordinator
                    .expect("commit resolved its registration")
                    .edit_character_skills(
                        SkillEditCommit {
                            generation: &profile_generation,
                            character_id,
                            source: SkillSource::Manual(&changes),
                            expected_revision: &expected_character_revision,
                            operation_id: &operation_id,
                        },
                        &preview.skill_index,
                        &cancellation,
                    )
                    .map(|(result, _)| result),
            }
        })
        .await
        .map_err(super::offline_mcp::join_error)?
    }
}

pub(super) fn check_changes(
    changes: &[CharacterSkillEdit],
    index: &SkillIndex,
    field: &str,
) -> Result<(), Issue> {
    if changes.is_empty() || changes.len() > MAX_CHANGES {
        return Err(Issue::new(
            "resource_limit",
            field,
            "Supply 1 through 64 ordered skill edits.",
            false,
        ));
    }
    for (position, change) in changes.iter().enumerate() {
        if !index.contains(change.type_id) {
            return Err(Issue::new(
                "invalid_skill_type",
                format!("{field}[{position}].type_id"),
                "Use a skill type ID from the pinned game catalog.",
                false,
            ));
        }
        if matches!(change.level, CharacterSkillLevel::Numeric(level) if level > 5) {
            return Err(Issue::new(
                "invalid_skill_level",
                format!("{field}[{position}].level"),
                "Use a level from 0 through 5, or null for Not learned.",
                false,
            ));
        }
    }
    Ok(())
}

pub(super) fn strict_levels(directory: &Path) -> Result<bool, Issue> {
    let (_, settings) = read_primitive_settings(directory, EOS, false)?;
    value(
        &settings,
        EOS,
        STRICT_SKILL_LEVELS,
        true,
        |setting| match setting {
            Value::Bool(value) => Some(*value),
            _ => None,
        },
    )
    .map(|setting| setting.value)
}

pub(super) fn check_strict_levels(
    directory: &Path,
    expected: bool,
    conflict: fn() -> Issue,
) -> Result<(), Issue> {
    if strict_levels(directory)? != expected {
        return Err(conflict());
    }
    Ok(())
}

pub(super) fn plan_edit(
    db: &Connection,
    request: SkillEditRequest<'_>,
    expected: Option<&str>,
    strict: bool,
    index: &SkillIndex,
    cancellation: &CancellationToken,
) -> Result<SkillEditPlan, Issue> {
    let id = request.character_id;
    check_cancelled(cancellation)?;
    let raw_preimage = character_skill_raw_revision(db, id)?;
    let character_revision = format!(
        "{:x}",
        content_hash(
            &(
                request.generation,
                id,
                request.changes,
                strict,
                &raw_preimage
            ),
            "character_revision"
        )?
    );
    if expected.is_some_and(|value| value != character_revision) {
        return Err(character_conflict());
    }
    let (name, default_level, alpha, owner, linked): (Option<String>, Option<i64>, Option<i64>, Option<i64>, bool) = db.query_row(
        "SELECT CASE WHEN octet_length(name)<=2048 THEN name END, defaultLevel, alphaCloneID, ownerID,
                EXISTS(SELECT 1 FROM ssoCharacterMap WHERE characterID=characters.ID)
           FROM characters WHERE ID=?1",
        params![id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    ).optional().map_err(db_error)?.ok_or_else(|| {
        Issue::new("character_not_found", "character_id", "The character is absent. Use browse_saved_characters to select a saved ID.", false)
    })?;
    let alpha = alpha.filter(|&clone| clone != 0);
    let caps = alpha.and_then(|clone| index.alpha_clone(clone));
    if id <= 0
        || name
            .as_ref()
            .is_none_or(|name| name.len() > 1024 || CharacterPreset::for_name(name).is_some())
        || (alpha.is_some() && caps.is_none())
        || owner.is_some()
        || linked
    {
        return Err(Issue::new(
            "unsupported_character_skill_edit",
            "character_id",
            "Select a named local Omega or recognized Alpha character without a Pyfa owner or EVE account link.",
            false,
        ));
    }
    let default = default_level
        .map(|value| level(Some(value), "character.default_level"))
        .transpose()?;
    let before = read_levels(db, id)?;
    let mut levels = SavedSkillLevels {
        default,
        caps,
        stored: before.clone(),
        before_step: BTreeMap::new(),
    };
    let mut work = 0;
    let mut learned_defaults = default;
    let mut writes = BTreeMap::new();
    for change in request.changes {
        check_cancelled(cancellation)?;
        let save = apply_choice(&mut levels, change, strict, index, &mut work, "changes")?;
        if save {
            // Pyfa flushes absent learned defaults with its first direct edit.
            if let Some(default) = learned_defaults.take() {
                for id in index.all_skills() {
                    if let std::collections::btree_map::Entry::Vacant(slot) =
                        levels.stored.entry(id)
                    {
                        slot.insert(Some(default));
                        levels.before_step.insert(id, None);
                    }
                }
            }
            levels.record_step(&mut writes);
        }
    }
    let pilot = effective_saved_pilot(index, &levels.stored, default, caps);
    let changes = changed_skills(&before, &levels.stored, default, &writes);
    check_cancelled(cancellation)?;
    Ok(SkillEditPlan {
        result: EditedCharacterSkills {
            character_id: id,
            outcome: if changes.is_empty() {
                CharacterSkillEditOutcome::Unchanged
            } else {
                CharacterSkillEditOutcome::Preview
            },
            character_revision,
            strict_skill_levels: strict,
            changes,
            pilot,
            receipt: None,
        },
        refresh: None,
        stored: levels.stored,
        raw_preimage,
        writes,
    })
}

pub(super) fn changed_skills(
    before: &BTreeMap<TypeId, Option<u8>>,
    stored: &BTreeMap<TypeId, Option<u8>>,
    default: Option<u8>,
    writes: &BTreeMap<TypeId, bool>,
) -> Vec<ChangedCharacterSkill> {
    let mut changes = Vec::with_capacity(writes.len());
    for &type_id in writes.keys() {
        let after = stored[&type_id];
        let previous = before.get(&type_id).copied();
        changes.push(ChangedCharacterSkill {
            type_id,
            before: StoredCharacterSkillLevel {
                source: if previous.is_some() {
                    SavedSkillSource::Saved
                } else {
                    SavedSkillSource::Default
                },
                level: previous.unwrap_or(default),
            },
            after: StoredCharacterSkillLevel {
                source: SavedSkillSource::Saved,
                level: after,
            },
            resaved: previous == Some(after),
        });
    }
    changes
}

pub(super) fn read_levels(db: &Connection, id: i64) -> Result<BTreeMap<TypeId, Option<u8>>, Issue> {
    let mut stored = BTreeMap::new();
    visit_pilot_skills(db, id, None, |id, level| {
        stored.insert(id, level);
    })?;
    Ok(stored)
}

pub(super) fn character_conflict() -> Issue {
    Issue::new(
        "character_conflict",
        "expected_character_revision",
        "The character, strict preference or ordered skill edits changed. Preview the changes again.",
        false,
    )
}

pub(super) fn check_cancelled(token: &CancellationToken) -> Result<(), Issue> {
    if token.is_cancelled() {
        return Err(Issue::new(
            "cancelled",
            "profile",
            "The character skill edit was cancelled.",
            true,
        ));
    }
    Ok(())
}
