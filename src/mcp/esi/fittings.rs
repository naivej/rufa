//! A player-authorized EVE fitting change binds one preview to one session connection.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use rufa::preview::{Issue, Preview};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{Connection, Esi, handle, issue, provider::Character, unknown};

const LIFETIME: Duration = Duration::from_secs(300);
const MAX_CONFIRMATIONS: usize = 8;
const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum FittingAction {
    PreviewPost {
        connection: String,
        character_id: u64,
        workspace: u64,
        revision: u64,
        /// Include fitted magazines as separate Cargo rows.
        loaded_charges: bool,
    },
    Post {
        connection: String,
        character_id: u64,
        confirmation: String,
    },
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum FittingOutcome {
    Preview {
        character: Character,
        workspace: u64,
        revision: u64,
        loaded_charges: bool,
        /// Exact JSON to send to EVE, including the exported name and description.
        body: String,
        confirmation: String,
        expires_in_seconds: u64,
    },
    Created {
        character: Character,
        workspace: u64,
        revision: u64,
        loaded_charges: bool,
        fitting_id: u64,
    },
}

struct Post {
    workspace: u64,
    revision: u64,
    loaded_charges: bool,
    body: String,
}

struct Confirmation {
    id: Uuid,
    expires: Instant,
    post: Post,
    // Set before handing the request to the provider. Dropping a future cannot re-arm a POST.
    outcome: AsyncMutex<Option<Result<FittingOutcome, Issue>>>,
}

#[derive(Default)]
pub(super) struct Confirmations(Mutex<VecDeque<Arc<Confirmation>>>);

fn busy() -> Issue {
    issue(
        "esi_busy",
        "connection",
        "An EVE request is in progress. Retry the same request when it finishes.",
        true,
    )
}

pub(super) fn unconfirmed() -> Issue {
    issue(
        "outcome_unknown",
        "provider",
        "Rufa could not confirm whether EVE created the fitting. Do not send another. Check the character’s saved fittings in EVE before preparing a new preview.",
        false,
    )
}

fn expired() -> Issue {
    issue(
        "esi_confirmation_unavailable",
        "confirmation",
        "Use a confirmation from this connection within five minutes. If you already requested a change, check the character’s saved fittings before preparing a new preview.",
        false,
    )
}

fn cancelled() -> Issue {
    issue(
        "cancelled",
        "confirmation",
        "The request was cancelled before posting. No fitting was sent.",
        true,
    )
}

impl Confirmations {
    fn insert(&self, post: Post) -> Result<Uuid, Issue> {
        let mut entries = self.0.lock().map_err(|_| busy())?;
        let now = Instant::now();
        entries.retain(|entry| entry.expires > now);
        if entries.len() >= MAX_CONFIRMATIONS {
            return Err(issue(
                "esi_capacity",
                "connection",
                "This connection retains up to eight fitting previews and results. Wait for one to expire before preparing another.",
                true,
            ));
        }
        let id = Uuid::new_v4();
        entries.push_back(Arc::new(Confirmation {
            id,
            expires: now + LIFETIME,
            post,
            outcome: AsyncMutex::new(None),
        }));
        Ok(id)
    }

    fn find(&self, raw: &str) -> Result<Arc<Confirmation>, Issue> {
        let id = handle(raw, "confirmation").map_err(|_| expired())?;
        let entries = self.0.lock().map_err(|_| busy())?;
        entries
            .iter()
            .find(|entry| entry.id == id && entry.expires > Instant::now())
            .cloned()
            .ok_or_else(expired)
    }
}

impl Esi {
    pub(crate) async fn manage_fittings(
        &self,
        preview: &Preview,
        request: FittingAction,
        cancellation: &CancellationToken,
    ) -> Result<FittingOutcome, Issue> {
        let (raw, id) = match &request {
            FittingAction::PreviewPost {
                connection,
                character_id,
                ..
            }
            | FittingAction::Post {
                connection,
                character_id,
                ..
            } => (connection, *character_id),
        };
        let connection = self.connection(raw)?;
        if id != connection.character.id {
            return Err(issue(
                "esi_character_mismatch",
                "character_id",
                "The selected character does not match this connection. Check get_esi_connection before making changes.",
                false,
            ));
        }
        if !self.allow_fitting_writes || !connection.fitting_writes {
            return Err(issue(
                "permission_denied",
                "connection",
                "This connection is read-only. The player must sign in with fitting changes enabled to post a fitting.",
                false,
            ));
        }
        let _permit = self.readers.try_acquire().map_err(|_| busy())?;
        let _active = connection.reads.read().await;
        if connection.closed.is_cancelled() {
            return Err(unknown("connection"));
        }
        if cancellation.is_cancelled() {
            return Err(cancelled());
        }
        match request {
            FittingAction::PreviewPost {
                workspace,
                revision,
                loaded_charges,
                ..
            } => {
                let body = preview
                    .prepare_esi_post(workspace, revision, loaded_charges, cancellation)
                    .await?;
                if body.len() > MAX_BODY_BYTES {
                    return Err(issue(
                        "resource_limit",
                        "revision",
                        "The EVE fitting exceeds the 64 KiB preview limit. No fitting was sent.",
                        false,
                    ));
                }
                let confirmation = connection.changes.insert(Post {
                    workspace,
                    revision,
                    loaded_charges,
                    body: body.clone(),
                })?;
                Ok(FittingOutcome::Preview {
                    character: connection.character.clone(),
                    workspace,
                    revision,
                    loaded_charges,
                    body,
                    confirmation: confirmation.to_string(),
                    expires_in_seconds: LIFETIME.as_secs(),
                })
            }
            FittingAction::Post { confirmation, .. } => {
                let entry = connection.changes.find(&confirmation)?;
                self.post(&connection, &entry, cancellation).await
            }
        }
    }

    async fn post(
        &self,
        connection: &Connection,
        entry: &Confirmation,
        cancellation: &CancellationToken,
    ) -> Result<FittingOutcome, Issue> {
        let mut outcome = entry.outcome.try_lock().map_err(|_| busy())?;
        if let Some(result) = outcome.as_ref() {
            return result.clone();
        }
        let access = tokio::select! {
            biased;
            _ = connection.closed.cancelled() => return Err(unknown("connection")),
            _ = cancellation.cancelled() => return Err(cancelled()),
            result = self.access(connection, None) => result,
        };
        let token = match access {
            Err(error) if error.code == "esi_reauth_required" => {
                self.retire_connection(connection.id);
                *connection.tokens.lock().await = None;
                return Err(error);
            }
            other => other?,
        };
        if entry.expires <= Instant::now() {
            return Err(expired());
        }
        if connection.closed.is_cancelled() {
            return Err(unknown("connection"));
        }
        if cancellation.is_cancelled() {
            return Err(cancelled());
        }
        let post = &entry.post;
        *outcome = Some(Err(unconfirmed()));
        let result = tokio::select! {
            biased;
            _ = connection.closed.cancelled() => Err(unconfirmed()),
            _ = cancellation.cancelled() => Err(unconfirmed()),
            result = self.provider.post_fitting(connection.character.id, token.as_str(), &post.body) => result,
        }.map(|fitting_id| FittingOutcome::Created {
            character: connection.character.clone(), workspace: post.workspace,
            revision: post.revision, loaded_charges: post.loaded_charges, fitting_id,
        });
        *outcome = Some(result.clone());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_preview_set_preserves_valid_confirmations_and_reclaims_only_expired_ones() {
        let changes = Confirmations::default();
        let create = || {
            changes.insert(Post {
                workspace: 1,
                revision: 1,
                loaded_charges: true,
                body: "{}".into(),
            })
        };
        let first = create().unwrap().to_string();
        for _ in 1..MAX_CONFIRMATIONS {
            create().unwrap();
        }
        assert_eq!(create().unwrap_err().code, "esi_capacity");
        assert!(changes.find(&first).is_ok());
        {
            let mut entries = changes.0.lock().unwrap();
            Arc::get_mut(entries.front_mut().unwrap()).unwrap().expires = Instant::now();
        }
        assert!(
            matches!(changes.find(&first), Err(error) if error.code == "esi_confirmation_unavailable")
        );
        assert!(create().is_ok());
        assert!(changes.find(&first).is_err());
    }
}
