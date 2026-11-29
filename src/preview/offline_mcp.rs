//! Resolve saved-fit mutation requests and report their durable results.
use super::{
    Issue, Preview, ProfileAccess, RevisionSource,
    profile_storage::managed_backup::ManagedBackup,
    profile_storage::managed_save::{
        CoordinatedOfflineProfile, MetadataWrite, OfflineEditNotes, OfflineRename,
        OfflineSaveCommand, OfflineSaveReceipt, OfflineSavedFit, SavedFitWrite,
        SelectiveRestoreCommand, read_offline_receipt, validate_effective_revision,
        validate_operation_id, verify_offline_save,
    },
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameSavedFit {
    pub profile: u64,
    #[serde(flatten)]
    pub command: OfflineRename,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditSavedFitNotes {
    pub profile: u64,
    #[serde(flatten)]
    pub command: OfflineEditNotes,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CopySavedFit {
    pub profile: u64,
    #[serde(flatten)]
    pub command: OfflineSavedFit,
}

pub type DeleteSavedFit = CopySavedFit;

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RenameSavedFitResult {
    Unchanged {
        saved_fit_id: u64,
        saved_revision: String,
    },
    Renamed {
        save: Box<SaveResult>,
    },
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum EditSavedFitNotesResult {
    Unchanged {
        saved_fit_id: u64,
        saved_revision: String,
    },
    Edited {
        save: Box<SaveResult>,
    },
}

enum VerifiedMetadataWrite {
    Unchanged { saved_revision: String },
    Committed(Box<SaveResult>),
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveFit {
    /// Omit for named creation. Replacement uses the active live source.
    #[serde(default)]
    pub mode: SaveMode,
    #[serde(default)]
    pub expected_effective_revision: Option<String>,
    pub profile: u64,
    pub profile_generation: String,
    pub workspace: u64,
    pub revision: u64,
    pub source_fit_id: u64,
    pub expected_source_revision: String,
    pub expected_pilot_revision: String,
    /// Unique ID: retry identical mutation inputs with the same ID.
    pub operation_id: String,
    /// Name of the new fit; the source remains intact.
    #[serde(default)]
    pub name: String,
    /// Request that the managed desktop open the new fit.
    #[serde(default)]
    pub open_after_save: bool,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SaveMode {
    #[default]
    Create,
    Replace,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoverSaveReceipt {
    pub profile: u64,
    pub profile_generation: String,
    pub operation_id: String,
    /// Verify and present the previously committed fit in the registered desktop.
    #[serde(default)]
    pub apply_to_desktop: bool,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoverDeletedFit {
    pub profile: u64,
    pub profile_generation: String,
    pub original_operation_id: String,
    pub operation_id: String,
    /// Explicitly choose whether to open the restored fit after desktop restart.
    pub open_after_save: bool,
}
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SaveOutcome {
    Complete,
    Partial,
}
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Persistence {
    Committed,
}
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DesktopVisibility {
    NotObserved,
    Pending,
    Applied,
}
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OpenAction {
    NotRequested,
    Pending,
    Opened,
}
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SavedRevisionStatus {
    Verified,
    NotVerified,
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct SaveResult {
    pub outcome: SaveOutcome,
    pub persistence: Persistence,
    pub desktop_visibility: DesktopVisibility,
    pub open_action: OpenAction,
    pub saved_revision_status: SavedRevisionStatus,
    pub receipt: OfflineSaveReceipt,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<Issue>,
}
impl SaveResult {
    pub(super) fn committed(
        receipt: OfflineSaveReceipt,
        desktop_visibility: DesktopVisibility,
        open_action: OpenAction,
        verified: bool,
        issues: Vec<Issue>,
    ) -> Self {
        Self {
            outcome: if issues.is_empty() {
                SaveOutcome::Complete
            } else {
                SaveOutcome::Partial
            },
            persistence: Persistence::Committed,
            desktop_visibility,
            open_action,
            saved_revision_status: if verified {
                SavedRevisionStatus::Verified
            } else {
                SavedRevisionStatus::NotVerified
            },
            receipt,
            issues,
        }
    }

    fn from_disk(receipt: OfflineSaveReceipt, verification: Result<(), Issue>) -> Self {
        let verified = verification.is_ok();
        let mut issues: Vec<_> = verification.err().into_iter().collect();
        let open_action = if receipt.open_after_save {
            issues.push(Issue::new(
                "desktop_open_pending",
                "open_after_save",
                "The save committed. Use the managed desktop to complete the open request.",
                true,
            ));
            OpenAction::Pending
        } else {
            OpenAction::NotRequested
        };
        Self::committed(
            receipt,
            DesktopVisibility::NotObserved,
            open_action,
            verified,
            issues,
        )
    }
}

pub(super) struct CapturedSave {
    pub(super) command: OfflineSaveCommand,
    pub(super) source_revision: String,
    pub(super) pilot_revision: String,
    pub(super) effective_revisions: Option<(String, String)>,
}

pub(super) fn join_error(error: tokio::task::JoinError) -> Issue {
    Issue::new(
        "outcome_unknown",
        "save",
        format!(
            "The save worker stopped unexpectedly; recover the receipt with the same operation ID. {error}"
        ),
        true,
    )
}
/// Operator-controlled authorization configured before the MCP server starts.
pub(super) struct OfflineRegistration {
    profile_directory: PathBuf,
    coordinator: Arc<CoordinatedOfflineProfile>,
}
impl Preview {
    pub async fn copy_saved_fit(
        &self,
        request: CopySavedFit,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult, Issue> {
        self.write_standalone_fit(request, SavedFitWrite::Copy, cancellation)
            .await
    }

    pub async fn delete_saved_fit(
        &self,
        request: DeleteSavedFit,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult, Issue> {
        self.write_standalone_fit(request, SavedFitWrite::Delete, cancellation)
            .await
    }

    async fn write_standalone_fit(
        &self,
        request: CopySavedFit,
        action: SavedFitWrite,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        let coordinator = self
            .offline_registration_for(&attachment)?
            .coordinator
            .clone();
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let directory = attachment.directory_checked()?;
            let receipt =
                coordinator.write_standalone_fit(&request.command, action, &cancellation)?;
            let verification =
                verify_offline_save(directory, &receipt.operation_id).and_then(|observed| {
                    if observed != receipt {
                        return Err(Issue::new(
                            "outcome_unknown",
                            "operation_id",
                            "The fresh reader found a different receipt.",
                            true,
                        ));
                    }
                    attachment.directory_checked().map(|_| ())
                });
            Ok(SaveResult::from_disk(receipt, verification))
        })
        .await
        .map_err(join_error)?
    }

    pub async fn rename_saved_fit(
        &self,
        request: RenameSavedFit,
        cancellation: &CancellationToken,
    ) -> Result<RenameSavedFitResult, Issue> {
        let saved_fit_id = request.command.fit_id;
        match self
            .write_fit_metadata(
                request.profile,
                cancellation,
                move |coordinator, cancellation| coordinator.rename(&request.command, cancellation),
            )
            .await?
        {
            VerifiedMetadataWrite::Unchanged { saved_revision } => {
                Ok(RenameSavedFitResult::Unchanged {
                    saved_fit_id,
                    saved_revision,
                })
            }
            VerifiedMetadataWrite::Committed(save) => Ok(RenameSavedFitResult::Renamed { save }),
        }
    }

    pub async fn edit_saved_fit_notes(
        &self,
        request: EditSavedFitNotes,
        cancellation: &CancellationToken,
    ) -> Result<EditSavedFitNotesResult, Issue> {
        let saved_fit_id = request.command.fit_id;
        match self
            .write_fit_metadata(
                request.profile,
                cancellation,
                move |coordinator, cancellation| {
                    coordinator.edit_notes(&request.command, cancellation)
                },
            )
            .await?
        {
            VerifiedMetadataWrite::Unchanged { saved_revision } => {
                Ok(EditSavedFitNotesResult::Unchanged {
                    saved_fit_id,
                    saved_revision,
                })
            }
            VerifiedMetadataWrite::Committed(save) => Ok(EditSavedFitNotesResult::Edited { save }),
        }
    }

    async fn write_fit_metadata(
        &self,
        profile: u64,
        cancellation: &CancellationToken,
        write: impl FnOnce(
            &CoordinatedOfflineProfile,
            &CancellationToken,
        ) -> Result<MetadataWrite, Issue>
        + Send
        + 'static,
    ) -> Result<VerifiedMetadataWrite, Issue> {
        let attachment = self.profiles()?.get(profile)?;
        let coordinator = self
            .offline_registration_for(&attachment)?
            .coordinator
            .clone();
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let directory = attachment.directory_checked()?;
            match write(&coordinator, &cancellation)? {
                MetadataWrite::Unchanged { saved_revision } => {
                    attachment.directory_checked()?;
                    Ok(VerifiedMetadataWrite::Unchanged { saved_revision })
                }
                MetadataWrite::Committed(receipt) => {
                    let verification = verify_offline_save(directory, &receipt.operation_id)
                        .and_then(|observed| {
                            if observed != *receipt {
                                return Err(Issue::new(
                                    "outcome_unknown",
                                    "operation_id",
                                    "The fresh reader found a different receipt.",
                                    true,
                                ));
                            }
                            attachment.directory_checked().map(|_| ())
                        });
                    Ok(VerifiedMetadataWrite::Committed(Box::new(
                        SaveResult::from_disk(*receipt, verification),
                    )))
                }
            }
        })
        .await
        .map_err(join_error)?
    }

    pub async fn recover_deleted_fit(
        &self,
        request: RecoverDeletedFit,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        let coordinator = self
            .offline_registration_for(&attachment)?
            .coordinator
            .clone();
        let command = SelectiveRestoreCommand {
            operation_id: request.operation_id,
            profile_generation: request.profile_generation,
            original_operation_id: request.original_operation_id,
            open_after_save: request.open_after_save,
        };
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let directory = attachment.directory_checked()?;
            let receipt = coordinator.selective_restore(&command, &cancellation)?;
            let verification = verify_offline_save(directory, &receipt.operation_id)
                .and_then(|_| attachment.directory_checked().map(|_| ()));
            Ok(SaveResult::from_disk(receipt, verification))
        })
        .await
        .map_err(join_error)?
    }
    /// Enable one explicitly managed offline profile and existing private backup root.
    /// The operator must ensure every profile launcher and migration cooperates with the lease.
    pub fn register_offline_deployment(
        &mut self,
        profile: &Path,
        backup: &Path,
    ) -> Result<(), Issue> {
        ManagedBackup::validate_root(backup).map_err(|error| {
            Issue::new(
                "backup_unavailable",
                "backup",
                format!("Cannot verify the private backup root. {error}"),
                false,
            )
        })?;
        let coordinator = CoordinatedOfflineProfile::open(profile, backup)?;
        let profile_directory = profile.canonicalize().map_err(|error| {
            Issue::new(
                "unmanaged_profile",
                "profile",
                format!("Cannot resolve the managed profile. {error}"),
                false,
            )
        })?;
        self.offline_registration = Some(OfflineRegistration {
            profile_directory,
            coordinator: Arc::new(coordinator),
        });
        Ok(())
    }
    fn offline_registration_for(
        &self,
        attachment: &super::profiles::Attachment,
    ) -> Result<&OfflineRegistration, Issue> {
        let registration = self.offline_registration.as_ref().ok_or_else(|| {
            Issue::new(
                "offline_not_configured",
                "profile",
                "Start MCP with an operator-managed offline profile for offline saves or a cooperating desktop registration for live access.",
                false,
            )
        })?;
        if attachment.directory_checked()? != registration.profile_directory {
            return Err(Issue::new(
                "profile_not_registered",
                "profile",
                "This attached profile is outside the operator-managed offline deployment.",
                false,
            ));
        }
        registration.coordinator.check_identity()?;
        Ok(registration)
    }
    pub(super) fn offline_profile_access(
        &self,
        attachment: &super::profiles::Attachment,
    ) -> Result<ProfileAccess, Issue> {
        let registration = self.offline_registration_for(attachment)?;
        Ok(ProfileAccess::ManagedOffline {
            profile_generation: registration.coordinator.generation().to_owned(),
            backup_status: "operator_registered_private_root",
        })
    }
    pub(super) fn resolve_save(&self, request: SaveFit) -> Result<CapturedSave, Issue> {
        validate_operation_id(&request.operation_id)?;
        let revision = self
            .lock()?
            .revision(request.workspace, request.revision, "revision")?;
        if revision.is_captured_vexor() {
            return Err(super::captured_vexor_read_scope("revision"));
        }
        if revision.is_captured_caracal()
            && (!matches!(&revision.source, RevisionSource::Saved(_))
                || request.mode != SaveMode::Create)
        {
            return Err(Issue::new(
                "unsupported_captured_fit",
                "revision",
                "Create a named copy from a committed Caracal capture. Caracal writes from live captures and replacements are outside this scope.",
                false,
            ));
        }
        revision.require_saved_reload_off()?;
        let (profile, source_fit_id, source_revision, pilot_revision, effective_revisions) = match (
            &revision.source,
            request.mode,
        ) {
            (RevisionSource::Saved(source), SaveMode::Create)
                if request.expected_effective_revision.is_none() =>
            {
                let saved = &source.provenance;
                (
                    saved.profile,
                    saved.saved_fit_id,
                    saved.saved_fit_revision.clone(),
                    saved.pilot_revision.clone(),
                    None,
                )
            }
            (RevisionSource::Live(source), SaveMode::Replace) => {
                let live = &source.provenance;
                if live.profile_generation != request.profile_generation {
                    return Err(Issue::new(
                        "profile_changed",
                        "profile_generation",
                        "The captured candidate belongs to another profile generation.",
                        false,
                    ));
                }
                let (saved_revision, saved_pilot) = match &live.save_base {
                    Some(super::model::LiveSaveBase::Eligible {
                        saved_fit_revision,
                        pilot_revision,
                    }) => (saved_fit_revision.clone(), pilot_revision.clone()),
                    Some(super::model::LiveSaveBase::Unavailable { field, detail, .. }) => {
                        return Err(Issue::new("unsupported_replace", field, detail, false));
                    }
                    None => {
                        return Err(Issue::new(
                            "unsupported_replace",
                            "revision",
                            "Capture the active fit with a replacement-capable managed desktop.",
                            false,
                        ));
                    }
                };
                let expected = request.expected_effective_revision.ok_or_else(|| {
                    Issue::new(
                        "invalid_input",
                        "expected_effective_revision",
                        "Supply the original effective_revision from the live capture.",
                        false,
                    )
                })?;
                validate_effective_revision(&expected)?;
                (
                    live.profile,
                    live.fit_id,
                    saved_revision,
                    saved_pilot,
                    Some((expected, live.effective_revision.clone())),
                )
            }
            _ => {
                return Err(Issue::new(
                    "unsupported_save",
                    "revision",
                    "Create from a saved capture or replace from an eligible live capture.",
                    false,
                ));
            }
        };
        if profile != request.profile || source_fit_id != request.source_fit_id {
            return Err(Issue::new(
                "source_conflict",
                "source_fit_id",
                "The candidate was captured from a different profile or source fit.",
                false,
            ));
        }
        Ok(CapturedSave {
            command: OfflineSaveCommand {
                operation_id: request.operation_id,
                profile_generation: request.profile_generation,
                source_fit_id: request.source_fit_id,
                expected_source_revision: request.expected_source_revision,
                expected_pilot_revision: request.expected_pilot_revision,
                name: if request.mode == SaveMode::Replace && request.name.is_empty() {
                    revision.title.to_string()
                } else {
                    request.name
                },
                candidate: (*revision.fit).clone(),
                caracal_high_order: match &revision.source {
                    RevisionSource::Saved(source) => source.caracal_high_order,
                    _ => None,
                },
                open_after_save: request.open_after_save,
            },
            source_revision,
            pilot_revision,
            effective_revisions,
        })
    }

    /// Resolve immutable workspace inputs before dispatch; the writer rechecks under lease.
    pub async fn save_fit(
        &self,
        request: SaveFit,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult, Issue> {
        if request.mode == SaveMode::Replace {
            return Err(Issue::new(
                "desktop_unavailable",
                "mode",
                "Replacement requires the registered managed desktop.",
                false,
            ));
        }
        let attachment = self.profiles()?.get(request.profile)?;
        let coordinator = self
            .offline_registration_for(&attachment)?
            .coordinator
            .clone();
        let capture = self.resolve_save(request)?;
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let directory = attachment.directory_checked()?;
            let receipt = coordinator.create_captured(
                &capture.command,
                &capture.source_revision,
                &capture.pilot_revision,
                &cancellation,
            )?;
            let verification = verify_offline_save(directory, &receipt.operation_id)
                .and_then(|_| attachment.directory_checked().map(|_| ()));
            Ok(SaveResult::from_disk(receipt, verification))
        })
        .await
        .map_err(join_error)?
    }

    /// Resolve a durable commit without requiring the original workspace after a restart.
    pub async fn recover_save_receipt(
        &self,
        request: RecoverSaveReceipt,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        let registration = self.offline_registration_for(&attachment)?;
        if registration.coordinator.generation() != request.profile_generation {
            return Err(Issue::new(
                "profile_changed",
                "profile_generation",
                "The requested generation differs from the operator registration.",
                false,
            ));
        }
        let apply = request.apply_to_desktop;
        let mut result = Self::recover_attached_receipt(attachment, request, cancellation).await?;
        if apply {
            result.outcome = SaveOutcome::Partial;
            let (code, detail, retryable) = if result.receipt.notes_edited {
                (
                    "desktop_presentation_unsupported",
                    "Use capture_fit to inspect the current saved notes.",
                    false,
                )
            } else if result.receipt.deleted.is_some() {
                (
                    "desktop_unavailable",
                    "Use browse_saved_fits to inspect the profile after deletion.",
                    true,
                )
            } else {
                (
                    "desktop_unavailable",
                    "The receipt was recovered. Start with the registered desktop to present it.",
                    true,
                )
            };
            result
                .issues
                .push(Issue::new(code, "apply_to_desktop", detail, retryable));
        }
        Ok(result)
    }

    pub(super) async fn recover_attached_receipt(
        attachment: Arc<super::profiles::Attachment>,
        request: RecoverSaveReceipt,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult, Issue> {
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            if cancellation.is_cancelled() {
                return Err(Issue::new(
                    "cancelled",
                    "save",
                    "Receipt recovery was cancelled.",
                    true,
                ));
            }
            let directory = attachment.directory_checked()?;
            let receipt = read_offline_receipt(directory, &request.operation_id)?;
            if receipt.profile_generation != request.profile_generation {
                return Err(Issue::new(
                    "profile_changed",
                    "profile_generation",
                    "The receipt belongs to a different profile generation.",
                    false,
                ));
            }
            let verification = verify_offline_save(directory, &request.operation_id)
                .and_then(|_| attachment.directory_checked().map(|_| ()));
            Ok(SaveResult::from_disk(receipt, verification))
        })
        .await
        .map_err(|e| {
            Issue::new(
                "profile_error",
                "profile",
                format!("Receipt recovery worker failed: {e}"),
                true,
            )
        })?
    }
}
