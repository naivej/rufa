//! Atomic implant-set import under the registered offline profile lease.
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Connection, CoordinatedOfflineProfile, Issue, TransactionBehavior, acquire_lease, backup_error,
    begin_error, character_skill_edit, check_cancel, check_commit, check_schema,
    combat_profile_edit, combat_profile_import, connect, content_hash, has_receipt_key, params,
    problem, pyfa_modified_now, recovery_graph::finish_backup, storage_error, unknown_outcome,
    unknown_outcome_issue, write_connection,
};
use crate::preview::{
    Preview,
    implant_set_import::{
        ImplantImportReceipt, ImportOutcome, ImportPlan, ImportedSavedImplantSets, Library,
        LibraryCommit, SavedImplant, SavedSet, library_revision, read_library,
    },
};

// The bounded input can expand sixfold in JSON, plus the bounded line outcomes.
const MAX_RECEIPT_BYTES: i64 = 512 * 1024;

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
struct RecordedImport {
    request_hash: String,
    result: ImportedSavedImplantSets,
}

pub(super) fn receipt_key(operation_id: &str) -> String {
    format!("rufa.implant_set_import.v1/{operation_id}")
}

fn lookup(db: &Connection, key: &str) -> Result<Option<RecordedImport>, Issue> {
    let value = db
        .query_row(
            "SELECT CASE WHEN octet_length(fieldValue) <= ?1 THEN fieldValue END
         FROM miscdata WHERE fieldName=?2",
            params![MAX_RECEIPT_BYTES, key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(storage_error)?;
    value
        .map(|record| serde_json::from_str(&record).map_err(storage_error))
        .transpose()
}

impl CoordinatedOfflineProfile {
    pub(in crate::preview) fn import_implant_sets(
        &self,
        preview: &Preview,
        command: LibraryCommit<'_>,
        cancellation: &CancellationToken,
    ) -> Result<ImportedSavedImplantSets, Issue> {
        check_cancel(cancellation)?;
        let profile = self.storage.directory();
        let _lease = acquire_lease(profile)?;
        self.check_identity()?;
        if command.profile_generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "The implant set import refers to a different profile generation.",
            ));
        }
        let key = receipt_key(command.operation_id);
        let request_hash = format!(
            "{:x}",
            content_hash(
                &(
                    command.profile_generation,
                    command.expected_revision,
                    command.text
                ),
                "text"
            )?
        );
        let mut db = write_connection(profile)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_cancel(cancellation)?;
        if let Some(recorded) = lookup(&tx, &key)? {
            if recorded.request_hash == request_hash
                && recorded.result.receipt.as_ref().is_some_and(|receipt| {
                    receipt.operation_id == command.operation_id
                        && receipt.profile_generation == self.generation
                })
            {
                return Ok(recorded.result);
            }
            return Err(operation_id_conflict());
        }
        if has_receipt_key(&tx, &format!("rufa.operation.v1/{}", command.operation_id))?
            || has_receipt_key(
                &tx,
                &combat_profile_import::receipt_key(command.operation_id),
            )?
            || has_receipt_key(&tx, &combat_profile_edit::receipt_key(command.operation_id))?
            || has_receipt_key(
                &tx,
                &character_skill_edit::receipt_key(command.operation_id),
            )?
        {
            return Err(operation_id_conflict());
        }

        let clipboard = preview.parse_implant_sets(command.text)?;
        let names = clipboard.names.clone();
        let mut library = read_library(&tx, &names, cancellation)?;
        let mut plan = preview.plan_implant_sets(clipboard, &library)?;
        if command.expected_revision != plan.result.library_revision {
            return Err(problem(
                "library_conflict",
                "expected_library_revision",
                "The clipboard text or its named saved sets changed. Preview the clipboard text again.",
            ));
        }
        plan.result.outcome = plan.commit_outcome();
        if matches!(
            plan.result.outcome,
            ImportOutcome::Unchanged | ImportOutcome::NoSets
        ) {
            return Ok(plan.result);
        }
        reject_triggers(&tx)?;

        let (backup_id, backup_sha256, backup) =
            self.attest_library_backup(&tx, cancellation, |backup_db| {
                if library_revision(
                    command.text,
                    &read_library(backup_db, &names, cancellation)?,
                )? != plan.result.library_revision
                {
                    return Err(backup_error(
                        "The backup does not contain the expected implant set revision.",
                    ));
                }
                Ok(())
            })?;
        check_cancel(cancellation)?;
        let before = tx.total_changes();
        let expected_rows = write_additions(&tx, &mut plan, &mut library, cancellation)?;
        if read_library(&tx, &names, cancellation)? != library {
            return Err(unexpected_rows());
        }

        plan.result.receipt = Some(ImplantImportReceipt {
            operation_id: command.operation_id.to_owned(),
            profile_generation: self.generation.clone(),
            backup_id,
            backup_sha256,
        });
        let recorded = RecordedImport {
            request_hash,
            result: plan.result,
        };
        let value = serde_json::to_string(&recorded).map_err(storage_error)?;
        if value.len() > MAX_RECEIPT_BYTES as usize {
            return Err(problem(
                "resource_limit",
                "text",
                "The import receipt exceeds 64 KiB.",
            ));
        }
        tx.execute(
            "INSERT OR ABORT INTO miscdata (fieldName, fieldValue) VALUES (?1, ?2)",
            params![key, value],
        )
        .map_err(storage_error)?;
        if tx.total_changes().checked_sub(before) != Some(expected_rows + 1) {
            return Err(unexpected_rows());
        }
        self.check_identity()?;
        check_cancel(cancellation)?;
        let backup = backup.publish_for_commit().map_err(backup_error)?;
        if let Err(issue) = check_cancel(cancellation) {
            tx.rollback().map_err(storage_error)?;
            backup.remove_after_rollback().map_err(backup_error)?;
            return Err(issue);
        }
        finish_backup(Some(backup), check_commit(tx.commit(), &db))?;

        let mut reader = connect(profile).map_err(unknown_outcome_issue)?;
        let snapshot = reader.transaction().map_err(unknown_outcome)?;
        if lookup(&snapshot, &key)
            .map_err(unknown_outcome_issue)?
            .as_ref()
            != Some(&recorded)
            || read_library(&snapshot, &names, &CancellationToken::new())
                .map_err(unknown_outcome_issue)?
                != library
        {
            return Err(unknown_outcome(
                "The fresh reader did not confirm the saved sets and receipt.",
            ));
        }
        self.check_identity().map_err(unknown_outcome_issue)?;
        Ok(recorded.result)
    }
}

fn reject_triggers(db: &Connection) -> Result<(), Issue> {
    let triggered = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='trigger'
         AND tbl_name COLLATE NOCASE IN ('implantSets','implantSetMap','implants','miscdata'))",
            [],
            |row| row.get::<_, bool>(0),
        )
        .map_err(storage_error)?;
    if triggered {
        return Err(problem(
            "unsupported_implant_set_import",
            "profile.schema",
            "A trigger on the saved implant library or receipt can change other profile data.",
        ));
    }
    Ok(())
}

fn write_additions(
    db: &Connection,
    plan: &mut ImportPlan,
    library: &mut Library,
    cancellation: &CancellationToken,
) -> Result<u64, Issue> {
    let timestamp = pyfa_modified_now(db)?;
    let mut count = 0;
    for (block, additions) in plan.result.blocks.iter_mut().zip(&plan.additions) {
        check_cancel(cancellation)?;
        let set_id = if let Some(id) = block.set_id {
            id
        } else {
            db.execute(
                "INSERT OR ABORT INTO implantSets (name, created) VALUES (?1, ?2)",
                params![block.name, timestamp],
            )
            .map_err(storage_error)?;
            let id = db.last_insert_rowid();
            block.set_id = Some(id);
            library.insert(
                id,
                SavedSet {
                    name: block.name.clone(),
                    implants: Vec::new(),
                },
            );
            count += 1;
            id
        };
        let set = library
            .get_mut(&set_id)
            .expect("planned a saved implant set");
        for &type_id in additions {
            db.execute(
                "INSERT OR ABORT INTO implants (itemID, active, created) VALUES (?1, 1, ?2)",
                params![type_id, timestamp],
            )
            .map_err(storage_error)?;
            let id = db.last_insert_rowid();
            db.execute(
                "INSERT OR ABORT INTO implantSetMap (setID, implantID) VALUES (?1, ?2)",
                params![set_id, id],
            )
            .map_err(storage_error)?;
            set.implants.push(SavedImplant {
                id,
                type_id: Some(type_id.into()),
                active: Some(1),
            });
            count += 2;
        }
    }
    Ok(count)
}

fn operation_id_conflict() -> Issue {
    problem(
        "operation_id_conflict",
        "operation_id",
        "Use a new operation ID for changed import inputs or a different operation.",
    )
}

fn unexpected_rows() -> Issue {
    problem(
        "unexpected_implant_set_changes",
        "profile",
        "The import changed rows outside the planned sets and receipt.",
    )
}
