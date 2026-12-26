//! Wire and browser types for one-time EVE fitting push reviews.

use std::{fmt, time::Duration};

use rufa::preview::{Issue, PreparedEsiPush};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::super::provider::Character;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) struct ReviewId(pub(super) Uuid);

impl fmt::Display for ReviewId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(in crate::mcp::esi) struct UrlToken(pub(super) Uuid);

impl UrlToken {
    pub(in crate::mcp::esi) fn parse(raw: &str) -> Option<Self> {
        Uuid::parse_str(raw).ok().map(Self)
    }
}

impl fmt::Display for UrlToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

pub(in crate::mcp::esi) const DEFAULT_REVIEW_LIFETIME: Duration = Duration::from_secs(300);
pub(in crate::mcp::esi) const DEFAULT_PUSH_LIFETIME: Duration = Duration::from_secs(300);
pub(in crate::mcp::esi) const SIGN_IN_LIFETIME: Duration = Duration::from_secs(300);
pub(in crate::mcp::esi) const RESULT_RETENTION: Duration = Duration::from_secs(300);
pub(in crate::mcp::esi) const MAX_REVIEW_BYTES: usize = 4 * 1024 * 1024;
pub(in crate::mcp::esi) const MAX_PROCESS_BYTES: usize = 16 * 1024 * 1024;
pub(super) const TRANQUILITY: &str = "Tranquility";

pub(in crate::mcp::esi) const WRITE_SCOPE_REFUSED_DETAIL: &str = "EVE did not grant esi-fittings.write_fittings.v1. No fitting was sent. Enable that permission on your EVE application registration and start a new review, or use export_fit with format eft for manual import.";
pub(in crate::mcp::esi) const COMBINED_SCOPE_REJECTED_DETAIL: &str = "EVE returned combined read and write permissions instead of write-only esi-fittings.write_fittings.v1. Rufa rejected the combined grant and sent no fitting. Check your EVE application registration and start a new review, or use export_fit with format eft for manual import.";

#[derive(Clone, Copy, Debug)]
pub(crate) struct PushConfig {
    pub(crate) review_timeout: Duration,
    pub(crate) push_timeout: Duration,
}

impl Default for PushConfig {
    fn default() -> Self {
        Self {
            review_timeout: DEFAULT_REVIEW_LIFETIME,
            push_timeout: DEFAULT_PUSH_LIFETIME,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReviewPhase {
    PendingSelection,
    Authorizing,
    AwaitingApproval,
    Approved,
    Sending,
    Stopping,
    Settled,
}

impl ReviewPhase {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::PendingSelection => "pending_selection",
            Self::Authorizing => "authorizing",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Approved => "approved",
            Self::Sending => "sending",
            Self::Stopping => "stopping",
            Self::Settled => "settled",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DeadlineKind {
    Review,
    SignIn,
    Push,
    Token,
    Results,
}

impl DeadlineKind {
    pub(super) const fn stop_reason(self) -> Option<StopReason> {
        match self {
            Self::Review => Some(StopReason::ReviewExpired),
            Self::SignIn => Some(StopReason::SignInExpired),
            Self::Push => Some(StopReason::PushExpired),
            Self::Token => Some(StopReason::TokenExpired),
            Self::Results => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EntryStatus {
    Pending,
    Excluded,
    Sending,
    Created,
    Rejected,
    EsiRateLimited,
    OutcomeUnknown,
    NotSent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StopReason {
    Completed,
    Cancelled,
    Denied,
    CharacterMismatch,
    ScopeRefused,
    ScopeMismatch,
    AuthorizationFailed,
    ReviewExpired,
    SignInExpired,
    PushExpired,
    TokenExpired,
    ConnectionClosed,
    WorkspaceReleased,
    Rejected,
    RateLimited,
    OutcomeUnknown,
    DispatchUnavailable,
}

impl StopReason {
    pub(super) const fn detail(self, any_dispatched: bool) -> Option<&'static str> {
        Some(match self {
            Self::Completed => return None,
            Self::ScopeRefused => WRITE_SCOPE_REFUSED_DETAIL,
            Self::ScopeMismatch => COMBINED_SCOPE_REJECTED_DETAIL,
            Self::Denied => {
                "EVE sign-in was denied. No fitting was sent. Prepare a new review if wanted."
            }
            Self::CharacterMismatch => {
                "EVE sign-in used a different character than this review. No fitting was sent. Prepare a new review if wanted."
            }
            Self::AuthorizationFailed => {
                "EVE authorization failed or could not be verified. No fitting was sent. Prepare a new review if wanted."
            }
            Self::ReviewExpired => {
                "The review deadline expired before approval. No fitting was sent. Prepare a new review if wanted."
            }
            Self::SignInExpired => {
                "The EVE sign-in deadline expired before handoff completed. No fitting was sent. Prepare a new review if wanted."
            }
            Self::DispatchUnavailable => {
                "Rufa could not start dispatch for this review. No fitting was sent. Prepare a new review if wanted."
            }
            Self::Cancelled if any_dispatched => {
                "The batch was cancelled during dispatch. Confirmed creations were kept and remaining fits were not sent. Prepare a new review if wanted."
            }
            Self::Cancelled => {
                "The review was cancelled before any fitting was sent. Prepare a new review if wanted."
            }
            Self::PushExpired if any_dispatched => {
                "The push deadline expired before the remaining fittings could start. Confirmed creations were kept. Prepare a new review if wanted."
            }
            Self::PushExpired => {
                "The push deadline expired before dispatch could start. No fitting was sent. Prepare a new review if wanted."
            }
            Self::TokenExpired if any_dispatched => {
                "The one-time write token expired before the remaining fittings could start. Confirmed creations were kept. Prepare a new review if wanted."
            }
            Self::TokenExpired => {
                "The one-time write token expired before approval or dispatch. No fitting was sent. Prepare a new review if wanted."
            }
            Self::ConnectionClosed if any_dispatched => {
                "The read-only EVE connection closed during dispatch. Confirmed creations were kept and remaining fits were not sent. Reconnect and prepare a new review if wanted."
            }
            Self::ConnectionClosed => {
                "The read-only EVE connection closed before dispatch. No fitting was sent. Reconnect and prepare a new review if wanted."
            }
            Self::WorkspaceReleased if any_dispatched => {
                "A required workspace was released during dispatch. Confirmed creations were kept and remaining fits were not sent. Prepare a new review if wanted."
            }
            Self::WorkspaceReleased => {
                "A required workspace was released before dispatch. No fitting was sent. Prepare a new review if wanted."
            }
            Self::Rejected => {
                "EVE rejected a fitting and the batch stopped. Correct the fit or sign in again before preparing a new review."
            }
            Self::RateLimited => {
                "EVE rate-limited a fitting request and the batch stopped without retrying. Wait before preparing a new review."
            }
            Self::OutcomeUnknown => {
                "A fitting request ended with an unknown outcome and the batch stopped. Check the character's personal fittings in EVE before preparing another review."
            }
        })
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PushFitInput {
    pub workspace: u64,
    pub revision: u64,
    /// Include fitted magazines as separate Cargo rows.
    pub loaded_charges: bool,
    /// Include saved or imported notes as the fitting description (default false).
    #[serde(default)]
    pub include_notes: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum PushFittingAction {
    PreviewPost {
        /// Must be "Tranquility".
        server: String,
        connection: String,
        character_id: u64,
        #[serde(default)]
        workspace: Option<u64>,
        #[serde(default)]
        revision: Option<u64>,
        #[serde(default)]
        loaded_charges: Option<bool>,
        #[serde(default)]
        include_notes: Option<bool>,
        /// Ordered batch of fittings for one character (alternative to single fields).
        #[serde(default)]
        fits: Option<Vec<PushFitInput>>,
    },
    PostStatus {
        review_id: String,
        character_id: u64,
    },
    CancelPreview {
        review_id: String,
        character_id: u64,
    },
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct UnresolvedCheckView {
    pub review_id: String,
    pub entry_position: usize,
    pub workspace: u64,
    pub revision: u64,
    pub origin: String,
    pub fit_name: String,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct ActiveReviewSummary {
    pub server: &'static str,
    pub character_id: u64,
    pub review_id: String,
    pub review_url: String,
    pub phase: ReviewPhase,
    pub fit_count: usize,
    pub remaining_seconds: u64,
}

/// Shared fit source and identity fields flattened into preview, status and browser rows.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct PushEntryMeta {
    pub position: usize,
    pub workspace: u64,
    pub revision: u64,
    pub origin: String,
    pub ship_type_id: u32,
    pub ship_name: String,
    pub final_name: String,
    pub loaded_charges: bool,
    pub include_notes: bool,
}

impl PushEntryMeta {
    pub(super) fn from_prepared(position: usize, prepared: &PreparedEsiPush) -> Self {
        Self {
            position,
            workspace: prepared.workspace,
            revision: prepared.revision,
            origin: prepared.origin.clone(),
            ship_type_id: prepared.ship_type_id,
            ship_name: prepared.ship_name.clone(),
            final_name: prepared.final_name.clone(),
            loaded_charges: prepared.loaded_charges,
            include_notes: prepared.include_notes,
        }
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct PushEntryPreview {
    #[serde(flatten)]
    pub meta: PushEntryMeta,
    pub item_count: usize,
    pub name_truncated: bool,
    pub notes_truncated: bool,
    pub warnings: Vec<String>,
    pub differences: Vec<String>,
    pub fitting_diagnostics: Vec<String>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct PushCounts {
    pub total: usize,
    pub selected: usize,
    pub excluded: usize,
    pub pending: usize,
    pub created: usize,
    pub rejected: usize,
    pub rate_limited: usize,
    pub outcome_unknown: usize,
    pub not_sent: usize,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct PushEntryStatus {
    #[serde(flatten)]
    pub meta: PushEntryMeta,
    pub status: EntryStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fitting_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_remaining_seconds: Option<u64>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct PushReviewPreview {
    pub status: &'static str,
    pub phase: ReviewPhase,
    pub review_id: String,
    pub review_url: String,
    pub server: &'static str,
    pub character: Character,
    pub review_timeout_seconds: u64,
    pub push_timeout_seconds: u64,
    pub remaining_seconds: u64,
    pub needs_in_game_check: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unresolved_check: Option<UnresolvedCheckView>,
    pub fits: Vec<PushEntryPreview>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct PushReviewStatus {
    pub review_id: String,
    pub review_url: String,
    pub server: &'static str,
    pub character: Character,
    pub phase: ReviewPhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_deadline: Option<DeadlineKind>,
    pub remaining_seconds: u64,
    pub review_timeout_seconds: u64,
    pub push_timeout_seconds: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_entry: Option<usize>,
    pub counts: PushCounts,
    pub fits: Vec<PushEntryStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_detail: Option<String>,
    pub needs_in_game_check: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unresolved_check: Option<UnresolvedCheckView>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum PushFittingOutcome {
    Preview(PushReviewPreview),
    Status(PushReviewStatus),
}

// Browser-only structures (never returned over MCP).
#[derive(Clone, Debug, Serialize)]
pub(in crate::mcp::esi) struct BrowserFitView {
    #[serde(flatten)]
    pub meta: PushEntryMeta,
    pub description: String,
    pub eft_text: String,
    pub item_count: usize,
    pub differences: Vec<String>,
    pub warnings: Vec<String>,
    pub fitting_diagnostics: Vec<String>,
}

#[derive(Serialize)]
pub(in crate::mcp::esi) struct SelectionPageData {
    pub review_url_token: String,
    pub character: Character,
    pub server: &'static str,
    pub review_timeout_seconds: u64,
    pub push_timeout_seconds: u64,
    pub remaining_seconds: u64,
    pub authorize_form_token: String,
    pub cancel_form_token: String,
    pub fits: Vec<BrowserFitView>,
}

#[derive(Serialize)]
pub(in crate::mcp::esi) struct HandoffResponse {
    pub tab_secret: String,
    pub approval_token: String,
    pub stop_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ack_token: Option<String>,
    pub character: Character,
    pub server: &'static str,
    pub remaining_seconds: u64,
    pub selected_indices: Vec<usize>,
    pub needs_in_game_check: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unresolved_check: Option<UnresolvedCheckView>,
    pub fits: Vec<BrowserFitView>,
}

#[derive(Serialize)]
pub(in crate::mcp::esi) struct VerifiedStatusResponse {
    pub status: PushReviewStatus,
    pub controls_active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ack_token: Option<String>,
}

pub(in crate::mcp::esi) struct AuthorizeRequest {
    pub form_token: String,
    pub secret_digest: [u8; 32],
    pub channel: String,
    pub selected_indices: Vec<usize>,
}

pub(in crate::mcp::esi) enum PushCallbackOutcome {
    Ready { channel: String, receipt: String },
    ScopeRefused,
    CombinedScopeRejected,
    Denied,
    Unavailable,
}
