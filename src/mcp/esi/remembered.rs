//! A single opt-in, read-only account. Checking availability never creates a session handle.

use super::{vault::Vault, *};

enum VaultState {
    Lazy {
        client_id: String,
        redirect_uri: String,
        slot: String,
        binding: vault::Slot,
        open: Mutex<Option<Vault>>,
    },
    #[cfg(test)]
    Fixed(Vault),
}

pub(super) struct Remembered {
    vault: VaultState,
    operation: Arc<AsyncMutex<()>>,
    cancel_check: CancellationToken,
}

// Cover early returns and cancellation, including a refresh whose response was lost.
// Check the store while we still own the operation lock.
pub(super) struct SlotOperation<'a> {
    esi: &'a Esi,
    _lock: tokio::sync::MutexGuard<'a, ()>,
}

impl Drop for SlotOperation<'_> {
    fn drop(&mut self) {
        if self.esi.remembered_state_is_idle()
            && let Some(remembered) = &self.esi.remembered
        {
            remembered.close_vault();
        }
    }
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
        Ok(Self {
            vault: VaultState::Lazy {
                client_id: registration.client_id.clone(),
                redirect_uri: registration.redirect_uri.clone(),
                slot: slot.to_owned(),
                binding: vault::Slot::default(),
                open: Mutex::new(None),
            },
            operation: Arc::default(),
            cancel_check: CancellationToken::new(),
        })
    }

    #[cfg(test)]
    pub(super) fn in_directory(registration: &Registration, slot: &str, path: &Path) -> Self {
        let mut remembered = Self::open(registration, slot).unwrap();
        if let VaultState::Lazy { binding, .. } = &mut remembered.vault {
            binding.directory = Some(path.to_owned());
        }
        remembered
    }

    #[cfg(test)]
    pub(super) fn new(vault: Vault) -> Self {
        Self {
            vault: VaultState::Fixed(vault),
            operation: Arc::default(),
            cancel_check: CancellationToken::new(),
        }
    }

    fn with_vault<R>(&self, f: impl FnOnce(&Vault) -> Result<R, Issue>) -> Result<R, Issue> {
        match &self.vault {
            VaultState::Lazy {
                client_id,
                redirect_uri,
                slot,
                binding,
                open,
            } => {
                let mut guard = open.lock().map_err(|_| {
                    issue(
                        "esi_vault_unavailable",
                        "connection",
                        "Rufa’s remembered account store is unavailable.",
                        false,
                    )
                })?;
                if guard.is_none() {
                    *guard = Some(binding.open(client_id, redirect_uri, slot).map_err(|_| {
                        Issue::new(
                            "esi_vault_unavailable",
                            "connection",
                            format!(
                                "Another Rufa session is currently using remembered slot \"{slot}\", or protected storage is unavailable. Release the EVE connection in the other window, pass --esi-remember with a different slot, or restart with --esi-session-only."
                            ),
                            true,
                        )
                    })?);
                }
                f(guard.as_ref().expect("opened vault"))
            }
            #[cfg(test)]
            VaultState::Fixed(vault) => f(vault),
        }
    }

    pub(super) fn close_vault(&self) {
        if let VaultState::Lazy { open, .. } = &self.vault
            && let Ok(mut guard) = open.lock()
        {
            *guard = None;
        }
    }

    pub(super) fn require_empty(&self) -> Result<(), Issue> {
        if self.with_vault(Vault::exists)? {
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

    pub(super) fn save(&self, grant: &Grant) -> Result<(), Issue> {
        let token = grant.refresh_token.as_deref().ok_or_else(reauthorize)?;
        // Every store creates a new item. A late response cannot overwrite
        // another grant that appeared after consent or refresh dispatch.
        self.with_vault(|v| v.write(grant.identity.id, token.as_str())).map_err(|_| issue(
            "esi_vault_save_failed",
            "connection",
            "EVE authorized the character but Rufa could not save the refresh grant. The connection is closed. Check access to your account’s protected storage before signing in again. For session-only access, restart with --esi-session-only and remove --esi-remember and --esi-check-on-start.",
            false,
        ))
    }

    pub(super) fn clear(&self) -> Result<bool, Issue> {
        self.with_vault(Vault::clear)
    }

    // Readiness caches the provider result, not an authorization to bypass
    // the selected store. Check the rotated record again before issuing a handle.
    fn confirm_ready(&self, grant: Grant) -> Result<Grant, Issue> {
        let saved = self.with_vault(Vault::load)?.ok_or_else(reauthorize)?;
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
        if !self.with_vault(|v| v.remove_if_matches(character_id, refresh_token))? {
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

    pub(super) async fn lock_remembered(&self) -> Option<SlotOperation<'_>> {
        let remembered = self.remembered.as_ref()?;
        Some(SlotOperation {
            esi: self,
            _lock: remembered.operation.lock().await,
        })
    }

    pub(super) fn try_lock_remembered(&self) -> Result<Option<SlotOperation<'_>>, Issue> {
        let Some(remembered) = &self.remembered else {
            return Ok(None);
        };
        Ok(Some(SlotOperation {
            esi: self,
            _lock: remembered.operation.try_lock().map_err(|_| busy())?,
        }))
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
            let mut state = tokio::select! {
                biased;
                _ = remembered.cancel_check.cancelled() => Startup::SignInRequired,
                result = esi.refresh_saved(remembered) => match result {
                    Ok(grant) => Startup::Ready(grant),
                    Err(error) => Startup::from_issue(&error),
                },
            };
            state.status();
            if let Startup::Ready(grant) = &state {
                let deadline = grant.expires_at - REFRESH_MARGIN;
                let weak = Arc::downgrade(&esi);
                tokio::spawn(async move {
                    tokio::time::sleep_until(deadline.into()).await;
                    if let Some(esi) = weak.upgrade() {
                        esi.release_remembered_if_idle().await;
                    }
                });
            } else {
                remembered.close_vault();
            }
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
        let _operation = self.try_lock_remembered()?;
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
        let saved = remembered.with_vault(Vault::load)?.ok_or_else(|| {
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
            Ok(grant)
                if grant.identity.id == saved.character_id && grant.scope == ScopeSet::Read =>
            {
                grant
            }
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
        let _operation = self.lock_remembered().await;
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
                    self.remove_connection_locked(&mut store, id, AttemptStatus::Released)
                })
                .collect::<Vec<_>>()
        };
        for connection in connections {
            let _idle = connection.reads.write().await;
            *connection.tokens.lock().await = None;
        }
        self.release_listener_if_idle_now();
        Ok(ForgetResult { forgotten })
    }

    pub(super) fn release_remembered_if_idle_try(&self) {
        drop(self.try_lock_remembered());
    }

    pub(super) async fn release_remembered_if_idle(&self) {
        drop(self.lock_remembered().await);
    }

    fn remembered_state_is_idle(&self) -> bool {
        let Ok(mut store) = self.store() else {
            return false;
        };
        let now = Instant::now();
        for attempt in store.attempts.values_mut() {
            attempt.expire(now);
        }
        if let Some(startup) = &mut store.startup {
            startup.status();
        }
        store.connections.is_empty()
            && !store
                .attempts
                .values()
                .any(|attempt| !matches!(attempt.stage, Stage::Terminal(_)))
            && !matches!(store.startup, Some(Startup::Checking | Startup::Ready(_)))
    }
}
