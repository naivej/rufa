//! The lifetime and consent rules for an explicitly selected development slot.

use super::{vault::Vault, *};

pub(super) struct Remembered {
    vault: Vault,
    operation: AsyncMutex<()>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct ForgetResult {
    forgotten: bool,
}

impl Remembered {
    pub(super) fn open(registration: &Registration, slot: &str) -> Result<Self, Issue> {
        if slot.is_empty()
            || slot.len() > 32
            || !slot
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(issue(
                "esi_invalid_slot",
                "connection",
                "Select a development slot using 1–32 lowercase ASCII letters, digits or hyphens.",
                false,
            ));
        }
        let vault = Vault::open(&registration.client_id, &registration.redirect_uri, slot)?;
        Ok(Self::new(vault))
    }

    pub(super) fn new(vault: Vault) -> Self {
        Self {
            vault,
            operation: AsyncMutex::new(()),
        }
    }

    pub(super) fn require_empty(&self) -> Result<(), Issue> {
        if self.vault.exists()? {
            return Err(issue(
                "esi_remembered_grant_exists",
                "connection",
                "This slot already has a remembered grant. Resume it or ask the player before forgetting it and starting a new sign-in.",
                false,
            ));
        }
        Ok(())
    }

    pub(super) fn require_idle(&self, store: &mut Store) -> Result<(), Issue> {
        for attempt in store.attempts.values_mut() {
            attempt.expire(Instant::now());
        }
        if !store.connections.is_empty()
            || store
                .attempts
                .values()
                .any(|attempt| !matches!(attempt.stage, Stage::Terminal(_)))
        {
            return Err(issue(
                "esi_slot_in_use",
                "connection",
                "Release the connection or cancel the current sign-in before continuing.",
                true,
            ));
        }
        Ok(())
    }

    pub(super) fn try_lock(&self) -> Result<tokio::sync::MutexGuard<'_, ()>, Issue> {
        self.operation.try_lock().map_err(|_| {
            issue(
                "esi_busy",
                "connection",
                "Wait for the current ESI operation to finish and retry.",
                true,
            )
        })
    }

    pub(super) fn save(&self, grant: &Grant) -> Result<(), Issue> {
        let token = grant.refresh_token.as_deref().ok_or_else(reauthorize)?;
        self.vault.write(grant.identity.id, token.as_str()).map_err(|_| issue(
            "esi_vault_save_failed",
            "connection",
            "EVE authorized the character but Rufa could not save the refresh grant. The connection is closed. Check access to your Windows local app data before starting a new sign-in.",
            false,
        ))
    }

    pub(super) fn clear(&self) -> Result<bool, Issue> {
        self.vault.clear()
    }
}

impl Esi {
    pub(super) fn remembers_grant(&self) -> bool {
        self.remembered.is_some()
    }

    pub(super) async fn lock_remembered(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        match &self.remembered {
            Some(remembered) => Some(remembered.operation.lock().await),
            None => None,
        }
    }

    fn selected_slot(&self) -> Result<&Remembered, Issue> {
        self.remembered.as_ref().ok_or_else(|| {
            issue(
                "esi_remember_disabled",
                "connection",
                "Start a development process with a remembered ESI slot.",
                false,
            )
        })
    }

    pub(crate) async fn resume(&self) -> Result<AttemptStatus, Issue> {
        let remembered = self.selected_slot()?;
        let _operation = remembered.try_lock()?;
        {
            let mut store = self.store()?;
            remembered.require_idle(&mut store)?;
        }
        let saved = remembered.vault.load()?.ok_or_else(|| issue(
            "esi_remembered_grant_missing",
            "connection",
            "This development slot has no remembered grant. Ask the player to start a new sign-in.",
            false,
        ))?;
        let mut dispatched = false;
        let mut next = match self
            .provider
            .refresh(saved.refresh_token.as_str(), &mut || {
                // Remove the usable record before a request can consume its token. A process
                // interrupted here cannot retry a token whose rotation outcome is unknown.
                remembered.clear()?;
                dispatched = true;
                Ok(())
            })
            .await
        {
            Ok(grant) if grant.identity.id == saved.character_id && !grant.fitting_writes => grant,
            Err(error) if !dispatched => return Err(error),
            _ => return Err(reauthorize()),
        };
        if next.refresh_token.is_none() {
            next.refresh_token = Some(saved.refresh_token);
        }
        remembered.save(&next)?;
        Ok(self.store()?.connect(next))
    }

    pub(crate) async fn forget(&self) -> Result<ForgetResult, Issue> {
        let remembered = self.selected_slot()?;
        let _operation = remembered.operation.lock().await;
        let (forgotten, connections) = {
            let mut store = self.store()?;
            let forgotten = remembered.clear()?;
            for attempt in store.attempts.values_mut() {
                if !matches!(attempt.stage, Stage::Terminal(_)) {
                    attempt.stage = Stage::Terminal(AttemptStatus::Cancelled);
                }
            }
            let ids: Vec<_> = store.connections.keys().copied().collect();
            let connections: Vec<_> = ids
                .into_iter()
                .filter_map(|id| {
                    let connection = store.remove_connection(id, AttemptStatus::Released)?;
                    connection.closed.cancel();
                    Some(connection)
                })
                .collect();
            (forgotten, connections)
        };
        for connection in connections {
            let _idle = connection.reads.write().await;
            *connection.tokens.lock().await = None;
        }
        Ok(ForgetResult { forgotten })
    }
}
