use super::{
    BackupGuard, Connection, CoordinatedOfflineProfile, Issue, ManagedBackup, OfflineSaveCommand,
    OfflineSaveReceipt, PersistedFit, SaveSources, check_cancel, content_hash, metadata, params,
    problem, saved_fit, saved_revisions, storage_error,
};
use crate::{
    preview::{profile_settings::ProfileSettings, vexor::check_archived_shape},
    refine_data::VEXOR,
};
use tokio_util::sync::CancellationToken;

const MODULE_ROWS: usize = 16;

fn read_versioned(db: &Connection, id: i64) -> Result<PersistedFit, Issue> {
    let loaded =
        super::super::read_versioned_fit(db, id, super::super::FitRead::CombatProfiles, false)?;
    if loaded.fit.ship_type_id != VEXOR {
        return Err(problem(
            "source_conflict",
            "source_fit_id",
            "The committed source is no longer a Vexor.",
        ));
    }
    Ok(loaded)
}

pub(super) fn read(db: &Connection, id: i64) -> Result<PersistedFit, Issue> {
    let loaded = read_versioned(db, id)?;
    check_persisted(db, id, &loaded)?;
    Ok(loaded)
}

fn check_persisted(db: &Connection, id: i64, loaded: &PersistedFit) -> Result<(), Issue> {
    metadata::check_independent_local_fit(db, id)?;
    check_archived_shape(&loaded.fit)?;
    let complete: bool = db
        .query_row(
            "SELECT count(*)=?2 AND coalesce(sum(CASE
                WHEN position IN (0,5,9) THEN itemID IS NOT NULL
                ELSE itemID IS NULL AND dummySlot IS CASE
                    WHEN position < 5 THEN 1 WHEN position < 9 THEN 2
                    WHEN position < 13 THEN 3 ELSE 4 END END),0)=?2
             FROM modules WHERE fitID=?1",
            params![id, MODULE_ROWS as i64],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    if !complete {
        return Err(problem(
            "unsupported_save",
            "fit.modules",
            "Use the archived Vexor's 16 physical rows in low, medium, high and rig rack order.",
        ));
    }
    if loaded.notes.is_err() {
        return Err(problem(
            "unsupported_save",
            "fit.notes",
            "The committed notes cannot be copied within the supported saved-note scope.",
        ));
    }
    Ok(())
}

impl CoordinatedOfflineProfile {
    pub(super) fn stage_vexor_copy(
        &self,
        SaveSources { tx, backup_source }: SaveSources<'_>,
        command: &OfflineSaveCommand,
        source_id: i64,
        key: &str,
        request_hash: String,
        cancellation: &CancellationToken,
    ) -> Result<(OfflineSaveReceipt, ManagedBackup), Issue> {
        let settings = ProfileSettings::read(self.storage.directory())?;
        let mut loaded = read_versioned(tx, source_id)?;
        let (fit_revision, pilot_revision) =
            saved_revisions(command.source_fit_id, &loaded, &settings)?;
        if pilot_revision != command.expected_pilot_revision {
            return Err(problem(
                "pilot_conflict",
                "expected_pilot_revision",
                "The persisted pilot revision changed.",
            ));
        }
        if fit_revision != command.expected_source_revision {
            return Err(problem(
                "source_conflict",
                "expected_source_revision",
                "The persisted fit or settings revision changed.",
            ));
        }
        check_persisted(tx, source_id, &loaded)?;
        let source_active = loaded.fit.drones[0].active_quantity;
        let candidate_active = command.candidate.drones[0].active_quantity;
        loaded.fit.drones[0].active_quantity = candidate_active;
        let candidate_hash = content_hash(&command.candidate, "candidate")?;
        if source_active == candidate_active
            || content_hash(&loaded.fit, "candidate")? != candidate_hash
        {
            return Err(problem(
                "unsupported_save",
                "candidate.drones",
                "Derive a committed Vexor candidate that stows or deploys all five Hobgoblin I.",
            ));
        }
        saved_fit::reject_standalone_triggers(tx, "unsupported_save")?;
        let trigger: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='trigger'
             AND tbl_name COLLATE NOCASE IN ('cargo','drones'))",
                [],
                |row| row.get(0),
            )
            .map_err(storage_error)?;
        if trigger {
            return Err(problem(
                "unsupported_save",
                "profile.schema",
                "A trigger on cargo or drones can change other profile data.",
            ));
        }
        let (backup_id, backup_attestation, backup) = self.prepare_backup(
            backup_source,
            BackupGuard::Vexor {
                source: source_id,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            },
            &settings,
            cancellation,
        )?;
        check_cancel(cancellation)?;

        let before = tx.total_changes();
        let saved = saved_fit::insert_copy(tx, source_id, &command.name, MODULE_ROWS, None)?;
        let created = super::pyfa_modified_now(tx)?;
        let cargo = tx
            .execute(
                "INSERT OR ABORT INTO cargo (fitID,itemID,amount,created,modified)
             SELECT ?1,itemID,amount,?2,NULL FROM cargo WHERE fitID=?3 ORDER BY ID",
                params![saved, created, source_id],
            )
            .map_err(storage_error)?;
        let drones = tx.execute(
            "INSERT OR ABORT INTO drones (fitID,itemID,amount,amountActive,projected,created,modified)
             SELECT ?1,itemID,amount,?2,projected,?3,?3 FROM drones WHERE fitID=?4",
            params![saved, candidate_active, created, source_id],
        ).map_err(storage_error)?;
        if (cargo, drones) != (1, 1) {
            return Err(problem(
                "save_failed",
                "candidate",
                "The copy did not receive its carried ammunition and drone stack.",
            ));
        }
        let written = read(tx, saved)?;
        let saved_fit_id = u64::try_from(saved).map_err(storage_error)?;
        let (saved_revision, written_pilot_revision) =
            saved_revisions(saved_fit_id, &written, &settings)?;
        if written.title != command.name
            || written_pilot_revision != pilot_revision
            || written.notes.as_ref().ok() != loaded.notes.as_ref().ok()
            || content_hash(&written.fit, "candidate")? != candidate_hash
        {
            return Err(problem(
                "save_failed",
                "candidate",
                "The copied Vexor differs from the candidate.",
            ));
        }
        let receipt = OfflineSaveReceipt {
            operation_id: command.operation_id.clone(),
            profile_generation: self.generation.clone(),
            request_hash,
            saved_fit_id,
            saved_revision,
            backup_id,
            backup_attestation,
            open_after_save: command.open_after_save,
            replacement: None,
            renamed: None,
            notes_edited: false,
            copied_from: Some(command.source_fit_id),
            deleted: None,
            undo_revisions: None,
            history_step: None,
            recovered_from: None,
            new_fit: None,
        };
        self.stage_fit_receipt(tx, key, &receipt, &settings, cancellation)?;
        if tx.total_changes().checked_sub(before) != Some((MODULE_ROWS + 4) as u64) {
            return Err(problem(
                "unexpected_fit_changes",
                "candidate",
                "The copy changed rows outside the new fit, its equipment and receipt.",
            ));
        }
        Ok((receipt, backup))
    }
}
