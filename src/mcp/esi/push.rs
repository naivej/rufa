//! One-time, browser-approved EVE fitting push reviews with isolated write grants.

mod auth;
mod dispatch;
mod state;
mod types;
mod view;
mod worker;

use std::sync::Arc;

use rufa::preview::{Issue, PreparedEsiPush, Preview};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zeroize::Zeroizing;

pub(crate) use types::{
    ActiveReviewSummary, PushConfig, PushFitInput, PushFittingAction, PushFittingOutcome,
    PushReviewPreview, PushReviewStatus,
};
#[cfg(test)]
pub(super) use types::{EntryStatus, ReviewPhase, StopReason};

#[cfg(test)]
pub(super) use state::Clock;
pub(super) use state::PushManager;
pub(super) use types::{
    AuthorizeRequest, BrowserFitView, COMBINED_SCOPE_REJECTED_DETAIL, HandoffResponse,
    PushCallbackOutcome, SelectionPageData, UrlToken, WRITE_SCOPE_REFUSED_DETAIL,
};

use state::{ApprovalOutcome, CallbackClaim, PreparedBatch, review_unavailable};
use types::{ReviewId, TRANQUILITY};
use worker::PushExchangeGuard;

use super::{
    ConsentCallback, Esi, issue, listener_unavailable,
    provider::{Character, ScopeSet},
    random_secret, unknown,
};

pub(super) struct PrepareTarget {
    pub origin_connection_id: Uuid,
    pub character: Character,
    pub inputs: Vec<PushFitInput>,
}

impl Esi {
    pub(crate) fn push_enabled(&self) -> bool {
        self.push.is_some()
    }

    pub(crate) fn release_workspace(
        &self,
        preview: &Preview,
        request: rufa::preview::ReleaseWorkspace,
    ) -> Result<rufa::preview::ReleaseResult, Issue> {
        match &self.push {
            Some(push) => push.release_workspace(request.workspace, || preview.release(request)),
            None => preview.release(request),
        }
    }

    pub(crate) fn manage_push_fittings(
        &self,
        preview: &Preview,
        request: PushFittingAction,
        cancellation: &CancellationToken,
    ) -> Result<PushFittingOutcome, Issue> {
        let Some(push) = &self.push else {
            return Err(issue(
                "permission_denied",
                "action",
                "One-time fitting push mode is not enabled. Start Rufa with --esi-push-on-demand.",
                false,
            ));
        };
        match request {
            PushFittingAction::PostStatus {
                review_id,
                character_id,
            } => push
                .status(&review_id, character_id)
                .map(PushFittingOutcome::Status),
            PushFittingAction::CancelPreview {
                review_id,
                character_id,
            } => push
                .cancel(&review_id, character_id)
                .map(PushFittingOutcome::Status),
            PushFittingAction::PreviewPost {
                server,
                connection,
                character_id,
                workspace,
                revision,
                loaded_charges,
                include_notes,
                fits,
            } => {
                if self.listener_closed.is_cancelled() {
                    return Err(listener_unavailable());
                }
                if server != TRANQUILITY {
                    return Err(issue(
                        "unsupported_server",
                        "server",
                        "EVE fitting pushes target Tranquility only. Never substitute Tranquility for another server; use export_fit with format eft for manual import on Thunderdome.",
                        false,
                    ));
                }
                let inputs =
                    resolve_fit_inputs(workspace, revision, loaded_charges, include_notes, fits)?;
                let (origin_connection_id, character) = {
                    let conn = self.connection(&connection)?;
                    if conn.character.id != character_id {
                        return Err(issue(
                            "esi_character_mismatch",
                            "character_id",
                            "The selected character does not match this connection. Check get_esi_connection before preparing a review.",
                            false,
                        ));
                    }
                    if conn.closed.is_cancelled() {
                        return Err(unknown("connection"));
                    }
                    (conn.id, conn.character.clone())
                };
                self.prepare_push_review_with(
                    push,
                    PrepareTarget {
                        origin_connection_id,
                        character,
                        inputs,
                    },
                    cancellation,
                    |input| {
                        preview.prepare_esi_push(
                            input.workspace,
                            input.revision,
                            input.loaded_charges,
                            input.include_notes,
                            cancellation,
                        )
                    },
                    |ws| preview.has_workspace(ws),
                )
                .map(PushFittingOutcome::Preview)
            }
        }
    }

    pub(super) fn prepare_push_review_with(
        &self,
        push: &PushManager,
        target: PrepareTarget,
        cancellation: &CancellationToken,
        prepare_one: impl Fn(&PushFitInput) -> Result<PreparedEsiPush, Issue>,
        has_workspace: impl Fn(u64) -> bool,
    ) -> Result<PushReviewPreview, Issue> {
        let result = (|| {
            let listener = self.reserve_listener()?;
            let mut guard =
                push.begin_preparation(target.origin_connection_id, target.character.id)?;
            drop(listener);
            let (entries, required_workspaces) =
                PushManager::build_entries(&mut guard, target.inputs, cancellation, prepare_one)?;
            if cancellation.is_cancelled() {
                return Err(issue(
                    "cancelled",
                    "revision",
                    "Preparation was cancelled before a review was published.",
                    true,
                ));
            }
            let review_id = ReviewId(Uuid::new_v4());
            let url_token = UrlToken(Uuid::new_v4());
            let batch = PreparedBatch {
                review_id,
                url_token,
                review_url: format!("http://{}/esi/push/{url_token}", self.authority()),
                origin_connection_id: target.origin_connection_id,
                character: target.character,
                entries,
                required_workspaces,
                authorize_form_token: Zeroizing::new(random_secret()?),
                cancel_form_token: Zeroizing::new(random_secret()?),
            };
            // Lock ordering: Esi::store -> PushManager::state.
            let store = self.store()?;
            push.publish_batch(&store, guard, batch, cancellation, has_workspace)
        })();
        if result.is_err() {
            self.release_listener_if_idle_now();
        }
        result
    }

    pub(super) fn push_authorize(
        &self,
        url_token: UrlToken,
        req: AuthorizeRequest,
    ) -> Result<reqwest::Url, Issue> {
        let push = self.push.as_ref().ok_or_else(review_unavailable)?;
        let store = self.store()?;
        let started = push.begin_authorize(&store, url_token, req)?;
        Ok(self.authorize_url(
            ScopeSet::WriteOnly,
            &started.oauth_state,
            &started.challenge,
        ))
    }

    pub(super) async fn push_callback(
        &self,
        oauth_state: &str,
        callback: &ConsentCallback<'_>,
    ) -> Option<PushCallbackOutcome> {
        let push = self.push.as_ref()?;
        let (review_id, verifier, code) = {
            let store = self.store().ok()?;
            match push.claim_callback(&store, oauth_state, callback)? {
                CallbackClaim::Exchange {
                    review_id,
                    verifier,
                    code,
                } => (review_id, verifier, code),
                CallbackClaim::Finished(outcome) => return Some(outcome),
            }
        };
        let _exchange_guard = PushExchangeGuard {
            esi: self,
            review_id,
        };
        let exchanged = self.provider.exchange(code, verifier.as_str()).await;
        let store = self.store().ok()?;
        push.complete_exchange(&store, review_id, exchanged)
    }

    pub(super) fn push_handoff(
        &self,
        url_token: UrlToken,
        browser_secret: &str,
        receipt: &str,
    ) -> Result<HandoffResponse, Issue> {
        let push = self.push.as_ref().ok_or_else(review_unavailable)?;
        let store = self.store()?;
        push.complete_handoff(&store, url_token, browser_secret, receipt)
    }

    pub(super) fn push_approve(
        self: &Arc<Self>,
        url_token: UrlToken,
        tab_secret: &str,
        approval_token: &str,
        selected_indices: &[usize],
    ) -> Result<PushReviewStatus, Issue> {
        let push = self.push.as_ref().ok_or_else(review_unavailable)?;
        let runtime = tokio::runtime::Handle::try_current().ok();
        let store = self.store()?;
        match push.accept_approval(
            &store,
            url_token,
            tab_secret,
            approval_token,
            selected_indices,
            runtime.is_some(),
        )? {
            ApprovalOutcome::Spawn(dispatch) => {
                drop(store);
                let esi = self.clone();
                let review_id = dispatch.review_id;
                runtime
                    .expect("runtime checked above")
                    .spawn(async move { esi.run_push_batch(review_id).await });
                Ok(dispatch.status)
            }
            ApprovalOutcome::AlreadyAccepted(status) => Ok(status),
        }
    }
}

fn resolve_fit_inputs(
    workspace: Option<u64>,
    revision: Option<u64>,
    loaded_charges: Option<bool>,
    include_notes: Option<bool>,
    fits: Option<Vec<PushFitInput>>,
) -> Result<Vec<PushFitInput>, Issue> {
    match fits {
        Some(list) => {
            if workspace.is_some()
                || revision.is_some()
                || loaded_charges.is_some()
                || include_notes.is_some()
            {
                return Err(issue(
                    "invalid_input",
                    "fits",
                    "Supply either single fit fields (workspace, revision, loaded_charges) or an ordered fits list, not both.",
                    false,
                ));
            }
            if list.is_empty() {
                return Err(issue(
                    "invalid_input",
                    "fits",
                    "Supply at least one fitting in fits.",
                    false,
                ));
            }
            Ok(list)
        }
        None => {
            let (Some(workspace), Some(revision), Some(loaded_charges)) =
                (workspace, revision, loaded_charges)
            else {
                return Err(issue(
                    "invalid_input",
                    "fits",
                    "Supply workspace, revision and explicit loaded_charges, or an ordered fits list.",
                    false,
                ));
            };
            Ok(vec![PushFitInput {
                workspace,
                revision,
                loaded_charges,
                include_notes: include_notes.unwrap_or(false),
            }])
        }
    }
}
