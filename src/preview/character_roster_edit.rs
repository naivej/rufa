//! Plan changes to the saved Pyfa character roster by ID.
use std::{collections::BTreeMap, sync::Arc};

use rusqlite::{Connection, OptionalExtension};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::{
    Issue, Preview,
    character_skill_edit::{
        CharacterSkillEdit, CharacterSkillEditOutcome, CharacterSkillEditReceipt, apply_choice,
        check_changes, check_strict_levels, read_levels, strict_levels,
    },
    characters::{
        CharacterPreset, CharacterSecurityStatus, check_inspection_cancelled, effective_saved_pilot,
    },
    content_hash,
    profile_storage::{
        db_error, level,
        managed_save::{
            character_roster_raw_revision, check_character_implant_edit_schema,
            check_character_roster_schema, inspect_profile_generation, next_character_implant_id,
            plan_character_implant_change, plan_link, read_deletion_implant_ids,
            validate_operation_id,
        },
        visit_pilot_skills,
    },
    skill_text::{SkillIndex, SkillLevels},
};
use crate::{Pilot, TypeId};

mod evemon;
pub use evemon::{
    ImportSummary as EvemonImportSummary, SkipReason as EvemonSkipReason,
    SkippedSkill as EvemonSkippedSkill,
};

const MAX_NAME_BYTES: usize = 128;
const MAX_FIT_DEPENDENCIES: usize = 64;
pub(super) const UNSUPPORTED: &str = "unsupported_character_roster_edit";

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(extend("type" = "object"))]
pub enum EditSavedCharacterRoster {
    Preview {
        profile: u64,
        edit: CharacterRosterEdit,
    },
    Commit {
        profile: u64,
        edit: CharacterRosterEdit,
        profile_generation: String,
        operation_id: String,
        expected_roster_revision: String,
    },
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CharacterRosterEdit {
    Create {
        /// Defaults to New Character.
        name: Option<String>,
    },
    /// Import one EVEMon character sheet as a new local Omega pilot.
    ImportEvemon {
        /// Decoded XML text, up to 192 KiB with at most 1,024 skill elements.
        xml: String,
    },
    Copy {
        source: CharacterRosterSource,
        /// Defaults to Pyfa's service copy name or its Save As suggestion for pending changes.
        name: Option<String>,
        /// Stage up to 64 ordered choices on a local Omega pilot before Save As.
        #[serde(default)]
        changes: Vec<CharacterSkillEdit>,
    },
    Rename {
        character_id: i64,
        name: String,
    },
    SetClone {
        /// The saved ID of an unlinked local pilot.
        character_id: i64,
        clone: CharacterClone,
    },
    SetSecurityStatus {
        /// The saved ID of a local pilot without an owner or account link.
        character_id: i64,
        /// Character Editor value, from -10 through 5. Only the display is rounded.
        #[schemars(range(min = -10, max = 5))]
        value: f64,
    },
    /// Associate an existing Pyfa account. This never fetches skills or signs in.
    LinkEsi {
        character_id: i64,
        /// Tranquility character previously saved by the player in Pyfa.
        eve_character_id: i64,
        /// Required when replacing a different linked character for that installation.
        replace_eve_character_id: Option<i64>,
    },
    /// Remove just this saved EVE association, leaving both characters and training intact.
    UnlinkEsi {
        character_id: i64,
        eve_character_id: i64,
    },
    AddImplant {
        character_id: i64,
        /// Rogue Navigation NN-603 (13237) or High-grade Crystal Alpha (20121).
        type_id: TypeId,
    },
    RemoveImplant {
        character_id: i64,
        /// The saved physical row ID from inspect_pyfa_character with include_implants enabled.
        implant_id: i64,
    },
    Delete {
        character_id: i64,
    },
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CharacterClone {
    Alpha,
    Omega,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum CharacterRosterSource {
    Saved { character_id: i64 },
    Preset { preset: CharacterPreset },
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct EditedCharacterRoster {
    pub outcome: CharacterSkillEditOutcome,
    /// The saved ID, or null while previewing a new pilot.
    pub character_id: Option<i64>,
    pub name: String,
    pub roster_revision: String,
    pub strict_skill_levels: bool,
    /// Effective skill levels. The local evaluator restricts supported skill overrides.
    pub pilot: Pilot,
    /// Accepted training, skipped sheet rows and character status on an EVEMon import.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evemon_import: Option<EvemonImportSummary>,
    /// Raw saved and proposed clone IDs for a clone switch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clone_change: Option<CharacterCloneChange>,
    /// The stored and proposed security status and the fits that inherit it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security_change: Option<CharacterSecurityChange>,
    /// The saved and proposed physical rows for a character implant edit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implant_change: Option<CharacterImplantChange>,
    /// The saved association before and after this edit, for the selected Pyfa installation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub esi_link_change: Option<EsiLinkChange>,
    /// The selected pilot and its saved dependencies before deletion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deletion: Option<CharacterDeletion>,
    /// Verification of the original committed ID, including on historical retries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_character_state: Option<SavedCharacterState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<CharacterSkillEditReceipt>,
}

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
pub struct EsiLinkChange {
    pub before: Option<super::SavedEsiLink>,
    pub after: Option<super::SavedEsiLink>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct CharacterCloneChange {
    /// The currently saved clone ID from the preview or original commit.
    pub before_alpha_clone_id: Option<i64>,
    /// The proposed clone ID. Null selects Omega.
    pub after_alpha_clone_id: Option<i64>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct CharacterSecurityChange {
    pub before: CharacterSecurityStatus,
    pub after: CharacterSecurityStatus,
    /// Up to 64 assigned fits without an override, in ID order at preview or original commit.
    pub inheriting_fit_ids: Vec<i64>,
    /// Additional saved fits inherit this status beyond the listed IDs.
    pub more_inheriting_fit_ids: bool,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct CharacterImplantChange {
    /// The Pyfa implant slot number.
    pub slot: i64,
    /// The replaced or removed physical implant, if the slot was occupied.
    pub before: Option<CharacterRosterImplant>,
    /// The added implant, if the slot becomes occupied.
    pub after: Option<CharacterRosterImplant>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct CharacterRosterImplant {
    /// Null for a prospective row in a preview. A commit gives the saved ID.
    pub implant_id: Option<i64>,
    pub type_id: TypeId,
    pub active: bool,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct CharacterDeletion {
    /// Up to 64 saved fit IDs referencing this pilot, in ascending order.
    pub fit_ids: Vec<i64>,
    /// More fits reference this pilot. Preview again after reassigning the returned fits.
    pub more_fit_ids: bool,
    /// The raw saved clone ID. Null and zero represent Omega.
    pub alpha_clone_id: Option<i64>,
    /// Saved physical implant IDs removed with the pilot.
    pub implant_ids: Vec<i64>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SavedCharacterState {
    Verified,
    Changed,
    Missing,
    /// The deleted character and its saved references are still absent.
    Deleted,
}

pub(super) struct RosterEditCommit<'a> {
    pub edit: &'a CharacterRosterEdit,
    pub generation: &'a str,
    pub operation_id: &'a str,
    pub expected_revision: &'a str,
}

pub(super) struct RosterPlan {
    pub result: EditedCharacterRoster,
    pub stored: BTreeMap<TypeId, Option<u8>>,
    pub source: Option<(i64, String)>,
    pub preset: Option<CharacterPreset>,
    pub implant_insert_id: Option<i64>,
    pub security_fit_revision: Option<[u8; 32]>,
    pub link_installation: Option<[u8; 32]>,
    dirty_source: Option<(i64, String)>,
    /// The Character Editor makes a clean copy before renaming it.
    pub copied_then_renamed: bool,
}

impl RosterPlan {
    pub(super) fn target_name_taken(&self, db: &Connection) -> Result<bool, Issue> {
        // Import Character File always creates a new ID, even for the same sheet name.
        if self.result.evemon_import.is_some()
            || self.result.deletion.is_some()
            || self.result.clone_change.is_some()
            || self.result.security_change.is_some()
            || self.result.esi_link_change.is_some()
            || self.result.implant_change.is_some()
        {
            return Ok(false);
        }
        let name = &self.result.name;
        if self
            .dirty_source
            .as_ref()
            .is_some_and(|(_, display)| display == name)
        {
            return Ok(true);
        }
        let alpha_base = name.strip_suffix(" (α)");
        let dirty_source_id = self.dirty_source.as_ref().map(|(id, _)| *id);
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM characters WHERE ID IS NOT ?3
             AND ((COALESCE(alphaCloneID, 0)=0 AND name COLLATE BINARY=?1)
                 OR (alphaCloneID<>0 AND name COLLATE BINARY=?2)))",
            rusqlite::params![name, alpha_base, dirty_source_id],
            |row| row.get(0),
        )
        .map_err(db_error)
    }
}

struct LocalCharacter {
    name: String,
    default: Option<u8>,
    alpha_clone_id: Option<i64>,
}

// Each choice uses the source's default until Save As. The created pilot has
// independent rows and a NULL default, as in Character.__deepcopy__.
struct BranchLevels {
    default: Option<u8>,
    stored: BTreeMap<TypeId, Option<u8>>,
}

impl SkillLevels for BranchLevels {
    fn current(&self, id: TypeId) -> u8 {
        self.stored
            .get(&id)
            .copied()
            .unwrap_or(self.default)
            .unwrap_or(0)
    }

    fn set_level(&mut self, id: TypeId, level: Option<u8>) {
        self.stored.insert(id, level);
    }
}

impl Preview {
    pub async fn edit_saved_character_roster(
        self: &Arc<Self>,
        request: EditSavedCharacterRoster,
        cancellation: &CancellationToken,
    ) -> Result<EditedCharacterRoster, Issue> {
        check_inspection_cancelled(Some(cancellation))?;
        let (profile, edit) = match &request {
            EditSavedCharacterRoster::Preview { profile, edit }
            | EditSavedCharacterRoster::Commit { profile, edit, .. } => (*profile, edit),
        };
        if let CharacterRosterEdit::Copy { changes, .. } = edit
            && !changes.is_empty()
        {
            check_changes(changes, &self.skill_index, "edit.changes")?;
        }
        let attachment = self.profiles()?.get(profile)?;
        let coordinator = match &request {
            EditSavedCharacterRoster::Preview { .. } => None,
            EditSavedCharacterRoster::Commit {
                operation_id,
                expected_roster_revision,
                ..
            } => {
                validate_operation_id(operation_id)?;
                if expected_roster_revision.len() != 64 {
                    return Err(roster_conflict());
                }
                Some(
                    self.offline_registration_for(&attachment)?
                        .coordinator
                        .clone(),
                )
            }
        };
        let permit = self
            .library_imports
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                Issue::new(
                    "profile_busy",
                    "profile",
                    "Other library operations are running. Retry shortly.",
                    true,
                )
            })?;
        let preview = self.clone();
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match request {
                EditSavedCharacterRoster::Preview { edit, .. } => attachment.read_snapshot(|db| {
                    let directory = attachment.directory_checked()?;
                    let generation = inspect_profile_generation(directory)?;
                    let strict = strict_levels(directory)?;
                    check_character_roster_schema(db, &edit)?;
                    let plan = plan_roster(
                        db,
                        &edit,
                        &generation,
                        None,
                        strict,
                        &preview,
                        &cancellation,
                    )?;
                    check_strict_levels(directory, strict, roster_conflict)?;
                    Ok(plan.result)
                }),
                EditSavedCharacterRoster::Commit {
                    edit,
                    profile_generation,
                    operation_id,
                    expected_roster_revision,
                    ..
                } => coordinator
                    .expect("commit resolved its registration")
                    .edit_character_roster(
                        RosterEditCommit {
                            edit: &edit,
                            generation: &profile_generation,
                            operation_id: &operation_id,
                            expected_revision: &expected_roster_revision,
                        },
                        &preview,
                        &cancellation,
                    ),
            }
        })
        .await
        .map_err(super::offline_mcp::join_error)?
    }
}

pub(super) fn plan_roster(
    db: &Connection,
    edit: &CharacterRosterEdit,
    generation: &str,
    expected_revision: Option<&str>,
    strict: bool,
    preview: &Preview,
    cancellation: &CancellationToken,
) -> Result<RosterPlan, Issue> {
    let plan = || {
        plan_roster_edit(
            db,
            edit,
            generation,
            expected_revision,
            strict,
            preview,
            cancellation,
        )
    };
    if matches!(
        edit,
        CharacterRosterEdit::Delete { .. }
            | CharacterRosterEdit::ImportEvemon { .. }
            | CharacterRosterEdit::SetClone { .. }
            | CharacterRosterEdit::SetSecurityStatus { .. }
            | CharacterRosterEdit::AddImplant { .. }
            | CharacterRosterEdit::LinkEsi { .. }
            | CharacterRosterEdit::UnlinkEsi { .. }
            | CharacterRosterEdit::RemoveImplant { .. }
    ) {
        with_roster_cancellation(db, cancellation, plan)
    } else {
        plan()
    }
}

fn plan_roster_edit(
    db: &Connection,
    edit: &CharacterRosterEdit,
    generation: &str,
    expected_revision: Option<&str>,
    strict: bool,
    preview: &Preview,
    cancellation: &CancellationToken,
) -> Result<RosterPlan, Issue> {
    check_inspection_cancelled(Some(cancellation))?;
    let index = &preview.skill_index;
    let (source_id, preset) = match edit {
        CharacterRosterEdit::Copy {
            source: CharacterRosterSource::Saved { character_id },
            ..
        }
        | CharacterRosterEdit::Rename { character_id, .. }
        | CharacterRosterEdit::SetClone { character_id, .. }
        | CharacterRosterEdit::SetSecurityStatus { character_id, .. }
        | CharacterRosterEdit::LinkEsi { character_id, .. }
        | CharacterRosterEdit::UnlinkEsi { character_id, .. }
        | CharacterRosterEdit::AddImplant { character_id, .. }
        | CharacterRosterEdit::RemoveImplant { character_id, .. }
        | CharacterRosterEdit::Delete { character_id } => (Some(*character_id), None),
        CharacterRosterEdit::Copy {
            source: CharacterRosterSource::Preset { preset },
            ..
        } => (preset_source_id(db, *preset)?, Some(*preset)),
        _ => (None, None),
    };
    let implant_edit = matches!(
        edit,
        CharacterRosterEdit::AddImplant { .. } | CharacterRosterEdit::RemoveImplant { .. }
    );
    if implant_edit {
        check_character_implant_edit_schema(db)?;
    }
    let implant_insert_id = if matches!(edit, CharacterRosterEdit::AddImplant { .. }) {
        Some(next_character_implant_id(db)?)
    } else {
        None
    };
    let delete_dependencies = match edit {
        CharacterRosterEdit::Delete { character_id } => Some((
            read_deletion_implant_ids(db, *character_id)?,
            saved_fit_dependencies(db, *character_id)?,
        )),
        _ => None,
    };
    let security_fits = if let CharacterRosterEdit::SetSecurityStatus {
        character_id,
        value,
    } = edit
    {
        if !(-10.0..=5.0).contains(value) {
            return Err(Issue::new(
                "invalid_security_status",
                "edit.value",
                "Use a Character Editor security status from -10 through 5.",
                false,
            ));
        }
        Some(inheriting_fits(db, *character_id)?)
    } else {
        None
    };
    let source = source_id
        .map(|id| character_roster_raw_revision(db, id).map(|revision| (id, revision)))
        .transpose()?;
    let proposed_clone_id = if matches!(
        edit,
        CharacterRosterEdit::SetClone {
            clone: CharacterClone::Alpha,
            ..
        }
    ) {
        Some(index.single_alpha_clone_id().ok_or_else(|| {
            Issue::new(
                UNSUPPORTED,
                "edit.clone",
                "Alpha selection requires exactly one positive Alpha clone ID in the game database.",
                false,
            )
        })?)
    } else {
        None
    };
    let preimage = (
        "rufa.character_roster.v1",
        generation,
        edit,
        strict,
        &source,
    );
    let security_fit_revision = security_fits.as_ref().map(|fits| fits.revision);
    let link = plan_link(db, edit, expected_revision.is_some())?;
    let revision = match &delete_dependencies {
        Some((_, fit_ids)) => content_hash(&(preimage, fit_ids), "roster_revision")?,
        None if matches!(edit, CharacterRosterEdit::SetClone { .. }) => {
            content_hash(&(preimage, proposed_clone_id), "roster_revision")?
        }
        None if security_fit_revision.is_some() => {
            content_hash(&(preimage, security_fit_revision), "roster_revision")?
        }
        None if link.is_some() => content_hash(&(preimage, &link), "roster_revision")?,
        None if implant_edit => content_hash(&(preimage, implant_insert_id), "roster_revision")?,
        None => content_hash(&preimage, "roster_revision")?,
    };
    let roster_revision = format!("{revision:x}");
    if expected_revision.is_some_and(|expected| roster_revision != expected) {
        if delete_dependencies.is_some() || security_fits.is_some() {
            return Err(Issue::new(
                "character_conflict",
                "expected_roster_revision",
                "The profile generation, selected pilot, saved fit references, edit or strict preference changed. Preview the roster edit again.",
                false,
            ));
        }
        return Err(roster_conflict());
    }
    let mut outcome = CharacterSkillEditOutcome::Preview;
    let mut character_id = None;
    let mut copied_then_renamed = false;
    let mut dirty_source = None;
    let mut deletion = None;
    let mut clone_change = None;
    let mut security_change = None;
    let mut implant_change = None;
    let (esi_link_change, link_installation) = link.unzip();
    let mut retained_clone = None;
    let mut evemon_import = None;
    let (name, default, stored) = match edit {
        CharacterRosterEdit::Create { name } => (
            explicit_name(name.as_deref().unwrap_or("New Character"))?,
            None,
            index.all_skills().map(|id| (id, None)).collect(),
        ),
        CharacterRosterEdit::ImportEvemon { xml } => {
            let sheet = evemon::parse(xml, index, cancellation)?;
            // The sheet supplies saved levels directly. Editor training would add
            // prerequisites and collapse learned zero into an omitted skill.
            let name = checked_name(sheet.name, MAX_NAME_BYTES).map_err(|mut issue| {
                issue.field = "edit.xml".to_owned();
                issue.detail = format!(
                    "The name including the EVEMon suffix must fit in {MAX_NAME_BYTES} UTF-8 bytes."
                );
                issue
            })?;
            evemon_import = Some(sheet.summary);
            (name, None, sheet.levels)
        }
        CharacterRosterEdit::Copy {
            source: selected,
            name,
            changes,
        } => {
            let (display, stored) = match selected {
                CharacterRosterSource::Preset { preset } => {
                    if !changes.is_empty() {
                        return Err(unsupported_source());
                    }
                    (
                        preset.name().to_owned(),
                        copy_preset(db, *preset, source_id, index)?,
                    )
                }
                CharacterRosterSource::Saved { character_id: id } => {
                    let saved = read_local(db, *id, changes.is_empty())?;
                    let (display, stored) =
                        copy_saved(db, *id, saved, changes, strict, index, cancellation)?;
                    if !changes.is_empty() {
                        dirty_source = Some((*id, format!("{display} *")));
                    }
                    (display, stored)
                }
            };
            let name = if let Some((_, dirty_display)) = &dirty_source {
                match name {
                    Some(name) => explicit_name(name)?,
                    None => checked_name(
                        trim_pyfa_name(&format!("{dirty_display} Copy")).to_owned(),
                        MAX_NAME_BYTES + " * Copy".len(),
                    )?,
                }
            } else {
                let service_name = format!("{display} copy");
                match name {
                    Some(name) => {
                        let name = explicit_name(name)?;
                        copied_then_renamed = name != service_name;
                        name
                    }
                    None => checked_name(service_name, MAX_NAME_BYTES + " copy".len())?,
                }
            };
            (name, None, stored)
        }
        CharacterRosterEdit::Rename {
            character_id: id,
            name,
        } => {
            let name = explicit_name(name)?;
            let saved = read_local(db, *id, false)?;
            character_id = Some(*id);
            if name == saved.name {
                outcome = CharacterSkillEditOutcome::Unchanged;
            }
            (name, saved.default, read_levels(db, *id)?)
        }
        CharacterRosterEdit::SetClone {
            character_id: id, ..
        } => {
            let saved = read_local(db, *id, true)?;
            let before = saved.alpha_clone_id;
            if before.is_some_and(|id| id < 0 || (id != 0 && index.alpha_clone(id).is_none())) {
                return Err(Issue::new(
                    UNSUPPORTED,
                    "edit.character_id",
                    "The saved pilot has an unrecognized Alpha clone ID.",
                    false,
                ));
            }
            if before == proposed_clone_id {
                outcome = CharacterSkillEditOutcome::Unchanged;
            }
            character_id = Some(*id);
            clone_change = Some(CharacterCloneChange {
                before_alpha_clone_id: before,
                after_alpha_clone_id: proposed_clone_id,
            });
            (saved.name, saved.default, read_levels(db, *id)?)
        }
        CharacterRosterEdit::SetSecurityStatus {
            character_id: id, ..
        }
        | CharacterRosterEdit::LinkEsi {
            character_id: id, ..
        }
        | CharacterRosterEdit::UnlinkEsi {
            character_id: id, ..
        }
        | CharacterRosterEdit::AddImplant {
            character_id: id, ..
        }
        | CharacterRosterEdit::RemoveImplant {
            character_id: id, ..
        } => {
            let saved = if esi_link_change.is_some() {
                read_for_link(db, *id)?
            } else {
                read_local(db, *id, true)?
            };
            retained_clone = saved.alpha_clone_id.filter(|&id| id != 0);
            if retained_clone.is_some_and(|id| index.alpha_clone(id).is_none()) {
                return Err(Issue::new(
                    UNSUPPORTED,
                    "edit.character_id",
                    "The saved pilot has an unrecognized Alpha clone ID.",
                    false,
                ));
            }
            character_id = Some(*id);
            if let CharacterRosterEdit::SetSecurityStatus { value, .. } = edit {
                let raw = db
                    .query_row(
                        "SELECT secStatus FROM characters WHERE ID=?1",
                        [id],
                        |row| Ok(row.get(0)),
                    )
                    .map_err(db_error)?;
                let before = CharacterSecurityStatus::stored(raw)?;
                if before == Some(*value) {
                    outcome = CharacterSkillEditOutcome::Unchanged;
                }
                let fits = security_fits.expect("security edit checked fit references");
                security_change = Some(CharacterSecurityChange {
                    before: CharacterSecurityStatus::for_character(before, None),
                    after: CharacterSecurityStatus::for_character(Some(*value), None),
                    inheriting_fit_ids: fits.ids,
                    more_inheriting_fit_ids: fits.more,
                });
            } else if let Some(change) = &esi_link_change {
                if change.before == change.after {
                    outcome = CharacterSkillEditOutcome::Unchanged;
                }
            } else {
                implant_change = Some(plan_character_implant_change(
                    db,
                    edit,
                    *id,
                    implant_insert_id,
                    &preview.browse_index,
                )?);
            }
            (saved.name, saved.default, read_levels(db, *id)?)
        }
        CharacterRosterEdit::Delete { character_id: id } => {
            let saved = read_local(db, *id, true)?;
            character_id = Some(*id);
            let (implant_ids, mut fit_ids) =
                delete_dependencies.expect("deletion planned saved dependencies");
            let more_fit_ids = fit_ids.len() > MAX_FIT_DEPENDENCIES;
            fit_ids.truncate(MAX_FIT_DEPENDENCIES);
            deletion = Some(CharacterDeletion {
                fit_ids,
                more_fit_ids,
                alpha_clone_id: saved.alpha_clone_id,
                implant_ids,
            });
            (saved.name, saved.default, read_levels(db, *id)?)
        }
    };
    let caps = clone_change
        .as_ref()
        .and_then(|change| change.after_alpha_clone_id)
        .or_else(|| deletion.as_ref().and_then(|value| value.alpha_clone_id))
        .or(retained_clone)
        .filter(|&id| id != 0)
        .and_then(|id| index.alpha_clone(id));
    let pilot = effective_saved_pilot(index, &stored, default, caps);
    check_inspection_cancelled(Some(cancellation))?;
    let plan = RosterPlan {
        result: EditedCharacterRoster {
            outcome,
            character_id,
            name,
            roster_revision,
            strict_skill_levels: strict,
            pilot,
            evemon_import,
            clone_change,
            security_change,
            implant_change,
            esi_link_change,
            deletion,
            saved_character_state: None,
            receipt: None,
        },
        stored,
        source,
        preset,
        implant_insert_id,
        security_fit_revision,
        link_installation,
        dirty_source,
        copied_then_renamed,
    };
    if outcome != CharacterSkillEditOutcome::Unchanged && plan.target_name_taken(db)? {
        return Err(Issue::new(
            "character_name_conflict",
            "edit.name",
            "A Pyfa character already displays that name.",
            false,
        ));
    }
    Ok(plan)
}

pub(super) fn with_roster_cancellation<T>(
    db: &Connection,
    cancellation: &CancellationToken,
    run: impl FnOnce() -> Result<T, Issue>,
) -> Result<T, Issue> {
    check_inspection_cancelled(Some(cancellation))?;
    let token = cancellation.clone();
    db.progress_handler(1000, Some(move || token.is_cancelled()))
        .map_err(db_error)?;
    let result = run();
    db.progress_handler(0, None::<fn() -> bool>)
        .map_err(db_error)?;
    check_inspection_cancelled(Some(cancellation))?;
    result
}

pub(super) struct InheritingFits {
    ids: Vec<i64>,
    more: bool,
    pub revision: [u8; 32],
}

pub(super) fn inheriting_fits(db: &Connection, id: i64) -> Result<InheritingFits, Issue> {
    let mut query = db
        .prepare_cached(
            "SELECT ID FROM fits WHERE characterID=?1 AND pilotSecurity IS NULL ORDER BY ID",
        )
        .map_err(db_error)?;
    let mut rows = query.query([id]).map_err(db_error)?;
    let mut ids = Vec::new();
    let mut more = false;
    // Only bound the reply. An override or reassignment beyond it must also invalidate preview.
    let mut hash = Sha256::new();
    while let Some(row) = rows.next().map_err(db_error)? {
        let fit = row.get::<_, i64>(0).map_err(db_error)?;
        hash.update(fit.to_le_bytes());
        if ids.len() < MAX_FIT_DEPENDENCIES {
            ids.push(fit);
        } else {
            more = true;
        }
    }
    Ok(InheritingFits {
        ids,
        more,
        revision: hash.finalize().into(),
    })
}

pub(super) fn saved_fit_dependencies(db: &Connection, id: i64) -> Result<Vec<i64>, Issue> {
    let mut query = db
        .prepare_cached("SELECT ID FROM fits WHERE characterID=?1 ORDER BY ID LIMIT ?2")
        .map_err(db_error)?;
    query
        .query_map(
            rusqlite::params![id, MAX_FIT_DEPENDENCIES as i64 + 1],
            |row| row.get(0),
        )
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)
}

pub(super) fn preset_source_id(
    db: &Connection,
    preset: CharacterPreset,
) -> Result<Option<i64>, Issue> {
    db.query_row(
        "SELECT ID FROM characters WHERE name COLLATE BINARY=?1 ORDER BY ID LIMIT 1",
        [preset.name()],
        |row| row.get(0),
    )
    .optional()
    .map_err(db_error)
}

fn copy_preset(
    db: &Connection,
    preset: CharacterPreset,
    source_id: Option<i64>,
    index: &SkillIndex,
) -> Result<BTreeMap<TypeId, Option<u8>>, Issue> {
    let level = Some(preset.level());
    let mut stored: BTreeMap<_, _> = index.all_skills().map(|id| (id, level)).collect();
    if let Some(id) = source_id {
        let nonstandard: bool = db
            .query_row(
                "SELECT COALESCE(alphaCloneID, 0)<>0 OR ownerID IS NOT NULL
                 OR EXISTS(SELECT 1 FROM ssoCharacterMap WHERE characterID=characters.ID)
             FROM characters WHERE ID=?1",
                [id],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        if nonstandard {
            return Err(unsupported_source());
        }
        // Pyfa's fixed preset getter normalizes even historical skill rows
        // before deepcopy uses their levels. Leave those source rows alone.
        visit_pilot_skills(db, id, level, |id, level| {
            stored.insert(id, level);
        })?;
    }
    Ok(stored)
}

fn copy_saved(
    db: &Connection,
    id: i64,
    saved: LocalCharacter,
    changes: &[CharacterSkillEdit],
    strict: bool,
    index: &SkillIndex,
    cancellation: &CancellationToken,
) -> Result<(String, BTreeMap<TypeId, Option<u8>>), Issue> {
    let mut levels = BranchLevels {
        default: saved.default,
        stored: read_levels(db, id)?,
    };
    for id in index.all_skills() {
        levels.stored.entry(id).or_insert(saved.default);
    }
    if !changes.is_empty() {
        let original = levels.stored.clone();
        let mut work = 0;
        for change in changes {
            check_inspection_cancelled(Some(cancellation))?;
            apply_choice(
                &mut levels,
                change,
                strict,
                index,
                &mut work,
                "edit.changes",
            )?;
        }
        if levels.stored == original {
            return Err(Issue::new(
                "no_pending_skill_changes",
                "edit.changes",
                "The ordered choices leave the original training intact. Omit changes for an ordinary copy.",
                false,
            ));
        }
    }
    let display = if let Some(alpha) = saved.alpha_clone_id.filter(|&id| id != 0) {
        let caps = index.alpha_clone(alpha).ok_or_else(unsupported_source)?;
        for (id, level) in &mut levels.stored {
            *level = level.map(|value| value.min(caps.get(id).copied().unwrap_or(0)));
        }
        format!("{} (α)", saved.name)
    } else {
        saved.name
    };
    Ok((display, levels.stored))
}

fn read_local(db: &Connection, id: i64, allow_alpha: bool) -> Result<LocalCharacter, Issue> {
    read_pilot(db, id, allow_alpha, false)
}

pub(super) fn refresh_defaults(
    db: &Connection,
    id: i64,
) -> Result<(Option<u8>, Option<i64>), Issue> {
    let pilot = read_pilot(db, id, true, true).map_err(|mut issue| {
        if issue.code == UNSUPPORTED {
            return Issue::new(
                "unsupported_character_refresh",
                "character_id",
                "Get Skills requires a named local pilot without an owner. Built-in presets are protected.",
                false,
            );
        }
        issue.field = "character_id".into();
        issue
    })?;
    Ok((pilot.default, pilot.alpha_clone_id.filter(|&id| id != 0)))
}

fn read_for_link(db: &Connection, id: i64) -> Result<LocalCharacter, Issue> {
    read_pilot(db,id,true,true).map_err(|err|if err.code==UNSUPPORTED {
        Issue::new(UNSUPPORTED,"edit.character_id",
            "Only a named local pilot without an owner can change a saved EVE association. Built-in presets are protected.",false)
    } else {err})
}

fn read_pilot(
    db: &Connection,
    id: i64,
    allow_alpha: bool,
    allow_linked: bool,
) -> Result<LocalCharacter, Issue> {
    let (name, default, alpha_clone_id, owned, linked): (Option<String>, Option<i64>, Option<i64>, bool, bool) = db.query_row(
        "SELECT CASE WHEN octet_length(name)<=2048 THEN name END, defaultLevel, alphaCloneID,
                ownerID IS NOT NULL, EXISTS(SELECT 1 FROM ssoCharacterMap WHERE characterID=characters.ID)
         FROM characters WHERE ID=?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    ).optional().map_err(db_error)?.ok_or_else(|| Issue::new(
        "character_not_found", "edit", "Use browse_saved_characters to select an existing saved ID.", false,
    ))?;
    let name = name
        .filter(|name| {
            !name.trim().is_empty()
                && !name.contains('\0')
                && name.len() <= 1024
                && CharacterPreset::for_name(name).is_none()
        })
        .ok_or_else(unsupported_source)?;
    if id <= 0
        || owned
        || (linked && !allow_linked)
        || (!allow_alpha && alpha_clone_id.is_some_and(|id| id != 0))
    {
        return Err(unsupported_source());
    }
    let default = default
        .map(|value| level(Some(value), "character.default_level"))
        .transpose()?;
    Ok(LocalCharacter {
        name,
        default,
        alpha_clone_id,
    })
}

fn explicit_name(name: &str) -> Result<String, Issue> {
    checked_name(trim_pyfa_name(name).to_owned(), MAX_NAME_BYTES)
}

fn trim_pyfa_name(name: &str) -> &str {
    // Python str.strip also recognizes the four ASCII information separators.
    name.trim_matches(|ch: char| ch.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&ch))
}

fn checked_name(name: String, max_bytes: usize) -> Result<String, Issue> {
    if name.is_empty()
        || name.contains('\0')
        || CharacterPreset::for_name(&name).is_some()
        || name.len() > max_bytes
    {
        return Err(invalid_name(format!(
            "Use a nonempty name of at most {max_bytes} UTF-8 bytes without NUL. All 0 and All 5 are reserved."
        )));
    }
    Ok(name)
}

fn invalid_name(detail: impl Into<String>) -> Issue {
    Issue::new("invalid_character_name", "edit.name", detail, false)
}

fn unsupported_source() -> Issue {
    Issue::new(
        UNSUPPORTED,
        "edit",
        "Select a local pilot outside the built-in presets with no account owner or link. A training branch and rename require Omega. A clean copy can use a built-in preset through source.preset.",
        false,
    )
}

pub(super) fn roster_conflict() -> Issue {
    Issue::new(
        "character_conflict",
        "expected_roster_revision",
        "The profile, source pilot, saved EVE account, strict preference or requested edit changed. Preview the roster edit again.",
        false,
    )
}
