//! Durable, one-entry Undo and Redo for an enrolled live charge replacement.
use super::{
    BackupGuard, CancellationToken, Connection, CoordinatedOfflineProfile, Deserialize, Issue,
    ManagedLiveProfile, ManagedWrite, OfflineSaveReceipt, ProfileSettings, ReplacedCharge,
    Serialize, TransactionBehavior, begin_error, check_cancel, check_commit, check_schema, connect,
    content_hash, lookup_receipt, problem, reject_replacement_links, replace_charge,
    replacement_charge, saved_revisions, storage_error, undo_fit_revision, unknown_outcome,
    unknown_outcome_issue, validate_effective_revision, validate_operation_id, write_connection,
};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum HistoryDirection {
    Undo,
    Redo,
}

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct HistoryStep {
    pub profile_generation: String,
    pub fit_id: u64,
    pub direction: HistoryDirection,
    /// Exact action target from inspect_live_history.
    pub target: String,
    /// Effective revision from capture_live_fit for the active Kestrel.
    pub expected_effective_revision: String,
    pub operation_id: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct HistoryStepReceipt {
    pub direction: HistoryDirection,
    pub replacement_operation_id: String,
    pub charge: ReplacedCharge,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveHistoryStepWrite {
    pub command: HistoryStep,
    pub original_replacement: String,
    pub observed_effective_revision: String,
}

impl HistoryStep {
    pub(in crate::preview) fn validate(&self) -> Result<(), Issue> {
        validate_operation_id(&self.operation_id)?;
        validate_effective_revision(&self.expected_effective_revision)?;
        if self.target.len() != 64
            || !self
                .target
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(problem(
                "invalid_history_target",
                "step.target",
                "Use an action target from inspect_live_history.",
            ));
        }
        if self.fit_id == 0 || self.fit_id > i64::MAX as u64 {
            return Err(problem(
                "invalid_input",
                "step.fit_id",
                "Use the selected saved fit ID.",
            ));
        }
        Ok(())
    }

    fn request_hash(&self) -> Result<String, Issue> {
        Ok(format!(
            "{:x}",
            content_hash(&("replacement_history_step", self), "operation_id")?
        ))
    }

    fn existing(
        &self,
        db: &Connection,
        key: &str,
        request_hash: &str,
    ) -> Result<Option<OfflineSaveReceipt>, Issue> {
        let previous = lookup_receipt(db, key)?;
        if previous.as_ref().is_some_and(|receipt| {
            receipt.request_hash != request_hash
                || receipt.operation_id != self.operation_id
                || receipt.profile_generation != self.profile_generation
                || receipt.saved_fit_id != self.fit_id
                || receipt.history_step.as_ref().map(|step| step.direction) != Some(self.direction)
        }) {
            return Err(problem(
                "operation_id_conflict",
                "step.operation_id",
                "Use a new operation ID for different history step inputs.",
            ));
        }
        Ok(previous)
    }
}

impl ManagedLiveProfile {
    fn history_storage(&self, command: &HistoryStep) -> Result<CoordinatedOfflineProfile, Issue> {
        command.validate()?;
        if self.generation()? != command.profile_generation {
            return Err(problem(
                "profile_changed",
                "step.profile_generation",
                "Use the registered profile generation.",
            ));
        }
        let profile = CoordinatedOfflineProfile::open(&self.directory, &self.backup_directory)?;
        if profile.generation() != command.profile_generation {
            return Err(problem(
                "profile_changed",
                "step.profile_generation",
                "The registered profile generation changed.",
            ));
        }
        Ok(profile)
    }

    pub fn resolve_history_step(
        &self,
        command: &HistoryStep,
    ) -> Result<Option<OfflineSaveReceipt>, Issue> {
        let profile = self.history_storage(command)?;
        let mut db = connect(profile.storage.directory())?;
        let snapshot = db.transaction().map_err(storage_error)?;
        check_schema(&snapshot)?;
        let key = format!("rufa.operation.v1/{}", command.operation_id);
        let result = command.existing(&snapshot, &key, &command.request_hash()?)?;
        profile.check_identity()?;
        Ok(result)
    }

    pub fn write_history_step(
        &self,
        write: &LiveHistoryStepWrite,
        cancellation: &CancellationToken,
    ) -> Result<ManagedWrite, Issue> {
        let command = &write.command;
        let profile = self.history_storage(command)?;
        let request_hash = command.request_hash()?;
        let key = format!("rufa.operation.v1/{}", command.operation_id);
        let directory = profile.storage.directory();
        check_cancel(cancellation)?;
        profile.check_identity()?;
        let (mut db, backup_source) = write_connection(directory)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_cancel(cancellation)?;
        if let Some(receipt) = command.existing(&tx, &key, &request_hash)? {
            return Ok(ManagedWrite {
                receipt,
                newly_committed: false,
            });
        }
        if write.observed_effective_revision != command.expected_effective_revision {
            return Err(problem(
                "effective_conflict",
                "step.expected_effective_revision",
                "Capture the active fit again before stepping its command.",
            ));
        }
        validate_operation_id(&write.original_replacement)?;
        let unsupported = || {
            problem(
                "unsupported_history_target",
                "step.target",
                "Use an eligible Rufa launcher-charge replacement.",
            )
        };
        let original = lookup_receipt(
            &tx,
            &format!("rufa.operation.v1/{}", write.original_replacement),
        )?
        .filter(|receipt| {
            receipt.operation_id == write.original_replacement
                && receipt.profile_generation == command.profile_generation
                && receipt.saved_fit_id == command.fit_id
        })
        .ok_or_else(unsupported)?;
        let replaced = original.replacement.ok_or_else(unsupported)?;
        let [before, after] = original.undo_revisions.ok_or_else(unsupported)?;
        if !matches!(
            (replaced.before_type_id, replaced.after_type_id),
            (210, 211) | (211, 210)
        ) {
            return Err(unsupported());
        }
        let (old_charge, new_charge, expected, result) = match command.direction {
            HistoryDirection::Undo => (
                replaced.after_type_id,
                replaced.before_type_id,
                after,
                before,
            ),
            HistoryDirection::Redo => (
                replaced.before_type_id,
                replaced.after_type_id,
                before,
                after,
            ),
        };
        let fit_id = command.fit_id as i64;
        reject_replacement_links(&tx, fit_id)?;
        let settings = ProfileSettings::read(directory)?;
        let loaded =
            super::super::read_versioned_fit(&tx, fit_id, super::super::FitRead::Fit, true)?;
        if undo_fit_revision(command.fit_id, &loaded, &settings)?.as_ref() != Some(&expected) {
            return Err(problem(
                "source_conflict",
                "step.fit_id",
                "The saved fit or dependencies changed after the replacement was recorded.",
            ));
        }
        let charge = replacement_charge(&tx, fit_id, old_charge, new_charge)?;
        if charge.position != replaced.position {
            return Err(unsupported());
        }
        let (fit_revision, pilot_revision) = saved_revisions(command.fit_id, &loaded, &settings)?;
        let (backup_id, backup_attestation) = profile.backup(
            &backup_source,
            BackupGuard::Existing {
                source: fit_id,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            },
            &settings,
            cancellation,
        )?;
        check_cancel(cancellation)?;
        let previous_changes = tx.total_changes();
        replace_charge(&tx, fit_id, &charge)?;
        let written =
            super::super::read_versioned_fit(&tx, fit_id, super::super::FitRead::Fit, true)?;
        if undo_fit_revision(command.fit_id, &written, &settings)?.as_ref() != Some(&result) {
            return Err(problem(
                "save_failed",
                "step.fit_id",
                "The written launcher did not restore the recorded command state.",
            ));
        }
        let (saved_revision, _) = saved_revisions(command.fit_id, &written, &settings)?;
        let receipt = OfflineSaveReceipt {
            operation_id: command.operation_id.clone(),
            profile_generation: command.profile_generation.clone(),
            request_hash,
            saved_fit_id: command.fit_id,
            saved_revision,
            backup_id,
            backup_attestation,
            open_after_save: false,
            replacement: None,
            renamed: None,
            notes_edited: false,
            copied_from: None,
            deleted: None,
            undo_revisions: None,
            history_step: Some(HistoryStepReceipt {
                direction: command.direction,
                replacement_operation_id: write.original_replacement.clone(),
                charge,
            }),
            recovered_from: None,
            new_fit: None,
        };
        profile.stage_fit_receipt(&tx, &key, &receipt, &settings, cancellation)?;
        if tx.total_changes() - previous_changes != 3 {
            return Err(problem(
                "save_failed",
                "step.operation_id",
                "The history step changed rows outside its saved launcher, fit and receipt.",
            ));
        }
        check_commit(tx.commit(), &db)?;
        let reader = connect(directory).map_err(unknown_outcome_issue)?;
        if lookup_receipt(&reader, &key)
            .map_err(unknown_outcome_issue)?
            .as_ref()
            != Some(&receipt)
        {
            return Err(unknown_outcome(
                "The fresh reader could not confirm the history step receipt.",
            ));
        }
        Ok(ManagedWrite {
            receipt,
            newly_committed: true,
        })
    }
}
