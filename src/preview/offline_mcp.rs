//! Resolve saved-fit mutation requests and report their durable results.
use super::{
    Issue, Preview, ProfileAccess, RevisionSource,
    profile_storage::managed_backup::ManagedBackup,
    profile_storage::managed_save::{
        CapturedSaveBase, CoordinatedOfflineProfile, MetadataWrite, NewCaracal, NewFitCommand,
        OPEN_SAVED_CRYSTAL, OfflineCombatSelections, OfflineEditNotes, OfflinePilotSelection,
        OfflineRename, OfflineSaveCommand, OfflineSaveReceipt, OfflineSavedFit, ReceiptScope,
        SavedFitWrite, ScopedSaveReceipt, SelectedPilot, SelectiveRestoreCommand,
        crystal_copy_offline_only, read_scoped_offline_receipt, validate_effective_revision,
        validate_operation_id, verify_offline_save, verify_offline_save_scoped,
        verify_receipt_and_scope,
    },
};
use crate::{
    TypeId,
    refine_data::{CARACAL, VEXOR},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio_util::sync::CancellationToken;

pub(super) const OPEN_RESTORED_NOTES: &str = "The fit was restored. Opening it can change its Notes. Check the saved Notes with capture_fit before opening it manually in Pyfa's Ship Browser.";
const PRESENT_RESTORED_VEXOR: &str = "The Vexor was restored. Reattach to the same profile with live_restored_vexor_presentation and retry recover_save_receipt with apply_to_desktop=true.";
const PRESENT_RESTORED_CARACAL: &str = "The Caracal was restored. Reattach to the same profile with live_restored_caracal_presentation and retry recover_save_receipt with apply_to_desktop=true.";
const PRESENT_KESTREL_CARGO: &str = "The Kestrel copy committed. Reattach to the same profile with live_kestrel_cargo_presentation and retry recover_save_receipt with apply_to_desktop=true.";
const PRESENT_RESTORED_KESTREL: &str = "The Kestrel was restored. Reattach to the same profile with live_restored_kestrel_presentation and retry recover_save_receipt with apply_to_desktop=true.";

pub(super) fn manual_kestrel_open(receipt: &OfflineSaveReceipt) -> &'static str {
    if receipt.renamed.is_some() {
        "The rename committed. Open the saved Kestrel in Pyfa's Ship Browser."
    } else {
        "Pyfa can rewrite this Kestrel's Notes when opening it. Check the saved Notes with capture_fit and open the fit from Pyfa's Ship Browser."
    }
}

pub(super) const OPEN_SAVED_CARACAL: &str = "Open the saved Caracal from Pyfa's Ship Browser.";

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
pub struct SelectSavedFitCombatProfiles {
    pub profile: u64,
    #[serde(flatten)]
    pub command: OfflineCombatSelections,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectSavedFitPilot {
    pub profile: u64,
    #[serde(flatten)]
    pub command: OfflinePilotSelection,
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
#[schemars(extend("type" = "object"))]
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
#[schemars(extend("type" = "object"))]
pub enum EditSavedFitNotesResult {
    Unchanged {
        saved_fit_id: u64,
        saved_revision: String,
    },
    Edited {
        save: Box<SaveResult>,
    },
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
#[schemars(extend("type" = "object"))]
pub enum SelectSavedFitCombatProfilesResult {
    Unchanged {
        saved_fit_id: u64,
        saved_revision: String,
    },
    Selected {
        save: Box<SaveResult<ScopedSaveReceipt>>,
    },
}

enum VerifiedMetadataWrite {
    Unchanged {
        saved_revision: String,
        selected_pilot: Option<SelectedPilot>,
    },
    Committed(Box<SaveResult<ScopedSaveReceipt>>),
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
#[schemars(extend("type" = "object"))]
pub enum SelectSavedFitPilotResult {
    Unchanged {
        saved_fit_id: u64,
        saved_revision: String,
        selected_pilot: SelectedPilot,
    },
    Selected {
        save: Box<SaveResult<ScopedSaveReceipt>>,
    },
}

#[derive(Debug, JsonSchema)]
#[serde(untagged)]
#[schemars(extend("type" = "object"))]
pub enum SaveFitRequest {
    Captured(SaveFit),
    New(CreateNewFit),
}

impl<'de> Deserialize<'de> for SaveFitRequest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let input = serde_json::Value::deserialize(deserializer)?;
        if input.get("mode").and_then(serde_json::Value::as_str) == Some("create_new") {
            serde_json::from_value(input).map(Self::New)
        } else {
            serde_json::from_value(input).map(Self::Captured)
        }
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateNewFit {
    #[serde(rename = "mode")]
    _mode: NewFitMode,
    pub profile: u64,
    pub profile_generation: String,
    pub workspace: u64,
    pub revision: u64,
    pub pilot_id: u64,
    pub expected_pilot_revision: String,
    pub expected_settings_revision: String,
    pub operation_id: String,
    #[serde(default)]
    pub open_after_save: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum NewFitMode {
    CreateNew,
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
    /// Set false for Caracal or Vexor. For a Kestrel, choose whether to open it after desktop restart.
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
#[schemars(rename = "SaveResult")]
pub struct SaveResult<R = OfflineSaveReceipt> {
    pub outcome: SaveOutcome,
    pub persistence: Persistence,
    pub desktop_visibility: DesktopVisibility,
    pub open_action: OpenAction,
    pub saved_revision_status: SavedRevisionStatus,
    pub receipt: R,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<Issue>,
}
impl<R> SaveResult<R> {
    pub(super) fn committed(
        receipt: R,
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

    #[doc(hidden)]
    pub fn map_receipt<T>(self, map: impl FnOnce(R) -> T) -> SaveResult<T> {
        SaveResult {
            outcome: self.outcome,
            persistence: self.persistence,
            desktop_visibility: self.desktop_visibility,
            open_action: self.open_action,
            saved_revision_status: self.saved_revision_status,
            receipt: map(self.receipt),
            issues: self.issues,
        }
    }
}

impl SaveResult {
    fn from_disk(
        receipt: OfflineSaveReceipt,
        verification: Result<(), Issue>,
        copy_hull: Option<TypeId>,
    ) -> Self {
        SaveResult::from_scoped_disk(
            receipt.into(),
            verification,
            copy_hull.map_or(ReceiptScope::Ordinary, ReceiptScope::Copy),
        )
        .map_receipt(|scoped| scoped.receipt)
    }
}

impl SaveResult<ScopedSaveReceipt> {
    fn verified_scope(
        receipt: ScopedSaveReceipt,
        verification: Result<ReceiptScope, Issue>,
    ) -> (Self, ReceiptScope) {
        let scope = verification.as_ref().ok().copied().unwrap_or_default();
        (
            Self::from_scoped_disk(receipt, verification.map(|_| ()), scope),
            scope,
        )
    }

    fn from_scoped_disk(
        receipt: ScopedSaveReceipt,
        verification: Result<(), Issue>,
        scope: ReceiptScope,
    ) -> Self {
        let verified = verification.is_ok();
        let mut issues: Vec<_> = verification.err().into_iter().collect();
        let open_action = if receipt.open_after_save {
            let detail = if !verified {
                "The save committed. Verify the current saved revision before opening it."
            } else if receipt.new_fit.is_some() {
                OPEN_SAVED_CARACAL
            } else if receipt.crystal_implant_source.is_some() {
                OPEN_SAVED_CRYSTAL
            } else if scope == ReceiptScope::RestoredWithUnsafeNotes {
                OPEN_RESTORED_NOTES
            } else if scope == ReceiptScope::RestoredCaracal {
                PRESENT_RESTORED_CARACAL
            } else if scope == ReceiptScope::RestoredVexor {
                PRESENT_RESTORED_VEXOR
            } else if scope == ReceiptScope::RestoredKestrelCargo {
                PRESENT_RESTORED_KESTREL
            } else if scope == ReceiptScope::KestrelCargoCopy {
                PRESENT_KESTREL_CARGO
            } else if scope == ReceiptScope::KestrelCargo {
                manual_kestrel_open(&receipt)
            } else if scope == ReceiptScope::DefaultCaracalCopy {
                "The Caracal copy committed. Reattach with live_caracal_defaults and call recover_save_receipt with apply_to_desktop=true."
            } else if scope.copy_hull() == Some(VEXOR) {
                "The Vexor copy committed. Reattach with live_vexor_copy_presentation and call recover_save_receipt with apply_to_desktop=true."
            } else {
                "The save committed. Use the managed desktop to complete the open request."
            };
            issues.push(Issue::new(
                "desktop_open_pending",
                "open_after_save",
                detail,
                !verified
                    || !matches!(
                        scope,
                        ReceiptScope::KestrelCargo | ReceiptScope::RestoredWithUnsafeNotes
                    ),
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
    pub(super) caracal_defaults: bool,
    pub(super) cargo_edits: Vec<super::profiles::SavedCargoEdit>,
    pub(super) source_revision: String,
    pub(super) pilot_revision: String,
    pub(super) effective_revisions: Option<(String, String)>,
    pub(super) crystal_implant_source: Option<crate::ImplantSource>,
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
    pub(super) coordinator: Arc<CoordinatedOfflineProfile>,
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
            Ok(SaveResult::from_disk(receipt, verification, None))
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
            VerifiedMetadataWrite::Unchanged { saved_revision, .. } => {
                Ok(RenameSavedFitResult::Unchanged {
                    saved_fit_id,
                    saved_revision,
                })
            }
            VerifiedMetadataWrite::Committed(save) => Ok(RenameSavedFitResult::Renamed {
                save: Box::new(save.map_receipt(|scoped| scoped.receipt)),
            }),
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
            VerifiedMetadataWrite::Unchanged { saved_revision, .. } => {
                Ok(EditSavedFitNotesResult::Unchanged {
                    saved_fit_id,
                    saved_revision,
                })
            }
            VerifiedMetadataWrite::Committed(save) => Ok(EditSavedFitNotesResult::Edited {
                save: Box::new(save.map_receipt(|scoped| scoped.receipt)),
            }),
        }
    }

    pub async fn select_saved_fit_combat_profiles(
        &self,
        request: SelectSavedFitCombatProfiles,
        cancellation: &CancellationToken,
    ) -> Result<SelectSavedFitCombatProfilesResult, Issue> {
        let saved_fit_id = request.command.fit_id;
        match self
            .write_fit_metadata(
                request.profile,
                cancellation,
                move |coordinator, cancellation| {
                    coordinator.select_combat_profiles(&request.command, cancellation)
                },
            )
            .await?
        {
            VerifiedMetadataWrite::Unchanged { saved_revision, .. } => {
                Ok(SelectSavedFitCombatProfilesResult::Unchanged {
                    saved_fit_id,
                    saved_revision,
                })
            }
            VerifiedMetadataWrite::Committed(save) => {
                Ok(SelectSavedFitCombatProfilesResult::Selected { save })
            }
        }
    }

    pub async fn select_saved_fit_pilot(
        &self,
        request: SelectSavedFitPilot,
        cancellation: &CancellationToken,
    ) -> Result<SelectSavedFitPilotResult, Issue> {
        let saved_fit_id = request.command.fit_id;
        match self
            .write_fit_metadata(
                request.profile,
                cancellation,
                move |coordinator, cancellation| {
                    coordinator.select_pilot(&request.command, cancellation)
                },
            )
            .await?
        {
            VerifiedMetadataWrite::Unchanged {
                saved_revision,
                selected_pilot: Some(selected_pilot),
            } => Ok(SelectSavedFitPilotResult::Unchanged {
                saved_fit_id,
                saved_revision,
                selected_pilot,
            }),
            VerifiedMetadataWrite::Committed(save) => {
                Ok(SelectSavedFitPilotResult::Selected { save })
            }
            VerifiedMetadataWrite::Unchanged {
                selected_pilot: None,
                ..
            } => {
                unreachable!("pilot selection always identifies the selected pilot")
            }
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
                MetadataWrite::Unchanged {
                    saved_revision,
                    selected_pilot,
                } => {
                    attachment.directory_checked()?;
                    Ok(VerifiedMetadataWrite::Unchanged {
                        saved_revision,
                        selected_pilot,
                    })
                }
                MetadataWrite::Committed(receipt) => {
                    let verification = verify_offline_save_scoped(directory, &receipt.operation_id)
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
                        SaveResult::from_scoped_disk(
                            *receipt,
                            verification,
                            ReceiptScope::Ordinary,
                        ),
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
            let scoped = ScopedSaveReceipt::from(receipt);
            let verified = verify_receipt_and_scope(directory, &scoped.operation_id).and_then(
                |(observed, scope)| {
                    if observed != scoped {
                        return Err(Issue::new(
                            "outcome_unknown",
                            "operation_id",
                            "The fresh reader found a different receipt.",
                            true,
                        ));
                    }
                    attachment.directory_checked().map(|_| scope)
                },
            );
            Ok(SaveResult::verified_scope(scoped, verified)
                .0
                .map_receipt(|r| r.receipt))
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
    /// Startup capability only. Writes still need the matching attachment and guards.
    pub fn has_offline_registration(&self) -> bool {
        self.offline_registration.is_some()
    }

    pub fn offline_profile_directory(&self) -> Option<&Path> {
        self.offline_registration
            .as_ref()
            .map(|reg| reg.profile_directory.as_path())
    }

    pub(super) fn offline_registration_for(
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
        if revision.propulsion_context().is_some() {
            return Err(super::captured_propulsion_scope("revision"));
        }
        revision.check_no_owned_targeting("revision")?;
        if revision.is_live_kestrel_heat() {
            return Err(Issue::new(
                "unsupported_captured_fit",
                "revision",
                "Live Kestrel Heat revisions support comparison. Apply and undo changes in Pyfa.",
                false,
            ));
        }
        if revision.is_live_crystal() {
            return Err(Issue::new(
                "unsupported_captured_fit",
                "revision",
                "Live Crystal Kestrel revisions support shield repair comparison. Apply and undo source changes in Pyfa.",
                false,
            ));
        }
        if revision.captured_pacifier().is_some() {
            return Err(super::pilot_security::capture_scope("revision"));
        }
        if revision.is_captured_vexor() {
            if request.mode != SaveMode::Create
                || !matches!(&revision.source, RevisionSource::Saved(_))
            {
                return Err(super::captured_vexor_read_scope("revision"));
            }
            super::vexor::check_archived_shape(&revision.fit)?;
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
        let crystal_implant_source = match &revision.source {
            RevisionSource::Saved(source) => match &source.crystal_implants {
                Some(crystal) => {
                    if request.mode != SaveMode::Create
                        || source.provenance.settings.implant_source != "character"
                    {
                        return Err(crystal_copy_offline_only());
                    }
                    Some(crystal.source)
                }
                None => None,
            },
            _ => None,
        };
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
            caracal_defaults: revision.is_captured_caracal()
                && !revision.has_saved_hisec_fit_implants(),
            cargo_edits: match &revision.source {
                RevisionSource::Saved(source) => source.kestrel_cargo_edits.clone(),
                _ => Vec::new(),
            },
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
            crystal_implant_source,
        })
    }

    /// Resolve immutable workspace inputs before dispatch; the writer rechecks under lease.
    pub async fn save_fit(
        &self,
        request: SaveFit,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult, Issue> {
        self.save_fit_scoped(request, cancellation)
            .await
            .map(|result| result.map_receipt(|scoped| scoped.receipt))
    }

    #[doc(hidden)]
    pub async fn save_fit_scoped(
        &self,
        request: SaveFit,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult<ScopedSaveReceipt>, Issue> {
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
            let receipt = coordinator.create_captured_scoped(
                &capture.command,
                CapturedSaveBase {
                    source_revision: &capture.source_revision,
                    pilot_revision: &capture.pilot_revision,
                    crystal_implant_source: capture.crystal_implant_source,
                    caracal_defaults: capture.caracal_defaults,
                    cargo_edits: &capture.cargo_edits,
                },
                &cancellation,
            )?;
            let receipt = ScopedSaveReceipt {
                receipt,
                crystal_implant_source: capture.crystal_implant_source,
                combat_profiles_selected: false,
                selected_pilot: None,
            };
            let verified = verify_receipt_and_scope(directory, &receipt.operation_id).and_then(
                |(observed, scope)| {
                    compare_receipt(&attachment, &receipt, observed).map(|()| scope)
                },
            );
            Ok(SaveResult::verified_scope(receipt, verified).0)
        })
        .await
        .map_err(join_error)?
    }

    /// Resolve the immutable layout before dispatching the offline writer.
    pub async fn save_new_fit(
        &self,
        request: CreateNewFit,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        let coordinator = self
            .offline_registration_for(&attachment)?
            .coordinator
            .clone();
        let revision = self
            .lock()?
            .revision(request.workspace, request.revision, "revision")?;
        revision.check_no_owned_targeting("revision")?;
        let imported = match &revision.source {
            RevisionSource::Created
                if revision.parent.is_none()
                    && revision.fit.ship_type_id == CARACAL
                    && revision.fit.modules.is_empty()
                    && revision.fit.unsupported_equipment(false).is_none() =>
            {
                None
            }
            RevisionSource::Eft(_) | RevisionSource::Dna(_)
                if revision.fit.ship_type_id == CARACAL =>
            {
                Some(NewCaracal::from_fit(&revision.fit, None)?)
            }
            RevisionSource::Esi { notes, .. } if revision.fit.ship_type_id == CARACAL => {
                Some(NewCaracal::from_fit(&revision.fit, notes.as_deref())?)
            }
            _ => {
                return Err(Issue::new(
                    "unsupported_save",
                    "revision",
                    "Pass the original bare Caracal from derive_fit create, or a rocket Caracal imported from EFT, DNA, a fitting link or offline ESI, including its edits and forks.",
                    false,
                ));
            }
        };
        let command = NewFitCommand {
            operation_id: request.operation_id,
            profile_generation: request.profile_generation,
            workspace: request.workspace,
            revision: request.revision,
            pilot_id: request.pilot_id,
            expected_pilot_revision: request.expected_pilot_revision,
            expected_settings_revision: request.expected_settings_revision,
            title: revision.title.to_string(),
            imported,
            open_after_save: request.open_after_save,
        };
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let directory = attachment.directory_checked()?;
            let receipt = coordinator.create_new_fit(&command, &cancellation)?;
            let verification = verify_offline_save(directory, &receipt.operation_id)
                .and_then(|_| attachment.directory_checked().map(|_| ()));
            Ok(SaveResult::from_disk(receipt, verification, None))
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
        self.recover_save_receipt_scoped(request, cancellation)
            .await
            .map(|result| result.map_receipt(|scoped| scoped.receipt))
    }

    #[doc(hidden)]
    pub async fn recover_save_receipt_scoped(
        &self,
        request: RecoverSaveReceipt,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult<ScopedSaveReceipt>, Issue> {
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
        let (mut result, scope) =
            Self::recover_attached_receipt(attachment, request, cancellation).await?;
        if apply && matches!(result.saved_revision_status, SavedRevisionStatus::Verified) {
            let copy_hull = scope.copy_hull();
            result.outcome = SaveOutcome::Partial;
            let (code, detail, retryable) = if result.receipt.notes_edited {
                (
                    "desktop_presentation_unsupported",
                    "Use capture_fit to inspect the current saved notes.",
                    false,
                )
            } else if result.receipt.combat_profiles_selected {
                (
                    "desktop_presentation_unsupported",
                    "Use capture_fit with combat_profiles=true to inspect the saved selections.",
                    false,
                )
            } else if result.receipt.selected_pilot.is_some() {
                (
                    "desktop_presentation_unsupported",
                    "The pilot selection committed. Recapture the fit to verify its saved pilot.",
                    false,
                )
            } else if result.receipt.deleted.is_some() {
                (
                    "desktop_unavailable",
                    "Use browse_saved_fits to inspect the profile after deletion.",
                    true,
                )
            } else if scope == ReceiptScope::RestoredWithUnsafeNotes {
                (
                    "desktop_presentation_unsupported",
                    OPEN_RESTORED_NOTES,
                    false,
                )
            } else if scope == ReceiptScope::RestoredCaracal {
                ("desktop_unavailable", PRESENT_RESTORED_CARACAL, true)
            } else if scope == ReceiptScope::RestoredVexor {
                ("desktop_unavailable", PRESENT_RESTORED_VEXOR, true)
            } else if scope == ReceiptScope::ManualCaracal {
                (
                    "desktop_presentation_unsupported",
                    OPEN_SAVED_CARACAL,
                    false,
                )
            } else if scope == ReceiptScope::RestoredKestrelCargo {
                ("desktop_unavailable", PRESENT_RESTORED_KESTREL, true)
            } else if scope == ReceiptScope::KestrelCargoCopy {
                ("desktop_unavailable", PRESENT_KESTREL_CARGO, true)
            } else if scope == ReceiptScope::KestrelCargo {
                (
                    "desktop_presentation_unsupported",
                    manual_kestrel_open(&result.receipt),
                    false,
                )
            } else if scope == ReceiptScope::CrystalCopy {
                (
                    "desktop_presentation_unsupported",
                    OPEN_SAVED_CRYSTAL,
                    false,
                )
            } else if scope == ReceiptScope::DefaultCaracalCopy {
                (
                    "desktop_unavailable",
                    "Reattach with live_caracal_defaults to present this verified Caracal copy.",
                    true,
                )
            } else if copy_hull == Some(VEXOR) {
                (
                    "desktop_unavailable",
                    "Start the matching managed desktop with live_vexor_copy_presentation and retry recover_save_receipt with apply_to_desktop=true.",
                    true,
                )
            } else {
                (
                    "desktop_unavailable",
                    "The receipt was recovered. Start with the registered desktop to present it.",
                    true,
                )
            };
            if copy_hull == Some(VEXOR)
                || scope == ReceiptScope::DefaultCaracalCopy
                || scope.presents_kestrel_cargo()
                || scope.restored_cruiser()
                || scope == ReceiptScope::RestoredWithUnsafeNotes
            {
                result
                    .issues
                    .retain(|issue| issue.code != "desktop_open_pending");
            }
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
    ) -> Result<(SaveResult<ScopedSaveReceipt>, ReceiptScope), Issue> {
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
            let receipt = read_scoped_offline_receipt(directory, &request.operation_id)?;
            if receipt.profile_generation != request.profile_generation {
                return Err(Issue::new(
                    "profile_changed",
                    "profile_generation",
                    "The receipt belongs to a different profile generation.",
                    false,
                ));
            }
            let verification = verify_receipt_and_scope(directory, &request.operation_id).and_then(
                |(observed, scope)| {
                    compare_receipt(&attachment, &receipt, observed).map(|()| scope)
                },
            );
            Ok(SaveResult::verified_scope(receipt, verification))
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

fn compare_receipt(
    attachment: &super::profiles::Attachment,
    expected: &ScopedSaveReceipt,
    observed: ScopedSaveReceipt,
) -> Result<(), Issue> {
    if &observed != expected {
        return Err(Issue::new(
            "saved_revision_changed",
            "operation_id",
            "The durable receipt changed during verification.",
            false,
        ));
    }
    attachment.directory_checked().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_vexor_open_guidance_requires_verified_revision() {
        for open_after_save in [false, true] {
            let receipt: OfflineSaveReceipt = serde_json::from_value(serde_json::json!({
                "operation_id": "vexor-copy",
                "profile_generation": "generation",
                "request_hash": "request",
                "saved_fit_id": 2,
                "saved_revision": "saved",
                "backup_id": "backup",
                "copied_from": 1,
                "open_after_save": open_after_save,
            }))
            .unwrap();
            let failure = Issue::new(
                "saved_revision_changed",
                "saved_revision",
                "The copy changed after the commit.",
                false,
            );
            let unverified = SaveResult::from_disk(receipt.clone(), Err(failure), Some(VEXOR));
            assert_eq!(unverified.receipt, receipt);
            assert!(matches!(unverified.persistence, Persistence::Committed));
            assert!(matches!(unverified.outcome, SaveOutcome::Partial));
            assert!(matches!(
                unverified.saved_revision_status,
                SavedRevisionStatus::NotVerified
            ));
            let problem = &unverified.issues[0];
            assert_eq!(problem.code, "saved_revision_changed");
            assert_eq!(problem.detail, "The copy changed after the commit.");

            let verified = SaveResult::from_disk(receipt.clone(), Ok(()), Some(VEXOR));
            assert_eq!(verified.receipt, receipt);
            assert!(matches!(verified.persistence, Persistence::Committed));
            assert!(matches!(
                verified.saved_revision_status,
                SavedRevisionStatus::Verified
            ));

            if open_after_save {
                assert!(matches!(unverified.open_action, OpenAction::Pending));
                assert!(matches!(verified.open_action, OpenAction::Pending));
                assert!(matches!(verified.outcome, SaveOutcome::Partial));
                assert_eq!(unverified.issues.len(), 2);
                assert_eq!(unverified.issues[1].code, "desktop_open_pending");
                assert_eq!(
                    unverified.issues[1].detail,
                    "The save committed. Verify the current saved revision before opening it."
                );
                assert_eq!(verified.issues.len(), 1);
                assert_eq!(verified.issues[0].code, "desktop_open_pending");
                assert_eq!(
                    verified.issues[0].detail,
                    "The Vexor copy committed. Reattach with live_vexor_copy_presentation and call recover_save_receipt with apply_to_desktop=true."
                );
                assert!(verified.issues[0].retryable);
            } else {
                assert!(matches!(unverified.open_action, OpenAction::NotRequested));
                assert!(matches!(verified.open_action, OpenAction::NotRequested));
                assert!(matches!(verified.outcome, SaveOutcome::Complete));
                assert_eq!(unverified.issues.len(), 1);
                assert!(verified.issues.is_empty());
            }
        }
    }
}
