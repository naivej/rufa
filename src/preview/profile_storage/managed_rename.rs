//! A guarded in-place title change on the qualified, independent saved Kestrel.
use super::{
    BackupGuard, Connection, CoordinatedOfflineProfile, Issue, MAX_MANAGED_TITLE_BYTES,
    MAX_NEW_TITLE_BYTES, OfflineSaveReceipt, ProfileSettings, RenamedFit, TransactionBehavior,
    acquire_lease, begin_error, check_cancel, check_captured_fit, check_commit, check_schema,
    content_hash, lookup_receipt, params, problem, pyfa_modified_now, read_fit_with_revisions,
    reject_replacement_links, saved_revisions, storage_error, supported_captured_pilot,
    validate_operation_id, write_connection,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
pub struct OfflineRename {
    pub profile_generation: String,
    pub fit_id: u64,
    pub expected_source_revision: String,
    pub expected_pilot_revision: String,
    pub operation_id: String,
    pub name: String,
}

pub(in crate::preview) enum RenameWrite {
    Unchanged { saved_revision: String },
    Committed(Box<OfflineSaveReceipt>),
}

pub(super) fn write_error(error: rusqlite::Error, field: &str) -> Issue {
    if error.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
        return problem(
            "rename_constraint_conflict",
            field,
            format!("A profile constraint rejected the rename transaction. {error}"),
        );
    }
    storage_error(error)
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
    ) -> Result<RenameWrite, Issue> {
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
        let id = i64::try_from(command.fit_id).map_err(|_| {
            problem(
                "fit_not_found",
                "fit_id",
                "Fit ID exceeds SQLite's integer range.",
            )
        })?;
        let request_hash = format!(
            "{:x}",
            content_hash(&("rename_saved_fit", command), "rename")?
        );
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
                || receipt.renamed.is_none()
            {
                return Err(problem(
                    "operation_id_conflict",
                    "operation_id",
                    "This operation ID belongs to different inputs.",
                ));
            }
            return Ok(RenameWrite::Committed(Box::new(receipt)));
        }
        check_independent_local_fit(&tx, id)?;
        let settings = ProfileSettings::read(profile)?;
        let loaded = read_fit_with_revisions(&tx, id)?;
        check_captured_fit(&loaded.fit).map_err(Issue::from)?;
        if !supported_captured_pilot(
            &loaded.pilot,
            loaded.pilot.skill_levels.keys().copied(),
            &[4],
        ) {
            return Err(problem(
                "unsupported_pilot",
                "fit.pilot",
                "Rename requires the qualified saved Kestrel pilot.",
            ));
        }
        if loaded.title.len() > MAX_MANAGED_TITLE_BYTES {
            return Err(problem(
                "unsupported_rename",
                "fit",
                format!(
                    "Rename supports existing names up to {MAX_MANAGED_TITLE_BYTES} UTF-8 bytes."
                ),
            ));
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
        if loaded.title == command.name {
            self.check_identity()?;
            if ProfileSettings::read(profile)? != settings {
                return Err(problem(
                    "source_conflict",
                    "profile.settings",
                    "The profile settings changed during rename.",
                ));
            }
            check_cancel(cancellation)?;
            return Ok(RenameWrite::Unchanged {
                saved_revision: fit_revision,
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
                "unsupported_rename",
                "profile.schema",
                "A trigger on fits or miscdata can change other data during rename.",
            ));
        }
        let (backup_id, backup_attestation) = self.backup(
            &tx,
            BackupGuard::Existing {
                source: id,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            },
            &settings,
            cancellation,
        )?;
        check_cancel(cancellation)?;
        let before_update = tx.total_changes();
        let changed = tx
            .execute(
                "UPDATE OR ABORT fits SET name=?1, modified=?2 WHERE ID=?3 AND name=?4",
                params![command.name, pyfa_modified_now(&tx)?, id, loaded.title],
            )
            .map_err(|error| write_error(error, "fit.name"))?;
        // execute() reports the direct UPDATE only. SQLite's connection total
        // also includes changes made by foreign-key actions.
        let after_update = tx.total_changes();
        if after_update.checked_sub(before_update) != Some(1) {
            return Err(problem(
                "unexpected_rename_changes",
                "fit.name",
                "The title update did not change exactly one row. The rename was rolled back.",
            ));
        }
        let written = read_fit_with_revisions(&tx, id)?;
        let (saved_revision, written_pilot_revision) =
            saved_revisions(command.fit_id, &written, &settings)?;
        if changed != 1
            || written.title != command.name
            || saved_revision == fit_revision
            || written_pilot_revision != pilot_revision
            || content_hash(&written.fit, "fit")? != content_hash(&loaded.fit, "fit")?
        {
            return Err(problem(
                "save_failed",
                "fit",
                "The saved graph did not match the requested rename.",
            ));
        }
        let receipt = OfflineSaveReceipt {
            operation_id: command.operation_id.clone(),
            profile_generation: self.generation.clone(),
            request_hash,
            saved_fit_id: command.fit_id,
            saved_revision,
            backup_id,
            backup_attestation,
            open_after_save: false,
            replacement: None,
            renamed: Some(RenamedFit {
                previous_name: loaded.title,
                name: command.name.clone(),
            }),
            copied_from: None,
            deleted: None,
            undo_revisions: None,
            history_step: None,
            recovered_from: None,
        };
        self.stage_fit_receipt(&tx, &key, &receipt, &settings, cancellation)?;
        if tx.total_changes().checked_sub(after_update) != Some(1) {
            return Err(problem(
                "unexpected_rename_changes",
                "operation_id",
                "Recording the rename receipt did not change exactly one row. The rename was rolled back.",
            ));
        }
        check_commit(tx.commit(), &db)?;
        Ok(RenameWrite::Committed(Box::new(receipt)))
    }
}
