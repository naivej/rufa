//! Copy or delete one qualified saved fit using the managed profile transaction.

use super::{
    BackupGuard, Connection, CoordinatedOfflineProfile, DeletedFit, Issue, MAX_MANAGED_TITLE_BYTES,
    MAX_NEW_TITLE_BYTES, OfflineSaveReceipt, PYFA_COPY_SUFFIX, PersistedFit, ProfileSettings,
    SystemTime, TransactionBehavior, UNIX_EPOCH, acquire_lease, begin_error, check_cancel,
    check_captured_fit, check_commit, check_schema, content_hash, launcher_copy, lookup_receipt,
    metadata::check_independent_local_fit,
    params, problem, pyfa_modified_now,
    recovery_graph::{self, KESTREL_MODULE_ROWS, RecoveryShape},
    saved_revisions, storage_error, supported_captured_pilot, validate_operation_id,
    write_connection,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
pub struct OfflineSavedFit {
    pub profile_generation: String,
    pub fit_id: u64,
    pub expected_source_revision: String,
    pub expected_pilot_revision: String,
    pub operation_id: String,
}

#[derive(Clone, Copy)]
pub(in crate::preview) enum SavedFitWrite {
    Copy,
    Delete,
}

impl SavedFitWrite {
    fn tool_name(self) -> &'static str {
        match self {
            Self::Copy => "copy_saved_fit",
            Self::Delete => "delete_saved_fit",
        }
    }

    fn unsupported(self) -> &'static str {
        match self {
            Self::Copy => "unsupported_copy",
            Self::Delete => "unsupported_delete",
        }
    }

    fn matches(self, receipt: &OfflineSaveReceipt, fit_id: u64) -> bool {
        match self {
            Self::Copy => receipt.copied_from == Some(fit_id) && receipt.deleted.is_none(),
            Self::Delete => receipt.saved_fit_id == fit_id && receipt.deleted.is_some(),
        }
    }
}

impl CoordinatedOfflineProfile {
    pub(in crate::preview) fn write_standalone_fit(
        &self,
        command: &OfflineSavedFit,
        action: SavedFitWrite,
        cancellation: &CancellationToken,
    ) -> Result<OfflineSaveReceipt, Issue> {
        validate_operation_id(&command.operation_id)?;
        let source = i64::try_from(command.fit_id).map_err(|_| {
            problem(
                "fit_not_found",
                "fit_id",
                "Fit ID exceeds SQLite's integer range.",
            )
        })?;
        let request_hash = format!("{:x}", content_hash(&(action.tool_name(), command), "fit")?);
        let key = format!("rufa.operation.v1/{}", command.operation_id);
        check_cancel(cancellation)?;
        let profile = self.storage.directory();
        let _lease = acquire_lease(profile)?;
        self.check_identity()?;
        if command.profile_generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "The profile generation changed.",
            ));
        }
        let mut db = write_connection(profile)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_cancel(cancellation)?;
        if let Some(receipt) = lookup_receipt(&tx, &key)? {
            if receipt.operation_id != command.operation_id
                || receipt.profile_generation != self.generation
                || receipt.request_hash != request_hash
                || !action.matches(&receipt, command.fit_id)
            {
                return Err(problem(
                    "operation_id_conflict",
                    "operation_id",
                    "This operation ID belongs to different inputs.",
                ));
            }
            return Ok(receipt);
        }
        check_independent_local_fit(&tx, source)?;
        let settings = ProfileSettings::read(profile)?;
        let graph = match action {
            SavedFitWrite::Copy => RecoveryShape::Kestrel,
            SavedFitWrite::Delete => RecoveryShape::for_saved_fit(&tx, source)?,
        };
        let loaded = match action {
            SavedFitWrite::Copy => launcher_copy::read_browser_fit(&tx, source)?,
            SavedFitWrite::Delete => graph.read(&tx, source, action.unsupported())?,
        };
        if graph == RecoveryShape::Kestrel {
            check_captured_fit(&loaded.fit).map_err(Issue::from)?;
            if !supported_captured_pilot(
                &loaded.pilot,
                loaded.pilot.skill_levels.keys().copied(),
                &[4],
            ) {
                return Err(problem(
                    "unsupported_pilot",
                    "fit.pilot",
                    "Use the qualified saved Kestrel pilot.",
                ));
            }
        }
        if loaded.title.is_empty() || loaded.title.contains('\0') {
            return Err(problem(
                action.unsupported(),
                "fit.name",
                "Use a saved fit with a nonempty name without NUL.",
            ));
        }
        let copy_title = match action {
            SavedFitWrite::Copy => {
                if loaded.title.len() + PYFA_COPY_SUFFIX.len() > MAX_MANAGED_TITLE_BYTES {
                    return Err(problem(
                        "unsupported_copy",
                        "fit.name",
                        format!(
                            "Shorten the source name to at most {MAX_NEW_TITLE_BYTES} UTF-8 bytes. Appending the Pyfa copy suffix would exceed {MAX_MANAGED_TITLE_BYTES} bytes."
                        ),
                    ));
                }
                Some([loaded.title.as_str(), PYFA_COPY_SUFFIX].concat())
            }
            SavedFitWrite::Delete => {
                if loaded.title.len() > MAX_MANAGED_TITLE_BYTES {
                    return Err(problem(
                        "unsupported_delete",
                        "fit.name",
                        format!(
                            "Delete supports existing names up to {MAX_MANAGED_TITLE_BYTES} UTF-8 bytes."
                        ),
                    ));
                }
                None
            }
        };
        if graph == RecoveryShape::Kestrel && loaded.fit.cargo.is_empty() {
            let count: i64 = tx
                .query_row(
                    "SELECT count(*) FROM modules WHERE fitID=?1",
                    [source],
                    |row| row.get(0),
                )
                .map_err(storage_error)?;
            if count != KESTREL_MODULE_ROWS as i64 {
                return Err(problem(
                    action.unsupported(),
                    "fit.modules",
                    "Use a saved fit with all 13 ordered module and empty slot rows.",
                ));
            }
        }
        let (fit_revision, pilot_revision) = saved_revisions(command.fit_id, &loaded, &settings)?;
        if pilot_revision != command.expected_pilot_revision {
            return Err(problem(
                "pilot_conflict",
                "expected_pilot_revision",
                "The saved pilot changed since capture.",
            ));
        }
        if fit_revision != command.expected_source_revision {
            return Err(problem(
                "source_conflict",
                "expected_source_revision",
                "The saved fit or settings changed since capture.",
            ));
        }
        graph.reject_triggers(&tx, action.unsupported())?;
        let copied_stacks = if copy_title.is_some() {
            loaded.fit.cargo.len()
        } else {
            0
        };
        if copied_stacks > 0 {
            if loaded.notes.is_err() {
                return Err(problem(
                    "unsupported_copy",
                    "fit.notes",
                    "The committed notes are outside the supported saved-note scope.",
                ));
            }
            launcher_copy::reject_cargo_triggers(&tx, action.unsupported())?;
        }
        let guard = match graph {
            RecoveryShape::Kestrel if copied_stacks > 0 => BackupGuard::LauncherCopy {
                hull: crate::refine_data::KESTREL,
                source,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            },
            RecoveryShape::Kestrel => BackupGuard::Existing {
                source,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            },
            RecoveryShape::Vexor => BackupGuard::Vexor {
                source,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            },
        };
        let (backup_id, backup_attestation, staged_backup) = if copied_stacks > 0 {
            let (id, attestation, file) =
                self.prepare_backup(&tx, guard, &settings, cancellation)?;
            (id, attestation, Some(file))
        } else {
            graph.stage_backup(self, &tx, guard, &settings, cancellation)?
        };
        check_cancel(cancellation)?;
        let before_write = tx.total_changes();
        let (saved_fit_id, saved_revision, copied_from, deleted) = match copy_title {
            Some(title) => {
                let (id, revision) =
                    verified_copy(&tx, source, &title, &loaded, &settings, &pilot_revision)?;
                (id, revision, Some(command.fit_id), None)
            }
            None => {
                graph.delete(&tx, source)?;
                (
                    command.fit_id,
                    fit_revision,
                    None,
                    Some(DeletedFit { name: loaded.title }),
                )
            }
        };
        let after_write = tx.total_changes();
        if after_write.checked_sub(before_write) != Some(graph.row_count() + copied_stacks as u64) {
            return Err(problem(
                "unexpected_fit_changes",
                "fit",
                "The operation changed rows outside the expected fit graph. It was rolled back.",
            ));
        }
        let receipt = OfflineSaveReceipt {
            operation_id: command.operation_id.clone(),
            profile_generation: self.generation.clone(),
            request_hash,
            saved_fit_id,
            saved_revision,
            backup_id,
            backup_attestation,
            open_after_save: false,
            replacement: None,
            renamed: None,
            notes_edited: false,
            copied_from,
            deleted,
            undo_revisions: None,
            history_step: None,
            recovered_from: None,
            new_fit: None,
        };
        self.stage_fit_receipt(&tx, &key, &receipt, &settings, cancellation)?;
        if tx.total_changes().checked_sub(after_write) != Some(1) {
            return Err(problem(
                "unexpected_fit_changes",
                "operation_id",
                "Recording the receipt did not insert exactly one row. The operation was rolled back.",
            ));
        }
        let (tx, backup) = recovery_graph::publish_backup(tx, staged_backup, cancellation)?;
        recovery_graph::finish_backup(backup, check_commit(tx.commit(), &db))?;
        Ok(receipt)
    }
}

pub(super) fn reject_standalone_triggers(tx: &Connection, code: &'static str) -> Result<(), Issue> {
    let custom_trigger: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='trigger'
             AND tbl_name COLLATE NOCASE IN ('fits','modules','miscdata'))",
            [],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    if custom_trigger {
        return Err(problem(
            code,
            "profile.schema",
            "A trigger on fits, modules or miscdata can change other profile data.",
        ));
    }
    Ok(())
}

fn verified_copy(
    tx: &Connection,
    source: i64,
    title: &str,
    loaded: &PersistedFit,
    settings: &ProfileSettings,
    pilot_revision: &str,
) -> Result<(u64, String), Issue> {
    let copied = insert_copy(tx, source, title, KESTREL_MODULE_ROWS, None)?;
    let saved_fit_id = u64::try_from(copied).map_err(storage_error)?;
    if !loaded.fit.cargo.is_empty() {
        launcher_copy::insert_cargo(
            tx,
            source,
            copied,
            &pyfa_modified_now(tx)?,
            loaded.fit.cargo.len(),
        )?;
    }
    let written = launcher_copy::read_browser_fit(tx, copied)?;
    let (saved_revision, written_pilot_revision) =
        saved_revisions(saved_fit_id, &written, settings)?;
    if written.title != title
        || written.notes.as_ref().ok() != loaded.notes.as_ref().ok()
        || written.pilot_id != loaded.pilot_id
        || written_pilot_revision != pilot_revision
        || content_hash(&written.fit, "fit")? != content_hash(&loaded.fit, "fit")?
    {
        return Err(problem(
            "save_failed",
            "fit",
            "The saved graph did not match the requested copy.",
        ));
    }
    Ok((saved_fit_id, saved_revision))
}

pub(super) fn insert_copy(
    tx: &Connection,
    source: i64,
    title: &str,
    module_rows: usize,
    implant_source: Option<crate::ImplantSource>,
) -> Result<i64, Issue> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(storage_error)?
        .as_secs_f64();
    let created = pyfa_modified_now(tx)?;
    let roots = tx.execute(
        "INSERT OR ABORT INTO fits (ownerID, shipID, name, timestamp, characterID, damagePatternID,
         builtinDamagePatternID, booster, targetResistsID, builtinTargetResistsID, modeID, implantLocation,
         notes, ignoreRestrictions, created, modified, systemSecurity, pilotSecurity)
         SELECT ownerID, shipID, ?1, ?2, characterID, NULL, -1, 0, NULL, NULL, NULL,
                coalesce(?5, implantLocation),
                notes, 0, ?3, ?3, systemSecurity, pilotSecurity FROM fits WHERE ID=?4",
        params![title, timestamp, created, source, implant_source.map(|source| i64::from(source == crate::ImplantSource::Character))],
    ).map_err(storage_error)?;
    if roots != 1 {
        return Err(problem(
            "source_conflict",
            "fit_id",
            "The source fit disappeared during copy.",
        ));
    }
    let copied = tx.last_insert_rowid();
    let modules = tx.execute(
        "INSERT OR ABORT INTO modules (fitID, itemID, baseItemID, mutaplasmidID, dummySlot, chargeID,
         state, projected, position, created, modified, spoolType, spoolAmount, projectionRange)
         SELECT ?1, itemID, baseItemID, mutaplasmidID, dummySlot, chargeID,
                state, projected, position, ?2, NULL, spoolType, spoolAmount, projectionRange
         FROM modules WHERE fitID=?3 ORDER BY position, ID",
        params![copied, created, source],
    ).map_err(storage_error)?;
    if modules != module_rows {
        return Err(problem(
            "source_conflict",
            "fit.modules",
            "The source module rows changed during copy.",
        ));
    }
    Ok(copied)
}
