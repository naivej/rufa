//! Browser selection, OAuth write-only authorization, handoff and verified tab actions.

use std::collections::HashSet;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rufa::preview::Issue;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{
    state::{
        Acknowledgement, AuthorizeAttempt, AuthorizeStep, CallbackClaim, PushManager, PushState,
        ReviewStage, StartedAuthorize, VerifiedTab, WriteGrant, connection_is_alive, ct_eq,
        forbidden, reap, review_unavailable, stop_review, verify_secret, verify_tab,
        verify_tab_mut,
    },
    types::*,
    view::expired_deadline,
};
use crate::mcp::esi::{
    ConsentCallback, Store, issue,
    provider::{Grant, ScopeSet},
    random_secret,
};

impl PushManager {
    pub(in crate::mcp::esi) fn selection_page(
        &self,
        url_token: UrlToken,
    ) -> Result<Option<SelectionPageData>, Issue> {
        let (state, now, id) = self.lock_by_url(url_token)?;
        let review = state.reviews.get(&id).expect("indexed review");
        let ReviewStage::PendingSelection {
            authorize_form_token,
            cancel_form_token,
            ..
        } = &review.stage
        else {
            return Ok(None);
        };
        let (_, remaining_seconds) = review.active_deadline(now);
        Ok(Some(SelectionPageData {
            review_url_token: url_token.to_string(),
            character: review.character.clone(),
            server: TRANQUILITY,
            review_timeout_seconds: review.review_timeout.as_secs(),
            push_timeout_seconds: review.push_timeout.as_secs(),
            remaining_seconds,
            authorize_form_token: authorize_form_token.as_str().to_owned(),
            cancel_form_token: cancel_form_token.as_str().to_owned(),
            fits: review.browser_fits(false),
        }))
    }

    pub(in crate::mcp::esi) fn status_by_url(
        &self,
        url_token: UrlToken,
    ) -> Result<PushReviewStatus, Issue> {
        let (state, now, id) = self.lock_by_url(url_token)?;
        let review = state.reviews.get(&id).expect("indexed review");
        Ok(review.status_view(state.unresolved_checks.get(&review.character.id), now))
    }

    pub(in crate::mcp::esi) fn verified_status_by_url(
        &self,
        url_token: UrlToken,
        tab_secret: &str,
    ) -> Result<VerifiedStatusResponse, Issue> {
        let (mut state, now, id) = self.lock_by_url(url_token)?;
        let character_id = state.reviews.get(&id).expect("indexed review").character.id;
        let PushState {
            reviews,
            unresolved_checks,
            ..
        } = &mut *state;
        let check = unresolved_checks.get(&character_id);
        let review = reviews.get_mut(&id).expect("indexed review");
        let controls_active = review.connection_alive;
        let phase = review.stage.phase();
        let tab = verify_tab_mut(review, tab_secret)?;
        // Only the verified tab for this outcome or a new, pending approval
        // can acknowledge it. A token for an earlier outcome must never migrate.
        if tab
            .acknowledgement
            .as_ref()
            .is_some_and(|ack| !check.is_some_and(|c| ack.matches(c)))
        {
            tab.acknowledgement = None;
        }
        if controls_active
            && phase == ReviewPhase::Settled
            && let Some(check) = check.filter(|c| c.review_id == id)
            && tab.acknowledgement.is_none()
        {
            tab.acknowledgement = Some(Acknowledgement::new(check)?);
        }
        let stop_token = if controls_active && phase != ReviewPhase::Settled {
            tab.stop_token.as_ref().map(|t| t.as_str().to_owned())
        } else {
            None
        };
        let ack_token = if controls_active {
            tab.acknowledgement
                .as_ref()
                .map(|a| a.token.as_str().to_owned())
        } else {
            None
        };
        let review = state.reviews.get(&id).expect("indexed review");
        let status = review.status_view(state.unresolved_checks.get(&character_id), now);
        Ok(VerifiedStatusResponse {
            status,
            controls_active,
            stop_token,
            ack_token,
        })
    }

    pub(in crate::mcp::esi) fn cancel_by_form(
        &self,
        url_token: UrlToken,
        form_token: &str,
    ) -> Result<(), Issue> {
        let (mut state, now, id) = self.lock_by_url(url_token)?;
        let review = state.reviews.get(&id).expect("indexed review");
        let ReviewStage::PendingSelection {
            cancel_form_token, ..
        } = &review.stage
        else {
            return Err(review_unavailable());
        };
        verify_secret(Some(cancel_form_token), form_token, "form_token")?;
        stop_review(&mut state, id, StopReason::Cancelled, now);
        Ok(())
    }

    pub(in crate::mcp::esi) fn stop_by_tab(
        &self,
        url_token: UrlToken,
        tab_secret: &str,
        stop_token: &str,
    ) -> Result<PushReviewStatus, Issue> {
        let (mut state, now, id) = self.lock_by_url(url_token)?;
        let review = state.reviews.get(&id).expect("indexed review");
        if !review.connection_alive {
            return Err(forbidden("connection"));
        }
        let tab = verify_tab(review, tab_secret)?;
        verify_secret(tab.stop_token.as_ref(), stop_token, "stop_token")?;
        if !matches!(
            review.stage.phase(),
            ReviewPhase::Settled | ReviewPhase::Stopping
        ) {
            stop_review(&mut state, id, StopReason::Cancelled, now);
        }
        let review = state.reviews.get(&id).expect("indexed review");
        Ok(review.status_view(state.unresolved_checks.get(&review.character.id), now))
    }

    pub(in crate::mcp::esi) fn acknowledge_by_tab(
        &self,
        url_token: UrlToken,
        tab_secret: &str,
        ack_token: &str,
    ) -> Result<PushReviewStatus, Issue> {
        let (mut state, now, id) = self.lock_by_url(url_token)?;
        let character_id = state.reviews.get(&id).expect("indexed review").character.id;
        let review = state.reviews.get_mut(&id).expect("indexed review");
        if !review.connection_alive {
            return Err(forbidden("connection"));
        }
        if !matches!(
            review.stage.phase(),
            ReviewPhase::AwaitingApproval | ReviewPhase::Settled
        ) {
            return Err(forbidden("ack_token"));
        }
        let tab = verify_tab_mut(review, tab_secret)?;
        verify_secret(
            tab.acknowledgement.as_ref().map(|a| &a.token),
            ack_token,
            "ack_token",
        )?;
        // Single-use acknowledgement clears only the block, preserving the original outcome.
        let ack = tab
            .acknowledgement
            .take()
            .expect("verified acknowledgement");
        if !state
            .unresolved_checks
            .get(&character_id)
            .is_some_and(|c| ack.matches(c))
        {
            return Err(forbidden("ack_token"));
        }
        if let Some(removed) = state.unresolved_checks.remove(&character_id) {
            state.process_bytes = state.process_bytes.saturating_sub(removed.byte_cost);
        }
        let review = state.reviews.get(&id).expect("indexed review");
        Ok(review.status_view(None, now))
    }

    pub(super) fn begin_authorize(
        &self,
        store: &Store,
        url_token: UrlToken,
        req: AuthorizeRequest,
    ) -> Result<StartedAuthorize, Issue> {
        let (mut state, now, id) = self.lock_by_url(url_token)?;
        let review = state.reviews.get(&id).expect("indexed review");
        let ReviewStage::PendingSelection {
            review_deadline,
            authorize_form_token,
            ..
        } = &review.stage
        else {
            return Err(forbidden("phase"));
        };
        let review_deadline = *review_deadline;
        verify_secret(Some(authorize_form_token), &req.form_token, "form_token")?;
        if !connection_is_alive(review, store) {
            stop_review(&mut state, id, StopReason::ConnectionClosed, now);
            return Err(forbidden("connection"));
        }
        if review_deadline <= now {
            stop_review(&mut state, id, StopReason::ReviewExpired, now);
            return Err(review_unavailable());
        }
        if req.selected_indices.is_empty() || req.selected_indices.len() > review.entries.len() {
            return Err(issue(
                "invalid_input",
                "selected",
                "Select at least one fitting before authorizing with EVE.",
                false,
            ));
        }
        let mut prev = None;
        for &idx in &req.selected_indices {
            if idx >= review.entries.len() || prev.is_some_and(|p| idx <= p) {
                return Err(issue(
                    "invalid_input",
                    "selected",
                    "Selected fitting indices must be valid, distinct and ordered.",
                    false,
                ));
            }
            prev = Some(idx);
        }
        let oauth_state = random_secret()?;
        let verifier = Zeroizing::new(random_secret()?);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let sign_in_deadline = now
            .checked_add(SIGN_IN_LIFETIME)
            .map_or(review_deadline, |limit| limit.min(review_deadline));

        // Lock selection atomically and release excluded bodies and metadata bytes.
        let selected: HashSet<usize> = req.selected_indices.into_iter().collect();
        let review = state.reviews.get_mut(&id).expect("indexed review");
        let mut refunded = 0usize;
        for (idx, entry) in review.entries.iter_mut().enumerate() {
            if selected.contains(&idx) {
                entry.selected = true;
            } else {
                entry.selected = false;
                entry.status = EntryStatus::Excluded;
                if entry.prepared.take().is_some() {
                    refunded += entry.full_bytes.saturating_sub(entry.compact_bytes);
                }
            }
        }
        review.charged_bytes = review.charged_bytes.saturating_sub(refunded);
        review.stage = ReviewStage::Authorizing {
            review_deadline,
            attempt: AuthorizeAttempt {
                secret_digest: req.secret_digest,
                sign_in_deadline,
                step: AuthorizeStep::AwaitingCallback {
                    state: oauth_state.clone(),
                    verifier,
                    channel: req.channel,
                },
            },
        };
        state.process_bytes = state.process_bytes.saturating_sub(refunded);
        state.changed.notify_one();
        Ok(StartedAuthorize {
            oauth_state,
            challenge,
        })
    }

    pub(super) fn claim_callback<'a>(
        &self,
        store: &Store,
        oauth_state: &str,
        callback: &ConsentCallback<'a>,
    ) -> Option<CallbackClaim<'a>> {
        let mut state = self.state.lock().ok()?;
        let now = self.clock.now();
        reap(&mut state, now);
        let review_id = state.reviews.iter().find_map(|(&id, review)| {
            matches!(
                &review.stage,
                ReviewStage::Authorizing {
                    attempt: AuthorizeAttempt {
                        step: AuthorizeStep::AwaitingCallback { state: expected, .. },
                        ..
                    },
                    ..
                } if ct_eq(expected.as_bytes(), oauth_state.as_bytes())
            )
            .then_some(id)
        })?;
        let review = state.reviews.get(&review_id).expect("matched review");
        if !connection_is_alive(review, store) {
            stop_review(&mut state, review_id, StopReason::ConnectionClosed, now);
            return Some(CallbackClaim::Finished(PushCallbackOutcome::Unavailable));
        }
        let code = match *callback {
            ConsentCallback::Code(code) => code,
            ConsentCallback::Denied => {
                stop_review(&mut state, review_id, StopReason::Denied, now);
                return Some(CallbackClaim::Finished(PushCallbackOutcome::Denied));
            }
            ConsentCallback::InvalidScope => {
                stop_review(&mut state, review_id, StopReason::ScopeRefused, now);
                return Some(CallbackClaim::Finished(PushCallbackOutcome::ScopeRefused));
            }
            ConsentCallback::ProviderError { .. } => {
                stop_review(&mut state, review_id, StopReason::AuthorizationFailed, now);
                return Some(CallbackClaim::Finished(PushCallbackOutcome::Unavailable));
            }
        };
        let review = state.reviews.get_mut(&review_id).expect("matched review");
        let ReviewStage::Authorizing {
            review_deadline,
            attempt,
        } = &mut review.stage
        else {
            return Some(CallbackClaim::Finished(PushCallbackOutcome::Unavailable));
        };
        let review_deadline = *review_deadline;
        let sign_in_deadline = attempt.sign_in_deadline;
        if let Some((reason, _)) = expired_deadline(
            [
                Some((DeadlineKind::Review, review_deadline)),
                Some((DeadlineKind::SignIn, sign_in_deadline)),
            ],
            now,
        ) {
            stop_review(&mut state, review_id, reason, now);
            return Some(CallbackClaim::Finished(PushCallbackOutcome::Unavailable));
        }
        let prev_step = std::mem::replace(
            &mut attempt.step,
            AuthorizeStep::Exchanging {
                channel: String::new(),
            },
        );
        let AuthorizeStep::AwaitingCallback {
            verifier, channel, ..
        } = prev_step
        else {
            return Some(CallbackClaim::Finished(PushCallbackOutcome::Unavailable));
        };
        attempt.step = AuthorizeStep::Exchanging { channel };
        Some(CallbackClaim::Exchange {
            review_id,
            verifier,
            code,
        })
    }

    pub(super) fn complete_exchange(
        &self,
        store: &Store,
        review_id: ReviewId,
        exchanged: Result<Grant, Issue>,
    ) -> Option<PushCallbackOutcome> {
        let mut state = self.state.lock().ok()?;
        let now = self.clock.now();
        reap(&mut state, now);
        let review = state.reviews.get(&review_id)?;
        let ReviewStage::Authorizing {
            review_deadline,
            attempt:
                AuthorizeAttempt {
                    sign_in_deadline,
                    step: AuthorizeStep::Exchanging { .. },
                    ..
                },
        } = &review.stage
        else {
            return Some(PushCallbackOutcome::Unavailable);
        };
        if let Some((reason, _)) = expired_deadline(
            [
                Some((DeadlineKind::Review, *review_deadline)),
                Some((DeadlineKind::SignIn, *sign_in_deadline)),
            ],
            now,
        ) {
            stop_review(&mut state, review_id, reason, now);
            return Some(PushCallbackOutcome::Unavailable);
        }
        if !connection_is_alive(review, store) {
            stop_review(&mut state, review_id, StopReason::ConnectionClosed, now);
            return Some(PushCallbackOutcome::Unavailable);
        }
        let mut grant = match exchanged {
            Ok(grant) => grant,
            Err(_) => {
                stop_review(&mut state, review_id, StopReason::AuthorizationFailed, now);
                return Some(PushCallbackOutcome::Unavailable);
            }
        };
        // Immediately discard any refresh token. Push grants never persist or refresh.
        drop(grant.refresh_token.take());
        match grant.scope {
            ScopeSet::WriteOnly => {}
            ScopeSet::ReadAndWrite => {
                stop_review(&mut state, review_id, StopReason::ScopeMismatch, now);
                return Some(PushCallbackOutcome::CombinedScopeRejected);
            }
            ScopeSet::Read => {
                stop_review(&mut state, review_id, StopReason::ScopeRefused, now);
                return Some(PushCallbackOutcome::ScopeRefused);
            }
        }
        if grant.identity.id != review.character.id {
            stop_review(&mut state, review_id, StopReason::CharacterMismatch, now);
            return Some(PushCallbackOutcome::Unavailable);
        }
        if grant.expires_at <= now {
            stop_review(&mut state, review_id, StopReason::TokenExpired, now);
            return Some(PushCallbackOutcome::Unavailable);
        }
        let Ok(receipt) = random_secret() else {
            stop_review(&mut state, review_id, StopReason::AuthorizationFailed, now);
            return Some(PushCallbackOutcome::Unavailable);
        };
        let receipt = Zeroizing::new(receipt);
        let receipt_out = receipt.as_str().to_owned();
        let review = state.reviews.get_mut(&review_id).expect("checked review");
        let ReviewStage::Authorizing { attempt, .. } = &mut review.stage else {
            unreachable!("checked above");
        };
        let prev_step = std::mem::replace(
            &mut attempt.step,
            AuthorizeStep::AwaitingHandoff {
                receipt,
                grant: WriteGrant {
                    access_token: grant.access_token,
                    expires_at: grant.expires_at,
                },
            },
        );
        let AuthorizeStep::Exchanging { channel } = prev_step else {
            unreachable!("checked above");
        };
        state.changed.notify_one();
        Some(PushCallbackOutcome::Ready {
            channel,
            receipt: receipt_out,
        })
    }

    pub(super) fn abort_exchange(&self, review_id: ReviewId) {
        if let Ok(mut state) = self.state.lock() {
            let now = self.clock.now();
            reap(&mut state, now);
            if let Some(review) = state.reviews.get(&review_id)
                && matches!(
                    review.stage,
                    ReviewStage::Authorizing {
                        attempt: AuthorizeAttempt {
                            step: AuthorizeStep::Exchanging { .. },
                            ..
                        },
                        ..
                    }
                )
            {
                stop_review(&mut state, review_id, StopReason::AuthorizationFailed, now);
            }
        }
    }

    pub(super) fn complete_handoff(
        &self,
        store: &Store,
        url_token: UrlToken,
        browser_secret: &str,
        receipt: &str,
    ) -> Result<HandoffResponse, Issue> {
        let (mut state, now, id) = self.lock_by_url(url_token)?;
        let character_id = state.reviews.get(&id).expect("indexed review").character.id;
        let review = state.reviews.get(&id).expect("indexed review");
        let ReviewStage::Authorizing {
            review_deadline,
            attempt,
        } = &review.stage
        else {
            return Err(forbidden("phase"));
        };
        let AuthorizeStep::AwaitingHandoff {
            receipt: expected_receipt,
            grant,
        } = &attempt.step
        else {
            return Err(forbidden("handoff"));
        };
        let actual_digest: [u8; 32] = Sha256::digest(browser_secret.as_bytes()).into();
        if !ct_eq(&actual_digest, &attempt.secret_digest)
            || !ct_eq(receipt.as_bytes(), expected_receipt.as_bytes())
        {
            return Err(forbidden("proof"));
        }
        if let Some((reason, _)) = expired_deadline(
            [
                Some((DeadlineKind::Review, *review_deadline)),
                Some((DeadlineKind::SignIn, attempt.sign_in_deadline)),
                Some((DeadlineKind::Token, grant.expires_at)),
            ],
            now,
        ) {
            stop_review(&mut state, id, reason, now);
            return Err(review_unavailable());
        }
        if !connection_is_alive(review, store) {
            stop_review(&mut state, id, StopReason::ConnectionClosed, now);
            return Err(forbidden("connection"));
        }
        // Prepare replacements only after verifying the proof, before consuming it.
        let PushState {
            reviews,
            unresolved_checks,
            ..
        } = &mut *state;
        let check = unresolved_checks.get(&character_id);
        let acknowledgement = check.map(Acknowledgement::new).transpose()?;
        let unresolved_view = check.map(super::state::UnresolvedCheck::view);
        let tab_secret = Zeroizing::new(random_secret()?);
        let approval_token = Zeroizing::new(random_secret()?);
        let stop_token = Zeroizing::new(random_secret()?);
        let tab_secret_out = tab_secret.as_str().to_owned();
        let approval_out = approval_token.as_str().to_owned();
        let stop_out = stop_token.as_str().to_owned();
        let ack_out = acknowledgement
            .as_ref()
            .map(|a| a.token.as_str().to_owned());

        // Consume initial proofs and end the sign-in timer atomically.
        let review = reviews.get_mut(&id).expect("indexed review");
        let prev = std::mem::replace(
            &mut review.stage,
            ReviewStage::Settled {
                stop_reason: StopReason::AuthorizationFailed,
                results_expires_at: now,
                tab: None,
                approval_accepted: false,
            },
        );
        let ReviewStage::Authorizing {
            review_deadline,
            attempt:
                AuthorizeAttempt {
                    step: AuthorizeStep::AwaitingHandoff { grant, .. },
                    ..
                },
        } = prev
        else {
            unreachable!("checked above");
        };
        review.stage = ReviewStage::AwaitingApproval {
            review_deadline,
            grant,
            tab: VerifiedTab {
                tab_secret,
                approval_token: Some(approval_token),
                stop_token: Some(stop_token),
                acknowledgement,
            },
        };
        let (_, remaining_seconds) = review.active_deadline(now);
        let selected_indices: Vec<usize> = review
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, e)| e.selected.then_some(idx))
            .collect();
        Ok(HandoffResponse {
            tab_secret: tab_secret_out,
            approval_token: approval_out,
            stop_token: stop_out,
            ack_token: ack_out,
            character: review.character.clone(),
            server: TRANQUILITY,
            remaining_seconds,
            selected_indices,
            needs_in_game_check: unresolved_view.is_some(),
            unresolved_check: unresolved_view,
            fits: review.browser_fits(true),
        })
    }
}
