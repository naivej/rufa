//! Pure projections, deadline calculations and byte-budget sizing for push reviews.

use std::time::{Duration, Instant};

use rufa::preview::PreparedEsiPush;

use super::{
    state::{AuthorizeStep, PushReview, ReviewEntry, ReviewStage, UnresolvedCheck},
    types::{
        BrowserFitView, DeadlineKind, EntryStatus, PushCounts, PushEntryMeta, PushEntryStatus,
        PushReviewStatus, ReviewId, StopReason, TRANQUILITY, UnresolvedCheckView,
    },
};

// Reserve the write token before publishing a link, even for concurrent preparations.
pub(super) const REVIEW_OVERHEAD_BYTES: usize =
    size_of::<PushReview>() + crate::mcp::esi::provider::MAX_TOKEN_BYTES + 1024;
pub(super) const SETTLED_REVIEW_OVERHEAD_BYTES: usize = size_of::<PushReview>() + 512;
pub(super) const ENTRY_RESULT_RESERVE_BYTES: usize = 256;
pub(super) const UNRESOLVED_CHECK_OVERHEAD_BYTES: usize = 256;

impl UnresolvedCheck {
    pub(super) fn view(&self) -> UnresolvedCheckView {
        UnresolvedCheckView {
            review_id: self.review_id.to_string(),
            entry_position: self.entry_position,
            workspace: self.workspace,
            revision: self.revision,
            origin: self.origin.clone(),
            fit_name: self.fit_name.clone(),
        }
    }
}

pub(super) fn make_unresolved(review_id: ReviewId, entry: &ReviewEntry) -> UnresolvedCheck {
    let byte_cost =
        UNRESOLVED_CHECK_OVERHEAD_BYTES + entry.meta.final_name.len() + entry.meta.origin.len();
    UnresolvedCheck {
        review_id,
        entry_position: entry.meta.position,
        workspace: entry.meta.workspace,
        revision: entry.meta.revision,
        origin: entry.meta.origin.clone(),
        fit_name: entry.meta.final_name.clone(),
        byte_cost,
    }
}

impl ReviewStage {
    pub(super) fn deadline(&self) -> Option<(DeadlineKind, Instant)> {
        match self {
            Self::PendingSelection {
                review_deadline, ..
            } => Some((DeadlineKind::Review, *review_deadline)),
            Self::Authorizing {
                review_deadline,
                attempt,
            } => {
                let token = match &attempt.step {
                    AuthorizeStep::AwaitingHandoff { grant, .. } => Some(grant.expires_at),
                    _ => None,
                };
                earliest([
                    Some((DeadlineKind::Review, *review_deadline)),
                    Some((DeadlineKind::SignIn, attempt.sign_in_deadline)),
                    token.map(|d| (DeadlineKind::Token, d)),
                ])
            }
            Self::AwaitingApproval {
                review_deadline,
                grant,
                ..
            } => earliest([
                Some((DeadlineKind::Review, *review_deadline)),
                Some((DeadlineKind::Token, grant.expires_at)),
            ]),
            Self::Stopping { .. } => None,
            Self::Approved {
                push_deadline,
                grant,
                ..
            }
            | Self::Sending {
                push_deadline,
                grant,
                ..
            } => earliest([
                Some((DeadlineKind::Push, *push_deadline)),
                Some((DeadlineKind::Token, grant.expires_at)),
            ]),
            Self::Settled {
                results_expires_at, ..
            } => Some((DeadlineKind::Results, *results_expires_at)),
        }
    }
}

impl PushReview {
    pub(super) fn deadline(&self) -> Option<(DeadlineKind, Instant)> {
        self.stage.deadline()
    }

    pub(super) fn active_deadline(&self, now: Instant) -> (Option<DeadlineKind>, u64) {
        match self.deadline() {
            Some((kind, at)) => (Some(kind), ceil_seconds(at.saturating_duration_since(now))),
            None => (None, 0),
        }
    }

    pub(super) fn browser_fits(&self, selected_only: bool) -> Vec<BrowserFitView> {
        self.entries
            .iter()
            .filter(|entry| !selected_only || entry.selected)
            .filter_map(|entry| {
                entry
                    .prepared
                    .as_ref()
                    .map(|p| browser_fit_view(&entry.meta, p))
            })
            .collect()
    }

    pub(super) fn status_view(
        &self,
        unresolved: Option<&UnresolvedCheck>,
        now: Instant,
    ) -> PushReviewStatus {
        let (active_deadline, remaining_seconds) = self.active_deadline(now);
        let mut counts = PushCounts {
            total: self.entries.len(),
            selected: 0,
            excluded: 0,
            pending: 0,
            created: 0,
            rejected: 0,
            rate_limited: 0,
            outcome_unknown: 0,
            not_sent: 0,
        };
        let fits = self
            .entries
            .iter()
            .map(|entry| {
                if entry.status == EntryStatus::Excluded {
                    counts.excluded += 1;
                } else {
                    counts.selected += 1;
                }
                match entry.status {
                    EntryStatus::Pending | EntryStatus::Sending => counts.pending += 1,
                    EntryStatus::Created => counts.created += 1,
                    EntryStatus::Rejected => counts.rejected += 1,
                    EntryStatus::EsiRateLimited => counts.rate_limited += 1,
                    EntryStatus::OutcomeUnknown => counts.outcome_unknown += 1,
                    EntryStatus::NotSent => counts.not_sent += 1,
                    EntryStatus::Excluded => {}
                }
                let retry_remaining_seconds =
                    match (entry.retry_after_seconds, entry.retry_received_at) {
                        (Some(delay), Some(received)) => {
                            let elapsed = now.saturating_duration_since(received);
                            let remaining = Duration::from_secs(delay).saturating_sub(elapsed);
                            Some(ceil_seconds(remaining))
                        }
                        _ => None,
                    };
                PushEntryStatus {
                    meta: entry.meta.clone(),
                    status: entry.status,
                    fitting_id: entry.fitting_id,
                    issue: entry.issue.clone(),
                    retry_after_seconds: entry.retry_after_seconds,
                    retry_remaining_seconds,
                }
            })
            .collect();
        let any_dispatched = self.entries.iter().any(|entry| {
            matches!(
                entry.status,
                EntryStatus::Sending
                    | EntryStatus::Created
                    | EntryStatus::Rejected
                    | EntryStatus::EsiRateLimited
                    | EntryStatus::OutcomeUnknown
            )
        });
        let stop_reason = self.stage.stop_reason();
        PushReviewStatus {
            review_id: self.id.to_string(),
            review_url: self.review_url.clone(),
            server: TRANQUILITY,
            character: self.character.clone(),
            phase: self.stage.phase(),
            active_deadline,
            remaining_seconds,
            review_timeout_seconds: self.review_timeout.as_secs(),
            push_timeout_seconds: self.push_timeout.as_secs(),
            current_entry: self.stage.current_entry(),
            counts,
            fits,
            stop_reason,
            stop_detail: stop_reason
                .and_then(|reason| reason.detail(any_dispatched))
                .map(str::to_owned),
            needs_in_game_check: unresolved.is_some(),
            unresolved_check: unresolved.map(UnresolvedCheck::view),
        }
    }
}

pub(super) fn earliest<const N: usize>(
    items: [Option<(DeadlineKind, Instant)>; N],
) -> Option<(DeadlineKind, Instant)> {
    items.into_iter().flatten().min_by_key(|(_, at)| *at)
}

pub(super) fn expired_deadline<const N: usize>(
    items: [Option<(DeadlineKind, Instant)>; N],
    now: Instant,
) -> Option<(StopReason, Instant)> {
    let (kind, at) = earliest(items)?;
    if at <= now {
        Some((kind.stop_reason()?, at))
    } else {
        None
    }
}

pub(super) fn ceil_seconds(duration: Duration) -> u64 {
    if duration.is_zero() {
        0
    } else {
        duration
            .as_secs()
            .saturating_add(u64::from(duration.subsec_nanos() > 0))
    }
}

fn browser_fit_view(meta: &PushEntryMeta, p: &PreparedEsiPush) -> BrowserFitView {
    BrowserFitView {
        meta: meta.clone(),
        description: p.description_for_browser.clone(),
        eft_text: p.eft_text.clone(),
        item_count: p.items.len(),
        differences: p.differences.clone(),
        warnings: p.warnings.clone(),
        fitting_diagnostics: p.fitting_diagnostics.clone(),
    }
}

pub(super) fn entry_full_bytes(p: &PreparedEsiPush) -> usize {
    entry_compact_bytes(p) + p.retained_bytes()
}

pub(super) fn entry_compact_bytes(p: &PreparedEsiPush) -> usize {
    size_of::<ReviewEntry>() + p.compact_metadata_bytes() + ENTRY_RESULT_RESERVE_BYTES
}
