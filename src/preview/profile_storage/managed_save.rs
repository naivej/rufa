//! Schema-51 creation and live replacement under a cooperating profile lease.
#[cfg(windows)]
use std::os::windows::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::{
    ffi::OsStr,
    fs::{File, TryLockError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use rusqlite::{
    TransactionBehavior,
    backup::{Backup, StepResult},
};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
};

use super::{
    Connection, Fit, Issue, OpenFlags, OptionalExtension, Path, PathBuf, PersistedFit,
    ProfileStorage, check_schema, connect,
    managed_backup::{HeldBackup, ManagedBackup},
    params, problem, read_fit_with_revisions,
};
use crate::{
    ImplantSource,
    preview::{content_hash, profile_settings::ProfileSettings, profiles::saved_revisions, vexor},
    refine_data::{CARACAL, KESTREL, VEXOR},
    refine_evaluation::{check_captured_fit, supported_captured_pilot},
};

#[path = "managed_character_link_edit.rs"]
mod character_link_edit;
pub(in crate::preview) use character_link_edit::{plan_link, refresh_link};
#[path = "managed_character_implant_edit.rs"]
mod character_implant_edit;
#[path = "managed_launcher_copy.rs"]
mod launcher_copy;
pub(in crate::preview) use character_implant_edit::{
    check_character_implant_edit_schema, next_character_implant_id, plan_character_implant_change,
};
#[path = "managed_character_roster_edit.rs"]
mod character_roster_edit;
pub(in crate::preview) use character_roster_edit::{
    character_roster_raw_revision, check_character_roster_schema, check_refresh_schema,
    read_deletion_implant_ids,
};
#[path = "managed_character_skill_edit.rs"]
mod character_skill_edit;
pub(in crate::preview) use character_skill_edit::{
    character_skill_raw_revision, check_character_skill_schema,
};
#[path = "managed_combat_clear.rs"]
mod combat_clear;
pub(in crate::preview) use combat_clear::plan_combat_clear;
#[path = "managed_combat_profile_edit.rs"]
mod combat_profile_edit;
pub(in crate::preview) use combat_profile_edit::{check_edit_schema, check_edit_table};
#[path = "managed_combat_profile_import.rs"]
mod combat_profile_import;
#[path = "managed_combat_selections.rs"]
mod combat_selections;
pub(in crate::preview) use combat_selections::OfflineCombatSelections;
#[path = "managed_pilot_selection.rs"]
mod pilot_selection;
pub(in crate::preview) use pilot_selection::{OfflinePilotSelection, SelectedPilot};
#[path = "managed_attribute_override_edit.rs"]
mod attribute_override_edit;
pub(in crate::preview) use attribute_override_edit::{export_overrides, preview_overrides};
#[path = "managed_price_cache.rs"]
mod price_cache;
pub(in crate::preview) use price_cache::preview_cache_clear;
#[path = "managed_crystal_copy.rs"]
mod crystal_copy;
#[path = "managed_implant_set_edit.rs"]
mod implant_set_edit;
pub(in crate::preview) use implant_set_edit::preview_implant_set_edit;
#[path = "managed_implant_set_import.rs"]
mod implant_set_import;
pub(in crate::preview) use crystal_copy::{
    OPEN_SAVED_CRYSTAL, offline_only as crystal_copy_offline_only,
};
#[path = "managed_metadata.rs"]
mod metadata;
#[path = "managed_new_fit.rs"]
mod new_fit;
#[path = "managed_vexor_copy.rs"]
mod vexor_copy;
pub(in crate::preview) use metadata::{MetadataWrite, OfflineEditNotes, OfflineRename};
pub use new_fit::NewFitDefaults;
pub(in crate::preview) use new_fit::{NewCaracal, NewFitCommand, read_new_fit_defaults};
#[path = "managed_saved_fit.rs"]
mod saved_fit;
pub(in crate::preview) use saved_fit::{OfflineSavedFit, SavedFitWrite};
#[path = "managed_recovery_graph.rs"]
mod recovery_graph;
use recovery_graph::RecoveryShape;
#[path = "managed_history_step.rs"]
mod history_step;
pub use history_step::{HistoryDirection, HistoryStep, HistoryStepReceipt, LiveHistoryStepWrite};

const LEASE_NAME: &str = "rufa-profile.lease";
const MAX_NEW_TITLE_BYTES: usize = 128;
const PYFA_COPY_SUFFIX: &str = " copy";
const MAX_MANAGED_TITLE_BYTES: usize = MAX_NEW_TITLE_BYTES + PYFA_COPY_SUFFIX.len();
const BACKUP_LIMIT_BYTES: i64 = 128 * 1024 * 1024;
const BACKUP_LIMIT_FILES: usize = 8;
const BACKUP_SCAN_LIMIT: usize = 256;
// Upgrade copies have their own retention budget and cannot be displaced by saves.
const UPGRADE_BACKUP_LIMIT_FILES: usize = 4;
const UPGRADE_BACKUP_PREFIX: &str = "rufa-upgrade-50-51-";
#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// An attached profile generation in a deployment where every Pyfa launch uses
/// the Rufa profile lease. Local deployment code owns that precondition.
pub struct CoordinatedOfflineProfile {
    storage: ProfileStorage,
    generation: String,
    backup_directory: PathBuf,
}

/// A live Pyfa process holds this lease from before startup until exit.
pub struct ManagedLiveProfile {
    directory: PathBuf,
    backup_directory: PathBuf,
    expected_generation: String,
    lease: File,
}

pub fn verify_live_install(root: &Path) -> Result<(), Issue> {
    super::managed_backup::verify_install_root(root)
        .map_err(|e| problem("unmanaged_install", "install", e.to_string()))
}

/// Identity of an already schema-checked attachment. Never open another
/// descriptor to the database during a write reservation.
pub(in crate::preview) fn inspect_profile_identity(profile: &Path) -> Result<String, Issue> {
    if !profile.is_absolute() {
        return Err(problem(
            "unmanaged_profile",
            "profile",
            "Use an absolute profile directory.",
        ));
    }
    database_generation(&profile.canonicalize().map_err(storage_error)?)
}

// Keep the original schema-51 generation for existing receipts. Bind the
// sole supported predecessor to a different, upgrade-only registration.
fn predecessor_generation(identity: &str) -> Result<String, Issue> {
    Ok(format!(
        "{:x}",
        content_hash(&(identity, 50), "profile_generation")?
    ))
}

/// Inspect a live registration before startup. Read committed schema through
/// SQLite so that a schema change still in the WAL is included.
pub fn inspect_profile_generation(profile: &Path) -> Result<String, Issue> {
    let identity = inspect_profile_identity(profile)?;
    let directory = profile.canonicalize().map_err(storage_error)?;
    let version = super::schema_version(&connect(&directory)?).map_err(super::db_error)?;
    ensure_profile_generation(&directory, &identity)?;
    if version == 50 {
        return predecessor_generation(&identity);
    }
    super::check_version(version)?;
    Ok(identity)
}

pub(in crate::preview) fn registration_identity(
    directory: &Path,
    registered: &str,
) -> Result<String, Issue> {
    let identity = database_generation(directory)?;
    if registered != identity && registered != predecessor_generation(&identity)? {
        return Err(changed_registration());
    }
    Ok(identity)
}

fn changed_registration() -> Issue {
    problem(
        "profile_changed",
        "profile_generation",
        "The profile database or schema changed. Inspect the generation and renew the registration.",
    )
}

/// Accept only the schema-51 identity of the file registered at launch, after
/// the leased Pyfa process reports readiness and has finished any migration.
pub(in crate::preview) fn confirm_live_generation(
    directory: &Path,
    registered: &str,
) -> Result<String, Issue> {
    let identity = registration_identity(directory, registered)?;
    check_schema(&connect(directory)?)?;
    ensure_profile_generation(directory, &identity)?;
    Ok(identity)
}

impl ManagedLiveProfile {
    #[cfg(unix)]
    pub(crate) fn lease_fd(&self) -> std::os::fd::RawFd {
        use std::os::fd::AsRawFd;
        self.lease.as_raw_fd()
    }

    pub(crate) fn current_replacement_revision(&self, fit_id: u64) -> Result<String, Issue> {
        Ok(self
            .capture_saved_source(fit_id, false)?
            .origin
            .provenance
            .saved_fit_revision
            .clone())
    }
    pub(in crate::preview) fn capture_saved_source(
        &self,
        fit_id: u64,
        undo_history: bool,
    ) -> Result<crate::preview::profiles::Captured, Issue> {
        self.generation()?;
        let source = crate::preview::profiles::Attachment::open(&self.directory)?.capture_scoped(
            0,
            fit_id,
            super::SnapshotScope::Replacement { undo_history },
        )?;
        self.generation()?;
        Ok(source)
    }
    pub fn generation(&self) -> Result<String, Issue> {
        #[cfg(unix)]
        crate::unix_files::verify(&self.directory.join(LEASE_NAME), &self.lease)
            .map_err(storage_error)?;
        ensure_profile_generation(&self.directory, &self.expected_generation)?;
        Ok(self.expected_generation.clone())
    }
    pub fn acquire(
        profile: &Path,
        backup: &Path,
        expected_generation: &str,
    ) -> Result<Self, Issue> {
        if !profile.is_absolute() || !backup.is_absolute() {
            return Err(problem(
                "unmanaged_profile",
                "profile",
                "Use absolute managed directories.",
            ));
        }
        #[cfg(unix)]
        crate::unix_files::directory(profile).map_err(storage_error)?;
        let directory = profile.canonicalize().map_err(storage_error)?;
        // Take the raw profile lease and check the operator's exact generation
        // before opening the backup root or inspecting any SQLite content.
        let lease = acquire_lease(&directory)?;
        let identity = registration_identity(&directory, expected_generation)?;
        let backup_directory = backup.canonicalize().map_err(backup_error)?;
        if backup_directory.starts_with(&directory) || directory.starts_with(&backup_directory) {
            return Err(problem(
                "backup_unavailable",
                "backup",
                "Use a separate private backup directory.",
            ));
        }
        ManagedBackup::validate_root(backup).map_err(backup_error)?;
        prepare_live_schema(
            &directory,
            &backup_directory,
            &identity,
            expected_generation,
        )?;
        Ok(Self {
            directory,
            backup_directory,
            expected_generation: identity,
            lease,
        })
    }

    /// Save using the same held lease and the candidate's trusted capture provenance.
    pub fn create_captured(
        &self,
        command: &OfflineSaveCommand,
        captured_source_revision: &str,
        captured_pilot_revision: &str,
        cancellation: &CancellationToken,
    ) -> Result<OfflineSaveReceipt, Issue> {
        self.create_captured_scoped(
            command,
            captured_source_revision,
            captured_pilot_revision,
            false,
            cancellation,
        )
    }

    pub(crate) fn create_captured_scoped(
        &self,
        command: &OfflineSaveCommand,
        captured_source_revision: &str,
        captured_pilot_revision: &str,
        caracal_defaults: bool,
        cancellation: &CancellationToken,
    ) -> Result<OfflineSaveReceipt, Issue> {
        self.write_captured(
            command,
            captured_source_revision,
            captured_pilot_revision,
            caracal_defaults,
            None,
            cancellation,
        )
        .map(|write| write.receipt)
    }

    /// The caller holds Pyfa's saved-data lock on the UI thread. Resolve the
    /// expected effective revision from the immutable workspace source, then
    /// observe the current completed UI state on that same lane.
    pub fn replace_captured(
        &self,
        request: &LiveReplacement,
        captured: &ReplacementBase,
        observed_effective_revision: &str,
        cancellation: &CancellationToken,
    ) -> Result<ManagedWrite, Issue> {
        let guard = ReplacementGuard {
            expected: &request.expected_effective_revision,
            captured: &captured.effective_revision,
            observed: observed_effective_revision,
        };
        self.write_captured(
            &request.command,
            &captured.source_revision,
            &captured.pilot_revision,
            false,
            Some(guard),
            cancellation,
        )
    }

    fn write_captured(
        &self,
        command: &OfflineSaveCommand,
        captured_source_revision: &str,
        captured_pilot_revision: &str,
        caracal_defaults: bool,
        replacement: Option<ReplacementGuard<'_>>,
        cancellation: &CancellationToken,
    ) -> Result<ManagedWrite, Issue> {
        command.check_live_cargo(false)?;
        if command.candidate.ship_type_id == VEXOR {
            return Err(problem(
                "unsupported_capture_scope",
                "candidate",
                "Use the registered offline profile to save the committed Vexor candidate.",
            ));
        }
        self.generation()?;
        if command.profile_generation != self.expected_generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "The command does not match the registered profile generation.",
            ));
        }
        CoordinatedOfflineProfile::open(&self.directory, &self.backup_directory)?.write_under_lease(
            command,
            Some(CapturedSaveBase {
                caracal_defaults,
                source_revision: captured_source_revision,
                pilot_revision: captured_pilot_revision,
                crystal_implant_source: None,
                cargo_edits: &[],
            }),
            replacement,
            cancellation,
            &self.lease,
        )
    }

    pub fn resolve(
        &self,
        command: &OfflineSaveCommand,
    ) -> Result<Option<OfflineSaveReceipt>, Issue> {
        self.resolve_write(command, None)
    }

    pub fn resolve_replacement(
        &self,
        request: &LiveReplacement,
    ) -> Result<Option<OfflineSaveReceipt>, Issue> {
        self.resolve_write(&request.command, Some(&request.expected_effective_revision))
    }

    fn resolve_write(
        &self,
        command: &OfflineSaveCommand,
        effective_revision: Option<&str>,
    ) -> Result<Option<OfflineSaveReceipt>, Issue> {
        command.check_live_cargo(false)?;
        self.generation()?;
        if command.profile_generation != self.expected_generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "The command does not match the registered profile generation.",
            ));
        }
        validate_command(command, effective_revision.is_some(), None)?;
        let profile = CoordinatedOfflineProfile::open(&self.directory, &self.backup_directory)?;
        profile.check_identity()?;
        if command.profile_generation != profile.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "The profile generation changed.",
            ));
        }
        let mut db = connect(profile.storage.directory())?;
        let snapshot = db.transaction().map_err(storage_error)?;
        check_schema(&snapshot)?;
        let key = format!("rufa.operation.v1/{}", command.operation_id);
        let receipt = lookup_receipt(&snapshot, &key)?;
        if let Some(receipt) = &receipt {
            let request_hash = write_request_hash(command, effective_revision)?;
            if receipt.request_hash != request_hash
                || receipt.profile_generation != profile.generation
                || receipt.operation_id != command.operation_id
            {
                return Err(problem(
                    "operation_id_conflict",
                    "operation_id",
                    "Use a new operation ID for changed save inputs.",
                ));
            }
        }
        profile.check_identity()?;
        Ok(receipt)
    }
}

/// Stable mutation inputs. Workspace handles can be resolved to a candidate
/// before dispatch, and the same command can be retried after a restart.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OfflineSaveCommand {
    pub operation_id: String,
    pub profile_generation: String,
    pub source_fit_id: u64,
    pub expected_source_revision: String,
    pub expected_pilot_revision: String,
    pub name: String,
    pub candidate: Fit,
    /// Original Caracal high-slot index at each candidate physical slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caracal_high_order: Option<[u8; 5]>,
    /// Presentation intent is part of durable idempotency identity.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open_after_save: bool,
}

impl OfflineSaveCommand {
    pub(in crate::preview) fn kestrel_cargo(&self) -> bool {
        self.candidate.ship_type_id == KESTREL && !self.candidate.cargo.is_empty()
    }

    pub(in crate::preview) fn check_live_cargo(&self, edited: bool) -> Result<(), Issue> {
        if edited || self.kestrel_cargo() {
            return Err(problem(
                "unsupported_save",
                "candidate",
                "Use a registered offline profile to create the Kestrel copy with loose missiles or cargo edits.",
            ));
        }
        Ok(())
    }
}

/// Only the live coordinator can replace a fit. Bind the operation ID to both
/// the immutable effective base and the saved source and dependency revisions.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LiveReplacement {
    pub command: OfflineSaveCommand,
    pub expected_effective_revision: String,
}

/// Immutable source provenance retained with the candidate's live capture.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReplacementBase {
    pub source_revision: String,
    pub pilot_revision: String,
    pub effective_revision: String,
}

#[derive(Clone, Copy)]
struct ReplacementGuard<'a> {
    expected: &'a str,
    captured: &'a str,
    observed: &'a str,
}

#[derive(Clone, Copy)]
pub(in crate::preview) struct CapturedSaveBase<'a> {
    pub source_revision: &'a str,
    pub pilot_revision: &'a str,
    pub caracal_defaults: bool,
    pub crystal_implant_source: Option<ImplantSource>,
    pub cargo_edits: &'a [crate::preview::profiles::SavedCargoEdit],
}

fn write_request_hash(
    command: &OfflineSaveCommand,
    effective_revision: Option<&str>,
) -> Result<String, Issue> {
    let hash = match effective_revision {
        // Preserve the exact M6 request hash for every existing create receipt.
        None => content_hash(command, "save")?,
        Some(expected) => {
            validate_effective_revision(expected)?;
            content_hash(&("replace", command, expected), "save")?
        }
    };
    Ok(format!("{hash:x}"))
}

pub(in crate::preview) fn validate_effective_revision(revision: &str) -> Result<(), Issue> {
    if revision.len() != 64
        || !revision
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err(problem(
            "invalid_effective_revision",
            "expected_effective_revision",
            "Use the captured effective revision.",
        ));
    }
    Ok(())
}

/// The original commit's exact position and charge pair for UI undo/redo.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct ReplacedCharge {
    pub position: u32,
    pub before_type_id: u32,
    pub after_type_id: u32,
}

/// Only a freshly committed replacement introduces a new desktop undo action.
#[derive(Debug, Serialize)]
pub struct ManagedWrite {
    pub receipt: OfflineSaveReceipt,
    pub newly_committed: bool,
}

/// Durable result from the same transaction as the saved fit.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct OfflineSaveReceipt {
    pub operation_id: String,
    pub profile_generation: String,
    pub request_hash: String,
    pub saved_fit_id: u64,
    pub saved_revision: String,
    pub backup_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_attestation: Option<BackupAttestation>,
    /// Dependencies and verified backup of a fit created directly from a hull.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_fit: Option<new_fit::NewFitAttestation>,
    /// Preserve the requested presentation intent across recovery.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open_after_save: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<ReplacedCharge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed: Option<RenamedFit>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notes_edited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copied_from: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted: Option<DeletedFit>,
    /// Original before and after graph fingerprints for the live wx command.
    /// Kept with the receipt so a lost native reply can finish its enrollment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_revisions: Option<[String; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_step: Option<HistoryStepReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovered_from: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct RenamedFit {
    pub previous_name: String,
    pub name: String,
}

/// The durable receipt with any additional verification scope.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct ScopedSaveReceipt<R = OfflineSaveReceipt> {
    #[serde(flatten)]
    pub(crate) receipt: R,
    /// Verified selector for an offline Crystal Kestrel copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) crystal_implant_source: Option<ImplantSource>,
    /// Read back the saved fit together with its selected combat profiles.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) combat_profiles_selected: bool,
    /// Verified destination of an offline pilot selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) selected_pilot: Option<SelectedPilot>,
}

impl From<OfflineSaveReceipt> for ScopedSaveReceipt {
    fn from(receipt: OfflineSaveReceipt) -> Self {
        Self {
            receipt,
            crystal_implant_source: None,
            combat_profiles_selected: false,
            selected_pilot: None,
        }
    }
}

impl std::ops::Deref for ScopedSaveReceipt {
    type Target = OfflineSaveReceipt;

    fn deref(&self) -> &Self::Target {
        &self.receipt
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct DeletedFit {
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "mcp-preview", derive(schemars::JsonSchema))]
pub struct BackupAttestation {
    pub sha256: String,
    pub source_fit_id: u64,
    pub source_revision: String,
    pub pilot_revision: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SelectiveRestoreCommand {
    pub operation_id: String,
    pub profile_generation: String,
    pub original_operation_id: String,
    pub open_after_save: bool,
}

impl CoordinatedOfflineProfile {
    /// Restore the exact qualified preimage named by a durable attested save receipt.
    pub fn selective_restore(
        &self,
        command: &SelectiveRestoreCommand,
        cancellation: &CancellationToken,
    ) -> Result<OfflineSaveReceipt, Issue> {
        validate_operation_id(&command.operation_id)?;
        validate_operation_id(&command.original_operation_id)?;
        check_cancel(cancellation)?;
        let _lease = acquire_lease(self.storage.directory())?;
        self.check_identity()?;
        if command.profile_generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "The profile generation changed.",
            ));
        }
        let request_hash = format!("{:x}", content_hash(command, "selective_restore")?);
        let key = format!("rufa.operation.v1/{}", command.operation_id);
        let (mut db, backup_source) = write_connection(self.storage.directory())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        let previous = fit_receipt_text(&tx, &key)?;
        if let Some(previous) = previous {
            let prior: OfflineSaveReceipt = serde_json::from_str(&previous).map_err(|_| {
                problem(
                    "operation_id_conflict",
                    "operation_id",
                    "This operation ID belongs to another request.",
                )
            })?;
            if prior.request_hash != request_hash
                || prior.profile_generation != self.generation
                || prior.operation_id != command.operation_id
            {
                return Err(problem(
                    "operation_id_conflict",
                    "operation_id",
                    "Use a new operation ID for changed recovery inputs.",
                ));
            }
            return Ok(prior);
        }
        reject_import_operation_id(&tx, &key)?;
        let original = lookup_scoped_receipt(
            &tx,
            &format!("rufa.operation.v1/{}", command.original_operation_id),
        )?
        .ok_or_else(|| {
            problem(
                "receipt_not_found",
                "original_operation_id",
                "The original save receipt is unavailable.",
            )
        })?;
        if original.operation_id != command.original_operation_id
            || original.profile_generation != self.generation
        {
            return Err(problem(
                "profile_changed",
                "original_operation_id",
                "The original receipt belongs to another generation.",
            ));
        }
        if original.crystal_implant_source.is_some() {
            return Err(problem(
                "unsupported_recovery",
                "original_operation_id",
                "Use recover_save_receipt to verify this Crystal copy. Its preimage is a whole-profile backup.",
            ));
        }
        if original.new_fit.is_some() {
            return Err(problem(
                "unsupported_recovery",
                "original_operation_id",
                "The new-fit backup was taken before the Caracal was created. To restore it, supply its deletion operation ID.",
            ));
        }
        if original.copied_from.is_some() {
            let detail = match scoped_copy_hull(&tx, &original, original.saved_fit_id as i64)? {
                Some(KESTREL) => {
                    "Use recover_save_receipt to verify this Kestrel copy. To restore a deleted Kestrel with loose missiles, supply its deletion operation ID."
                }
                Some(CARACAL) => {
                    "Use recover_save_receipt to verify or present this Caracal copy. To restore a deleted Caracal, supply its deletion operation ID."
                }
                Some(VEXOR) => {
                    "Use recover_save_receipt to verify this Vexor copy. Its preimage is a whole-profile backup."
                }
                _ => {
                    "Selective restoration requires a qualified delete, create or replacement receipt."
                }
            };
            return Err(problem(
                "unsupported_recovery",
                "original_operation_id",
                detail,
            ));
        }
        if original.recovered_from.is_some() {
            return Err(problem(
                "unsupported_recovery",
                "original_operation_id",
                "This operation already restored a fit. Use recover_save_receipt to verify it. For a later deletion, supply the new deletion operation ID.",
            ));
        }
        if original.renamed.is_some()
            || original.notes_edited
            || original.combat_profiles_selected
            || original.selected_pilot.is_some()
            || original.history_step.is_some()
        {
            return Err(problem(
                "unsupported_recovery",
                "original_operation_id",
                "Selective restoration requires a qualified delete, create or replacement receipt.",
            ));
        }
        let attestation = original.backup_attestation.as_ref().ok_or_else(|| {
            problem(
                "unsupported_recovery",
                "original_operation_id",
                "This older receipt has no backup attestation.",
            )
        })?;
        if original.deleted.is_some()
            && (original.saved_fit_id != attestation.source_fit_id
                || original.saved_revision != attestation.source_revision)
        {
            return Err(problem(
                "unsupported_recovery",
                "original_operation_id",
                "The deletion receipt does not attest the deleted preimage.",
            ));
        }
        let fit_id = i64::try_from(attestation.source_fit_id).map_err(storage_error)?;
        if recovery_graph::has_owned_rows(&tx, fit_id)? {
            return Err(problem(
                "target_exists",
                "original_operation_id",
                "The original fit ID already has saved rows.",
            ));
        }
        reject_replacement_links(&tx, fit_id)?;
        let mut held =
            HeldBackup::open(&self.backup_directory, &original.backup_id).map_err(backup_error)?;
        #[cfg(windows)]
        let source = {
            let digest = held
                .sha256(BACKUP_LIMIT_BYTES as u64)
                .map_err(backup_error)?;
            if digest != attestation.sha256 {
                return Err(problem(
                    "backup_unavailable",
                    "backup",
                    "The backup digest differs from its receipt.",
                ));
            }
            open_immutable_backup(held.path())?
        };
        #[cfg(unix)]
        let source = {
            let snapshot = held
                .snapshot(BACKUP_LIMIT_BYTES as u64, &attestation.sha256)
                .map_err(backup_error)?;
            let mut db = Connection::open_in_memory().map_err(backup_error)?;
            db.deserialize("main", snapshot, true)
                .map_err(backup_error)?;
            db
        };
        check_schema(&source)?;
        metadata::check_independent_local_fit(&source, fit_id)?;
        let check: String = source
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .map_err(backup_error)?;
        if check != "ok" {
            return Err(problem(
                "backup_unavailable",
                "backup",
                "The backup failed quick_check.",
            ));
        }
        let settings = ProfileSettings::read(self.storage.directory())?;
        let shape = RecoveryShape::for_saved_fit(&source, fit_id)?;
        if shape != RecoveryShape::Kestrel
            && (original.deleted.is_none() || original.replacement.is_some())
        {
            return Err(problem(
                "unsupported_recovery",
                "original_operation_id",
                "This fit requires the attested receipt from deleting that exact fit.",
            ));
        }
        let loaded = shape.read(&source, fit_id, "unsupported_recovery")?;
        if shape != RecoveryShape::Kestrel
            && original
                .deleted
                .as_ref()
                .is_some_and(|deleted| deleted.name != loaded.title)
        {
            return Err(problem(
                "unsupported_recovery",
                "original_operation_id",
                "The deleted fit name differs from the attested preimage.",
            ));
        }
        let (revision, pilot_revision) =
            saved_revisions(attestation.source_fit_id, &loaded, &settings)?;
        if revision != attestation.source_revision || pilot_revision != attestation.pilot_revision {
            return Err(problem(
                "source_conflict",
                "profile.settings",
                "The backed-up fit or current settings differ from the original preimage.",
            ));
        }
        if shape.is_kestrel()
            && !supported_captured_pilot(
                &loaded.pilot,
                loaded.pilot.skill_levels.keys().copied(),
                &[4],
            )
        {
            return Err(problem(
                "unsupported_pilot",
                "backup",
                "The backed-up pilot is outside the qualified scope.",
            ));
        }
        if shape.is_kestrel() {
            check_captured_fit(&loaded.fit).map_err(Issue::from)?;
        }
        let pilot_id = i64::try_from(loaded.pilot_id).map_err(storage_error)?;
        let linked_account: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM ssoCharacterMap WHERE characterID=?1)",
                [pilot_id],
                |row| row.get(0),
            )
            .map_err(storage_error)?;
        if linked_account {
            return Err(problem(
                "dependency_conflict",
                "fit.pilot",
                "Restore requires the current pilot to have no account association.",
            ));
        }
        if pilot_raw_revision(&tx, pilot_id)? != loaded.raw_pilot_revision {
            return Err(problem(
                "pilot_conflict",
                "pilot",
                "The current pilot differs from the backed-up pilot.",
            ));
        }
        shape.reject_triggers(&tx, "unsupported_recovery")?;
        let rows = shape.load_rows(&source, &tx, fit_id, &loaded)?;
        let (backup_id, _, staged_backup) = shape.stage_backup(
            self,
            &backup_source,
            BackupGuard::Absent(fit_id, pilot_id, &loaded.raw_pilot_revision),
            &settings,
            cancellation,
        )?;
        check_cancel(cancellation)?;
        let before_write = tx.total_changes();
        rows.insert(&tx)?;
        let written = shape.read(&tx, fit_id, "unsupported_recovery")?;
        let (observed, observed_pilot) =
            saved_revisions(attestation.source_fit_id, &written, &settings)?;
        if observed != revision || observed_pilot != pilot_revision {
            return Err(problem(
                "save_failed",
                "backup",
                "The restored graph differs from its attested preimage.",
            ));
        }
        let receipt = OfflineSaveReceipt {
            operation_id: command.operation_id.clone(),
            profile_generation: self.generation.clone(),
            request_hash,
            saved_fit_id: attestation.source_fit_id,
            saved_revision: revision,
            backup_id,
            backup_attestation: None,
            open_after_save: command.open_after_save,
            replacement: None,
            renamed: None,
            notes_edited: false,
            copied_from: None,
            deleted: None,
            undo_revisions: None,
            history_step: None,
            recovered_from: Some(command.original_operation_id.clone()),
            new_fit: None,
        };
        self.stage_fit_receipt(&tx, &key, &receipt, &settings, cancellation)?;
        if tx.total_changes().checked_sub(before_write) != Some(shape.row_count(&loaded) + 1) {
            return Err(problem(
                "unexpected_fit_changes",
                "backup",
                "Recovery changed rows outside the restored fit graph and receipt. It was rolled back.",
            ));
        }
        let (tx, backup) = recovery_graph::publish_backup(tx, staged_backup, cancellation)?;
        let committed = tx.commit();
        if shape != RecoveryShape::Kestrel {
            recovery_graph::finish_backup(backup, check_commit(committed, &db))?;
        } else {
            committed.map_err(unknown_outcome)?;
        }
        let mut fresh = connect(self.storage.directory()).map_err(unknown_outcome_issue)?;
        let snapshot = fresh.transaction().map_err(unknown_outcome)?;
        let value: String = snapshot
            .query_row(
                "SELECT fieldValue FROM miscdata WHERE fieldName=?1",
                [&key],
                |r| r.get(0),
            )
            .map_err(unknown_outcome)?;
        let observed_receipt: OfflineSaveReceipt =
            serde_json::from_str(&value).map_err(unknown_outcome)?;
        let fresh_fit = shape
            .read(&snapshot, fit_id, "unsupported_recovery")
            .map_err(unknown_outcome_issue)?;
        let (fresh_revision, fresh_pilot) =
            saved_revisions(attestation.source_fit_id, &fresh_fit, &settings)
                .map_err(unknown_outcome_issue)?;
        if observed_receipt != receipt
            || fresh_revision != receipt.saved_revision
            || fresh_pilot != pilot_revision
        {
            return Err(unknown_outcome(
                "Fresh reader could not verify restored graph and receipt.",
            ));
        }
        Ok(receipt)
    }
    /// Open an explicitly managed deployment. Keep the backup directory
    /// outside the profile in a provisioned current-user-only location.
    pub fn open(profile: &Path, backup_directory: &Path) -> Result<Self, Issue> {
        if !profile.is_absolute() || !backup_directory.is_absolute() {
            return Err(problem(
                "unmanaged_profile",
                "profile",
                "Use absolute managed directories.",
            ));
        }
        #[cfg(unix)]
        {
            crate::unix_files::directory(profile).map_err(storage_error)?;
            database_generation(profile)?;
            ManagedBackup::validate_root(backup_directory).map_err(backup_error)?;
        }
        let directory = ProfileStorage::resolve(profile)?;
        let backup_directory = backup_directory.canonicalize().map_err(backup_error)?;
        if backup_directory.starts_with(&directory) || directory.starts_with(&backup_directory) {
            return Err(problem(
                "backup_unavailable",
                "backup",
                "Use a separate private backup directory.",
            ));
        }
        // The cooperating launcher or provisioner establishes a persistent lease file.
        drop(open_lease(&directory.join(LEASE_NAME))?);
        let generation = database_generation(&directory)?;
        check_offline_schema(&directory, &backup_directory, &generation)?;
        Ok(Self {
            storage: ProfileStorage { directory },
            generation,
            backup_directory,
        })
    }

    /// File identity for the exact saved-data generation in this profile.
    pub fn generation(&self) -> &str {
        &self.generation
    }

    pub fn create(
        &self,
        command: &OfflineSaveCommand,
        cancellation: &CancellationToken,
    ) -> Result<OfflineSaveReceipt, Issue> {
        check_cancel(cancellation)?;
        let lease = acquire_lease(self.storage.directory())?;
        self.write_under_lease(command, None, None, cancellation, &lease)
            .map(|write| write.receipt)
    }

    /// Validate a candidate's captured provenance after receipt lookup, under the same lease.
    pub fn create_captured(
        &self,
        command: &OfflineSaveCommand,
        captured_source_revision: &str,
        captured_pilot_revision: &str,
        cancellation: &CancellationToken,
    ) -> Result<OfflineSaveReceipt, Issue> {
        self.create_captured_scoped(
            command,
            CapturedSaveBase {
                caracal_defaults: true,
                source_revision: captured_source_revision,
                pilot_revision: captured_pilot_revision,
                crystal_implant_source: None,
                cargo_edits: &[],
            },
            cancellation,
        )
    }

    pub(in crate::preview) fn create_captured_scoped(
        &self,
        command: &OfflineSaveCommand,
        captured: CapturedSaveBase<'_>,
        cancellation: &CancellationToken,
    ) -> Result<OfflineSaveReceipt, Issue> {
        check_cancel(cancellation)?;
        let lease = acquire_lease(self.storage.directory())?;
        self.write_under_lease(command, Some(captured), None, cancellation, &lease)
            .map(|write| write.receipt)
    }

    fn write_under_lease(
        &self,
        command: &OfflineSaveCommand,
        captured: Option<CapturedSaveBase<'_>>,
        replacement: Option<ReplacementGuard<'_>>,
        cancellation: &CancellationToken,
        _lease: &File,
    ) -> Result<ManagedWrite, Issue> {
        let crystal = captured.and_then(|base| base.crystal_implant_source);
        let source_fit_id = validate_command(command, replacement.is_some(), crystal)?;
        let hull = command.candidate.ship_type_id;
        let cargo_edits = captured.map_or(&[][..], |base| base.cargo_edits);
        if !cargo_edits.is_empty() {
            launcher_copy::check_cargo_edits(
                cargo_edits,
                hull,
                crystal.is_some() || replacement.is_some(),
            )?;
        }
        // Removing the last stack still requires a cargo-aware source and preimage.
        let launcher = hull == CARACAL || command.kestrel_cargo() || !cargo_edits.is_empty();
        let scoped_copy = crystal.is_some() || hull == VEXOR || launcher;
        if scoped_copy && captured.is_none() {
            return Err(problem(
                "unsupported_save",
                "candidate",
                "Use save_fit with a committed capture and its workspace candidate.",
            ));
        }
        let request_hash = if let Some(source) = crystal {
            format!(
                "{:x}",
                content_hash(&("crystal_copy", command, source), "save")?
            )
        } else if !cargo_edits.is_empty() {
            format!(
                "{:x}",
                content_hash(&("cargo_edits", command, cargo_edits), "save")?
            )
        } else {
            write_request_hash(command, replacement.map(|guard| guard.expected))?
        };
        let key = format!("rufa.operation.v1/{}", command.operation_id);
        check_cancel(cancellation)?;
        let profile = self.storage.directory();
        self.check_identity()?;
        if command.profile_generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "The command refers to a different profile generation.",
            ));
        }
        let (mut db, backup_source) = write_connection(profile)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_cancel(cancellation)?;
        if let Some(previous) = lookup_scoped_receipt(&tx, &key)? {
            if previous.request_hash != request_hash
                || previous.operation_id != command.operation_id
                || previous.profile_generation != self.generation
                || previous.crystal_implant_source != crystal
            {
                return Err(problem(
                    "operation_id_conflict",
                    "operation_id",
                    "Use a new operation ID for changed save inputs.",
                ));
            }
            return Ok(ManagedWrite {
                receipt: previous.receipt,
                newly_committed: false,
            });
        }
        if let Some(captured) = captured {
            if command.expected_source_revision != captured.source_revision {
                return Err(problem(
                    "source_conflict",
                    "expected_source_revision",
                    "The candidate was captured from a different source revision.",
                ));
            }
            if command.expected_pilot_revision != captured.pilot_revision {
                return Err(problem(
                    "pilot_conflict",
                    "expected_pilot_revision",
                    "The candidate was captured from a different pilot revision.",
                ));
            }
        }
        if let Some(base) = captured.filter(|_| scoped_copy) {
            let sources = SaveSources {
                tx: &tx,
                backup_source: &backup_source,
            };
            let (receipt, backup) = if let Some(source) = crystal {
                self.stage_crystal_copy(
                    sources,
                    command,
                    source_fit_id,
                    source,
                    (&key, request_hash),
                    cancellation,
                )?
            } else if launcher {
                self.stage_launcher_copy(
                    sources,
                    command,
                    source_fit_id,
                    (&key, request_hash),
                    base,
                    cancellation,
                )?
            } else {
                self.stage_vexor_copy(
                    sources,
                    command,
                    source_fit_id,
                    &key,
                    request_hash,
                    cancellation,
                )?
            };
            let (tx, backup) = recovery_graph::publish_backup(tx, Some(backup), cancellation)?;
            recovery_graph::finish_backup(backup, check_commit(tx.commit(), &db))?;
            let observed = verify_offline_save_scoped(profile, &command.operation_id)
                .map_err(unknown_outcome_issue)?;
            if observed.receipt != receipt || observed.crystal_implant_source != crystal {
                return Err(unknown_outcome(
                    "The fresh reader could not confirm the committed copy receipt.",
                ));
            }
            return Ok(ManagedWrite {
                receipt,
                newly_committed: true,
            });
        }
        if let Some(guard) = replacement {
            if guard.captured != guard.expected {
                return Err(problem(
                    "effective_conflict",
                    "expected_effective_revision",
                    "The candidate was captured from a different effective revision.",
                ));
            }
            reject_replacement_links(&tx, source_fit_id)
                .map_err(|issue| with_conflict(issue, command, Some(guard), &tx, None))?;
        }
        let settings = ProfileSettings::read(profile)?;
        let loaded = super::read_versioned_fit(
            &tx,
            source_fit_id,
            super::FitRead::Fit,
            replacement.is_some(),
        )?;
        let (fit_revision, pilot_revision) =
            saved_revisions(command.source_fit_id, &loaded, &settings)?;
        if pilot_revision != command.expected_pilot_revision {
            return Err(with_conflict(
                problem(
                    "pilot_conflict",
                    "expected_pilot_revision",
                    "The persisted pilot revision changed.",
                ),
                command,
                replacement,
                &tx,
                Some((&fit_revision, &pilot_revision)),
            ));
        }
        if fit_revision != command.expected_source_revision {
            return Err(with_conflict(
                problem(
                    "source_conflict",
                    "expected_source_revision",
                    "The persisted fit or settings revision changed.",
                ),
                command,
                replacement,
                &tx,
                Some((&fit_revision, &pilot_revision)),
            ));
        }
        if let Some(guard) = replacement
            && guard.observed != guard.expected
        {
            return Err(with_conflict(
                problem(
                    "effective_conflict",
                    "expected_effective_revision",
                    "The active fit, pilot or settings changed since capture.",
                ),
                command,
                replacement,
                &tx,
                Some((&fit_revision, &pilot_revision)),
            ));
        }
        check_kestrel_save_pilot(&loaded)?;
        let (before, after) =
            verify_candidate(&loaded.fit, &command.candidate, replacement.is_some())?;
        let charge = if replacement.is_some() {
            if command.name != loaded.title {
                return Err(problem(
                    "unsupported_replace",
                    "name",
                    "Keep the existing fit name when replacing its first launcher charge.",
                ));
            }
            Some(replacement_charge(&tx, source_fit_id, before, after)?)
        } else {
            saved_fit::reject_standalone_triggers(&tx, "unsupported_save")?;
            // The admitted ten modules fill the low, medium and high racks.
            // Missing empty rigs may be displayed but cannot be copied as saved rows.
            if loaded.module_positions.export_order(crate::Slot::Rig, 2).0 == u8::MAX {
                return Err(problem(
                    "unsupported_save",
                    "candidate",
                    "The source must have all 13 ordered module and empty slot rows.",
                ));
            }
            None
        };
        let before_history = undo_fit_revision(command.source_fit_id, &loaded, &settings)?;
        let (backup_id, backup_attestation) = self.backup(
            &backup_source,
            BackupGuard::Existing {
                source: source_fit_id,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            },
            &settings,
            cancellation,
        )?;
        check_cancel(cancellation)?;
        let before_write = tx.total_changes();
        let (saved, edit) = if let Some(change) = &charge {
            (source_fit_id, change.clone())
        } else {
            let saved = saved_fit::insert_copy(
                &tx,
                source_fit_id,
                &command.name,
                recovery_graph::KESTREL_MODULE_ROWS,
                None,
            )?;
            let (position, _, _) = loaded.module_positions.export_order(crate::Slot::High, 0);
            (
                saved,
                ReplacedCharge {
                    position: u32::from(position),
                    before_type_id: before,
                    after_type_id: after,
                },
            )
        };
        replace_charge(&tx, saved, &edit)?;
        let saved_fit_id = u64::try_from(saved).map_err(storage_error)?;
        let written =
            super::read_versioned_fit(&tx, saved, super::FitRead::Fit, replacement.is_some())?;
        if written.title != command.name
            || written.pilot_id != loaded.pilot_id
            || written.notes.as_ref().ok() != loaded.notes.as_ref().ok()
            || content_hash(&written.fit, "saved_fit")?
                != content_hash(&command.candidate, "candidate")?
        {
            return Err(problem(
                "save_failed",
                "candidate",
                "The copied fit graph differs from the candidate.",
            ));
        }
        let (saved_revision, _) = saved_revisions(saved_fit_id, &written, &settings)?;
        let undo_history = before_history
            .zip(undo_fit_revision(saved_fit_id, &written, &settings)?)
            .map(|(before, after)| [before, after]);
        let receipt = OfflineSaveReceipt {
            operation_id: command.operation_id.clone(),
            profile_generation: self.generation.clone(),
            request_hash,
            saved_fit_id,
            saved_revision,
            backup_id,
            backup_attestation,
            open_after_save: command.open_after_save,
            replacement: charge,
            renamed: None,
            notes_edited: false,
            copied_from: None,
            deleted: None,
            undo_revisions: undo_history,
            history_step: None,
            recovered_from: None,
            new_fit: None,
        };
        self.stage_fit_receipt(&tx, &key, &receipt, &settings, cancellation)?;
        // One new fit, its modules, the launcher and fit date edits, and one receipt.
        if replacement.is_none()
            && tx.total_changes().checked_sub(before_write)
                != Some(recovery_graph::KESTREL_MODULE_ROWS as u64 + 4)
        {
            return Err(problem(
                "save_failed",
                "candidate",
                "The copy changed rows outside the new fit, its modules and receipt.",
            ));
        }
        check_commit(tx.commit(), &db)?;
        // Model a lost acknowledgement after the durable transaction, only in the focused test.
        #[cfg(test)]
        if command.operation_id == "test-injected-postcommit-unknown" {
            return Err(unknown_outcome("injected post-commit read failure"));
        }
        let mut reader = connect(profile).map_err(unknown_outcome_issue)?;
        let snapshot = reader.transaction().map_err(unknown_outcome)?;
        if lookup_receipt(&snapshot, &key)
            .map_err(unknown_outcome_issue)?
            .as_ref()
            != Some(&receipt)
        {
            return Err(unknown_outcome(
                "The fresh reader could not confirm the receipt.",
            ));
        }
        let written = read_fit_with_revisions(&snapshot, saved).map_err(unknown_outcome_issue)?;
        let (observed, _) =
            saved_revisions(saved_fit_id, &written, &settings).map_err(unknown_outcome_issue)?;
        if observed != receipt.saved_revision {
            return Err(unknown_outcome(
                "The fresh reader observed a different saved revision.",
            ));
        }
        Ok(ManagedWrite {
            receipt,
            newly_committed: true,
        })
    }

    fn stage_fit_receipt(
        &self,
        tx: &Connection,
        key: &str,
        receipt: &OfflineSaveReceipt,
        settings: &ProfileSettings,
        cancellation: &CancellationToken,
    ) -> Result<(), Issue> {
        self.stage_scoped_fit_receipt(
            tx,
            key,
            ScopedSaveReceipt {
                receipt,
                crystal_implant_source: None,
                combat_profiles_selected: false,
                selected_pilot: None,
            },
            settings,
            cancellation,
        )
    }

    fn stage_scoped_fit_receipt(
        &self,
        tx: &Connection,
        key: &str,
        scoped: ScopedSaveReceipt<&OfflineSaveReceipt>,
        settings: &ProfileSettings,
        cancellation: &CancellationToken,
    ) -> Result<(), Issue> {
        let record = serde_json::to_string(&scoped).map_err(storage_error)?;
        check_receipt_size(&record)?;
        #[cfg(test)]
        super::managed_save_tests::limit_next_receipt(tx, record.len());
        let receipt = scoped.receipt;
        // A custom REPLACE policy could otherwise displace unrelated data;
        // SQLite excludes such implicit deletions from total_changes().
        tx.execute(
            "INSERT OR ABORT INTO miscdata (fieldName, fieldValue) VALUES (?1, ?2)",
            params![key, record],
        )
        .map_err(|error| {
            if receipt.renamed.is_some() {
                metadata::write_error(error, "operation_id", "rename")
            } else if receipt.notes_edited {
                metadata::write_error(error, "operation_id", "notes edit")
            } else if scoped.combat_profiles_selected {
                metadata::write_error(error, "operation_id", "combat profile selection")
            } else if scoped.selected_pilot.is_some() {
                metadata::write_error(error, "operation_id", "pilot selection")
            } else {
                storage_error(error)
            }
        })?;
        self.check_identity()?;
        let directory = self.storage.directory();
        let current = if scoped.selected_pilot.is_some() {
            pilot_selection::read_settings(directory)?
        } else {
            ProfileSettings::read(directory)?
        };
        if &current != settings {
            return Err(problem(
                "source_conflict",
                "profile.settings",
                "The profile settings changed during save.",
            ));
        }
        check_cancel(cancellation)
    }

    pub(in crate::preview) fn check_identity(&self) -> Result<(), Issue> {
        if database_generation(self.storage.directory())? != self.generation {
            return Err(problem(
                "profile_changed",
                "profile",
                "The database generation changed. Reopen the managed deployment before saving.",
            ));
        }
        Ok(())
    }

    fn backup(
        &self,
        source: &BackupSource,
        guard: BackupGuard<'_>,
        settings: &ProfileSettings,
        cancellation: &CancellationToken,
    ) -> Result<(String, Option<BackupAttestation>), Issue> {
        let (id, attestation, file) = self.prepare_backup(source, guard, settings, cancellation)?;
        file.publish().map_err(backup_error)?;
        Ok((id, attestation))
    }

    fn prepare_checked_backup(
        &self,
        source: &BackupSource,
        cancellation: &CancellationToken,
    ) -> Result<(String, Connection, ManagedBackup), Issue> {
        let pages: i64 = source
            .0
            .query_row("PRAGMA page_count", [], |row| row.get(0))
            .map_err(backup_error)?;
        let page_size: i64 = source
            .0
            .query_row("PRAGMA page_size", [], |row| row.get(0))
            .map_err(backup_error)?;
        if pages.saturating_mul(page_size) > BACKUP_LIMIT_BYTES {
            return Err(problem(
                "resource_limit",
                "backup",
                "This save supports databases up to 128 MiB.",
            ));
        }
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(backup_error)?
            .as_nanos();
        let id = format!("rufa-{}-{timestamp}.db", std::process::id());
        // The stage holds the backup-root lock while checking its capacity.
        let file =
            ManagedBackup::create(&self.backup_directory, OsStr::new(&id)).map_err(backup_error)?;
        let mut count = 0;
        for (index, entry) in std::fs::read_dir(&self.backup_directory)
            .map_err(backup_error)?
            .enumerate()
        {
            if index >= BACKUP_SCAN_LIMIT {
                return Err(problem(
                    "resource_limit",
                    "backup",
                    "The private backup root has more than 256 entries.",
                ));
            }
            let entry = entry.map_err(backup_error)?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("rufa-")
                && !name.starts_with(UPGRADE_BACKUP_PREFIX)
                && name.ends_with(".db")
            {
                count += 1;
                if count >= BACKUP_LIMIT_FILES {
                    return Err(problem(
                        "resource_limit",
                        "backup",
                        "The backup directory has eight Rufa copies. Keep a verified recovery copy when you free space.",
                    ));
                }
            }
        }
        source.copy_to(&file, Some(cancellation))?;
        let backup_db = open_immutable_backup(file.path())?;
        check_schema(&backup_db)?;
        let check: String = backup_db
            .query_row("PRAGMA quick_check", [], |row| row.get(0))
            .map_err(backup_error)?;
        if check != "ok" {
            return Err(problem(
                "backup_unavailable",
                "backup",
                "The pre-write backup failed SQLite quick_check.",
            ));
        }
        check_cancel(cancellation)?;
        Ok((id, backup_db, file))
    }

    fn attest_library_backup(
        &self,
        source: &BackupSource,
        cancellation: &CancellationToken,
        verify: impl FnOnce(&Connection) -> Result<(), Issue>,
    ) -> Result<(String, String, ManagedBackup), Issue> {
        let (id, db, mut file) = self.prepare_checked_backup(source, cancellation)?;
        verify(&db)?;
        db.close().map_err(|(_, error)| backup_error(error))?;
        let sha256 = file
            .sha256(BACKUP_LIMIT_BYTES as u64)
            .map_err(backup_error)?;
        Ok((id, sha256, file))
    }

    fn prepare_backup(
        &self,
        source: &BackupSource,
        guard: BackupGuard<'_>,
        settings: &ProfileSettings,
        cancellation: &CancellationToken,
    ) -> Result<(String, Option<BackupAttestation>, ManagedBackup), Issue> {
        let (id, backup_db, mut file) = self.prepare_checked_backup(source, cancellation)?;
        let attested = match guard {
            BackupGuard::Existing {
                source,
                fit_revision,
                pilot_revision,
            }
            | BackupGuard::Recovery {
                source,
                fit_revision,
                pilot_revision,
                ..
            }
            | BackupGuard::LauncherCopy {
                source,
                fit_revision,
                pilot_revision,
                ..
            }
            | BackupGuard::Vexor {
                source,
                fit_revision,
                pilot_revision,
            }
            | BackupGuard::Crystal {
                source,
                fit_revision,
                pilot_revision,
            }
            | BackupGuard::CombatSelections {
                source,
                fit_revision,
                pilot_revision,
            }
            | BackupGuard::PilotSelection {
                source,
                fit_revision,
                pilot_revision,
                ..
            } => {
                let loaded = match guard {
                    BackupGuard::Recovery { shape, .. } => {
                        shape.read(&backup_db, source, "backup_unavailable")?
                    }
                    BackupGuard::LauncherCopy { hull, .. } => {
                        launcher_copy::read(&backup_db, source, hull)?
                    }
                    BackupGuard::Vexor { .. } => vexor_copy::read(&backup_db, source)?,
                    BackupGuard::Crystal { .. } => crystal_copy::read(&backup_db, source)?,
                    BackupGuard::CombatSelections { .. } => {
                        combat_selections::read_fit(&backup_db, source)?
                    }
                    BackupGuard::PilotSelection { selected, .. } => {
                        metadata::check_independent_local_fit(&backup_db, source)?;
                        if !selected.has_expected_revision(&backup_db)? {
                            return Err(backup_error(
                                "The pre-write backup does not match the selected pilot's revision.",
                            ));
                        }
                        pilot_selection::read_fit(&backup_db, source)?
                    }
                    _ => read_fit_with_revisions(&backup_db, source)?,
                };
                let (revision, pilot) = saved_revisions(source as u64, &loaded, settings)?;
                if revision != fit_revision || pilot != pilot_revision {
                    return Err(problem(
                        "backup_unavailable",
                        "backup",
                        "The backup does not contain the expected source and pilot revisions.",
                    ));
                }
                Some((source as u64, revision, pilot))
            }
            BackupGuard::Absent(source, pilot_id, pilot_raw) => {
                let exists = recovery_graph::has_owned_rows(&backup_db, source)?;
                let observed = pilot_raw_revision(&backup_db, pilot_id)?;
                if exists || observed != pilot_raw {
                    return Err(problem(
                        "backup_unavailable",
                        "backup",
                        "The pre-recovery backup does not match the target and pilot state.",
                    ));
                }
                None
            }
            BackupGuard::NewFit {
                pilot_id,
                pilot_revision,
            } => {
                if new_fit::read_pilot(&backup_db)? != (pilot_id, pilot_revision.to_owned()) {
                    return Err(problem(
                        "backup_unavailable",
                        "backup",
                        "The pre-write backup does not match the expected All 5 pilot.",
                    ));
                }
                None
            }
        };
        backup_db
            .close()
            .map_err(|(_, error)| backup_error(error))?;
        let attestation = if let Some((source_fit_id, source_revision, pilot_revision)) = attested {
            check_cancel(cancellation)?;
            // Hash the verified staging file under the same private root lock.
            let sha256 = file
                .sha256(BACKUP_LIMIT_BYTES as u64)
                .map_err(backup_error)?;
            Some(BackupAttestation {
                sha256,
                source_fit_id,
                source_revision,
                pilot_revision,
            })
        } else {
            None
        };
        check_cancel(cancellation)?;
        Ok((id, attestation, file))
    }
}

enum BackupGuard<'a> {
    Existing {
        source: i64,
        fit_revision: &'a str,
        pilot_revision: &'a str,
    },
    Recovery {
        shape: RecoveryShape,
        source: i64,
        fit_revision: &'a str,
        pilot_revision: &'a str,
    },
    LauncherCopy {
        hull: crate::TypeId,
        source: i64,
        fit_revision: &'a str,
        pilot_revision: &'a str,
    },
    Vexor {
        source: i64,
        fit_revision: &'a str,
        pilot_revision: &'a str,
    },
    Crystal {
        source: i64,
        fit_revision: &'a str,
        pilot_revision: &'a str,
    },
    CombatSelections {
        source: i64,
        fit_revision: &'a str,
        pilot_revision: &'a str,
    },
    PilotSelection {
        source: i64,
        fit_revision: &'a str,
        pilot_revision: &'a str,
        selected: &'a SelectedPilot,
    },
    Absent(i64, i64, &'a str),
    NewFit {
        pilot_id: u64,
        pilot_revision: &'a str,
    },
}

// The protected handle makes the database immutable for this reader. Ignore
// sidecar files, which are not included in the attested main-file digest.
#[cfg(unix)]
pub(super) fn open_immutable_backup(path: &Path) -> Result<Connection, Issue> {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file:");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri.push_str("?immutable=1&mode=ro");
    Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(backup_error)
}

#[cfg(windows)]
pub(super) fn open_immutable_backup(path: &Path) -> Result<Connection, Issue> {
    let text = path
        .to_str()
        .ok_or_else(|| backup_error("Backup path is not Unicode."))?;
    let text = text
        .strip_prefix(r"\\?\")
        .unwrap_or(text)
        .replace('/', "\\");
    if !matches!(text.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic()) {
        return Err(backup_error("Backup requires a local drive path."));
    }
    // Keep the Win32 extended-length prefix after SQLite decodes the URI.
    // The question mark must stay escaped so it cannot start URI parameters.
    let mut uri = String::from("file:///%5C%5C%3F%5C");
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'-' | b'_' | b'.' | b'~') {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri.push_str("?immutable=1&mode=ro");
    // A published backup name can be longer than its verified stage name.
    // Use the bundled Windows VFS that supports both paths.
    Connection::open_with_flags_and_vfs(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        "win32-longpath",
    )
    .map_err(backup_error)
}

fn pilot_raw_revision(db: &Connection, id: i64) -> Result<String, Issue> {
    super::raw_rows_revision(
        db,
        id,
        &[
            "SELECT * FROM characters WHERE ID=?1 ORDER BY ID",
            "SELECT * FROM characterSkills WHERE characterID=?1 ORDER BY itemID",
        ],
    )
}

// A committed-only attachment must never recover a journal. An explicitly
// managed restart may ask SQLite to do so under the same lease as a save.
fn check_offline_schema(profile: &Path, backup: &Path, generation: &str) -> Result<(), Issue> {
    use rusqlite::ffi::{SQLITE_READONLY_RECOVERY, SQLITE_READONLY_ROLLBACK};

    let version = super::schema_version(&connect(profile)?);
    match version {
        Ok(version) => super::check_version(version),
        Err(rusqlite::Error::SqliteFailure(error, _))
            if matches!(
                error.extended_code,
                SQLITE_READONLY_ROLLBACK | SQLITE_READONLY_RECOVERY
            ) =>
        {
            let _lease = acquire_lease(profile)?;
            ensure_profile_generation(profile, generation)?;
            ManagedBackup::validate_root(backup).map_err(backup_error)?;
            let db = Connection::open_with_flags(profile.join("saveddata.db"), read_write_flags())
                .map_err(storage_error)?;
            db.busy_timeout(Duration::from_millis(100))
                .map_err(storage_error)?;
            check_schema(&db)?;
            ensure_profile_generation(profile, generation)
        }
        Err(error) => Err(super::db_error(error)),
    }
}

fn prepare_live_schema(
    profile: &Path,
    backup_directory: &Path,
    generation: &str,
    registered: &str,
) -> Result<(), Issue> {
    ensure_profile_generation(profile, generation)?;
    let mut db = Connection::open_with_flags(profile.join("saveddata.db"), read_write_flags())
        .map_err(storage_error)?;
    db.busy_timeout(Duration::from_millis(100))
        .map_err(storage_error)?;
    let source = BackupSource(connect(profile)?);
    // A write reservation prevents noncooperating SQLite writers from changing
    // the committed snapshot before its backup is verified and published.
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(begin_error)?;
    ensure_profile_generation(profile, generation)?;
    let schema: i64 = tx
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(storage_error)?;
    match schema {
        51 if registered != generation => return Err(changed_registration()),
        51 => return tx.rollback().map_err(storage_error),
        50 if registered != predecessor_generation(generation)? => {
            return Err(changed_registration());
        }
        50 => {}
        _ => {
            return Err(problem(
                "unsupported_profile_schema",
                "profile",
                format!(
                    "Managed Pyfa startup supports schema 50 for upgrade and schema 51; found {schema}."
                ),
            ));
        }
    }
    let pages: i64 = tx
        .query_row("PRAGMA page_count", [], |r| r.get(0))
        .map_err(backup_error)?;
    let page_size: i64 = tx
        .query_row("PRAGMA page_size", [], |r| r.get(0))
        .map_err(backup_error)?;
    if pages.saturating_mul(page_size) > BACKUP_LIMIT_BYTES {
        return Err(problem(
            "resource_limit",
            "backup",
            "Pre-upgrade backup supports databases up to 128 MiB.",
        ));
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(backup_error)?
        .as_nanos();
    // The protected filename records operation, schema transition, profile generation, and capture time.
    let id = format!("{UPGRADE_BACKUP_PREFIX}{registered}-{timestamp}.db");
    let file = ManagedBackup::create(backup_directory, OsStr::new(&id)).map_err(backup_error)?;
    let mut count = 0usize;
    for (index, entry) in std::fs::read_dir(backup_directory)
        .map_err(backup_error)?
        .enumerate()
    {
        if index >= BACKUP_SCAN_LIMIT {
            return Err(problem(
                "resource_limit",
                "backup",
                "The private backup root has more than 256 entries.",
            ));
        }
        let name = entry.map_err(backup_error)?.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(UPGRADE_BACKUP_PREFIX) && name.ends_with(".db") {
            count += 1;
            if count >= UPGRADE_BACKUP_LIMIT_FILES {
                return Err(problem(
                    "resource_limit",
                    "backup",
                    "The private root has four pre-upgrade copies; retain a verified copy when freeing space.",
                ));
            }
        }
    }
    source.copy_to(&file, None)?;
    let saved = Connection::open_with_flags(file.path(), OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(backup_error)?;
    let backup_schema: i64 = saved
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(backup_error)?;
    let check: String = saved
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(backup_error)?;
    if backup_schema != 50 || check != "ok" {
        return Err(problem(
            "backup_unavailable",
            "backup",
            "The pre-upgrade copy failed schema or SQLite integrity verification.",
        ));
    }
    saved.close().map_err(|(_, error)| backup_error(error))?;
    if database_generation(profile)? != generation {
        return Err(problem(
            "profile_changed",
            "profile_generation",
            "The profile changed during the pre-upgrade backup.",
        ));
    }
    file.publish().map_err(backup_error)?;
    tx.rollback().map_err(storage_error)?;
    Ok(())
}

fn ensure_profile_generation(profile: &Path, expected: &str) -> Result<(), Issue> {
    if database_generation(profile)? != expected {
        return Err(problem(
            "profile_changed",
            "profile_generation",
            "The profile database generation differs from the operator registration.",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn database_generation(profile: &Path) -> Result<String, Issue> {
    use crate::{preview::profiles::DatabaseIdentity, unix_files};
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    // stat only, including when called from within the write reservation.
    let data = std::fs::symlink_metadata(profile.join("saveddata.db")).map_err(storage_error)?;
    if !data.is_file() || data.nlink() != 1 || data.mode() & 0o022 != 0 || !unix_files::owner(&data)
    {
        return Err(problem(
            "unmanaged_profile",
            "profile",
            "Use a regular saveddata.db owned by the current user, with one link and no other writers.",
        ));
    }
    let identity = (
        profile.as_os_str().as_bytes(),
        DatabaseIdentity::from_metadata(&data),
    );
    Ok(format!(
        "{:x}",
        content_hash(&identity, "profile_generation")?
    ))
}

#[cfg(windows)]
fn database_generation(profile: &Path) -> Result<String, Issue> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(profile.join("saveddata.db"))
        .map_err(storage_error)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file is open for the duration of this call, and info is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(storage_error(std::io::Error::last_os_error()));
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || info.nNumberOfLinks != 1 {
        return Err(problem(
            "unmanaged_profile",
            "profile",
            "Use a regular saveddata.db with one directory entry.",
        ));
    }
    let path: Vec<_> = profile.as_os_str().encode_wide().collect();
    let identity = (
        path,
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    );
    Ok(format!(
        "{:x}",
        content_hash(&identity, "profile_generation")?
    ))
}

/// Recover the durable receipt even if the saved fit was edited after commit.
#[cfg(test)]
pub fn read_offline_receipt(
    profile: &Path,
    operation_id: &str,
) -> Result<OfflineSaveReceipt, Issue> {
    read_scoped_offline_receipt(profile, operation_id).map(|scoped| scoped.receipt)
}

pub(in crate::preview) fn read_scoped_offline_receipt(
    profile: &Path,
    operation_id: &str,
) -> Result<ScopedSaveReceipt, Issue> {
    validate_operation_id(operation_id)?;
    if !profile.is_absolute() {
        return Err(problem(
            "relative_profile_path",
            "profile",
            "Use the absolute save directory.",
        ));
    }
    let storage = ProfileStorage::open(profile)?;
    let profile = storage.directory();
    let generation = database_generation(profile)?;
    let mut reader = connect(profile)?;
    let snapshot = reader.transaction().map_err(storage_error)?;
    check_schema(&snapshot)?;
    let key = format!("rufa.operation.v1/{operation_id}");
    let receipt = lookup_scoped_receipt(&snapshot, &key)?.ok_or_else(|| {
        problem(
            "unknown_operation",
            "operation_id",
            "The profile has no committed save receipt for this operation.",
        )
    })?;
    if receipt.operation_id != operation_id
        || receipt.profile_generation != generation
        || database_generation(profile)? != generation
    {
        return Err(problem(
            "profile_changed",
            "profile_generation",
            "The receipt refers to a different profile generation.",
        ));
    }
    Ok(receipt)
}

fn scoped_copy_hull(
    db: &Connection,
    receipt: &OfflineSaveReceipt,
    id: i64,
) -> Result<Option<crate::TypeId>, Issue> {
    let Some(source_id) = receipt.copied_from else {
        return Ok(None);
    };
    if receipt
        .backup_attestation
        .as_ref()
        .is_none_or(|attestation| attestation.source_fit_id != source_id)
    {
        return Ok(None);
    }
    // The copy may survive the deletion or replacement of its source fit.
    // Consult the source only when the copy is missing.
    db.query_row(
        "SELECT shipID FROM fits WHERE ID IN (?1,?2) ORDER BY ID=?1 DESC LIMIT 1",
        params![id, i64::try_from(source_id).map_err(storage_error)?],
        |row| row.get(0),
    )
    .optional()
    .map_err(storage_error)
}

/// Recheck a receipt and its saved revision while a cooperating desktop owns the lease.
pub fn verify_offline_save(
    profile: &Path,
    operation_id: &str,
) -> Result<OfflineSaveReceipt, Issue> {
    verify_offline_save_scoped(profile, operation_id).map(|scoped| scoped.receipt)
}

/// Verify the durable receipt and retain the scope used to read its saved fit.
pub fn verify_offline_save_scoped(
    profile: &Path,
    operation_id: &str,
) -> Result<ScopedSaveReceipt, Issue> {
    verify_receipt_and_scope(profile, operation_id).map(|(receipt, _)| receipt)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::preview) enum ReceiptScope {
    #[default]
    Ordinary,
    Copy(crate::TypeId),
    KestrelCargo,
    KestrelCargoCopy,
    RestoredKestrelCargo,
    CrystalCopy,
    RestoredVexor,
    RestoredCaracal,
    RestoredWithUnsafeNotes,
    ManualCaracal,
    DefaultCaracalCopy,
}

impl ReceiptScope {
    pub(in crate::preview) fn restored_cruiser(self) -> bool {
        matches!(self, Self::RestoredCaracal | Self::RestoredVexor)
    }

    pub(in crate::preview) fn presents_kestrel_cargo(self) -> bool {
        matches!(self, Self::KestrelCargoCopy | Self::RestoredKestrelCargo)
    }

    pub(in crate::preview) fn copy_hull(self) -> Option<crate::TypeId> {
        match self {
            Self::Copy(hull) => Some(hull),
            Self::KestrelCargoCopy => Some(KESTREL),
            Self::DefaultCaracalCopy => Some(CARACAL),
            Self::Ordinary
            | Self::KestrelCargo
            | Self::RestoredKestrelCargo
            | Self::CrystalCopy
            | Self::RestoredVexor
            | Self::RestoredCaracal
            | Self::RestoredWithUnsafeNotes
            | Self::ManualCaracal => None,
        }
    }
}

pub(in crate::preview) fn verify_receipt_and_scope(
    profile: &Path,
    operation_id: &str,
) -> Result<(ScopedSaveReceipt, ReceiptScope), Issue> {
    validate_operation_id(operation_id)?;
    if !profile.is_absolute() {
        return Err(problem(
            "relative_profile_path",
            "profile",
            "Use the absolute save directory.",
        ));
    }
    let storage = ProfileStorage::open(profile)?;
    let profile = storage.directory();
    let generation = database_generation(profile)?;
    let mut reader = connect(profile)?;
    let snapshot = reader.transaction().map_err(storage_error)?;
    check_schema(&snapshot)?;
    let key = format!("rufa.operation.v1/{operation_id}");
    let receipt = lookup_scoped_receipt(&snapshot, &key)?.ok_or_else(|| {
        problem(
            "unknown_operation",
            "operation_id",
            "The profile has no committed save receipt for this operation.",
        )
    })?;
    if receipt.operation_id != operation_id || receipt.profile_generation != generation {
        return Err(problem(
            "profile_changed",
            "profile_generation",
            "The receipt refers to a different profile generation.",
        ));
    }
    let id = i64::try_from(receipt.saved_fit_id).map_err(storage_error)?;
    let crystal = receipt.crystal_implant_source;
    if crystal.is_some()
        && (receipt.copied_from.is_none_or(|source| {
            source == receipt.saved_fit_id
                || receipt
                    .backup_attestation
                    .as_ref()
                    .is_none_or(|backup| backup.source_fit_id != source)
        }) || receipt.deleted.is_some()
            || receipt.replacement.is_some()
            || receipt.new_fit.is_some()
            || receipt.recovered_from.is_some())
    {
        return Err(problem(
            "saved_revision_changed",
            "saved_revision",
            "The Crystal copy receipt does not identify its saved copy and preimage.",
        ));
    }
    if receipt.deleted.is_some() {
        if recovery_graph::has_owned_rows(&snapshot, id)?
            || database_generation(profile)? != generation
        {
            return Err(problem(
                "saved_revision_changed",
                "saved_revision",
                "The deleted fit ID now has saved rows or belongs to a different profile generation.",
            ));
        }
        reject_replacement_links(&snapshot, id)?;
        return Ok((receipt, ReceiptScope::Ordinary));
    }
    let read_settings = if receipt.selected_pilot.is_some() {
        pilot_selection::read_settings
    } else {
        ProfileSettings::read
    };
    let settings = read_settings(profile)?;
    let copy_hull = if crystal.is_none() {
        scoped_copy_hull(&snapshot, &receipt, id)?
    } else {
        None
    };
    let restored = receipt
        .recovered_from
        .is_some()
        .then(|| RecoveryShape::for_saved_fit(&snapshot, id))
        .transpose()?;
    let scoped_read = match copy_hull {
        _ if crystal.is_some() => Some(crystal_copy::read(&snapshot, id)),
        Some(CARACAL) => Some(launcher_copy::read(&snapshot, id, CARACAL)),
        _ if (copy_hull == Some(KESTREL) || receipt.renamed.is_some() || receipt.notes_edited)
            && launcher_copy::has_cargo(&snapshot, id)? =>
        {
            Some(launcher_copy::read(&snapshot, id, KESTREL))
        }
        Some(VEXOR) => Some(vexor_copy::read(&snapshot, id)),
        _ if receipt.combat_profiles_selected => Some(
            metadata::check_independent_local_fit(&snapshot, id)
                .and_then(|()| combat_selections::read_fit(&snapshot, id)),
        ),
        _ if receipt.selected_pilot.is_some() => Some(
            metadata::check_independent_local_fit(&snapshot, id)
                .and_then(|()| pilot_selection::read_fit(&snapshot, id)),
        ),
        _ => match restored {
            Some(shape) if shape != RecoveryShape::Kestrel => {
                Some(shape.read(&snapshot, id, "saved_revision_changed"))
            }
            _ if receipt.new_fit.is_some() => Some(new_fit::read_written(&snapshot, id)),
            _ => None,
        },
    };
    let loaded = if let Some(scoped_read) = scoped_read {
        scoped_read.map_err(|issue| {
            if issue.retryable || matches!(issue.code, "profile_database_error" | "save_failed") {
                issue
            } else {
                problem(
                    "saved_revision_changed",
                    "saved_revision",
                    format!(
                        "The saved fit differs from the attested graph. {}",
                        issue.detail
                    ),
                )
            }
        })?
    } else {
        if receipt.renamed.is_some() || receipt.notes_edited || receipt.copied_from.is_some() {
            metadata::check_independent_local_fit(&snapshot, id)?;
        }
        read_fit_with_revisions(&snapshot, id)?
    };
    let (revision, _) = saved_revisions(receipt.saved_fit_id, &loaded, &settings)?;
    let selection_matches = receipt
        .selected_pilot
        .as_ref()
        .map(|selected| selected.matches(&snapshot, &loaded))
        .transpose()?
        .unwrap_or(true);
    if revision != receipt.saved_revision
        || !selection_matches
        || crystal.is_some_and(|source| {
            loaded
                .crystal_implants
                .as_ref()
                .is_none_or(|context| context.source != source)
        })
        || read_settings(profile)? != settings
        || database_generation(profile)? != generation
    {
        return Err(problem(
            "saved_revision_changed",
            "saved_revision",
            "The current saved fit, pilot or settings differ from the receipt.",
        ));
    }
    // Selecting a fit binds the Notes control. Pyfa rewrites NULL and CR and truncates at NUL.
    let unsafe_notes = receipt.open_after_save
        && !matches!(&loaded.notes, Ok(Some(text)) if !text.contains(['\r', '\0']));
    let scope = if crystal.is_some() {
        ReceiptScope::CrystalCopy
    } else if loaded.fit.ship_type_id == KESTREL && !loaded.fit.cargo.is_empty() {
        if unsafe_notes {
            ReceiptScope::KestrelCargo
        } else if copy_hull == Some(KESTREL) {
            ReceiptScope::KestrelCargoCopy
        } else if restored == Some(RecoveryShape::KestrelCargo) {
            ReceiptScope::RestoredKestrelCargo
        } else {
            ReceiptScope::KestrelCargo
        }
    } else if receipt.new_fit.is_some() {
        ReceiptScope::ManualCaracal
    } else if unsafe_notes
        && matches!(
            restored,
            Some(RecoveryShape::Caracal | RecoveryShape::Vexor)
        )
    {
        ReceiptScope::RestoredWithUnsafeNotes
    } else if restored == Some(RecoveryShape::Caracal) {
        ReceiptScope::RestoredCaracal
    } else if copy_hull == Some(CARACAL) && !loaded.hisec_fit_implants {
        ReceiptScope::DefaultCaracalCopy
    } else if restored == Some(RecoveryShape::Vexor) {
        ReceiptScope::RestoredVexor
    } else {
        copy_hull.map_or(ReceiptScope::Ordinary, ReceiptScope::Copy)
    };
    Ok((receipt, scope))
}

pub(in crate::preview) fn validate_operation_id(id: &str) -> Result<(), Issue> {
    if id.is_empty()
        || id.len() > 96
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(problem(
            "invalid_operation_id",
            "operation_id",
            "Use 1 to 96 letters, digits, hyphens or underscores.",
        ));
    }
    Ok(())
}

fn validate_command(
    command: &OfflineSaveCommand,
    replacing: bool,
    crystal: Option<ImplantSource>,
) -> Result<i64, Issue> {
    validate_operation_id(&command.operation_id)?;
    validate_save_title(&command.name)?;
    if crystal.is_some() {
        if replacing || command.caracal_high_order.is_some() {
            return Err(crystal_copy::offline_only());
        }
        crate::refine_tank::check_crystal_repair(&command.candidate).map_err(Issue::from)?;
    } else if command.candidate.ship_type_id == CARACAL {
        if replacing {
            return Err(problem(
                "unsupported_captured_fit",
                "candidate",
                "Caracal saves create named committed copies.",
            ));
        }
        launcher_copy::check_caracal_candidate(command)?;
    } else {
        if command.caracal_high_order.is_some() {
            return Err(problem(
                "invalid_input",
                "candidate",
                "Caracal high-slot order requires a Caracal candidate.",
            ));
        }
        if command.candidate.ship_type_id == VEXOR {
            if replacing {
                return Err(problem(
                    "unsupported_capture_scope",
                    "candidate",
                    "Use the registered offline profile to save a named Vexor copy.",
                ));
            }
            vexor::check_archived_shape(&command.candidate)?;
        } else {
            check_captured_fit(&command.candidate).map_err(Issue::from)?;
        }
    }
    i64::try_from(command.source_fit_id).map_err(storage_error)
}

fn validate_save_title(name: &str) -> Result<(), Issue> {
    if name.trim().is_empty() || name.len() > MAX_NEW_TITLE_BYTES || name.contains('\0') {
        return Err(problem(
            "invalid_title",
            "name",
            "Use a fit name of 1 to 128 bytes.",
        ));
    }
    Ok(())
}

fn check_kestrel_save_pilot(loaded: &PersistedFit) -> Result<(), Issue> {
    if !supported_captured_pilot(
        &loaded.pilot,
        loaded.pilot.skill_levels.keys().copied(),
        &[4],
    ) {
        return Err(problem(
            "unsupported_pilot",
            "expected_pilot_revision",
            "Use the qualified custom pilot with default level 3 and Missile Launcher Operation at level 4.",
        ));
    }
    Ok(())
}

fn verify_candidate(source: &Fit, candidate: &Fit, replacing: bool) -> Result<(u32, u32), Issue> {
    check_captured_fit(source).map_err(Issue::from)?;
    let mut expected = source.clone();
    let first_launcher = expected
        .modules
        .iter_mut()
        .find(|module| module.type_id == 499 && module.slot_index == Some(0))
        .expect("qualified Kestrel has its first launcher");
    let (before, after) = match first_launcher.charge_type_id {
        Some(210) => (210, 211),
        Some(211) if replacing => (211, 210),
        _ => {
            return Err(problem(
                "unsupported_save",
                "candidate",
                "The source first launcher must use charge type 210.",
            ));
        }
    };
    first_launcher.charge_type_id = Some(after);
    if content_hash(&expected, "candidate")? != content_hash(candidate, "candidate")? {
        return Err(problem(
            "unsupported_save",
            "candidate",
            format!("Change only the first launcher charge to type {after}."),
        ));
    }
    Ok((before, after))
}

pub(super) fn reject_replacement_links(tx: &Connection, fit_id: i64) -> Result<(), Issue> {
    // A fit used as a projection or command source can have no inbound links
    // itself. Its loaded victims would also need their state refreshed.
    let linked: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM projectedFits WHERE sourceID=?1 OR victimID=?1)
             OR EXISTS(SELECT 1 FROM commandFits WHERE boosterID=?1 OR boostedID=?1)",
            [fit_id],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    if linked {
        return Err(problem(
            "dependency_conflict",
            "fit.dependencies",
            "The fit participates in a projection or command relationship. This operation requires an independent fit.",
        ));
    }
    Ok(())
}

fn with_conflict(
    mut issue: Issue,
    command: &OfflineSaveCommand,
    guard: Option<ReplacementGuard<'_>>,
    db: &Connection,
    current: Option<(&str, &str)>,
) -> Issue {
    if let Some(guard) = guard {
        let first = i64::try_from(command.source_fit_id).ok().and_then(|id| db.query_row(
            "SELECT chargeID FROM modules WHERE fitID=?1 AND itemID=499 AND projected=0 ORDER BY position,ID LIMIT 1",
            [id],|row| row.get::<_,Option<u32>>(0)).optional().ok().flatten().flatten());
        let requested = command
            .candidate
            .modules
            .iter()
            .find(|m| m.type_id == 499 && m.slot_index == Some(0))
            .and_then(|m| m.charge_type_id);
        issue.conflict = Some(Box::new(crate::preview::model::ReplacementConflict {
            fit_id: command.source_fit_id,
            active_fit_id: None,
            expected_source_revision: command.expected_source_revision.clone(),
            current_source_revision: current.map(|pair| pair.0.to_owned()),
            expected_pilot_revision: command.expected_pilot_revision.clone(),
            current_pilot_revision: current.map(|pair| pair.1.to_owned()),
            expected_effective_revision: guard.expected.to_owned(),
            current_effective_revision: guard.observed.to_owned(),
            current_first_launcher_charge_type_id: first,
            requested_first_launcher_charge_type_id: requested,
        }));
    }
    issue
}

fn replacement_charge(
    tx: &Connection,
    fit_id: i64,
    before: u32,
    after: u32,
) -> Result<ReplacedCharge, Issue> {
    let (position, count, empty_rigs): (u32, u32, u32) = tx.query_row(
        "SELECT min(CASE WHEN itemID=499 THEN position END), count(*),
                count(*) FILTER (WHERE position BETWEEN 10 AND 12 AND itemID IS NULL AND dummySlot=4)
         FROM modules WHERE fitID=?1", [fit_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    ).map_err(storage_error)?;
    if count != 13 || empty_rigs != 3 {
        return Err(problem(
            "unsupported_replace",
            "fit.modules",
            "Replacement requires the 13 ordered module rows with three empty rig slots at the end.",
        ));
    }
    Ok(ReplacedCharge {
        position,
        before_type_id: before,
        after_type_id: after,
    })
}

fn undo_fit_revision(
    fit_id: u64,
    fit: &PersistedFit,
    settings: &ProfileSettings,
) -> Result<Option<String>, Issue> {
    fit.undo_rows
        .as_ref()
        .map(|(raw_fit, raw_pilot)| {
            crate::preview::profiles::revisions_from_rows(fit_id, fit, settings, raw_fit, raw_pilot)
                .map(|(revision, _)| revision)
        })
        .transpose()
}

fn pyfa_modified_now(tx: &Connection) -> Result<String, Issue> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(storage_error)?;
    tx.query_row(
        "SELECT strftime('%Y-%m-%d %H:%M:%S', ?1, 'unixepoch', 'localtime') || printf('.%06d', ?2)",
        params![
            i64::try_from(now.as_secs()).map_err(storage_error)?,
            now.subsec_micros()
        ],
        |row| row.get(0),
    )
    .map_err(storage_error)
}

fn replace_charge(tx: &Connection, fit_id: i64, change: &ReplacedCharge) -> Result<(), Issue> {
    // Both the module and its owning fit receive Pyfa's local modification time.
    let timestamp = pyfa_modified_now(tx)?;
    let changed = tx
        .execute(
            "UPDATE OR ABORT modules SET chargeID=?1, modified=?2
         WHERE fitID=?3 AND position=?4 AND itemID=499 AND projected=0 AND chargeID=?5",
            params![
                change.after_type_id,
                timestamp,
                fit_id,
                change.position,
                change.before_type_id
            ],
        )
        .map_err(storage_error)?;
    if changed != 1
        || tx
            .execute(
                "UPDATE OR ABORT fits SET modified=?1 WHERE ID=?2",
                params![timestamp, fit_id],
            )
            .map_err(storage_error)?
            != 1
    {
        return Err(problem(
            "source_conflict",
            "source_fit_id",
            "The expected launcher or its owning fit changed.",
        ));
    }
    Ok(())
}

// The SQLite backup API needs a separate committed reader. Open it before
// BEGIN IMMEDIATE and keep both connections alive until commit or rollback.
// No descriptor outside SQLite may be opened on the database mid-transaction.
struct BackupSource(Connection);

impl BackupSource {
    fn copy_to(
        &self,
        file: &ManagedBackup,
        cancellation: Option<&CancellationToken>,
    ) -> Result<(), Issue> {
        let mut target =
            Connection::open_with_flags(file.path(), read_write_flags()).map_err(backup_error)?;
        let backup = Backup::new(&self.0, &mut target).map_err(backup_error)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(token) = cancellation {
                check_cancel(token)?;
            }
            if Instant::now() >= deadline {
                return Err(problem(
                    "backup_unavailable",
                    "backup",
                    "The SQLite backup exceeded 10 seconds.",
                ));
            }
            match backup.step(128).map_err(backup_error)? {
                StepResult::Done => break,
                StepResult::Busy | StepResult::Locked => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                StepResult::More => {}
                _ => {
                    return Err(problem(
                        "backup_unavailable",
                        "backup",
                        "SQLite returned an unknown backup status.",
                    ));
                }
            }
        }
        drop(backup);
        target.close().map_err(|(_, error)| backup_error(error))
    }
}

// Staging a fit copy needs the writer's view and its matching committed
// preimage. Both stay live until the caller publishes or rolls back.
struct SaveSources<'a> {
    tx: &'a Connection,
    backup_source: &'a BackupSource,
}

fn read_write_flags() -> OpenFlags {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    #[cfg(unix)]
    let flags = flags | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    flags
}

fn write_connection(profile: &Path) -> Result<(Connection, BackupSource), Issue> {
    let db = Connection::open_with_flags(profile.join("saveddata.db"), read_write_flags())
        .map_err(storage_error)?;
    db.busy_timeout(Duration::from_millis(100))
        .map_err(storage_error)?;
    db.pragma_update(None, "foreign_keys", true)
        .map_err(storage_error)?;
    db.pragma_update(None, "synchronous", "FULL")
        .map_err(storage_error)?;
    Ok((db, BackupSource(connect(profile)?)))
}

fn check_commit(result: rusqlite::Result<()>, db: &Connection) -> Result<(), Issue> {
    if let Err(error) = result {
        if is_busy(&error) && (db.is_autocommit() || db.execute_batch("ROLLBACK").is_ok()) {
            return Err(begin_error(error));
        }
        return Err(unknown_outcome(error));
    }
    Ok(())
}

#[cfg(unix)]
fn open_lease(path: &Path) -> Result<File, Issue> {
    use crate::unix_files;
    let root = path
        .parent()
        .ok_or_else(|| problem("unmanaged_profile", "profile", "Missing profile directory."))?;
    let denied = |e: std::io::Error| {
        problem(
            "unmanaged_profile",
            "profile",
            format!("Cannot open the managed profile lease. {e}"),
        )
    };
    let dir = unix_files::directory(root).map_err(denied)?;
    unix_files::open(&dir, path, libc::O_RDWR).map_err(denied)
}

#[cfg(windows)]
fn open_lease(path: &Path) -> Result<File, Issue> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(3)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|error| {
            problem(
                "unmanaged_profile",
                "profile",
                format!("Cannot open the managed profile lease. {error}"),
            )
        })?;
    let metadata = file.metadata().map_err(storage_error)?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(problem(
            "unmanaged_profile",
            "profile",
            "Use the regular file created by the cooperating launcher.",
        ));
    }
    Ok(file)
}

pub(in crate::preview) fn acquire_lease(profile: &Path) -> Result<File, Issue> {
    let file = open_lease(&profile.join(LEASE_NAME))?;
    match file.try_lock() {
        Ok(()) => {
            #[cfg(unix)]
            crate::unix_files::verify(&profile.join(LEASE_NAME), &file).map_err(storage_error)?;
            Ok(file)
        }
        Err(TryLockError::WouldBlock) => Err(Issue::new(
            "profile_busy",
            "profile",
            "The profile has a lease holder. Retry when it releases the profile.",
            true,
        )),
        Err(error) => Err(storage_error(error)),
    }
}

fn lookup_receipt(db: &Connection, key: &str) -> Result<Option<OfflineSaveReceipt>, Issue> {
    lookup_scoped_receipt(db, key).map(|receipt| receipt.map(|scoped| scoped.receipt))
}

const MAX_FIT_RECEIPT_BYTES: usize = 4096;

fn check_receipt_size(record: &str) -> Result<(), Issue> {
    if record.len() > MAX_FIT_RECEIPT_BYTES {
        return Err(storage_error(
            "The saved fit receipt exceeds 4096 UTF-8 bytes.",
        ));
    }
    Ok(())
}

fn fit_receipt_text(db: &Connection, key: &str) -> Result<Option<String>, Issue> {
    // JSON escapes can take twice as many bytes in a UTF-16 profile. Bound the
    // SQLite read first, then enforce the same UTF-8 limit as the writer.
    let value: Option<String> = db
        .query_row(
            "SELECT CASE WHEN octet_length(fieldValue) <= ?2 THEN fieldValue END
         FROM miscdata WHERE fieldName=?1",
            params![key, (2 * MAX_FIT_RECEIPT_BYTES) as i64],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage_error)?;
    if let Some(record) = &value {
        check_receipt_size(record)?;
    }
    Ok(value)
}

fn lookup_scoped_receipt(db: &Connection, key: &str) -> Result<Option<ScopedSaveReceipt>, Issue> {
    let value = fit_receipt_text(db, key)?;
    if value.is_none() {
        reject_import_operation_id(db, key)?;
    }
    value
        .map(|value| serde_json::from_str(&value).map_err(storage_error))
        .transpose()
}

fn reject_import_operation_id(db: &Connection, fit_key: &str) -> Result<(), Issue> {
    let Some(operation_id) = fit_key.strip_prefix("rufa.operation.v1/") else {
        return Ok(());
    };
    if has_receipt_key(db, &implant_set_import::receipt_key(operation_id))? {
        return Err(problem(
            "operation_id_conflict",
            "operation_id",
            "This operation ID belongs to an implant set import. To recover its result, retry the original import commit with the same inputs.",
        ));
    }
    if has_receipt_key(db, &implant_set_edit::receipt_key(operation_id))? {
        return Err(problem(
            "operation_id_conflict",
            "operation_id",
            "This operation ID belongs to an implant set edit. To recover its result, retry the original edit commit with the same inputs.",
        ));
    }
    if has_receipt_key(db, &combat_profile_import::receipt_key(operation_id))? {
        return Err(problem(
            "operation_id_conflict",
            "operation_id",
            "This operation ID belongs to a combat profile import. To recover its result, retry the original import commit with the same inputs.",
        ));
    }
    if has_receipt_key(db, &combat_profile_edit::receipt_key(operation_id))? {
        return Err(problem(
            "operation_id_conflict",
            "operation_id",
            "This operation ID belongs to a combat profile edit. To recover its result, retry the original edit commit with the same inputs.",
        ));
    }
    if has_receipt_key(db, &character_skill_edit::receipt_key(operation_id))? {
        return Err(problem(
            "operation_id_conflict",
            "operation_id",
            "This operation ID belongs to a character skill edit. To recover its result, retry the original edit commit with the same inputs.",
        ));
    }
    if has_receipt_key(db, &character_roster_edit::receipt_key(operation_id))? {
        return Err(problem(
            "operation_id_conflict",
            "operation_id",
            "This operation ID belongs to a character roster edit. To recover its result, retry the original edit commit with the same inputs.",
        ));
    }
    if has_receipt_key(db, &attribute_override_edit::receipt_key(operation_id))? {
        return Err(problem(
            "operation_id_conflict",
            "operation_id",
            "This operation ID belongs to an Attribute Editor change. Retry the original edit_attribute_overrides commit to recover its receipt.",
        ));
    }
    if has_receipt_key(db, &price_cache::receipt_key(operation_id))? {
        return Err(problem(
            "operation_id_conflict",
            "operation_id",
            "This operation ID belongs to a price cache clear. Retry the original clear_price_cache commit to recover its receipt.",
        ));
    }
    Ok(())
}

fn check_library_operation_id(
    db: &Connection,
    operation_id: &str,
    own_key: &str,
) -> Result<(), Issue> {
    for key in [
        format!("rufa.operation.v1/{operation_id}"),
        implant_set_import::receipt_key(operation_id),
        implant_set_edit::receipt_key(operation_id),
        combat_profile_import::receipt_key(operation_id),
        combat_profile_edit::receipt_key(operation_id),
        character_skill_edit::receipt_key(operation_id),
        character_roster_edit::receipt_key(operation_id),
        attribute_override_edit::receipt_key(operation_id),
        price_cache::receipt_key(operation_id),
    ] {
        if key != own_key && has_receipt_key(db, &key)? {
            return Err(problem(
                "operation_id_conflict",
                "operation_id",
                "Use a new operation ID for a different operation.",
            ));
        }
    }
    Ok(())
}

fn has_receipt_key(db: &Connection, key: &str) -> Result<bool, Issue> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM miscdata WHERE fieldName=?1)",
        [key],
        |row| row.get(0),
    )
    .map_err(storage_error)
}

fn check_cancel(token: &CancellationToken) -> Result<(), Issue> {
    if token.is_cancelled() {
        return Err(Issue::new(
            "cancelled",
            "save",
            "The save was cancelled before commit.",
            true,
        ));
    }
    Ok(())
}

fn storage_error(error: impl std::fmt::Display) -> Issue {
    problem(
        "save_failed",
        "profile",
        format!("The profile save failed. {error}"),
    )
}

fn begin_error(error: rusqlite::Error) -> Issue {
    if is_busy(&error) {
        Issue::new(
            "profile_busy",
            "profile",
            "SQLite has an active transaction. Retry after it finishes.",
            true,
        )
    } else {
        storage_error(error)
    }
}

fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

fn backup_error(error: impl std::fmt::Display) -> Issue {
    problem(
        "backup_unavailable",
        "backup",
        format!("Cannot verify and flush the pre-write backup. {error}"),
    )
}

fn unknown_outcome(error: impl std::fmt::Display) -> Issue {
    Issue::new(
        "outcome_unknown",
        "save",
        format!("Retry the same operation ID and inputs to resolve the receipt. {error}"),
        true,
    )
}

fn unknown_outcome_issue(issue: Issue) -> Issue {
    unknown_outcome(issue.detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaped_fit_receipts_have_the_same_utf8_limit_in_both_database_encodings() {
        for encoding in ["UTF-8", "UTF-16le"] {
            let db = Connection::open_in_memory().unwrap();
            db.pragma_update(None, "encoding", encoding).unwrap();
            db.execute("CREATE TABLE miscdata(fieldName TEXT, fieldValue TEXT)", [])
                .unwrap();
            for size in [4096, 4097] {
                let record = "a".repeat(size - 2) + "é";
                db.execute(
                    "INSERT INTO miscdata VALUES (?1, ?2)",
                    params![size.to_string(), record],
                )
                .unwrap();
                let read = fit_receipt_text(&db, &size.to_string());
                if size == 4096 {
                    assert_eq!(read.unwrap().unwrap(), record);
                } else {
                    assert!(read.is_err());
                }
            }
        }
    }
}
