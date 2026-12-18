//! Atomic edits to a registered offline combat library.
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Connection, CoordinatedOfflineProfile, Issue, TransactionBehavior, acquire_lease, backup_error,
    begin_error, check_cancel, check_commit, check_library_operation_id, check_schema,
    combat_clear,
    combat_profile_import::{
        RECEIPT_SCHEMA, check_combat_table, check_table, read_receipt, reject_side_effects,
    },
    connect, content_hash, params, problem, pyfa_modified_now,
    recovery_graph::{finish_backup, publish_backup},
    storage_error, unknown_outcome, unknown_outcome_issue, validate_operation_id, write_connection,
};
use crate::preview::{
    CombatImportReceipt, CombatProfileEdit, CombatProfileEditOutcome, CombatProfileKind,
    EditedCombatProfiles,
    combat_profile_edit::{
        CombatEditCommit, StoredCombatProfile, combat_table, dangling_fit_reference, fit_uses_row,
        plan_edit, read_row,
    },
};

const UNSUPPORTED: &str = "unsupported_combat_profile_edit";

#[derive(Deserialize, Serialize)]
struct RecordedEdit {
    request_hash: String,
    result: EditedCombatProfiles,
}

pub(super) fn receipt_key(operation_id: &str) -> String {
    format!("rufa.combat_profile_edit.v1/{operation_id}")
}

pub(in crate::preview) fn check_edit_schema(
    db: &Connection,
    kind: CombatProfileKind,
) -> Result<(), Issue> {
    check_table(db, "miscdata", RECEIPT_SCHEMA, UNSUPPORTED)?;
    let table = check_edit_table(db, kind)?;
    reject_side_effects(db, table, UNSUPPORTED)
}

pub(in crate::preview) fn check_edit_table(
    db: &Connection,
    kind: CombatProfileKind,
) -> Result<&'static str, Issue> {
    check_combat_table(db, kind, UNSUPPORTED)
}

impl CoordinatedOfflineProfile {
    pub(in crate::preview) fn edit_combat_profiles(
        &self,
        command: CombatEditCommit<'_>,
        cancellation: &CancellationToken,
    ) -> Result<EditedCombatProfiles, Issue> {
        validate_operation_id(command.operation_id)?;
        check_cancel(cancellation)?;
        let profile = self.storage.directory();
        let _lease = acquire_lease(profile)?;
        self.check_identity()?;
        let CombatEditCommit {
            request,
            operation_id,
            expected_revision,
        } = command;
        if request.generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "Use the profile generation for the registered offline attachment.",
            ));
        }
        let key = receipt_key(operation_id);
        let request_hash = format!(
            "{:x}",
            content_hash(
                &(
                    request.generation,
                    request.kind,
                    request.edit,
                    expected_revision
                ),
                "edit",
            )?
        );
        let (mut db, backup_source) = write_connection(profile)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_table(&tx, "miscdata", RECEIPT_SCHEMA, UNSUPPORTED)?;
        check_cancel(cancellation)?;
        if let Some(value) = read_receipt(&tx, &key)? {
            let mut recorded: RecordedEdit = serde_json::from_str(&value).map_err(storage_error)?;
            if recorded.request_hash == request_hash
                && recorded.result.receipt.as_ref().is_some_and(|receipt| {
                    receipt.operation_id == operation_id
                        && receipt.profile_generation == self.generation
                })
            {
                if matches!(request.edit, CombatProfileEdit::Clear {}) {
                    let result = &mut recorded.result;
                    if result.kind != request.kind
                        || result.library_revision != expected_revision
                        || result.outcome != CombatProfileEditOutcome::Committed
                        || result.before.is_some()
                        || result.after.is_some()
                    {
                        return Err(operation_id_conflict());
                    }
                    let clear = result
                        .clear
                        .as_mut()
                        .filter(|counts| counts.remove > 0 && counts.current_rows == 0)
                        .ok_or_else(operation_id_conflict)?;
                    check_edit_table(&tx, request.kind)?;
                    clear.current_rows = combat_clear::row_count(&tx, request.kind)?;
                    check_cancel(cancellation)?;
                }
                self.check_identity()?;
                return Ok(recorded.result);
            }
            return Err(operation_id_conflict());
        }
        check_library_operation_id(&tx, operation_id, &key)?;
        if expected_revision.len() != 64 {
            return Err(problem(
                "library_conflict",
                "expected_library_revision",
                "Use the library revision returned by a fresh combat profile edit preview.",
            ));
        }

        check_edit_schema(&tx, request.kind)?;
        let mut plan = plan_edit(&tx, request, Some(expected_revision), cancellation)?;
        check_cancel(cancellation)?;
        if plan.result.outcome == CombatProfileEditOutcome::Unchanged {
            self.check_identity()?;
            return Ok(plan.result);
        }

        let (backup_id, backup_sha256, backup) =
            self.attest_library_backup(&backup_source, cancellation, |backup_db| {
                plan_edit(backup_db, request, Some(expected_revision), cancellation)
                    .map(|_| ())
                    .map_err(|issue| {
                        if issue.code == "cancelled" {
                            issue
                        } else {
                            backup_error(format!(
                                "The backup could not confirm the combat profile edit preimage: {}",
                                issue.detail
                            ))
                        }
                    })
            })?;
        check_cancel(cancellation)?;

        let before = tx.total_changes();
        let (id, changed) = if let Some(clear) = &mut plan.result.clear {
            let removed = combat_clear::apply(&tx, request.kind, cancellation)?;
            if removed != clear.remove {
                return Err(unexpected_rows());
            }
            clear.current_rows = 0;
            (None, removed)
        } else {
            let timestamp = pyfa_modified_now(&tx)?;
            let id = apply_edit(
                &tx,
                request.kind,
                request.edit,
                plan.after.as_mut(),
                &timestamp,
            )?;
            if matches!(
                request.edit,
                CombatProfileEdit::Create { .. } | CombatProfileEdit::Copy { .. }
            ) && plan.allocated_id != Some(id)
                && let Some(fit_id) = fit_uses_row(&tx, request.kind, id, cancellation)?
            {
                return Err(dangling_fit_reference(id, fit_id));
            }
            (Some(id), 1)
        };
        plan.result.outcome = CombatProfileEditOutcome::Committed;
        plan.result.after = plan.after.as_ref().map(|row| row.view(request.kind));
        plan.result.receipt = Some(CombatImportReceipt {
            operation_id: operation_id.to_owned(),
            profile_generation: self.generation.clone(),
            backup_id,
            backup_sha256,
        });
        let recorded = RecordedEdit {
            request_hash,
            result: plan.result,
        };
        let value = serde_json::to_string(&recorded).map_err(storage_error)?;
        tx.execute(
            "INSERT OR ABORT INTO miscdata (fieldName,fieldValue) VALUES (?1,?2)",
            params![key, value],
        )
        .map_err(storage_error)?;
        if tx.total_changes().checked_sub(before) != Some(changed + 1) {
            return Err(unexpected_rows());
        }
        verify_edit(&tx, request.kind, id, plan.after.as_ref())?;
        self.check_identity()?;
        let (tx, backup) = publish_backup(tx, Some(backup), cancellation)?;
        finish_backup(backup, check_commit(tx.commit(), &db))?;

        let mut reader = connect(profile).map_err(unknown_outcome_issue)?;
        let snapshot = reader.transaction().map_err(unknown_outcome)?;
        if read_receipt(&snapshot, &key)
            .map_err(unknown_outcome_issue)?
            .as_deref()
            != Some(value.as_str())
        {
            return Err(unknown_outcome(
                "A fresh reader did not confirm the combat profile edit receipt.",
            ));
        }
        verify_edit(&snapshot, request.kind, id, plan.after.as_ref())
            .map_err(unknown_outcome_issue)?;
        self.check_identity().map_err(unknown_outcome_issue)?;
        Ok(recorded.result)
    }
}

fn apply_edit(
    db: &Connection,
    kind: CombatProfileKind,
    edit: &CombatProfileEdit,
    after: Option<&mut StoredCombatProfile>,
    timestamp: &str,
) -> Result<i64, Issue> {
    let table = combat_table(kind);
    let (id, changed) = match (edit, after) {
        (CombatProfileEdit::Delete { id }, None) => (
            *id,
            db.execute(&format!("DELETE FROM {table} WHERE ID=?1"), [id])
                .map_err(storage_error)?,
        ),
        (CombatProfileEdit::Rename { id, .. }, Some(row)) => {
            row.modified = Some(timestamp.to_owned());
            let [em, thermal, kinetic, explosive] = row.amounts;
            let changed = match kind {
                CombatProfileKind::DamagePatterns => db.execute(
                    "UPDATE OR ABORT damagePatterns SET name=?1, emAmount=?2, thermalAmount=?3,
                        kineticAmount=?4, explosiveAmount=?5, modified=?6 WHERE ID=?7",
                    params![row.name, em, thermal, kinetic, explosive, row.modified, id],
                ),
                CombatProfileKind::Targets => db.execute(
                    "UPDATE OR ABORT targetResists SET name=?1, modified=?2 WHERE ID=?3",
                    params![row.name, row.modified, id],
                ),
            }
            .map_err(storage_error)?;
            (*id, changed)
        }
        (CombatProfileEdit::Update { id, .. }, Some(row)) => {
            row.modified = Some(timestamp.to_owned());
            let [em, thermal, kinetic, explosive] = row.amounts;
            let [speed, signature, radius, hp] = row.geometry;
            let changed = match kind {
                CombatProfileKind::DamagePatterns => db.execute(
                    "UPDATE OR ABORT damagePatterns SET emAmount=?1, thermalAmount=?2,
                        kineticAmount=?3, explosiveAmount=?4, modified=?5 WHERE ID=?6",
                    params![em, thermal, kinetic, explosive, row.modified, id],
                ),
                CombatProfileKind::Targets => db.execute(
                    "UPDATE OR ABORT targetResists SET emAmount=?1, thermalAmount=?2,
                        kineticAmount=?3, explosiveAmount=?4, maxVelocity=?5, signatureRadius=?6,
                        radius=?7, hp=?8, modified=?9 WHERE ID=?10",
                    params![
                        em,
                        thermal,
                        kinetic,
                        explosive,
                        speed,
                        signature,
                        radius,
                        hp,
                        row.modified,
                        id
                    ],
                ),
            }
            .map_err(storage_error)?;
            (*id, changed)
        }
        (CombatProfileEdit::Create { .. } | CombatProfileEdit::Copy { .. }, Some(row)) => {
            row.created = Some(timestamp.to_owned());
            if matches!(edit, CombatProfileEdit::Copy { .. }) {
                // Pyfa creates the copy and then renames it to the destination.
                row.modified = row.created.clone();
            }
            let [em, thermal, kinetic, explosive] = row.amounts;
            let [speed, signature, radius, hp] = row.geometry;
            let changed = match kind {
                CombatProfileKind::DamagePatterns => db.execute(
                    "INSERT OR ABORT INTO damagePatterns (name, emAmount, thermalAmount, kineticAmount,
                        explosiveAmount, created, modified) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                    params![row.name, em, thermal, kinetic, explosive, row.created, row.modified],
                ),
                CombatProfileKind::Targets => db.execute(
                    "INSERT OR ABORT INTO targetResists (name, emAmount, thermalAmount, kineticAmount,
                        explosiveAmount, maxVelocity, signatureRadius, radius, hp, created, modified)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                    params![row.name, em, thermal, kinetic, explosive, speed, signature, radius, hp, row.created, row.modified],
                ),
            }.map_err(storage_error)?;
            let id = db.last_insert_rowid();
            row.id = Some(id);
            (id, changed)
        }
        _ => return Err(unexpected_rows()),
    };
    if changed != 1 {
        return Err(unexpected_rows());
    }
    Ok(id)
}

fn verify_edit(
    db: &Connection,
    kind: CombatProfileKind,
    id: Option<i64>,
    expected: Option<&StoredCombatProfile>,
) -> Result<(), Issue> {
    let verified = match id {
        Some(id) => read_row(db, kind, id)?.as_ref() == expected,
        None => expected.is_none() && combat_clear::row_count(db, kind)? == 0,
    };
    if !verified {
        return Err(unexpected_rows());
    }
    Ok(())
}

fn operation_id_conflict() -> Issue {
    problem(
        "operation_id_conflict",
        "operation_id",
        "Use a new operation ID for changed inputs or a different operation.",
    )
}

fn unexpected_rows() -> Issue {
    problem(
        "unexpected_combat_profile_changes",
        "profile",
        "The saved combat profile or receipt did not match the planned edit.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_schema_accepts_indexes_and_receipt_triggers_that_block_edits() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE users (ID INTEGER PRIMARY KEY);
             CREATE TABLE miscdata (fieldName VARCHAR NOT NULL, fieldValue VARCHAR,
                PRIMARY KEY (fieldName));
             CREATE TABLE targetResists (ID INTEGER NOT NULL, name VARCHAR, emAmount FLOAT,
                thermalAmount FLOAT, kineticAmount FLOAT, explosiveAmount FLOAT, maxVelocity FLOAT,
                signatureRadius FLOAT, radius FLOAT, hp FLOAT, ownerID INTEGER, created DATETIME,
                modified DATETIME, PRIMARY KEY (ID), FOREIGN KEY(ownerID) REFERENCES users (ID));
             INSERT INTO targetResists (ID, name) VALUES (1, 'Stored target');",
        )
        .unwrap();
        let kind = CombatProfileKind::Targets;
        for sql in [
            "CREATE INDEX extra_names ON targetResists(name)",
            "CREATE TRIGGER audit_receipt AFTER UPDATE ON miscdata BEGIN SELECT 1; END",
        ] {
            let tx = db.unchecked_transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            check_edit_table(&tx, kind).unwrap();
            assert_eq!(
                read_row(&tx, kind, 1).unwrap().unwrap().name.as_deref(),
                Some("Stored target")
            );
            assert_eq!(check_edit_schema(&tx, kind).unwrap_err().code, UNSUPPORTED);
        }
    }
}
