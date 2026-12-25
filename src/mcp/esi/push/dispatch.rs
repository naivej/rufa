//! Approval acceptance, sequential dispatch and worker-abort settlement.

use std::time::Instant;

use rufa::preview::Issue;

use super::{
    state::{
        ApprovalOutcome, ApprovedDispatch, DispatchJob, PushManager, PushReview, ReviewStage,
        UnresolvedCheck, apply_post_transition, connection_is_alive, finalize_settlement,
        forbidden, reap, review_unavailable, settle_review, stop_review, verify_secret, verify_tab,
    },
    types::*,
    view::expired_deadline,
};
use crate::mcp::esi::{
    Store, issue,
    provider::{PostFittingError, PostFittingErrorKind},
};

impl PushManager {
    pub(super) fn accept_approval(
        &self,
        store: &Store,
        url_token: UrlToken,
        tab_secret: &str,
        approval_token: &str,
        selected_indices: &[usize],
        has_runtime: bool,
    ) -> Result<ApprovalOutcome, Issue> {
        let (mut state, now, id) = self.lock_by_url(url_token)?;
        let character_id = state.reviews.get(&id).expect("indexed review").character.id;
        let has_unresolved = state.unresolved_checks.contains_key(&character_id);
        let review = state.reviews.get(&id).expect("indexed review");
        let tab = verify_tab(review, tab_secret)?;
        // Repeated clicks after acceptance return the existing status without sending again.
        if review.stage.approval_accepted() {
            return Ok(ApprovalOutcome::AlreadyAccepted(
                review.status_view(state.unresolved_checks.get(&character_id), now),
            ));
        }
        let ReviewStage::AwaitingApproval {
            review_deadline,
            grant,
            ..
        } = &review.stage
        else {
            if matches!(
                review.stage.stop_reason(),
                Some(
                    StopReason::ReviewExpired
                        | StopReason::SignInExpired
                        | StopReason::TokenExpired
                )
            ) {
                return Err(review_unavailable());
            }
            return Err(forbidden("phase"));
        };
        let review_deadline = *review_deadline;
        let token_expires = grant.expires_at;
        verify_secret(
            tab.approval_token.as_ref(),
            approval_token,
            "approval_token",
        )?;
        let expected_selected: Vec<usize> = review
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, e)| e.selected.then_some(idx))
            .collect();
        if selected_indices.is_empty() || selected_indices != expected_selected.as_slice() {
            return Err(issue(
                "invalid_input",
                "selected",
                "The selection changed after authorization. Start a new review.",
                false,
            ));
        }
        if !connection_is_alive(review, store) {
            stop_review(&mut state, id, StopReason::ConnectionClosed, now);
            return Err(forbidden("connection"));
        }
        if has_unresolved {
            return Err(issue(
                "needs_in_game_check",
                "character_id",
                "Acknowledge the previous uncertain fitting outcome in EVE before creating another fitting for this character.",
                false,
            ));
        }
        // Checking a large selection can take time. Start the push clock at
        // acceptance and reject the earliest deadline crossed during validation.
        let now = self.clock.now();
        if let Some((reason, at)) = expired_deadline(
            [
                Some((DeadlineKind::Review, review_deadline)),
                Some((DeadlineKind::Token, token_expires)),
            ],
            now,
        ) {
            stop_review(&mut state, id, reason, at);
            return Err(review_unavailable());
        }
        let Some(push_deadline) = now.checked_add(review.push_timeout) else {
            stop_review(&mut state, id, StopReason::DispatchUnavailable, now);
            return Err(issue(
                "invalid_timeout",
                "push_timeout",
                "The configured push deadline cannot be represented on the server clock.",
                false,
            ));
        };
        if !has_runtime {
            stop_review(&mut state, id, StopReason::DispatchUnavailable, now);
            return Err(issue(
                "esi_unavailable",
                "review",
                "Rufa could not start the background push worker. No fitting was sent.",
                true,
            ));
        }
        // Consume approval, retire the review deadline and set the push deadline once.
        let review = state.reviews.get_mut(&id).expect("indexed review");
        let prev = std::mem::replace(
            &mut review.stage,
            ReviewStage::Settled {
                stop_reason: StopReason::DispatchUnavailable,
                results_expires_at: now,
                tab: None,
                approval_accepted: false,
            },
        );
        let ReviewStage::AwaitingApproval { grant, mut tab, .. } = prev else {
            unreachable!("checked above");
        };
        tab.approval_token = None;
        review.stage = ReviewStage::Approved {
            push_deadline,
            grant,
            tab,
        };
        let status = review.status_view(None, now);
        state.changed.notify_one();
        Ok(ApprovalOutcome::Spawn(ApprovedDispatch {
            review_id: id,
            status,
        }))
    }

    pub(super) fn next_dispatch_job(
        &self,
        store: &Store,
        review_id: ReviewId,
    ) -> Option<DispatchJob> {
        let mut state = self.state.lock().ok()?;
        let now = self.clock.now();
        reap(&mut state, now);
        let review = state.reviews.get(&review_id)?;
        match &review.stage {
            ReviewStage::Settled { .. } => return None,
            ReviewStage::Stopping { pending_stop, .. } => {
                let reason = *pending_stop;
                settle_review(&mut state, review_id, reason, now);
                return None;
            }
            _ => {}
        }
        if let Some(reason) = dispatch_stop_reason(review, store, now) {
            settle_review(&mut state, review_id, reason, now);
            return None;
        }
        let Some(next_idx) = review
            .entries
            .iter()
            .position(|e| e.selected && e.status == EntryStatus::Pending)
        else {
            settle_review(&mut state, review_id, StopReason::Completed, now);
            return None;
        };
        let review = state.reviews.get_mut(&review_id).expect("checked review");
        let character_id = review.character.id;
        let Some(body) = review.entries[next_idx]
            .prepared
            .as_ref()
            .map(|p| p.body.clone())
        else {
            settle_review(&mut state, review_id, StopReason::DispatchUnavailable, now);
            return None;
        };
        let entry_position = review.entries[next_idx].meta.position;
        let token = match &mut review.stage {
            ReviewStage::Sending {
                grant,
                current_entry,
                ..
            } => {
                *current_entry = Some(entry_position);
                grant.access_token.clone()
            }
            ReviewStage::Approved { .. } => {
                let prev = std::mem::replace(
                    &mut review.stage,
                    ReviewStage::Settled {
                        stop_reason: StopReason::DispatchUnavailable,
                        results_expires_at: now,
                        tab: None,
                        approval_accepted: true,
                    },
                );
                let ReviewStage::Approved {
                    push_deadline,
                    grant,
                    tab,
                } = prev
                else {
                    unreachable!("matched above");
                };
                let token = grant.access_token.clone();
                review.stage = ReviewStage::Sending {
                    push_deadline,
                    grant,
                    tab,
                    current_entry: Some(entry_position),
                };
                token
            }
            _ => unreachable!("dispatch_stop_reason checked stage"),
        };
        review.entries[next_idx].status = EntryStatus::Sending;
        Some(DispatchJob {
            entry_idx: next_idx,
            character_id,
            access_token: token,
            body,
        })
    }

    /// Record the outcome of one in-flight POST and return whether the worker
    /// should continue to the next selected entry.
    pub(super) fn record_dispatch_reply(
        &self,
        store: &Store,
        review_id: ReviewId,
        entry_idx: usize,
        reply: Result<u64, PostFittingError>,
    ) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let now = self.clock.now();
        let Some(review) = state.reviews.get_mut(&review_id) else {
            return false;
        };
        if matches!(review.stage, ReviewStage::Settled { .. }) {
            return false;
        }
        match &mut review.stage {
            ReviewStage::Sending { current_entry, .. }
            | ReviewStage::Stopping { current_entry, .. } => *current_entry = None,
            _ => {}
        }
        let mut stop_now: Option<StopReason> = None;
        match reply {
            Ok(fitting_id) => {
                let entry = &mut review.entries[entry_idx];
                entry.status = EntryStatus::Created;
                entry.fitting_id = Some(fitting_id);
            }
            Err(PostFittingError {
                kind,
                issue: err,
                retry_after_seconds,
                received_at,
            }) => {
                let entry = &mut review.entries[entry_idx];
                match kind {
                    PostFittingErrorKind::RateLimited => {
                        entry.status = EntryStatus::EsiRateLimited;
                        entry.issue = Some(err);
                        entry.retry_after_seconds = retry_after_seconds;
                        entry.retry_received_at = retry_after_seconds.map(|_| received_at);
                        stop_now = Some(StopReason::RateLimited);
                    }
                    PostFittingErrorKind::Rejected => {
                        entry.status = EntryStatus::Rejected;
                        entry.issue = Some(err);
                        stop_now = Some(StopReason::Rejected);
                    }
                    PostFittingErrorKind::OutcomeUnknown => {
                        entry.status = EntryStatus::OutcomeUnknown;
                        entry.issue = Some(err);
                        stop_now = Some(StopReason::OutcomeUnknown);
                    }
                }
            }
        }
        let more_pending = review
            .entries
            .iter()
            .any(|e| e.selected && e.status == EntryStatus::Pending);
        let settle_reason = if let Some(reason) = stop_now {
            Some(reason)
        } else if !more_pending {
            // Count a confirmed final creation even if its reply arrived after a stop or cutoff.
            Some(StopReason::Completed)
        } else if let ReviewStage::Stopping { pending_stop, .. } = review.stage {
            Some(pending_stop)
        } else {
            // Settle at `now` if a cutoff passed while this request was in flight,
            // so result retention always starts at actual settlement.
            dispatch_stop_reason(review, store, now)
        };
        if let Some(reason) = settle_reason {
            settle_review(&mut state, review_id, reason, now);
            return false;
        }
        true
    }

    pub(super) fn abort_worker(&self, review_id: ReviewId) {
        if let Ok(mut state) = self.state.lock() {
            let now = self.clock.now();
            reap(&mut state, now);
            if let Some(review) = state.reviews.get_mut(&review_id)
                && !matches!(review.stage, ReviewStage::Settled { .. })
            {
                let unresolved = record_worker_abort(review, now);
                apply_post_transition(&mut state, review_id, true, unresolved);
            }
        }
    }
}

fn dispatch_stop_reason(review: &PushReview, store: &Store, now: Instant) -> Option<StopReason> {
    if !connection_is_alive(review, store) {
        return Some(StopReason::ConnectionClosed);
    }
    let (push_deadline, grant_expires) = match &review.stage {
        ReviewStage::Approved {
            push_deadline,
            grant,
            ..
        }
        | ReviewStage::Sending {
            push_deadline,
            grant,
            ..
        } => (*push_deadline, grant.expires_at),
        _ => return Some(StopReason::DispatchUnavailable),
    };
    expired_deadline(
        [
            Some((DeadlineKind::Push, push_deadline)),
            Some((DeadlineKind::Token, grant_expires)),
        ],
        now,
    )
    .map(|(reason, _)| reason)
}

fn record_worker_abort(review: &mut PushReview, now: Instant) -> Option<UnresolvedCheck> {
    let mut had_in_flight = false;
    for entry in &mut review.entries {
        if entry.status == EntryStatus::Sending {
            entry.status = EntryStatus::OutcomeUnknown;
            entry.issue = Some(crate::mcp::esi::fittings::unconfirmed());
            had_in_flight = true;
        }
    }
    let reason = if had_in_flight {
        StopReason::OutcomeUnknown
    } else if let ReviewStage::Stopping { pending_stop, .. } = review.stage {
        pending_stop
    } else {
        StopReason::DispatchUnavailable
    };
    finalize_settlement(review, reason, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::esi::{
        provider::Character,
        push::state::{ReviewEntry, VerifiedTab, WriteGrant},
    };
    use std::time::Duration;
    use uuid::Uuid;
    use zeroize::Zeroizing;

    fn sample_review(stage: ReviewStage, entry_statuses: &[EntryStatus]) -> PushReview {
        let entries = entry_statuses
            .iter()
            .enumerate()
            .map(|(idx, &status)| ReviewEntry {
                meta: PushEntryMeta {
                    position: idx + 1,
                    workspace: 1,
                    revision: (idx + 1) as u64,
                    origin: "eft".into(),
                    ship_type_id: 602,
                    ship_name: "Kestrel".into(),
                    final_name: format!("Fit {}", idx + 1),
                    loaded_charges: false,
                    include_notes: false,
                },
                selected: true,
                status,
                fitting_id: (status == EntryStatus::Created).then_some(100 + idx as u64),
                issue: None,
                retry_after_seconds: None,
                retry_received_at: None,
                prepared: None,
                full_bytes: 512,
                compact_bytes: 256,
            })
            .collect();
        PushReview {
            id: ReviewId(Uuid::new_v4()),
            url_token: UrlToken(Uuid::new_v4()),
            review_url: "http://127.0.0.1:1/esi/push/test".into(),
            origin_connection_id: Uuid::new_v4(),
            connection_alive: true,
            character: Character {
                id: 123,
                name: "Pilot 123".into(),
            },
            review_timeout: Duration::from_secs(300),
            push_timeout: Duration::from_secs(300),
            stage,
            entries,
            charged_bytes: 1024,
        }
    }

    fn dummy_tab() -> VerifiedTab {
        VerifiedTab {
            tab_secret: Zeroizing::new("secret".into()),
            approval_token: None,
            stop_token: None,
            acknowledgement: None,
        }
    }

    fn dummy_grant(now: Instant) -> WriteGrant {
        WriteGrant {
            access_token: Zeroizing::new("tok".into()),
            expires_at: now + Duration::from_secs(600),
        }
    }

    #[test]
    fn worker_abort_only_marks_outcome_unknown_when_a_request_was_in_flight() {
        let now = Instant::now();

        // 1. Pre-dispatch abort (Approved, zero Sending): DispatchUnavailable, no unresolved check.
        let mut pre = sample_review(
            ReviewStage::Approved {
                push_deadline: now + Duration::from_secs(300),
                grant: dummy_grant(now),
                tab: dummy_tab(),
            },
            &[EntryStatus::Pending, EntryStatus::Pending],
        );
        assert!(record_worker_abort(&mut pre, now).is_none());
        assert_eq!(
            pre.stage.stop_reason(),
            Some(StopReason::DispatchUnavailable)
        );
        assert!(pre.entries.iter().all(|e| e.status == EntryStatus::NotSent));

        // 2. Between-send abort while Stopping (no Sending entry): preserves pending_stop.
        let mut between = sample_review(
            ReviewStage::Stopping {
                pending_stop: StopReason::Cancelled,
                tab: dummy_tab(),
                current_entry: None,
            },
            &[EntryStatus::Created, EntryStatus::Pending],
        );
        assert!(record_worker_abort(&mut between, now).is_none());
        assert_eq!(between.stage.stop_reason(), Some(StopReason::Cancelled));
        assert_eq!(between.entries[0].status, EntryStatus::Created);
        assert_eq!(between.entries[1].status, EntryStatus::NotSent);

        // 3. In-flight abort (entry 2 Sending): marks entry 2 OutcomeUnknown and returns UnresolvedCheck.
        let mut inflight = sample_review(
            ReviewStage::Sending {
                push_deadline: now + Duration::from_secs(300),
                grant: dummy_grant(now),
                tab: dummy_tab(),
                current_entry: Some(2),
            },
            &[
                EntryStatus::Created,
                EntryStatus::Sending,
                EntryStatus::Pending,
            ],
        );
        let unresolved = record_worker_abort(&mut inflight, now).expect("unresolved check");
        assert_eq!(unresolved.entry_position, 2);
        assert_eq!(
            inflight.stage.stop_reason(),
            Some(StopReason::OutcomeUnknown)
        );
        assert_eq!(inflight.entries[0].status, EntryStatus::Created);
        assert_eq!(inflight.entries[1].status, EntryStatus::OutcomeUnknown);
        assert_eq!(inflight.entries[2].status, EntryStatus::NotSent);
    }
}
