//! Publish a character roster change under the managed offline lease.
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Connection, CoordinatedOfflineProfile, Issue, TransactionBehavior, acquire_lease, backup_error,
    begin_error,
    character_implant_edit::{
        implant_preimage_matches, implant_result_matches, write_implant_change,
    },
    character_link_edit::{check_links, matches_link, write_link},
    character_skill_edit::{CHARACTER_SKILL_ROWS, check_character_skill_tables},
    check_cancel, check_commit, check_library_operation_id, check_schema,
    combat_profile_import::{RECEIPT_SCHEMA, check_table, read_receipt},
    connect, content_hash, params, problem, pyfa_modified_now,
    recovery_graph::{finish_backup, publish_backup},
    storage_error, unknown_outcome, unknown_outcome_issue, write_connection,
};
use crate::preview::{
    Preview,
    character_roster_edit::{
        CharacterDeletion, CharacterRosterEdit, EditedCharacterRoster, RosterEditCommit,
        RosterPlan, SavedCharacterState, UNSUPPORTED, inheriting_fits, plan_roster,
        preset_source_id, roster_conflict, saved_fit_dependencies, with_roster_cancellation,
    },
    character_skill_edit::{
        CharacterSkillEditOutcome, CharacterSkillEditReceipt, check_strict_levels, read_levels,
        strict_levels,
    },
};

const CHARACTERS_SCHEMA: &str = "
    CREATE TABLE characters (ID INTEGER NOT NULL, name VARCHAR NOT NULL, defaultLevel INTEGER,
        alphaCloneID INTEGER, ownerID INTEGER, secStatus FLOAT, created DATETIME, modified DATETIME,
        PRIMARY KEY (ID), FOREIGN KEY (ownerID) REFERENCES users (ID))";
pub(super) const CHAR_IMPLANTS_SCHEMA: &str = "
    CREATE TABLE charImplants (charID INTEGER, implantID INTEGER NOT NULL, PRIMARY KEY (implantID),
        FOREIGN KEY (charID) REFERENCES characters (ID), FOREIGN KEY (implantID) REFERENCES implants (ID))";
pub(super) const IMPLANTS_SCHEMA: &str = "
    CREATE TABLE implants (ID INTEGER NOT NULL, itemID INTEGER, active BOOLEAN, created DATETIME,
        modified DATETIME, PRIMARY KEY (ID))";
const MAX_DELETE_IMPLANTS: usize = 64;

#[derive(Deserialize, Serialize)]
struct RecordedRosterEdit {
    request_hash: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    written_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    link_installation: Option<[u8; 32]>,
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

pub(in crate::preview) fn check_character_roster_schema(
    db: &Connection,
    edit: &CharacterRosterEdit,
) -> Result<(), Issue> {
    let linking = matches!(
        edit,
        CharacterRosterEdit::LinkEsi { .. } | CharacterRosterEdit::UnlinkEsi { .. }
    );
    check_character_tables(
        db,
        linking,
        matches!(edit, CharacterRosterEdit::Delete { .. }),
    )
}

pub(in crate::preview) fn check_refresh_schema(db: &Connection) -> Result<(), Issue> {
    check_character_tables(db, true, false)
}

fn check_character_tables(db: &Connection, linking: bool, deleting: bool) -> Result<(), Issue> {
    check_character_skill_tables(db, UNSUPPORTED)?;
    check_table(db, "characters", CHARACTERS_SCHEMA, UNSUPPORTED)?;
    if linking {
        check_links(db)?;
    }
    let trigger = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
         WHERE type='trigger' AND (tbl_name COLLATE NOCASE IN ('characters', 'characterSkills', 'miscdata')
              OR (?1 AND tbl_name COLLATE NOCASE='ssoCharacterMap')))",
        [linking], |row| row.get::<_, bool>(0),
    ).map_err(storage_error)?;
    if trigger {
        return Err(problem(
            UNSUPPORTED,
            "profile.schema",
            if linking {
                "A trigger on a character, link or receipt table could change other profile data."
            } else {
                "A trigger on characters, characterSkills or miscdata can change other profile data during a roster edit."
            },
        ));
    }
    check_character_references(db, deleting, linking)
}

fn check_character_references(db: &Connection, deleting: bool, linking: bool) -> Result<(), Issue> {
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
                         OR (t.name COLLATE NOCASE='charImplants' AND fk.\"from\" COLLATE NOCASE='charID')))
                    OR (?1 AND fk.\"table\" COLLATE NOCASE='characterSkills')
                    OR (?2 AND fk.\"table\" COLLATE NOCASE='ssoCharacterMap'))",
        [deleting,linking], |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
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

pub(in crate::preview) fn read_deletion_implant_ids(
    db: &Connection,
    id: i64,
) -> Result<Vec<i64>, Issue> {
    let mut query = db
        .prepare_cached(
            "SELECT ci.implantID, i.ID IS NULL OR
                EXISTS(SELECT 1 FROM fitImplants fi WHERE fi.implantID=ci.implantID) OR
                EXISTS(SELECT 1 FROM implantSetMap si WHERE si.implantID=ci.implantID)
         FROM charImplants ci LEFT JOIN implants i ON i.ID=ci.implantID
         WHERE ci.charID=?1 ORDER BY ci.implantID LIMIT ?2",
        )
        .map_err(storage_error)?;
    let mut rows = query
        .query(params![id, MAX_DELETE_IMPLANTS as i64 + 1])
        .map_err(storage_error)?;
    let mut implants = Vec::new();
    while let Some(row) = rows.next().map_err(storage_error)? {
        if implants.len() == MAX_DELETE_IMPLANTS {
            return Err(problem(
                "resource_limit",
                "edit.character_id",
                "Deletion supports up to 64 character implant rows.",
            ));
        }
        if row.get::<_, bool>(1).map_err(storage_error)? {
            return Err(problem(
                UNSUPPORTED,
                "edit",
                "The character has a missing implant row or shares a physical implant with a fit or implant set.",
            ));
        }
        implants.push(row.get(0).map_err(storage_error)?);
    }
    if !implants.is_empty() {
        check_character_implant_schema(db)?;
    }
    Ok(implants)
}

pub(super) fn check_character_implant_schema(db: &Connection) -> Result<(), Issue> {
    check_table(db, "charImplants", CHAR_IMPLANTS_SCHEMA, UNSUPPORTED)?;
    check_table(db, "implants", IMPLANTS_SCHEMA, UNSUPPORTED)?;
    let unsupported = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='trigger' AND
                   tbl_name COLLATE NOCASE IN ('charImplants', 'implants')) OR
                EXISTS(SELECT 1 FROM main.sqlite_schema t JOIN pragma_foreign_key_list(t.name, 'main') fk
                WHERE t.type='table' AND NOT (
                    fk.\"table\" COLLATE NOCASE='implants' AND COALESCE(fk.\"to\", '') COLLATE NOCASE='ID'
                    AND t.name COLLATE NOCASE IN ('charImplants', 'fitImplants', 'implantSetMap')
                    AND fk.\"from\" COLLATE NOCASE='implantID')
                  AND fk.\"table\" COLLATE NOCASE IN ('implants', 'charImplants'))",
        [], |row| row.get::<_, bool>(0),
    ).map_err(storage_error)?;
    if unsupported {
        return Err(problem(
            UNSUPPORTED,
            "profile.schema",
            "The profile has an unsupported character implant trigger or foreign key.",
        ));
    }
    Ok(())
}

impl CoordinatedOfflineProfile {
    pub(in crate::preview) fn edit_character_roster(
        &self,
        command: RosterEditCommit<'_>,
        preview: &Preview,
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
        let (mut db, backup_source) = write_connection(profile)?;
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
                    Some(if recorded.result.deletion.is_some() {
                        let absent = with_roster_cancellation(&tx, cancellation, || {
                            deletion_is_absent(&tx, id)
                        })?;
                        if absent {
                            SavedCharacterState::Deleted
                        } else {
                            SavedCharacterState::Changed
                        }
                    } else {
                        let revision = recorded.written_revision.as_deref().ok_or_else(|| {
                            storage_error(
                                "The recorded character roster edit has no saved revision.",
                            )
                        })?;
                        with_roster_cancellation(&tx, cancellation, || {
                            let state = character_state(&tx, id, revision)?;
                            if matches!(state, SavedCharacterState::Verified)
                                && let Some(change) = &recorded.result.implant_change
                                && !implant_result_matches(&tx, id, change)?
                            {
                                return Ok(SavedCharacterState::Changed);
                            }
                            if matches!(state, SavedCharacterState::Verified)
                                && let Some(change) = &recorded.result.esi_link_change
                                && !matches_link(&tx, id, change, recorded.link_installation, true)?
                            {
                                return Ok(SavedCharacterState::Changed);
                            }
                            Ok(state)
                        })?
                    });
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
        check_character_roster_schema(&tx, edit)?;
        let strict = strict_levels(profile)?;
        let mut plan = plan_roster(
            &tx,
            edit,
            generation,
            Some(expected_revision),
            strict,
            preview,
            cancellation,
        )?;
        if plan.result.outcome == CharacterSkillEditOutcome::Unchanged {
            check_strict_levels(profile, strict, roster_conflict)?;
            self.check_identity()?;
            check_cancel(cancellation)?;
            return Ok(plan.result);
        }
        if plan
            .result
            .deletion
            .as_ref()
            .is_some_and(|deletion| !deletion.fit_ids.is_empty())
        {
            return Err(problem(
                "character_in_use",
                "edit.character_id",
                "Saved fits still reference this pilot. Use the fit IDs from preview to review and reassign them, then preview again.",
            ));
        }

        let (backup_id, backup_sha256, backup) =
            self.attest_library_backup(&backup_source, cancellation, |db| {
                let matches = preimage_matches(db, &plan, cancellation).map_err(|issue| {
                    if issue.code == "cancelled" {
                        issue
                    } else {
                        backup_error(issue.detail)
                    }
                })?;
                if !matches {
                    return Err(backup_error(
                        "The backup did not confirm the character roster preimage.",
                    ));
                }
                Ok(())
            })?;
        let before = tx.total_changes();
        let (id, changed_rows) = if let Some(deletion) = &plan.result.deletion {
            let id = plan.result.character_id.expect("deletion has a saved ID");
            with_roster_cancellation(&tx, cancellation, || {
                delete_character(&tx, id, deletion, plan.stored.len(), cancellation)
            })?;
            (
                id,
                1 + plan.stored.len() as u64 + 2 * deletion.implant_ids.len() as u64,
            )
        } else if let Some(change) = &plan.result.esi_link_change {
            let id = plan
                .result
                .character_id
                .expect("link edit has a saved pilot");
            let rows = with_roster_cancellation(&tx, cancellation, || write_link(&tx, id, change))?;
            (id, rows)
        } else if let Some(change) = &mut plan.result.implant_change {
            let id = plan
                .result
                .character_id
                .expect("implant edit has a saved pilot");
            let rows = with_roster_cancellation(&tx, cancellation, || {
                write_implant_change(&tx, id, change, plan.implant_insert_id)
            })?;
            (id, rows)
        } else if let Some(id) = plan.result.character_id {
            check_cancel(cancellation)?;
            let timestamp = pyfa_modified_now(&tx)?;
            let changed = if let Some(change) = &plan.result.clone_change {
                tx.execute(
                    "UPDATE OR ABORT characters SET alphaCloneID=?2, modified=?3
                     WHERE ID=?1 AND alphaCloneID IS ?4",
                    params![
                        id,
                        change.after_alpha_clone_id,
                        timestamp,
                        change.before_alpha_clone_id
                    ],
                )
            } else if let Some(change) = &plan.result.security_change {
                tx.execute(
                    "UPDATE OR ABORT characters SET secStatus=?2, modified=?3
                     WHERE ID=?1 AND secStatus IS ?4",
                    params![
                        id,
                        change.after.stored_value,
                        timestamp,
                        change.before.stored_value
                    ],
                )
            } else {
                tx.execute(
                    "UPDATE OR ABORT characters SET name=?2, modified=?3 WHERE ID=?1",
                    params![id, plan.result.name, timestamp],
                )
            }
            .map_err(storage_error)?;
            if changed != 1 {
                return Err(unexpected_rows());
            }
            (id, 1)
        } else {
            (
                insert_character(&tx, &plan, &pyfa_modified_now(&tx)?, cancellation)?,
                1 + plan.stored.len() as u64,
            )
        };
        let written_revision = if plan.result.deletion.is_some() {
            None
        } else {
            Some(with_roster_cancellation(&tx, cancellation, || {
                character_roster_raw_revision(&tx, id)
            })?)
        };
        plan.result.character_id = Some(id);
        plan.result.outcome = CharacterSkillEditOutcome::Committed;
        plan.result.saved_character_state = Some(if plan.result.deletion.is_some() {
            SavedCharacterState::Deleted
        } else {
            SavedCharacterState::Verified
        });
        plan.result.receipt = Some(CharacterSkillEditReceipt {
            operation_id: operation_id.to_owned(),
            profile_generation: self.generation.clone(),
            backup_id,
            backup_sha256,
        });
        let recorded = RecordedRosterEdit {
            request_hash,
            written_revision,
            link_installation: plan.link_installation,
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
        {
            return Err(unknown_outcome(
                "A fresh database reader did not confirm the saved character and receipt.",
            ));
        }
        if let Some(deletion) = &recorded.result.deletion {
            let absent = with_roster_cancellation(&snapshot, cancellation, || {
                Ok(deletion_is_absent(&snapshot, id)?
                    && implant_rows_are_absent(&snapshot, deletion)?)
            })
            .map_err(unknown_outcome_issue)?;
            if !absent {
                return Err(unknown_outcome(
                    "A fresh database reader did not confirm the removed character and dependencies.",
                ));
            }
        } else {
            let verified = with_roster_cancellation(&snapshot, cancellation, || {
                let observed = character_roster_raw_revision(&snapshot, id)?;
                Ok(recorded.written_revision.as_ref() == Some(&observed)
                    && match &recorded.result.esi_link_change {
                        Some(change) => {
                            matches_link(&snapshot, id, change, recorded.link_installation, true)?
                        }
                        None => true,
                    }
                    && match &recorded.result.implant_change {
                        Some(change) => implant_result_matches(&snapshot, id, change)?,
                        None => true,
                    })
            })
            .map_err(unknown_outcome_issue)?;
            if !verified {
                return Err(unknown_outcome(
                    "A fresh database reader did not confirm the saved character and receipt.",
                ));
            }
        }
        self.check_identity().map_err(unknown_outcome_issue)?;
        Ok(recorded.result)
    }
}

fn preimage_matches(
    db: &Connection,
    plan: &RosterPlan,
    cancellation: &CancellationToken,
) -> Result<bool, Issue> {
    with_roster_cancellation(db, cancellation, || {
        if let Some(deletion) = &plan.result.deletion {
            let id = plan.result.character_id.expect("deletion has a saved ID");
            Ok(read_deletion_implant_ids(db, id)? == deletion.implant_ids
                && saved_fit_dependencies(db, id)?.is_empty()
                && source_matches(db, plan)?)
        } else if let Some(revision) = plan.security_fit_revision {
            let id = plan
                .result
                .character_id
                .expect("security edit has a saved ID");
            Ok(inheriting_fits(db, id)?.revision == revision && source_matches(db, plan)?)
        } else if let Some(change) = &plan.result.esi_link_change {
            let id = plan
                .result
                .character_id
                .expect("link edit has a saved pilot");
            Ok(source_matches(db, plan)?
                && matches_link(db, id, change, plan.link_installation, false)?)
        } else if let Some(change) = &plan.result.implant_change {
            Ok(source_matches(db, plan)?
                && implant_preimage_matches(db, change, plan.implant_insert_id)?)
        } else {
            Ok(!plan.target_name_taken(db)? && source_matches(db, plan)?)
        }
    })
}

fn delete_character(
    db: &Connection,
    id: i64,
    deletion: &CharacterDeletion,
    skills: usize,
    cancellation: &CancellationToken,
) -> Result<(), Issue> {
    check_cancel(cancellation)?;
    if !deletion.implant_ids.is_empty() {
        if db
            .execute("DELETE FROM charImplants WHERE charID=?1", [id])
            .map_err(storage_error)?
            != deletion.implant_ids.len()
        {
            return Err(unexpected_rows());
        }
        let mut remove = db
            .prepare_cached("DELETE FROM implants WHERE ID=?1")
            .map_err(storage_error)?;
        for implant in &deletion.implant_ids {
            check_cancel(cancellation)?;
            if remove.execute([implant]).map_err(storage_error)? != 1 {
                return Err(unexpected_rows());
            }
        }
    }
    if db
        .execute("DELETE FROM characterSkills WHERE characterID=?1", [id])
        .map_err(storage_error)?
        != skills
        || db
            .execute("DELETE FROM characters WHERE ID=?1", [id])
            .map_err(storage_error)?
            != 1
    {
        return Err(unexpected_rows());
    }
    Ok(())
}

fn implant_rows_are_absent(db: &Connection, deletion: &CharacterDeletion) -> Result<bool, Issue> {
    if deletion.implant_ids.is_empty() {
        return Ok(true);
    }
    let mut exists = db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM implants WHERE ID=?1)")
        .map_err(storage_error)?;
    for implant in &deletion.implant_ids {
        if exists
            .query_row([implant], |row| row.get::<_, bool>(0))
            .map_err(storage_error)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn deletion_is_absent(db: &Connection, id: i64) -> Result<bool, Issue> {
    db.query_row(
        "SELECT NOT (
            EXISTS(SELECT 1 FROM characters WHERE ID=?1)
            OR EXISTS(SELECT 1 FROM characterSkills WHERE characterID=?1)
            OR EXISTS(SELECT 1 FROM ssoCharacterMap WHERE characterID=?1)
            OR EXISTS(SELECT 1 FROM charImplants WHERE charID=?1)
            OR EXISTS(SELECT 1 FROM fits WHERE characterID=?1))",
        [id],
        |row| row.get(0),
    )
    .map_err(storage_error)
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
    // Pyfa creates an untrained character and then updates it from the sheet.
    // Publish the same sparse final rows and modification flags in one transaction.
    let import = plan.result.evemon_import.as_ref();
    let security = import.map_or(0.0, |sheet| sheet.security_status);
    let modified = (plan.copied_then_renamed || security != 0.0).then_some(timestamp);
    if db.execute(
        "INSERT OR ABORT INTO characters (ID, name, secStatus, created, modified) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, plan.result.name, security, timestamp, modified],
    ).map_err(storage_error)? != 1 {
        return Err(unexpected_rows());
    }
    let mut insert = db
        .prepare_cached(
            "INSERT OR ABORT INTO characterSkills (characterID, itemID, \"_Skill__level\", created, modified)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .map_err(storage_error)?;
    for (&skill, &level) in &plan.stored {
        check_cancel(cancellation)?;
        if insert
            .execute(params![
                id,
                skill,
                level,
                timestamp,
                import.map(|_| timestamp)
            ])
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

pub(super) fn unexpected_rows() -> Issue {
    problem(
        "unexpected_character_roster_changes",
        "profile",
        "The character rows or receipt did not match the planned edit. The operation was rolled back.",
    )
}
