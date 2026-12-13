//! Pyfa Database preferences clear the entire selected saved library.
//! Refuse to leave a fit pointing at a deleted profile, even on legacy data.

use super::{
    Connection, Issue, OptionalExtension, combat_profile_import::check_table, content_hash,
    launcher_copy::FITS, problem, storage_error,
};
use crate::preview::{
    CombatClearCounts, CombatProfileEditOutcome, CombatProfileKind, EditedCombatProfiles,
    combat_profile_edit::{CombatEditPlan, CombatEditRequest, combat_table},
    combat_profile_import::with_lookup_budget,
};
use tokio_util::sync::CancellationToken;

const UNSUPPORTED: &str = "unsupported_combat_profile_edit";

fn check_references(db: &Connection, table: &str) -> Result<(), Issue> {
    check_table(db, "fits", FITS, UNSUPPORTED)?;
    let extra = db.query_row(
        r#"WITH tables AS MATERIALIZED (SELECT name FROM main.sqlite_schema WHERE type='table' LIMIT 257)
           SELECT (SELECT count(*) FROM tables)>256 OR
           EXISTS(SELECT 1 FROM tables t JOIN pragma_foreign_key_list(t.name,'main') fk
                  WHERE fk."table" COLLATE NOCASE=?1 AND t.name COLLATE NOCASE!='fits')"#,
        [table],
        |row| row.get::<_, bool>(0),
    ).map_err(storage_error)?;
    if extra {
        return Err(problem(
            UNSUPPORTED,
            "profile.schema",
            "Clearing a combat library requires at most 256 tables and only Pyfa's fit references.",
        ));
    }
    Ok(())
}

// SQLite can store a blob in any of the non-key columns. Check record sizes
// from SQLite's metadata before fetching cells for the aggregate revision cap.
fn check_sizes(db: &Connection, kind: CombatProfileKind) -> Result<(), Issue> {
    let table = combat_table(kind);
    let geometry = match kind {
        CombatProfileKind::DamagePatterns => "",
        CombatProfileKind::Targets => {
            " + ifnull(octet_length(maxVelocity),0) + ifnull(octet_length(signatureRadius),0)
              + ifnull(octet_length(radius),0) + ifnull(octet_length(hp),0)"
        }
    };
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM {table} WHERE
         ifnull(octet_length(name),0) + ifnull(octet_length(emAmount),0)
         + ifnull(octet_length(thermalAmount),0) + ifnull(octet_length(kineticAmount),0)
         + ifnull(octet_length(explosiveAmount),0) + ifnull(octet_length(ownerID),0)
         + ifnull(octet_length(created),0) + ifnull(octet_length(modified),0)
         {geometry} > 4194304)"
    );
    if db
        .query_row(&sql, [], |r| r.get::<_, bool>(0))
        .map_err(storage_error)?
    {
        return Err(problem(
            "resource_limit",
            "profile",
            "A saved combat profile exceeds the 4 MiB revision limit.",
        ));
    }
    Ok(())
}

pub(in crate::preview) fn plan_combat_clear(
    db: &Connection,
    request: CombatEditRequest<'_>,
    expected: Option<&str>,
    cancellation: &CancellationToken,
) -> Result<CombatEditPlan, Issue> {
    let kind = request.kind;
    let table = combat_table(kind);
    let (field, label) = match kind {
        CombatProfileKind::DamagePatterns => ("damagePatternID", "damage pattern"),
        CombatProfileKind::Targets => ("targetResistsID", "target profile"),
    };
    with_lookup_budget(db, cancellation, || {
        check_references(db, table)?;
        check_sizes(db, kind)
    })?;
    let (rows, _, count) = with_lookup_budget(db, cancellation, || {
        super::super::hash_rows(
            db,
            (),
            &[&format!("SELECT * FROM {table} ORDER BY ID")],
            false,
        )
    })?;
    let selected = with_lookup_budget(db, cancellation, || {
        db.query_row(
            &format!(
                "SELECT f.ID, p.ID FROM fits f JOIN {table} p ON p.ID=f.{field}
                      ORDER BY f.ID LIMIT 1"
            ),
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(storage_error)
    })?;
    let revision = content_hash(
        &(
            "rufa.combat_clear.v1",
            request.generation,
            kind,
            rows,
            selected,
        ),
        "edit",
    )?;
    let library_revision = format!("{revision:x}");
    if expected.is_some_and(|value| value != library_revision) {
        return Err(problem(
            "library_conflict",
            "expected_library_revision",
            "The selected library or a saved fit selection changed. Preview the clear again.",
        ));
    }
    if let Some((fit, id)) = selected {
        return Err(problem(
            "combat_profile_in_use",
            "edit.action",
            format!(
                "Saved fit {fit} selects {label} {id}. No rows were cleared. Change its selection in Pyfa or with select_saved_fit_combat_profiles, then preview again."
            ),
        ));
    }
    Ok(CombatEditPlan {
        result: EditedCombatProfiles {
            kind,
            library_revision,
            outcome: if count == 0 {
                CombatProfileEditOutcome::Unchanged
            } else {
                CombatProfileEditOutcome::Preview
            },
            clear: Some(CombatClearCounts {
                remove: count,
                current_rows: count,
            }),
            before: None,
            after: None,
            receipt: None,
        },
        after: None,
        allocated_id: None,
    })
}

pub(super) fn row_count(db: &Connection, kind: CombatProfileKind) -> Result<u64, Issue> {
    let table = combat_table(kind);
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
        row.get::<_, i64>(0)
    })
    .map(|count| count as u64)
    .map_err(storage_error)
}

pub(super) fn apply(
    db: &Connection,
    kind: CombatProfileKind,
    cancellation: &CancellationToken,
) -> Result<u64, Issue> {
    // DamagePattern.name is a Python property. Stock Pyfa's filter evaluates
    // to true even for saved Uniform patterns. Built-ins live outside these tables.
    let table = combat_table(kind);
    with_lookup_budget(db, cancellation, || {
        db.execute(&format!("DELETE FROM {table}"), [])
            .map(|count| count as u64)
            .map_err(storage_error)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::CombatProfileEdit;

    #[test]
    fn clear_binds_unnamed_rows_and_ignores_only_builtin_fit_references() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(&format!(
            "PRAGMA foreign_keys=OFF;
             {FITS};
             CREATE TABLE damagePatterns(ID INTEGER PRIMARY KEY, name TEXT, modified DATETIME,
                emAmount FLOAT, thermalAmount FLOAT, kineticAmount FLOAT, explosiveAmount FLOAT, ownerID INTEGER, created DATETIME);
             INSERT INTO damagePatterns(ID,name) VALUES (5, 'Uniform'), (6, NULL);
             INSERT INTO fits(ID,shipID,name,timestamp,booster,implantLocation,builtinDamagePatternID)
             VALUES (1,602,'Control',0,0,0,5);"
        )).unwrap();
        let cancel = CancellationToken::new();
        let request = CombatEditRequest {
            generation: "fixture",
            kind: CombatProfileKind::DamagePatterns,
            edit: &CombatProfileEdit::Clear {},
        };
        let preview = || plan_combat_clear(&db, request, None, &cancel);
        let plan = preview().unwrap();
        assert_eq!(plan.result.clear.unwrap().remove, 2);
        db.execute("UPDATE damagePatterns SET modified='new' WHERE ID=6", [])
            .unwrap();
        let stale = plan_combat_clear(&db, request, Some(&plan.result.library_revision), &cancel);
        assert_eq!(stale.err().unwrap().code, "library_conflict");
        db.execute("UPDATE fits SET damagePatternID=5", []).unwrap();
        assert_eq!(preview().err().unwrap().code, "combat_profile_in_use");
        cancel.cancel();
        assert_eq!(preview().err().unwrap().code, "cancelled");
    }
}
