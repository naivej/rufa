use super::{
    BackupGuard, Connection, CoordinatedOfflineProfile, Issue, ManagedBackup, OfflineSaveCommand,
    OfflineSaveReceipt, PersistedFit, ScopedSaveReceipt, check_cancel, content_hash, metadata,
    params, problem, recovery_graph::KESTREL_MODULE_ROWS, saved_fit, saved_revisions,
    storage_error,
};
use crate::{
    ImplantSource,
    preview::{implant_library, profile_settings::ProfileSettings},
};
use tokio_util::sync::CancellationToken;

use super::super::{CRYSTAL_OMEGA, FitRead, check_saved_crystal_copy_shape, read_versioned_fit};

pub(in crate::preview) const OPEN_SAVED_CRYSTAL: &str =
    "Open the saved Crystal Kestrel from Pyfa's Ship Browser.";

pub(in crate::preview) fn offline_only() -> Issue {
    problem(
        "unsupported_captured_fit",
        "revision",
        "Use the registered offline profile to save the committed Crystal Kestrel candidate.",
    )
}

pub(super) fn read(db: &Connection, id: i64) -> Result<PersistedFit, Issue> {
    let loaded = read_versioned_fit(db, id, FitRead::CrystalImplants, false)?;
    check_persisted(db, id, &loaded)?;
    Ok(loaded)
}

fn check_persisted(db: &Connection, id: i64, loaded: &PersistedFit) -> Result<(), Issue> {
    metadata::check_independent_local_fit(db, id)?;
    let crystal = loaded.crystal_implants.as_ref().expect("Crystal read");
    if crystal.source == ImplantSource::Character {
        check_saved_crystal_copy_shape(
            db,
            id,
            &loaded.fit.implants,
            &crystal.character_implants,
            crystal.source,
        )?;
    }
    if loaded.notes.is_err() {
        return Err(problem(
            "unsupported_save",
            "fit.notes",
            "Use a Crystal fit with notes in the supported saved-note scope.",
        ));
    }
    let shared: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM fitImplants AS fit
              WHERE fit.fitID=?1 AND
              (EXISTS(SELECT 1 FROM charImplants WHERE implantID=fit.implantID)
               OR EXISTS(SELECT 1 FROM implantSetMap WHERE implantID=fit.implantID)))",
            [id],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    if shared {
        return Err(problem(
            "dependency_conflict",
            "fit.implants",
            "Use independent fit-local implant records.",
        ));
    }
    Ok(())
}

impl CoordinatedOfflineProfile {
    pub(super) fn stage_crystal_copy(
        &self,
        tx: &Connection,
        command: &OfflineSaveCommand,
        source_id: i64,
        desired_source: ImplantSource,
        operation: (&str, String),
        cancellation: &CancellationToken,
    ) -> Result<(OfflineSaveReceipt, ManagedBackup), Issue> {
        let settings = ProfileSettings::read(self.storage.directory())?;
        let mut loaded = read_versioned_fit(tx, source_id, FitRead::CrystalImplants, false)?;
        let (fit_revision, pilot_revision) =
            saved_revisions(command.source_fit_id, &loaded, &settings)?;
        if pilot_revision != command.expected_pilot_revision {
            return Err(problem(
                "pilot_conflict",
                "expected_pilot_revision",
                "The saved Crystal pilot or its implant list changed.",
            ));
        }
        if fit_revision != command.expected_source_revision {
            return Err(problem(
                "source_conflict",
                "expected_source_revision",
                "The saved Crystal fit or settings changed.",
            ));
        }
        check_persisted(tx, source_id, &loaded)?;
        let crystal = loaded.crystal_implants.as_ref().expect("Crystal read");
        if crystal.source != ImplantSource::Character {
            return Err(offline_only());
        }
        if desired_source == ImplantSource::Fit
            && !loaded
                .fit
                .implants
                .iter()
                .any(|row| row.type_id == CRYSTAL_OMEGA)
        {
            implant_library::add_crystal(&mut loaded.fit.implants, CRYSTAL_OMEGA);
        }
        let candidate_hash = content_hash(&command.candidate, "candidate")?;
        if content_hash(&loaded.fit, "candidate")? != candidate_hash {
            return Err(problem(
                "unsupported_save",
                "candidate.implants",
                "Use the committed Crystal capture or its High-grade Crystal Omega Add child.",
            ));
        }

        saved_fit::reject_standalone_triggers(tx, "unsupported_save")?;
        let implant_trigger: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='trigger'
                 AND tbl_name COLLATE NOCASE IN ('implants','fitImplants'))",
                [],
                |row| row.get(0),
            )
            .map_err(storage_error)?;
        if implant_trigger {
            return Err(problem(
                "unsupported_save",
                "profile.schema",
                "A trigger on implants or fitImplants can change other profile data.",
            ));
        }
        let (backup_id, backup_attestation, backup) = self.prepare_backup(
            tx,
            BackupGuard::Crystal {
                source: source_id,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            },
            &settings,
            cancellation,
        )?;
        check_cancel(cancellation)?;

        let before = tx.total_changes();
        let saved = saved_fit::insert_copy(
            tx,
            source_id,
            &command.name,
            KESTREL_MODULE_ROWS,
            Some(desired_source),
        )?;
        let created = super::pyfa_modified_now(tx)?;
        for implant in &command.candidate.implants {
            tx.execute(
                "INSERT OR ABORT INTO implants (itemID,active,created) VALUES (?1,?2,?3)",
                params![implant.type_id, implant.active, created],
            )
            .map_err(storage_error)?;
            let implant_id = tx.last_insert_rowid();
            tx.execute(
                "INSERT OR ABORT INTO fitImplants (fitID,implantID) VALUES (?1,?2)",
                params![saved, implant_id],
            )
            .map_err(storage_error)?;
        }
        let written = read(tx, saved)?;
        let written_crystal = written.crystal_implants.as_ref().expect("Crystal read");
        let saved_fit_id = u64::try_from(saved).map_err(storage_error)?;
        let (saved_revision, written_pilot_revision) =
            saved_revisions(saved_fit_id, &written, &settings)?;
        if written.title != command.name
            || written.pilot_id != loaded.pilot_id
            || written_pilot_revision != pilot_revision
            || written.notes.as_ref().ok() != loaded.notes.as_ref().ok()
            || written_crystal.source != desired_source
            || written_crystal.character_implants != crystal.character_implants
            || content_hash(&written.fit, "candidate")? != candidate_hash
        {
            return Err(problem(
                "save_failed",
                "candidate",
                "The copied fit, implant source or implant lists differ from the candidate.",
            ));
        }
        let receipt = OfflineSaveReceipt {
            operation_id: command.operation_id.clone(),
            profile_generation: self.generation.clone(),
            request_hash: operation.1,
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
        self.stage_scoped_fit_receipt(
            tx,
            operation.0,
            ScopedSaveReceipt {
                receipt: &receipt,
                crystal_implant_source: Some(desired_source),
                combat_profiles_selected: false,
                selected_pilot: None,
            },
            &settings,
            cancellation,
        )?;
        let expected_changes = KESTREL_MODULE_ROWS + 2 * command.candidate.implants.len() + 2;
        if tx.total_changes().checked_sub(before) != Some(expected_changes as u64) {
            return Err(problem(
                "unexpected_fit_changes",
                "candidate",
                "The copy changed rows outside the new Crystal fit, its equipment and receipt.",
            ));
        }
        Ok((receipt, backup))
    }
}
