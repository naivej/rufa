//! Atomic clipboard import of saved damage patterns and targets.
use std::collections::BTreeMap;

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Connection, CoordinatedOfflineProfile, Issue, TransactionBehavior, acquire_lease, backup_error,
    begin_error, check_cancel, check_commit, check_library_operation_id, check_schema, connect,
    content_hash, params, problem, pyfa_modified_now,
    recovery_graph::{finish_backup, publish_backup},
    storage_error, unknown_outcome, unknown_outcome_issue, validate_operation_id, write_connection,
};
use crate::preview::{
    CombatProfileKind,
    combat_profile_import::{
        CombatImportCommit, CombatImportReceipt, CombatImportValues, CombatImportWrite,
        ImportedCombatProfiles, check_commit_tokens, plan_import,
    },
};

const MAX_RECEIPT_BYTES: usize = 512 * 1024;

#[derive(Deserialize, Serialize)]
struct RecordedImport {
    request_hash: String,
    result: ImportedCombatProfiles,
}

pub(super) fn receipt_key(operation_id: &str) -> String {
    format!("rufa.combat_profile_import.v1/{operation_id}")
}

impl CoordinatedOfflineProfile {
    pub(in crate::preview) fn import_combat_profiles(
        &self,
        command: CombatImportCommit<'_>,
        cancellation: &CancellationToken,
    ) -> Result<ImportedCombatProfiles, Issue> {
        validate_operation_id(command.operation_id)?;
        check_cancel(cancellation)?;
        check_commit_tokens(command.profile_generation, command.expected_revision)?;
        let profile = self.storage.directory();
        let _lease = acquire_lease(profile)?;
        self.check_identity()?;
        if command.profile_generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "The combat profile import refers to a different profile generation.",
            ));
        }

        let key = receipt_key(command.operation_id);
        let request_hash = format!(
            "{:x}",
            content_hash(
                &(
                    command.profile_generation,
                    command.kind,
                    command.expected_revision,
                    command.text
                ),
                "text",
            )?,
        );
        let (mut db, backup_source) = write_connection(profile)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_table(
            &tx,
            "miscdata",
            RECEIPT_SCHEMA,
            "unsupported_combat_profile_import",
        )?;
        check_cancel(cancellation)?;
        if let Some(value) = read_receipt(&tx, &key)? {
            let recorded: RecordedImport = serde_json::from_str(&value).map_err(storage_error)?;
            if recorded.request_hash == request_hash
                && recorded.result.receipt.as_ref().is_some_and(|receipt| {
                    receipt.operation_id == command.operation_id
                        && receipt.profile_generation == self.generation
                })
            {
                self.check_identity()?;
                return Ok(recorded.result);
            }
            return Err(operation_id_conflict());
        }
        check_library_operation_id(&tx, command.operation_id, &key)?;

        let table = check_combat_table(&tx, command.kind, "unsupported_combat_profile_import")?;
        let mut plan = plan_import(&tx, command.kind, command.text, cancellation)?;
        if plan.result.library_revision != command.expected_revision {
            return Err(problem(
                "library_conflict",
                "expected_library_revision",
                "The clipboard text or its named combat profiles changed. Preview the clipboard text again.",
            ));
        }
        check_cancel(cancellation)?;
        plan.result.outcome = plan.commit_outcome();
        if plan.writes.is_empty() {
            self.check_identity()?;
            return Ok(plan.result);
        }
        reject_side_effects(&tx, table, "unsupported_combat_profile_import")?;

        let (backup_id, backup_sha256, backup) =
            self.attest_library_backup(&backup_source, cancellation, |backup_db| {
                if !plan.matches_backup(backup_db, cancellation)? {
                    return Err(backup_error(
                        "The backup does not contain the expected combat profile revision.",
                    ));
                }
                Ok(())
            })?;
        check_cancel(cancellation)?;
        let before = tx.total_changes();
        let timestamp = pyfa_modified_now(&tx)?;
        let rows = apply_writes(
            &tx,
            &plan.writes,
            &mut plan.result,
            &timestamp,
            cancellation,
        )?;
        let expected_changes = plan.writes.len() as u64 + 1;

        plan.result.receipt = Some(CombatImportReceipt {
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
        if value.len() > MAX_RECEIPT_BYTES {
            return Err(problem(
                "resource_limit",
                "text",
                "The combat profile import receipt exceeds 512 KiB.",
            ));
        }
        tx.execute(
            "INSERT OR ABORT INTO miscdata (fieldName, fieldValue) VALUES (?1, ?2)",
            params![key, value],
        )
        .map_err(storage_error)?;
        if tx.total_changes().checked_sub(before) != Some(expected_changes) {
            return Err(unexpected_rows());
        }
        verify_rows(&tx, &rows, &timestamp)?;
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
                "The fresh reader did not confirm the combat profile receipt.",
            ));
        }
        verify_rows(&snapshot, &rows, &timestamp).map_err(unknown_outcome_issue)?;
        self.check_identity().map_err(unknown_outcome_issue)?;
        Ok(recorded.result)
    }
}

pub(super) fn read_receipt(db: &Connection, key: &str) -> Result<Option<String>, Issue> {
    // The SQLite length guard also allows the maximum UTF-16 encoding of a valid receipt.
    let value = db
        .query_row(
            "SELECT CASE WHEN octet_length(fieldValue) <= ?1 THEN fieldValue END
         FROM miscdata WHERE fieldName=?2",
            params![(2 * MAX_RECEIPT_BYTES) as i64, key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(storage_error)?;
    if value
        .as_ref()
        .is_some_and(|record| record.len() > MAX_RECEIPT_BYTES)
    {
        return Err(storage_error(
            "The recorded profile receipt exceeds 512 KiB.",
        ));
    }
    Ok(value)
}

// Migrations 22, 32 and 49 append columns to targetResists in a different order
// from a fresh Pyfa install. The declarations and constraints must still match.
pub(super) const RECEIPT_SCHEMA: &str = "
    CREATE TABLE miscdata (fieldName VARCHAR NOT NULL, fieldValue VARCHAR,
       PRIMARY KEY (fieldName))";
const DAMAGE_SCHEMA: &str = "
    CREATE TABLE damagePatterns (ID INTEGER NOT NULL, name VARCHAR, emAmount FLOAT,
       thermalAmount FLOAT, kineticAmount FLOAT, explosiveAmount FLOAT, ownerID INTEGER,
       created DATETIME, modified DATETIME, PRIMARY KEY (ID), FOREIGN KEY(ownerID) REFERENCES users (ID))";
const TARGET_SCHEMA: &str = "
    CREATE TABLE targetResists (ID INTEGER NOT NULL, name VARCHAR, emAmount FLOAT,
       thermalAmount FLOAT, kineticAmount FLOAT, explosiveAmount FLOAT, maxVelocity FLOAT,
       signatureRadius FLOAT, radius FLOAT, hp FLOAT, ownerID INTEGER, created DATETIME,
       modified DATETIME, PRIMARY KEY (ID), FOREIGN KEY(ownerID) REFERENCES users (ID))";

pub(super) fn check_combat_table(
    db: &Connection,
    kind: CombatProfileKind,
    issue: &'static str,
) -> Result<&'static str, Issue> {
    let (table, schema) = match kind {
        CombatProfileKind::DamagePatterns => ("damagePatterns", DAMAGE_SCHEMA),
        CombatProfileKind::Targets => ("targetResists", TARGET_SCHEMA),
    };
    check_table(db, table, schema, issue)?;
    Ok(table)
}

pub(super) fn check_table(
    db: &Connection,
    table: &str,
    expected: &str,
    issue: &'static str,
) -> Result<(), Issue> {
    let sql = db
        .query_row(
            "SELECT CASE WHEN octet_length(sql) <= 4096 THEN sql END
         FROM main.sqlite_schema WHERE type='table' AND name COLLATE NOCASE=?1",
            [table],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(storage_error)?
        .flatten();
    if sql.is_none_or(|sql| {
        let schema = table_definition(&sql);
        schema.is_none() || schema != table_definition(expected)
    }) {
        return Err(problem(
            issue,
            "profile.schema",
            format!("The {table} table differs from the pinned Pyfa schema."),
        ));
    }
    Ok(())
}

fn table_definition(sql: &str) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    fn tokens(fragment: &str) -> Vec<String> {
        fragment
            .replace('(', " ( ")
            .replace(')', " ) ")
            .replace(',', " , ")
            .split_ascii_whitespace()
            .map(|word| {
                let lower = word.to_ascii_lowercase();
                // These are the only double-quoted identifiers in the supported
                // declarations. Preserve quotes elsewhere, including on keywords.
                match lower
                    .strip_prefix('"')
                    .and_then(|name| name.strip_suffix('"'))
                {
                    Some(
                        name @ ("miscdata"
                        | "damagepatterns"
                        | "targetresists"
                        | "users"
                        | "fieldname"
                        | "fieldvalue"
                        | "id"
                        | "name"
                        | "emamount"
                        | "thermalamount"
                        | "kineticamount"
                        | "explosiveamount"
                        | "maxvelocity"
                        | "signatureradius"
                        | "radius"
                        | "hp"
                        | "ownerid"
                        | "created"
                        | "modified"
                        | "characterskills"
                        | "characterid"
                        | "itemid"
                        | "overrides"
                        | "attrid"
                        | "value"
                        | "_skill__level"
                        | "characters"
                        | "defaultlevel"
                        | "alphacloneid"
                        | "secstatus"
                        | "charimplants"
                        | "charid"
                        | "implantid"
                        | "implants"
                        | "active"
                        | "fitimplants"
                        | "fitid"
                        | "fits"
                        | "implantsetmap"
                        | "implantsets"
                        | "setid"
                        | "prices"
                        | "typeid"
                        | "price"
                        | "time"
                        | "status"
                        | "cargo"
                        | "modules"
                        | "shipid"
                        | "damagepatternid"
                        | "builtindamagepatternid"
                        | "targetresistsid"
                        | "builtintargetresistsid"
                        | "modeid"
                        | "implantlocation"
                        | "ignorerestrictions"
                        | "systemsecurity"
                        | "pilotsecurity"
                        | "baseitemid"
                        | "mutaplasmidid"
                        | "dummyslot"
                        | "chargeid"
                        | "spooltype"
                        | "spoolamount"
                        | "projectionrange"),
                    ) => name.to_owned(),
                    _ => lower,
                }
            })
            .collect()
    }
    let (header, body) = sql.trim().strip_suffix(')')?.split_once('(')?;
    let mut declarations = Vec::new();
    let mut start = 0;
    let mut depth: usize = 0;
    for (index, ch) in body.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            ',' if depth == 0 => {
                declarations.push(tokens(&body[start..index]));
                start = index + 1;
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    declarations.push(tokens(&body[start..]));
    // Pyfa's ORM emits both orders of these two inline module constraints.
    // Match the whole column so a missing or altered bound still fails.
    if let Some(state) = declarations
        .iter_mut()
        .find(|column| column.first().is_some_and(|name| name == "state"))
        && *state == tokens("state INTEGER CHECK (state <= 2) CHECK (state >= -1)")
    {
        *state = tokens("state INTEGER CHECK (state >= -1) CHECK (state <= 2)");
    }
    declarations.sort_unstable();
    Some((tokens(header), declarations))
}

pub(super) fn reject_side_effects(
    db: &Connection,
    table: &str,
    issue: &'static str,
) -> Result<(), Issue> {
    let altered = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
           WHERE tbl_name COLLATE NOCASE IN (?1, 'miscdata')
             AND (type='trigger' OR (type='index' AND name!='sqlite_autoindex_miscdata_1')))",
            [table],
            |row| row.get::<_, bool>(0),
        )
        .map_err(storage_error)?;
    if altered {
        return Err(problem(
            issue,
            "profile.schema",
            format!(
                "A trigger or an added index on {table} or miscdata can change the planned write."
            ),
        ));
    }
    Ok(())
}

fn apply_writes<'a>(
    db: &Connection,
    writes: &'a [CombatImportWrite],
    result: &mut ImportedCombatProfiles,
    timestamp: &str,
    cancellation: &CancellationToken,
) -> Result<BTreeMap<i64, &'a CombatImportWrite>, Issue> {
    let mut rows = BTreeMap::new();
    for write in writes {
        check_cancel(cancellation)?;
        let changed = match (&write.values, write.id) {
            (CombatImportValues::Damage([em, thermal, kinetic, explosive]), None) => db.execute(
                "INSERT OR ABORT INTO damagePatterns
                    (name, emAmount, thermalAmount, kineticAmount, explosiveAmount, created)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![write.name, em, thermal, kinetic, explosive, timestamp],
            ),
            (CombatImportValues::Damage([em, thermal, kinetic, explosive]), Some(id)) => db.execute(
                "UPDATE OR ABORT damagePatterns SET emAmount=?2, thermalAmount=?3, kineticAmount=?4,
                    explosiveAmount=?5, modified=?6 WHERE ID=?7 AND name COLLATE BINARY=?1",
                params![write.name, em, thermal, kinetic, explosive, timestamp, id],
            ),
            (CombatImportValues::Target { resistances: [em, thermal, kinetic, explosive],
                                          speed, signature, radius }, None) => db.execute(
                "INSERT OR ABORT INTO targetResists
                    (name, emAmount, thermalAmount, kineticAmount, explosiveAmount,
                     maxVelocity, signatureRadius, radius, created)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![write.name, em, thermal, kinetic, explosive, speed, signature, radius, timestamp],
            ),
            (CombatImportValues::Target { resistances: [em, thermal, kinetic, explosive],
                                          speed, signature, radius }, Some(id)) => db.execute(
                "UPDATE OR ABORT targetResists SET emAmount=?2, thermalAmount=?3, kineticAmount=?4,
                    explosiveAmount=?5, maxVelocity=?6, signatureRadius=?7, radius=?8, hp=NULL,
                    modified=?9 WHERE ID=?10 AND name COLLATE BINARY=?1",
                params![write.name, em, thermal, kinetic, explosive, speed, signature, radius, timestamp, id],
            ),
        }.map_err(storage_error)?;
        if changed != 1 {
            return Err(unexpected_rows());
        }
        let id = write.id.unwrap_or_else(|| db.last_insert_rowid());
        result.lines[write.line_index].id = Some(id);
        // A later line can update the same existing row again.
        rows.insert(id, write);
    }
    Ok(rows)
}

fn verify_rows(
    db: &Connection,
    rows: &BTreeMap<i64, &CombatImportWrite>,
    timestamp: &str,
) -> Result<(), Issue> {
    for (id, write) in rows {
        let inserted = write.id.is_none();
        // Compare bound values inside SQLite, including NULL geometry and infinite signature.
        let matches = match &write.values {
            CombatImportValues::Damage([em, thermal, kinetic, explosive]) => db.query_row(
                "SELECT EXISTS(SELECT 1 FROM damagePatterns WHERE ID=?1 AND name COLLATE BINARY=?2
                    AND emAmount IS ?3 AND thermalAmount IS ?4 AND kineticAmount IS ?5
                    AND explosiveAmount IS ?6 AND
                    CASE WHEN ?7 THEN ownerID IS NULL AND modified IS NULL AND created IS ?8
                    ELSE modified IS ?8 END)",
                params![
                    id, write.name, em, thermal, kinetic, explosive, inserted, timestamp
                ],
                |row| row.get::<_, bool>(0),
            ),
            CombatImportValues::Target {
                resistances: [em, thermal, kinetic, explosive],
                speed,
                signature,
                radius,
            } => db.query_row(
                "SELECT EXISTS(SELECT 1 FROM targetResists WHERE ID=?1 AND name COLLATE BINARY=?2
                    AND emAmount IS ?3 AND thermalAmount IS ?4 AND kineticAmount IS ?5
                    AND explosiveAmount IS ?6 AND maxVelocity IS ?7 AND signatureRadius IS ?8
                    AND radius IS ?9 AND hp IS NULL AND
                    CASE WHEN ?10 THEN ownerID IS NULL AND modified IS NULL AND created IS ?11
                    ELSE modified IS ?11 END)",
                params![
                    id, write.name, em, thermal, kinetic, explosive, speed, signature, radius,
                    inserted, timestamp
                ],
                |row| row.get::<_, bool>(0),
            ),
        }
        .map_err(storage_error)?;
        if !matches {
            return Err(unexpected_rows());
        }
    }
    Ok(())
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
        "unexpected_combat_profile_changes",
        "profile",
        "The saved combat profiles or receipt did not match the planned changes.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_schema_accepts_columns_appended_by_pyfa_migrations() {
        for (columns, upgrades) in [
            (
                "",
                "ALTER TABLE targetResists ADD COLUMN created DATETIME;
                 ALTER TABLE targetResists ADD COLUMN modified DATETIME;
                 ALTER TABLE targetResists ADD COLUMN maxVelocity FLOAT;
                 ALTER TABLE targetResists ADD COLUMN signatureRadius FLOAT;
                 ALTER TABLE targetResists ADD COLUMN radius FLOAT;",
            ),
            (
                "maxVelocity FLOAT, signatureRadius FLOAT, radius FLOAT, created DATETIME, modified DATETIME,",
                "",
            ),
        ] {
            let db = Connection::open_in_memory().unwrap();
            // The old layout receives the migration 22 and 32 columns. Both
            // it and a fresh pre-49 layout then receive HP from migration 49.
            db.execute_batch(&format!(
                "CREATE TABLE \"targetResists\" (
                   \"ID\" INTEGER NOT NULL, name VARCHAR, \"emAmount\" FLOAT,
                   \"thermalAmount\" FLOAT, \"kineticAmount\" FLOAT, \"explosiveAmount\" FLOAT,
                   {columns} \"ownerID\" INTEGER, PRIMARY KEY (\"ID\"),
                   FOREIGN KEY(\"ownerID\") REFERENCES users (\"ID\")
                 );
                 {upgrades}
                 ALTER TABLE targetResists ADD COLUMN hp FLOAT;"
            ))
            .unwrap();
            check_table(
                &db,
                "targetResists",
                TARGET_SCHEMA,
                "unsupported_combat_profile_import",
            )
            .unwrap();
        }
    }

    #[test]
    fn schema_match_preserves_constraints_and_token_boundaries() {
        let db = Connection::open_in_memory().unwrap();
        for sql in [
            "CREATE TABLE miscdata (fieldName VARCHARNOTNULL, fieldValue VARCHAR,
                PRIMARY KEY (fieldName))",
            "CREATE TABLE miscdata (fieldName VARCHAR NOT NULL COLLATE NOCASE,
                fieldValue VARCHAR, PRIMARY KEY (fieldName))",
            "CREATE TABLE miscdata (fieldName VARCHAR NOT NULL, fieldValue VARCHAR DEFAULT '',
                PRIMARY KEY (fieldName))",
            "CREATE TABLE miscdata (fieldName VARCHAR NOT NULL, fieldValue VARCHAR,
                PRIMARY KEY (fieldName) ON CONFLICT REPLACE)",
            "CREATE TABLE miscdata (fieldName VARCHAR NOT NULL, fieldValue VARCHAR,
                PRIMARY KEY (fieldName)) WITHOUT ROWID",
        ] {
            db.execute_batch(sql).unwrap();
            assert_eq!(
                check_table(
                    &db,
                    "miscdata",
                    RECEIPT_SCHEMA,
                    "unsupported_combat_profile_import"
                )
                .unwrap_err()
                .code,
                "unsupported_combat_profile_import",
                "{sql}",
            );
            db.execute_batch("DROP TABLE miscdata").unwrap();
        }
    }
}
