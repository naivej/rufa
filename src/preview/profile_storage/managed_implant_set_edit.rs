//! Manage a single saved implant set under the registered offline lease.
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Connection, CoordinatedOfflineProfile, Issue, OptionalExtension, TransactionBehavior,
    acquire_lease, backup_error, begin_error,
    character_implant_edit::{FIT_IMPLANTS_SCHEMA, IMPLANT_SET_MAP_SCHEMA},
    character_roster_edit::{CHAR_IMPLANTS_SCHEMA, IMPLANTS_SCHEMA},
    check_cancel, check_commit, check_library_operation_id, check_schema,
    combat_profile_import::{RECEIPT_SCHEMA, check_table, read_receipt},
    connect, content_hash, params, problem, pyfa_modified_now,
    recovery_graph::{finish_backup, publish_backup},
    storage_error, unknown_outcome, unknown_outcome_issue, write_connection,
};
use crate::{
    TypeId,
    preview::{
        EditedSavedImplantSet, ImplantImportReceipt, ImplantSetEdit, ImplantSetEditOutcome,
        ImplantSetEditRow, ImplantSetEditSnapshot, catalog_browse::BrowseIndex,
        combat_profile_import::with_lookup_budget, eft::is_pyfa_whitespace,
        implant_library::NAME_BYTES, implant_set_edit::ImplantSetEditCommit,
    },
};

const UNSUPPORTED: &str = "unsupported_implant_set_edit";
const IMPLANT_SETS_SCHEMA: &str = "
    CREATE TABLE implantSets (ID INTEGER NOT NULL, name VARCHAR NOT NULL, created DATETIME,
        modified DATETIME, PRIMARY KEY (ID))";
const MAX_SET_IMPLANTS: i64 = 10;
// A valid UTF-8 name may take twice as many bytes when SQLite stores UTF-16.
const MAX_STORED_CELL_BYTES: i64 = (2 * NAME_BYTES) as i64;

#[derive(Deserialize, Serialize)]
struct RecordedEdit {
    request_hash: String,
    result: EditedSavedImplantSet,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct StoredSet {
    id: i64,
    name: String,
    created: Option<String>,
    modified: Option<String>,
    implants: Vec<StoredImplant>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct StoredImplant {
    id: i64,
    type_id: Option<i64>,
    active: Option<i64>,
    created: Option<String>,
    modified: Option<String>,
    shared: bool,
}

#[derive(Serialize)]
struct CopyAllocation {
    set_id: i64,
    implant_ids: Vec<i64>,
    dangling_link: bool,
}

#[derive(Serialize)]
struct AddAllocation {
    implant_id: i64,
    dangling_link: bool,
}

#[derive(Serialize)]
#[serde(untagged)] // Preserve the v1 copy revision preimage.
enum EditAllocation {
    Copy(CopyAllocation),
    Add(AddAllocation),
}

struct EditPlan {
    before: StoredSet,
    after: Option<StoredSet>,
    library_revision: String,
    added_implant: Option<i64>,
    removed_implants: Vec<i64>,
}

pub(super) fn receipt_key(operation_id: &str) -> String {
    format!("rufa.implant_set_edit.v1/{operation_id}")
}

fn library_conflict() -> Issue {
    problem(
        "library_conflict",
        "expected_library_revision",
        "The edit, selected set, destination name or physical row state changed. Preview the edit again.",
    )
}

fn unexpected_rows() -> Issue {
    problem(
        "unexpected_implant_set_changes",
        "profile",
        "The saved implant set rows did not match the planned edit.",
    )
}

fn invalid_rows() -> Issue {
    problem(
        UNSUPPORTED,
        "edit.set_id",
        "The selected set has an invalid or shared physical implant row.",
    )
}

pub(in crate::preview) fn preview_implant_set_edit(
    db: &Connection,
    generation: &str,
    edit: &ImplantSetEdit,
    catalog: &BrowseIndex,
    cancellation: &CancellationToken,
) -> Result<EditedSavedImplantSet, Issue> {
    check_cancel(cancellation)?;
    check_edit_schema(db, cancellation)?;
    let plan = plan_edit(db, generation, edit, None, catalog, cancellation)?;
    Ok(plan.preview())
}

impl CoordinatedOfflineProfile {
    pub(in crate::preview) fn edit_implant_set(
        &self,
        command: ImplantSetEditCommit<'_>,
        catalog: &BrowseIndex,
        cancellation: &CancellationToken,
    ) -> Result<EditedSavedImplantSet, Issue> {
        check_cancel(cancellation)?;
        let profile = self.storage.directory();
        let _lease = acquire_lease(profile)?;
        self.check_identity()?;
        let ImplantSetEditCommit {
            generation,
            operation_id,
            expected_revision,
            edit,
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
            let mut recorded: RecordedEdit = serde_json::from_str(&value).map_err(storage_error)?;
            if recorded.request_hash != request_hash
                || !recorded.result.receipt.as_ref().is_some_and(|receipt| {
                    receipt.operation_id == operation_id && receipt.profile_generation == generation
                })
            {
                return Err(problem(
                    "operation_id_conflict",
                    "operation_id",
                    "Use a new operation ID for changed inputs or a different operation.",
                ));
            }
            self.check_identity()?;
            recorded.result.historical = Some(true);
            return Ok(recorded.result);
        }
        check_library_operation_id(&tx, operation_id, &key)?;
        if expected_revision.len() != 64 {
            return Err(library_conflict());
        }
        check_edit_schema(&tx, cancellation)?;
        let mut plan = plan_edit(
            &tx,
            generation,
            edit,
            Some(expected_revision),
            catalog,
            cancellation,
        )?;
        if plan.unchanged() {
            self.check_identity()?;
            check_cancel(cancellation)?;
            return Ok(plan.result(ImplantSetEditOutcome::Unchanged, None));
        }
        let (backup_id, backup_sha256, backup) =
            self.attest_library_backup(&backup_source, cancellation, |db| {
                plan_edit(
                    db,
                    generation,
                    edit,
                    Some(expected_revision),
                    catalog,
                    cancellation,
                )
                .map(|_| ())
                .map_err(|issue| {
                    if issue.code == "cancelled" {
                        issue
                    } else {
                        backup_error(format!(
                            "The backup could not confirm the implant set edit preimage. {}",
                            issue.detail
                        ))
                    }
                })
            })?;
        check_cancel(cancellation)?;

        let before_changes = tx.total_changes();
        let changed_rows = apply_edit(&tx, edit, &mut plan)?;
        let receipt = ImplantImportReceipt {
            operation_id: operation_id.to_owned(),
            profile_generation: generation.to_owned(),
            backup_id,
            backup_sha256,
        };
        let recorded = RecordedEdit {
            request_hash,
            result: plan.result(ImplantSetEditOutcome::Committed, Some(receipt)),
        };
        let value = serde_json::to_string(&recorded).map_err(storage_error)?;
        tx.execute(
            "INSERT OR ABORT INTO miscdata (fieldName, fieldValue) VALUES (?1, ?2)",
            params![key, value],
        )
        .map_err(storage_error)?;
        if tx.total_changes().checked_sub(before_changes) != Some(changed_rows + 1) {
            return Err(unexpected_rows());
        }
        verify_edit(&tx, &plan)?;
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
                "A fresh reader did not confirm the implant set edit receipt.",
            ));
        }
        verify_edit(&snapshot, &plan).map_err(unknown_outcome_issue)?;
        self.check_identity().map_err(unknown_outcome_issue)?;
        Ok(recorded.result)
    }
}

fn check_edit_schema(db: &Connection, cancellation: &CancellationToken) -> Result<(), Issue> {
    for (table, schema) in [
        ("implantSets", IMPLANT_SETS_SCHEMA),
        ("implants", IMPLANTS_SCHEMA),
        ("implantSetMap", IMPLANT_SET_MAP_SCHEMA),
        ("charImplants", CHAR_IMPLANTS_SCHEMA),
        ("fitImplants", FIT_IMPLANTS_SCHEMA),
        ("miscdata", RECEIPT_SCHEMA),
    ] {
        check_table(db, table, schema, UNSUPPORTED)?;
    }
    let altered = with_lookup_budget(db, cancellation, || {
        db.query_row(
            "WITH tables AS MATERIALIZED (SELECT name FROM main.sqlite_schema WHERE type='table' LIMIT 257)
             SELECT (SELECT count(*) FROM tables)>256 OR
                 EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='trigger' AND
                        tbl_name COLLATE NOCASE IN ('implantSets','implants','implantSetMap','miscdata')) OR
                 EXISTS(SELECT 1 FROM tables t JOIN pragma_foreign_key_list(t.name,'main') fk
                      WHERE fk.\"table\" COLLATE NOCASE IN ('implantSets','implants','implantSetMap','miscdata')
                        AND NOT (
                            (fk.\"table\" COLLATE NOCASE='implants' AND fk.\"from\" COLLATE NOCASE='implantID'
                               AND t.name COLLATE NOCASE IN ('charImplants','fitImplants','implantSetMap'))
                            OR (fk.\"table\" COLLATE NOCASE='implantSets' AND fk.\"from\" COLLATE NOCASE='setID'
                               AND t.name COLLATE NOCASE='implantSetMap')))",
            [],
            |row| row.get::<_, bool>(0),
        ).map_err(storage_error)
    })?;
    if altered {
        return Err(problem(
            UNSUPPORTED,
            "profile.schema",
            "A trigger, foreign key or unsupported table count prevents a bounded implant set edit.",
        ));
    }
    Ok(())
}

fn plan_edit(
    db: &Connection,
    generation: &str,
    edit: &ImplantSetEdit,
    expected: Option<&str>,
    catalog: &BrowseIndex,
    cancellation: &CancellationToken,
) -> Result<EditPlan, Issue> {
    let (set_id, raw_name, selected_implant) = match edit {
        ImplantSetEdit::Copy { set_id, name } | ImplantSetEdit::Rename { set_id, name } => {
            (*set_id, Some(name.as_str()), None)
        }
        ImplantSetEdit::RemoveImplant { set_id, implant_id }
        | ImplantSetEdit::SetActive {
            set_id, implant_id, ..
        } => (*set_id, None, Some(*implant_id)),
        ImplantSetEdit::AddImplant { set_id, .. } | ImplantSetEdit::Delete { set_id } => {
            (*set_id, None, None)
        }
    };
    if set_id <= 0 {
        return Err(problem(
            "invalid_implant_set_id",
            "edit.set_id",
            "Use a positive saved set ID.",
        ));
    }
    if selected_implant.is_some_and(|id| id <= 0) {
        return Err(problem(
            "invalid_implant_id",
            "edit.implant_id",
            "Use a positive physical implant ID.",
        ));
    }
    let name = raw_name.map(edit_name).transpose()?;
    let (before, taken, allocation) = with_lookup_budget(db, cancellation, || {
        let before = read_set(db, set_id)?;
        let taken = match name {
            Some(name) => db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM implantSets WHERE
                         (CASE WHEN typeof(name)='text' AND octet_length(name)<=?2 THEN name END)
                         COLLATE BINARY=?1)",
                    params![name, MAX_STORED_CELL_BYTES],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(storage_error)?,
            None => false,
        };
        let allocation = match (edit, &before) {
            (ImplantSetEdit::Copy { .. }, Some(row)) if !taken => {
                Some(EditAllocation::Copy(allocate_copy(db, row.implants.len())?))
            }
            (ImplantSetEdit::AddImplant { .. }, Some(_)) => {
                Some(EditAllocation::Add(allocate_add(db)?))
            }
            _ => None,
        };
        Ok((before, taken, allocation))
    })?;
    let library_revision = format!(
        "{:x}",
        content_hash(
            &(
                "rufa.implant_set_edit.v1",
                generation,
                edit,
                &before,
                taken,
                &allocation
            ),
            "edit",
        )?
    );
    if expected.is_some_and(|expected| expected != library_revision) {
        return Err(library_conflict());
    }
    let before = before.ok_or_else(|| {
        problem(
            "implant_set_not_found",
            "edit.set_id",
            "Choose a saved ID from browse_saved_implant_sets.",
        )
    })?;
    if taken {
        return Err(problem(
            "implant_set_name_in_use",
            "edit.name",
            "Choose a name unused by any saved implant set.",
        ));
    }
    for implant in &before.implants {
        if implant.id <= 0
            || implant.shared
            || !implant
                .type_id
                .is_some_and(|id| TypeId::try_from(id).is_ok_and(|id| id != 0))
            || !matches!(implant.active, Some(0 | 1))
        {
            return Err(invalid_rows());
        }
    }

    if matches!(edit, ImplantSetEdit::Delete { .. }) {
        let removed_implants = before.implants.iter().map(|implant| implant.id).collect();
        return Ok(EditPlan {
            before,
            after: None,
            library_revision,
            added_implant: None,
            removed_implants,
        });
    }
    let mut after = before.clone();
    if let Some(name) = name {
        after.name = name.to_owned();
    }
    let mut added_implant = None;
    let mut removed_implants = Vec::new();
    match allocation {
        Some(EditAllocation::Copy(allocation)) => {
            if allocation.dangling_link {
                return Err(problem(
                    UNSUPPORTED,
                    "edit.set_id",
                    "A dangling saved link already refers to an ID Pyfa would allocate for the copy.",
                ));
            }
            checked_slots(
                &before,
                catalog,
                "Copying requires catalog implants in distinct slots 1 through 10.",
            )?;
            after.id = allocation.set_id;
            for (implant, id) in after.implants.iter_mut().zip(allocation.implant_ids) {
                implant.id = id;
            }
        }
        Some(EditAllocation::Add(allocation)) => {
            let ImplantSetEdit::AddImplant { type_id, .. } = *edit else {
                unreachable!("only an implant addition allocates one implant ID")
            };
            let slot = catalog_slot(catalog, type_id).ok_or_else(|| {
                problem(
                    UNSUPPORTED,
                    "edit.type_id",
                    "Choose a catalog implant for slots 1 through 10.",
                )
            })?;
            if allocation.dangling_link {
                return Err(problem(
                    UNSUPPORTED,
                    "edit.type_id",
                    "A dangling saved link already refers to the next physical implant ID.",
                ));
            }
            let slots = checked_slots(
                &before,
                catalog,
                "Adding requires catalog implants in distinct slots 1 through 10.",
            )?;
            if let Some(position) = slots[slot] {
                removed_implants.push(after.implants.remove(position).id);
            }
            after.implants.push(StoredImplant {
                id: allocation.implant_id,
                type_id: Some(i64::from(type_id)),
                active: Some(1),
                created: None,
                modified: None,
                shared: false,
            });
            added_implant = Some(allocation.implant_id);
        }
        None => {}
    }
    if let Some(implant_id) = selected_implant {
        let position = after
            .implants
            .iter()
            .position(|row| row.id == implant_id)
            .ok_or_else(|| {
                problem(
                    "implant_not_found",
                    "edit.implant_id",
                    "Choose a physical implant ID from this set's inspection.",
                )
            })?;
        if let ImplantSetEdit::SetActive { active, .. } = *edit {
            after.implants[position].active = Some(i64::from(active));
        } else {
            removed_implants.push(after.implants.remove(position).id);
        }
    }
    Ok(EditPlan {
        before,
        after: Some(after),
        library_revision,
        added_implant,
        removed_implants,
    })
}

fn catalog_slot(catalog: &BrowseIndex, type_id: TypeId) -> Option<usize> {
    catalog
        .implant_slot(type_id)
        .filter(|slot| (1..=MAX_SET_IMPLANTS).contains(slot))
        .map(|slot| slot as usize - 1)
}

fn checked_slots(
    set: &StoredSet,
    catalog: &BrowseIndex,
    detail: &str,
) -> Result<[Option<usize>; MAX_SET_IMPLANTS as usize], Issue> {
    let mut slots = [None; MAX_SET_IMPLANTS as usize];
    for (position, implant) in set.implants.iter().enumerate() {
        let type_id = implant.type_id.expect("valid stored type ID") as TypeId;
        let slot = catalog_slot(catalog, type_id).map(|slot| &mut slots[slot]);
        if slot.is_none_or(|occupant| occupant.replace(position).is_some()) {
            return Err(problem(UNSUPPORTED, "edit.set_id", detail));
        }
    }
    Ok(slots)
}

fn edit_name(name: &str) -> Result<&str, Issue> {
    let trimmed = name.trim_matches(is_pyfa_whitespace);
    if name.len() > NAME_BYTES || trimmed.is_empty() || trimmed.contains(['\0', '\r', '\n']) {
        return Err(problem(
            "invalid_implant_set_name",
            "edit.name",
            "Use a nonblank, single-line name of up to 4096 UTF-8 bytes without NUL.",
        ));
    }
    Ok(trimmed)
}

fn read_set(db: &Connection, id: i64) -> Result<Option<StoredSet>, Issue> {
    let header = db
        .query_row(
            "SELECT CASE WHEN octet_length(name)<=?2 THEN name END,
                CASE WHEN octet_length(created)<=?2 THEN created END,
                CASE WHEN octet_length(modified)<=?2 THEN modified END,
                COALESCE(octet_length(created)>?2,0) OR COALESCE(octet_length(modified)>?2,0)
         FROM implantSets WHERE ID=?1",
            params![id, MAX_STORED_CELL_BYTES],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get::<_, bool>(3)?,
                ))
            },
        )
        .optional()
        .map_err(storage_error)?;
    let Some((name, created, modified, oversized)) = header else {
        return Ok(None);
    };
    let row_too_large = || {
        problem(
            "resource_limit",
            "edit.set_id",
            "The selected set contains an oversized value or more than ten physical implant links.",
        )
    };
    let name = name
        .filter(|name| name.len() <= NAME_BYTES && !oversized)
        .ok_or_else(row_too_large)?;
    let mut statement = db
        .prepare_cached(
            "SELECT links.implantID,
                CASE WHEN typeof(i.itemID)='integer' THEN i.itemID END,
                CASE WHEN typeof(i.active)='integer' THEN i.active END,
                CASE WHEN octet_length(i.created)<=?3 THEN i.created END,
                CASE WHEN octet_length(i.modified)<=?3 THEN i.modified END,
                EXISTS(SELECT 1 FROM fitImplants WHERE implantID=links.implantID) OR
                EXISTS(SELECT 1 FROM charImplants WHERE implantID=links.implantID),
                COALESCE(octet_length(i.created)>?3,0) OR COALESCE(octet_length(i.modified)>?3,0)
         FROM implantSetMap links LEFT JOIN implants i ON i.ID=links.implantID
         WHERE links.setID=?1 ORDER BY links.implantID LIMIT ?2",
        )
        .map_err(storage_error)?;
    let mut rows = statement
        .query(params![id, MAX_SET_IMPLANTS + 1, MAX_STORED_CELL_BYTES])
        .map_err(storage_error)?;
    let mut implants = Vec::new();
    while let Some(row) = rows.next().map_err(storage_error)? {
        if implants.len() == MAX_SET_IMPLANTS as usize
            || row.get::<_, bool>(6).map_err(storage_error)?
        {
            return Err(row_too_large());
        }
        implants.push(StoredImplant {
            id: row.get(0).map_err(storage_error)?,
            type_id: row.get(1).map_err(storage_error)?,
            active: row.get(2).map_err(storage_error)?,
            created: row.get(3).map_err(storage_error)?,
            modified: row.get(4).map_err(storage_error)?,
            shared: row.get(5).map_err(storage_error)?,
        });
    }
    Ok(Some(StoredSet {
        id,
        name,
        created,
        modified,
        implants,
    }))
}

fn allocate_copy(db: &Connection, count: usize) -> Result<CopyAllocation, Issue> {
    let greatest_set: i64 = db
        .query_row("SELECT COALESCE(MAX(ID),0) FROM implantSets", [], |row| {
            row.get(0)
        })
        .map_err(storage_error)?;
    let exhausted = || {
        problem(
            "resource_limit",
            "edit.set_id",
            "Pyfa's next set or implant ID is outside the supported positive range.",
        )
    };
    let next_id = |greatest: i64, offset| {
        greatest
            .checked_add(offset)
            .filter(|&id| id > 0)
            .ok_or_else(exhausted)
    };
    let set_id = next_id(greatest_set, 1)?;
    let mut dangling_link = set_referenced(db, set_id)?;
    let mut implant_ids = Vec::new();
    if count > 0 {
        let greatest_implant = greatest_implant_id(db)?;
        for offset in 1..=count as i64 {
            let id = next_id(greatest_implant, offset)?;
            dangling_link |= implant_referenced(db, id)?;
            implant_ids.push(id);
        }
    }
    Ok(CopyAllocation {
        set_id,
        implant_ids,
        dangling_link,
    })
}

fn allocate_add(db: &Connection) -> Result<AddAllocation, Issue> {
    let implant_id = greatest_implant_id(db)?
        .checked_add(1)
        .filter(|&id| id > 0)
        .ok_or_else(|| {
            problem(
                "resource_limit",
                "edit.type_id",
                "Pyfa's next implant ID is outside the supported positive range.",
            )
        })?;
    Ok(AddAllocation {
        implant_id,
        dangling_link: implant_referenced(db, implant_id)?,
    })
}

fn greatest_implant_id(db: &Connection) -> Result<i64, Issue> {
    db.query_row("SELECT COALESCE(MAX(ID),0) FROM implants", [], |row| {
        row.get(0)
    })
    .map_err(storage_error)
}

fn set_referenced(db: &Connection, id: i64) -> Result<bool, Issue> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM implantSetMap WHERE setID=?1)",
        [id],
        |row| row.get(0),
    )
    .map_err(storage_error)
}

fn implant_referenced(db: &Connection, id: i64) -> Result<bool, Issue> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM implantSetMap WHERE implantID=?1) OR
                EXISTS(SELECT 1 FROM fitImplants WHERE implantID=?1) OR
                EXISTS(SELECT 1 FROM charImplants WHERE implantID=?1)",
        [id],
        |row| row.get(0),
    )
    .map_err(storage_error)
}

impl EditPlan {
    fn unchanged(&self) -> bool {
        self.after.as_ref() == Some(&self.before)
    }

    fn preview(&self) -> EditedSavedImplantSet {
        let outcome = if self.unchanged() {
            ImplantSetEditOutcome::Unchanged
        } else {
            ImplantSetEditOutcome::Preview
        };
        self.result(outcome, None)
    }

    fn result(
        &self,
        outcome: ImplantSetEditOutcome,
        receipt: Option<ImplantImportReceipt>,
    ) -> EditedSavedImplantSet {
        let preview = outcome == ImplantSetEditOutcome::Preview;
        let after = match &self.after {
            Some(after) => after.snapshot(
                preview && self.before.id != after.id,
                if preview { self.added_implant } else { None },
            ),
            None => ImplantSetEditSnapshot {
                set_id: Some(self.before.id),
                name: self.before.name.clone(),
                implants: Vec::new(),
                deleted: Some(true),
            },
        };
        EditedSavedImplantSet {
            outcome,
            library_revision: self.library_revision.clone(),
            before: self.before.snapshot(false, None),
            after,
            receipt,
            historical: None,
        }
    }
}

impl StoredSet {
    fn snapshot(&self, hide_ids: bool, unassigned: Option<i64>) -> ImplantSetEditSnapshot {
        ImplantSetEditSnapshot {
            set_id: (!hide_ids).then_some(self.id),
            name: self.name.clone(),
            implants: self
                .implants
                .iter()
                .map(|implant| ImplantSetEditRow {
                    implant_id: (!hide_ids && unassigned != Some(implant.id)).then_some(implant.id),
                    type_id: implant.type_id.expect("validated implant type") as TypeId,
                    active: implant.active == Some(1),
                })
                .collect(),
            deleted: None,
        }
    }
}

fn apply_edit(db: &Connection, edit: &ImplantSetEdit, plan: &mut EditPlan) -> Result<u64, Issue> {
    let mut rows = match (edit, &mut plan.after) {
        (ImplantSetEdit::Copy { .. }, Some(after)) => {
            // Pyfa flushes the cloned implants before their new set and links.
            let implant_created = pyfa_modified_now(db)?;
            for implant in &mut after.implants {
                insert_implant(db, implant, implant_created.clone())?;
            }
            after.created = Some(pyfa_modified_now(db)?);
            after.modified = None;
            let default_name = format!("{} copy", plan.before.name);
            if db
                .execute(
                    "INSERT OR ABORT INTO implantSets (name, created) VALUES (?1, ?2)",
                    params![default_name, after.created],
                )
                .map_err(storage_error)?
                != 1
                || db.last_insert_rowid() != after.id
            {
                return Err(unexpected_rows());
            }
            for implant in &after.implants {
                link_implant(db, after.id, implant.id)?;
            }
            let mut rows = 1 + 2 * after.implants.len() as u64;
            // Pyfa finishes creating the physical copy before renaming the set.
            if after.name != default_name {
                rename_set(db, after)?;
                rows += 1;
            }
            rows
        }
        (ImplantSetEdit::Rename { .. }, Some(after)) => {
            rename_set(db, after)?;
            1
        }
        (ImplantSetEdit::AddImplant { .. }, Some(after)) => {
            let implant = after.implants.last_mut().expect("planned the new implant");
            // Pyfa inserts the new row before deleting the displaced orphan.
            insert_implant(db, implant, pyfa_modified_now(db)?)?;
            link_implant(db, after.id, implant.id)?;
            2
        }
        (ImplantSetEdit::SetActive { implant_id, .. }, Some(after)) => {
            let implant = after
                .implants
                .iter_mut()
                .find(|row| row.id == *implant_id)
                .ok_or_else(unexpected_rows)?;
            implant.modified = Some(pyfa_modified_now(db)?);
            if db
                .execute(
                    "UPDATE OR ABORT implants SET active=?1, modified=?2 WHERE ID=?3",
                    params![implant.active, implant.modified, implant.id],
                )
                .map_err(storage_error)?
                != 1
            {
                return Err(unexpected_rows());
            }
            1
        }
        (ImplantSetEdit::RemoveImplant { .. }, Some(_)) | (ImplantSetEdit::Delete { .. }, None) => {
            0
        }
        _ => unreachable!("only deletion plans an absent set"),
    };
    for implant_id in &plan.removed_implants {
        if db
            .execute(
                "DELETE FROM implantSetMap WHERE setID=?1 AND implantID=?2",
                params![plan.before.id, implant_id],
            )
            .map_err(storage_error)?
            != 1
            || db
                .execute("DELETE FROM implants WHERE ID=?1", [implant_id])
                .map_err(storage_error)?
                != 1
        {
            return Err(unexpected_rows());
        }
        rows += 2;
    }
    if plan.after.is_none() {
        if db
            .execute("DELETE FROM implantSets WHERE ID=?1", [plan.before.id])
            .map_err(storage_error)?
            != 1
        {
            return Err(unexpected_rows());
        }
        rows += 1;
    }
    Ok(rows)
}

fn insert_implant(
    db: &Connection,
    implant: &mut StoredImplant,
    created: String,
) -> Result<(), Issue> {
    implant.created = Some(created);
    implant.modified = None;
    if db
        .execute(
            "INSERT OR ABORT INTO implants (itemID, active, created) VALUES (?1, ?2, ?3)",
            params![implant.type_id, implant.active, implant.created],
        )
        .map_err(storage_error)?
        != 1
        || db.last_insert_rowid() != implant.id
    {
        return Err(unexpected_rows());
    }
    Ok(())
}

fn link_implant(db: &Connection, set_id: i64, implant_id: i64) -> Result<(), Issue> {
    if db
        .execute(
            "INSERT OR ABORT INTO implantSetMap (setID, implantID) VALUES (?1, ?2)",
            params![set_id, implant_id],
        )
        .map_err(storage_error)?
        != 1
    {
        return Err(unexpected_rows());
    }
    Ok(())
}

fn rename_set(db: &Connection, set: &mut StoredSet) -> Result<(), Issue> {
    set.modified = Some(pyfa_modified_now(db)?);
    if db
        .execute(
            "UPDATE OR ABORT implantSets SET name=?1, modified=?2 WHERE ID=?3",
            params![set.name, set.modified, set.id],
        )
        .map_err(storage_error)?
        != 1
    {
        return Err(unexpected_rows());
    }
    Ok(())
}

fn verify_edit(db: &Connection, plan: &EditPlan) -> Result<(), Issue> {
    let after_id = plan.after.as_ref().map_or(plan.before.id, |after| after.id);
    if read_set(db, after_id)?.as_ref() != plan.after.as_ref()
        || (plan.before.id != after_id
            && read_set(db, plan.before.id)?.as_ref() != Some(&plan.before))
    {
        return Err(unexpected_rows());
    }
    if plan.after.is_none() && set_referenced(db, after_id)? {
        return Err(unexpected_rows());
    }
    for &id in &plan.removed_implants {
        let exists: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM implants WHERE ID=?1)",
                [id],
                |row| row.get(0),
            )
            .map_err(storage_error)?;
        if exists || implant_referenced(db, id)? {
            return Err(unexpected_rows());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refine_data::HIGH_GRADE_CRYSTALS;

    fn saved_set_db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        for schema in [
            IMPLANT_SETS_SCHEMA,
            IMPLANTS_SCHEMA,
            IMPLANT_SET_MAP_SCHEMA,
            CHAR_IMPLANTS_SCHEMA,
            FIT_IMPLANTS_SCHEMA,
            RECEIPT_SCHEMA,
        ] {
            db.execute_batch(schema).unwrap();
        }
        db.execute_batch(
            "PRAGMA foreign_keys=OFF;
             INSERT INTO implantSets (ID,name) VALUES (1,'Crystals'),(2,'Crystals');
             INSERT INTO implantSetMap VALUES (1,3),(2,4);",
        )
        .unwrap();
        db.execute(
            "INSERT INTO implants (ID,itemID,active,created) VALUES
             (3,?1,1,'2000-01-01 00:00:00.000000'),(4,?1,0,'2000-01-01 00:00:01.000000')",
            [HIGH_GRADE_CRYSTALS[0]],
        )
        .unwrap();
        db
    }

    fn catalog() -> BrowseIndex {
        let eve_db =
            std::env::var_os("RUFA_EVE_DB").expect("Set RUFA_EVE_DB to the pinned Pyfa eve.db");
        let eve_db =
            Connection::open_with_flags(eve_db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        crate::preview::catalog_browse::CatalogIndexes::load(&eve_db)
            .unwrap()
            .1
            .browse
    }

    #[test]
    fn enabling_a_saved_implant_preserves_its_row_and_rejects_stale_or_foreign_ids() {
        let db = saved_set_db();
        let catalog = catalog();
        let token = CancellationToken::new();
        let enable = ImplantSetEdit::SetActive {
            set_id: 2,
            implant_id: 4,
            active: true,
        };
        let original = read_set(&db, 2).unwrap().unwrap();
        let peer = read_set(&db, 1).unwrap();
        let mut plan = plan_edit(&db, "generation", &enable, None, &catalog, &token).unwrap();
        let preview = plan.preview();
        assert_eq!(preview.outcome, ImplantSetEditOutcome::Preview);
        assert_eq!(preview.after.implants[0].implant_id, Some(4));
        assert!(preview.after.implants[0].active);
        assert_eq!(read_set(&db, 2).unwrap().as_ref(), Some(&original));
        assert_eq!(apply_edit(&db, &enable, &mut plan).unwrap(), 1);
        verify_edit(&db, &plan).unwrap();
        let mut expected = original;
        let saved = read_set(&db, 2).unwrap().unwrap();
        assert!(saved.implants[0].modified.is_some());
        expected.implants[0]
            .modified
            .clone_from(&saved.implants[0].modified);
        expected.implants[0].active = Some(1);
        assert_eq!(saved, expected);
        assert_eq!(read_set(&db, 1).unwrap(), peer);

        let repeat =
            preview_implant_set_edit(&db, "generation", &enable, &catalog, &token).unwrap();
        assert_eq!(repeat.outcome, ImplantSetEditOutcome::Unchanged);
        assert_eq!(repeat.before, repeat.after);
        let stale = plan_edit(
            &db,
            "generation",
            &enable,
            Some(&preview.library_revision),
            &catalog,
            &token,
        );
        assert_eq!(stale.err().unwrap().code, "library_conflict");
        let foreign = ImplantSetEdit::SetActive {
            set_id: 2,
            implant_id: 3,
            active: false,
        };
        let error =
            preview_implant_set_edit(&db, "generation", &foreign, &catalog, &token).unwrap_err();
        assert_eq!(error.code, "implant_not_found");
    }

    #[test]
    fn exact_set_copy_keeps_disabled_rows_and_stale_remove_rejects_reused_implant() {
        let db = saved_set_db();
        let catalog = catalog();
        let token = CancellationToken::new();
        check_edit_schema(&db, &token).unwrap();
        let copy = ImplantSetEdit::Copy {
            set_id: 2,
            name: " Crystals branch ".to_owned(),
        };
        let mut plan = plan_edit(&db, "generation", &copy, None, &catalog, &token).unwrap();
        let preview = plan.result(ImplantSetEditOutcome::Preview, None);
        assert_eq!(preview.before.set_id, Some(2));
        assert_eq!(preview.after.set_id, None);
        assert_eq!(preview.after.implants[0].implant_id, None);
        assert!(!preview.after.implants[0].active);

        assert_eq!(apply_edit(&db, &copy, &mut plan).unwrap(), 4);
        verify_edit(&db, &plan).unwrap();
        let after = plan.after.as_ref().unwrap();
        assert_eq!(after.name, "Crystals branch");
        assert_eq!(after.id, 3);
        let copy_row = &after.implants[0];
        assert_eq!(copy_row.id, 5);
        assert_eq!(copy_row.active, Some(0));
        assert!(copy_row.created <= after.created);
        assert!(after.created <= after.modified);

        let removal = ImplantSetEdit::RemoveImplant {
            set_id: 3,
            implant_id: 5,
        };
        let mut plan = plan_edit(&db, "generation", &removal, None, &catalog, &token).unwrap();
        assert_eq!(apply_edit(&db, &removal, &mut plan).unwrap(), 2);
        verify_edit(&db, &plan).unwrap();
        db.execute(
            "INSERT INTO implants (ID,itemID,active,created) VALUES (5,?1,0,'2000-01-01 00:00:02.000000')",
            [HIGH_GRADE_CRYSTALS[0]],
        ).unwrap();
        db.execute("INSERT INTO implantSetMap VALUES (3,5)", [])
            .unwrap();
        assert_eq!(
            verify_edit(&db, &plan).unwrap_err().code,
            "unexpected_implant_set_changes"
        );
        let stale = plan_edit(
            &db,
            "generation",
            &removal,
            Some(&plan.library_revision),
            &catalog,
            &token,
        );
        assert_eq!(stale.err().unwrap().code, "library_conflict");
        assert_eq!(
            read_set(&db, 2).unwrap().unwrap().implants[0].active,
            Some(0)
        );
        assert_eq!(
            read_set(&db, 1).unwrap().unwrap().implants[0].active,
            Some(1)
        );
    }

    #[test]
    fn replacement_binds_allocator_and_raw_ownership_before_displacing_highest_id() {
        let db = saved_set_db();
        let catalog = catalog();
        let token = CancellationToken::new();
        let edit = ImplantSetEdit::AddImplant {
            set_id: 2,
            type_id: HIGH_GRADE_CRYSTALS[0],
        };
        let delete = ImplantSetEdit::Delete { set_id: 2 };
        let plan = |edit: &ImplantSetEdit, revision: Option<&str>| {
            plan_edit(&db, "generation", edit, revision, &catalog, &token)
        };
        let mut add_plan = plan(&edit, None).unwrap();
        let mut delete_plan = plan(&delete, None).unwrap();
        let preview = add_plan.result(ImplantSetEditOutcome::Preview, None);
        assert_eq!(preview.before.implants[0].implant_id, Some(4));
        assert!(!preview.before.implants[0].active);
        assert_eq!(preview.after.implants[0].implant_id, None);
        assert!(preview.after.implants[0].active);

        db.execute("INSERT INTO implants (ID) VALUES (5)", [])
            .unwrap();
        assert_eq!(
            plan(&edit, Some(&add_plan.library_revision))
                .err()
                .unwrap()
                .code,
            "library_conflict"
        );
        db.execute_batch(
            "DELETE FROM implants WHERE ID=5; INSERT INTO charImplants VALUES (NULL,5);",
        )
        .unwrap();
        assert_eq!(
            plan(&edit, Some(&add_plan.library_revision))
                .err()
                .unwrap()
                .code,
            "library_conflict"
        );
        let dangling = plan(&edit, None).err().unwrap();
        assert_eq!(dangling.code, UNSUPPORTED);
        assert_eq!(dangling.field, "edit.type_id");

        db.execute_batch(
            "DELETE FROM charImplants WHERE implantID=5; INSERT INTO fitImplants VALUES (NULL,4);",
        )
        .unwrap();
        assert_eq!(
            plan(&delete, Some(&delete_plan.library_revision))
                .err()
                .unwrap()
                .code,
            "library_conflict"
        );
        assert_eq!(plan(&delete, None).err().unwrap().code, UNSUPPORTED);
        assert_eq!(plan(&edit, None).err().unwrap().code, UNSUPPORTED);
        db.execute("DELETE FROM fitImplants WHERE implantID=4", [])
            .unwrap();

        assert_eq!(apply_edit(&db, &edit, &mut add_plan).unwrap(), 4);
        verify_edit(&db, &add_plan).unwrap();
        let committed = add_plan.result(ImplantSetEditOutcome::Committed, None);
        assert_eq!(committed.after.implants[0].implant_id, Some(5));
        assert_eq!(
            plan(&delete, Some(&delete_plan.library_revision))
                .err()
                .unwrap()
                .code,
            "library_conflict"
        );
        delete_plan = plan(&delete, None).unwrap();
        assert_eq!(apply_edit(&db, &delete, &mut delete_plan).unwrap(), 3);
        verify_edit(&db, &delete_plan).unwrap();
        let deleted = delete_plan.result(ImplantSetEditOutcome::Committed, None);
        assert_eq!(deleted.after.set_id, Some(2));
        assert_eq!(deleted.after.deleted, Some(true));
        assert!(deleted.after.implants.is_empty());
        assert_eq!(read_set(&db, 1).unwrap().unwrap().implants[0].id, 3);
    }
}
