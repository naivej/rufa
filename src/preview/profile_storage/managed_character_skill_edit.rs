//! Save an atomic character skill edit under the managed offline lease.
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Connection, CoordinatedOfflineProfile, Issue, TransactionBehavior, acquire_lease, backup_error,
    begin_error, check_cancel, check_commit, check_library_operation_id, check_schema,
    combat_profile_import::{RECEIPT_SCHEMA, check_table, read_receipt},
    connect, content_hash, params, problem, pyfa_modified_now,
    recovery_graph::{finish_backup, publish_backup},
    storage_error, unknown_outcome, unknown_outcome_issue, write_connection,
};
use crate::preview::{
    character_refresh::{SkillRefresh, refresh_conflict, refresh_preimage},
    character_skill_edit::{
        CharacterSkillEditOutcome, CharacterSkillEditReceipt, EditedCharacterSkills,
        SavedSkillSource, SkillEditCommit, SkillEditRequest, SkillSource, character_conflict,
        check_strict_levels, plan_edit, read_levels, strict_levels,
    },
    skill_text::SkillIndex,
};

const UNSUPPORTED: &str = "unsupported_character_skill_edit";
const SKILL_SCHEMA: &str = "
    CREATE TABLE characterSkills (characterID INTEGER NOT NULL, itemID INTEGER NOT NULL,
        _Skill__level INTEGER, created DATETIME, modified DATETIME, PRIMARY KEY (characterID, itemID),
        FOREIGN KEY (characterID) REFERENCES characters (ID))";
pub(super) const CHARACTER_SKILL_ROWS: [&str; 3] = [
    "SELECT * FROM characters WHERE ID=?1 ORDER BY ID",
    "SELECT * FROM characterSkills WHERE characterID=?1 ORDER BY itemID",
    "SELECT ssoCharacterID FROM ssoCharacterMap WHERE characterID=?1 ORDER BY ssoCharacterID",
];

#[derive(Deserialize, Serialize)]
struct RecordedEdit {
    request_hash: String,
    result: EditedCharacterSkills,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh: Option<SkillRefresh>,
}

pub(super) fn receipt_key(operation_id: &str) -> String {
    format!("rufa.character_skill_edit.v1/{operation_id}")
}

pub(in crate::preview) fn character_skill_raw_revision(
    db: &Connection,
    id: i64,
) -> Result<String, Issue> {
    super::super::raw_rows_revision(db, id, &CHARACTER_SKILL_ROWS)
}

pub(super) fn check_character_skill_tables(
    db: &Connection,
    issue: &'static str,
) -> Result<(), Issue> {
    check_table(db, "miscdata", RECEIPT_SCHEMA, issue)?;
    check_table(db, "characterSkills", SKILL_SCHEMA, issue)
}

pub(in crate::preview) fn check_character_skill_schema(db: &Connection) -> Result<(), Issue> {
    check_character_skill_tables(db, UNSUPPORTED)?;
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
    ) -> Result<(EditedCharacterSkills, Option<SkillRefresh>), Issue> {
        check_cancel(cancellation)?;
        let profile = self.storage.directory();
        let _lease = acquire_lease(profile)?;
        self.check_identity()?;
        let SkillEditCommit {
            generation,
            character_id: id,
            source,
            expected_revision,
            operation_id,
        } = command;
        if generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "Use the generation of the registered offline profile.",
            ));
        }
        let key = receipt_key(operation_id);
        // Keep the manual request hash byte-compatible with existing receipts. A refresh
        // uses its own domain and binds the selected EVE ID, never the session handle.
        let request_hash = match source {
            SkillSource::Manual(changes) => {
                content_hash(&(generation, id, changes, expected_revision), "changes")?
            }
            SkillSource::Refresh {
                eve_character_id, ..
            } => content_hash(
                &(
                    "esi_refresh",
                    generation,
                    id,
                    eve_character_id,
                    expected_revision,
                ),
                "expected_character_revision",
            )?,
        };
        let request_hash = format!("{request_hash:x}");
        let (mut db, backup_source) = write_connection(profile)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_table(&tx, "miscdata", RECEIPT_SCHEMA, UNSUPPORTED)?;
        check_cancel(cancellation)?;
        if let Some(value) = read_receipt(&tx, &key)? {
            let recorded: RecordedEdit = serde_json::from_str(&value).map_err(storage_error)?;
            if recorded.request_hash == request_hash
                && matches!(source, SkillSource::Refresh { .. }) == recorded.refresh.is_some()
                && recorded.result.receipt.as_ref().is_some_and(|receipt| {
                    receipt.operation_id == operation_id
                        && receipt.profile_generation == self.generation
                })
            {
                self.check_identity()?;
                return Ok((recorded.result, recorded.refresh));
            }
            return Err(operation_id_conflict());
        }
        check_library_operation_id(&tx, operation_id, &key)?;

        let revision = |db: &Connection| match source {
            SkillSource::Manual(_) => character_skill_raw_revision(db, id),
            SkillSource::Refresh {
                eve_character_id, ..
            } => refresh_preimage(db, id, eve_character_id).map(|(_, hash)| hash),
        };
        let mut plan = match source {
            SkillSource::Manual(changes) => {
                check_character_skill_schema(&tx)?;
                plan_edit(
                    &tx,
                    SkillEditRequest {
                        generation,
                        character_id: id,
                        changes,
                    },
                    Some(expected_revision),
                    strict_levels(profile)?,
                    index,
                    cancellation,
                )?
            }
            SkillSource::Refresh {
                eve_character_id,
                prepared,
            } => {
                let prepared = prepared.ok_or_else(|| problem(
                    "esi_preview_required", "expected_character_revision",
                    "There is no matching receipt or current Get Skills preview. Check the saved character and preview again on a connected account.",
                ))?;
                super::check_refresh_schema(&tx)?;
                prepared.checked_plan(
                    generation,
                    id,
                    eve_character_id,
                    expected_revision,
                    revision(&tx).map_err(|error| {
                        if matches!(
                            error.code,
                            "esi_link_mismatch"
                                | "esi_character_not_saved"
                                | "ambiguous_esi_character"
                                | "invalid_esi_link"
                                | "ambiguous_esi_link"
                        ) {
                            refresh_conflict()
                        } else {
                            error
                        }
                    })?,
                )?
            }
        };
        let strict = plan.result.strict_skill_levels;
        let check_preferences = || {
            if matches!(source, SkillSource::Manual(_)) {
                check_strict_levels(profile, strict, character_conflict)?;
            }
            Ok::<(), Issue>(())
        };
        if plan.result.outcome == CharacterSkillEditOutcome::Unchanged {
            check_preferences()?;
            self.check_identity()?;
            check_cancel(cancellation)?;
            return Ok((plan.result, plan.refresh));
        }
        let (backup_id, backup_sha256, backup) =
            self.attest_library_backup(&backup_source, cancellation, |db| {
                if revision(db).map_err(|issue| backup_error(issue.detail))? != plan.raw_preimage {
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
        let security_change = plan
            .refresh
            .as_ref()
            .filter(|refresh| refresh.previous_security_status != refresh.security_status);
        if let Some(change) = security_change {
            let count = tx.execute(
                "UPDATE OR ABORT characters SET secStatus=?2, modified=?3 WHERE ID=?1 AND secStatus IS ?4",
                params![id, change.security_status, modified, change.previous_security_status],
            ).map_err(storage_error)?;
            let stored: Option<f64> = tx
                .query_row(
                    "SELECT secStatus FROM characters WHERE ID=?1",
                    [id],
                    |row| row.get(0),
                )
                .map_err(storage_error)?;
            if count != 1 || stored != change.security_status {
                return Err(unexpected_rows());
            }
        }
        if read_levels(&tx, id)? != plan.stored {
            return Err(unexpected_rows());
        }
        let written_revision = revision(&tx)?;
        let expected_changes =
            plan.result.changes.len() as u64 + u64::from(security_change.is_some()) + 1;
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
            refresh: plan.refresh,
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
        check_preferences()?;
        self.check_identity()?;
        let (tx, backup) = publish_backup(tx, Some(backup), cancellation)?;
        finish_backup(backup, check_commit(tx.commit(), &db))?;

        let mut reader = connect(profile).map_err(unknown_outcome_issue)?;
        let snapshot = reader.transaction().map_err(unknown_outcome)?;
        if read_receipt(&snapshot, &key)
            .map_err(unknown_outcome_issue)?
            .as_deref()
            != Some(value.as_str())
            || revision(&snapshot).map_err(unknown_outcome_issue)? != written_revision
        {
            return Err(unknown_outcome(
                "A fresh database reader did not confirm the saved skills and receipt.",
            ));
        }
        self.check_identity().map_err(unknown_outcome_issue)?;
        Ok((recorded.result, recorded.refresh))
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
