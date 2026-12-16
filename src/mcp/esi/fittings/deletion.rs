//! Confirm one selected fitting or a bounded, ordered collection against a fresh ESI read.

use sha2::{Digest, Sha256};
use std::collections::HashSet;

use super::super::{ReadResource, ReadResult};
use super::*;

const MAX_DELETE_ALL: usize = 256;

pub(super) struct Deletion {
    selected: Option<u64>,
    ids: Vec<u64>,
    digest: [u8; 32],
    generation: u64,
}

pub(in crate::mcp::esi) fn delete_unknown() -> Issue {
    issue(
        "outcome_unknown",
        "provider",
        "Rufa could not confirm whether EVE deleted this fitting. Check it in EVE before preparing another deletion.",
        false,
    )
}

fn changed() -> Issue {
    issue(
        "esi_fittings_changed",
        "confirmation",
        "The reviewed selection changed or another fitting change was submitted. No deletion was sent. Review a new preview.",
        false,
    )
}

fn digest(rows: &[Fitting]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    serde_json::to_writer(&mut hasher, rows).expect("fitting fields are serializable");
    hasher.finalize().into()
}

impl Deletion {
    fn stopped(
        &self,
        character: &Character,
        index: usize,
        attempted: bool,
        issue: Issue,
    ) -> FittingOutcome {
        let unknown = issue.code == "outcome_unknown";
        FittingOutcome::DeleteStopped {
            character: character.clone(),
            deleted: self.ids[..index].to_vec(),
            refused: (attempted && !unknown).then(|| self.ids[index]),
            unconfirmed: (attempted && unknown).then(|| self.ids[index]),
            unattempted: self.ids[index + usize::from(attempted)..].to_vec(),
            issue,
        }
    }
}

impl Esi {
    async fn fitting_selection(
        &self,
        connection: &Connection,
        selected: Option<u64>,
        cancellation: &CancellationToken,
    ) -> Result<Vec<Fitting>, Issue> {
        let result = tokio::select! {
            biased;
            _ = connection.closed.cancelled() => return Err(unknown("connection")),
            _ = cancellation.cancelled() => return Err(cancelled()),
            result = self.read_connected(connection, ReadResource::Fittings) => result,
        };
        let ReadResult::Fittings(mut rows) = self.after_access(connection, result).await? else {
            return Err(issue(
                "provider_unavailable",
                "provider",
                "EVE did not return a fitting list. No deletion was sent.",
                true,
            ));
        };
        let mut ids = HashSet::new();
        for row in &rows {
            if row.fitting_id == 0
                || row.fitting_id > i64::MAX as u64
                || !ids.insert(row.fitting_id)
            {
                return Err(issue(
                    "esi_invalid_fittings",
                    "provider",
                    "EVE returned an invalid or duplicate fitting ID. No deletion was sent. Check the list in EVE.",
                    false,
                ));
            }
        }
        if let Some(id) = selected {
            rows.retain(|row| row.fitting_id == id);
        }
        Ok(rows)
    }

    pub(super) async fn preview_deletion(
        &self,
        connection: &Connection,
        selected: Option<u64>,
        cancellation: &CancellationToken,
    ) -> Result<FittingOutcome, Issue> {
        if selected.is_some_and(|id| id == 0 || id > i64::MAX as u64) {
            return Err(issue(
                "invalid_input",
                "fitting_id",
                "Select a positive fitting ID from this character’s saved fittings.",
                false,
            ));
        }
        let generation = connection
            .fitting_generation
            .try_lock()
            .map_err(|_| busy())?;
        let fittings = self
            .fitting_selection(connection, selected, cancellation)
            .await?;
        if fittings.is_empty() {
            return Err(if selected.is_some() {
                issue(
                    "esi_fitting_not_found",
                    "fitting_id",
                    "This character has no saved fitting with that ID. Check the character and fitting list.",
                    false,
                )
            } else {
                issue(
                    "esi_no_fittings",
                    "character_id",
                    "This character has no saved fittings to delete.",
                    false,
                )
            });
        }
        if fittings.len() > MAX_DELETE_ALL {
            return Err(issue(
                "resource_limit",
                "character_id",
                "Delete All supports up to 256 fittings. Review individual fittings instead.",
                false,
            ));
        }
        let change = Deletion {
            selected,
            generation: *generation,
            ids: fittings.iter().map(|row| row.fitting_id).collect(),
            digest: digest(&fittings),
        };
        let confirmation = connection.changes.insert(Change::Delete(change))?;
        Ok(FittingOutcome::DeletePreview {
            character: connection.character.clone(),
            all: selected.is_none(),
            fittings,
            confirmation: confirmation.to_string(),
            expires_in_seconds: LIFETIME.as_secs(),
        })
    }

    pub(super) async fn delete(
        &self,
        connection: &Connection,
        selected: Option<u64>,
        confirmation: &str,
        cancellation: &CancellationToken,
    ) -> Result<FittingOutcome, Issue> {
        let entry = connection.changes.find(confirmation)?;
        let Change::Delete(change) = &entry.change else {
            return Err(wrong_preview());
        };
        if selected != change.selected {
            return Err(wrong_preview());
        }
        let mut progress = entry.progress.try_lock().map_err(|_| busy())?;
        match &*progress {
            Progress::Done(result) => return result.clone(),
            Progress::Deleting(i) => {
                return Ok(change.stopped(&connection.character, *i, true, delete_unknown()));
            }
            Progress::Ready => {}
        }
        let mut generation = connection
            .fitting_generation
            .try_lock()
            .map_err(|_| busy())?;
        if *generation != change.generation
            || digest(
                &self
                    .fitting_selection(connection, selected, cancellation)
                    .await?,
            ) != change.digest
        {
            let result = Err(changed());
            *progress = Progress::Done(result.clone());
            return result;
        }
        let token = self.write_access(connection, &entry, cancellation).await?;
        *generation += 1;
        let character = &connection.character;
        for (index, &id) in change.ids.iter().enumerate() {
            if connection.closed.is_cancelled()
                || cancellation.is_cancelled()
                || entry.expires <= Instant::now()
            {
                let cause = issue(
                    "esi_deletion_interrupted",
                    "confirmation",
                    "The connection, request or confirmation ended. No further attempts were made. Check the remaining fittings before starting again.",
                    false,
                );
                let result = Ok(change.stopped(character, index, false, cause));
                *progress = Progress::Done(result.clone());
                return result;
            }
            *progress = Progress::Deleting(index);
            let result = tokio::select! {
                biased;
                _ = connection.closed.cancelled() => Err(delete_unknown()),
                _ = cancellation.cancelled() => Err(delete_unknown()),
                result = self.provider.delete_fitting(character.id, token.as_str(), id) => result,
            };
            if let Err(reason) = result {
                let result = Ok(change.stopped(character, index, true, reason));
                *progress = Progress::Done(result.clone());
                return result;
            }
        }
        let result = Ok(FittingOutcome::Deleted {
            character: character.clone(),
            deleted: change.ids.clone(),
        });
        *progress = Progress::Done(result.clone());
        result
    }
}
