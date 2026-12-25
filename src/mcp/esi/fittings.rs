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

use super::{
    Connection, Esi, handle, issue,
    provider::{Character, Fitting},
    unknown,
};
mod deletion;
use deletion::Deletion;
pub(super) use deletion::delete_unknown;

const LIFETIME: Duration = Duration::from_secs(300);
pub(super) const MAX_CONFIRMATIONS: usize = 8;
pub(super) const MAX_BODY_BYTES: usize = 64 * 1024;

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
    PreviewDelete {
        connection: String,
        character_id: u64,
        fitting_id: u64,
    },
    PreviewDeleteAll {
        connection: String,
        character_id: u64,
    },
    Delete {
        connection: String,
        character_id: u64,
        fitting_id: u64,
        confirmation: String,
    },
    DeleteAll {
        connection: String,
        character_id: u64,
        confirmation: String,
    },
    CancelPreview {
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
    DeletePreview {
        character: Character,
        all: bool,
        /// Complete fitting records in the order in which deletion would be attempted.
        fittings: Vec<Fitting>,
        confirmation: String,
        expires_in_seconds: u64,
    },
    Deleted {
        character: Character,
        deleted: Vec<u64>,
    },
    DeleteStopped {
        character: Character,
        /// IDs for which EVE confirmed deletion.
        deleted: Vec<u64>,
        /// The ID for which EVE explicitly refused the request, if any.
        refused: Option<u64>,
        /// The ID whose outcome must be checked in EVE, if any.
        unconfirmed: Option<u64>,
        /// No DELETE was attempted for these IDs.
        unattempted: Vec<u64>,
        issue: Issue,
    },
    Cancelled {
        character: Character,
    },
}

struct Post {
    workspace: u64,
    revision: u64,
    loaded_charges: bool,
    body: String,
}

enum Change {
    Post(Post),
    Delete(Deletion),
}

struct Confirmation {
    id: Uuid,
    expires: Instant,
    change: Change,
    progress: AsyncMutex<Progress>,
}

enum Progress {
    Ready,
    // If the future is dropped at a network await, the earlier IDs are settled.
    // The request at this index may have reached EVE and must never be sent twice.
    Deleting(usize),
    Done(Result<FittingOutcome, Issue>),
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
        "The request was cancelled before Rufa sent a change to EVE.",
        true,
    )
}

impl Confirmations {
    fn insert(&self, change: Change) -> Result<Uuid, Issue> {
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
            change,
            progress: AsyncMutex::new(Progress::Ready),
        }));
        Ok(id)
    }

    fn cancel(&self, raw: &str) -> Result<(), Issue> {
        let entry = self.find(raw)?;
        let mut progress = entry.progress.try_lock().map_err(|_| busy())?;
        if !matches!(*progress, Progress::Ready) {
            return Err(issue(
                "esi_preview_closed",
                "confirmation",
                "This preview is closed. Use the original confirmation to recover the result while it is valid.",
                false,
            ));
        }
        *progress = Progress::Done(Err(expired()));
        self.0
            .lock()
            .map_err(|_| busy())?
            .retain(|row| row.id != entry.id);
        Ok(())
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
            | FittingAction::PreviewDelete {
                connection,
                character_id,
                ..
            }
            | FittingAction::PreviewDeleteAll {
                connection,
                character_id,
            }
            | FittingAction::Delete {
                connection,
                character_id,
                ..
            }
            | FittingAction::DeleteAll {
                connection,
                character_id,
                ..
            }
            | FittingAction::CancelPreview {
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
        if !self.allow_fitting_writes || !connection.scope.allows_legacy_writes() {
            return Err(issue(
                "permission_denied",
                "connection",
                "This connection is read-only. The player must sign in with fitting changes enabled to change saved fittings.",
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
                let confirmation = connection.changes.insert(Change::Post(Post {
                    workspace,
                    revision,
                    loaded_charges,
                    body: body.clone(),
                }))?;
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
            FittingAction::PreviewDelete { fitting_id, .. } => {
                self.preview_deletion(&connection, Some(fitting_id), cancellation)
                    .await
            }
            FittingAction::PreviewDeleteAll { .. } => {
                self.preview_deletion(&connection, None, cancellation).await
            }
            FittingAction::Delete {
                fitting_id,
                confirmation,
                ..
            } => {
                self.delete(&connection, Some(fitting_id), &confirmation, cancellation)
                    .await
            }
            FittingAction::DeleteAll { confirmation, .. } => {
                self.delete(&connection, None, &confirmation, cancellation)
                    .await
            }
            FittingAction::CancelPreview { confirmation, .. } => {
                connection.changes.cancel(&confirmation)?;
                Ok(FittingOutcome::Cancelled {
                    character: connection.character.clone(),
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
        let Change::Post(post) = &entry.change else {
            return Err(wrong_preview());
        };
        let mut progress = entry.progress.try_lock().map_err(|_| busy())?;
        if let Progress::Done(result) = &*progress {
            return result.clone();
        }
        let mut generation = connection
            .fitting_generation
            .try_lock()
            .map_err(|_| busy())?;
        let token = self.write_access(connection, entry, cancellation).await?;
        *generation += 1;
        *progress = Progress::Done(Err(unconfirmed()));
        let result = tokio::select! {
            biased;
            _ = connection.closed.cancelled() => Err(unconfirmed()),
            _ = cancellation.cancelled() => Err(unconfirmed()),
            result = self.provider.post_fitting(connection.character.id, token.as_str(), &post.body) => result.map_err(|error| error.issue),
        }.map(|fitting_id| FittingOutcome::Created {
            character: connection.character.clone(), workspace: post.workspace,
            revision: post.revision, loaded_charges: post.loaded_charges, fitting_id,
        });
        *progress = Progress::Done(result.clone());
        result
    }

    async fn write_access(
        &self,
        connection: &Connection,
        entry: &Confirmation,
        cancellation: &CancellationToken,
    ) -> Result<zeroize::Zeroizing<String>, Issue> {
        let access = tokio::select! {
            biased;
            _ = connection.closed.cancelled() => return Err(unknown("connection")),
            _ = cancellation.cancelled() => return Err(cancelled()),
            result = self.access(connection, None) => result,
        };
        let token = self.after_access(connection, access).await?;
        if entry.expires <= Instant::now() {
            return Err(expired());
        }
        if cancellation.is_cancelled() {
            return Err(cancelled());
        }
        Ok(token)
    }
}

fn wrong_preview() -> Issue {
    issue(
        "esi_confirmation_mismatch",
        "confirmation",
        "This confirmation belongs to a different action or fitting ID. Use the exact selection from its preview.",
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_preview_set_preserves_valid_confirmations_and_reclaims_only_expired_ones() {
        let changes = Confirmations::default();
        let create = || {
            changes.insert(Change::Post(Post {
                workspace: 1,
                revision: 1,
                loaded_charges: true,
                body: "{}".into(),
            }))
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
