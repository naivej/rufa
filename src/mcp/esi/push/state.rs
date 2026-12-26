//! Session-owned push review state, typed lifecycle stages, memory budgets and settlement.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use rufa::preview::{Issue, PreparedEsiPush};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{types::*, view::*};
use crate::mcp::esi::{
    Store,
    fittings::{MAX_BODY_BYTES, MAX_CONFIRMATIONS},
    issue,
    provider::Character,
    random_secret, unknown,
};

pub(in crate::mcp::esi) trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}

pub(in crate::mcp::esi) struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

pub(super) struct PreparedBatch {
    pub review_id: ReviewId,
    pub url_token: UrlToken,
    pub review_url: String,
    pub origin_connection_id: Uuid,
    pub character: Character,
    pub entries: Vec<ReviewEntry>,
    pub required_workspaces: HashSet<u64>,
    pub authorize_form_token: Zeroizing<String>,
    pub cancel_form_token: Zeroizing<String>,
}

pub(super) struct StartedAuthorize {
    pub oauth_state: String,
    pub challenge: String,
}

pub(super) enum CallbackClaim<'a> {
    Exchange {
        review_id: ReviewId,
        verifier: Zeroizing<String>,
        code: &'a str,
    },
    Finished(PushCallbackOutcome),
}

pub(super) enum ApprovalOutcome {
    Spawn(ApprovedDispatch),
    AlreadyAccepted(PushReviewStatus),
}

pub(super) struct ApprovedDispatch {
    pub review_id: ReviewId,
    pub status: PushReviewStatus,
}

pub(super) struct DispatchJob {
    pub entry_idx: usize,
    pub character_id: u64,
    pub access_token: Zeroizing<String>,
    pub body: String,
}

pub(super) struct WriteGrant {
    pub(super) access_token: Zeroizing<String>,
    pub(super) expires_at: Instant,
}

pub(super) struct AuthorizeAttempt {
    pub(super) secret_digest: [u8; 32],
    pub(super) sign_in_deadline: Instant,
    pub(super) step: AuthorizeStep,
}

pub(super) enum AuthorizeStep {
    AwaitingCallback {
        state: String,
        verifier: Zeroizing<String>,
        channel: String,
    },
    Exchanging {
        channel: String,
    },
    AwaitingHandoff {
        receipt: Zeroizing<String>,
        grant: WriteGrant,
    },
}

pub(super) struct Acknowledgement {
    pub(super) review_id: ReviewId,
    pub(super) entry_position: usize,
    pub(super) token: Zeroizing<String>,
}

impl Acknowledgement {
    pub(super) fn new(check: &UnresolvedCheck) -> Result<Self, Issue> {
        Ok(Self {
            review_id: check.review_id,
            entry_position: check.entry_position,
            token: Zeroizing::new(random_secret()?),
        })
    }

    pub(super) fn matches(&self, check: &UnresolvedCheck) -> bool {
        self.review_id == check.review_id && self.entry_position == check.entry_position
    }
}

pub(super) struct VerifiedTab {
    pub(super) tab_secret: Zeroizing<String>,
    pub(super) approval_token: Option<Zeroizing<String>>,
    pub(super) stop_token: Option<Zeroizing<String>>,
    pub(super) acknowledgement: Option<Acknowledgement>,
}

pub(super) struct ReviewEntry {
    pub(super) meta: PushEntryMeta,
    pub(super) selected: bool,
    pub(super) status: EntryStatus,
    pub(super) fitting_id: Option<u64>,
    pub(super) issue: Option<Issue>,
    pub(super) retry_after_seconds: Option<u64>,
    pub(super) retry_received_at: Option<Instant>,
    pub(super) prepared: Option<Box<PreparedEsiPush>>,
    pub(super) full_bytes: usize,
    pub(super) compact_bytes: usize,
}

pub(super) enum ReviewStage {
    PendingSelection {
        review_deadline: Instant,
        authorize_form_token: Zeroizing<String>,
        cancel_form_token: Zeroizing<String>,
    },
    Authorizing {
        review_deadline: Instant,
        attempt: AuthorizeAttempt,
    },
    AwaitingApproval {
        review_deadline: Instant,
        grant: WriteGrant,
        tab: VerifiedTab,
    },
    Approved {
        push_deadline: Instant,
        grant: WriteGrant,
        tab: VerifiedTab,
    },
    Sending {
        push_deadline: Instant,
        grant: WriteGrant,
        tab: VerifiedTab,
        current_entry: Option<usize>,
    },
    Stopping {
        pending_stop: StopReason,
        tab: VerifiedTab,
        current_entry: Option<usize>,
    },
    Settled {
        stop_reason: StopReason,
        results_expires_at: Instant,
        tab: Option<VerifiedTab>,
        approval_accepted: bool,
    },
}

impl ReviewStage {
    pub(super) fn phase(&self) -> ReviewPhase {
        match self {
            Self::PendingSelection { .. } => ReviewPhase::PendingSelection,
            Self::Authorizing { .. } => ReviewPhase::Authorizing,
            Self::AwaitingApproval { .. } => ReviewPhase::AwaitingApproval,
            Self::Approved { .. } => ReviewPhase::Approved,
            Self::Sending { .. } => ReviewPhase::Sending,
            Self::Stopping { .. } => ReviewPhase::Stopping,
            Self::Settled { .. } => ReviewPhase::Settled,
        }
    }

    pub(super) fn stop_reason(&self) -> Option<StopReason> {
        match self {
            Self::Settled { stop_reason, .. } => Some(*stop_reason),
            _ => None,
        }
    }

    pub(super) fn current_entry(&self) -> Option<usize> {
        match self {
            Self::Sending { current_entry, .. } | Self::Stopping { current_entry, .. } => {
                *current_entry
            }
            _ => None,
        }
    }

    pub(super) fn verified_tab(&self) -> Option<&VerifiedTab> {
        match self {
            Self::AwaitingApproval { tab, .. }
            | Self::Approved { tab, .. }
            | Self::Sending { tab, .. }
            | Self::Stopping { tab, .. } => Some(tab),
            Self::Settled { tab, .. } => tab.as_ref(),
            Self::PendingSelection { .. } | Self::Authorizing { .. } => None,
        }
    }

    pub(super) fn verified_tab_mut(&mut self) -> Option<&mut VerifiedTab> {
        match self {
            Self::AwaitingApproval { tab, .. }
            | Self::Approved { tab, .. }
            | Self::Sending { tab, .. }
            | Self::Stopping { tab, .. } => Some(tab),
            Self::Settled { tab, .. } => tab.as_mut(),
            Self::PendingSelection { .. } | Self::Authorizing { .. } => None,
        }
    }

    pub(super) fn approval_accepted(&self) -> bool {
        matches!(
            self,
            Self::Approved { .. }
                | Self::Sending { .. }
                | Self::Stopping { .. }
                | Self::Settled {
                    approval_accepted: true,
                    ..
                }
        )
    }
}

pub(super) struct PushReview {
    pub(super) id: ReviewId,
    pub(super) url_token: UrlToken,
    pub(super) review_url: String,
    pub(super) origin_connection_id: Uuid,
    pub(super) connection_alive: bool,
    pub(super) character: Character,
    pub(super) review_timeout: Duration,
    pub(super) push_timeout: Duration,
    pub(super) stage: ReviewStage,
    pub(super) entries: Vec<ReviewEntry>,
    pub(super) charged_bytes: usize,
}

pub(super) struct UnresolvedCheck {
    pub(super) review_id: ReviewId,
    pub(super) entry_position: usize,
    pub(super) workspace: u64,
    pub(super) revision: u64,
    pub(super) origin: String,
    pub(super) fit_name: String,
    pub(super) byte_cost: usize,
}

#[derive(Default)]
pub(super) struct PushState {
    pub(super) changed: Arc<tokio::sync::Notify>,
    pub(super) reviews: HashMap<ReviewId, PushReview>,
    pub(super) by_url_token: HashMap<UrlToken, ReviewId>,
    pub(super) active_by_character: HashMap<u64, ReviewId>,
    pub(super) preparing_by_character: HashSet<u64>,
    pub(super) slots_by_connection: HashMap<Uuid, usize>,
    pub(super) unresolved_checks: HashMap<u64, UnresolvedCheck>,
    pub(super) process_bytes: usize,
}

pub(in crate::mcp::esi) struct PushManager {
    pub(super) config: PushConfig,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) state: Mutex<PushState>,
    #[cfg(test)]
    max_review_bytes: usize,
    #[cfg(test)]
    max_process_bytes: usize,
}

pub(super) struct PreparationGuard<'a> {
    manager: &'a PushManager,
    character_id: u64,
    reserved_bytes: usize,
    active: bool,
}

impl<'a> PreparationGuard<'a> {
    fn reserve_bytes(&mut self, delta: usize, entry_index: usize) -> Result<(), Issue> {
        let mut state = self.manager.lock()?;
        self.manager
            .reserve_locked(&mut state, &mut self.reserved_bytes, delta, entry_index)
    }

    fn commit(mut self) -> usize {
        self.active = false;
        self.reserved_bytes
    }
}

impl Drop for PreparationGuard<'_> {
    fn drop(&mut self) {
        if self.active
            && let Ok(mut state) = self.manager.state.lock()
        {
            state.preparing_by_character.remove(&self.character_id);
            state.process_bytes = state.process_bytes.saturating_sub(self.reserved_bytes);
        }
    }
}

impl PushManager {
    pub(in crate::mcp::esi) fn new(config: PushConfig) -> Self {
        Self::with_clock(config, Arc::new(SystemClock))
    }

    pub(in crate::mcp::esi) fn with_clock(config: PushConfig, clock: Arc<dyn Clock>) -> Self {
        Self {
            config,
            clock,
            state: Mutex::new(PushState::default()),
            #[cfg(test)]
            max_review_bytes: MAX_REVIEW_BYTES,
            #[cfg(test)]
            max_process_bytes: MAX_PROCESS_BYTES,
        }
    }

    #[cfg(test)]
    pub(in crate::mcp::esi) fn with_budgets(
        config: PushConfig,
        clock: Arc<dyn Clock>,
        max_review_bytes: usize,
        max_process_bytes: usize,
    ) -> Self {
        Self {
            config,
            clock,
            state: Mutex::new(PushState::default()),
            max_review_bytes,
            max_process_bytes,
        }
    }

    fn review_budget(&self) -> usize {
        #[cfg(test)]
        {
            self.max_review_bytes
        }
        #[cfg(not(test))]
        {
            MAX_REVIEW_BYTES
        }
    }

    fn process_budget(&self) -> usize {
        #[cfg(test)]
        {
            self.max_process_bytes
        }
        #[cfg(not(test))]
        {
            MAX_PROCESS_BYTES
        }
    }

    fn reserve_locked(
        &self,
        state: &mut PushState,
        reserved: &mut usize,
        delta: usize,
        entry_index: usize,
    ) -> Result<(), Issue> {
        let review_budget = self.review_budget();
        let process_budget = self.process_budget();
        let Some(next_review) = reserved.checked_add(delta) else {
            return Err(memory_limit(
                entry_index,
                "per_review",
                usize::MAX,
                review_budget.saturating_sub(*reserved),
            ));
        };
        if next_review > review_budget {
            return Err(memory_limit(
                entry_index,
                "per_review",
                delta,
                review_budget.saturating_sub(*reserved),
            ));
        }
        let Some(next_process) = state.process_bytes.checked_add(delta) else {
            return Err(memory_limit(
                entry_index,
                "process",
                usize::MAX,
                process_budget.saturating_sub(state.process_bytes),
            ));
        };
        if next_process > process_budget {
            return Err(memory_limit(
                entry_index,
                "process",
                delta,
                process_budget.saturating_sub(state.process_bytes),
            ));
        }
        *reserved = next_review;
        state.process_bytes = next_process;
        Ok(())
    }

    pub(super) fn lock(&self) -> Result<std::sync::MutexGuard<'_, PushState>, Issue> {
        self.state.lock().map_err(|_| {
            issue(
                "esi_unavailable",
                "review",
                "Rufa’s fitting push state is unavailable.",
                false,
            )
        })
    }

    pub(super) fn lock_by_url(
        &self,
        url_token: UrlToken,
    ) -> Result<(std::sync::MutexGuard<'_, PushState>, Instant, ReviewId), Issue> {
        let mut state = self.lock()?;
        let now = self.clock.now();
        reap(&mut state, now);
        let &id = state
            .by_url_token
            .get(&url_token)
            .ok_or_else(review_unavailable)?;
        Ok((state, now, id))
    }

    // A player may close every tab. Never rely on polling to discard a grant.
    pub(in crate::mcp::esi) async fn expire_idle(&self) {
        loop {
            let (changed, next) = {
                let Ok(mut state) = self.lock() else { return };
                reap(&mut state, self.clock.now());
                let next = state
                    .reviews
                    .values()
                    .filter_map(PushReview::deadline)
                    .map(|(_, at)| at)
                    .min();
                (state.changed.clone(), next)
            };
            if let Some(at) = next {
                tokio::select! {
                    _ = changed.notified() => {},
                    _ = tokio::time::sleep_until(at.into()) => {},
                }
            } else {
                changed.notified().await;
            }
        }
    }

    pub(in crate::mcp::esi) fn has_any_reviews(&self) -> bool {
        let Ok(mut state) = self.lock() else {
            return false;
        };
        reap(&mut state, self.clock.now());
        !state.reviews.is_empty() || !state.preparing_by_character.is_empty()
    }

    pub(in crate::mcp::esi) fn list_active(&self) -> Result<Vec<ActiveReviewSummary>, Issue> {
        let mut state = self.lock()?;
        let now = self.clock.now();
        reap(&mut state, now);
        let mut rows: Vec<_> = state
            .reviews
            .values()
            .filter(|review| review.stage.phase() != ReviewPhase::Settled)
            .map(|review| {
                let (_, remaining_seconds) = review.active_deadline(now);
                ActiveReviewSummary {
                    server: TRANQUILITY,
                    character_id: review.character.id,
                    review_id: review.id.to_string(),
                    review_url: review.review_url.clone(),
                    phase: review.stage.phase(),
                    fit_count: review.entries.len(),
                    remaining_seconds,
                }
            })
            .collect();
        rows.sort_unstable_by(|a, b| {
            a.character_id
                .cmp(&b.character_id)
                .then_with(|| a.review_id.cmp(&b.review_id))
        });
        Ok(rows)
    }

    pub(in crate::mcp::esi) fn on_connection_closed(&self, connection_id: Uuid) {
        if let Ok(mut state) = self.state.lock() {
            let now = self.clock.now();
            reap(&mut state, now);
            let ids: Vec<_> = state
                .reviews
                .values()
                .filter(|review| review.origin_connection_id == connection_id)
                .map(|review| review.id)
                .collect();
            for id in ids {
                let review = state.reviews.get_mut(&id).expect("collected review");
                review.connection_alive = false;
                if let Some(tab) = review.stage.verified_tab_mut() {
                    tab.approval_token = None;
                    tab.stop_token = None;
                    tab.acknowledgement = None;
                }
                if review.stage.phase() != ReviewPhase::Settled {
                    stop_review(&mut state, id, StopReason::ConnectionClosed, now);
                }
            }
        }
    }

    pub(in crate::mcp::esi) fn release_workspace<T>(
        &self,
        workspace: u64,
        release: impl FnOnce() -> Result<T, Issue>,
    ) -> Result<T, Issue> {
        let mut state = self.lock()?;
        let result = release()?;
        let now = self.clock.now();
        reap(&mut state, now);
        let ids: Vec<_> = state
            .reviews
            .values()
            .filter(|review| {
                let phase = review.stage.phase();
                phase != ReviewPhase::Settled
                    && review.entries.iter().any(|entry| {
                        entry.meta.workspace == workspace
                            && (phase == ReviewPhase::PendingSelection || entry.selected)
                    })
            })
            .map(|review| review.id)
            .collect();
        for id in ids {
            stop_review(&mut state, id, StopReason::WorkspaceReleased, now);
        }
        Ok(result)
    }

    pub(in crate::mcp::esi) fn status(
        &self,
        raw_id: &str,
        character_id: u64,
    ) -> Result<PushReviewStatus, Issue> {
        let id = ReviewId(Uuid::parse_str(raw_id).map_err(|_| review_unavailable())?);
        let mut state = self.lock()?;
        let now = self.clock.now();
        reap(&mut state, now);
        let review = state
            .reviews
            .get(&id)
            .filter(|review| review.character.id == character_id)
            .ok_or_else(review_unavailable)?;
        Ok(review.status_view(state.unresolved_checks.get(&character_id), now))
    }

    pub(in crate::mcp::esi) fn cancel(
        &self,
        raw_id: &str,
        character_id: u64,
    ) -> Result<PushReviewStatus, Issue> {
        let id = ReviewId(Uuid::parse_str(raw_id).map_err(|_| review_unavailable())?);
        let mut state = self.lock()?;
        let now = self.clock.now();
        reap(&mut state, now);
        let review = state
            .reviews
            .get(&id)
            .filter(|review| review.character.id == character_id)
            .ok_or_else(review_unavailable)?;
        if !matches!(
            review.stage.phase(),
            ReviewPhase::Settled | ReviewPhase::Stopping
        ) {
            stop_review(&mut state, id, StopReason::Cancelled, now);
        }
        let review = state.reviews.get(&id).expect("review retained");
        Ok(review.status_view(state.unresolved_checks.get(&character_id), now))
    }

    pub(super) fn begin_preparation(
        &self,
        origin_connection_id: Uuid,
        character_id: u64,
    ) -> Result<PreparationGuard<'_>, Issue> {
        let mut state = self.lock()?;
        reap(&mut state, self.clock.now());
        if state.preparing_by_character.contains(&character_id) {
            return Err(issue(
                "review_in_progress",
                "character_id",
                "Another fitting review for this character is currently being prepared. Wait and call get_esi_connection with {\"operation\":\"list\"} before trying again.",
                true,
            ));
        }
        if let Some(&active_id) = state.active_by_character.get(&character_id) {
            let phase = state
                .reviews
                .get(&active_id)
                .map(|r| r.stage.phase().as_str())
                .unwrap_or("unknown");
            return Err(Issue::new(
                "review_in_progress",
                "character_id",
                format!(
                    "Review {active_id} ({phase}) is already active for this character. Call get_esi_connection with {{\"operation\":\"list\"}} and post_status to inspect it, or cancel_preview before preparing another."
                ),
                false,
            ));
        }
        check_slot_capacity(&state, origin_connection_id)?;
        let mut reserved_bytes = 0usize;
        self.reserve_locked(&mut state, &mut reserved_bytes, REVIEW_OVERHEAD_BYTES, 0)?;
        state.preparing_by_character.insert(character_id);
        Ok(PreparationGuard {
            manager: self,
            character_id,
            reserved_bytes,
            active: true,
        })
    }

    pub(super) fn build_entries(
        guard: &mut PreparationGuard<'_>,
        inputs: Vec<PushFitInput>,
        cancellation: &CancellationToken,
        prepare_one: impl Fn(&PushFitInput) -> Result<PreparedEsiPush, Issue>,
    ) -> Result<(Vec<ReviewEntry>, HashSet<u64>), Issue> {
        // Reserve the whole backing array before allocating it, including space
        // for entries that haven't been prepared yet.
        guard.reserve_bytes(inputs.len().saturating_mul(size_of::<ReviewEntry>()), 0)?;
        let mut entries = Vec::with_capacity(inputs.len());
        let mut required_workspaces = HashSet::new();
        for (idx, input) in inputs.into_iter().enumerate() {
            if cancellation.is_cancelled() {
                return Err(issue(
                    "cancelled",
                    "revision",
                    "Preparation was cancelled before a review was published.",
                    true,
                ));
            }
            let prepared = prepare_one(&input).map_err(|mut err| {
                err.field = format!("fits[{idx}].{}", err.field);
                err.detail = format!(
                    "Entry {} (workspace {} revision {}): {} Fix this revision or omit it from the batch.",
                    idx + 1,
                    input.workspace,
                    input.revision,
                    err.detail
                );
                err
            })?;
            if prepared.body.len() > MAX_BODY_BYTES {
                return Err(Issue::new(
                    "resource_limit",
                    format!("fits[{idx}].revision"),
                    format!(
                        "Entry {} (workspace {} revision {}) exceeds the 64 KiB EVE fitting body limit ({} bytes). Shorten the description or reduce item rows, or omit this entry from the batch. No review was published.",
                        idx + 1,
                        input.workspace,
                        input.revision,
                        prepared.body.len()
                    ),
                    false,
                ));
            }
            let full_bytes = entry_full_bytes(&prepared);
            let compact_bytes = entry_compact_bytes(&prepared);
            guard.reserve_bytes(full_bytes - size_of::<ReviewEntry>(), idx)?;
            required_workspaces.insert(prepared.workspace);
            let meta = PushEntryMeta::from_prepared(idx + 1, &prepared);
            entries.push(ReviewEntry {
                meta,
                selected: true,
                status: EntryStatus::Pending,
                fitting_id: None,
                issue: None,
                retry_after_seconds: None,
                retry_received_at: None,
                prepared: Some(Box::new(prepared)),
                full_bytes,
                compact_bytes,
            });
        }

        // Reject byte-identical final UTF-8 bodies by borrowing the frozen strings.
        let mut seen: HashMap<&str, usize> = HashMap::with_capacity(entries.len());
        for (idx, entry) in entries.iter().enumerate() {
            let body = entry
                .prepared
                .as_ref()
                .expect("prepared during build")
                .body
                .as_str();
            if let Some(&first_idx) = seen.get(body) {
                let first = &entries[first_idx];
                return Err(Issue::new(
                    "duplicate_fitting",
                    "fits",
                    format!(
                        "Entries {} (workspace {} revision {}) and {} (workspace {} revision {}) produce byte-identical EVE fitting payloads. Remove one entry and prepare the batch again.",
                        first.meta.position,
                        first.meta.workspace,
                        first.meta.revision,
                        entry.meta.position,
                        entry.meta.workspace,
                        entry.meta.revision
                    ),
                    false,
                ));
            }
            seen.insert(body, idx);
        }

        Ok((entries, required_workspaces))
    }

    pub(super) fn publish_batch(
        &self,
        store: &Store,
        guard: PreparationGuard<'_>,
        batch: PreparedBatch,
        cancellation: &CancellationToken,
        has_workspace: impl Fn(u64) -> bool,
    ) -> Result<PushReviewPreview, Issue> {
        let Some(conn) = store.connections.get(&batch.origin_connection_id) else {
            return Err(unknown("connection"));
        };
        if conn.closed.is_cancelled() {
            return Err(unknown("connection"));
        }
        let mut state = self.lock()?;
        // Workspace release takes the same lock before changing the workspace map.
        for ws in batch.required_workspaces {
            if !has_workspace(ws) {
                return Err(Issue::new(
                    "unknown_workspace",
                    "workspace",
                    format!(
                        "Workspace {ws} was released while preparing the review. No link was issued."
                    ),
                    false,
                ));
            }
        }
        let publish_now = self.clock.now();
        reap(&mut state, publish_now);
        check_slot_capacity(&state, batch.origin_connection_id)?;
        let preview_fits: Vec<_> = batch
            .entries
            .iter()
            .map(|entry| {
                let p = entry.prepared.as_ref().expect("present before publish");
                PushEntryPreview {
                    meta: entry.meta.clone(),
                    item_count: p.items.len(),
                    name_truncated: p.name_truncated,
                    notes_truncated: p.notes_truncated,
                    warnings: p.warnings.clone(),
                    differences: p.differences.clone(),
                    fitting_diagnostics: p.fitting_diagnostics.clone(),
                }
            })
            .collect();
        let unresolved_check = state
            .unresolved_checks
            .get(&batch.character.id)
            .map(UnresolvedCheck::view);
        if cancellation.is_cancelled() {
            return Err(issue(
                "cancelled",
                "revision",
                "Preparation was cancelled before publication.",
                true,
            ));
        }
        let review_deadline = self
            .clock
            .now()
            .checked_add(self.config.review_timeout)
            .ok_or_else(|| {
                issue(
                    "invalid_timeout",
                    "review_timeout",
                    "The review deadline cannot be represented on the server clock.",
                    false,
                )
            })?;
        let remaining_seconds = self.config.review_timeout.as_secs();
        let charged_bytes = guard.reserved_bytes;
        let character_id = batch.character.id;
        let review_id = batch.review_id;
        let review_url = batch.review_url.clone();
        let review = PushReview {
            id: review_id,
            url_token: batch.url_token,
            review_url: batch.review_url,
            origin_connection_id: batch.origin_connection_id,
            connection_alive: true,
            character: batch.character.clone(),
            review_timeout: self.config.review_timeout,
            push_timeout: self.config.push_timeout,
            stage: ReviewStage::PendingSelection {
                review_deadline,
                authorize_form_token: batch.authorize_form_token,
                cancel_form_token: batch.cancel_form_token,
            },
            entries: batch.entries,
            charged_bytes,
        };
        state.preparing_by_character.remove(&character_id);
        state.active_by_character.insert(character_id, review_id);
        state.by_url_token.insert(batch.url_token, review_id);
        *state
            .slots_by_connection
            .entry(batch.origin_connection_id)
            .or_insert(0) += 1;
        state.reviews.insert(review_id, review);
        guard.commit();
        state.changed.notify_one();
        Ok(PushReviewPreview {
            status: "pending",
            phase: ReviewPhase::PendingSelection,
            review_id: review_id.to_string(),
            review_url,
            server: TRANQUILITY,
            character: batch.character,
            review_timeout_seconds: self.config.review_timeout.as_secs(),
            push_timeout_seconds: self.config.push_timeout.as_secs(),
            remaining_seconds,
            needs_in_game_check: unresolved_check.is_some(),
            unresolved_check,
            fits: preview_fits,
        })
    }

    #[cfg(test)]
    pub(in crate::mcp::esi) fn snapshot_bytes(&self) -> (usize, usize) {
        let state = self.state.lock().unwrap();
        let accounted = state
            .reviews
            .values()
            .map(|r| r.charged_bytes)
            .sum::<usize>()
            + state
                .unresolved_checks
                .values()
                .map(|c| c.byte_cost)
                .sum::<usize>();
        (state.process_bytes, accounted)
    }

    #[cfg(test)]
    pub(in crate::mcp::esi) fn slot_count(&self, connection_id: Uuid) -> usize {
        self.state
            .lock()
            .unwrap()
            .slots_by_connection
            .get(&connection_id)
            .copied()
            .unwrap_or(0)
    }
}

pub(super) fn connection_is_alive(review: &PushReview, store: &Store) -> bool {
    review.connection_alive
        && store
            .connections
            .get(&review.origin_connection_id)
            .is_some_and(|c| !c.closed.is_cancelled())
}

fn check_slot_capacity(state: &PushState, origin_connection_id: Uuid) -> Result<(), Issue> {
    let used_slots = state
        .slots_by_connection
        .get(&origin_connection_id)
        .copied()
        .unwrap_or(0);
    if used_slots >= MAX_CONFIRMATIONS {
        return Err(issue(
            "esi_capacity",
            "connection",
            "This connection retains up to eight fitting previews and results. Wait for one to expire before preparing another.",
            true,
        ));
    }
    Ok(())
}

pub(super) fn stop_review(state: &mut PushState, id: ReviewId, reason: StopReason, now: Instant) {
    let Some(review) = state.reviews.get_mut(&id) else {
        return;
    };
    let (settled, unresolved) = request_stop(review, reason, now);
    apply_post_transition(state, id, settled, unresolved);
}

pub(super) fn settle_review(state: &mut PushState, id: ReviewId, reason: StopReason, now: Instant) {
    let Some(review) = state.reviews.get_mut(&id) else {
        return;
    };
    let unresolved = finalize_settlement(review, reason, now);
    apply_post_transition(state, id, true, unresolved);
}

pub(super) fn reap(state: &mut PushState, now: Instant) {
    let mut expired_results = Vec::new();
    let mut newly_settled = Vec::new();
    for (&id, review) in &mut state.reviews {
        let Some((kind, at)) = review.deadline() else {
            continue;
        };
        if at > now {
            continue;
        }
        let Some(reason) = kind.stop_reason() else {
            expired_results.push(id);
            continue;
        };
        // A delayed idle wakeup must not extend pre-send or unstarted retention,
        // while a batch already past an in-flight reply settles at `now`.
        let settled_time = if matches!(
            review.stage,
            ReviewStage::Sending {
                current_entry: None,
                ..
            }
        ) {
            now
        } else {
            at
        };
        let (settled, unresolved) = request_stop(review, reason, settled_time);
        if settled {
            newly_settled.push((id, unresolved));
            if matches!(
                review.stage,
                ReviewStage::Settled {
                    results_expires_at,
                    ..
                } if results_expires_at <= now
            ) {
                expired_results.push(id);
            }
        }
    }
    for (id, unresolved) in newly_settled {
        apply_post_transition(state, id, true, unresolved);
    }
    for id in expired_results {
        if let Some(review) = state.reviews.remove(&id) {
            state.by_url_token.remove(&review.url_token);
            state.process_bytes = state.process_bytes.saturating_sub(review.charged_bytes);
            if let Some(count) = state
                .slots_by_connection
                .get_mut(&review.origin_connection_id)
            {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    state
                        .slots_by_connection
                        .remove(&review.origin_connection_id);
                }
            }
        }
    }
}

fn request_stop(
    review: &mut PushReview,
    reason: StopReason,
    now: Instant,
) -> (bool, Option<UnresolvedCheck>) {
    match &review.stage {
        ReviewStage::Settled { .. } | ReviewStage::Stopping { .. } => (false, None),
        ReviewStage::Sending {
            current_entry: Some(_),
            ..
        } => {
            let prev = std::mem::replace(
                &mut review.stage,
                ReviewStage::Settled {
                    stop_reason: reason,
                    results_expires_at: now,
                    tab: None,
                    approval_accepted: true,
                },
            );
            let ReviewStage::Sending {
                tab, current_entry, ..
            } = prev
            else {
                unreachable!("matched above");
            };
            // Dropping `grant` revokes credentials for any future send while the in-flight request settles.
            review.stage = ReviewStage::Stopping {
                pending_stop: reason,
                tab,
                current_entry,
            };
            (false, None)
        }
        ReviewStage::PendingSelection { .. }
        | ReviewStage::Authorizing { .. }
        | ReviewStage::AwaitingApproval { .. }
        | ReviewStage::Approved { .. }
        | ReviewStage::Sending {
            current_entry: None,
            ..
        } => (true, finalize_settlement(review, reason, now)),
    }
}

pub(super) fn finalize_settlement(
    review: &mut PushReview,
    reason: StopReason,
    now: Instant,
) -> Option<UnresolvedCheck> {
    let prev = std::mem::replace(
        &mut review.stage,
        ReviewStage::Settled {
            stop_reason: reason,
            results_expires_at: now,
            tab: None,
            approval_accepted: false,
        },
    );
    let (mut tab, approval_accepted) = match prev {
        ReviewStage::Settled {
            stop_reason,
            results_expires_at,
            tab,
            approval_accepted,
        } => {
            review.stage = ReviewStage::Settled {
                stop_reason,
                results_expires_at,
                tab,
                approval_accepted,
            };
            return None;
        }
        ReviewStage::PendingSelection { .. } | ReviewStage::Authorizing { .. } => (None, false),
        ReviewStage::AwaitingApproval { tab, .. } => (Some(tab), false),
        ReviewStage::Approved { tab, .. }
        | ReviewStage::Sending { tab, .. }
        | ReviewStage::Stopping { tab, .. } => (Some(tab), true),
    };
    if let Some(tab) = &mut tab {
        tab.approval_token = None;
        tab.stop_token = None;
        tab.acknowledgement = None;
    }
    // Checked retention arithmetic: if adding RESULT_RETENTION would overflow the
    // server clock, expire immediately at `now` rather than retaining indefinitely.
    let results_expires_at = now.checked_add(RESULT_RETENTION).unwrap_or(now);
    review.stage = ReviewStage::Settled {
        stop_reason: reason,
        results_expires_at,
        tab,
        approval_accepted,
    };
    for entry in &mut review.entries {
        entry.prepared = None;
        if entry.status == EntryStatus::Pending {
            entry.status = EntryStatus::NotSent;
        }
    }
    review
        .entries
        .iter()
        .find(|entry| entry.status == EntryStatus::OutcomeUnknown)
        .map(|entry| make_unresolved(review.id, entry))
}

pub(super) fn apply_post_transition(
    state: &mut PushState,
    review_id: ReviewId,
    settled: bool,
    unresolved: Option<UnresolvedCheck>,
) {
    if settled && let Some(review) = state.reviews.get_mut(&review_id) {
        state.changed.notify_one();
        state.active_by_character.remove(&review.character.id);
        let compact_total = SETTLED_REVIEW_OVERHEAD_BYTES
            + review
                .entries
                .iter()
                .map(|e| e.compact_bytes)
                .sum::<usize>();
        let old = review.charged_bytes;
        review.charged_bytes = compact_total;
        state.process_bytes = state
            .process_bytes
            .saturating_sub(old)
            .saturating_add(compact_total);
        if let Some(check) = unresolved {
            let char_id = review.character.id;
            if let Some(prev) = state.unresolved_checks.insert(char_id, check) {
                state.process_bytes = state.process_bytes.saturating_sub(prev.byte_cost);
            }
            let added = state.unresolved_checks[&char_id].byte_cost;
            state.process_bytes = state.process_bytes.saturating_add(added);
        }
    }
}

pub(super) fn verify_secret(
    expected: Option<&Zeroizing<String>>,
    actual: &str,
    field: &'static str,
) -> Result<(), Issue> {
    let Some(expected) = expected else {
        return Err(forbidden(field));
    };
    if !ct_eq(expected.as_bytes(), actual.as_bytes()) {
        return Err(forbidden(field));
    }
    Ok(())
}

pub(super) fn verify_tab<'a>(
    review: &'a PushReview,
    tab_secret: &str,
) -> Result<&'a VerifiedTab, Issue> {
    verify_secret(
        review.stage.verified_tab().map(|t| &t.tab_secret),
        tab_secret,
        "tab",
    )?;
    Ok(review.stage.verified_tab().expect("verified tab"))
}

pub(super) fn verify_tab_mut<'a>(
    review: &'a mut PushReview,
    tab_secret: &str,
) -> Result<&'a mut VerifiedTab, Issue> {
    verify_secret(
        review.stage.verified_tab().map(|t| &t.tab_secret),
        tab_secret,
        "tab",
    )?;
    Ok(review.stage.verified_tab_mut().expect("verified tab"))
}

pub(super) fn review_unavailable() -> Issue {
    issue(
        "review_unavailable",
        "review_id",
        "This fitting review is unavailable, expired or belongs to another character or session. Check EVE before preparing a new review if a send may have started.",
        false,
    )
}

pub(super) fn forbidden(field: &'static str) -> Issue {
    issue(
        "permission_denied",
        field,
        "This action is not permitted for the current review state or tab.",
        false,
    )
}

fn memory_limit(entry_index: usize, budget: &str, required: usize, available: usize) -> Issue {
    Issue::new(
        "resource_limit",
        "fits",
        format!(
            "Entry {} exceeded the {budget} review memory budget (required {required} bytes, available {available} bytes). Choose a smaller selection or wait for existing reviews to expire.",
            entry_index + 1
        ),
        true,
    )
}

pub(in crate::mcp::esi) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
