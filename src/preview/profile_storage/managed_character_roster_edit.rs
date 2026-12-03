//! Publish a character roster change under the managed offline lease.
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Connection, CoordinatedOfflineProfile, Issue, TransactionBehavior, acquire_lease, backup_error,
    begin_error,
    character_skill_edit::{CHARACTER_SKILL_ROWS, check_character_skill_tables},
    check_cancel, check_commit, check_library_operation_id, check_schema,
    combat_profile_import::{RECEIPT_SCHEMA, check_table, read_receipt},
    connect, content_hash, params, problem, pyfa_modified_now,
    recovery_graph::{finish_backup, publish_backup},
    storage_error, unknown_outcome, unknown_outcome_issue, write_connection,
};
use crate::preview::{
    character_roster_edit::{
        EditedCharacterRoster, RosterEditCommit, RosterPlan, SavedCharacterState, UNSUPPORTED,
        plan_roster, preset_source_id, roster_conflict,
    },
    character_skill_edit::{
        CharacterSkillEditOutcome, CharacterSkillEditReceipt, check_strict_levels, read_levels,
        strict_levels,
    },
    skill_text::SkillIndex,
};

const CHARACTERS_SCHEMA: &str = "
    CREATE TABLE characters (ID INTEGER NOT NULL, name VARCHAR NOT NULL, defaultLevel INTEGER,
        alphaCloneID INTEGER, ownerID INTEGER, secStatus FLOAT, created DATETIME, modified DATETIME,
        PRIMARY KEY (ID), FOREIGN KEY (ownerID) REFERENCES users (ID))";

#[derive(Deserialize, Serialize)]
struct RecordedRosterEdit {
    request_hash: String,
    written_revision: String,
    result: EditedCharacterRoster,
}

pub(super) fn receipt_key(operation_id: &str) -> String {
    format!("rufa.character_roster_edit.v1/{operation_id}")
}

pub(in crate::preview) fn character_roster_raw_revision(
    db: &Connection,
    id: i64,
) -> Result<String, Issue> {
    let [character, skills, account_links] = CHARACTER_SKILL_ROWS;
    super::super::raw_rows_revision(
        db,
        id,
        &[
            character,
            skills,
            account_links,
            "SELECT ci.*, i.* FROM charImplants ci LEFT JOIN implants i ON i.ID=ci.implantID
         WHERE ci.charID=?1 ORDER BY ci.implantID",
        ],
    )
}

pub(in crate::preview) fn check_character_roster_schema(db: &Connection) -> Result<(), Issue> {
    check_character_skill_tables(db, UNSUPPORTED)?;
    check_table(db, "characters", CHARACTERS_SCHEMA, UNSUPPORTED)?;
    let trigger = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
         WHERE type='trigger' AND tbl_name COLLATE NOCASE IN ('characters', 'characterSkills', 'miscdata'))",
        [], |row| row.get::<_, bool>(0),
    ).map_err(storage_error)?;
    if trigger {
        return Err(problem(
            UNSUPPORTED,
            "profile.schema",
            "A trigger on characters, characterSkills or miscdata can change other profile data during a roster edit.",
        ));
    }
    check_character_references(db)
}

fn check_character_references(db: &Connection) -> Result<(), Issue> {
    // The allocator accounts for all incoming references from the pinned schema.
    // An added dependency could otherwise make an orphan row belong to a new pilot.
    let (too_many_tables, unknown_reference) = db.query_row(
        "WITH tables AS MATERIALIZED (SELECT name FROM main.sqlite_schema WHERE type='table' LIMIT 257)
         SELECT (SELECT count(*) FROM tables)>256,
                EXISTS(SELECT 1 FROM tables t JOIN pragma_foreign_key_list(t.name, 'main') fk
                WHERE fk.\"table\" COLLATE NOCASE='characters' AND NOT (
                    COALESCE(fk.\"to\", '') COLLATE NOCASE='ID'
                    AND ((t.name COLLATE NOCASE IN ('fits', 'characterSkills', 'ssoCharacterMap')
                          AND fk.\"from\" COLLATE NOCASE='characterID')
                         OR (t.name COLLATE NOCASE='charImplants' AND fk.\"from\" COLLATE NOCASE='charID'))))",
        [], |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
    ).map_err(storage_error)?;
    if too_many_tables || unknown_reference {
        return Err(problem(
            UNSUPPORTED,
            "profile.schema",
            "The profile has an unsupported table count or character foreign key.",
        ));
    }
    Ok(())
}

impl CoordinatedOfflineProfile {
    pub(in crate::preview) fn edit_character_roster(
        &self,
        command: RosterEditCommit<'_>,
        index: &SkillIndex,
        cancellation: &CancellationToken,
    ) -> Result<EditedCharacterRoster, Issue> {
        check_cancel(cancellation)?;
        let profile = self.storage.directory();
        let _lease = acquire_lease(profile)?;
        self.check_identity()?;
        let RosterEditCommit {
            edit,
            generation,
            operation_id,
            expected_revision,
        } = command;
        if generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "Use the generation of the registered offline profile.",
            ));
        }
        let key = receipt_key(operation_id);
        let request_hash = format!(
            "{:x}",
            content_hash(&(generation, edit, expected_revision), "edit")?
        );
        let mut db = write_connection(profile)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_table(&tx, "miscdata", RECEIPT_SCHEMA, UNSUPPORTED)?;
        check_cancel(cancellation)?;
        if let Some(value) = read_receipt(&tx, &key)? {
            let mut recorded: RecordedRosterEdit =
                serde_json::from_str(&value).map_err(storage_error)?;
            if recorded.request_hash == request_hash
                && recorded.result.receipt.as_ref().is_some_and(|receipt| {
                    receipt.operation_id == operation_id
                        && receipt.profile_generation == self.generation
                })
            {
                let id = recorded.result.character_id.ok_or_else(|| {
                    storage_error("The recorded character roster edit has no character ID.")
                })?;
                recorded.result.saved_character_state =
                    Some(character_state(&tx, id, &recorded.written_revision)?);
                self.check_identity()?;
                return Ok(recorded.result);
            }
            return Err(problem(
                "operation_id_conflict",
                "operation_id",
                "Use a new operation ID for changed inputs.",
            ));
        }
        check_library_operation_id(&tx, operation_id, &key)?;
        check_character_roster_schema(&tx)?;
        let strict = strict_levels(profile)?;
        let mut plan = plan_roster(
            &tx,
            edit,
            generation,
            Some(expected_revision),
            strict,
            index,
            cancellation,
        )?;
        if plan.result.outcome == CharacterSkillEditOutcome::Unchanged {
            check_strict_levels(profile, strict, roster_conflict)?;
            self.check_identity()?;
            check_cancel(cancellation)?;
            return Ok(plan.result);
        }

        let (backup_id, backup_sha256, backup) =
            self.attest_library_backup(&tx, cancellation, |db| {
                if plan
                    .target_name_taken(db)
                    .map_err(|issue| backup_error(issue.detail))?
                    || !source_matches(db, &plan).map_err(|issue| backup_error(issue.detail))?
                {
                    return Err(backup_error(
                        "The backup did not confirm the character roster preimage.",
                    ));
                }
                Ok(())
            })?;
        let before = tx.total_changes();
        let timestamp = pyfa_modified_now(&tx)?;
        let (id, changed_rows) = if let Some(id) = plan.result.character_id {
            check_cancel(cancellation)?;
            let changed = tx
                .execute(
                    "UPDATE OR ABORT characters SET name=?2, modified=?3 WHERE ID=?1",
                    params![id, plan.result.name, timestamp],
                )
                .map_err(storage_error)?;
            if changed != 1 {
                return Err(unexpected_rows());
            }
            (id, 1)
        } else {
            (
                insert_character(&tx, &plan, &timestamp, cancellation)?,
                1 + plan.stored.len() as u64,
            )
        };
        let written_revision = character_roster_raw_revision(&tx, id)?;
        plan.result.character_id = Some(id);
        plan.result.outcome = CharacterSkillEditOutcome::Committed;
        plan.result.saved_character_state = Some(SavedCharacterState::Verified);
        plan.result.receipt = Some(CharacterSkillEditReceipt {
            operation_id: operation_id.to_owned(),
            profile_generation: self.generation.clone(),
            backup_id,
            backup_sha256,
        });
        let recorded = RecordedRosterEdit {
            request_hash,
            written_revision,
            result: plan.result,
        };
        let value = serde_json::to_string(&recorded).map_err(storage_error)?;
        tx.execute(
            "INSERT OR ABORT INTO miscdata (fieldName, fieldValue) VALUES (?1, ?2)",
            params![key, value],
        )
        .map_err(storage_error)?;
        if tx.total_changes().checked_sub(before) != Some(changed_rows + 1) {
            return Err(unexpected_rows());
        }
        check_strict_levels(profile, strict, roster_conflict)?;
        self.check_identity()?;
        let (tx, backup) = publish_backup(tx, Some(backup), cancellation)?;
        finish_backup(backup, check_commit(tx.commit(), &db))?;

        let mut reader = connect(profile).map_err(unknown_outcome_issue)?;
        let snapshot = reader.transaction().map_err(unknown_outcome)?;
        if read_receipt(&snapshot, &key)
            .map_err(unknown_outcome_issue)?
            .as_deref()
            != Some(value.as_str())
            || character_roster_raw_revision(&snapshot, id).map_err(unknown_outcome_issue)?
                != recorded.written_revision
        {
            return Err(unknown_outcome(
                "A fresh database reader did not confirm the saved character and receipt.",
            ));
        }
        self.check_identity().map_err(unknown_outcome_issue)?;
        Ok(recorded.result)
    }
}

fn character_state(
    db: &Connection,
    id: i64,
    written_revision: &str,
) -> Result<SavedCharacterState, Issue> {
    let exists = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM characters WHERE ID=?1)",
            [id],
            |row| row.get::<_, bool>(0),
        )
        .map_err(storage_error)?;
    if !exists {
        return Ok(SavedCharacterState::Missing);
    }
    match character_roster_raw_revision(db, id) {
        Ok(revision) if revision == written_revision => Ok(SavedCharacterState::Verified),
        Ok(_) => Ok(SavedCharacterState::Changed),
        Err(issue) if issue.code == "resource_limit" => Ok(SavedCharacterState::Changed),
        Err(issue) => Err(issue),
    }
}

fn insert_character(
    db: &Connection,
    plan: &RosterPlan,
    timestamp: &str,
    cancellation: &CancellationToken,
) -> Result<i64, Issue> {
    // Pyfa IDs are ROWIDs without AUTOINCREMENT. Avoid attaching an existing
    // orphaned fit, implant, SSO link or skill row to the newly created pilot.
    let highest: i64 = db
        .query_row(
            "SELECT MAX(0, COALESCE((SELECT MAX(ID) FROM characters), 0),
                COALESCE((SELECT MAX(characterID) FROM fits), 0),
                COALESCE((SELECT MAX(characterID) FROM characterSkills), 0),
                COALESCE((SELECT MAX(charID) FROM charImplants), 0),
                COALESCE((SELECT MAX(characterID) FROM ssoCharacterMap), 0))",
            [],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    let id = highest.checked_add(1).ok_or_else(|| {
        problem(
            "resource_limit",
            "profile",
            "The profile has no fresh character ID above its existing IDs and references.",
        )
    })?;
    if db.execute(
        "INSERT OR ABORT INTO characters (ID, name, secStatus, created, modified) VALUES (?1, ?2, 0.0, ?3, ?4)",
        params![id, plan.result.name, timestamp, plan.copied_then_renamed.then_some(timestamp)],
    ).map_err(storage_error)? != 1 {
        return Err(unexpected_rows());
    }
    let mut insert = db
        .prepare_cached(
            "INSERT OR ABORT INTO characterSkills (characterID, itemID, \"_Skill__level\", created)
         VALUES (?1, ?2, ?3, ?4)",
        )
        .map_err(storage_error)?;
    for (&skill, &level) in &plan.stored {
        check_cancel(cancellation)?;
        if insert
            .execute(params![id, skill, level, timestamp])
            .map_err(storage_error)?
            != 1
        {
            return Err(unexpected_rows());
        }
    }
    if read_levels(db, id)? != plan.stored || !source_matches(db, plan)? {
        return Err(unexpected_rows());
    }
    Ok(id)
}

fn source_matches(db: &Connection, plan: &RosterPlan) -> Result<bool, Issue> {
    if let Some(preset) = plan.preset
        && preset_source_id(db, preset)? != plan.source.as_ref().map(|(id, _)| *id)
    {
        return Ok(false);
    }
    match &plan.source {
        Some((id, expected)) => Ok(character_roster_raw_revision(db, *id)? == *expected),
        None => Ok(true),
    }
}

fn unexpected_rows() -> Issue {
    problem(
        "unexpected_character_roster_changes",
        "profile",
        "The character rows or receipt did not match the planned edit. The operation was rolled back.",
    )
}
