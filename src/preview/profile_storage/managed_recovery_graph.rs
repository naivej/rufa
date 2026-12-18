//! Bounded offline graph deletion and exact row recovery.

use super::{
    BackupAttestation, BackupGuard, Connection, CoordinatedOfflineProfile, Issue, ManagedBackup,
    PersistedFit, ProfileSettings, backup_error, check_cancel, launcher_copy, problem,
    read_fit_with_revisions, saved_fit, storage_error, unknown_outcome, vexor_copy,
};
use crate::refine_data::{CARACAL, KESTREL, VEXOR};
use rusqlite::{
    Transaction, params_from_iter,
    types::{Value, ValueRef},
};
use tokio_util::sync::CancellationToken;

pub(super) const KESTREL_MODULE_ROWS: usize = 13;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RecoveryShape {
    Kestrel,
    KestrelCargo,
    Caracal,
    Vexor,
}

#[derive(Clone, Copy)]
struct Table {
    name: &'static str,
    owner: &'static str,
    key: &'static str,
    count: usize,
}

const FIT: Table = Table {
    name: "fits",
    owner: "ID",
    key: "ID",
    count: 1,
};
const KESTREL_MODULES: Table = Table {
    name: "modules",
    owner: "fitID",
    key: "ID",
    count: KESTREL_MODULE_ROWS,
};
const VEXOR_MODULES: Table = Table {
    count: 16,
    ..KESTREL_MODULES
};
const CARGO: Table = Table {
    name: "cargo",
    owner: "fitID",
    key: "ID",
    count: 1,
};
const DRONES: Table = Table {
    name: "drones",
    owner: "fitID",
    key: "groupID",
    count: 1,
};

impl RecoveryShape {
    pub(super) fn for_saved_fit(db: &Connection, id: i64) -> Result<Self, Issue> {
        let hull: Option<i64> = db
            .query_row(
                "SELECT (SELECT shipID FROM fits WHERE ID=?1)",
                [id],
                |row| row.get(0),
            )
            .map_err(storage_error)?;
        if hull == Some(i64::from(CARACAL)) {
            Ok(Self::Caracal)
        } else if hull == Some(i64::from(VEXOR)) {
            Ok(Self::Vexor)
        } else {
            Ok(Self::kestrel(
                hull == Some(i64::from(KESTREL)) && launcher_copy::has_cargo(db, id)?,
            ))
        }
    }

    pub(super) fn kestrel(has_cargo: bool) -> Self {
        if has_cargo {
            Self::KestrelCargo
        } else {
            Self::Kestrel
        }
    }

    pub(super) fn is_kestrel(self) -> bool {
        matches!(self, Self::Kestrel | Self::KestrelCargo)
    }

    pub(super) fn read(
        self,
        db: &Connection,
        id: i64,
        unsupported: &'static str,
    ) -> Result<PersistedFit, Issue> {
        match self {
            Self::Kestrel => return read_fit_with_revisions(db, id),
            Self::KestrelCargo => launcher_copy::read(db, id, KESTREL),
            Self::Caracal => launcher_copy::read(db, id, CARACAL),
            Self::Vexor => vexor_copy::read(db, id),
        }
        .map_err(|issue| {
            if issue.code != "unsupported_save" {
                issue
            } else if self == Self::Vexor && issue.field == "fit.notes" {
                problem(
                    unsupported,
                    "fit.notes",
                    "The committed notes are outside the archived Vexor scope.",
                )
            } else {
                problem(unsupported, &issue.field, issue.detail)
            }
        })
    }

    // The versioned read has already bounded the physical cargo rows. Keep repeated and zero stacks.
    fn tables(self, loaded: &PersistedFit) -> impl DoubleEndedIterator<Item = Table> {
        let hold = (!loaded.fit.cargo.is_empty()).then_some(Table {
            count: loaded.fit.cargo.len(),
            ..CARGO
        });
        let (modules, cargo, drones) = match self {
            Self::Kestrel => (KESTREL_MODULES, None, None),
            Self::KestrelCargo => (KESTREL_MODULES, hold, None),
            Self::Caracal => (
                Table {
                    count: launcher_copy::CARACAL_MODULE_ROWS,
                    ..KESTREL_MODULES
                },
                hold,
                None,
            ),
            Self::Vexor => (VEXOR_MODULES, Some(CARGO), Some(DRONES)),
        };
        [FIT, modules].into_iter().chain(cargo).chain(drones)
    }

    pub(super) fn row_count(self, loaded: &PersistedFit) -> u64 {
        self.tables(loaded).map(|table| table.count as u64).sum()
    }

    pub(super) fn reject_triggers(self, db: &Connection, code: &'static str) -> Result<(), Issue> {
        saved_fit::reject_standalone_triggers(db, code)?;
        if matches!(self, Self::KestrelCargo | Self::Caracal) {
            return launcher_copy::reject_cargo_triggers(db, code);
        }
        if self == Self::Vexor
            && db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='trigger'
             AND tbl_name COLLATE NOCASE IN ('cargo','drones'))",
                    [],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(storage_error)?
        {
            return Err(problem(
                code,
                "profile.schema",
                "A trigger on cargo or drones can change other profile data.",
            ));
        }
        Ok(())
    }

    pub(super) fn delete(
        self,
        db: &Connection,
        id: i64,
        loaded: &PersistedFit,
    ) -> Result<(), Issue> {
        for table in self.tables(loaded).rev() {
            let removed = db
                .execute(
                    &format!("DELETE FROM {} WHERE {}=?1", table.name, table.owner),
                    [id],
                )
                .map_err(storage_error)?;
            if removed != table.count {
                return Err(problem(
                    "source_conflict",
                    "fit_id",
                    "The expected fit graph could not be removed. The deletion was rolled back.",
                ));
            }
        }
        if has_owned_rows(db, id)? {
            return Err(problem(
                "source_conflict",
                "fit_id",
                "The deleted fit still has saved rows. The deletion was rolled back.",
            ));
        }
        Ok(())
    }

    pub(super) fn load_rows(
        self,
        source: &Connection,
        current: &Connection,
        id: i64,
        loaded: &PersistedFit,
    ) -> Result<RecoveryRows, Issue> {
        let mut bytes = 0;
        let tables = self
            .tables(loaded)
            .map(|table| {
                let rows = table.read_rows(source, current, id, &mut bytes)?;
                Ok((table, rows))
            })
            .collect::<Result<_, Issue>>()?;
        Ok(RecoveryRows(tables))
    }

    pub(super) fn stage_backup(
        self,
        profile: &CoordinatedOfflineProfile,
        source: &super::BackupSource,
        guard: BackupGuard<'_>,
        settings: &ProfileSettings,
        cancellation: &CancellationToken,
    ) -> Result<(String, Option<BackupAttestation>, Option<ManagedBackup>), Issue> {
        match self {
            Self::Kestrel => {
                let (name, attestation) = profile.backup(source, guard, settings, cancellation)?;
                Ok((name, attestation, None))
            }
            Self::KestrelCargo | Self::Caracal | Self::Vexor => {
                let (name, attestation, backup) =
                    profile.prepare_backup(source, guard, settings, cancellation)?;
                Ok((name, attestation, Some(backup)))
            }
        }
    }
}

pub(super) fn has_owned_rows(db: &Connection, id: i64) -> Result<bool, Issue> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM fits WHERE ID=?1)
          OR EXISTS(SELECT 1 FROM modules WHERE fitID=?1)
          OR EXISTS(SELECT 1 FROM cargo WHERE fitID=?1)
          OR EXISTS(SELECT 1 FROM drones WHERE fitID=?1)
          OR EXISTS(SELECT 1 FROM fighters WHERE fitID=?1)
          OR EXISTS(SELECT 1 FROM boosters WHERE fitID=?1)
          OR EXISTS(SELECT 1 FROM fitImplants WHERE fitID=?1)
          OR EXISTS(SELECT 1 FROM commandLinks WHERE fitID=?1)",
        [id],
        |row| row.get(0),
    )
    .map_err(storage_error)
}

type Rows = Vec<Vec<Value>>;

pub(super) struct RecoveryRows(Vec<(Table, Rows)>);

impl RecoveryRows {
    pub(super) fn insert(&self, db: &Connection) -> Result<(), Issue> {
        for (table, rows) in &self.0 {
            let slots = (1..=rows[0].len())
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(",");
            let mut insert = db
                .prepare(&format!(
                    "INSERT OR ABORT INTO {} VALUES ({slots})",
                    table.name
                ))
                .map_err(storage_error)?;
            for row in rows {
                insert
                    .execute(params_from_iter(row))
                    .map_err(storage_error)?;
            }
        }
        Ok(())
    }
}

impl Table {
    fn read_rows(
        &self,
        source: &Connection,
        current: &Connection,
        id: i64,
        bytes: &mut usize,
    ) -> Result<Rows, Issue> {
        let schema = |db: &Connection| -> Result<String, Issue> {
            db.query_row(
                "SELECT sql FROM main.sqlite_schema WHERE type='table' AND name=?1",
                [self.name],
                |row| row.get(0),
            )
            .map_err(storage_error)
        };
        if schema(source)? != schema(current)? {
            return Err(problem(
                "unsupported_profile_schema",
                "backup",
                "The backup and current graph schemas differ.",
            ));
        }
        let mut select = source
            .prepare(&format!(
                "SELECT * FROM {} WHERE {}=?1 ORDER BY {}",
                self.name, self.owner, self.key
            ))
            .map_err(storage_error)?;
        let columns = select.column_count();
        if columns == 0 || columns > 128 {
            return Err(problem(
                "resource_limit",
                "backup",
                "The graph has too many columns.",
            ));
        }
        let key_column = select.column_index(self.key).map_err(storage_error)?;
        let mut exists = current
            .prepare(&format!(
                "SELECT EXISTS(SELECT 1 FROM {} WHERE {}=?1)",
                self.name, self.key
            ))
            .map_err(storage_error)?;
        let mut cursor = select.query([id]).map_err(storage_error)?;
        let count_error = || {
            problem(
                "unsupported_recovery",
                "backup",
                format!("Unexpected row count in {}.", self.name),
            )
        };
        let mut rows = Vec::with_capacity(self.count);
        while let Some(row) = cursor.next().map_err(storage_error)? {
            if rows.len() == self.count {
                return Err(count_error());
            }
            let key: i64 = row.get(key_column).map_err(storage_error)?;
            if exists
                .query_row([key], |row| row.get::<_, bool>(0))
                .map_err(storage_error)?
            {
                return Err(problem(
                    "target_exists",
                    "backup",
                    format!("A row ID in {} is already in use.", self.name),
                ));
            }
            let mut values = Vec::with_capacity(columns);
            for column in 0..columns {
                let length = match row.get_ref(column).map_err(storage_error)? {
                    ValueRef::Text(value) | ValueRef::Blob(value) => value.len(),
                    _ => 8,
                };
                *bytes = bytes.saturating_add(length);
                if *bytes > 4 * 1024 * 1024 {
                    return Err(problem(
                        "resource_limit",
                        "backup",
                        "The graph exceeds the recovery size limit.",
                    ));
                }
                values.push(row.get(column).map_err(storage_error)?);
            }
            rows.push(values);
        }
        if rows.len() != self.count {
            return Err(count_error());
        }
        Ok(rows)
    }
}

pub(super) fn publish_backup<'db>(
    tx: Transaction<'db>,
    backup: Option<ManagedBackup>,
    cancellation: &CancellationToken,
) -> Result<(Transaction<'db>, Option<ManagedBackup>), Issue> {
    let Some(backup) = backup else {
        return Ok((tx, None));
    };
    check_cancel(cancellation)?;
    let backup = backup.publish_for_commit().map_err(backup_error)?;
    if let Err(issue) = check_cancel(cancellation) {
        tx.rollback().map_err(unknown_outcome)?;
        backup.remove_after_rollback().map_err(backup_error)?;
        return Err(issue);
    }
    Ok((tx, Some(backup)))
}

pub(super) fn finish_backup(
    backup: Option<ManagedBackup>,
    committed: Result<(), Issue>,
) -> Result<(), Issue> {
    if let Err(issue) = committed {
        if issue.code == "profile_busy"
            && let Some(backup) = backup
        {
            backup.remove_after_rollback().map_err(backup_error)?;
        }
        return Err(issue);
    }
    Ok(())
}
