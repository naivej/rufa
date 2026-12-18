//! Guarded metadata edits on the qualified, independent saved Kestrel.
use super::{
    BackupGuard, Connection, CoordinatedOfflineProfile, Issue, MAX_MANAGED_TITLE_BYTES,
    MAX_NEW_TITLE_BYTES, OfflineSaveReceipt, ProfileSettings, RenamedFit, ScopedSaveReceipt,
    TransactionBehavior, acquire_lease, begin_error, check_cancel, check_captured_fit,
    check_commit, check_schema,
    combat_selections::{self, OfflineCombatSelections, SelectionUpdate},
    content_hash, launcher_copy, lookup_scoped_receipt, params,
    pilot_selection::{self, OfflinePilotSelection, SelectedPilot},
    problem, pyfa_modified_now, read_fit_with_revisions,
    recovery_graph::{finish_backup, publish_backup},
    reject_replacement_links, saved_revisions, storage_error, supported_captured_pilot,
    validate_operation_id, write_connection,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::preview::combat_profiles::check_selection_fit;

use super::super::MAX_NOTE_BYTES;

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
pub struct OfflineRename {
    pub profile_generation: String,
    pub fit_id: u64,
    pub expected_source_revision: String,
    pub expected_pilot_revision: String,
    pub operation_id: String,
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
pub struct OfflineEditNotes {
    pub profile_generation: String,
    pub fit_id: u64,
    pub expected_source_revision: String,
    pub expected_pilot_revision: String,
    pub operation_id: String,
    /// Supply exact UTF-8 text, including empty text, or explicit null for a SQL NULL note.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schemars(schema_with = "note_text_schema")]
    pub notes: Option<String>,
}

fn note_text_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":["string","null"]})
}

pub(in crate::preview) enum MetadataWrite {
    Unchanged {
        saved_revision: String,
        selected_pilot: Option<SelectedPilot>,
    },
    Committed(Box<ScopedSaveReceipt>),
}

pub(super) fn write_error(error: rusqlite::Error, field: &str, edit: &str) -> Issue {
    if error.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
        let code = match edit {
            "rename" => "rename_constraint_conflict",
            "combat profile selection" => "combat_profile_selection_constraint_conflict",
            "pilot selection" => "pilot_selection_constraint_conflict",
            _ => "notes_constraint_conflict",
        };
        return problem(
            code,
            field,
            format!("A profile constraint rejected the {edit} transaction. {error}"),
        );
    }
    storage_error(error)
}

pub(super) fn check_write_columns(
    db: &Connection,
    unsupported: &'static str,
    action: &str,
) -> Result<(), Issue> {
    // Generated values can change during UPDATE without adding to the row change count.
    let has_nonordinary_columns: bool = db
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM pragma_table_xinfo('fits', 'main') WHERE hidden <> 0
                UNION ALL
                SELECT 1 FROM pragma_table_xinfo('miscdata', 'main') WHERE hidden <> 0
             )",
            [],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    if has_nonordinary_columns {
        return Err(problem(
            unsupported,
            "profile.schema",
            format!("The {action} requires ordinary columns on fits and miscdata."),
        ));
    }
    Ok(())
}

struct MetadataTarget<'a> {
    profile_generation: &'a str,
    fit_id: u64,
    expected_source_revision: &'a str,
    expected_pilot_revision: &'a str,
    operation_id: &'a str,
    request_hash: String,
}

#[derive(Clone, Copy)]
enum MetadataChange<'a> {
    Rename(&'a str),
    Notes(Option<&'a str>),
    CombatSelections(&'a OfflineCombatSelections),
    PilotSelection(&'a OfflinePilotSelection),
}

enum MetadataUpdate<'a> {
    Text {
        sql: &'static str,
        previous: Option<&'a str>,
        value: Option<&'a str>,
    },
    CombatSelections(SelectionUpdate),
    PilotSelection {
        previous: i64,
        selected: SelectedPilot,
    },
}

impl MetadataUpdate<'_> {
    fn unchanged(&self) -> bool {
        match self {
            Self::Text {
                previous, value, ..
            } => previous == value,
            Self::CombatSelections(selection) => selection.unchanged(),
            Self::PilotSelection { previous, selected } => *previous == selected.character_id,
        }
    }

    fn write(&self, db: &Connection, id: i64, field: &str, action: &str) -> Result<usize, Issue> {
        match self {
            Self::Text {
                sql,
                previous,
                value,
            } => db
                .execute(sql, params![value, pyfa_modified_now(db)?, id, previous])
                .map_err(|error| write_error(error, field, action)),
            Self::CombatSelections(selection) => selection.write(db, id),
            Self::PilotSelection { previous, selected } => selected.write(db, id, *previous),
        }
    }

    fn selected_pilot(&self) -> Option<&SelectedPilot> {
        match self {
            Self::PilotSelection { selected, .. } => Some(selected),
            _ => None,
        }
    }
}

pub(super) fn check_independent_local_fit(db: &Connection, id: i64) -> Result<(), Issue> {
    reject_replacement_links(db, id)?;
    // Only membership matters here. The SSO character and its credentials are never loaded.
    let linked: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM fits f LEFT JOIN characters c ON c.ID=f.characterID
         WHERE f.ID=?1 AND (f.ownerID IS NOT NULL OR c.ownerID IS NOT NULL OR
             EXISTS(SELECT 1 FROM ssoCharacterMap m WHERE m.characterID=f.characterID)))",
            [id],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    if linked {
        return Err(problem(
            "dependency_conflict",
            "fit.pilot",
            "This operation requires a local fit and pilot without an account association.",
        ));
    }
    Ok(())
}

impl CoordinatedOfflineProfile {
    pub(in crate::preview) fn rename(
        &self,
        command: &OfflineRename,
        cancellation: &CancellationToken,
    ) -> Result<MetadataWrite, Issue> {
        validate_operation_id(&command.operation_id)?;
        if command.name.is_empty()
            || command.name.len() > MAX_NEW_TITLE_BYTES
            || command.name.contains('\0')
        {
            return Err(problem(
                "invalid_title",
                "name",
                format!("Use 1 to {MAX_NEW_TITLE_BYTES} UTF-8 bytes without NUL."),
            ));
        }
        // Keep the original serialized rename request for existing receipts.
        let request_hash = format!(
            "{:x}",
            content_hash(&("rename_saved_fit", command), "rename")?
        );
        self.change_metadata(
            MetadataTarget {
                profile_generation: &command.profile_generation,
                fit_id: command.fit_id,
                expected_source_revision: &command.expected_source_revision,
                expected_pilot_revision: &command.expected_pilot_revision,
                operation_id: &command.operation_id,
                request_hash,
            },
            MetadataChange::Rename(&command.name),
            cancellation,
        )
    }

    pub(in crate::preview) fn edit_notes(
        &self,
        command: &OfflineEditNotes,
        cancellation: &CancellationToken,
    ) -> Result<MetadataWrite, Issue> {
        validate_operation_id(&command.operation_id)?;
        if command
            .notes
            .as_ref()
            .is_some_and(|notes| notes.len() > MAX_NOTE_BYTES as usize)
        {
            return Err(problem(
                "resource_limit",
                "notes",
                format!("Use up to {MAX_NOTE_BYTES} UTF-8 bytes, or explicit null."),
            ));
        }
        // Save a request fingerprint without copying the note text into the receipt.
        let request_hash = format!(
            "{:x}",
            content_hash(&("edit_saved_fit_notes", command), "notes")?
        );
        self.change_metadata(
            MetadataTarget {
                profile_generation: &command.profile_generation,
                fit_id: command.fit_id,
                expected_source_revision: &command.expected_source_revision,
                expected_pilot_revision: &command.expected_pilot_revision,
                operation_id: &command.operation_id,
                request_hash,
            },
            MetadataChange::Notes(command.notes.as_deref()),
            cancellation,
        )
    }

    pub(in crate::preview) fn select_combat_profiles(
        &self,
        command: &OfflineCombatSelections,
        cancellation: &CancellationToken,
    ) -> Result<MetadataWrite, Issue> {
        validate_operation_id(&command.operation_id)?;
        if command.incoming_damage_pattern.is_none() && command.target.is_none() {
            return Err(problem(
                "invalid_profile_selection",
                "fit.combat_profiles",
                "Supply an incoming damage pattern or a target selection.",
            ));
        }
        let request_hash = format!(
            "{:x}",
            content_hash(
                &("select_saved_fit_combat_profiles", command),
                "fit.combat_profiles"
            )?
        );
        self.change_metadata(
            MetadataTarget {
                profile_generation: &command.profile_generation,
                fit_id: command.fit_id,
                expected_source_revision: &command.expected_source_revision,
                expected_pilot_revision: &command.expected_pilot_revision,
                operation_id: &command.operation_id,
                request_hash,
            },
            MetadataChange::CombatSelections(command),
            cancellation,
        )
    }

    pub(in crate::preview) fn select_pilot(
        &self,
        command: &OfflinePilotSelection,
        cancellation: &CancellationToken,
    ) -> Result<MetadataWrite, Issue> {
        validate_operation_id(&command.operation_id)?;
        let request_hash = format!(
            "{:x}",
            content_hash(&("select_saved_fit_pilot", command), "fit.pilot")?
        );
        self.change_metadata(
            MetadataTarget {
                profile_generation: &command.profile_generation,
                fit_id: command.fit_id,
                expected_source_revision: &command.expected_source_revision,
                expected_pilot_revision: &command.expected_pilot_revision,
                operation_id: &command.operation_id,
                request_hash,
            },
            MetadataChange::PilotSelection(command),
            cancellation,
        )
    }

    fn change_metadata(
        &self,
        target: MetadataTarget<'_>,
        edit: MetadataChange<'_>,
        cancellation: &CancellationToken,
    ) -> Result<MetadataWrite, Issue> {
        let id = i64::try_from(target.fit_id).map_err(|_| {
            problem(
                "fit_not_found",
                "fit_id",
                "Fit ID exceeds SQLite's integer range.",
            )
        })?;
        let (action, field, unsupported, unexpected) = match edit {
            MetadataChange::Rename(_) => (
                "rename",
                "fit.name",
                "unsupported_rename",
                "unexpected_rename_changes",
            ),
            MetadataChange::Notes(_) => (
                "notes edit",
                "fit.notes",
                "unsupported_notes_edit",
                "unexpected_notes_edit_changes",
            ),
            MetadataChange::CombatSelections(_) => (
                "combat profile selection",
                "fit.combat_profiles",
                "unsupported_combat_profile_selection",
                "unexpected_combat_profile_selection_changes",
            ),
            MetadataChange::PilotSelection(_) => (
                "pilot selection",
                "fit.pilot",
                "unsupported_pilot_selection",
                "unexpected_pilot_selection_changes",
            ),
        };
        let key = format!("rufa.operation.v1/{}", target.operation_id);
        check_cancel(cancellation)?;
        let profile = self.storage.directory();
        let _lease = acquire_lease(profile)?;
        self.check_identity()?;
        if target.profile_generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "The profile generation changed.",
            ));
        }
        let (mut db, backup_source) = write_connection(profile)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_cancel(cancellation)?;
        if let Some(receipt) = lookup_scoped_receipt(&tx, &key)? {
            let same_action = match edit {
                MetadataChange::Rename(_) => receipt.renamed.is_some(),
                MetadataChange::Notes(_) => receipt.notes_edited,
                MetadataChange::CombatSelections(_) => receipt.combat_profiles_selected,
                MetadataChange::PilotSelection(_) => receipt.selected_pilot.is_some(),
            };
            if receipt.operation_id != target.operation_id
                || receipt.profile_generation != self.generation
                || receipt.request_hash != target.request_hash
                || !same_action
            {
                return Err(problem(
                    "operation_id_conflict",
                    "operation_id",
                    "This operation ID belongs to different inputs.",
                ));
            }
            return Ok(MetadataWrite::Committed(Box::new(receipt)));
        }
        check_independent_local_fit(&tx, id)?;
        let selecting_combat = matches!(edit, MetadataChange::CombatSelections(_));
        let selecting_pilot = matches!(edit, MetadataChange::PilotSelection(_));
        let read_settings = if selecting_pilot {
            pilot_selection::read_settings
        } else {
            ProfileSettings::read
        };
        let settings = read_settings(profile)?;
        let read_fit = match edit {
            MetadataChange::CombatSelections(_) => combat_selections::read_fit,
            MetadataChange::PilotSelection(_) => read_fit_with_revisions,
            MetadataChange::Rename(_) | MetadataChange::Notes(_) => launcher_copy::read_browser_fit,
        };
        let loaded = read_fit(&tx, id)?;
        let supported_pilot = match edit {
            MetadataChange::CombatSelections(_) => {
                check_selection_fit(&loaded.fit)?;
                loaded.pilot.default_skill_level == 5
                    && loaded.pilot.skill_levels.values().all(|&level| level == 5)
            }
            MetadataChange::PilotSelection(_) => true,
            _ => {
                check_captured_fit(&loaded.fit).map_err(Issue::from)?;
                supported_captured_pilot(
                    &loaded.pilot,
                    loaded.pilot.skill_levels.keys().copied(),
                    &[4],
                )
            }
        };
        if !supported_pilot {
            return Err(problem(
                "unsupported_pilot",
                "fit.pilot",
                match edit {
                    MetadataChange::Rename(_) => {
                        "Rename requires the qualified saved Kestrel pilot."
                    }
                    MetadataChange::Notes(_) => {
                        "Editing notes requires the qualified saved Kestrel pilot."
                    }
                    MetadataChange::CombatSelections(_) => {
                        "Selecting combat profiles requires the qualified saved All 5 Kestrel pilot."
                    }
                    MetadataChange::PilotSelection(_) => unreachable!("checked in scoped reader"),
                },
            ));
        }
        if matches!(edit, MetadataChange::Rename(_)) && loaded.title.len() > MAX_MANAGED_TITLE_BYTES
        {
            return Err(problem(
                "unsupported_rename",
                "fit",
                format!(
                    "Rename supports existing names up to {MAX_MANAGED_TITLE_BYTES} UTF-8 bytes."
                ),
            ));
        }
        let (fit_revision, pilot_revision) = saved_revisions(target.fit_id, &loaded, &settings)?;
        if pilot_revision != target.expected_pilot_revision {
            return Err(problem(
                "pilot_conflict",
                "expected_pilot_revision",
                "The saved pilot changed since capture.",
            ));
        }
        if fit_revision != target.expected_source_revision {
            return Err(problem(
                "source_conflict",
                "expected_source_revision",
                "The saved fit or settings changed since capture.",
            ));
        }
        let update = match edit {
            MetadataChange::Rename(name) => MetadataUpdate::Text {
                sql: "UPDATE OR ABORT fits SET name=?1, modified=?2 WHERE ID=?3 AND name=?4",
                previous: Some(loaded.title.as_str()),
                value: Some(name),
            },
            MetadataChange::Notes(notes) => MetadataUpdate::Text {
                sql: "UPDATE OR ABORT fits SET notes=?1, modified=?2 WHERE ID=?3 AND notes IS ?4",
                previous: loaded.notes.as_ref().map_err(|issue| problem(
                    issue.code,
                    "fit.notes",
                    "The existing note cannot be read within the supported text limit. No update was applied.",
                ))?.as_deref(),
                value: notes,
            },
            MetadataChange::CombatSelections(command) => MetadataUpdate::CombatSelections(
                SelectionUpdate::plan(&tx, id, &loaded, command)?,
            ),
            MetadataChange::PilotSelection(command) => {
                pilot_selection::check_scope(&tx, id, &loaded)?;
                MetadataUpdate::PilotSelection {
                    previous: loaded.pilot_id as i64,
                    selected: SelectedPilot::plan(&tx, command, &loaded)?,
                }
            }
        };
        if update.unchanged() {
            self.check_identity()?;
            if read_settings(profile)? != settings {
                return Err(problem(
                    "source_conflict",
                    "profile.settings",
                    format!("The profile settings changed during {action}."),
                ));
            }
            check_cancel(cancellation)?;
            return Ok(MetadataWrite::Unchanged {
                saved_revision: fit_revision,
                selected_pilot: update.selected_pilot().cloned(),
            });
        }
        // Pyfa schema 51 has no triggers on either table this transaction writes.
        // User-installed triggers could change other rows on UPDATE or receipt INSERT.
        let custom_trigger: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
             WHERE type='trigger' AND tbl_name COLLATE NOCASE IN ('fits','miscdata'))",
                [],
                |row| row.get(0),
            )
            .map_err(storage_error)?;
        if custom_trigger {
            return Err(problem(
                unsupported,
                "profile.schema",
                format!("A trigger on fits or miscdata can change other data during {action}."),
            ));
        }
        if selecting_combat || selecting_pilot {
            check_write_columns(&tx, unsupported, action)?;
        }
        let cargo = !loaded.fit.cargo.is_empty();
        let guard = if let Some(selected) = update.selected_pilot() {
            BackupGuard::PilotSelection {
                source: id,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
                selected,
            }
        } else if selecting_combat {
            BackupGuard::CombatSelections {
                source: id,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            }
        } else if cargo {
            BackupGuard::LauncherCopy {
                hull: crate::refine_data::KESTREL,
                source: id,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            }
        } else {
            BackupGuard::Existing {
                source: id,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            }
        };
        let (backup_id, backup_attestation, staged_backup) = if selecting_pilot || cargo {
            let (id, attestation, file) =
                self.prepare_backup(&backup_source, guard, &settings, cancellation)?;
            (id, attestation, Some(file))
        } else {
            let (id, attestation) = self.backup(&backup_source, guard, &settings, cancellation)?;
            (id, attestation, None)
        };
        check_cancel(cancellation)?;
        let before_update = tx.total_changes();
        let changed = update.write(&tx, id, field, action)?;
        // execute() reports the direct UPDATE only. SQLite's connection total
        // also includes changes made by foreign-key actions.
        let after_update = tx.total_changes();
        if after_update.checked_sub(before_update) != Some(1) {
            return Err(problem(
                unexpected,
                field,
                match edit {
                    MetadataChange::Rename(_) => {
                        "The title update did not change exactly one row. The rename was rolled back."
                    }
                    MetadataChange::Notes(_) => {
                        "The note update did not change exactly one row. The notes edit was rolled back."
                    }
                    MetadataChange::CombatSelections(_) => {
                        "The profile selection did not change exactly one fit row and was rolled back."
                    }
                    MetadataChange::PilotSelection(_) => {
                        "The pilot selection did not change exactly one fit row and was rolled back."
                    }
                },
            ));
        }
        let written = read_fit(&tx, id)?;
        let (saved_revision, written_pilot_revision) =
            saved_revisions(target.fit_id, &written, &settings)?;
        let expected_value_written = match (&update, edit) {
            (MetadataUpdate::CombatSelections(selection), _) => {
                written.title == loaded.title
                    && written_pilot_revision == pilot_revision
                    && selection.matches(&tx, id, &written)?
            }
            (MetadataUpdate::PilotSelection { selected, .. }, _) => {
                written.title == loaded.title && selected.matches(&tx, &written)?
            }
            (_, MetadataChange::Rename(name)) => {
                written.title == name && written_pilot_revision == pilot_revision
            }
            (_, MetadataChange::Notes(notes)) => {
                written.title == loaded.title
                    && written_pilot_revision == pilot_revision
                    && written
                        .notes
                        .as_ref()
                        .is_ok_and(|stored| stored.as_deref() == notes)
            }
            (_, MetadataChange::CombatSelections(_)) => unreachable!("prepared combat selection"),
            (_, MetadataChange::PilotSelection(_)) => unreachable!("prepared pilot selection"),
        };
        if changed != 1
            || !expected_value_written
            || saved_revision == fit_revision
            || content_hash(&written.fit, "fit")? != content_hash(&loaded.fit, "fit")?
        {
            return Err(problem(
                "save_failed",
                "fit",
                format!("The saved graph did not match the requested {action}."),
            ));
        }
        let selected_pilot = update.selected_pilot().cloned();
        let receipt = OfflineSaveReceipt {
            operation_id: target.operation_id.to_owned(),
            profile_generation: self.generation.clone(),
            request_hash: target.request_hash,
            saved_fit_id: target.fit_id,
            saved_revision,
            backup_id,
            backup_attestation,
            open_after_save: false,
            replacement: None,
            renamed: match edit {
                MetadataChange::Rename(name) => Some(RenamedFit {
                    previous_name: loaded.title,
                    name: name.to_owned(),
                }),
                _ => None,
            },
            notes_edited: matches!(edit, MetadataChange::Notes(_)),
            copied_from: None,
            deleted: None,
            undo_revisions: None,
            history_step: None,
            recovered_from: None,
            new_fit: None,
        };
        self.stage_scoped_fit_receipt(
            &tx,
            &key,
            ScopedSaveReceipt {
                receipt: &receipt,
                crystal_implant_source: None,
                combat_profiles_selected: selecting_combat,
                selected_pilot: selected_pilot.clone(),
            },
            &settings,
            cancellation,
        )?;
        if tx.total_changes().checked_sub(after_update) != Some(1) {
            return Err(problem(
                unexpected,
                "operation_id",
                format!(
                    "Recording the {action} receipt did not change exactly one row. The operation was rolled back."
                ),
            ));
        }
        let (tx, backup) = publish_backup(tx, staged_backup, cancellation)?;
        finish_backup(backup, check_commit(tx.commit(), &db))?;
        Ok(MetadataWrite::Committed(Box::new(ScopedSaveReceipt {
            receipt,
            crystal_implant_source: None,
            combat_profiles_selected: selecting_combat,
            selected_pilot,
        })))
    }
}
