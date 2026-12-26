//! Local Rufa-owned ESI consent and character access.

mod browser;
mod fittings;
mod http;
mod provider;
mod push;
mod push_browser;
mod skill_refresh;
pub(super) use fittings::{FittingAction, FittingOutcome};
pub(super) use push::{PushConfig, PushFittingAction, PushFittingOutcome};
pub(super) use skill_refresh::RefreshRequest;
mod remembered;
mod vault;
pub(super) use remembered::ForgetResult;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    io::Read,
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rufa::preview::Issue;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, Notify, RwLock, Semaphore};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zeroize::Zeroizing;

use provider::{Character, EsiProvider, EveProvider, Grant, ScopeSet};
pub(super) use provider::{ReadResource, ReadResult};

const ATTEMPT_LIFETIME: Duration = Duration::from_secs(300);
const REFRESH_MARGIN: Duration = Duration::from_secs(30);
const LISTENER_IDLE_GRACE: Duration = Duration::from_secs(2);
const MAX_ATTEMPTS: usize = 8;
const MAX_CONNECTIONS: usize = 8;
const CALLBACK_PATH: &str = "/esi/callback";
pub(super) const DEFAULT_CLIENT_ID: &str = "c710c584221643b7b9c2e42988429702";
pub(super) const DEFAULT_REDIRECT_URI: &str = "http://127.0.0.1:34567/esi/callback";
pub(super) const DEFAULT_REMEMBER_SLOT: &str = "default";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Registration {
    client_id: String,
    redirect_uri: String,
    #[serde(default)]
    allow_fitting_writes: bool,
}

impl Registration {
    pub(super) fn builtin() -> Self {
        Self {
            client_id: DEFAULT_CLIENT_ID.to_owned(),
            redirect_uri: DEFAULT_REDIRECT_URI.to_owned(),
            allow_fitting_writes: false,
        }
    }

    pub(super) fn load(path: &Path, no_esi_push: bool) -> Result<Self, Issue> {
        let invalid = || {
            issue(
                "esi_registration",
                "registration",
                "Use a Rufa registration with a client ID and an explicit loopback callback.",
                false,
            )
        };
        let mut content = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(4097).read_to_end(&mut content))
            .map_err(|_| invalid())?;
        if content.len() > 4096 {
            return Err(invalid());
        }
        let mut registration: Self = serde_json::from_slice(&content).map_err(|_| invalid())?;
        if no_esi_push {
            registration.allow_fitting_writes = false;
        }
        if registration.client_id.is_empty()
            || registration.client_id.len() > 128
            || !registration
                .client_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            || registration.port().is_none()
        {
            return Err(invalid());
        }
        Ok(registration)
    }

    fn port(&self) -> Option<u16> {
        let port: u16 = self
            .redirect_uri
            .strip_prefix("http://127.0.0.1:")?
            .strip_suffix(CALLBACK_PATH)?
            .parse()
            .ok()?;
        (port > 0 && self.redirect_uri == format!("http://127.0.0.1:{port}{CALLBACK_PATH}"))
            .then_some(port)
    }
}

#[derive(Serialize, JsonSchema)]
pub(super) struct BeginResult {
    attempt: String,
    sign_in_url: String,
    expires_in_seconds: u64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    remember_grant: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct AttemptRequest {
    pub(super) attempt: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "supply an attempt handle or set operation to list, separately"
)]
pub(super) enum ConnectionQuery {
    Attempt(AttemptRequest),
    Session { operation: SessionOperation },
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum SessionOperation {
    List,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum ConnectionResult {
    Attempt(AttemptStatus),
    Session {
        connections: Vec<SessionConnection>,
        #[serde(skip_serializing_if = "Option::is_none")]
        startup_check: Option<remembered::CheckStatus>,
        #[serde(skip_serializing_if = "Option::is_none")]
        push_on_demand: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        active_reviews: Option<Vec<push::ActiveReviewSummary>>,
    },
}

#[derive(Serialize, JsonSchema)]
pub(super) struct SessionConnection {
    connection: String,
    character: Character,
    server: &'static str,
    granted_scopes: &'static [&'static str],
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ReadRequest {
    pub(super) connection: String,
    pub(super) resource: ReadResource,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ConnectionRequest {
    pub(super) connection: String,
}

#[derive(Serialize, JsonSchema)]
pub(super) struct ReleaseResult {
    released: bool,
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum AttemptStatus {
    Pending,
    Authorizing,
    Connected {
        connection: String,
        character: Character,
        granted_scopes: &'static [&'static str],
    },
    Denied,
    Cancelled,
    Expired,
    Released,
    ReauthorizationRequired,
    Failed {
        issue: Issue,
    },
}

struct Attempt {
    start: Uuid,
    deadline: Instant,
    stage: Stage,
}

enum Stage {
    Pending,
    Authorizing {
        state: String,
        verifier: Zeroizing<String>,
        scope: ScopeSet,
    },
    Exchanging,
    Terminal(AttemptStatus),
}

enum ConsentCallback<'a> {
    Code(&'a str),
    Denied,
    InvalidScope,
    ProviderError { retryable: bool },
}

impl Attempt {
    fn expire(&mut self, now: Instant) {
        if self.deadline <= now && !matches!(self.stage, Stage::Terminal(_)) {
            self.stage = Stage::Terminal(AttemptStatus::Expired);
        }
    }
}

struct Connection {
    id: Uuid,
    character: Character,
    tokens: AsyncMutex<Option<Grant>>,
    scope: ScopeSet,
    changes: fittings::Confirmations,
    refresh: Mutex<Option<skill_refresh::Pending>>,
    // Handles for the same character must serialize writes and invalidate old delete previews.
    fitting_generation: Arc<AsyncMutex<u64>>,
    reads: RwLock<()>,
    closed: CancellationToken,
}

#[derive(Default)]
struct Store {
    attempts: HashMap<Uuid, Attempt>,
    connections: HashMap<Uuid, Arc<Connection>>,
    startup: Option<remembered::Startup>,
}

impl Store {
    fn connect(&mut self, grant: Grant) -> AttemptStatus {
        if let Some(check) = &mut self.startup {
            *check = remembered::Startup::Unchecked;
        }
        let connection = Uuid::new_v4();
        let character = grant.identity.clone();
        let scope = grant.scope;
        let fitting_generation = self
            .connections
            .values()
            .find(|entry| entry.character.id == character.id)
            .map(|entry| entry.fitting_generation.clone())
            .unwrap_or_default();
        self.connections.insert(
            connection,
            Arc::new(Connection {
                id: connection,
                character: character.clone(),
                tokens: AsyncMutex::new(Some(grant)),
                scope,
                changes: Default::default(),
                refresh: Mutex::default(),
                fitting_generation,
                reads: RwLock::new(()),
                closed: CancellationToken::new(),
            }),
        );
        AttemptStatus::Connected {
            connection: connection.to_string(),
            character,
            granted_scopes: scope.names(),
        }
    }

    fn remove_connection(&mut self, id: Uuid, status: AttemptStatus) -> Option<Arc<Connection>> {
        let linked = self.connections.remove(&id)?;
        let id = id.to_string();
        for attempt in self.attempts.values_mut() {
            if matches!(&attempt.stage, Stage::Terminal(AttemptStatus::Connected { connection, .. }) if *connection == id)
            {
                attempt.stage = Stage::Terminal(status);
                break;
            }
        }
        Some(linked)
    }
}

struct ActiveListener {
    shutdown: CancellationToken,
    task: tokio::task::JoinHandle<()>,
    idle_since: Option<Instant>,
}

impl Drop for ActiveListener {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

struct LazyListener {
    esi: Weak<Esi>,
    active: Mutex<Option<ActiveListener>>,
    activated: Arc<Notify>,
}

pub(super) struct Esi {
    client_id: String,
    redirect_uri: String,
    address: SocketAddrV4,
    store: Mutex<Store>,
    provider: Arc<dyn EsiProvider>,
    readers: Semaphore,
    pub(super) allow_fitting_writes: bool,
    listener_closed: CancellationToken,
    lazy_listener: Option<LazyListener>,
    reaper_shutdown: CancellationToken,
    _reaper_guard: tokio_util::sync::DropGuard,
    remembered: Option<remembered::Remembered>,
    push: Option<Arc<push::PushManager>>,
    #[cfg(test)]
    attempt_lifetime: Duration,
    #[cfg(test)]
    skill_refresh_lifetime: Duration,
}

struct RefreshGuard<'a> {
    esi: &'a Esi,
    connection: Uuid,
    tokens: &'a mut Option<Grant>,
    discard: bool,
}

struct ExchangeGuard<'a> {
    esi: &'a Esi,
    attempt: Uuid,
}

impl Drop for ExchangeGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut store) = self.esi.store()
            && let Some(attempt) = store.attempts.get_mut(&self.attempt)
        {
            attempt.expire(Instant::now());
            if matches!(attempt.stage, Stage::Exchanging) {
                attempt.stage = Stage::Terminal(AttemptStatus::Failed {
                    issue: issue(
                        "esi_exchange_interrupted",
                        "attempt",
                        "The sign-in exchange was interrupted. Start a new sign-in.",
                        true,
                    ),
                });
            }
        }
    }
}

impl Drop for RefreshGuard<'_> {
    fn drop(&mut self) {
        if self.discard {
            *self.tokens = None;
            self.esi.retire_connection(self.connection);
        }
    }
}

impl Esi {
    pub(super) fn launch(
        registration: Registration,
        remember: Option<&str>,
        push_config: Option<PushConfig>,
    ) -> Result<Arc<Self>, Issue> {
        let port = registration.port().ok_or_else(|| {
            issue(
                "esi_registration",
                "registration",
                "The callback must use the exact registered loopback URI.",
                false,
            )
        })?;
        if registration.allow_fitting_writes && remember.is_some() {
            return Err(issue(
                "esi_registration",
                "registration",
                "Remembered EVE grants are read-only. Omit --esi-remember for a session that can change fittings.",
                false,
            ));
        }
        if registration.allow_fitting_writes && push_config.is_some() {
            return Err(issue(
                "esi_registration",
                "registration",
                "Cannot combine --esi-push-on-demand with allow_fitting_writes. Use one mode or the other.",
                false,
            ));
        }
        let provider = Arc::new(EveProvider::new(
            registration.client_id.clone(),
            registration.redirect_uri.clone(),
        )?);
        let remembered = remember
            .map(|slot| remembered::Remembered::open(&registration, slot))
            .transpose()?;
        let activated = Arc::new(Notify::new());
        let esi = Arc::new_cyclic(|weak| {
            let mut esi = Self::new(
                registration.client_id,
                registration.redirect_uri,
                port,
                provider,
            );
            esi.allow_fitting_writes = registration.allow_fitting_writes;
            esi.remembered = remembered;
            esi.push = push_config.map(|cfg| Arc::new(push::PushManager::new(cfg)));
            esi.lazy_listener = Some(LazyListener {
                esi: weak.clone(),
                active: Mutex::new(None),
                activated: activated.clone(),
            });
            esi
        });
        if let Some(push) = esi.push.clone() {
            let shutdown = esi.reaper_shutdown.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = shutdown.cancelled() => {},
                    _ = push.expire_idle() => {},
                }
            });
        }
        let weak = Arc::downgrade(&esi);
        let shutdown = esi.reaper_shutdown.clone();
        tokio::spawn(async move {
            Self::manage_idle_listener(weak, activated, shutdown).await;
        });
        Ok(esi)
    }

    async fn manage_idle_listener(
        esi: Weak<Self>,
        activated: Arc<Notify>,
        shutdown: CancellationToken,
    ) {
        loop {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => return,
                _ = activated.notified() => {},
            }
            loop {
                tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {},
                }
                let Some(esi) = esi.upgrade() else { return };
                if !esi.check_listener_idle() {
                    break;
                }
            }
        }
    }

    // Hold the listener lock until a pending attempt or a preparation is visible.
    // Idle shutdown uses the same lock order: listener -> store -> push state.
    fn reserve_listener(
        &self,
    ) -> Result<Option<std::sync::MutexGuard<'_, Option<ActiveListener>>>, Issue> {
        if self.listener_closed.is_cancelled() {
            return Err(listener_unavailable());
        }
        let Some(control) = &self.lazy_listener else {
            return Ok(None);
        };
        let mut active = control.active.lock().map_err(|_| listener_unavailable())?;
        if let Some(running) = active.as_mut()
            && !running.task.is_finished()
        {
            running.idle_since = None;
            return Ok(Some(active));
        }
        let Some(esi) = control.esi.upgrade() else {
            return Err(listener_unavailable());
        };
        let listener = listen_loopback(self.address.port()).map_err(|_| {
            issue(
                "esi_callback_unavailable",
                "registration",
                "Rufa could not bind the registered callback port. Finish or cancel the active EVE sign-in or fitting review in another Rufa window and retry, or pass --esi-registration with a different callback port.",
                true,
            )
        })?;
        let router = browser::router(esi.clone());
        let shutdown = CancellationToken::new();
        let serve_shutdown = shutdown.clone();
        let closed = esi.listener_closed.clone();
        let task = tokio::spawn(async move {
            let clean = http::serve_until(listener, router, serve_shutdown).await;
            if !clean {
                closed.cancel();
            }
        });
        *active = Some(ActiveListener {
            shutdown,
            task,
            idle_since: None,
        });
        control.activated.notify_one();
        Ok(Some(active))
    }

    fn listener_needed(&self) -> bool {
        if let Ok(mut store) = self.store() {
            let now = Instant::now();
            for attempt in store.attempts.values_mut() {
                attempt.expire(now);
            }
            if store
                .attempts
                .values()
                .any(|attempt| !matches!(attempt.stage, Stage::Terminal(_)))
            {
                return true;
            }
        }
        self.push
            .as_ref()
            .is_some_and(|push| push.has_any_reviews())
    }

    pub(super) fn release_listener_if_idle_now(&self) {
        let Some(control) = &self.lazy_listener else {
            return;
        };
        if let Ok(mut active) = control.active.lock()
            && !self.listener_needed()
            && let Some(running) = active.take()
        {
            running.shutdown.cancel();
            running.task.abort();
        }
    }

    fn check_listener_idle(&self) -> bool {
        self.release_remembered_if_idle_try();
        let Some(control) = &self.lazy_listener else {
            return false;
        };
        let Ok(mut active) = control.active.lock() else {
            return false;
        };
        let Some(running) = active.as_mut() else {
            return false;
        };
        if running.task.is_finished() {
            *active = None;
            return false;
        }
        if self.listener_needed() {
            running.idle_since = None;
            return true;
        }
        match running.idle_since {
            None => {
                running.idle_since = Some(Instant::now());
                true
            }
            Some(since) if since.elapsed() < LISTENER_IDLE_GRACE => true,
            Some(_) => {
                if let Some(stopped) = active.take() {
                    stopped.shutdown.cancel();
                }
                false
            }
        }
    }

    fn new(
        client_id: String,
        redirect_uri: String,
        port: u16,
        provider: Arc<dyn EsiProvider>,
    ) -> Self {
        let reaper_shutdown = CancellationToken::new();
        let _reaper_guard = reaper_shutdown.clone().drop_guard();
        Self {
            client_id,
            redirect_uri,
            address: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
            store: Mutex::new(Store::default()),
            provider,
            readers: Semaphore::new(4),
            allow_fitting_writes: false,
            listener_closed: CancellationToken::new(),
            lazy_listener: None,
            reaper_shutdown,
            _reaper_guard,
            remembered: None,
            push: None,
            #[cfg(test)]
            attempt_lifetime: ATTEMPT_LIFETIME,
            #[cfg(test)]
            skill_refresh_lifetime: skill_refresh::SKILL_REFRESH_PREVIEW_LIFETIME,
        }
    }

    fn attempt_lifetime(&self) -> Duration {
        #[cfg(test)]
        {
            self.attempt_lifetime
        }
        #[cfg(not(test))]
        {
            ATTEMPT_LIFETIME
        }
    }

    pub(super) fn skill_refresh_lifetime(&self) -> Duration {
        #[cfg(test)]
        {
            self.skill_refresh_lifetime
        }
        #[cfg(not(test))]
        {
            skill_refresh::SKILL_REFRESH_PREVIEW_LIFETIME
        }
    }

    pub(super) fn authorize_url(
        &self,
        scope: ScopeSet,
        state: &str,
        challenge: &str,
    ) -> reqwest::Url {
        let mut url = reqwest::Url::parse("https://login.eveonline.com/v2/oauth/authorize")
            .expect("static EVE endpoint");
        url.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("redirect_uri", &self.redirect_uri),
            ("client_id", &self.client_id),
            ("scope", &scope.names().join(" ")),
            ("state", state),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
        ]);
        url
    }

    fn remove_connection_locked(
        &self,
        store: &mut Store,
        id: Uuid,
        status: AttemptStatus,
    ) -> Option<Arc<Connection>> {
        if let Some(push) = &self.push {
            push.on_connection_closed(id);
        }
        let connection = store.remove_connection(id, status)?;
        connection.closed.cancel();
        Some(connection)
    }

    fn authority(&self) -> String {
        if self.address.port() == 80 {
            self.address.ip().to_string()
        } else {
            self.address.to_string()
        }
    }

    fn store(&self) -> Result<std::sync::MutexGuard<'_, Store>, Issue> {
        self.store.lock().map_err(|_| {
            issue(
                "esi_unavailable",
                "connection",
                "Rufa’s ESI connection state is unavailable.",
                false,
            )
        })
    }

    pub(super) fn begin(&self) -> Result<BeginResult, Issue> {
        let _operation = self.try_lock_remembered()?;
        if let Some(remembered) = &self.remembered {
            remembered.require_idle(&mut *self.store()?)?;
        }
        let listener = self.reserve_listener()?;
        if let Some(remembered) = &self.remembered
            && let Err(err) = remembered.require_empty()
        {
            drop(listener);
            self.release_listener_if_idle_now();
            return Err(err);
        }
        let mut store = self.store()?;
        if store.connections.len() >= MAX_CONNECTIONS {
            return Err(issue(
                "esi_capacity",
                "connection",
                "Release a connection before starting another.",
                true,
            ));
        }
        let now = Instant::now();
        for attempt in store.attempts.values_mut() {
            attempt.expire(now);
        }
        if store.attempts.len() >= MAX_ATTEMPTS {
            let old = store
                .attempts
                .iter()
                .filter(|(_, attempt)| {
                    matches!(attempt.stage, Stage::Terminal(_))
                        && !matches!(
                            attempt.stage,
                            Stage::Terminal(AttemptStatus::Connected { .. })
                        )
                })
                .min_by_key(|(_, attempt)| attempt.deadline)
                .map(|(id, _)| *id);
            if let Some(old) = old {
                store.attempts.remove(&old);
            }
        }
        if store.attempts.len() >= MAX_ATTEMPTS {
            return Err(issue(
                "esi_capacity",
                "connection",
                "Cancel an attempt or release a connection before starting another.",
                true,
            ));
        }
        let attempt = Uuid::new_v4();
        let start = Uuid::new_v4();
        let lifetime = self.attempt_lifetime();
        store.attempts.insert(
            attempt,
            Attempt {
                start,
                deadline: now + lifetime,
                stage: Stage::Pending,
            },
        );
        Ok(BeginResult {
            attempt: attempt.to_string(),
            sign_in_url: format!("http://{}/esi/connect/{start}", self.authority()),
            expires_in_seconds: lifetime.as_secs(),
            remember_grant: self.remembers_grant(),
        })
    }

    pub(super) fn query(&self, query: ConnectionQuery) -> Result<ConnectionResult, Issue> {
        match query {
            ConnectionQuery::Attempt(request) => self
                .status(&request.attempt, false)
                .map(ConnectionResult::Attempt),
            ConnectionQuery::Session {
                operation: SessionOperation::List,
            } => {
                // Resumed grants have no sign-in attempt. Use the active handle store,
                // without refreshing tokens or waiting for an in-flight provider call.
                let mut store = self.store()?;
                let startup_check = store.startup.as_mut().map(remembered::Startup::status);
                let mut connections: Vec<_> = store
                    .connections
                    .values()
                    .map(|entry| SessionConnection {
                        connection: entry.id.to_string(),
                        character: entry.character.clone(),
                        server: "Tranquility",
                        granted_scopes: entry.scope.names(),
                    })
                    .collect();
                connections.sort_unstable_by(|a, b| {
                    a.character
                        .id
                        .cmp(&b.character.id)
                        .then_with(|| a.connection.cmp(&b.connection))
                });
                let (push_on_demand, active_reviews) = match &self.push {
                    Some(push) => (Some(true), Some(push.list_active()?)),
                    None => (None, None),
                };
                Ok(ConnectionResult::Session {
                    connections,
                    startup_check,
                    push_on_demand,
                    active_reviews,
                })
            }
        }
    }

    pub(super) fn status(&self, id: &str, cancel: bool) -> Result<AttemptStatus, Issue> {
        let id = handle(id, "attempt")?;
        let status = {
            let mut store = self.store()?;
            let attempt = store
                .attempts
                .get_mut(&id)
                .ok_or_else(|| unknown("attempt"))?;
            attempt.expire(Instant::now());
            if cancel && !matches!(attempt.stage, Stage::Terminal(_)) {
                attempt.stage = Stage::Terminal(AttemptStatus::Cancelled);
            } else if self.listener_closed.is_cancelled()
                && !matches!(attempt.stage, Stage::Terminal(_))
            {
                attempt.stage = Stage::Terminal(AttemptStatus::Failed {
                    issue: listener_unavailable(),
                });
            }
            match &attempt.stage {
                Stage::Pending => AttemptStatus::Pending,
                Stage::Authorizing { .. } | Stage::Exchanging => AttemptStatus::Authorizing,
                Stage::Terminal(status) => status.clone(),
            }
        };
        if cancel {
            self.release_listener_if_idle_now();
            self.release_remembered_if_idle_try();
        }
        Ok(status)
    }

    pub(super) async fn release(&self, id: &str) -> Result<ReleaseResult, Issue> {
        let id = handle(id, "connection")?;
        let connection = {
            let mut store = self.store()?;
            self.remove_connection_locked(&mut store, id, AttemptStatus::Released)
                .ok_or_else(|| unknown("connection"))?
        };
        let _idle = connection.reads.write().await;
        *connection.tokens.lock().await = None;
        self.release_remembered_if_idle().await;
        self.release_listener_if_idle_now();
        Ok(ReleaseResult { released: true })
    }

    fn connection(&self, raw: &str) -> Result<Arc<Connection>, Issue> {
        let id = handle(raw, "connection")?;
        self.store()?
            .connections
            .get(&id)
            .cloned()
            .ok_or_else(|| unknown("connection"))
    }

    pub(super) async fn read(&self, request: ReadRequest) -> Result<ReadResult, Issue> {
        let connection = self.connection(&request.connection)?;
        let _permit = self.readers.try_acquire().map_err(|_| {
            issue(
                "esi_busy",
                "connection",
                "Wait for an active ESI read to finish and retry.",
                true,
            )
        })?;
        let _read = connection.reads.read().await;
        let result = tokio::select! {
            biased;
            _ = connection.closed.cancelled() => Err(unknown("connection")),
            result = self.read_connected(&connection, request.resource) => result,
        };
        self.after_access(&connection, result).await
    }

    async fn after_access<T>(
        &self,
        connection: &Connection,
        result: Result<T, Issue>,
    ) -> Result<T, Issue> {
        if result
            .as_ref()
            .is_err_and(|issue| issue.code == "esi_reauth_required")
        {
            self.retire_connection(connection.id);
            *connection.tokens.lock().await = None;
            self.release_remembered_if_idle_try();
        } else if connection.closed.is_cancelled() {
            return Err(unknown("connection"));
        }
        result
    }

    fn retire_connection(&self, id: Uuid) {
        if let Ok(mut store) = self.store() {
            let _ = self.remove_connection_locked(
                &mut store,
                id,
                AttemptStatus::ReauthorizationRequired,
            );
        }
    }

    async fn read_connected(
        &self,
        connection: &Connection,
        resource: ReadResource,
    ) -> Result<ReadResult, Issue> {
        let token = self.access(connection, None).await?;
        let first = self
            .provider
            .read(connection.character.id, token.as_str(), resource)
            .await;
        match first {
            Err(error) if error.code == "esi_access_denied" => {
                let refreshed = self.access(connection, Some(token.as_str())).await?;
                let result = self
                    .provider
                    .read(connection.character.id, refreshed.as_str(), resource)
                    .await;
                if result
                    .as_ref()
                    .is_err_and(|issue| issue.code == "esi_access_denied")
                {
                    let _operation = self.lock_remembered().await;
                    if connection.closed.is_cancelled() {
                        return Err(unknown("connection"));
                    }
                    let mut tokens = connection.tokens.lock().await;
                    let current = tokens.as_ref().ok_or_else(reauthorize)?;
                    if current.access_token.as_str() == refreshed.as_str() {
                        if let Some(remembered) = &self.remembered {
                            let refresh =
                                current.refresh_token.as_deref().ok_or_else(reauthorize)?;
                            remembered.consume(current.identity.id, refresh)?;
                        }
                        *tokens = None;
                        return Err(reauthorize());
                    }
                    return Err(issue(
                        "esi_retry_read",
                        "connection",
                        "The token changed during this read. Retry with the same connection.",
                        true,
                    ));
                }
                result
            }
            result => result,
        }
    }

    async fn access(
        &self,
        connection: &Connection,
        refused: Option<&str>,
    ) -> Result<Zeroizing<String>, Issue> {
        let _operation = self.lock_remembered().await;
        if connection.closed.is_cancelled() {
            return Err(unknown("connection"));
        }
        let mut tokens = connection.tokens.lock().await;
        let grant = tokens.as_ref().ok_or_else(reauthorize)?;
        if grant.expires_at > Instant::now() + REFRESH_MARGIN
            && refused != Some(grant.access_token.as_str())
        {
            return Ok(grant.access_token.clone());
        }
        // Keep the grant through signing-key lookup. Once the provider starts
        // sending the refresh, losing the response may leave its token rotated.
        let mut guard = RefreshGuard {
            esi: self,
            connection: connection.id,
            tokens: &mut tokens,
            discard: false,
        };
        let previous = guard.tokens.as_mut().expect("a grant was checked");
        let refresh = previous.refresh_token.as_ref().ok_or_else(reauthorize)?;
        let mut next = match self
            .provider
            .refresh(refresh.as_str(), &mut || {
                if let Some(remembered) = &self.remembered {
                    remembered.consume(connection.character.id, refresh)?;
                }
                guard.discard = true;
                Ok(())
            })
            .await
        {
            Ok(next)
                if next.identity.id == connection.character.id
                    && next.scope == connection.scope =>
            {
                next
            }
            Err(error) if !guard.discard => return Err(error),
            _ => return Err(reauthorize()),
        };
        if next.refresh_token.is_none() {
            next.refresh_token = previous.refresh_token.take();
        }
        if let Some(remembered) = &self.remembered {
            remembered.save(&next)?;
        }
        let token = next.access_token.clone();
        *guard.tokens = Some(next);
        guard.discard = false;
        Ok(token)
    }

    fn start_page_is_pending(&self, start: Uuid) -> bool {
        self.store().is_ok_and(|store| {
            store.attempts.values().any(|attempt| {
                attempt.start == start
                    && attempt.deadline > Instant::now()
                    && matches!(attempt.stage, Stage::Pending)
            })
        })
    }

    fn start_authorization(
        &self,
        start: Uuid,
        fitting_writes: bool,
    ) -> Result<reqwest::Url, Issue> {
        if fitting_writes && !self.allow_fitting_writes {
            return Err(unknown("attempt"));
        }
        let mut store = self.store()?;
        let attempt = store
            .attempts
            .values_mut()
            .find(|attempt| attempt.start == start)
            .ok_or_else(|| unknown("attempt"))?;
        attempt.expire(Instant::now());
        if !matches!(attempt.stage, Stage::Pending) {
            return Err(unknown("attempt"));
        }
        let state = random_secret()?;
        let verifier = Zeroizing::new(random_secret()?);
        let challenge = {
            use sha2::Digest;
            URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()))
        };
        let scope = ScopeSet::from_legacy_flag(fitting_writes);
        let url = self.authorize_url(scope, &state, &challenge);
        attempt.stage = Stage::Authorizing {
            state,
            verifier,
            scope,
        };
        Ok(url)
    }

    async fn callback(&self, state: &str, callback: ConsentCallback<'_>) -> Result<bool, Issue> {
        let (id, verifier, code, scope) = {
            let mut store = self.store()?;
            let (id, attempt) = store.attempts.iter_mut().find(|(_, attempt)|
                matches!(&attempt.stage, Stage::Authorizing { state: expected, .. } if expected == state)
            ).ok_or_else(|| unknown("attempt"))?;
            attempt.expire(Instant::now());
            let Stage::Authorizing { .. } = attempt.stage else {
                return Err(unknown("attempt"));
            };
            let code = match callback {
                ConsentCallback::Code(code) => code,
                ConsentCallback::Denied => {
                    attempt.stage = Stage::Terminal(AttemptStatus::Denied);
                    return Ok(false);
                }
                ConsentCallback::InvalidScope => {
                    attempt.stage = Stage::Terminal(AttemptStatus::Failed {
                        issue: issue(
                            "esi_authorization_failed",
                            "attempt",
                            "EVE could not complete this authorization.",
                            false,
                        ),
                    });
                    return Ok(false);
                }
                ConsentCallback::ProviderError { retryable } => {
                    attempt.stage = Stage::Terminal(AttemptStatus::Failed {
                        issue: issue(
                            "esi_authorization_failed",
                            "attempt",
                            "EVE could not complete this authorization.",
                            retryable,
                        ),
                    });
                    return Ok(false);
                }
            };
            let Stage::Authorizing {
                verifier, scope, ..
            } = std::mem::replace(&mut attempt.stage, Stage::Exchanging)
            else {
                unreachable!()
            };
            (*id, verifier, code, scope)
        };
        let _exchange = ExchangeGuard {
            esi: self,
            attempt: id,
        };
        let grant = self.provider.exchange(code, verifier.as_str()).await;
        // Let forget cancel a slow exchange. Serialize the final attempt check
        // and grant save with clearing the same remembered slot.
        let _operation = self.lock_remembered().await;
        let mut store = self.store()?;
        let Some(attempt) = store.attempts.get_mut(&id) else {
            return Ok(false);
        };
        attempt.expire(Instant::now());
        if !matches!(attempt.stage, Stage::Exchanging) {
            return Ok(false);
        }
        let grant = match grant {
            Ok(grant) if grant.scope != scope => {
                attempt.stage = Stage::Terminal(AttemptStatus::Failed {
                    issue: issue(
                        "esi_scope_mismatch",
                        "attempt",
                        "EVE returned different permissions from those the player chose. No connection was opened. Check application permissions and sign in again.",
                        false,
                    ),
                });
                return Ok(false);
            }
            Ok(grant) if grant.refresh_token.is_some() => grant,
            Ok(_) => {
                attempt.stage = Stage::Terminal(AttemptStatus::Failed {
                    issue: reauthorize(),
                });
                return Ok(false);
            }
            Err(issue) => {
                attempt.stage = Stage::Terminal(AttemptStatus::Failed { issue });
                return Ok(false);
            }
        };
        if store.connections.len() >= MAX_CONNECTIONS {
            store
                .attempts
                .get_mut(&id)
                .expect("exchange attempt retained")
                .stage = Stage::Terminal(AttemptStatus::Failed {
                issue: issue(
                    "esi_capacity",
                    "connection",
                    "Release another ESI connection and try again.",
                    true,
                ),
            });
            return Ok(false);
        }
        if let Some(remembered) = &self.remembered
            && let Err(issue) = remembered.save(&grant)
        {
            store
                .attempts
                .get_mut(&id)
                .expect("exchange attempt retained")
                .stage = Stage::Terminal(AttemptStatus::Failed { issue });
            return Ok(false);
        }
        let status = store.connect(grant);
        store
            .attempts
            .get_mut(&id)
            .expect("exchange attempt retained")
            .stage = Stage::Terminal(status);
        Ok(true)
    }
}

fn issue(code: &'static str, field: &'static str, detail: &'static str, retryable: bool) -> Issue {
    Issue::new(code, field, detail, retryable)
}

fn unknown(field: &'static str) -> Issue {
    issue(
        "esi_unknown_handle",
        field,
        "Use a handle returned by this Rufa MCP process.",
        false,
    )
}

fn handle(raw: &str, field: &'static str) -> Result<Uuid, Issue> {
    Uuid::parse_str(raw).map_err(|_| unknown(field))
}

fn reauthorize() -> Issue {
    issue(
        "esi_reauth_required",
        "connection",
        "Rufa could not retain a valid grant for this character and its selected permissions. Start a new EVE sign-in.",
        false,
    )
}

fn listener_unavailable() -> Issue {
    issue(
        "esi_callback_unavailable",
        "registration",
        "The registered callback listener stopped. Restart Rufa and try again.",
        true,
    )
}

fn random_secret() -> Result<String, Issue> {
    let mut bytes = Zeroizing::new([0; 32]);
    getrandom::fill(&mut *bytes).map_err(|_| {
        issue(
            "esi_unavailable",
            "attempt",
            "Rufa could not generate a secure sign-in request.",
            true,
        )
    })?;
    Ok(URL_SAFE_NO_PAD.encode(&bytes[..]))
}

fn listen_loopback(port: u16) -> std::io::Result<tokio::net::TcpListener> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    #[cfg(windows)]
    exclusive_binding(&socket)?;
    // A previous callback response may still be in TIME_WAIT. Unix can
    // reuse that address without sharing a live listener (no SO_REUSEPORT).
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into())?;
    socket.listen(16)
}

#[cfg(windows)]
fn exclusive_binding(socket: &tokio::net::TcpSocket) -> std::io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        SO_EXCLUSIVEADDRUSE, SOCKET_ERROR, SOL_SOCKET, WSAGetLastError, setsockopt,
    };

    let enabled: i32 = 1;
    // SAFETY: `socket` owns its Winsock handle throughout the call. `enabled`
    // is an initialized Winsock BOOL and the supplied size matches it.
    let result = unsafe {
        setsockopt(
            socket.as_raw_socket() as _,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            std::ptr::from_ref(&enabled).cast(),
            std::mem::size_of_val(&enabled) as i32,
        )
    };
    if result == SOCKET_ERROR {
        // SAFETY: Read the last Winsock error on the same thread as setsockopt.
        return Err(std::io::Error::from_raw_os_error(unsafe {
            WSAGetLastError()
        }));
    }
    Ok(())
}
