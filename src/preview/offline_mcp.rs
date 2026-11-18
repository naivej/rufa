//! Resolve saved-fit mutation requests and report their durable results.
use super::{
    Issue, Preview, RevisionSource,
    profile_storage::managed_backup::ManagedBackup,
    profile_storage::managed_save::{
        CoordinatedOfflineProfile, OfflineSaveCommand, OfflineSaveReceipt, read_offline_receipt,
        verify_offline_save,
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
pub struct PrepareOfflineSave {
    pub profile: u64,
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct PreparedOfflineSave {
    pub profile: u64,
    pub profile_generation: String,
    pub backup_status: &'static str,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveFit {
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
    pub name: String,
    /// Request that the managed desktop open the new fit.
    #[serde(default)]
    pub open_after_save: bool,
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
#[derive(Debug, Serialize, JsonSchema)]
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
                "This server was not started with an operator-managed offline deployment.",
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
    /// Check that the attached profile belongs to the startup registration.
    pub fn prepare_offline_save(
        &self,
        request: PrepareOfflineSave,
    ) -> Result<PreparedOfflineSave, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        let registration = self.offline_registration_for(&attachment)?;
        Ok(PreparedOfflineSave {
            profile: request.profile,
            profile_generation: registration.coordinator.generation().to_owned(),
            backup_status: "operator_registered_private_root",
        })
    }
    pub(super) fn resolve_save(&self, request: SaveFit) -> Result<CapturedSave, Issue> {
        let revision = self
            .lock()?
            .revision(request.workspace, request.revision, "revision")?;
        let source = match &revision.source {
            RevisionSource::Saved(source) => source,
            _ => {
                return Err(Issue::new(
                    "unsupported_save",
                    "revision",
                    "Save a candidate derived from a captured saved fit.",
                    false,
                ));
            }
        };
        if source.provenance.profile != request.profile
            || source.provenance.saved_fit_id != request.source_fit_id
        {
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
                name: request.name,
                candidate: (*revision.fit).clone(),
                open_after_save: request.open_after_save,
            },
            source_revision: source.provenance.saved_fit_revision.clone(),
            pilot_revision: source.provenance.pilot_revision.clone(),
        })
    }

    /// Resolve immutable workspace inputs before dispatch; the writer rechecks under lease.
    pub async fn save_fit(
        &self,
        request: SaveFit,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult, Issue> {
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
            result.issues.push(Issue::new(
                "desktop_unavailable",
                "apply_to_desktop",
                "The receipt was recovered. Start with the registered desktop to present it.",
                true,
            ));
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
