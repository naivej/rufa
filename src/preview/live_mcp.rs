//! Bind MCP requests to the desktop selected by the server operator.
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{
    AttachProfile, AttachResult, CaptureLiveFit, CaptureResult, CrystalImplantContext, HistoryStep,
    Issue, OfflineSaveReceipt, Preview, ProfileAccess, RecoverSaveReceipt, Revision,
    RevisionSource, SaveResult, content_hash,
    live_client::{DesktopObservation, LiveClient},
    model::{
        LOCAL_SETTINGS, LiveProvenance, LiveSettingsProvenance, LiveSkillEdit, SETTINGS, Settings,
    },
    offline_mcp::{
        DesktopVisibility, OPEN_RESTORED_NOTES, OPEN_SAVED_CARACAL, OpenAction, SaveFit,
        SaveOutcome, SavedRevisionStatus, join_error, manual_kestrel_open,
    },
    profile_storage::managed_save::inspect_profile_identity,
    profile_storage::managed_save::{
        OPEN_SAVED_CRYSTAL, ReceiptScope, ScopedSaveReceipt, crystal_copy_offline_only,
        validate_operation_id,
    },
    profiles::Attachment,
    vexor::check_archived_shape,
};
use crate::{
    CargoStack, DroneStack, Fit, FitImplant, Module, ModuleState, Pilot, TypeId,
    refine_cargo::MAX_CARGO_STACKS,
    refine_data::{CARACAL, HIGH_GRADE_CRYSTALS, KESTREL, VEXOR},
    refine_incoming_targeting::{ModuleProjection, PAINTER, RANGE_M, check_kestrel},
};

mod logging;
pub use logging::{LiveLogging, LiveLoggingAction, ManageLiveLogging};

const SAVE_TIMEOUT: Duration = Duration::from_secs(30);
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);

fn save_timeout() -> Issue {
    Issue::new(
        "outcome_unknown",
        "save",
        "The desktop deadline expired. Recover the receipt before retrying.",
        true,
    )
}

async fn run_desktop_request<T: Send + 'static>(
    deadline: Instant,
    cancellation: &CancellationToken,
    timeout_issue: impl FnOnce() -> Issue,
    worker_issue: impl FnOnce(tokio::task::JoinError) -> Issue,
    request: impl FnOnce(CancellationToken) -> Result<T, Issue> + Send + 'static,
) -> Result<T, Issue> {
    let cancellation = cancellation.child_token();
    let _cancel_on_exit = cancellation.clone().drop_guard();
    let worker = tokio::task::spawn_blocking(move || request(cancellation));
    tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), worker)
        .await
        .map_err(|_| timeout_issue())?
        .map_err(worker_issue)?
}

async fn verify_presentation_receipt(
    attachment: Arc<Attachment>,
    profile: u64,
    receipt: &OfflineSaveReceipt,
    deadline: Instant,
    cancellation: &CancellationToken,
) -> Result<(), Issue> {
    let request = RecoverSaveReceipt {
        profile,
        profile_generation: receipt.profile_generation.clone(),
        operation_id: receipt.operation_id.clone(),
        apply_to_desktop: false,
    };
    let (confirmed, _) = tokio::time::timeout_at(
        tokio::time::Instant::from_std(deadline),
        Preview::recover_attached_receipt(attachment, request, cancellation),
    )
    .await
    .map_err(|_| {
        Issue::new(
            "verification_unavailable",
            "saved_revision",
            "The remaining deadline expired before the saved fit could be reverified. Recover the same receipt.",
            true,
        )
    })??;
    if confirmed.receipt.receipt != *receipt || confirmed.receipt.crystal_implant_source.is_some() {
        return Err(Issue::new(
            "saved_revision_changed",
            "operation_id",
            "The durable receipt changed during presentation.",
            false,
        ));
    }
    match confirmed.saved_revision_status {
        SavedRevisionStatus::Verified => Ok(()),
        SavedRevisionStatus::NotVerified => {
            Err(confirmed.issues.into_iter().next().unwrap_or_else(|| {
                Issue::new(
                    "verification_unavailable",
                    "saved_revision",
                    "The saved fit could not be reverified.",
                    true,
                )
            }))
        }
    }
}

fn uncertain_presentation(issue: Issue) -> Issue {
    Issue {
        detail: format!(
            "{} Pyfa may have refreshed the browser or selected the saved fit. Inspect the desktop before retrying.",
            issue.detail
        ),
        ..issue
    }
}

#[derive(Clone)]
pub struct LiveDesktop {
    profile: PathBuf,
    generation: String,
    capture_enabled: bool,
    caracal_ammunition_capture: bool,
    kestrel_heat_capture: bool,
    crystal_implant_capture: bool,
    projected_targeting_capture: bool,
    vexor_drone_capture: bool,
    vexor_copy_presentation: bool,
    caracal_copy: bool,
    caracal_defaults: bool,
    temporary_skill_capture: bool,
    replace_enabled: bool,
    live_tab_inventory: bool,
    fit_selection_enabled: bool,
    kestrel_copy_selection: bool,
    kestrel_missile_cargo: bool,
    kestrel_cargo_presentation: bool,
    restored_kestrel_presentation: bool,
    restored_caracal_presentation: bool,
    restored_vexor_presentation: bool,
    live_tab_notes: bool,
    live_tab_notes_label: bool,
    live_damage_patterns: bool,
    live_fit_history: bool,
    history_commands: bool,
    logging: Option<super::live_client::LoggingOptions>,
    language: Option<super::live_client::StartupLanguage>,
    history_step_enabled: bool,
    client: Arc<Mutex<LiveClient>>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectLiveTabs {
    pub profile: u64,
    pub profile_generation: String,
    #[serde(default)]
    pub include_notes: bool,
    /// Also report the live Notes tab suffix and the editor's current count. Requires include_notes.
    #[serde(default)]
    pub include_notes_label: bool,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct TabSnapshot {
    /// Notebook order, with null for a tab without an active fit.
    tab_fit_ids: Vec<Option<i64>>,
    /// Zero-based selected tab, or null when Pyfa has no selected page.
    #[serde(deserialize_with = "Option::deserialize")]
    selected_index: Option<usize>,
    /// Saved ID on the selected tab, or null for a blank page or no selection.
    #[serde(deserialize_with = "Option::deserialize")]
    active_fit_id: Option<i64>,
}

impl TabSnapshot {
    fn valid(&self) -> bool {
        self.tab_fit_ids.len() <= 32
            && match self.selected_index {
                Some(index) => self.tab_fit_ids.get(index) == Some(&self.active_fit_id),
                None => self.active_fit_id.is_none(),
            }
    }
}

#[derive(Serialize, JsonSchema)]
pub struct LiveTabs {
    profile: u64,
    profile_generation: String,
    source_state: &'static str,
    /// Pass this token to select_live_fit on the same desktop generation.
    #[serde(skip_serializing_if = "Option::is_none")]
    selection_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<LiveTabNotes>,
    /// Present for a requested Notes label when a fit is active.
    #[serde(skip_serializing_if = "Option::is_none")]
    notes_label: Option<LiveNotesLabel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    damage_patterns: Option<LiveDamagePatterns>,
    #[serde(flatten)]
    tabs: TabSnapshot,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
enum LiveTabNotes {
    NoActiveFit,
    Active {
        fit_id: i64,
        /// Whether the active fit's Notes editor is visible.
        visible: bool,
        text: String,
        #[serde(deserialize_with = "Option::deserialize")]
        committed_text: Option<String>,
        /// Pyfa's delayed save timer was running during the observation.
        save_scheduled: bool,
        /// Compares the editor text with committed text, displaying SQL NULL as empty.
        differs_from_committed: bool,
    },
}

impl LiveTabNotes {
    fn agrees_with(&self, tabs: &TabSnapshot) -> bool {
        match self {
            Self::NoActiveFit => tabs.active_fit_id.is_none(),
            Self::Active {
                fit_id,
                text,
                committed_text,
                differs_from_committed,
                ..
            } => {
                tabs.active_fit_id == Some(*fit_id)
                    && *differs_from_committed == (text != committed_text.as_deref().unwrap_or(""))
            }
        }
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct LiveNotesLabel {
    /// Live General preference for extra text on Additions tabs.
    mode: super::AdditionsTabLabels,
    /// Unicode code points in the editor, including any unsaved draft.
    character_count: usize,
    /// Suffix for the current editor contents, empty if disabled or blank.
    extra_text: String,
    /// Current Notes tab suffix. Pyfa can leave it unchanged until the delayed save.
    displayed_extra_text: String,
}

impl LiveNotesLabel {
    fn agrees_with(&self, notes: Option<&LiveTabNotes>) -> bool {
        let Some(LiveTabNotes::Active { text, .. }) = notes else {
            return false;
        };
        let hidden = self.mode == super::AdditionsTabLabels::None || text.is_empty();
        self.character_count == text.chars().count()
            && self.extra_text.is_empty() == hidden
            && valid_notes_suffix(&self.extra_text)
            && valid_notes_suffix(&self.displayed_extra_text)
    }
}

// The displayed suffix may still describe a previous edit. Validate its
// shape independently of the current text or committed database row.
fn valid_notes_suffix(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    let Some(body) = value.strip_prefix(" (").and_then(|s| s.strip_suffix(')')) else {
        return false;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    let number = body.strip_suffix('k').unwrap_or(body);
    value.len() <= 32
        && number
            .split_once('.')
            .map_or_else(|| digits(number), |(a, b)| digits(a) && digits(b))
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct LiveDamagePattern {
    /// Negative for a built-in, positive for a saved row, null for an unsaved choice.
    #[serde(deserialize_with = "Option::deserialize")]
    id: Option<i64>,
    #[serde(deserialize_with = "Option::deserialize")]
    raw_name: Option<String>,
    /// EM, thermal, kinetic and explosive amounts before normalization.
    incoming_damage_weights: [f64; 4],
}

impl LiveDamagePattern {
    fn valid(&self) -> bool {
        self.raw_name
            .as_ref()
            .is_none_or(|s| s.len() <= super::implant_library::NAME_BYTES)
            && self
                .incoming_damage_weights
                .iter()
                .all(|w| w.is_finite() && *w >= 0.0)
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct ActiveDamagePattern {
    fit_id: i64,
    #[serde(flatten)]
    pattern: LiveDamagePattern,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct LiveDamagePatterns {
    use_global_damage_pattern: bool,
    /// Current service selection. Pyfa can start without one.
    #[serde(deserialize_with = "Option::deserialize")]
    service: Option<LiveDamagePattern>,
    /// Effective pattern on the selected fit, including Selected Ammo. Null on a blank tab.
    #[serde(deserialize_with = "Option::deserialize")]
    active: Option<ActiveDamagePattern>,
}

impl LiveDamagePatterns {
    fn agrees_with(&self, tabs: &TabSnapshot) -> bool {
        self.active.as_ref().map(|active| active.fit_id) == tabs.active_fit_id
            && self
                .active
                .as_ref()
                .is_none_or(|active| active.pattern.valid())
            && self.service.as_ref().is_none_or(LiveDamagePattern::valid)
    }
}

#[derive(Deserialize)]
struct TabsReply {
    tabs: Option<TabSnapshot>,
    selection_token: Option<String>,
    notes: Option<LiveTabNotes>,
    notes_label: Option<LiveNotesLabel>,
    damage_patterns: Option<LiveDamagePatterns>,
    error: Option<DesktopIssue>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectLiveFit {
    pub profile: u64,
    pub profile_generation: String,
    pub fit_id: i64,
    pub selection_token: String,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum TabSelectionOutcome {
    Opened,
    Selected,
    AlreadySelected,
    PresentationUnconfirmed,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct TabSelection {
    fit_id: i64,
    outcome: TabSelectionOutcome,
    /// A replay acknowledges the previous dispatch and returns its original observation.
    replayed: bool,
    /// Notebook observed when the action completed. Null if presentation was unconfirmed.
    tabs: Option<TabSnapshot>,
}

#[derive(Serialize, JsonSchema)]
pub struct SelectedLiveFit {
    profile: u64,
    profile_generation: String,
    #[serde(flatten)]
    selection: TabSelection,
}

#[derive(Deserialize)]
struct TabSelectionReply {
    selection: Option<TabSelection>,
    error: Option<DesktopIssue>,
}

fn valid_selection_token(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn selection_outcome_unknown(cause: impl Into<String>) -> Issue {
    Issue::new(
        "outcome_unknown",
        "selection_token",
        format!(
            "{} Retry with the same selection_token to recover the outcome. Call inspect_live_tabs for the current notebook.",
            cause.into()
        ),
        true,
    )
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectLiveHistory {
    pub profile: u64,
    pub profile_generation: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StepLiveHistory {
    pub profile: u64,
    pub step: HistoryStep,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SteppedLiveHistory {
    receipt: OfflineSaveReceipt,
    replayed: bool,
    desktop_visibility: DesktopVisibility,
    /// Whether this request moved the wx cursor. Null when recovering an earlier receipt.
    #[serde(deserialize_with = "Option::deserialize")]
    cursor_moved: Option<bool>,
    #[serde(
        default,
        deserialize_with = "history_presentation_issue",
        skip_serializing_if = "Option::is_none"
    )]
    presentation_issue: Option<Issue>,
}

fn history_presentation_issue<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<Issue>, D::Error> {
    Option::<DesktopIssue>::deserialize(input)
        .map(|issue| issue.map(|issue| issue.into_issue("presentation_pending")))
}

impl SteppedLiveHistory {
    fn presentation_matches_outcome(&self) -> bool {
        if self.replayed {
            matches!(self.desktop_visibility, DesktopVisibility::NotObserved)
                && self.cursor_moved.is_none()
                && self.presentation_issue.is_none()
        } else if self.presentation_issue.is_some() {
            matches!(self.desktop_visibility, DesktopVisibility::NotObserved)
                && self.cursor_moved.is_some()
        } else {
            matches!(self.desktop_visibility, DesktopVisibility::Pending)
                && self.cursor_moved == Some(true)
        }
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct HistoryActionTarget {
    token: String,
    replacement_operation_id: String,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct HistoryCommand {
    name: String,
    /// Pyfa or Rufa class name for this command.
    command_type: String,
    /// Original save operation for a Rufa replacement, including earlier entries.
    #[serde(skip_serializing_if = "Option::is_none")]
    replacement_operation_id: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct HistorySnapshot {
    /// Saved fit on the selected tab, or null for a blank page or no selection.
    #[serde(deserialize_with = "Option::deserialize")]
    active_fit_id: Option<i64>,
    can_undo: bool,
    can_redo: bool,
    /// Number of stored commands, including the entries available for Redo.
    command_count: usize,
    /// Zero-based current command, or null before the first command.
    #[serde(deserialize_with = "Option::deserialize")]
    current_index: Option<usize>,
    /// The next command's exact name, or null when the action is unavailable.
    #[serde(deserialize_with = "Option::deserialize")]
    undo_label: Option<String>,
    /// The next undone command's exact name, or null when the action is unavailable.
    #[serde(deserialize_with = "Option::deserialize")]
    redo_label: Option<String>,
    /// Opaque target for an eligible Rufa replacement Undo.
    #[serde(skip_serializing_if = "Option::is_none")]
    undo_target: Option<HistoryActionTarget>,
    /// Opaque target for an eligible Rufa replacement Redo.
    #[serde(skip_serializing_if = "Option::is_none")]
    redo_target: Option<HistoryActionTarget>,
    /// Oldest first, including undone commands. Position is relative to this snapshot.
    #[serde(skip_serializing_if = "Option::is_none")]
    commands: Option<Vec<HistoryCommand>>,
}

impl HistorySnapshot {
    fn valid(&self, include_commands: bool) -> bool {
        let in_range = self
            .current_index
            .is_none_or(|index| index < self.command_count);
        let redo_index = self
            .current_index
            .map_or(0, |index| index.saturating_add(1));
        self.command_count <= 100
            && (self.active_fit_id.is_some() || self.command_count == 0)
            && in_range
            && (!self.can_undo || self.current_index.is_some())
            && (!self.can_redo || redo_index < self.command_count)
            && self.can_undo == self.undo_label.is_some()
            && self.can_redo == self.redo_label.is_some()
            && (self.can_undo || self.undo_target.is_none())
            && (self.can_redo || self.redo_target.is_none())
            && [&self.undo_target, &self.redo_target]
                .into_iter()
                .flatten()
                .all(|target| {
                    validate_operation_id(&target.replacement_operation_id).is_ok()
                        && target.token.len() == 64
                        && target
                            .token
                            .bytes()
                            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                })
            && [&self.undo_label, &self.redo_label]
                .into_iter()
                .flatten()
                .all(|name| name.len() <= 512)
            && self.commands.is_some() == include_commands
            && self.commands.as_ref().is_none_or(|commands| {
                let agrees =
                    |index: usize, label: &Option<String>, target: &Option<HistoryActionTarget>| {
                        label.as_ref().is_none_or(|name| {
                            commands.get(index).is_some_and(|entry| {
                                entry.name == *name
                                    && target.as_ref().is_none_or(|action| {
                                        entry.replacement_operation_id.as_ref()
                                            == Some(&action.replacement_operation_id)
                                    })
                            })
                        })
                    };
                commands.len() == self.command_count
                    && commands.iter().all(|entry| {
                        entry.name.len() <= 512
                            && (1..=128).contains(&entry.command_type.len())
                            && entry
                                .replacement_operation_id
                                .as_deref()
                                .is_none_or(|id| validate_operation_id(id).is_ok())
                    })
                    && self
                        .current_index
                        .is_none_or(|index| agrees(index, &self.undo_label, &self.undo_target))
                    && agrees(redo_index, &self.redo_label, &self.redo_target)
            })
    }
}

#[derive(Serialize, JsonSchema)]
pub struct LiveHistory {
    profile: u64,
    profile_generation: String,
    source_state: &'static str,
    #[serde(flatten)]
    history: HistorySnapshot,
}

#[derive(Deserialize)]
struct HistoryReply {
    history: Option<HistorySnapshot>,
    error: Option<DesktopIssue>,
}

#[derive(Deserialize)]
struct HistoryStepReply {
    stepped: Option<SteppedLiveHistory>,
    error: Option<DesktopIssue>,
}

impl LiveDesktop {
    pub fn new(client: LiveClient) -> Self {
        Self {
            profile: client.profile().to_path_buf(),
            generation: client.generation().to_owned(),
            capture_enabled: client.capture_enabled(),
            caracal_ammunition_capture: client.caracal_ammunition_capture(),
            kestrel_heat_capture: client.kestrel_heat_capture(),
            crystal_implant_capture: client.crystal_implant_capture(),
            projected_targeting_capture: client.projected_targeting_capture(),
            vexor_drone_capture: client.vexor_drone_capture(),
            vexor_copy_presentation: client.vexor_copy_presentation(),
            caracal_copy: client.caracal_copy(),
            caracal_defaults: client.caracal_defaults(),
            temporary_skill_capture: client.temporary_skill_capture(),
            replace_enabled: client.replace_enabled(),
            live_tab_inventory: client.live_tab_inventory(),
            fit_selection_enabled: client.fit_selection_enabled(),
            kestrel_copy_selection: client.kestrel_copy_selection(),
            kestrel_missile_cargo: client.kestrel_missile_cargo(),
            kestrel_cargo_presentation: client.kestrel_cargo_presentation(),
            restored_kestrel_presentation: client.restored_kestrel_presentation(),
            restored_caracal_presentation: client.restored_caracal_presentation(),
            restored_vexor_presentation: client.restored_vexor_presentation(),
            live_tab_notes: client.live_tab_notes(),
            live_tab_notes_label: client.live_tab_notes_label(),
            live_damage_patterns: client.live_damage_patterns(),
            live_fit_history: client.live_fit_history(),
            history_commands: client.history_commands(),
            logging: client.logging.clone(),
            language: client.language.clone(),
            history_step_enabled: client.history_step_enabled(),
            client: Arc::new(Mutex::new(client)),
        }
    }

    pub fn attach_profile(
        &self,
        preview: &Preview,
        request: AttachProfile,
    ) -> Result<AttachResult, Issue> {
        preview.attach_profile_with(request, |attachment| {
            let directory = attachment.directory_checked()?;
            if directory != self.profile {
                return Err(Issue::new(
                    "profile_not_registered",
                    "profile",
                    "This attached profile is outside the registered managed desktop.",
                    false,
                ));
            }
            if inspect_profile_identity(directory)? != self.generation {
                return Err(Issue::new(
                    "profile_changed",
                    "profile",
                    "The database generation changed. Reopen the managed desktop.",
                    false,
                ));
            }
            Ok(ProfileAccess::ManagedLive {
                profile_generation: self.generation.clone(),
                effective_fit_capture: self.capture_enabled,
                live_caracal_ammunition_capture: self.caracal_ammunition_capture,
                live_kestrel_heat_capture: self.kestrel_heat_capture,
                live_vexor_drone_capture: self.vexor_drone_capture,
                live_vexor_copy_presentation: self.vexor_copy_presentation,
                live_caracal_copy: self.caracal_copy,
                temporary_skill_capture: self.temporary_skill_capture,
                replace_active_fit: self.replace_enabled,
                live_tab_inventory: self.live_tab_inventory,
                live_fit_selection: self.fit_selection_enabled,
                live_tab_notes: self.live_tab_notes,
                live_tab_notes_label: self.live_tab_notes_label,
                live_fit_history: self.live_fit_history,
                step_replacement_history: self.history_step_enabled,
            })
        })
    }

    pub fn live_crystal_implant_capture(&self) -> bool {
        self.crystal_implant_capture
    }

    pub fn startup_language(&self) -> Option<super::live_client::StartupLanguage> {
        self.language.clone()
    }

    pub fn live_kestrel_copy_selection(&self) -> bool {
        self.kestrel_copy_selection
    }

    pub fn live_kestrel_missile_cargo(&self) -> bool {
        self.kestrel_missile_cargo
    }

    pub fn live_kestrel_cargo_presentation(&self) -> bool {
        self.kestrel_cargo_presentation
    }

    pub fn live_caracal_defaults(&self) -> bool {
        self.caracal_defaults
    }

    pub fn live_restored_caracal_presentation(&self) -> bool {
        self.restored_caracal_presentation
    }

    pub fn live_restored_vexor_presentation(&self) -> bool {
        self.restored_vexor_presentation
    }

    pub fn live_restored_kestrel_presentation(&self) -> bool {
        self.restored_kestrel_presentation
    }

    pub fn live_damage_patterns(&self) -> bool {
        self.live_damage_patterns
    }

    pub fn live_history_commands(&self) -> bool {
        self.history_commands
    }

    pub fn live_projected_targeting_capture(&self) -> bool {
        self.projected_targeting_capture
    }

    fn check(&self, attachment: &Attachment, generation: &str) -> Result<(), Issue> {
        if attachment.directory_checked()? != self.profile || generation != self.generation {
            return Err(Issue::new(
                "profile_changed",
                "profile_generation",
                "The request does not identify the registered desktop profile generation.",
                false,
            ));
        }
        Ok(())
    }

    async fn inspect_desktop(
        &self,
        preview: &Preview,
        profile: u64,
        generation: String,
        observation: DesktopObservation,
        include_damage_patterns: bool,
        cancellation: &CancellationToken,
    ) -> Result<Value, Issue> {
        let deadline = Instant::now() + CAPTURE_TIMEOUT;
        let attachment = preview.profiles()?.get(profile)?;
        let desktop = self.clone();
        let field = observation.field();
        let subject = match observation {
            DesktopObservation::Tabs => "tab",
            DesktopObservation::TabNotes | DesktopObservation::TabNotesLabel => "Notes",
            DesktopObservation::History | DesktopObservation::HistoryCommands => "history",
        };
        run_desktop_request(
            deadline,
            cancellation,
            || {
                Issue::new(
                    "desktop_busy",
                    field,
                    format!("The {subject} inspection deadline expired. Retry inspection."),
                    true,
                )
            },
            |_| {
                Issue::new(
                    "desktop_error",
                    field,
                    format!("The {subject} inspection worker stopped. Retry inspection."),
                    true,
                )
            },
            move |cancellation| {
                let mut client = desktop.client.try_lock().map_err(|_| {
                    Issue::new(
                        "desktop_busy",
                        field,
                        "A desktop request is active. Retry inspection.",
                        true,
                    )
                })?;
                desktop.check(&attachment, &generation)?;
                let value = client.inspect(
                    observation,
                    include_damage_patterns,
                    deadline.saturating_duration_since(Instant::now()),
                    &cancellation,
                )?;
                desktop.check(&attachment, &generation)?;
                Ok(value)
            },
        )
        .await
    }

    pub async fn inspect_tabs(
        &self,
        preview: &Preview,
        request: InspectLiveTabs,
        cancellation: &CancellationToken,
    ) -> Result<LiveTabs, Issue> {
        self.inspect_tabs_with_damage_patterns(preview, request, false, cancellation)
            .await
    }

    pub async fn inspect_tabs_with_damage_patterns(
        &self,
        preview: &Preview,
        request: InspectLiveTabs,
        include_damage_patterns: bool,
        cancellation: &CancellationToken,
    ) -> Result<LiveTabs, Issue> {
        let observation = if request.include_notes_label {
            if !request.include_notes {
                return Err(Issue::new(
                    "invalid_notes_request",
                    "include_notes_label",
                    "Set include_notes to true when requesting the Notes tab label.",
                    false,
                ));
            }
            DesktopObservation::TabNotesLabel
        } else if request.include_notes {
            DesktopObservation::TabNotes
        } else {
            DesktopObservation::Tabs
        };
        let value = self
            .inspect_desktop(
                preview,
                request.profile,
                request.profile_generation,
                observation,
                include_damage_patterns,
                cancellation,
            )
            .await?;
        let invalid_reply = || {
            Issue::new(
                "desktop_error",
                observation.field(),
                if include_damage_patterns {
                    "The desktop returned invalid tab or damage pattern details."
                } else if request.include_notes {
                    "The desktop returned an invalid Notes observation."
                } else {
                    "The desktop returned an invalid tab inventory."
                },
                true,
            )
        };
        let reply: TabsReply = serde_json::from_value(value).map_err(|_| invalid_reply())?;
        let tabs = match (reply.tabs, reply.error) {
            (Some(tabs), None) => tabs,
            (None, Some(error)) => return Err(error.into_issue("desktop_error")),
            _ => return Err(invalid_reply()),
        };
        if !tabs.valid()
            || reply.damage_patterns.is_some() != include_damage_patterns
            || reply
                .damage_patterns
                .as_ref()
                .is_some_and(|damage| !damage.agrees_with(&tabs))
            || reply.notes.is_some() != request.include_notes
            || reply.notes_label.is_some()
                != (request.include_notes_label && tabs.active_fit_id.is_some())
            || reply
                .notes_label
                .as_ref()
                .is_some_and(|label| !label.agrees_with(reply.notes.as_ref()))
            || reply
                .notes
                .as_ref()
                .is_some_and(|notes| !notes.agrees_with(&tabs))
            || reply.selection_token.is_some() != self.fit_selection_enabled
            || reply
                .selection_token
                .as_deref()
                .is_some_and(|token| !valid_selection_token(token))
        {
            return Err(invalid_reply());
        }
        Ok(LiveTabs {
            profile: request.profile,
            profile_generation: self.generation.clone(),
            source_state: "effective",
            selection_token: reply.selection_token,
            notes: reply.notes,
            notes_label: reply.notes_label,
            damage_patterns: reply.damage_patterns,
            tabs,
        })
    }

    pub async fn select_fit(
        &self,
        preview: &Preview,
        request: SelectLiveFit,
        cancellation: &CancellationToken,
    ) -> Result<SelectedLiveFit, Issue> {
        if !self.fit_selection_enabled {
            return Err(Issue::new(
                "desktop_unavailable",
                "profile",
                "The registered launcher does not support saved fit selection.",
                false,
            ));
        }
        if request.fit_id <= 0 {
            return Err(Issue::new(
                "invalid_fit_id",
                "fit_id",
                "Supply a positive saved fit ID.",
                false,
            ));
        }
        if !valid_selection_token(&request.selection_token) {
            return Err(Issue::new(
                "invalid_selection_token",
                "selection_token",
                "Supply the token from inspect_live_tabs.",
                false,
            ));
        }
        let attachment = preview.profiles()?.get(request.profile)?;
        let desktop = self.clone();
        let deadline = Instant::now() + CAPTURE_TIMEOUT;
        run_desktop_request(
            deadline,
            cancellation,
            || selection_outcome_unknown("The desktop selection deadline expired."),
            |_| selection_outcome_unknown("The desktop selection worker stopped."),
            move |cancellation| {
                let mut client = desktop.client.try_lock().map_err(|_| {
                    Issue::new(
                        "desktop_busy",
                        "tabs",
                        "A desktop request is active. Retry selection.",
                        true,
                    )
                })?;
                desktop.check(&attachment, &request.profile_generation)?;
                let value = client
                    .select_fit(
                        request.fit_id,
                        &request.selection_token,
                        deadline.saturating_duration_since(Instant::now()),
                        &cancellation,
                    )
                    .map_err(|issue| match issue.code {
                        "outcome_unknown" => {
                            selection_outcome_unknown("The desktop did not confirm selection.")
                        }
                        _ => issue,
                    })?;
                desktop.check(&attachment, &request.profile_generation)?;
                let invalid_reply = || {
                    selection_outcome_unknown("The desktop returned an invalid selection result.")
                };
                let reply: TabSelectionReply =
                    serde_json::from_value(value).map_err(|_| invalid_reply())?;
                let selection = match (reply.selection, reply.error) {
                    (Some(selection), None) if selection.fit_id == request.fit_id => selection,
                    (None, Some(error)) => return Err(error.into_issue("desktop_error")),
                    _ => return Err(invalid_reply()),
                };
                let verified = match selection.outcome {
                    TabSelectionOutcome::PresentationUnconfirmed => selection.tabs.is_none(),
                    _ => selection.tabs.as_ref().is_some_and(|tabs| {
                        tabs.valid() && tabs.active_fit_id == Some(request.fit_id)
                    }),
                };
                if !verified {
                    return Err(invalid_reply());
                }
                Ok(SelectedLiveFit {
                    profile: request.profile,
                    profile_generation: desktop.generation.clone(),
                    selection,
                })
            },
        )
        .await
    }

    pub async fn inspect_history(
        &self,
        preview: &Preview,
        request: InspectLiveHistory,
        cancellation: &CancellationToken,
    ) -> Result<LiveHistory, Issue> {
        self.inspect_history_with_commands(preview, request, false, cancellation)
            .await
    }

    pub async fn inspect_history_with_commands(
        &self,
        preview: &Preview,
        request: InspectLiveHistory,
        include_commands: bool,
        cancellation: &CancellationToken,
    ) -> Result<LiveHistory, Issue> {
        let observation = if include_commands {
            DesktopObservation::HistoryCommands
        } else {
            DesktopObservation::History
        };
        let value = self
            .inspect_desktop(
                preview,
                request.profile,
                request.profile_generation,
                observation,
                false,
                cancellation,
            )
            .await?;
        let invalid_reply = || {
            Issue::new(
                "desktop_error",
                "history",
                "The desktop returned an invalid command history.",
                true,
            )
        };
        let reply: HistoryReply = serde_json::from_value(value).map_err(|_| invalid_reply())?;
        let history = match (reply.history, reply.error) {
            (Some(history), None) if history.valid(include_commands) => history,
            (None, Some(error)) => return Err(error.into_issue("desktop_error")),
            _ => return Err(invalid_reply()),
        };
        Ok(LiveHistory {
            profile: request.profile,
            profile_generation: self.generation.clone(),
            source_state: "effective",
            history,
        })
    }

    pub async fn capture_fit(
        &self,
        preview: &Preview,
        request: CaptureLiveFit,
        cancellation: &CancellationToken,
    ) -> Result<CaptureResult, Issue> {
        self.capture(preview, request, false, cancellation).await
    }

    pub async fn capture_projected_targeting(
        &self,
        preview: &Preview,
        request: CaptureLiveFit,
        cancellation: &CancellationToken,
    ) -> Result<CaptureResult, Issue> {
        self.capture(preview, request, true, cancellation).await
    }

    async fn capture(
        &self,
        preview: &Preview,
        request: CaptureLiveFit,
        projected_targeting: bool,
        cancellation: &CancellationToken,
    ) -> Result<CaptureResult, Issue> {
        let deadline = Instant::now() + CAPTURE_TIMEOUT;
        let attachment = preview.profiles()?.get(request.profile)?;
        let desktop = self.clone();
        let workspace = request.workspace;
        let (capture, save_base) = run_desktop_request(
            deadline,
            cancellation,
            || {
                Issue::new(
                    "desktop_busy",
                    "fit",
                    "The desktop capture deadline expired. Retry capture.",
                    true,
                )
            },
            |_| {
                Issue::new(
                    "desktop_error",
                    "fit",
                    "The desktop capture worker stopped. Retry capture.",
                    true,
                )
            },
            move |cancellation| {
                let mut client = desktop.client.try_lock().map_err(|_| {
                    Issue::new(
                        "desktop_busy",
                        "profile",
                        "A desktop request is active. Retry capture.",
                        true,
                    )
                })?;
                desktop.check(&attachment, &request.profile_generation)?;
                let reply = client.capture_active_fit(
                    projected_targeting,
                    deadline.saturating_duration_since(Instant::now()),
                    &cancellation,
                )?;
                desktop.check(&attachment, &request.profile_generation)?;
                let reply: CaptureReply = serde_json::from_value(reply).map_err(|_| {
                    Issue::new(
                        "desktop_error",
                        "fit",
                        "The desktop capture reply was invalid.",
                        true,
                    )
                })?;
                match (reply.capture, reply.error) {
                    (Some(capture), None) => Ok((capture, reply.save_base)),
                    (None, Some(error)) => Err(error.into_issue("desktop_error")),
                    _ => Err(Issue::new(
                        "desktop_error",
                        "fit",
                        "The desktop returned an ambiguous capture reply.",
                        true,
                    )),
                }
            },
        )
        .await?;
        capture.check_protocol(self.temporary_skill_capture)?;
        capture.check_targeting_request(projected_targeting)?;
        if capture.kestrel_heat && (capture.ship_type_id != KESTREL || !self.kestrel_heat_capture) {
            return Err(Issue::new(
                "desktop_mismatch",
                "fit",
                "The desktop returned Kestrel Heat outside its negotiated capture capability.",
                false,
            ));
        }
        let crystal = capture.crystal_implants.is_some();
        if capture.ship_type_id == KESTREL
            && capture.cargo.is_some()
            && (!self.kestrel_missile_cargo
                || capture.kestrel_heat
                || crystal
                || projected_targeting
                || save_base.is_some())
        {
            return Err(Issue::new(
                "desktop_mismatch",
                "fit.cargo",
                "The desktop returned cargo outside the negotiated read-only Kestrel hold scope.",
                false,
            ));
        }
        if crystal
            && (capture.ship_type_id != KESTREL
                || capture.kestrel_heat
                || !self.crystal_implant_capture)
        {
            return Err(Issue::new(
                "desktop_mismatch",
                "fit",
                "The desktop returned implants outside its negotiated Crystal capture capability.",
                false,
            ));
        }
        let (settings, settings_source, settings_provenance) = capture.resolved_settings()?;
        let fit = capture.fitting()?;
        capture.check_temporary_skills()?;
        let read_only_capability = match capture.ship_type_id {
            CARACAL => Some((self.caracal_ammunition_capture, "Caracal")),
            VEXOR => Some((self.vexor_drone_capture, "Vexor")),
            KESTREL if capture.kestrel_heat => Some((self.kestrel_heat_capture, "Kestrel Heat")),
            KESTREL if crystal => Some((self.crystal_implant_capture, "Crystal Kestrel")),
            KESTREL if projected_targeting => Some((
                self.projected_targeting_capture,
                "projected targeting Kestrel",
            )),
            _ => None,
        };
        let scenario = if let Some((negotiated, hull)) = read_only_capability {
            if !negotiated || save_base.is_some() {
                return Err(Issue::new(
                    "desktop_mismatch",
                    "fit",
                    format!(
                        "The desktop returned a {hull} outside its negotiated read-only capture capability."
                    ),
                    false,
                ));
            }
            if capture.ship_type_id == CARACAL
                && settings.security == "nullsec"
                && !self.caracal_defaults
            {
                return Err(Issue::new(
                    "desktop_mismatch",
                    "fit.settings",
                    "The desktop returned a default Caracal without live_caracal_defaults.",
                    false,
                ));
            }
            capture.check_all_five(hull, crystal)?;
            if crystal {
                check_crystal_modules(&fit)?;
            } else if projected_targeting {
                check_kestrel(&fit).map_err(Issue::from)?;
            } else if capture.kestrel_heat {
                crate::refine_rack_heat::check_saved_fit(&fit).map_err(Issue::from)?;
            } else if capture.ship_type_id == VEXOR {
                check_archived_shape(&fit)?;
            } else {
                crate::refine_fitted_ammunition::check_caracal(&fit, false).map_err(Issue::from)?;
            }
            // Every explicit level equals the default. Keep the actual
            // levels in provenance and use the compact equivalent for calculation.
            settings.scenario(Pilot {
                default_skill_level: 5,
                skill_levels: Default::default(),
            })
        } else {
            let scenario = settings.scenario(capture.pilot.clone());
            preview
                .engine
                .check_captured_fitting(&fit, &scenario)
                .map_err(Issue::from)?;
            scenario
        };
        let (effective_revision, pilot_revision, settings_revision) =
            capture.fingerprints(&self.generation, &fit, settings, settings_provenance)?;
        let save_base = match save_base {
            Some(observation) if observation.effective_revision == effective_revision => {
                observation.save_base
            }
            Some(_) => {
                return Err(Issue::new(
                    "desktop_mismatch",
                    "save_base",
                    "The saved base and effective capture refer to different observations.",
                    true,
                ));
            }
            None if capture.ship_type_id == KESTREL && !fit.cargo.is_empty() => {
                Some(super::model::LiveSaveBase::Unavailable {
                    code: "unsupported_replace".into(),
                    field: "fit.cargo".into(),
                    detail: "A live Kestrel with loose missiles cannot be replaced. To save a named copy, use capture_fit on a registered offline profile.".into(),
                })
            }
            None => None,
        };
        let crystal_fit_order = capture.crystal_fit_order();
        let (skill_edits, unlearned_skill_ids) = capture
            .details
            .map(|details| (details.skill_edits, details.unlearned_skill_ids))
            .unwrap_or_default();
        let scenario_hash = content_hash(&scenario, "scenario")?.into();
        let origin = LiveSource {
            kestrel_heat: capture.kestrel_heat,
            projected_targeting,
            crystal_fit_order,
            crystal_implants: capture
                .crystal_implants
                .map(|implants| CrystalImplantContext {
                    source: scenario.implant_source,
                    character_implants: implants.character,
                }),
            provenance: LiveProvenance {
                source_state: "effective",
                profile: request.profile,
                profile_generation: self.generation.clone(),
                fit_id: capture.fit_id,
                effective_revision,
                save_base,
                open_fit_ids: capture.open_fit_ids,
                pilot_id: capture.pilot_id,
                pilot_name: capture.pilot_name,
                pilot_revision,
                pilot: capture.pilot,
                pilot_has_temporary_skill_edits: !skill_edits.is_empty(),
                pilot_skill_edits: skill_edits,
                pilot_unlearned_skill_ids: unlearned_skill_ids,
                settings,
                settings_source,
                settings_provenance,
                settings_revision,
            },
            scenario: Arc::new(scenario),
            scenario_hash,
        };
        let mut revision = Revision::new(
            None,
            capture.title.into(),
            RevisionSource::Live(Arc::new(origin)),
            Arc::new(fit),
        )?;
        revision.projected_modules = capture.targeting_projections.unwrap_or_default();
        let mut workspaces = preview.lock()?;
        if cancellation.is_cancelled() {
            return Err(Issue::new(
                "cancelled",
                "fit",
                "Capture was cancelled.",
                true,
            ));
        }
        let workspace = workspaces.select(workspace)?;
        let revision = workspaces.insert(workspace, revision)?;
        Ok(CaptureResult {
            workspace,
            revision,
        })
    }

    pub async fn step_history(
        &self,
        preview: &Preview,
        request: StepLiveHistory,
        cancellation: &CancellationToken,
    ) -> Result<SteppedLiveHistory, Issue> {
        request.step.validate()?;
        let deadline = Instant::now() + SAVE_TIMEOUT;
        let attachment = preview.profiles()?.get(request.profile)?;
        let desktop = self.clone();
        run_desktop_request(
            deadline,
            cancellation,
            || Issue::new(
                "outcome_unknown", "step.operation_id",
                "The desktop history deadline expired. Recover the operation receipt before retrying.", true,
            ),
            |_| {
                Issue::new(
                    "outcome_unknown",
                    "step.operation_id",
                    "The history worker stopped. Recover the operation receipt.",
                    true,
                )
            },
            move |cancellation| {
                let mut client = desktop.client.try_lock().map_err(|_| {
                    Issue::new(
                        "desktop_busy",
                        "history",
                        "A desktop request is active. Retry the same history step.",
                        true,
                    )
                })?;
                desktop.check(&attachment, &request.step.profile_generation)?;
                let reply = client.step_history(
                    &request.step,
                    deadline.saturating_duration_since(Instant::now()),
                    &cancellation,
                )?;
                desktop.check(&attachment, &request.step.profile_generation)?;
                let unknown = || {
                    Issue::new(
                        "outcome_unknown",
                        "step.operation_id",
                        "The desktop returned an invalid history step reply. Recover the receipt.",
                        true,
                    )
                };
                let reply: HistoryStepReply =
                    serde_json::from_value(reply).map_err(|_| unknown())?;
                match (reply.stepped, reply.error) {
                    (Some(stepped), None)
                        if stepped.receipt.operation_id == request.step.operation_id
                            && stepped.receipt.profile_generation
                                == request.step.profile_generation
                            && stepped.receipt.saved_fit_id == request.step.fit_id
                            && stepped
                                .receipt
                                .history_step
                                .as_ref()
                                .is_some_and(|step| step.direction == request.step.direction)
                            && stepped.presentation_matches_outcome() =>
                    {
                        Ok(stepped)
                    }
                    (None, Some(error)) => Err(error.into_issue("outcome_unknown")),
                    _ => Err(unknown()),
                }
            },
        )
        .await
    }

    pub async fn save(
        &self,
        preview: &Preview,
        request: SaveFit,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult, Issue> {
        let deadline = Instant::now() + SAVE_TIMEOUT;
        let attachment = preview.profiles()?.get(request.profile)?;
        self.check(&attachment, &request.profile_generation)?;
        let capture = preview.resolve_save(request)?;
        capture
            .command
            .check_live_cargo(!capture.cargo_edits.is_empty())?;
        if capture.crystal_implant_source.is_some() {
            return Err(crystal_copy_offline_only());
        }
        if capture.command.candidate.ship_type_id == VEXOR {
            return Err(Issue::new(
                "unsupported_capture_scope",
                "revision",
                "Use a registered offline profile to save the committed Vexor candidate.",
                false,
            ));
        }
        if capture.command.candidate.ship_type_id == CARACAL && !self.caracal_copy {
            return Err(Issue::new(
                "desktop_unavailable",
                "profile",
                "This desktop lacks Caracal copy support. Use a managed desktop that advertises live_caracal_copy.",
                false,
            ));
        }
        if capture.caracal_defaults && !self.caracal_defaults {
            return Err(Issue::new(
                "desktop_unavailable",
                "profile",
                "Use a registered offline profile or a desktop with live_caracal_defaults to copy this saved Caracal.",
                false,
            ));
        }
        let desktop = self.clone();
        run_desktop_request(
            deadline,
            cancellation,
            save_timeout,
            join_error,
            move |cancellation| {
                let mut client = desktop.client.try_lock().map_err(|_| {
                    Issue::new(
                        "profile_busy",
                        "profile",
                        "A desktop request is active.",
                        true,
                    )
                })?;
                desktop.check(&attachment, &capture.command.profile_generation)?;
                let timeout = deadline.saturating_duration_since(Instant::now());
                let reply =
                    if let Some((expected, captured_effective)) = &capture.effective_revisions {
                        let base = super::ReplacementBase {
                            source_revision: capture.source_revision,
                            pilot_revision: capture.pilot_revision,
                            effective_revision: captured_effective.clone(),
                        };
                        client.replace(&capture.command, expected, &base, timeout, &cancellation)?
                    } else {
                        client.save_scoped(
                            &capture.command,
                            &capture.source_revision,
                            &capture.pilot_revision,
                            capture.caracal_defaults,
                            timeout,
                            &cancellation,
                        )?
                    };
                let reply: SaveReply = serde_json::from_value(reply).map_err(|error| {
                    Issue::new(
                        "outcome_unknown",
                        "save",
                        format!("The desktop reply was invalid. Recover the receipt. {error}"),
                        true,
                    )
                })?;
                reply.into_result()
            },
        )
        .await
    }

    pub async fn recover(
        &self,
        preview: &Preview,
        request: RecoverSaveReceipt,
        cancellation: &CancellationToken,
    ) -> Result<SaveResult<ScopedSaveReceipt>, Issue> {
        let deadline = Instant::now() + SAVE_TIMEOUT;
        let attachment = preview.profiles()?.get(request.profile)?;
        self.check(&attachment, &request.profile_generation)?;
        let profile = request.profile;
        let apply = request.apply_to_desktop;
        let (mut stored, scope) =
            Preview::recover_attached_receipt(attachment.clone(), request, cancellation).await?;
        if apply
            && (stored.receipt.deleted.is_some()
                || stored.receipt.history_step.is_some()
                || stored.receipt.notes_edited
                || stored.receipt.combat_profiles_selected
                || stored.receipt.selected_pilot.is_some()
                || matches!(
                    scope,
                    ReceiptScope::RestoredWithUnsafeNotes
                        | ReceiptScope::KestrelCargo
                        | ReceiptScope::ManualCaracal
                        | ReceiptScope::CrystalCopy
                ))
        {
            stored.outcome = SaveOutcome::Partial;
            let detail = if stored.receipt.history_step.is_some() {
                "The history receipt records the committed step. Inspect the current fit and its history in Pyfa."
            } else if stored.receipt.notes_edited {
                "The receipt records the committed notes edit. Use capture_fit to inspect the current saved notes."
            } else if stored.receipt.combat_profiles_selected {
                "Use capture_fit with combat_profiles=true to inspect the saved selections."
            } else if stored.receipt.selected_pilot.is_some() {
                "The pilot selection committed. Recapture the fit to verify its saved pilot."
            } else if scope == ReceiptScope::RestoredWithUnsafeNotes {
                stored
                    .issues
                    .retain(|issue| issue.code != "desktop_open_pending");
                OPEN_RESTORED_NOTES
            } else if scope == ReceiptScope::ManualCaracal {
                OPEN_SAVED_CARACAL
            } else if scope == ReceiptScope::KestrelCargo {
                manual_kestrel_open(&stored.receipt)
            } else if scope == ReceiptScope::CrystalCopy {
                OPEN_SAVED_CRYSTAL
            } else {
                "Use browse_saved_fits to inspect the profile after deletion."
            };
            stored.issues.push(Issue::new(
                "desktop_presentation_unsupported",
                "apply_to_desktop",
                detail,
                false,
            ));
            return Ok(stored);
        }
        if !apply || !matches!(stored.saved_revision_status, SavedRevisionStatus::Verified) {
            return Ok(stored);
        }
        let desktop = self.clone();
        let desktop_attachment = attachment.clone();
        let receipt = stored.receipt.receipt.clone();
        let copy_hull = scope.copy_hull();
        let vexor = copy_hull == Some(VEXOR);
        let kestrel_cargo = scope.presents_kestrel_cargo();
        let guarded =
            vexor || kestrel_cargo || copy_hull == Some(CARACAL) || scope.restored_cruiser();
        let presented = run_desktop_request(
            deadline,
            cancellation,
            || if guarded { uncertain_presentation(save_timeout()) } else { save_timeout() },
            |error| if guarded { uncertain_presentation(join_error(error)) } else { join_error(error) },
            move |cancellation| {
                let mut client = desktop.client.try_lock().map_err(|_| {
                    Issue::new(
                        "profile_busy",
                        "profile",
                        "A desktop request is active.",
                        true,
                    )
                })?;
                if scope == ReceiptScope::DefaultCaracalCopy && !desktop.caracal_defaults {
                    return Err(Issue::new(
                        "desktop_presentation_unsupported",
                        "presentation",
                        "The copy is verified. Reattach with live_caracal_defaults or open the saved Caracal in Pyfa's Ship Browser.",
                        false,
                    ));
                }
                if !desktop.caracal_copy && copy_hull == Some(CARACAL) {
                    return Err(Issue::new(
                        "desktop_presentation_unsupported",
                        "presentation",
                        "The receipt is verified. Present this Caracal copy with a desktop that advertises live_caracal_copy.",
                        false,
                    ));
                }
                if guarded {
                    if scope == ReceiptScope::RestoredCaracal && !desktop.restored_caracal_presentation {
                        return Err(Issue::new(
                            "desktop_presentation_unsupported",
                            "presentation",
                            "The restored Caracal is verified. Reattach with live_restored_caracal_presentation or open the fit in Pyfa's Ship Browser.",
                            false,
                        ));
                    }
                    if scope == ReceiptScope::RestoredVexor && !desktop.restored_vexor_presentation {
                        return Err(Issue::new(
                            "desktop_presentation_unsupported",
                            "presentation",
                            "The restored Vexor is verified. Reattach with live_restored_vexor_presentation or open the fit in Pyfa's Ship Browser.",
                            false,
                        ));
                    }
                    if scope == ReceiptScope::RestoredKestrelCargo && !desktop.restored_kestrel_presentation {
                        return Err(Issue::new(
                            "desktop_presentation_unsupported",
                            "presentation",
                            "The restored Kestrel is verified. Reattach with live_restored_kestrel_presentation or open the fit in Pyfa's Ship Browser.",
                            false,
                        ));
                    }
                    if kestrel_cargo && !desktop.kestrel_cargo_presentation {
                        return Err(Issue::new(
                            "desktop_presentation_unsupported",
                            "presentation",
                            "The receipt is verified. Reattach with live_kestrel_cargo_presentation or open the saved Kestrel in Pyfa's Ship Browser.",
                            false,
                        ));
                    }
                    if vexor && !desktop.vexor_copy_presentation {
                        return Err(Issue::new(
                            "desktop_presentation_unsupported",
                            "presentation",
                            "Use a managed desktop that advertises live_vexor_copy_presentation to present this verified Vexor copy.",
                            false,
                        ));
                    }
                    desktop.check(&desktop_attachment, &receipt.profile_generation)?;
                }
                let reply = client
                    .present(
                        &receipt,
                        scope,
                        deadline.saturating_duration_since(Instant::now()),
                        &cancellation,
                    )
                    .map_err(|issue| {
                        if guarded && matches!(issue.code, "outcome_unknown" | "desktop_unavailable") {
                            uncertain_presentation(issue)
                        } else {
                            issue
                        }
                    })?;
                let reply: SaveReply = serde_json::from_value(reply).map_err(|error| {
                    let issue = Issue::new(
                        "presentation_pending",
                        "presentation",
                        error.to_string(),
                        true,
                    );
                    if guarded { uncertain_presentation(issue) } else { issue }
                })?;
                let result = reply.into_presentation_result()?;
                if result.receipt != receipt {
                    let issue = Issue::new(
                        "desktop_mismatch",
                        "presentation",
                        "The desktop returned a different receipt.",
                        false,
                    );
                    return Err(if guarded { uncertain_presentation(issue) } else { issue });
                }
                if guarded {
                    if !matches!(result.desktop_visibility, DesktopVisibility::Applied)
                        || !matches!(result.saved_revision_status, SavedRevisionStatus::Verified)
                    {
                        return Err(uncertain_presentation(Issue::new(
                            "presentation_pending",
                            "presentation",
                            "The desktop did not confirm the requested receipt presentation.",
                            true,
                        )));
                    }
                    desktop.check(&desktop_attachment, &receipt.profile_generation)
                        .map_err(uncertain_presentation)?;
                }
                Ok(result)
            },
        )
        .await;
        match presented {
            Ok(result) => Ok(result.map_receipt(ScopedSaveReceipt::from)),
            Err(mut issue) => {
                let verification = if guarded {
                    verify_presentation_receipt(
                        attachment,
                        profile,
                        &stored.receipt,
                        deadline,
                        cancellation,
                    )
                    .await
                } else {
                    Ok(())
                };
                let verified = verification.is_ok();
                issue.field = "presentation".into();
                stored
                    .issues
                    .retain(|issue| issue.code != "desktop_open_pending");
                if let Err(verification_issue) = verification
                    && verification_issue.code != issue.code
                {
                    stored.issues.push(verification_issue);
                }
                stored.issues.push(issue);
                Ok(SaveResult::committed(
                    stored.receipt,
                    DesktopVisibility::Pending,
                    stored.open_action,
                    verified,
                    stored.issues,
                ))
            }
        }
    }
}

pub(super) struct LiveSource {
    pub(super) kestrel_heat: bool,
    pub(super) projected_targeting: bool,
    pub(super) crystal_implants: Option<CrystalImplantContext>,
    pub(super) crystal_fit_order: Option<[TypeId; 6]>,
    pub(super) provenance: LiveProvenance,
    pub(super) scenario: Arc<crate::Scenario>,
    pub(super) scenario_hash: [u8; 32],
}

#[derive(Deserialize)]
struct CaptureReply {
    capture: Option<ActiveFit>,
    save_base: Option<LiveObservation>,
    error: Option<DesktopIssue>,
}

#[derive(Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LiveObservation {
    effective_revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    save_base: Option<super::model::LiveSaveBase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    undo_history_revision: Option<String>,
}

pub(crate) fn inspect_live_replacement(
    live: &super::ManagedLiveProfile,
    bytes: &[u8],
) -> Result<LiveObservation, Issue> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Inspection {
        capture: ActiveFit,
        include_saved_base: bool,
        #[serde(default)]
        undo_history: bool,
    }
    let inspection: Inspection = serde_json::from_slice(bytes).map_err(|_| {
        Issue::new(
            "invalid_input",
            "capture",
            "Invalid completed desktop capture.",
            false,
        )
    })?;
    let capture = inspection.capture;
    if capture.kestrel_heat
        || capture.cargo.is_some()
        || capture.crystal_implants.is_some()
        || capture.targeting_projections.is_some()
        || matches!(capture.ship_type_id, CARACAL | VEXOR)
    {
        return Err(Issue::new(
            "unsupported_captured_fit",
            "fit",
            "This effective fit has read-only capture scope and cannot supply a live save base.",
            false,
        ));
    }
    capture.check_protocol(true)?;
    capture.check_temporary_skills()?;
    let (settings, _, provenance) = capture.resolved_settings()?;
    let fit = capture.fitting()?;
    let generation = live.generation()?;
    let (effective_revision, _, _) =
        capture.fingerprints(&generation, &fit, settings, provenance)?;
    let save_base = inspection.include_saved_base.then(|| {
        use super::model::LiveSaveBase;
        let verified = (|| {
            if capture
                .details
                .as_ref()
                .is_none_or(|d| !d.skill_edits.is_empty() || !d.unlearned_skill_ids.is_empty())
                || capture.pilot.default_skill_level != 3
                || capture.pilot.skill_levels.get(&3319) != Some(&4)
            {
                return Err(Issue::new(
                    "unsupported_pilot",
                    "fit.pilot",
                    "A live save needs the clean, saved level-4 launcher pilot.",
                    false,
                ));
            }
            let saved = live.capture_saved_source(capture.fit_id, inspection.undo_history)?;
            let source = &saved.origin.provenance;
            let equivalent_pilot = source.pilot.default_skill_level
                == capture.pilot.default_skill_level
                && source
                    .pilot
                    .skill_levels
                    .keys()
                    .chain(capture.pilot.skill_levels.keys())
                    .all(|id| {
                        source
                            .pilot
                            .skill_levels
                            .get(id)
                            .unwrap_or(&source.pilot.default_skill_level)
                            == capture
                                .pilot
                                .skill_levels
                                .get(id)
                                .unwrap_or(&capture.pilot.default_skill_level)
                    });
            if saved.title != capture.title
                || source.pilot_id != capture.pilot_id
                || source.pilot_name != capture.pilot_name
                || !equivalent_pilot
                || content_hash(&fit, "fit")? != content_hash(&saved.fit, "fit")?
                || content_hash(&source.settings, "settings")?
                    != content_hash(&settings, "settings")?
            {
                return Err(Issue::new(
                    "desktop_mismatch",
                    "save_base",
                    "The effective fit, pilot or settings differ from the saved graph.",
                    true,
                ));
            }
            Ok(LiveSaveBase::Eligible {
                saved_fit_revision: source.saved_fit_revision.clone(),
                pilot_revision: source.pilot_revision.clone(),
            })
        })();
        verified.unwrap_or_else(|issue: Issue| LiveSaveBase::Unavailable {
            code: issue.code.to_owned(),
            field: issue.field,
            detail: issue.detail,
        })
    });
    // History can accept Pyfa's timestamp changes. Never publish its token
    // as a saved source revision usable by an ordinary replacement request.
    let (save_base, undo_history_revision) = if inspection.undo_history {
        let revision = match save_base {
            Some(super::model::LiveSaveBase::Eligible {
                saved_fit_revision, ..
            }) => Some(saved_fit_revision),
            _ => None,
        };
        (None, revision)
    } else {
        (save_base, None)
    };
    Ok(LiveObservation {
        effective_revision,
        save_base,
        undo_history_revision,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActiveFit {
    fit_id: u64,
    ship_type_id: TypeId,
    title: String,
    modules: Vec<ActiveModule>,
    cargo: Option<Vec<CargoStack>>,
    drones: Option<Vec<DroneStack>>,
    pilot_id: u64,
    pilot_name: String,
    open_fit_ids: Vec<u64>,
    pilot: Pilot,
    details: Option<ActiveDetails>,
    #[serde(default)]
    kestrel_heat: bool,
    crystal_implants: Option<ActiveCrystalImplants>,
    targeting_projections: Option<Vec<ModuleProjection>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActiveCrystalImplants {
    // Older launchers only supply slot-sorted rows for the pane and calculation.
    fit_order: Option<[TypeId; 6]>,
    fit: Vec<FitImplant>,
    character: Vec<FitImplant>,
}

impl ActiveCrystalImplants {
    fn check(&self) -> Result<(), Issue> {
        let expected =
            |rows: &[FitImplant], use_fit| {
                rows.len() == HIGH_GRADE_CRYSTALS.len()
                    && rows.iter().zip(HIGH_GRADE_CRYSTALS).enumerate().all(
                        |(slot, (row, type_id))| {
                            row.type_id == type_id && row.active == Some(use_fit || slot != 5)
                        },
                    )
            };
        if let Some(mut order) = self.fit_order {
            order.sort_unstable();
            if order != HIGH_GRADE_CRYSTALS {
                return Err(Issue::new(
                    "desktop_mismatch",
                    "fit.implants",
                    "The training order must contain each captured Crystal implant once.",
                    false,
                ));
            }
        }
        if !expected(&self.fit, true) || !expected(&self.character, false) {
            return Err(Issue::new(
                "unsupported_live_fit",
                "fit.implants",
                "Use all six active High-grade Crystal implants on the fit and the same implants on the pilot with only Omega disabled.",
                false,
            ));
        }
        Ok(())
    }
}

fn check_crystal_modules(fit: &Fit) -> Result<(), Issue> {
    let modules = [
        (499, 0, ModuleState::Active, Some(210)),
        (499, 1, ModuleState::Active, Some(210)),
        (499, 2, ModuleState::Active, Some(210)),
        (499, 3, ModuleState::Active, Some(210)),
        (439, 0, ModuleState::Active, None),
        (399, 1, ModuleState::Active, None),
        (1195, 2, ModuleState::Online, None),
        (377, 3, ModuleState::Online, None),
        (12274, 0, ModuleState::Online, None),
        (2046, 1, ModuleState::Online, None),
    ];
    if fit.modules.len() != modules.len()
        || !fit
            .modules
            .iter()
            .zip(modules)
            .all(|(module, (type_id, slot, state, charge))| {
                (
                    module.type_id,
                    module.slot_index,
                    module.state,
                    module.charge_type_id,
                ) == (type_id, Some(slot), Some(state), charge)
            })
    {
        return Err(Issue::new(
            "unsupported_live_fit",
            "fit.modules",
            "Use the Crystal Kestrel's four active Scourge-loaded launchers and the qualified medium and low racks.",
            false,
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActiveDetails {
    skill_edits: Vec<LiveSkillEdit>,
    unlearned_skill_ids: Vec<TypeId>,
    settings: ActiveSettings,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActiveSettings {
    security: String,
    default_security: bool,
    implant_source: String,
    default_damage_pattern: bool,
    factor_reload: bool,
    strict_skill_levels: bool,
    spool_scale: f64,
    incoming_damage_weights: [f64; 4],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActiveModule {
    type_id: TypeId,
    charge_type_id: Option<TypeId>,
    slot_index: u32,
    state: i32,
}

impl ActiveFit {
    fn check_targeting_request(&self, requested: bool) -> Result<(), Issue> {
        let invalid_reply = || {
            Issue::new(
                "desktop_mismatch",
                "fit.projected_modules",
                "The capture reply differs from the requested live targeting scope.",
                false,
            )
        };
        match (&self.targeting_projections, requested) {
            (None, false) => Ok(()),
            (Some(rows), true)
                if self.ship_type_id == KESTREL
                    && !self.kestrel_heat
                    && self.crystal_implants.is_none()
                    && rows.len() <= 1
                    && rows.iter().all(|row| {
                        row.type_id == PAINTER
                            && row.charge_type_id.is_none()
                            && matches!(row.state, ModuleState::Active | ModuleState::Offline)
                            && matches!(row.range_m, None | Some(RANGE_M))
                    }) =>
            {
                Ok(())
            }
            _ => Err(invalid_reply()),
        }
    }

    fn fingerprints(
        &self,
        generation: &str,
        fit: &Fit,
        settings: Settings,
        provenance: LiveSettingsProvenance,
    ) -> Result<(String, String, String), Issue> {
        let (edits, unlearned) = self
            .details
            .as_ref()
            .map(|d| (d.skill_edits.as_slice(), d.unlearned_skill_ids.as_slice()))
            .unwrap_or_default();
        let settings_revision = format!("{:x}", content_hash(&(settings, provenance), "settings")?);
        let pilot = (
            self.pilot_id,
            &self.pilot_name,
            &self.pilot,
            edits,
            unlearned,
        );
        let pilot_revision = format!(
            "{:x}",
            if let Some(implants) = &self.crystal_implants {
                content_hash(&(pilot, &implants.character), "pilot")?
            } else {
                content_hash(&pilot, "pilot")?
            }
        );
        let effective = (
            generation,
            self.fit_id,
            &self.title,
            fit,
            &pilot_revision,
            &settings_revision,
        );
        let effective_revision = format!(
            "{:x}",
            if let Some(rows) = &self.targeting_projections {
                content_hash(&("live_projected_targeting", effective, rows), "fit")?
            } else if let Some(order) = self.crystal_fit_order() {
                content_hash(&("live_crystal_fit_order", effective, order), "fit")?
            } else {
                content_hash(&effective, "fit")?
            }
        );
        Ok((effective_revision, pilot_revision, settings_revision))
    }
    fn crystal_fit_order(&self) -> Option<[TypeId; 6]> {
        self.crystal_implants.as_ref()?.fit_order
    }

    fn check_protocol(&self, temporary_skill_capture: bool) -> Result<(), Issue> {
        if temporary_skill_capture != self.details.is_some() {
            return Err(Issue::new(
                "desktop_mismatch",
                "fit",
                "The capture reply differs from the negotiated desktop capability.",
                false,
            ));
        }
        if !temporary_skill_capture && self.pilot.skill_levels.get(&3319) != Some(&4) {
            return Err(Issue::new(
                "unsupported_pilot",
                "fit.pilot",
                "Update the managed launcher to capture this pilot.",
                false,
            ));
        }
        Ok(())
    }

    fn resolved_settings(&self) -> Result<(Settings, &'static str, LiveSettingsProvenance), Issue> {
        let Some(details) = &self.details else {
            // The earlier live adapter only reported fits that passed its default-settings guard.
            let default = "qualified_defaults";
            return Ok((
                SETTINGS,
                default,
                LiveSettingsProvenance {
                    security: default,
                    implant_source: default,
                    factor_reload: default,
                    strict_skill_levels: default,
                    spool_scale: default,
                    incoming_damage_weights: default,
                },
            ));
        };
        let settings = &details.settings;
        let qualified = if self.crystal_implants.is_some() {
            Settings {
                implant_source: if settings.implant_source == "character" {
                    "character"
                } else {
                    "fit"
                },
                ..LOCAL_SETTINGS
            }
        } else if self.ship_type_id == CARACAL && settings.default_security {
            SETTINGS
        } else if self.kestrel_heat
            || self.targeting_projections.is_some()
            || matches!(self.ship_type_id, CARACAL | VEXOR)
        {
            LOCAL_SETTINGS
        } else {
            SETTINGS
        };
        if settings.security != qualified.security
            || settings.implant_source != qualified.implant_source
            || settings.factor_reload
            || !settings.strict_skill_levels
            || settings.spool_scale != 1.0
            || settings.incoming_damage_weights != qualified.incoming_damage_weights
        {
            return Err(Issue::new(
                "unsupported_fit_settings",
                "fit.settings",
                format!(
                    "Effective settings are {} with {} implants. Capture requires {}, {} implants, Factor Reload off, strict skills, default spool and uniform incoming damage.",
                    settings.security,
                    settings.implant_source,
                    qualified.security,
                    qualified.implant_source
                ),
                false,
            ));
        }
        Ok((
            Settings {
                security: qualified.security,
                implant_source: qualified.implant_source,
                factor_reload: settings.factor_reload,
                strict_skill_levels: settings.strict_skill_levels,
                spool_scale: Some(settings.spool_scale),
                incoming_damage_weights: settings.incoming_damage_weights,
                spool: None,
            },
            "live_pyfa",
            LiveSettingsProvenance {
                security: if settings.default_security {
                    "pyfa_default"
                } else {
                    "fit"
                },
                implant_source: "fit",
                factor_reload: "pyfa_fitting_options",
                strict_skill_levels: "pyfa_eos_settings",
                spool_scale: "pyfa_eos_settings",
                incoming_damage_weights: if settings.default_damage_pattern {
                    "pyfa_default"
                } else {
                    "fit"
                },
            },
        ))
    }

    fn check_all_five(&self, hull: &str, custom: bool) -> Result<(), Issue> {
        let named_pilot = if custom {
            !self.pilot_name.is_empty() && !matches!(self.pilot_name.as_str(), "All 0" | "All 5")
        } else {
            self.pilot_name == "All 5"
        };
        if !named_pilot
            || self.pilot.default_skill_level != 5
            || self.pilot.skill_levels.values().any(|&level| level != 5)
            || self.details.as_ref().is_none_or(|details| {
                !details.skill_edits.is_empty() || !details.unlearned_skill_ids.is_empty()
            })
        {
            return Err(Issue::new(
                "unsupported_pilot",
                "fit.pilot",
                if custom {
                    "Live Crystal Kestrel capture requires a saved custom All 5 pilot.".into()
                } else {
                    format!("Live {hull} capture requires Pyfa's built-in All 5 pilot.")
                },
                false,
            ));
        }
        Ok(())
    }

    fn check_temporary_skills(&self) -> Result<(), Issue> {
        let Some(details) = &self.details else {
            return Ok(());
        };
        let unlearned = &details.unlearned_skill_ids;
        if unlearned.windows(2).any(|ids| ids[0] >= ids[1])
            || unlearned
                .iter()
                .any(|id| self.pilot.skill_levels.get(id) != Some(&0))
        {
            return Err(Issue::new(
                "desktop_mismatch",
                "fit.pilot",
                "The desktop returned inconsistent unlearned skill levels.",
                true,
            ));
        }
        match details.skill_edits.as_slice() {
            [] => Ok(()),
            [
                LiveSkillEdit {
                    skill_id: 3319,
                    active_level: 5,
                    saved_level: 4,
                },
            ] if self.pilot.skill_levels.get(&3319) == Some(&5) => Ok(()),
            _ => Err(Issue::new(
                "unsupported_pilot",
                "fit.pilot",
                "The supported temporary edit raises Missile Launcher Operation from 4 to 5.",
                false,
            )),
        }
    }

    fn fitting(&self) -> Result<Fit, Issue> {
        if self.fit_id == 0 || self.pilot_id == 0 || !self.open_fit_ids.contains(&self.fit_id) {
            return Err(Issue::new(
                "desktop_mismatch",
                "fit",
                "The desktop returned an incomplete fitting snapshot.",
                true,
            ));
        }
        let modules = self
            .modules
            .iter()
            .map(|module| {
                let state = match module.state {
                    -1 => ModuleState::Offline,
                    0 => ModuleState::Online,
                    1 => ModuleState::Active,
                    2 if self.kestrel_heat => ModuleState::Overheated,
                    _ => {
                        return Err(Issue::new(
                            "unsupported_module_state",
                            "fit.modules",
                            "The live module state is outside the qualified capture scope.",
                            false,
                        ));
                    }
                };
                Ok(Module {
                    type_id: module.type_id,
                    charge_type_id: module.charge_type_id,
                    slot_index: Some(module.slot_index),
                    state: Some(state),
                    range_m: None,
                    spool: None,
                    mutation: None,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let cargo = match (self.ship_type_id, &self.cargo) {
            (CARACAL | VEXOR, Some(cargo)) if cargo.len() <= MAX_CARGO_STACKS => cargo.clone(),
            (KESTREL, Some(cargo))
                if !cargo.is_empty()
                    && cargo.len() <= MAX_CARGO_STACKS
                    && cargo.iter().all(|row| {
                        crate::refine_data::SAVED_LIGHT_MISSILES.contains(&row.type_id)
                    }) =>
            {
                cargo.clone()
            }
            (hull, None) if !matches!(hull, CARACAL | VEXOR) => Vec::new(),
            _ => {
                return Err(Issue::new(
                    "desktop_mismatch",
                    "fit.cargo",
                    "The desktop returned an unexpected cargo snapshot.",
                    false,
                ));
            }
        };
        let drones = match (self.ship_type_id == VEXOR, &self.drones) {
            (false, None) => Vec::new(),
            (true, Some(drones)) if drones.len() <= 1 => drones.clone(),
            _ => {
                return Err(Issue::new(
                    "desktop_mismatch",
                    "fit.drones",
                    "The desktop returned an unexpected drone snapshot.",
                    false,
                ));
            }
        };
        let mut fit = Fit::from_modules(self.ship_type_id, modules);
        fit.cargo = cargo;
        fit.drones = drones;
        if let Some(implants) = &self.crystal_implants {
            implants.check()?;
            fit.implants.clone_from(&implants.fit);
        }
        Ok(fit)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SaveReply {
    Committed {
        receipt: Box<OfflineSaveReceipt>,
        visibility: Visibility,
        opened: bool,
        saved_revision_verified: Option<bool>,
        presentation_error: Option<DesktopIssue>,
    },
    Rejected {
        error: DesktopIssue,
    },
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Visibility {
    Applied,
    Pending,
}

impl SaveReply {
    fn into_presentation_result(mut self) -> Result<SaveResult, Issue> {
        // The existing launcher can omit this flag when the desktop has pending work.
        if let Self::Rejected { error } = &mut self
            && error.code == "desktop_busy"
        {
            error.retryable.get_or_insert(true);
        }
        self.into_result()
    }

    fn into_result(self) -> Result<SaveResult, Issue> {
        match self {
            Self::Rejected { error } => Err(error.into_issue("live_save_failed")),
            Self::Committed {
                receipt,
                visibility,
                opened,
                saved_revision_verified,
                presentation_error,
            } => {
                let applied =
                    visibility == Visibility::Applied && receipt.open_after_save == opened;
                let desktop_visibility = if applied {
                    DesktopVisibility::Applied
                } else {
                    DesktopVisibility::Pending
                };
                let open_action = if !receipt.open_after_save {
                    OpenAction::NotRequested
                } else if applied {
                    OpenAction::Opened
                } else {
                    OpenAction::Pending
                };
                let issues = if applied {
                    Vec::new()
                } else if let Some(issue) = presentation_error {
                    vec![issue.into_issue("presentation_pending")]
                } else {
                    vec![Issue::new(
                        "presentation_pending",
                        "presentation",
                        "The save committed. Retry the same request to present the saved fit.",
                        true,
                    )]
                };
                Ok(SaveResult::committed(
                    *receipt,
                    desktop_visibility,
                    open_action,
                    saved_revision_verified.unwrap_or(applied),
                    issues,
                ))
            }
        }
    }
}

#[derive(Deserialize)]
struct DesktopIssue {
    code: String,
    field: Option<String>,
    #[serde(alias = "message")]
    detail: String,
    retryable: Option<bool>,
    conflict: Option<Box<super::model::ReplacementConflict>>,
}

impl DesktopIssue {
    fn into_issue(self, fallback: &'static str) -> Issue {
        let code = match self.code.as_str() {
            "desktop_busy" => "desktop_busy",
            "desktop_pending_edit" => "desktop_pending_edit",
            "desktop_presentation_unsupported" => "desktop_presentation_unsupported",
            "desktop_unavailable" => "desktop_unavailable",
            "log_dump_disabled" => "log_dump_disabled",
            "log_dump_unconfirmed" => "log_dump_unconfirmed",
            "desktop_error" => "desktop_error",
            "desktop_mismatch" => "desktop_mismatch",
            "no_active_fit" => "no_active_fit",
            "unsupported_live_fit" => "unsupported_live_fit",
            "unsupported_live_view" => "unsupported_live_view",
            "presentation_pending" => "presentation_pending",
            "saved_revision_changed" => "saved_revision_changed",
            "revision_changed" => "revision_changed",
            "verification_unavailable" => "verification_unavailable",
            "verification_failed" => "verification_failed",
            "source_conflict" => "source_conflict",
            "pilot_conflict" => "pilot_conflict",
            "profile_busy" => "profile_busy",
            "profile_changed" => "profile_changed",
            "operation_id_conflict" => "operation_id_conflict",
            "invalid_input" => "invalid_input",
            "invalid_damage_pattern" => "invalid_damage_pattern",
            "invalid_operation_id" => "invalid_operation_id",
            "invalid_title" => "invalid_title",
            "backup_unavailable" => "backup_unavailable",
            "resource_limit" => "resource_limit",
            "cancelled" => "cancelled",
            "outcome_unknown" => "outcome_unknown",
            "save_failed" => "save_failed",
            "unsupported_save" => "unsupported_save",
            "unsupported_replace" => "unsupported_replace",
            "effective_conflict" => "effective_conflict",
            "dependency_conflict" => "dependency_conflict",
            "invalid_effective_revision" => "invalid_effective_revision",
            "invalid_history_target" => "invalid_history_target",
            "stale_history_target" => "stale_history_target",
            "unsupported_history_target" => "unsupported_history_target",
            "stale_tab_selection" => "stale_tab_selection",
            "selection_token_conflict" => "selection_token_conflict",
            "unsupported_selection_fit" => "unsupported_selection_fit",
            "unsupported_selection_settings" => "unsupported_selection_settings",
            "unsupported_pilot" => "unsupported_pilot",
            "unsupported_profile_schema" => "unsupported_profile_schema",
            "unsupported_profile_settings" => "unsupported_profile_settings",
            "unsupported_charge" => "unsupported_charge",
            "unsupported_item" => "unsupported_item",
            "unsupported_fit_shape" => "unsupported_fit_shape",
            "unsupported_module_shape" => "unsupported_module_shape",
            "unsupported_module_state" => "unsupported_module_state",
            "unsupported_fit_settings" => "unsupported_fit_settings",
            "unsupported_profile_input" => "unsupported_profile_input",
            "unsupported_ship" => "unsupported_ship",
            "unsupported_slot" => "unsupported_slot",
            "profile_database_error" => "profile_database_error",
            "profile_unavailable" => "profile_unavailable",
            "profile_settings_read_failed" => "profile_settings_read_failed",
            "fit_not_found" => "fit_not_found",
            "unmanaged_profile" => "unmanaged_profile",
            _ => fallback,
        };
        let mut issue = Issue::new(
            code,
            self.field.unwrap_or_else(|| "save".into()),
            self.detail,
            self.retryable
                .unwrap_or_else(|| fallback == "presentation_pending"),
        );
        issue.conflict = self.conflict;
        issue
    }
}

#[cfg(test)]
mod tests {
    use super::{CaptureReply, HistorySnapshot, LiveNotesLabel, LiveTabNotes, SaveReply};
    use serde_json::json;

    #[test]
    fn command_list_must_match_the_requested_view_and_the_action_at_the_cursor() {
        let mut history: HistorySnapshot = serde_json::from_value(json!({
            "active_fit_id": 1, "can_undo": true, "can_redo": true, "command_count": 2,
            "current_index": 0, "undo_label": "Charge", "redo_label": "Charge",
            "redo_target": {"token": "a".repeat(64), "replacement_operation_id": "second"},
            "commands": [
                {"command_type": "ReplaceCharge", "name": "Charge", "replacement_operation_id": "first"},
                {"command_type": "ReplaceCharge", "name": "Charge", "replacement_operation_id": "second"}
            ]
        })).unwrap();
        assert!(history.valid(true));
        assert!(!history.valid(false));
        history.commands.as_mut().unwrap().swap(0, 1);
        assert!(!history.valid(true));
        history.commands.as_mut().unwrap().swap(0, 1);
        history.undo_label = Some("Other".into());
        assert!(!history.valid(true));
        history.undo_label = Some("Charge".into());
        history.commands.as_mut().unwrap().pop();
        assert!(!history.valid(true));
        history.commands = None;
        assert!(!history.valid(true));
        assert!(history.valid(false));
    }

    #[test]
    fn live_damage_patterns_reject_inconsistent_tabs_and_unusable_weights() {
        let mut tabs = super::TabSnapshot {
            tab_fit_ids: vec![Some(1), Some(2)],
            selected_index: Some(0),
            active_fit_id: Some(1),
        };
        let mut state: super::LiveDamagePatterns = serde_json::from_value(json!({
            "use_global_damage_pattern": true,
            "service": {"id": -2, "raw_name":"[Generic]EM","incoming_damage_weights":[1,0,0,0]},
            "active":{"fit_id":1, "id":1, "raw_name":"Selected Ammo","incoming_damage_weights":[0,83,0,0]},
        })).unwrap();
        assert!(state.agrees_with(&tabs));
        tabs.active_fit_id = Some(2);
        assert!(!state.agrees_with(&tabs));
        tabs.active_fit_id = Some(1);
        state.service.as_mut().unwrap().incoming_damage_weights[0] = -1.0;
        assert!(!state.agrees_with(&tabs));
        state.service = None;
        assert!(state.agrees_with(&tabs));
        state
            .active
            .as_mut()
            .unwrap()
            .pattern
            .incoming_damage_weights[1] = f64::NAN;
        assert!(!state.agrees_with(&tabs));
        state.active = None;
        assert!(!state.agrees_with(&tabs));
        tabs.active_fit_id = None;
        assert!(state.agrees_with(&tabs));
    }

    #[test]
    fn notes_label_checks_unicode_count_but_allows_the_previous_displayed_suffix() {
        let notes: LiveTabNotes = serde_json::from_value(json!({
            "state": "active", "fit_id": 1, "visible": true, "text": "Ω\n🚀",
            "committed_text": "Kestrel note", "save_scheduled": true, "differs_from_committed": true
        }))
        .unwrap();
        let mut label: LiveNotesLabel = serde_json::from_value(json!({
            "mode": "active", "character_count": 3,
            "extra_text": " (3)", "displayed_extra_text": " (12)"
        }))
        .unwrap();
        assert!(label.agrees_with(Some(&notes)));
        assert!(!label.agrees_with(Some(&LiveTabNotes::NoActiveFit)));
        label.character_count = 4;
        assert!(!label.agrees_with(Some(&notes)));
        label.character_count = 3;
        label.displayed_extra_text = " (1.5k)".into();
        assert!(label.agrees_with(Some(&notes)));
        label.displayed_extra_text = " (1..5k)".into();
        assert!(!label.agrees_with(Some(&notes)));
    }

    #[test]
    fn only_receipt_presentation_defaults_unmarked_desktop_busy_to_retryable() {
        for code in [
            "desktop_busy",
            "desktop_pending_edit",
            "desktop_presentation_unsupported",
            "revision_changed",
            "verification_failed",
            "desktop_unavailable",
            "no_active_fit",
        ] {
            for flag in [None, Some(false), Some(true)] {
                for field in ["message", "detail"] {
                    let mut wire = json!({"error": {"code": code, (field): "fixture refusal"}});
                    if let Some(flag) = flag {
                        wire["error"]["retryable"] = json!(flag);
                    }
                    let presentation: SaveReply = serde_json::from_value(wire.clone()).unwrap();
                    let issue = presentation.into_presentation_result().unwrap_err();
                    assert_eq!(
                        (issue.code, issue.retryable),
                        (code, flag.unwrap_or(code == "desktop_busy"))
                    );

                    let save: SaveReply = serde_json::from_value(wire).unwrap();
                    let issue = save.into_result().unwrap_err();
                    assert_eq!((issue.code, issue.retryable), (code, flag.unwrap_or(false)));
                }
            }
        }
    }

    #[test]
    fn live_crystal_file_order_requires_a_permutation_of_the_displayed_implants() {
        let rows = |fit: bool| {
            super::HIGH_GRADE_CRYSTALS
                .map(|id| json!({"type_id": id, "active": fit || id != 20161}))
        };
        let mut implants: super::ActiveCrystalImplants = serde_json::from_value(json!({
            "fit": rows(true), "character": rows(false)
        }))
        .unwrap();
        assert!(implants.check().is_ok());
        // All 6^6 file orders, including duplicate and missing slots.
        let ids = super::HIGH_GRADE_CRYSTALS;
        for mut index in 0..ids.len().pow(6) {
            let mut seen = [false; 6];
            implants.fit_order = Some(std::array::from_fn(|_| {
                let slot = index % ids.len();
                index /= ids.len();
                seen[slot] = true;
                ids[slot]
            }));
            if seen.iter().all(|&present| present) {
                implants.check().unwrap();
            } else {
                assert_eq!(implants.check().unwrap_err().code, "desktop_mismatch");
            }
        }
    }

    #[test]
    fn capture_reply_decodes_pyfa_skill_ids_as_numeric_keys() {
        let reply: CaptureReply = serde_json::from_value(json!({
            "version": 1,
            "id": "1",
            "capture": {
                "fit_id": 1,
                "ship_type_id": 602,
                "title": "Kestrel",
                "modules": [],
                "pilot_id": 3,
                "pilot_name": "Fixture pilot",
                "open_fit_ids": [1],
                "pilot": {"default_skill_level": 3, "skill_levels": {"3319": 5}},
                "details": {
                    "skill_edits": [{"skill_id": 3319, "active_level": 5, "saved_level": 4}],
                    "unlearned_skill_ids": [],
                    "settings": {
                        "security": "nullsec", "default_security": true,
                        "implant_source": "character", "default_damage_pattern": true,
                        "factor_reload": false, "strict_skill_levels": true, "spool_scale": 1.0,
                        "incoming_damage_weights": [25.0, 25.0, 25.0, 25.0]
                    }
                },
            }
        }))
        .unwrap();
        assert!(reply.error.is_none());
        let mut capture = reply.capture.unwrap();
        assert_eq!(capture.pilot.skill_levels[&3319], 5);
        assert_eq!(
            capture.details.as_ref().unwrap().skill_edits[0].saved_level,
            4
        );
        assert!(capture.check_protocol(true).is_ok());
        assert_eq!(
            capture.check_protocol(false).unwrap_err().code,
            "desktop_mismatch"
        );
        assert!(capture.check_temporary_skills().is_ok());
        assert_eq!(capture.resolved_settings().unwrap().1, "live_pyfa");
        for level in 0..=5 {
            capture.pilot.skill_levels.insert(3319, level);
            if level == 5 {
                capture.check_temporary_skills().unwrap();
            } else {
                assert_eq!(
                    capture.check_temporary_skills().unwrap_err().code,
                    "unsupported_pilot"
                );
            }
        }
        for id in [3300, 3330, 3405] {
            capture.pilot.skill_levels.insert(id, 0);
            capture
                .details
                .as_mut()
                .unwrap()
                .unlearned_skill_ids
                .push(id);
            capture.check_temporary_skills().unwrap();
            for level in 1..=5 {
                capture.pilot.skill_levels.insert(id, level);
                assert_eq!(
                    capture.check_temporary_skills().unwrap_err().code,
                    "desktop_mismatch"
                );
            }
            capture.pilot.skill_levels.insert(id, 0);
        }
        capture.details.as_mut().unwrap().settings.factor_reload = true;
        assert_eq!(
            capture.resolved_settings().unwrap_err().code,
            "unsupported_fit_settings"
        );
    }
}
