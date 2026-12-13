//! Protected offline updates for the Attribute Editor's composite-key rows.
use rusqlite::params;
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use super::{
    Connection, CoordinatedOfflineProfile, Issue, TransactionBehavior, acquire_lease, backup_error,
    begin_error, check_cancel, check_commit, check_library_operation_id, check_schema,
    combat_profile_import::{RECEIPT_SCHEMA, check_table, read_receipt},
    connect, content_hash, problem, pyfa_modified_now,
    recovery_graph::{finish_backup, publish_backup},
    storage_error, unknown_outcome, unknown_outcome_issue, write_connection,
};
use crate::preview::{
    EditedAttributeOverrides, OverrideEdit, OverrideEditOutcome, OverrideEditReceipt,
    OverrideValueChange, attribute_override_edit::Editor,
    combat_profile_import::with_lookup_budget,
};

const SCHEMA: &str = "CREATE TABLE overrides (itemID INTEGER NOT NULL, attrID INTEGER NOT NULL,
    value FLOAT NOT NULL, created DATETIME, modified DATETIME, PRIMARY KEY (itemID, attrID))";
const UNSUPPORTED: &str = "unsupported_override_edit";
const MAX_ROWS: usize = 4096;

pub(super) fn receipt_key(operation_id: &str) -> String {
    format!("rufa.attribute_override_edit.v1/{operation_id}")
}

fn check_tables(db: &Connection) -> Result<(), Issue> {
    check_table(db, "miscdata", RECEIPT_SCHEMA, UNSUPPORTED)?;
    check_table(db, "overrides", SCHEMA, UNSUPPORTED)?;
    let altered = db.query_row(
        r#"WITH tables AS MATERIALIZED (SELECT name FROM main.sqlite_schema WHERE type='table' LIMIT 257)
           SELECT (SELECT count(*) FROM tables)>256 OR
           EXISTS(SELECT 1 FROM tables t JOIN pragma_foreign_key_list(t.name,'main') fk
                  WHERE fk."table" COLLATE NOCASE='overrides') OR
           EXISTS(SELECT 1 FROM main.sqlite_schema
                  WHERE tbl_name COLLATE NOCASE IN ('overrides','miscdata') AND
                  (type='trigger' OR (type='index' AND
                      name NOT IN ('sqlite_autoindex_miscdata_1', 'sqlite_autoindex_overrides_1') AND
                      sql NOT IN ('CREATE INDEX "ix_overrides_attrID" ON overrides ("attrID")',
                                  'CREATE INDEX "ix_overrides_itemID" ON overrides ("itemID")'))))"#,
        [],
        |row| row.get::<_, bool>(0),
    ).map_err(storage_error)?;
    if altered {
        return Err(problem(
            UNSUPPORTED,
            "profile.schema",
            "Expected at most 256 tables, no incoming override references, no triggers and only Pyfa indexes on overrides and miscdata.",
        ));
    }
    Ok(())
}

#[derive(PartialEq, Serialize)]
struct Stored {
    item: u32,
    attribute: u32,
    value: f64,
    created: Option<String>,
    modified: Option<String>,
}

impl Stored {
    fn key(&self) -> (u32, u32) {
        (self.item, self.attribute)
    }
}

fn limit() -> Issue {
    problem(
        "resource_limit",
        "overrides",
        "Editing supports up to 4096 stored overrides per profile.",
    )
}

fn read(db: &Connection) -> Result<Vec<Stored>, Issue> {
    let invalid = |_| {
        problem(
            UNSUPPORTED,
            "overrides",
            "Expected positive item and attribute IDs, finite values and short Pyfa timestamps.",
        )
    };
    let mut statement = db
        .prepare(
            "SELECT CASE WHEN typeof(itemID)='integer' THEN itemID END,
                CASE WHEN typeof(attrID)='integer' THEN attrID END,
                CASE WHEN typeof(value) IN ('integer','real') THEN value END,
                CASE WHEN typeof(created)='text' AND octet_length(created)<=128 THEN created
                     WHEN created IS NOT NULL THEN 0 END,
                CASE WHEN typeof(modified)='text' AND octet_length(modified)<=128 THEN modified
                     WHEN modified IS NOT NULL THEN 0 END
         FROM overrides ORDER BY itemID, attrID LIMIT ?1",
        )
        .map_err(storage_error)?;
    let mut rows = statement
        .query([(MAX_ROWS + 1) as i64])
        .map_err(storage_error)?;
    let mut entries = Vec::new();
    while let Some(row) = rows.next().map_err(storage_error)? {
        if entries.len() == MAX_ROWS {
            return Err(limit());
        }
        let entry = Stored {
            item: row.get(0).map_err(invalid)?,
            attribute: row.get(1).map_err(invalid)?,
            value: row.get(2).map_err(invalid)?,
            created: row.get(3).map_err(invalid)?,
            modified: row.get(4).map_err(invalid)?,
        };
        if entry.item == 0 || entry.attribute == 0 || !entry.value.is_finite() {
            return Err(problem(
                UNSUPPORTED,
                "overrides",
                "Invalid stored override ID or value.",
            ));
        }
        entries.push(entry);
    }
    Ok(entries)
}

struct Plan {
    result: EditedAttributeOverrides,
    rows: Vec<Stored>,
    removals: Vec<(u32, u32)>,
}

fn plan(
    db: &Connection,
    editor: Editor<'_>,
    cancellation: &CancellationToken,
) -> Result<Plan, Issue> {
    check_cancel(cancellation)?;
    let mut rows = with_lookup_budget(db, cancellation, || {
        check_tables(db)?;
        read(db)
    })?;
    let edit = editor.edit;
    let rows_before = rows.len();
    let mut removals = Vec::new();
    let mut unresolved_removed = 0;
    let mut updated = 0;
    let mut inserted = 0;
    let mut change = None;
    let selected = match edit {
        OverrideEdit::Change { type_id, .. } | OverrideEdit::RemoveItem { type_id } => {
            if editor.catalog.item(type_id).is_none() {
                return Err(problem(
                    "invalid_override",
                    "edit.type_id",
                    "Use an item ID from the pinned catalog.",
                ));
            }
            Some(type_id)
        }
        OverrideEdit::Clear {} => None,
    };
    for row in &rows {
        check_cancel(cancellation)?;
        if selected.is_some_and(|id| id != row.item) {
            continue;
        }
        let grid = editor.attributes.override_base(row.item, row.attribute);
        let unresolved = grid.is_none() || editor.catalog.item(row.item).is_none();
        if let Some((name, _)) = &grid
            && editor
                .attributes
                .override_name_collision(row.item, row.attribute, name)
        {
            return Err(problem(
                UNSUPPORTED,
                "overrides",
                "A saved attribute shares its grid name with a different attribute ID.",
            ));
        }
        let visible = grid.is_some_and(|(_, base)| base.is_some()) && !unresolved;
        let remove = match edit {
            OverrideEdit::Change { .. } => false,
            OverrideEdit::RemoveItem { .. } => visible,
            OverrideEdit::Clear {} => visible || unresolved,
        };
        if remove {
            removals.push(row.key());
            unresolved_removed += usize::from(unresolved);
        }
    }
    if let OverrideEdit::Change {
        type_id,
        attribute_id,
        value,
    } = edit
    {
        if !value.is_finite() {
            return Err(problem(
                "invalid_override",
                "edit.value",
                "Supply a finite grid value.",
            ));
        }
        let base = editor
            .attributes
            .override_base(type_id, attribute_id)
            .and_then(|(name, base)| {
                base.filter(|_| !editor.attributes.override_name_collision(type_id, attribute_id, &name))
            })
            .ok_or_else(|| {
                problem(
                    "invalid_override",
                    "edit.attribute_id",
                    "Choose an unambiguous attribute in this item's base grid. Inspect the item with include_attributes.",
                )
            })?;
        let key = (type_id, attribute_id);
        let index = rows.binary_search_by_key(&key, Stored::key);
        let previous_value = index.ok().map(|i| rows[i].value);
        let saved_value = (value != base).then_some(value);
        change = Some(OverrideValueChange {
            base_value: base,
            previous_value,
            saved_value,
        });
        match (index, saved_value) {
            (Ok(_), None) => removals.push(key),
            (Ok(i), Some(v)) if v != rows[i].value => updated = 1,
            (Err(_), Some(_)) if rows.len() == MAX_ROWS => return Err(limit()),
            (Err(_), Some(_)) => inserted = 1,
            _ => {}
        }
    }
    let removed = removals.len();
    let outcome = if removed + inserted + updated == 0 {
        OverrideEditOutcome::Unchanged
    } else {
        OverrideEditOutcome::Preview
    };
    // Bind the resolved grid too. A later game data pin could change a base
    // value or which rows the editor can remove without changing the profile.
    let revision = content_hash(
        &(
            "rufa.attribute_override_edit.v1",
            editor.generation,
            edit,
            &rows,
            &change,
            &removals,
            unresolved_removed,
        ),
        "edit",
    )?;
    // Both sequences are in composite primary key order.
    rows.retain(|row| removals.binary_search(&row.key()).is_err());
    Ok(Plan {
        result: EditedAttributeOverrides {
            outcome,
            edit,
            override_revision: format!("{revision:x}"),
            rows_before,
            rows_after: rows_before + inserted - removed,
            current_rows: rows_before,
            inserted,
            updated,
            removed,
            unresolved_removed,
            change,
            receipt: None,
        },
        rows,
        removals,
    })
}

pub(in crate::preview) fn preview_overrides(
    db: &Connection,
    editor: Editor<'_>,
    cancellation: &CancellationToken,
) -> Result<EditedAttributeOverrides, Issue> {
    Ok(plan(db, editor, cancellation)?.result)
}

fn unexpected() -> Issue {
    problem(
        "unexpected_override_changes",
        "overrides",
        "The stored overrides did not match the planned change.",
    )
}

fn apply(db: &Connection, plan: &mut Plan, cancellation: &CancellationToken) -> Result<(), Issue> {
    if !plan.removals.is_empty() {
        let mut delete = db
            .prepare("DELETE FROM overrides WHERE itemID=?1 AND attrID=?2")
            .map_err(storage_error)?;
        for &(item, attribute) in &plan.removals {
            check_cancel(cancellation)?;
            if delete.execute([item, attribute]).map_err(storage_error)? != 1 {
                return Err(unexpected());
            }
        }
    } else if let OverrideEdit::Change {
        type_id,
        attribute_id,
        value,
    } = plan.result.edit
    {
        let timestamp = pyfa_modified_now(db)?;
        let changed = match plan.rows.binary_search_by_key(&(type_id, attribute_id), Stored::key) {
            Ok(index) => {
                let row = &mut plan.rows[index];
                row.value = value;
                row.modified = Some(timestamp.clone());
                db.execute("UPDATE overrides SET value=?3, modified=?4 WHERE itemID=?1 AND attrID=?2",
                    params![type_id, attribute_id, value, timestamp])
            }
            Err(index) => {
                plan.rows.insert(index, Stored { item: type_id, attribute: attribute_id, value, created: Some(timestamp.clone()), modified: None });
                db.execute("INSERT INTO overrides (itemID, attrID, value, created) VALUES (?1, ?2, ?3, ?4)",
                    params![type_id, attribute_id, value, timestamp])
            }
        }.map_err(storage_error)?;
        if changed != 1 {
            return Err(unexpected());
        }
    }
    Ok(())
}

fn conflict() -> Issue {
    problem(
        "operation_id_conflict",
        "operation_id",
        "Use a new operation ID for a different override edit.",
    )
}

impl CoordinatedOfflineProfile {
    pub(in crate::preview) fn edit_attribute_overrides(
        &self,
        editor: Editor<'_>,
        operation_id: &str,
        expected_revision: &str,
        cancellation: &CancellationToken,
    ) -> Result<EditedAttributeOverrides, Issue> {
        check_cancel(cancellation)?;
        let profile = self.storage.directory();
        let _lease = acquire_lease(profile)?;
        self.check_identity()?;
        if editor.generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "Use the generation of the registered offline profile.",
            ));
        }
        let key = receipt_key(operation_id);
        let mut db = write_connection(profile)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_table(&tx, "miscdata", RECEIPT_SCHEMA, UNSUPPORTED)?;
        if let Some(value) = read_receipt(&tx, &key)? {
            let mut prior: EditedAttributeOverrides =
                serde_json::from_str(&value).map_err(storage_error)?;
            if prior.outcome != OverrideEditOutcome::Committed
                || prior.edit != editor.edit
                || prior.override_revision != expected_revision
                || !prior.receipt.as_ref().is_some_and(|r| {
                    r.operation_id == operation_id && r.profile_generation == self.generation
                })
            {
                return Err(conflict());
            }
            check_table(&tx, "overrides", SCHEMA, UNSUPPORTED)?;
            prior.current_rows = tx
                .query_row("SELECT count(*) FROM overrides", [], |row| {
                    row.get::<_, i64>(0)
                })
                .map(|count| count as usize)
                .map_err(storage_error)?;
            self.check_identity()?;
            check_cancel(cancellation)?;
            return Ok(prior);
        }
        check_library_operation_id(&tx, operation_id, &key)?;
        let mut proposal = plan(&tx, editor, cancellation)?;
        if proposal.result.override_revision != expected_revision {
            return Err(problem(
                "override_conflict",
                "expected_override_revision",
                "The override edit or committed rows changed. Inspect the entries and preview the edit again.",
            ));
        }
        check_cancel(cancellation)?;
        if proposal.result.outcome == OverrideEditOutcome::Unchanged {
            self.check_identity()?;
            return Ok(proposal.result);
        }
        let (backup_id, backup_sha256, backup) =
            self.attest_library_backup(&tx, cancellation, |backup| {
                let before = preview_overrides(backup, editor, cancellation)?;
                if before.override_revision != expected_revision {
                    return Err(backup_error(
                        "The backup could not confirm the saved override preimage.",
                    ));
                }
                Ok(())
            })?;
        check_cancel(cancellation)?;
        let before = tx.total_changes();
        apply(&tx, &mut proposal, cancellation)?;
        let result = &mut proposal.result;
        result.outcome = OverrideEditOutcome::Committed;
        result.current_rows = result.rows_after;
        result.receipt = Some(OverrideEditReceipt {
            operation_id: operation_id.to_owned(),
            profile_generation: self.generation.clone(),
            backup_id,
            backup_sha256,
        });
        let value = serde_json::to_string(result).map_err(storage_error)?;
        tx.execute(
            "INSERT OR ABORT INTO miscdata (fieldName,fieldValue) VALUES (?1,?2)",
            params![key, value],
        )
        .map_err(storage_error)?;
        let changes = result.inserted + result.updated + result.removed + 1;
        if tx.total_changes().checked_sub(before) != Some(changes as u64)
            || read(&tx)? != proposal.rows
            || read_receipt(&tx, &key)?.as_deref() != Some(&value)
        {
            return Err(unexpected());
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
            || read(&snapshot).map_err(unknown_outcome_issue)? != proposal.rows
        {
            return Err(unknown_outcome(
                "A fresh reader could not confirm the edited overrides and receipt.",
            ));
        }
        self.check_identity().map_err(unknown_outcome_issue)?;
        Ok(proposal.result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_preimage_rejects_nonfinite_values_and_malformed_timestamp_cells() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(&format!(
            "{SCHEMA}; INSERT INTO overrides(itemID,attrID,value) VALUES (499,50,0);"
        ))
        .unwrap();
        let rows = read(&db).unwrap();
        assert_eq!(rows[0].value, 0.0);
        for clause in [
            "value=1e999",
            "modified=zeroblob(1024)",
            "created=2",
            "itemID=0",
            "attrID=-1",
        ] {
            let tx = db.unchecked_transaction().unwrap();
            tx.execute(&format!("UPDATE overrides SET {clause}"), [])
                .unwrap();
            assert_eq!(read(&tx).err().unwrap().code, UNSUPPORTED);
        }
        assert!(rows == read(&db).unwrap());
    }
}
