//! Clear only the previewed price cache under the managed offline lease.
use tokio_util::sync::CancellationToken;

use super::{
    Connection, CoordinatedOfflineProfile, Issue, TransactionBehavior, acquire_lease, backup_error,
    begin_error, check_cancel, check_commit, check_library_operation_id, check_schema,
    combat_profile_import::{RECEIPT_SCHEMA, check_table, read_receipt, reject_side_effects},
    connect, content_hash, params, problem,
    recovery_graph::{finish_backup, publish_backup},
    storage_error, unknown_outcome, unknown_outcome_issue, write_connection,
};
use crate::preview::{
    PriceCacheClear, PriceCacheClearOutcome, PriceCacheClearReceipt,
    combat_profile_import::with_lookup_budget,
};

const UNSUPPORTED: &str = "unsupported_price_cache_clear";
const PRICE_SCHEMA: &str = "CREATE TABLE prices (typeID INTEGER NOT NULL, price FLOAT,
    time INTEGER NOT NULL, status INTEGER NOT NULL, PRIMARY KEY (typeID))";

pub(super) fn receipt_key(operation_id: &str) -> String {
    format!("rufa.price_cache_clear.v1/{operation_id}")
}

fn row_count(db: &Connection) -> Result<u64, Issue> {
    db.query_row("SELECT count(*) FROM prices", [], |row| {
        row.get::<_, i64>(0)
    })
    .map(|count| count as u64)
    .map_err(storage_error)
}

fn check_clear_schema(db: &Connection) -> Result<(), Issue> {
    check_table(db, "miscdata", RECEIPT_SCHEMA, UNSUPPORTED)?;
    check_table(db, "prices", PRICE_SCHEMA, UNSUPPORTED)?;
    reject_side_effects(db, "prices", UNSUPPORTED)?;
    let dependencies = db.query_row(
        r#"WITH tables AS MATERIALIZED (SELECT name FROM main.sqlite_schema WHERE type='table' LIMIT 257)
           SELECT (SELECT count(*) FROM tables)>256 OR
           EXISTS(SELECT 1 FROM tables t JOIN pragma_foreign_key_list(t.name,'main') fk
                  WHERE fk."table" COLLATE NOCASE='prices')"#,
        [],
        |row| row.get::<_, bool>(0),
    ).map_err(storage_error)?;
    if dependencies {
        return Err(problem(
            UNSUPPORTED,
            "profile.schema",
            "Clearing prices requires at most 256 tables and no foreign keys referencing prices.",
        ));
    }
    Ok(())
}

pub(in crate::preview) fn preview_cache_clear(
    db: &Connection,
    generation: &str,
    cancellation: &CancellationToken,
) -> Result<PriceCacheClear, Issue> {
    check_cancel(cancellation)?;
    with_lookup_budget(db, cancellation, || check_clear_schema(db))?;
    let token = cancellation.clone();
    db.progress_handler(1000, Some(move || token.is_cancelled()))
        .map_err(storage_error)?;
    let snapshot = super::super::hash_rows(
        db,
        (),
        &["SELECT typeID, price, time, status FROM prices ORDER BY typeID"],
        false,
    );
    db.progress_handler(0, None::<fn() -> bool>)
        .map_err(storage_error)?;
    check_cancel(cancellation)?;
    let (rows, _, count) = snapshot?;
    let revision = content_hash(&(generation, rows), "cache_revision")?;
    Ok(PriceCacheClear {
        outcome: if count == 0 {
            PriceCacheClearOutcome::Unchanged
        } else {
            PriceCacheClearOutcome::Preview
        },
        cache_revision: format!("{revision:x}"),
        rows_before: count,
        current_rows: count,
        receipt: None,
    })
}

impl CoordinatedOfflineProfile {
    pub(in crate::preview) fn clear_price_cache(
        &self,
        generation: &str,
        operation_id: &str,
        expected_revision: &str,
        cancellation: &CancellationToken,
    ) -> Result<PriceCacheClear, Issue> {
        check_cancel(cancellation)?;
        let profile = self.storage.directory();
        let _lease = acquire_lease(profile)?;
        self.check_identity()?;
        if generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "Use the generation of the registered offline profile.",
            ));
        }
        let key = receipt_key(operation_id);
        let (mut db, backup_source) = write_connection(profile)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_table(&tx, "miscdata", RECEIPT_SCHEMA, UNSUPPORTED)?;
        if let Some(value) = read_receipt(&tx, &key)? {
            let mut prior: PriceCacheClear = serde_json::from_str(&value).map_err(storage_error)?;
            if prior.outcome != PriceCacheClearOutcome::Committed
                || prior.cache_revision != expected_revision
                || !prior.receipt.as_ref().is_some_and(|receipt| {
                    receipt.operation_id == operation_id && receipt.profile_generation == generation
                })
            {
                return Err(problem(
                    "operation_id_conflict",
                    "operation_id",
                    "Use a new operation ID for a different cache revision.",
                ));
            }
            // A price refresh after a lost response must survive the retry.
            check_table(&tx, "prices", PRICE_SCHEMA, UNSUPPORTED)?;
            prior.current_rows = row_count(&tx)?;
            self.check_identity()?;
            check_cancel(cancellation)?;
            return Ok(prior);
        }
        check_library_operation_id(&tx, operation_id, &key)?;
        let mut plan = preview_cache_clear(&tx, generation, cancellation)?;
        if plan.cache_revision != expected_revision {
            return Err(problem(
                "price_cache_conflict",
                "expected_cache_revision",
                "The saved prices or profile generation changed. Preview the entire cache again.",
            ));
        }
        if plan.rows_before == 0 {
            self.check_identity()?;
            return Ok(plan);
        }
        let (backup_id, backup_sha256, backup) =
            self.attest_library_backup(&backup_source, cancellation, |backup| {
                let original = preview_cache_clear(backup, generation, cancellation)?;
                if original.cache_revision != expected_revision {
                    return Err(backup_error(
                        "The backup did not confirm the previewed prices.",
                    ));
                }
                Ok(())
            })?;
        check_cancel(cancellation)?;
        let before = tx.total_changes();
        let deleted = tx
            .execute("DELETE FROM prices", [])
            .map_err(storage_error)?;
        plan.current_rows = row_count(&tx)?;
        plan.outcome = PriceCacheClearOutcome::Committed;
        plan.receipt = Some(PriceCacheClearReceipt {
            operation_id: operation_id.to_owned(),
            profile_generation: generation.to_owned(),
            backup_id,
            backup_sha256,
        });
        let value = serde_json::to_string(&plan).map_err(storage_error)?;
        tx.execute(
            "INSERT OR ABORT INTO miscdata (fieldName, fieldValue) VALUES (?1, ?2)",
            params![key, value],
        )
        .map_err(storage_error)?;
        if deleted as u64 != plan.rows_before
            || plan.current_rows != 0
            || tx.total_changes().checked_sub(before) != Some(plan.rows_before + 1)
        {
            return Err(problem(
                "unexpected_price_cache_changes",
                "profile",
                "The price or receipt changes differed from the preview. The clear was rolled back.",
            ));
        }
        self.check_identity()?;
        let (tx, backup) = publish_backup(tx, Some(backup), cancellation)?;
        finish_backup(backup, check_commit(tx.commit(), &db))?;

        let mut reader = connect(profile).map_err(unknown_outcome_issue)?;
        let snapshot = reader.transaction().map_err(unknown_outcome)?;
        if read_receipt(&snapshot, &key)
            .map_err(unknown_outcome_issue)?
            .as_deref()
            != Some(&value)
            || row_count(&snapshot).map_err(unknown_outcome_issue)? != 0
        {
            return Err(unknown_outcome(
                "A fresh reader did not confirm the empty cache and receipt.",
            ));
        }
        self.check_identity().map_err(unknown_outcome_issue)?;
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_revision_binds_generation_null_zero_and_status_even_with_equal_counts() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(&format!(
            "{PRICE_SCHEMA}; {RECEIPT_SCHEMA};
            INSERT INTO prices VALUES (34, NULL, 1000000.5, 2);"
        ))
        .unwrap();
        let token = CancellationToken::new();
        let revision = |generation| {
            let plan = preview_cache_clear(&db, generation, &token).unwrap();
            assert_eq!(plan.rows_before, 1);
            plan.cache_revision
        };
        let absent = revision("first");
        assert_ne!(absent, revision("second"));
        db.execute("UPDATE prices SET price=0", []).unwrap();
        let zero = revision("first");
        assert_ne!(absent, zero);
        db.execute("UPDATE prices SET status=1", []).unwrap();
        assert_ne!(zero, revision("first"));

        db.execute("UPDATE prices SET price=zeroblob(4194305)", [])
            .unwrap();
        let issue = || {
            preview_cache_clear(&db, "first", &token)
                .err()
                .unwrap()
                .code
        };
        assert_eq!(issue(), "resource_limit");
        token.cancel();
        assert_eq!(issue(), "cancelled");
        assert_eq!(row_count(&db).unwrap(), 1);
    }
}
