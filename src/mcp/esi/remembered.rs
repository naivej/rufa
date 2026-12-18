//! A single opt-in, read-only account. Checking availability never creates a session handle.

use super::{vault::Vault, *};

pub(super) struct Remembered {
    vault: Vault,
    operation: Arc<AsyncMutex<()>>,
    cancel_check: CancellationToken,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CheckStatus {
    Unchecked,
    Checking,
    Ready,
    SignInRequired,
    TemporarilyUnavailable,
}

pub(super) enum Startup {
    Unchecked,
    Checking,
    Ready(Grant),
    SignInRequired,
    TemporarilyUnavailable,
}

impl Startup {
    pub(super) fn status(&mut self) -> CheckStatus {
        match self {
            Self::Unchecked => CheckStatus::Unchecked,
            Self::Checking => CheckStatus::Checking,
            Self::Ready(grant) if grant.expires_at > Instant::now() + REFRESH_MARGIN => {
                CheckStatus::Ready
            }
            Self::Ready(_) => {
                *self = Self::Unchecked;
                CheckStatus::Unchecked
            }
            Self::SignInRequired => CheckStatus::SignInRequired,
            Self::TemporarilyUnavailable => CheckStatus::TemporarilyUnavailable,
        }
    }

    fn from_issue(error: &Issue) -> Self {
        match error.code {
            "esi_reauth_required" | "esi_remembered_grant_missing" | "esi_vault_save_failed" => {
                Self::SignInRequired
            }
            _ => Self::TemporarilyUnavailable,
        }
    }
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
                "Select a slot using 1–32 lowercase ASCII letters, digits or hyphens.",
                false,
            ));
        }
        let vault = Vault::open(&registration.client_id, &registration.redirect_uri, slot)?;
        Ok(Self::new(vault))
    }

    pub(super) fn new(vault: Vault) -> Self {
        Self {
            vault,
            operation: Arc::default(),
            cancel_check: CancellationToken::new(),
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
        self.operation.try_lock().map_err(|_| busy())
    }

    pub(super) fn save(&self, grant: &Grant) -> Result<(), Issue> {
        let token = grant.refresh_token.as_deref().ok_or_else(reauthorize)?;
        // Every store creates a new item. A late response cannot overwrite
        // another grant that appeared after consent or refresh dispatch.
        self.vault.write(grant.identity.id, token.as_str()).map_err(|_| issue(
            "esi_vault_save_failed",
            "connection",
            "EVE authorized the character but Rufa could not save the refresh grant. The connection is closed. Check access to your account’s protected storage before signing in again. Omit --esi-remember and --esi-check-on-start when restarting for session-only access.",
            false,
        ))
    }

    pub(super) fn clear(&self) -> Result<bool, Issue> {
        self.vault.clear()
    }

    // Readiness caches the provider result, not an authorization to bypass
    // the selected store. Check the rotated record again before issuing a handle.
    fn confirm_ready(&self, grant: Grant) -> Result<Grant, Issue> {
        let saved = self.vault.load()?.ok_or_else(reauthorize)?;
        if saved.character_id != grant.identity.id
            || grant.refresh_token.as_ref() != Some(&saved.refresh_token)
        {
            return Err(reauthorize());
        }
        Ok(grant)
    }

    // The slot lock covers cooperating processes. A user can still remove
    // or replace the item in the native store while discovery is running.
    pub(super) fn consume(&self, character_id: u64, refresh_token: &str) -> Result<(), Issue> {
        if !self.vault.remove_if_matches(character_id, refresh_token)? {
            return Err(reauthorize());
        }
        Ok(())
    }
}

fn busy() -> Issue {
    issue(
        "esi_busy",
        "connection",
        "Wait for the current ESI operation to finish and retry.",
        true,
    )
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
                "Start Rufa with a remembered ESI slot.",
                false,
            )
        })
    }

    /// Reserve the slot before serving MCP. Discovery and listing never wait on the provider.
    pub(crate) fn start_check(self: &Arc<Self>) -> Result<tokio::task::JoinHandle<()>, Issue> {
        let remembered = self.selected_slot()?;
        let operation = remembered
            .operation
            .clone()
            .try_lock_owned()
            .map_err(|_| busy())?;
        {
            let mut store = self.store()?;
            remembered.require_idle(&mut store)?;
            if store.startup.is_some() {
                return Err(busy());
            }
            store.startup = Some(Startup::Checking);
        }
        let esi = self.clone();
        let check = async move {
            let remembered = esi.remembered.as_ref().expect("selected slot");
            let state = tokio::select! {
                biased;
                _ = remembered.cancel_check.cancelled() => Startup::SignInRequired,
                result = esi.refresh_saved(remembered) => match result {
                    Ok(grant) => Startup::Ready(grant),
                    Err(error) => Startup::from_issue(&error),
                },
            };
            if let Ok(mut store) = esi.store() {
                store.startup = Some(state);
                // A caller that has observed readiness must be able to resume.
                drop(operation);
            }
        };
        // The native store can block while an OS service responds. Keep the
        // executor free for discovery and EOF, even with one Tokio thread.
        let runtime = tokio::runtime::Handle::current();
        Ok(tokio::task::spawn_blocking(move || runtime.block_on(check)))
    }

    pub(crate) async fn resume(&self) -> Result<AttemptStatus, Issue> {
        let remembered = self.selected_slot()?;
        let _operation = remembered.try_lock()?;
        let ready = {
            let mut store = self.store()?;
            remembered.require_idle(&mut store)?;
            if let Some(Startup::Ready(grant)) =
                store.startup.take_if(|s| matches!(s, Startup::Ready(_)))
            {
                store.startup = Some(Startup::Unchecked);
                Some(grant)
            } else {
                None
            }
        };
        let result = match ready {
            Some(grant) if grant.expires_at > Instant::now() + REFRESH_MARGIN => {
                remembered.confirm_ready(grant)
            }
            _ => self.refresh_saved(remembered).await,
        };
        match result {
            Ok(grant) => Ok(self.store()?.connect(grant)),
            Err(error) => {
                if let Some(status) = &mut self.store()?.startup {
                    *status = Startup::from_issue(&error);
                }
                Err(error)
            }
        }
    }

    async fn refresh_saved(&self, remembered: &Remembered) -> Result<Grant, Issue> {
        let saved = remembered.vault.load()?.ok_or_else(|| {
            issue(
                "esi_remembered_grant_missing",
                "connection",
                "This slot has no remembered grant. Ask the player to start a new sign-in.",
                false,
            )
        })?;
        let mut dispatched = false;
        let mut next = match self
            .provider
            .refresh(saved.refresh_token.as_str(), &mut || {
                // Remove the usable record before a request can consume its token. A process
                // interrupted here cannot retry a token whose rotation outcome is unknown.
                remembered.consume(saved.character_id, saved.refresh_token.as_str())?;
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
        Ok(next)
    }

    pub(crate) async fn forget(&self) -> Result<ForgetResult, Issue> {
        let remembered = self.selected_slot()?;
        let checking = matches!(self.store()?.startup, Some(Startup::Checking));
        remembered.cancel_check.cancel();
        let _operation = remembered.operation.lock().await;
        // A pending check may already have removed the record for rotation.
        // Do not hold the connection listing lock while calling an OS service.
        let forgotten = remembered.clear()? || checking;
        let connections = {
            let mut store = self.store()?;
            if let Some(status) = &mut store.startup {
                *status = Startup::SignInRequired;
            }
            for attempt in store.attempts.values_mut() {
                if !matches!(attempt.stage, Stage::Terminal(_)) {
                    attempt.stage = Stage::Terminal(AttemptStatus::Cancelled);
                }
            }
            let ids: Vec<_> = store.connections.keys().copied().collect();
            ids.into_iter()
                .filter_map(|id| {
                    let connection = store.remove_connection(id, AttemptStatus::Released)?;
                    connection.closed.cancel();
                    Some(connection)
                })
                .collect::<Vec<_>>()
        };
        for connection in connections {
            let _idle = connection.reads.write().await;
            *connection.tokens.lock().await = None;
        }
        Ok(ForgetResult { forgotten })
    }
}
