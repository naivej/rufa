//! Disposable schema-51 graph-copy experiment. This is not a save API.
//!
//! The caller does not have a profile lease, durable backup, full persisted
//! revision, receipt recovery, or startup coordination. Keep this test-only.

use super::*;
use rusqlite::TransactionBehavior;
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

struct Disposable(PathBuf);

impl Disposable {
    fn new() -> Self {
        let seed = PathBuf::from(
            std::env::var_os("RUFA_PYFA_DISPOSABLE_PROFILE")
                .expect("set RUFA_PYFA_DISPOSABLE_PROFILE to the generated profile"),
        );
        assert!(
            seed.join("rufa-fixture-owner").is_file(),
            "the seed must be a generated disposable profile"
        );
        let path = std::env::temp_dir().join(format!(
            "rufa-m6-graph-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        let result = Self(path);
        let source = Connection::open_with_flags(
            seed.join("saveddata.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let destination = result.0.join("saveddata.db");
        source
            .execute("VACUUM INTO ?1", [destination.to_str().unwrap()])
            .unwrap();
        result
    }
}

impl Drop for Disposable {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// Explicit columns make additions to a later schema a deliberate change.
// This does not authorize a write to any profile outside this test.
fn copy_graph(db: &Connection, source: i64, name: &str) -> rusqlite::Result<i64> {
    let count = db.execute(
        "INSERT INTO fits (ownerID, shipID, name, timestamp, characterID, damagePatternID, builtinDamagePatternID, booster, targetResistsID, builtinTargetResistsID, modeID, implantLocation, notes, ignoreRestrictions, created, modified, systemSecurity, pilotSecurity)
         SELECT ownerID, shipID, ?1, timestamp, characterID, damagePatternID, builtinDamagePatternID, booster, targetResistsID, builtinTargetResistsID, modeID, implantLocation, notes, ignoreRestrictions, created, modified, systemSecurity, pilotSecurity FROM fits WHERE ID=?2",
        params![name, source],
    )?;
    if count != 1 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    let id = db.last_insert_rowid();
    db.execute(
        "INSERT INTO modules (fitID, itemID, baseItemID, mutaplasmidID, dummySlot, chargeID, state, projected, position, created, modified, spoolType, spoolAmount, projectionRange)
         SELECT ?1, itemID, baseItemID, mutaplasmidID, dummySlot, CASE WHEN position=6 THEN 211 ELSE chargeID END, state, projected, position, created, modified, spoolType, spoolAmount, projectionRange FROM modules WHERE fitID=?2 ORDER BY position, ID",
        params![id, source],
    )?;
    Ok(id)
}

#[test]
#[ignore = "requires a generated disposable schema-51 Pyfa profile"]
fn graph_copy_preserves_source_and_rolls_back_with_constraint_failure() {
    let profile = Disposable::new();
    let mut db = Connection::open(profile.0.join("saveddata.db")).unwrap();
    check_schema(&db).unwrap();
    let original = read_fit(&db, 1, false, false).unwrap();
    assert_eq!(original.fit.modules[6].charge_type_id, Some(210));
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let failed_id = copy_graph(&tx, 1, "Rolled back").unwrap();
    assert!(
        tx.execute("UPDATE modules SET state=99 WHERE fitID=?1", [failed_id])
            .is_err()
    );
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM fits", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );

    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let new_id = copy_graph(&tx, 1, "M6 copy").unwrap();
    tx.commit().unwrap();
    drop(db);
    let fresh = Connection::open_with_flags(
        profile.0.join("saveddata.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let source = read_fit(&fresh, 1, false, false).unwrap();
    let copy = read_fit(&fresh, new_id, false, false).unwrap();
    assert_eq!(
        serde_json::to_value(&source.fit).unwrap(),
        serde_json::to_value(&original.fit).unwrap()
    );
    assert_eq!(source.pilot_id, copy.pilot_id);
    assert_eq!(copy.title, "M6 copy");
    assert_eq!(copy.fit.modules[6].charge_type_id, Some(211));
    let different: i64 = fresh.query_row(
        "SELECT count(*) FROM modules a JOIN modules b ON a.position=b.position AND b.fitID=?2 WHERE a.fitID=?1 AND (a.itemID IS NOT b.itemID OR a.dummySlot IS NOT b.dummySlot OR a.state IS NOT b.state OR (a.position!=6 AND a.chargeID IS NOT b.chargeID))",
        params![1, new_id], |r| r.get(0)).unwrap();
    assert_eq!(different, 0);
    for fit in [1, new_id] {
        assert_eq!(
            fresh
                .query_row("SELECT count(*) FROM modules WHERE fitID=?1", [fit], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap(),
            13
        );
    }
    assert!(
        !fresh
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
    );
}
