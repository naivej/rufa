//! Save an atomic character skill edit under the managed offline lease.
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Connection, CoordinatedOfflineProfile, Issue, TransactionBehavior, acquire_lease, backup_error,
    begin_error, check_cancel, check_commit, check_schema, combat_profile_edit,
    combat_profile_import::{self, RECEIPT_SCHEMA, check_table, read_receipt},
    connect, content_hash, has_receipt_key, implant_set_import, params, problem, pyfa_modified_now,
    recovery_graph::{finish_backup, publish_backup},
    storage_error, unknown_outcome, unknown_outcome_issue, write_connection,
};
use crate::preview::{
    character_skill_edit::{
        CharacterSkillEditOutcome, CharacterSkillEditReceipt, EditedCharacterSkills,
        SavedSkillSource, SkillEditCommit, check_strict_levels, plan_edit, read_levels,
        strict_levels,
    },
    skill_text::SkillIndex,
};

const UNSUPPORTED: &str = "unsupported_character_skill_edit";
const SKILL_SCHEMA: &str = "
    CREATE TABLE characterSkills (characterID INTEGER NOT NULL, itemID INTEGER NOT NULL,
        _Skill__level INTEGER, created DATETIME, modified DATETIME, PRIMARY KEY (characterID, itemID),
        FOREIGN KEY (characterID) REFERENCES characters (ID))";

#[derive(Deserialize, Serialize)]
struct RecordedEdit {
    request_hash: String,
    result: EditedCharacterSkills,
}

pub(super) fn receipt_key(operation_id: &str) -> String {
    format!("rufa.character_skill_edit.v1/{operation_id}")
}

pub(in crate::preview) fn character_skill_raw_revision(
    db: &Connection,
    id: i64,
) -> Result<String, Issue> {
    super::super::raw_rows_revision(
        db,
        id,
        &[
            "SELECT * FROM characters WHERE ID=?1 ORDER BY ID",
            "SELECT * FROM characterSkills WHERE characterID=?1 ORDER BY itemID",
            "SELECT ssoCharacterID FROM ssoCharacterMap WHERE characterID=?1 ORDER BY ssoCharacterID",
        ],
    )
}

pub(in crate::preview) fn check_character_skill_schema(db: &Connection) -> Result<(), Issue> {
    check_table(db, "miscdata", RECEIPT_SCHEMA, UNSUPPORTED)?;
    check_table(db, "characterSkills", SKILL_SCHEMA, UNSUPPORTED)?;
    let trigger = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
            WHERE type='trigger' AND tbl_name COLLATE NOCASE IN ('characterSkills', 'miscdata'))",
            [],
            |row| row.get::<_, bool>(0),
        )
        .map_err(storage_error)?;
    if trigger {
        return Err(problem(
            UNSUPPORTED,
            "profile.schema",
            "A trigger on characterSkills or miscdata can change other profile data during a skill edit.",
        ));
    }
    Ok(())
}

impl CoordinatedOfflineProfile {
    pub(in crate::preview) fn edit_character_skills(
        &self,
        command: SkillEditCommit<'_>,
        index: &SkillIndex,
        cancellation: &CancellationToken,
    ) -> Result<EditedCharacterSkills, Issue> {
        check_cancel(cancellation)?;
        let profile = self.storage.directory();
        let _lease = acquire_lease(profile)?;
        self.check_identity()?;
        let SkillEditCommit {
            request,
            expected_revision,
            operation_id,
        } = command;
        if request.generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "Use the generation of the registered offline profile.",
            ));
        }
        let key = receipt_key(operation_id);
        let request_hash = format!(
            "{:x}",
            content_hash(
                &(
                    request.generation,
                    request.character_id,
                    request.changes,
                    expected_revision,
                ),
                "changes"
            )?
        );
        let mut db = write_connection(profile)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_table(&tx, "miscdata", RECEIPT_SCHEMA, UNSUPPORTED)?;
        check_cancel(cancellation)?;
        if let Some(value) = read_receipt(&tx, &key)? {
            let recorded: RecordedEdit = serde_json::from_str(&value).map_err(storage_error)?;
            if recorded.request_hash == request_hash
                && recorded.result.receipt.as_ref().is_some_and(|receipt| {
                    receipt.operation_id == operation_id
                        && receipt.profile_generation == self.generation
                })
            {
                self.check_identity()?;
                return Ok(recorded.result);
            }
            return Err(operation_id_conflict());
        }
        for key in [
            format!("rufa.operation.v1/{operation_id}"),
            implant_set_import::receipt_key(operation_id),
            combat_profile_import::receipt_key(operation_id),
            combat_profile_edit::receipt_key(operation_id),
        ] {
            if has_receipt_key(&tx, &key)? {
                return Err(operation_id_conflict());
            }
        }

        check_character_skill_schema(&tx)?;
        let strict = strict_levels(profile)?;
        let mut plan = plan_edit(
            &tx,
            request,
            Some(expected_revision),
            strict,
            index,
            cancellation,
        )?;
        if plan.result.outcome == CharacterSkillEditOutcome::Unchanged {
            check_strict_levels(profile, strict)?;
            self.check_identity()?;
            check_cancel(cancellation)?;
            return Ok(plan.result);
        }
        let id = request.character_id;
        let (backup_id, backup_sha256, backup) =
            self.attest_library_backup(&tx, cancellation, |db| {
                if character_skill_raw_revision(db, id)
                    .map_err(|issue| backup_error(issue.detail))?
                    != plan.raw_preimage
                {
                    return Err(backup_error(
                        "The backup did not confirm the saved character skill preimage.",
                    ));
                }
                Ok(())
            })?;

        let before = tx.total_changes();
        let created = pyfa_modified_now(&tx)?;
        let modified = pyfa_modified_now(&tx)?;
        for change in &plan.result.changes {
            check_cancel(cancellation)?;
            let written = match change.before.source {
                SavedSkillSource::Default => tx.execute(
                    "INSERT OR ABORT INTO characterSkills (characterID, itemID, \"_Skill__level\", created, modified)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, change.type_id, change.after.level, created, plan.writes[&change.type_id].then_some(&modified)],
                ),
                SavedSkillSource::Saved => tx.execute(
                    "UPDATE OR ABORT characterSkills SET \"_Skill__level\"=?3, modified=?4
                     WHERE characterID=?1 AND itemID=?2 AND \"_Skill__level\" IS ?5",
                    params![id, change.type_id, change.after.level, modified, change.before.level],
                ),
            }.map_err(storage_error)?;
            if written != 1 {
                return Err(unexpected_rows());
            }
        }
        if read_levels(&tx, id)? != plan.stored {
            return Err(unexpected_rows());
        }
        let written_revision = character_skill_raw_revision(&tx, id)?;
        let expected_changes = plan.result.changes.len() as u64 + 1;
        plan.result.outcome = CharacterSkillEditOutcome::Committed;
        plan.result.receipt = Some(CharacterSkillEditReceipt {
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
            "INSERT OR ABORT INTO miscdata (fieldName, fieldValue) VALUES (?1, ?2)",
            params![key, value],
        )
        .map_err(storage_error)?;
        if tx.total_changes().checked_sub(before) != Some(expected_changes) {
            return Err(unexpected_rows());
        }
        check_strict_levels(profile, strict)?;
        self.check_identity()?;
        let (tx, backup) = publish_backup(tx, Some(backup), cancellation)?;
        finish_backup(backup, check_commit(tx.commit(), &db))?;

        let mut reader = connect(profile).map_err(unknown_outcome_issue)?;
        let snapshot = reader.transaction().map_err(unknown_outcome)?;
        if read_receipt(&snapshot, &key)
            .map_err(unknown_outcome_issue)?
            .as_deref()
            != Some(value.as_str())
            || character_skill_raw_revision(&snapshot, id).map_err(unknown_outcome_issue)?
                != written_revision
        {
            return Err(unknown_outcome(
                "A fresh database reader did not confirm the saved skills and receipt.",
            ));
        }
        self.check_identity().map_err(unknown_outcome_issue)?;
        Ok(recorded.result)
    }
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
        "unexpected_character_skill_changes",
        "profile",
        "The skill rows or receipt did not match the planned edit. The operation was rolled back.",
    )
}
