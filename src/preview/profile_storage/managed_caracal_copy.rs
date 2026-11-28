use super::{
    BackupGuard, Connection, CoordinatedOfflineProfile, Fit, Issue, ManagedBackup,
    OfflineSaveCommand, OfflineSaveReceipt, PersistedFit, check_cancel, content_hash, metadata,
    params, problem, saved_fit, saved_revisions, storage_error,
};
use crate::{
    ModuleState, Slot, TypeId,
    preview::{profile_settings::ProfileSettings, profiles::CARACAL_HIGH_ORDER},
    refine_data::CARACAL,
    refine_fitted_ammunition,
};
use tokio_util::sync::CancellationToken;

const MODULE_ROWS: usize = 17;

pub(super) fn read(db: &Connection, id: i64) -> Result<PersistedFit, Issue> {
    let loaded =
        super::super::read_versioned_fit(db, id, super::super::FitRead::CaracalCopy, false)?;
    if loaded.fit.ship_type_id != CARACAL {
        return Err(problem(
            "source_conflict",
            "source_fit_id",
            "The committed source is no longer a Caracal.",
        ));
    }
    metadata::check_independent_local_fit(db, id)?;
    let complete: bool = db
        .query_row(
            "SELECT count(*)=?2 AND count(DISTINCT position)=?2
                    AND min(position)=0 AND max(position)=?2-1 FROM modules WHERE fitID=?1",
            params![id, MODULE_ROWS as i64],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    if !complete {
        return Err(problem(
            "unsupported_save",
            "fit.modules",
            "The committed Caracal must have all 17 positioned module and empty-slot rows.",
        ));
    }
    Ok(loaded)
}

/// Only a create-copy receipt for this hull uses the Caracal snapshot decoder.
pub(super) fn is_receipt(
    db: &Connection,
    receipt: &OfflineSaveReceipt,
    id: i64,
) -> Result<bool, Issue> {
    let Some(source_id) = receipt.copied_from else {
        return Ok(false);
    };
    if receipt
        .backup_attestation
        .as_ref()
        .is_none_or(|attestation| attestation.source_fit_id != source_id)
    {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM fits WHERE ID IN (?1,?2) AND shipID=?3)",
        params![
            id,
            i64::try_from(source_id).map_err(storage_error)?,
            CARACAL
        ],
        |row| row.get(0),
    )
    .map_err(storage_error)
}

struct SlotEdit {
    position: u8,
    charge: Option<TypeId>,
    state: i64,
}

fn charge_and_states(
    loaded: &PersistedFit,
    candidate: &Fit,
    order: &[u8; 5],
) -> Result<Vec<SlotEdit>, Issue> {
    let invalid = || {
        problem(
            "unsupported_save",
            "candidate",
            "Keep the committed Caracal's launchers and cargo. Change high-slot order, launcher charges or ordinary states.",
        )
    };
    let mut expected = loaded.fit.clone();
    let mut edits = Vec::new();
    if expected.modules.len() != candidate.modules.len() {
        return Err(invalid());
    }
    for module in &mut expected.modules {
        let old = module.slot_index.ok_or_else(invalid)?;
        let destination = order
            .iter()
            .position(|&source| u32::from(source) == old)
            .ok_or_else(invalid)?;
        module.slot_index = Some(destination as u32);
    }
    expected.modules.sort_by_key(|module| module.slot_index);
    for (source, proposed) in expected.modules.iter_mut().zip(&candidate.modules) {
        if proposed.slot_index != source.slot_index || proposed.type_id != source.type_id {
            return Err(invalid());
        }
        if proposed.charge_type_id == source.charge_type_id && proposed.state == source.state {
            continue;
        }
        let index = source.slot_index.ok_or_else(invalid)?;
        let (position, _, _) = loaded.module_positions.export_order(Slot::High, index);
        let state = match proposed.state {
            Some(ModuleState::Offline) => -1,
            Some(ModuleState::Online) => 0,
            Some(ModuleState::Active) => 1,
            _ => return Err(invalid()),
        };
        edits.push(SlotEdit {
            position,
            charge: proposed.charge_type_id,
            state,
        });
        source.charge_type_id = proposed.charge_type_id;
        source.state = proposed.state;
    }
    if content_hash(&expected, "candidate")? != content_hash(candidate, "candidate")? {
        return Err(invalid());
    }
    Ok(edits)
}

fn move_rows(
    tx: &Connection,
    loaded: &PersistedFit,
    saved: i64,
    order: &[u8; 5],
    modified: &str,
) -> Result<usize, Issue> {
    if order == &CARACAL_HIGH_ORDER {
        return Ok(0);
    }
    let positions = CARACAL_HIGH_ORDER.map(|slot| {
        loaded
            .module_positions
            .export_order(Slot::High, u32::from(slot))
            .0
    });
    let origin = order.map(|slot| positions[slot as usize]);
    let changed = tx
        .execute(
            "WITH high_moves (src,dst) AS (VALUES (?1,?2),(?3,?4),(?5,?6),(?7,?8),(?9,?10))
         UPDATE OR ABORT modules
         SET position=(SELECT dst FROM high_moves WHERE src=modules.position), modified=?11
         WHERE fitID=?12 AND position IN (SELECT src FROM high_moves WHERE src<>dst)",
            params![
                origin[0],
                positions[0],
                origin[1],
                positions[1],
                origin[2],
                positions[2],
                origin[3],
                positions[3],
                origin[4],
                positions[4],
                modified,
                saved
            ],
        )
        .map_err(storage_error)?;
    if changed
        != origin
            .iter()
            .zip(positions)
            .filter(|(from, to)| **from != *to)
            .count()
    {
        return Err(problem(
            "save_failed",
            "fit.modules",
            "The copy did not retain every moved module and empty-slot row.",
        ));
    }
    Ok(changed)
}

impl CoordinatedOfflineProfile {
    pub(super) fn stage_caracal_copy(
        &self,
        tx: &Connection,
        command: &OfflineSaveCommand,
        source_id: i64,
        key: &str,
        request_hash: String,
        cancellation: &CancellationToken,
    ) -> Result<(OfflineSaveReceipt, ManagedBackup), Issue> {
        let settings = ProfileSettings::read(self.storage.directory())?;
        let loaded = read(tx, source_id)?;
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
        if loaded.notes.is_err() {
            return Err(problem(
                "unsupported_save",
                "fit.notes",
                "The committed notes cannot be copied within the supported saved-note scope.",
            ));
        }
        let order = command
            .caracal_high_order
            .as_ref()
            .expect("validated Caracal high-slot order");
        let edits = charge_and_states(&loaded, &command.candidate, order)?;
        saved_fit::reject_standalone_triggers(tx, "unsupported_save")?;
        let cargo_trigger: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='trigger' AND tbl_name='cargo' COLLATE NOCASE)",
            [], |row| row.get(0),
        ).map_err(storage_error)?;
        if cargo_trigger {
            return Err(problem(
                "unsupported_save",
                "profile.schema",
                "A trigger on cargo can change other profile data.",
            ));
        }
        let (backup_id, backup_attestation, backup) = self.prepare_backup(
            tx,
            BackupGuard::Caracal {
                source: source_id,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            },
            &settings,
            cancellation,
        )?;
        check_cancel(cancellation)?;

        let before = tx.total_changes();
        let saved = saved_fit::insert_copy(tx, source_id, &command.name, MODULE_ROWS)?;
        let created = super::pyfa_modified_now(tx)?;
        let moved = move_rows(tx, &loaded, saved, order, &created)?;
        let cargo = tx
            .execute(
                "INSERT OR ABORT INTO cargo (fitID,itemID,amount,created,modified)
             SELECT ?1,itemID,amount,?2,NULL FROM cargo WHERE fitID=?3 ORDER BY ID",
                params![saved, created, source_id],
            )
            .map_err(storage_error)?;
        if cargo != loaded.fit.cargo.len() {
            return Err(problem(
                "source_conflict",
                "fit.cargo",
                "The source cargo changed during copy.",
            ));
        }
        for edit in &edits {
            check_cancel(cancellation)?;
            let changed = tx
                .execute(
                    "UPDATE OR ABORT modules SET chargeID=?1,state=?2,modified=?3
                 WHERE fitID=?4 AND position=?5 AND itemID=?6",
                    params![
                        edit.charge,
                        edit.state,
                        created,
                        saved,
                        edit.position,
                        crate::refine_data::ROCKET_LAUNCHER_I
                    ],
                )
                .map_err(storage_error)?;
            if changed != 1 {
                return Err(problem(
                    "save_failed",
                    "fit.modules",
                    "Could not apply an edit to the copied physical slot.",
                ));
            }
        }

        let written = read(tx, saved)?;
        let saved_fit_id = u64::try_from(saved).map_err(storage_error)?;
        let (saved_revision, written_pilot_revision) =
            saved_revisions(saved_fit_id, &written, &settings)?;
        if written.title != command.name
            || written_pilot_revision != pilot_revision
            || written.notes.as_ref().ok() != loaded.notes.as_ref().ok()
            || content_hash(&written.fit, "candidate")?
                != content_hash(&command.candidate, "candidate")?
        {
            return Err(problem(
                "save_failed",
                "candidate",
                "The copied Caracal graph differs from the candidate.",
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
        };
        self.stage_fit_receipt(tx, key, &receipt, &settings, cancellation)?;
        let expected_changes = 2 + MODULE_ROWS + moved + cargo + edits.len();
        if tx.total_changes().checked_sub(before) != Some(expected_changes as u64) {
            return Err(problem(
                "unexpected_fit_changes",
                "candidate",
                "The copy changed rows outside the new fit, its modules, cargo and receipt.",
            ));
        }
        Ok((receipt, backup))
    }
}

pub(super) fn check_candidate(command: &OfflineSaveCommand) -> Result<(), Issue> {
    refine_fitted_ammunition::check_fit(&command.candidate).map_err(Issue::from)?;
    if command.caracal_high_order.is_none_or(|mut order| {
        order.sort_unstable();
        order != CARACAL_HIGH_ORDER
    }) {
        return Err(problem(
            "invalid_input",
            "candidate",
            "Use a Caracal revision that retains the committed high-slot order.",
        ));
    }
    Ok(())
}
