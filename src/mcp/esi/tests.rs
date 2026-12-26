use std::{
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::{
    io::{
        AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, DuplexStream, ReadHalf,
        WriteHalf,
    },
    sync::Notify,
    task::JoinHandle,
};

use super::*;
use crate::mcp::Server;
use rufa::preview::Preview;

mod delete_fitting;
mod dynamic_items;
mod fitting_consent;
mod fitting_session;
mod post_fitting;
mod push_tests;
mod security_status;
mod skill_refresh;

type Reply<'a, T> = Pin<Box<dyn Future<Output = Result<T, Issue>> + Send + 'a>>;
const SELECTED_FITTING: &str = include_str!("selected_fitting.json");
const SELECTED_VEXOR_FITTING: &str = include_str!("selected_vexor_fitting.json");
const SELECTED_THANATOS_FITTING: &str = include_str!("selected_thanatos_fitting.json");
const SELECTED_THANATOS_CARGO_FITTING: &str = include_str!("selected_thanatos_cargo_fitting.json");
const SELECTED_THANATOS_EQUIPPED_FITTING: &str =
    include_str!("selected_thanatos_equipped_fitting.json");

#[derive(Default)]
struct FakeEve {
    exchanges: AtomicUsize,
    refreshes: AtomicUsize,
    grant_writes: AtomicBool,
    grant_scope_override: Mutex<Option<ScopeSet>>,
    pause_exchange: AtomicBool,
    pause_read: AtomicBool,
    pause_refresh_discovery: AtomicBool,
    fail_discovery: AtomicBool,
    wrong_character: AtomicBool,
    short_refresh: AtomicBool,
    reads: AtomicUsize,
    pause_refresh: AtomicBool,
    revoke: AtomicBool,
    exchange_started: Notify,
    finish_exchange: Notify,
    read_started: Notify,
    refresh_discovery_started: Notify,
    refresh_started: Notify,
    finish_refresh: Notify,
    expected_challenge: Mutex<Option<String>>,
    stale_read: Option<StaleRead>,
    additional_fittings: &'static [&'static str],
}

#[derive(Default)]
struct StaleRead {
    first_retry_held: AtomicBool,
    retry_started: Notify,
    finish_retry: Notify,
}

use super::provider::{PostFittingError, ScopeSet};

fn grant(access: &str, refresh: &str, lifetime: u64) -> Grant {
    Grant {
        scope: ScopeSet::Read,
        identity: Character {
            id: 123,
            name: "Fixture Pilot".into(),
        },
        access_token: Zeroizing::new(access.into()),
        refresh_token: Some(Zeroizing::new(refresh.into())),
        expires_at: Instant::now() + Duration::from_secs(lifetime),
    }
}

impl EsiProvider for FakeEve {
    fn delete_fitting<'a>(&'a self, _: u64, _: &'a str, _: u64) -> Reply<'a, ()> {
        panic!("a read-only fixture must not delete a fitting")
    }

    fn post_fitting<'a>(
        &'a self,
        _: u64,
        _: &'a str,
        _: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<u64, PostFittingError>> + Send + 'a>> {
        panic!("a read-only fixture must not post a fitting")
    }

    fn exchange<'a>(&'a self, code: &'a str, verifier: &'a str) -> Reply<'a, Grant> {
        Box::pin(async move {
            assert_eq!(code, "test-authorization-code");
            assert_eq!(URL_SAFE_NO_PAD.decode(verifier).unwrap().len(), 32);
            if let Some(challenge) = self.expected_challenge.lock().unwrap().as_ref() {
                use sha2::Digest;
                assert_eq!(
                    &URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier)),
                    challenge
                );
            }
            self.exchanges.fetch_add(1, Ordering::SeqCst);
            if self.pause_exchange.load(Ordering::SeqCst) {
                self.exchange_started.notify_one();
                self.finish_exchange.notified().await;
            }
            let scope = self
                .grant_scope_override
                .lock()
                .unwrap()
                .unwrap_or_else(|| {
                    ScopeSet::from_legacy_flag(self.grant_writes.load(Ordering::SeqCst))
                });
            Ok(Grant {
                scope,
                ..grant("fixture-access-token", "fixture-original-refresh", 2)
            })
        })
    }

    fn refresh<'a>(
        &'a self,
        refresh: &'a str,
        before_dispatch: &'a mut provider::BeforeRefresh<'a>,
    ) -> Reply<'a, Grant> {
        Box::pin(async move {
            if self.fail_discovery.load(Ordering::SeqCst) {
                return Err(issue(
                    "provider_unavailable",
                    "provider",
                    "Discovery failed.",
                    true,
                ));
            }
            if self.pause_refresh_discovery.load(Ordering::SeqCst) {
                self.refresh_discovery_started.notify_one();
                std::future::pending::<()>().await;
            }
            before_dispatch()?;
            let prior = self.refreshes.fetch_add(1, Ordering::SeqCst);
            assert_eq!(
                refresh,
                if prior == 0 {
                    "fixture-original-refresh"
                } else {
                    "fixture-rotated-refresh"
                }
            );
            if self.pause_refresh.load(Ordering::SeqCst) {
                self.refresh_started.notify_one();
                self.finish_refresh.notified().await;
            }
            tokio::task::yield_now().await;
            if self.revoke.load(Ordering::SeqCst) {
                return Err(reauthorize());
            }
            let access = if self.stale_read.is_some() {
                match prior {
                    0 => "fixture-active-token",
                    1 => "fixture-stale-token",
                    _ => "fixture-current-token",
                }
            } else {
                "fixture-active-token"
            };
            let lifetime = if self.short_refresh.load(Ordering::SeqCst) {
                1
            } else {
                600
            };
            let mut next = grant(access, "fixture-rotated-refresh", lifetime);
            next.scope = self
                .grant_scope_override
                .lock()
                .unwrap()
                .unwrap_or_else(|| {
                    ScopeSet::from_legacy_flag(self.grant_writes.load(Ordering::SeqCst))
                });
            if self.wrong_character.load(Ordering::SeqCst) {
                next.identity.id = 124;
            }
            Ok(next)
        })
    }

    fn read<'a>(
        &'a self,
        id: u64,
        access: &'a str,
        resource: ReadResource,
    ) -> Reply<'a, ReadResult> {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::SeqCst);
            assert_eq!(id, 123);
            if let Some(stale) = &self.stale_read {
                match access {
                    "fixture-active-token" => return Err(denied_read()),
                    "fixture-stale-token" => {
                        if !stale.first_retry_held.swap(true, Ordering::SeqCst) {
                            stale.retry_started.notify_one();
                            stale.finish_retry.notified().await;
                        }
                        return Err(denied_read());
                    }
                    "fixture-current-token" => {}
                    _ => panic!("unexpected access token"),
                }
            } else {
                assert_eq!(access, "fixture-active-token");
            }
            if self.pause_read.load(Ordering::SeqCst) {
                self.read_started.notify_one();
                std::future::pending::<()>().await;
            }
            Ok(match resource {
                ReadResource::Skills => ReadResult::Skills(serde_json::from_value(json!({
                    "skills":[{"skill_id":3319,"active_skill_level":3,"trained_skill_level":4,"skillpoints_in_skill":48000}],
                    "total_sp":48000,"unallocated_sp":1,
                })).unwrap()),
                ReadResource::Fittings => {
                    ReadResult::Fittings(std::iter::once(SELECTED_FITTING)
                        .chain(self.additional_fittings.iter().copied())
                        .map(|raw| serde_json::from_str(raw).unwrap())
                        .collect())
                }
                ReadResource::SecurityStatus => unreachable!("use the loopback security fixture"),
            })
        })
    }
}

fn denied_read() -> Issue {
    issue(
        "esi_access_denied",
        "connection",
        "Synthetic access denial.",
        true,
    )
}

#[test]
fn capacity_rejection_preserves_unread_connection_handles() {
    test_runtime().block_on(async {
        let esi = setup(12345, Arc::new(FakeEve::default()));
        let mut unfinished = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            let begin = esi.begin().unwrap();
            let state = browser_start(&esi, &begin);
            assert!(
                esi.callback(&state, ConsentCallback::Code("test-authorization-code"))
                    .await
                    .unwrap()
            );
            unfinished.push(begin.attempt);
        }
        assert_eq!(esi.begin().err().unwrap().code, "esi_capacity");
        for attempt in unfinished {
            let AttemptStatus::Connected { connection, .. } = esi.status(&attempt, false).unwrap()
            else {
                panic!("connection receipt lost");
            };
            esi.release(&connection).await.unwrap();
        }
        assert!(esi.begin().is_ok());
    });
}

#[test]
fn a_stopped_listener_reports_failure_for_existing_and_new_attempts() {
    let esi = setup(12345, Arc::new(FakeEve::default()));
    let existing = esi.begin().unwrap();
    esi.listener_closed.cancel();
    let AttemptStatus::Failed { issue } = esi.status(&existing.attempt, false).unwrap() else {
        panic!("lost listener left an existing sign-in pending");
    };
    assert_eq!(issue.code, "esi_callback_unavailable");
    assert_eq!(esi.begin().err().unwrap().code, "esi_callback_unavailable");
}

#[test]
fn release_cancels_an_admitted_read_and_clears_credentials_before_returning() {
    test_runtime().block_on(async {
        let provider = Arc::new(FakeEve::default());
        let esi = setup(12345, provider.clone());
        let begin = esi.begin().unwrap();
        let state = browser_start(&esi, &begin);
        assert!(
            esi.callback(&state, ConsentCallback::Code("test-authorization-code"))
                .await
                .unwrap()
        );
        let AttemptStatus::Connected { connection, .. } =
            esi.status(&begin.attempt, false).unwrap()
        else {
            panic!("missing connection");
        };
        let linked =
            esi.store().unwrap().connections[&Uuid::parse_str(&connection).unwrap()].clone();
        provider.pause_read.store(true, Ordering::SeqCst);
        let reading = tokio::spawn({
            let esi = esi.clone();
            let connection = connection.clone();
            async move {
                esi.read(ReadRequest {
                    connection,
                    resource: ReadResource::Skills,
                })
                .await
            }
        });
        provider.read_started.notified().await;
        tokio::time::timeout(Duration::from_secs(3), esi.release(&connection))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            reading.await.unwrap().unwrap_err().code,
            "esi_unknown_handle"
        );
        assert!(linked.tokens.lock().await.is_none());
        assert!(matches!(
            esi.status(&begin.attempt, false).unwrap(),
            AttemptStatus::Released
        ));
    });
}

#[test]
fn cancelled_refresh_preserves_the_grant_only_before_dispatch() {
    test_runtime().block_on(async {
        let provider = Arc::new(FakeEve::default());
        let esi = setup(12345, provider.clone());
        let begin = esi.begin().unwrap();
        let state = browser_start(&esi, &begin);
        assert!(
            esi.callback(&state, ConsentCallback::Code("test-authorization-code"))
                .await
                .unwrap()
        );
        let AttemptStatus::Connected { connection, .. } =
            esi.status(&begin.attempt, false).unwrap()
        else {
            panic!("missing connection");
        };
        let read_skills = || {
            let esi = esi.clone();
            let connection = connection.clone();
            tokio::spawn(async move {
                esi.read(ReadRequest {
                    connection,
                    resource: ReadResource::Skills,
                })
                .await
            })
        };
        provider
            .pause_refresh_discovery
            .store(true, Ordering::SeqCst);
        let reading = read_skills();
        provider.refresh_discovery_started.notified().await;
        reading.abort();
        assert!(reading.await.unwrap_err().is_cancelled());
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 0);
        assert!(matches!(
            esi.status(&begin.attempt, false).unwrap(),
            AttemptStatus::Connected { .. }
        ));
        provider
            .pause_refresh_discovery
            .store(false, Ordering::SeqCst);
        provider.pause_refresh.store(true, Ordering::SeqCst);
        let reading = read_skills();
        provider.refresh_started.notified().await;
        reading.abort();
        assert!(reading.await.unwrap_err().is_cancelled());
        assert!(matches!(
            esi.status(&begin.attempt, false).unwrap(),
            AttemptStatus::ReauthorizationRequired
        ));
        let result = esi
            .read(ReadRequest {
                connection,
                resource: ReadResource::Skills,
            })
            .await;
        assert_eq!(result.unwrap_err().code, "esi_unknown_handle");
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn a_delayed_rejection_preserves_the_newer_bearer() {
    test_runtime().block_on(async {
        let provider = Arc::new(FakeEve {
            stale_read: Some(StaleRead::default()),
            ..Default::default()
        });
        let esi = setup(12345, provider.clone());
        let begin = esi.begin().unwrap();
        let state = browser_start(&esi, &begin);
        assert!(
            esi.callback(&state, ConsentCallback::Code("test-authorization-code"))
                .await
                .unwrap()
        );
        let AttemptStatus::Connected { connection, .. } =
            esi.status(&begin.attempt, false).unwrap()
        else {
            panic!("missing connection");
        };
        let older = tokio::spawn({
            let esi = esi.clone();
            let connection = connection.clone();
            async move {
                esi.read(ReadRequest {
                    connection,
                    resource: ReadResource::Skills,
                })
                .await
            }
        });
        let stale = provider.stale_read.as_ref().unwrap();
        tokio::time::timeout(Duration::from_secs(3), stale.retry_started.notified())
            .await
            .unwrap();
        let read = || {
            esi.read(ReadRequest {
                connection: connection.clone(),
                resource: ReadResource::Skills,
            })
        };
        assert!(read().await.is_ok());
        stale.finish_retry.notify_one();
        assert_eq!(older.await.unwrap().unwrap_err().code, "esi_retry_read");
        assert!(read().await.is_ok());
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 3);
    });
}

fn test_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn lazy_loopback_listener_allows_idle_siblings_and_hands_off_after_cancel() {
    test_runtime().block_on(async {
        let probe = listen_loopback(0).unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        let reg = || Registration {
            client_id: "fixture-client".into(),
            redirect_uri: format!("http://127.0.0.1:{port}{CALLBACK_PATH}"),
            allow_fitting_writes: false,
        };
        let first = Esi::launch(reg(), None, Some(PushConfig::default())).unwrap();
        let second = Esi::launch(reg(), None, Some(PushConfig::default())).unwrap();

        // While idle, neither instance binds the callback port.
        drop(listen_loopback(port).expect("idle instances must not hold callback port"));

        // Starting sign-in on first binds the port and blocks second's concurrent sign-in.
        let attempt = first.begin().unwrap();
        let err = second.begin().err().unwrap();
        assert_eq!(err.code, "esi_callback_unavailable");
        assert!(err.retryable);

        // Cancelling first's attempt frees the port so second can immediately start sign-in.
        let cancelled = first.status(&attempt.attempt, true).unwrap();
        assert!(matches!(cancelled, AttemptStatus::Cancelled));
        // Yield once so the aborted accept task releases its TcpListener deterministically.
        tokio::task::yield_now().await;
        let second_attempt = second.begin().unwrap();
        let second_cancelled = second.status(&second_attempt.attempt, true).unwrap();
        assert!(matches!(second_cancelled, AttemptStatus::Cancelled));
    });
}

#[test]
fn a_second_listener_cannot_share_the_registered_callback() {
    test_runtime().block_on(async {
        let first = listen_loopback(0).unwrap();
        let port = first.local_addr().unwrap().port();
        let error = listen_loopback(port).unwrap_err();
        assert!(
            error.kind() == std::io::ErrorKind::AddrInUse
                || (cfg!(windows) && error.kind() == std::io::ErrorKind::PermissionDenied),
            "{error}"
        );
    });
}

#[cfg(unix)]
#[test]
fn a_restarted_server_can_reclaim_its_callback_after_the_last_response() {
    use tokio::io::AsyncReadExt;
    test_runtime().block_on(async {
        let first = listen_loopback(0).unwrap();
        let address = first.local_addr().unwrap();
        let mut browser = tokio::net::TcpStream::connect(address).await.unwrap();
        let (accepted, _) = first.accept().await.unwrap();
        // The HTTP server closes first, so its endpoint can remain in TIME_WAIT.
        drop(accepted);
        assert_eq!(browser.read(&mut [0]).await.unwrap(), 0);
        drop(browser);
        drop(first);
        let successor = listen_loopback(address.port()).unwrap();
        assert_eq!(successor.local_addr().unwrap(), address);
    });
}

fn setup(port: u16, provider: Arc<FakeEve>) -> Arc<Esi> {
    Arc::new(Esi::new(
        "fixture-client".into(),
        format!("http://127.0.0.1:{port}{CALLBACK_PATH}"),
        port,
        provider,
    ))
}

fn browser_start(esi: &Esi, begin: &BeginResult) -> String {
    let start = Uuid::parse_str(begin.sign_in_url.rsplit('/').next().unwrap()).unwrap();
    assert!(esi.start_page_is_pending(start));
    let url = esi.start_authorization(start, false).unwrap();
    assert!(!esi.start_page_is_pending(start));
    url.query_pairs()
        .find(|(key, _)| key == "state")
        .unwrap()
        .1
        .into_owned()
}

#[test]
fn expiry_denial_and_cancellation_during_exchange_cannot_publish_connections() {
    test_runtime().block_on(async {
        let provider = Arc::new(FakeEve::default());
        let esi = setup(12345, provider.clone());
        let expired = esi.begin().unwrap();
        let state = browser_start(&esi, &expired);
        esi.store()
            .unwrap()
            .attempts
            .get_mut(&Uuid::parse_str(&expired.attempt).unwrap())
            .unwrap()
            .deadline = Instant::now();
        assert!(
            esi.callback(&state, ConsentCallback::Code("test-authorization-code"))
                .await
                .is_err()
        );
        assert!(matches!(
            esi.status(&expired.attempt, false).unwrap(),
            AttemptStatus::Expired
        ));

        let denied = esi.begin().unwrap();
        let state = browser_start(&esi, &denied);
        assert!(!esi.callback(&state, ConsentCallback::Denied).await.unwrap());
        assert!(matches!(
            esi.status(&denied.attempt, false).unwrap(),
            AttemptStatus::Denied
        ));
        assert!(
            esi.callback(&state, ConsentCallback::Code("test-authorization-code"))
                .await
                .is_err()
        );
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 0);

        let cancelled = esi.begin().unwrap();
        let state = browser_start(&esi, &cancelled);
        provider.pause_exchange.store(true, Ordering::SeqCst);
        let exchange = tokio::spawn({
            let esi = esi.clone();
            async move {
                esi.callback(&state, ConsentCallback::Code("test-authorization-code"))
                    .await
            }
        });
        provider.exchange_started.notified().await;
        assert!(matches!(
            esi.status(&cancelled.attempt, true).unwrap(),
            AttemptStatus::Cancelled
        ));
        provider.finish_exchange.notify_one();
        assert!(!exchange.await.unwrap().unwrap());
        assert!(esi.store().unwrap().connections.is_empty());

        let interrupted = esi.begin().unwrap();
        let state = browser_start(&esi, &interrupted);
        let exchange = tokio::spawn({
            let esi = esi.clone();
            async move {
                esi.callback(&state, ConsentCallback::Code("test-authorization-code"))
                    .await
            }
        });
        provider.exchange_started.notified().await;
        exchange.abort();
        assert!(exchange.await.unwrap_err().is_cancelled());
        let AttemptStatus::Failed { issue } = esi.status(&interrupted.attempt, false).unwrap()
        else {
            panic!("interrupted exchange failed to publish terminal status");
        };
        assert_eq!(issue.code, "esi_exchange_interrupted");
    });
}

#[test]
fn concurrent_initial_reads_refresh_once_and_revoked_connections_drop_tokens() {
    test_runtime().block_on(async {
        let provider = Arc::new(FakeEve::default());
        let esi = setup(12345, provider.clone());
        let begin = esi.begin().unwrap();
        let state = browser_start(&esi, &begin);
        assert!(
            esi.callback(&state, ConsentCallback::Code("test-authorization-code"))
                .await
                .unwrap()
        );
        assert!(
            esi.callback(&state, ConsentCallback::Code("test-authorization-code"))
                .await
                .is_err()
        );
        let AttemptStatus::Connected { connection, .. } =
            esi.status(&begin.attempt, false).unwrap()
        else {
            panic!("missing connection");
        };
        let read = || {
            esi.read(ReadRequest {
                connection: connection.clone(),
                resource: ReadResource::Skills,
            })
        };
        let (first, second) = tokio::join!(read(), read());
        assert!(first.is_ok() && second.is_ok());
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
        let id = Uuid::parse_str(&connection).unwrap();
        let linked = esi.store().unwrap().connections[&id].clone();
        linked.tokens.lock().await.as_mut().unwrap().expires_at = Instant::now();
        provider.revoke.store(true, Ordering::SeqCst);
        assert_eq!(read().await.unwrap_err().code, "esi_reauth_required");
        assert!(linked.tokens.lock().await.is_none());
        assert_eq!(read().await.unwrap_err().code, "esi_unknown_handle");
        assert!(matches!(
            esi.status(&begin.attempt, false).unwrap(),
            AttemptStatus::ReauthorizationRequired
        ));
        assert!(esi.store().unwrap().connections.is_empty());
        assert!(esi.begin().is_ok());
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 2);
    });
}

async fn send<W: AsyncWrite + Unpin>(writer: &mut W, value: Value) {
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    writer.write_all(&bytes).await.unwrap();
}

async fn receive<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> Value {
    let mut line = String::new();
    let size = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(size, 0);
    for secret in [
        "test-authorization-code",
        "fixture-access-token",
        "fixture-active-token",
        "fixture-original-refresh",
        "fixture-rotated-refresh",
        "fixture-security-",
    ] {
        assert!(!line.contains(secret));
    }
    serde_json::from_str(&line).unwrap()
}

async fn call_tool<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    reader: &mut BufReader<R>,
    writer: &mut W,
    id: u32,
    name: &str,
    arguments: Value,
) -> Value {
    send(writer, json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":arguments}})).await;
    let response = receive(reader).await;
    assert_eq!(response["id"], id);
    if let Some(body) = response["result"].get("structuredContent") {
        assert!(body.is_object(), "{name} must return an object");
    }
    response["result"].clone()
}

async fn mcp_fixture(
    esi: Arc<Esi>,
) -> (
    BufReader<ReadHalf<DuplexStream>>,
    WriteHalf<DuplexStream>,
    JoinHandle<()>,
) {
    mcp_session(Some(esi), Arc::default(), false).await
}

async fn mcp_session(
    esi: Option<Arc<Esi>>,
    dynamic_items: Arc<crate::mcp::dynamic_items::DynamicItems>,
    check_on_start: bool,
) -> (
    BufReader<ReadHalf<DuplexStream>>,
    WriteHalf<DuplexStream>,
    JoinHandle<()>,
) {
    let db = std::env::var_os("RUFA_EVE_DB").expect("set RUFA_EVE_DB to the pinned game database");
    let remember = esi.as_ref().is_some_and(|e| e.remembers_grant());
    let esi = esi.map(Ok);
    let tool_router = Server::tool_router(esi.as_ref(), remember);
    let server = Server {
        preview: Arc::new(Preview::open(Path::new(&db)).unwrap()),
        tool_router,
        esi,
        dynamic_items,
        live: None,
        market: Default::default(),
    };
    let (client, server_stream) = tokio::io::duplex(256 * 1024);
    let task = tokio::spawn(async move {
        let (read, write) = tokio::io::split(server_stream);
        crate::mcp::serve_mcp(server, read, write, check_on_start)
            .await
            .unwrap();
    });
    let (read, mut write) = tokio::io::split(client);
    let mut read = BufReader::new(read);
    send(&mut write, json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"esi-fixture","version":"1"}}})).await;
    assert_eq!(receive(&mut read).await["id"], 1);
    send(
        &mut write,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    (read, write, task)
}

async fn connections<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    read: &mut BufReader<R>,
    write: &mut W,
    id: u32,
) -> Vec<Value> {
    let listing = call_tool(
        read,
        write,
        id,
        "get_esi_connection",
        json!({"operation":"list"}),
    )
    .await;
    assert_eq!(listing["isError"], false, "{listing}");
    let data = &listing["structuredContent"];
    assert_eq!(data.as_object().unwrap().len(), 1);
    data["connections"].as_array().unwrap().clone()
}

fn listed(handle: &str, id: u64, name: &str) -> Value {
    json!({"character":{"id":id,"name":name},"server":"Tranquility",
           "connection":handle,"granted_scopes":provider::SCOPES})
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn listing_uses_live_handles_without_reading_or_refreshing_their_grants() {
    test_runtime().block_on(async {
        let provider = Arc::new(FakeEve::default());
        let esi = setup(12345, provider.clone());
        let (mut read, mut write, task) = mcp_fixture(esi.clone()).await;
        let connect = |id, name: &str, seconds| {
            let mut grant = grant("fixture-active-token", "fixture-original-refresh", seconds);
            grant.identity = Character {
                id,
                name: name.into(),
            };
            let AttemptStatus::Connected { connection, .. } = esi.store().unwrap().connect(grant)
            else {
                unreachable!()
            };
            listed(&connection, id, name)
        };

        assert!(connections(&mut read, &mut write, 2).await.is_empty());
        // The second account needs a refresh. It is still a selectable connection.
        let expired = connect(124, "Fixture Invalid Grant", 0);
        let pilot = connect(123, "Fixture Pilot", 600);
        let both = connections(&mut read, &mut write, 3).await;
        assert_eq!(both, [pilot.clone(), expired.clone()]);
        let no_selection = call_tool(
            &mut read,
            &mut write,
            4,
            "release_esi_connection",
            json!({}),
        )
        .await;
        assert_eq!(no_selection["isError"], true);
        assert_eq!(connections(&mut read, &mut write, 5).await, both);
        let released = call_tool(
            &mut read,
            &mut write,
            6,
            "release_esi_connection",
            json!({"connection":both[1]["connection"]}),
        )
        .await;
        assert_eq!(released["structuredContent"]["released"], true);
        let remaining = connections(&mut read, &mut write, 7).await;
        assert_eq!(remaining, std::slice::from_ref(&pilot));
        let skills = call_tool(
            &mut read,
            &mut write,
            8,
            "read_esi_character",
            json!({"connection":remaining[0]["connection"],"resource":"skills"}),
        )
        .await;
        assert_eq!(
            skills["structuredContent"]["data"]["skills"][0]["trained_skill_level"],
            4
        );
        let stale = call_tool(
            &mut read,
            &mut write,
            9,
            "read_esi_character",
            json!({"connection":both[1]["connection"],"resource":"skills"}),
        )
        .await;
        assert_eq!(stale["structuredContent"]["code"], "esi_unknown_handle");

        let duplicate = connect(123, "Fixture Pilot", 0);
        let mut expected = [pilot.clone(), duplicate.clone()];
        expected.sort_by_key(|row| row["connection"].as_str().unwrap().to_owned());
        assert_eq!(connections(&mut read, &mut write, 10).await, expected);
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 0);
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 0);
        provider.revoke.store(true, Ordering::SeqCst);
        let revoked = call_tool(
            &mut read,
            &mut write,
            11,
            "read_esi_character",
            json!({"connection":duplicate["connection"],"resource":"skills"}),
        )
        .await;
        assert_eq!(revoked["structuredContent"]["code"], "esi_reauth_required");
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
        assert_eq!(connections(&mut read, &mut write, 12).await, remaining);
        let other_session = setup(12346, Arc::new(FakeEve::default()));
        let (mut other_read, mut other_write, other_task) = mcp_fixture(other_session).await;
        assert!(
            connections(&mut other_read, &mut other_write, 2)
                .await
                .is_empty()
        );
        let foreign = call_tool(
            &mut other_read,
            &mut other_write,
            3,
            "release_esi_connection",
            json!({"connection":pilot["connection"]}),
        )
        .await;
        assert_eq!(foreign["structuredContent"]["code"], "esi_unknown_handle");
        assert_eq!(connections(&mut read, &mut write, 13).await, remaining);
        for row in &both {
            println!(
                "session_character: {}",
                json!({"character":row["character"],"server":row["server"],
                "granted_scopes":row["granted_scopes"],"retained":remaining.contains(row)})
            );
        }
        write.shutdown().await.unwrap();
        other_write.shutdown().await.unwrap();
        for task in [task, other_task] {
            tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .unwrap()
                .unwrap();
        }
    });
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn actual_mcp_dispatch_and_loopback_callback_read_synthetic_skills_and_fittings() {
    test_runtime().block_on(async {
        let listener = listen_loopback(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let provider = Arc::new(FakeEve {
            additional_fittings: &[
                SELECTED_VEXOR_FITTING,
                SELECTED_THANATOS_FITTING,
                SELECTED_THANATOS_CARGO_FITTING,
                SELECTED_THANATOS_EQUIPPED_FITTING,
            ],
            ..Default::default()
        });
        let esi = setup(port, provider.clone());
        tokio::spawn(http::serve(listener, browser::router(esi.clone())));
        let (mut read, mut write, task) = mcp_fixture(esi).await;

        let begin = call_tool(&mut read, &mut write, 2, "begin_esi_connection", json!({})).await;
        let begin = &begin["structuredContent"];
        let attempt = begin["attempt"].as_str().unwrap();
        let start = begin["sign_in_url"].as_str().unwrap();
        let http = crate::mcp::public_http::client_builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let start = reqwest::Url::parse(start).unwrap();
        assert_eq!(start.scheme(), "http");
        assert_eq!(start.host_str(), Some("127.0.0.1"));
        assert_eq!(start.port(), Some(port));
        assert!(start.path().starts_with("/esi/connect/"));
        assert_eq!(
            http.get(start.clone()).send().await.unwrap().status(),
            StatusCode::OK
        );
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 0);
        let consent = http
            .post(start)
            .header("origin", format!("http://127.0.0.1:{port}"))
            .send()
            .await
            .unwrap();
        assert_eq!(consent.status(), StatusCode::SEE_OTHER);
        let location =
            reqwest::Url::parse(consent.headers()["location"].to_str().unwrap()).unwrap();
        assert_eq!(location.host_str(), Some("login.eveonline.com"));
        *provider.expected_challenge.lock().unwrap() = Some(
            location
                .query_pairs()
                .find(|(name, _)| name == "code_challenge")
                .unwrap()
                .1
                .into_owned(),
        );
        let state = location
            .query_pairs()
            .find(|(name, _)| name == "state")
            .unwrap()
            .1;
        let callback = format!(
            "http://127.0.0.1:{port}{CALLBACK_PATH}?state={state}&code=test-authorization-code"
        );
        assert_eq!(
            http.head(&callback).send().await.unwrap().status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 0);
        let returned = http.get(&callback).send().await.unwrap();
        assert_eq!(returned.headers()["location"], "/esi/result/connected");
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 1);
        let status = call_tool(
            &mut read,
            &mut write,
            3,
            "get_esi_connection",
            json!({"attempt":attempt}),
        )
        .await;
        let status = &status["structuredContent"];
        assert_eq!(status["character"]["id"], 123);
        assert_eq!(status["granted_scopes"], json!(provider::SCOPES));
        let rows = connections(&mut read, &mut write, 101).await;
        assert_eq!(
            rows,
            [listed(
                status["connection"].as_str().unwrap(),
                123,
                "Fixture Pilot"
            )]
        );
        let connection = rows[0]["connection"].as_str().unwrap();
        let skills = call_tool(
            &mut read,
            &mut write,
            4,
            "read_esi_character",
            json!({"connection":connection,"resource":"skills"}),
        )
        .await;
        assert_eq!(
            skills["structuredContent"],
            json!({
                "resource": "skills",
                "data": {
                    "skills": [{
                        "skill_id": 3319,
                        "active_skill_level": 3,
                        "trained_skill_level": 4,
                        "skillpoints_in_skill": 48000
                    }],
                    "total_sp": 48000,
                    "unallocated_sp": 1
                }
            })
        );
        let fits = call_tool(
            &mut read,
            &mut write,
            5,
            "read_esi_character",
            json!({"connection":connection,"resource":"fittings"}),
        )
        .await;
        let expected: Vec<Value> = std::iter::once(SELECTED_FITTING)
            .chain(provider.additional_fittings.iter().copied())
            .map(|raw| serde_json::from_str(raw).unwrap())
            .collect();
        let fitting_data = fits["structuredContent"]["data"].as_array().unwrap();
        assert_eq!(fitting_data, &expected);
        let fitting = fitting_data
            .iter()
            .find(|fitting| fitting["fitting_id"] == 17)
            .unwrap();
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
        let raw = fitting.to_string();
        let imported = call_tool(
            &mut read,
            &mut write,
            6,
            "derive_fit",
            json!({
                "operation": "import", "format": "esi", "inputs": [raw],
            }),
        )
        .await;
        let result = &imported["structuredContent"];
        let entry = &result["inputs"][0];
        assert_eq!(entry["outcome"], "accepted", "{entry}");
        let warnings = entry["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0]["code"], "esi_named_cargo_preserved");
        assert_eq!(warnings[0]["field"], "inputs[0].items");
        let revision = &entry["revision"];
        assert_eq!(revision["source"], json!({"kind":"esi","bytes":raw.len()}));
        assert_eq!(revision["ship_type_id"], 602);
        assert_eq!(revision["title"], fitting["name"]);
        assert!(fitting["description"].as_str().unwrap().contains('\n'));
        assert_eq!(revision["notes"], fitting["description"]);
        assert_eq!(revision["racks"]["low"][0]["type_id"], 2046);
        assert_eq!(revision["racks"]["med"][0]["type_id"], 439);
        let high: Vec<_> = revision["racks"]["high"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["type_id"].as_u64())
            .collect();
        assert_eq!(high, [499, 10629, 499]);
        assert_eq!(
            revision["cargo"],
            json!([
                {"type_id":210,"quantity":40},
                {"type_id":499,"quantity":7},
            ])
        );
        let vexor = fitting_data
            .iter()
            .find(|fitting| fitting["fitting_id"] == 62601)
            .unwrap();
        let raw = vexor.to_string();
        let imported_vexor = call_tool(
            &mut read,
            &mut write,
            7,
            "derive_fit",
            json!({
                "operation": "import", "format": "esi", "inputs": [raw],
            }),
        )
        .await;
        let vexor_result = &imported_vexor["structuredContent"];
        let entry = &vexor_result["inputs"][0];
        assert_eq!(entry["outcome"], "accepted", "{entry}");
        let warnings = entry["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 2);
        assert_eq!(warnings[0]["code"], "esi_named_cargo_preserved");
        assert_eq!(warnings[1]["code"], "esi_named_drone_bay_preserved");
        assert!(
            warnings
                .iter()
                .all(|warning| warning["field"] == "inputs[0].items")
        );
        let revision = &entry["revision"];
        assert_eq!(revision["source"], json!({"kind":"esi","bytes":raw.len()}));
        assert_eq!(revision["ship_type_id"], 626);
        assert_eq!(revision["title"], vexor["name"]);
        assert!(vexor["description"].as_str().unwrap().contains('\n'));
        assert_eq!(revision["notes"], vexor["description"]);
        assert_eq!(revision["racks"]["low"][0]["type_id"], 2046);
        assert_eq!(revision["racks"]["med"][0]["type_id"], 12056);
        assert_eq!(revision["racks"]["high"][0]["type_id"], 567);
        assert_eq!(revision["racks"]["high"][0]["charge_type_id"], Value::Null);
        assert_eq!(
            revision["cargo"],
            json!([
                {"type_id":230,"quantity":200},
                {"type_id":2454,"quantity":2},
            ])
        );
        assert_eq!(
            revision["drones"],
            json!([
                {"type_id":2454,"quantity":5,"active_quantity":0},
            ])
        );
        send(
            &mut write,
            json!({"jsonrpc":"2.0","id":8,"method":"tools/list","params":{}}),
        )
        .await;
        let discovery = receive(&mut read).await;
        assert_eq!(discovery["id"], 8);
        let tools = discovery["result"]["tools"].as_array().unwrap();
        let describe = |name| {
            tools.iter().find(|tool| tool["name"] == name).unwrap()["description"]
                .as_str()
                .unwrap()
        };
        let read_instruction = describe("read_esi_character");
        for text in [
            "serialize one entry",
            "derive_fit",
            "Cargo",
            "esi_named_cargo_preserved",
            "DroneBay",
            "esi_named_drone_bay_preserved",
            "FighterBay",
            "esi_named_fighter_bay_preserved",
        ] {
            assert!(
                read_instruction.contains(text),
                "Missing {text} in the fitting read instructions"
            );
        }
        let import_instruction = describe("derive_fit");
        let example = import_instruction.split_once("For ESI use ").unwrap().1;
        let example = serde_json::Deserializer::from_str(example)
            .into_iter::<Value>()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(example["operation"], "import");
        assert_eq!(example["format"], "esi");
        let example: Value = serde_json::from_str(example["inputs"][0].as_str().unwrap()).unwrap();
        assert!(
            example["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["flag"] == "Cargo")
        );
        assert!(import_instruction.contains("esi_named_cargo_preserved"));
        assert!(import_instruction.contains("esi_fighter_quantity_preserved"));
        let forgotten = call_tool(
            &mut read,
            &mut write,
            9,
            "release_workspace",
            json!({
                "workspace": result["workspace"],
            }),
        )
        .await;
        assert_eq!(forgotten["structuredContent"]["released_revisions"], 1);
        let forgotten = call_tool(
            &mut read,
            &mut write,
            10,
            "release_workspace",
            json!({
                "workspace": vexor_result["workspace"],
            }),
        )
        .await;
        assert_eq!(forgotten["structuredContent"]["released_revisions"], 1);
        verify_selected_thanatos_fittings(&mut read, &mut write, fitting_data).await;
        let released = call_tool(
            &mut read,
            &mut write,
            15,
            "release_esi_connection",
            json!({"connection":connection}),
        )
        .await;
        assert_eq!(released["structuredContent"]["released"], true);
        let after = call_tool(
            &mut read,
            &mut write,
            16,
            "read_esi_character",
            json!({"connection":connection,"resource":"skills"}),
        )
        .await;
        assert_eq!(after["structuredContent"]["code"], "esi_unknown_handle");
        assert!(connections(&mut read, &mut write, 102).await.is_empty());
        write.shutdown().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
    });
}

async fn verify_selected_thanatos_fittings<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    read: &mut BufReader<R>,
    write: &mut W,
    fitting_data: &[Value],
) {
    let select = |id| {
        fitting_data
            .iter()
            .find(|fitting| fitting["fitting_id"] == id)
            .unwrap()
    };
    let bay_only = select(2391101_u64);
    let mixed = select(2391102_u64);
    let equipped = select(2391103_u64);
    let mut full = bay_only.clone();
    full["items"][0]["flag"] = json!(158);
    full["items"][0]["quantity"] = json!(6);
    let mut unsupported = mixed.clone();
    unsupported["items"][1]["flag"] = json!("DroneBay");
    let raw = [bay_only, mixed, &full, &unsupported, equipped].map(Value::to_string);
    let result = call_tool(
        read,
        write,
        11,
        "derive_fit",
        json!({"operation":"import","format":"esi","inputs":raw}),
    )
    .await;
    let result = &result["structuredContent"];
    let workspace = &result["workspace"];
    let entries = result["inputs"].as_array().unwrap();
    for (index, (entry, quantity)) in entries.iter().zip([3, 3, 6]).enumerate() {
        assert_eq!(entry["outcome"], "accepted", "{entry}");
        let revision = &entry["revision"];
        assert_eq!(revision["ship_type_id"], 23911);
        assert_eq!(
            revision["source"],
            json!({"kind":"esi","bytes":raw[index].len()})
        );
        assert_eq!(
            revision["fighters"],
            json!([{"type_id":23059,"quantity":quantity,"active":true,"active_effect_ids":[6431,6465]}])
        );
    }
    assert_eq!(
        entries[0]["warnings"][0]["code"],
        "esi_named_fighter_bay_preserved"
    );
    assert_eq!(
        entries[0]["warnings"][0]["field"],
        "inputs[0].items[0].flag"
    );
    assert!(entries[0]["revision"].get("cargo").is_none());
    assert_eq!(entries[1]["revision"]["title"], mixed["name"]);
    assert_eq!(
        entries[1]["revision"]["cargo"],
        json!([{"type_id":23059,"quantity":2}])
    );
    assert_eq!(
        entries[1]["warnings"][0]["code"],
        "esi_named_cargo_preserved"
    );
    assert_eq!(
        entries[1]["warnings"][0]["field"],
        "inputs[1].items[1].flag"
    );
    assert_eq!(
        entries[1]["warnings"][1]["code"],
        "esi_named_fighter_bay_preserved"
    );
    assert_eq!(entries[3]["outcome"], "rejected");
    assert_eq!(entries[3]["issue"]["code"], "unsupported_esi_flag");
    assert_eq!(entries[3]["issue"]["field"], "inputs[3].items[1].flag");

    // Equal cargo volumes cannot detect a swapped squadron or spare type. Check both
    // holds on the actual provider record, plus the compacted low slot and its notes.
    assert_eq!(entries[4]["outcome"], "accepted", "{}", entries[4]);
    let amplified = &entries[4]["revision"];
    assert_eq!(amplified["notes"], equipped["description"]);
    assert_eq!(amplified["title"], equipped["name"]);
    assert_eq!(
        amplified["fighters"],
        json!([{"type_id":40558,"quantity":3,"active":true,"active_effect_ids":[6431,6465]}])
    );
    assert_eq!(amplified["cargo"], json!([{"type_id":83583,"quantity":2}]));
    assert_eq!(amplified["racks"]["low"][0]["type_id"], 4405);
    assert_eq!(amplified["racks"]["low"][0]["state"], "online");
    assert!(amplified["racks"]["low"][5].is_null());
    let mixed_revision = &entries[1]["revision"];
    let base = &mixed_revision["id"];
    let stowed = call_tool(
        read,
        write,
        12,
        "derive_fit",
        json!({"operation":"edit","workspace":workspace,"base":base,
               "edits":[{"edit":"set_fighter_active","stack_index":0,"active":false}]}),
    )
    .await;
    let stowed = &stowed["structuredContent"]["revision"];
    assert_eq!(stowed["parent"], *base);
    assert_eq!(stowed["source"], mixed_revision["source"]);
    assert_eq!(stowed["cargo"], mixed_revision["cargo"]);
    assert_eq!(stowed["fighters"][0]["active"], false);
    assert_eq!(stowed["fighters"][0]["quantity"], 3);
    let candidates = [
        (&entries[0]["revision"]["id"], 5),
        (base, 5),
        (&entries[2]["revision"]["id"], 5),
        (&stowed["id"], 5),
        (base, 0),
        (&amplified["id"], 5),
    ]
    .map(|(revision, level)| {
        json!({"workspace":workspace,"revision":revision,
               "pilot":{"default_skill_level":level,"skill_levels":{}}})
    });
    let evaluated = call_tool(
        read,
        write,
        13,
        "evaluate_fits",
        json!({"candidates":candidates}),
    )
    .await;
    let variants = &evaluated["structuredContent"]["variants"];
    assert_eq!(variants[5]["outcome"], "complete", "{}", variants[5]);
    assert_eq!(variants[5]["source"]["revision"], amplified["id"]);
    assert_eq!(variants[5]["metrics"]["modules"][0]["type_id"], 4405);
    assert_eq!(
        variants[5]["metrics"]["fighter_squadrons"][0]["type_id"],
        40558
    );
    assert_eq!(variants[4]["outcome"], "failed");
    assert_eq!(variants[4]["issue"]["code"], "unsupported_fighter");
    assert_eq!(
        variants[4]["issue"]["field"],
        "scenario.pilot.default_skill_level"
    );
    for (index, (bay, cargo, launched)) in [
        (3000.0, 0.0, 1.0),
        (3000.0, 2000.0, 1.0),
        (6000.0, 0.0, 1.0),
        (3000.0, 2000.0, 0.0),
    ]
    .into_iter()
    .enumerate()
    {
        let variant = &variants[index];
        assert_eq!(variant["outcome"], "complete", "{variant}");
        assert_eq!(variant["source"]["revision"], candidates[index]["revision"]);
        let resources = &variant["metrics"]["resources"];
        assert_eq!(resources["cargo_m3"], json!([cargo, 2800.0]));
        assert_eq!(resources["fighter_bay_m3"], json!([bay, 93750.0]));
        assert_eq!(resources["fighter_tubes"], json!([launched, 4.0]));
        assert_eq!(resources["f_light_slots"], json!([launched, 3.0]));
    }
    for metric in ["paper_dps", "paper_volley_hp"] {
        let total = |index: usize| {
            variants[index]["metrics"][metric]["total"]
                .as_f64()
                .unwrap()
        };
        assert!(total(0) > 0.0 && total(2) > total(0));
        assert_eq!(
            variants[0]["metrics"][metric],
            variants[1]["metrics"][metric]
        );
        assert_eq!(total(3), 0.0);
        assert!(total(5) > total(1));
    }
    assert_eq!(
        variants[1]["metrics"]["fighter_squadrons"][0]["effective_active_effect_ids"],
        json!([6431, 6465])
    );
    assert_eq!(
        variants[3]["metrics"]["fighter_squadrons"][0]["effective_active_effect_ids"],
        json!([])
    );

    let released = call_tool(
        read,
        write,
        14,
        "release_workspace",
        json!({"workspace":workspace}),
    )
    .await;
    assert_eq!(released["structuredContent"]["released_revisions"], 5);
}

mod startup;

#[cfg(target_os = "linux")]
pub(super) fn require_disposable_bus() {
    assert_eq!(
        std::env::var("RUFA_TEST_SECRET_STORE").as_deref(),
        Ok("isolated")
    );
    let root = std::path::PathBuf::from(std::env::var_os("RUFA_TEST_STORE_DIRECTORY").unwrap());
    assert_eq!(std::env::var_os("HOME").as_deref(), Some(root.as_os_str()));
    assert_eq!(
        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
        Some(root.as_os_str())
    );
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("rufa-test-")
    );
    assert!(root.join("rufa-synthetic-only").is_file());
}

mod development_vault {
    use std::{
        fs,
        path::{Path, PathBuf},
        process::Command,
    };

    use super::*;

    const CALLBACK: &str = "http://127.0.0.1:12345/esi/callback";
    const CLIENT: &str = "fixture-client";
    const SLOT: &str = "fixture-slot";
    const TEST_DIRECTORY: &str = "RUFA_E2E_SYNTHETIC_VAULT_DIRECTORY";
    const TEST_PHASE: &str = "RUFA_E2E_SYNTHETIC_VAULT_PHASE";
    const TEST_NAME: &str = "mcp::esi::tests::development_vault::child_process";

    fn vault(path: &Path) -> vault::Vault {
        vault::Vault::open_directory(path, CLIENT, CALLBACK, SLOT).unwrap()
    }

    pub(super) fn service(path: &Path, provider: Arc<FakeEve>) -> Arc<Esi> {
        let esi = Arc::try_unwrap(setup(12345, provider)).ok().unwrap();
        let registration = Registration {
            client_id: CLIENT.into(),
            redirect_uri: CALLBACK.into(),
            allow_fitting_writes: false,
        };
        Arc::new(Esi {
            remembered: Some(remembered::Remembered::in_directory(
                &registration,
                SLOT,
                path,
            )),
            ..esi
        })
    }

    pub(super) struct DisposableDirectory(pub(super) PathBuf);

    impl DisposableDirectory {
        pub(super) fn new() -> Self {
            let path = std::env::temp_dir().join(format!("rufa-synthetic-esi-{}", Uuid::new_v4()));
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let mut builder = builder;
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                assert_eq!(
                    std::env::var("RUFA_TEST_SECRET_STORE").as_deref(),
                    Ok("isolated"),
                    "Run the remembered tests with an isolated Secret Service or Keychain."
                );
                builder.mode(0o700);
            }
            builder.create(&path).unwrap();
            fs::write(path.join("rufa-synthetic-only"), []).unwrap();
            Self(path)
        }
    }

    impl Drop for DisposableDirectory {
        fn drop(&mut self) {
            if self.0.join("rufa-synthetic-only").is_file() {
                for entry in fs::read_dir(&self.0).into_iter().flatten().flatten() {
                    let _ = fs::remove_file(entry.path());
                }
                let _ = fs::remove_dir(&self.0);
            }
        }
    }

    pub(super) async fn consent(esi: &Esi) -> String {
        let begin = esi.begin().unwrap();
        let state = browser_start(esi, &begin);
        assert!(
            esi.callback(&state, ConsentCallback::Code("test-authorization-code"))
                .await
                .unwrap()
        );
        connected(esi.status(&begin.attempt, false).unwrap())
    }

    pub(super) fn connected(status: AttemptStatus) -> String {
        let AttemptStatus::Connected {
            connection,
            character,
            ..
        } = status
        else {
            panic!("expected a connected handle");
        };
        assert_eq!(character.id, 123);
        connection
    }

    pub(super) async fn read(esi: &Esi, connection: String) -> Result<ReadResult, Issue> {
        esi.read(ReadRequest {
            connection,
            resource: ReadResource::Fittings,
        })
        .await
    }

    pub(super) fn expect_issue<T>(result: Result<T, Issue>, expected: &str) {
        assert_eq!(result.err().expect("expected an ESI issue").code, expected);
    }

    #[test]
    #[cfg_attr(unix, ignore = "requires an isolated native secret store")]
    fn forget_queued_during_exchange_prevents_a_late_grant_from_being_saved() {
        test_runtime().block_on(async {
            let dir = DisposableDirectory::new();
            let provider = Arc::new(FakeEve::default());
            provider.pause_exchange.store(true, Ordering::SeqCst);
            let esi = service(&dir.0, provider.clone());
            let begin = esi.begin().unwrap();
            let state = browser_start(&esi, &begin);
            let callback = tokio::spawn({
                let esi = esi.clone();
                async move {
                    esi.callback(&state, ConsentCallback::Code("test-authorization-code"))
                        .await
                }
            });
            provider.exchange_started.notified().await;
            // Queue forget first on the slot mutex, then let the exchange finish.
            let operation = esi.lock_remembered().await;
            let forget = tokio::spawn({
                let esi = esi.clone();
                async move { esi.forget().await }
            });
            tokio::task::yield_now().await;
            provider.finish_exchange.notify_one();
            tokio::task::yield_now().await;
            assert!(!callback.is_finished());
            drop(operation);
            forget.await.unwrap().unwrap();
            assert!(!callback.await.unwrap().unwrap());
            let reopened = service(&dir.0, provider);
            expect_issue(reopened.resume().await, "esi_remembered_grant_missing");
        });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn missing_secret_service_never_falls_back_to_a_plaintext_grant() {
        let path = std::env::temp_dir().join(format!("rufa-headless-{}", Uuid::new_v4()));
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        fs::write(path.join("rufa-synthetic-only"), []).unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST_NAME])
            .env(TEST_DIRECTORY, &path)
            .env(TEST_PHASE, "headless")
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}/missing", path.display()),
            )
            .output()
            .unwrap();
        assert!(
            child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
            "{child:?}"
        );
        for entry in fs::read_dir(&path).unwrap() {
            assert_eq!(entry.unwrap().metadata().unwrap().len(), 0);
        }
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    #[cfg_attr(unix, ignore = "requires an isolated native secret store")]
    fn remembered_grant_rotates_across_processes_and_forget_survives_restart() {
        let directory = DisposableDirectory::new();
        let binary = std::env::current_exe().unwrap();
        let exclusive = vault(&directory.0);
        let busy = Command::new(&binary)
            .args(["--exact", TEST_NAME])
            .env(TEST_DIRECTORY, &directory.0)
            .env(TEST_PHASE, "busy")
            .output()
            .unwrap();
        assert!(
            busy.status.success() && String::from_utf8_lossy(&busy.stdout).contains("1 passed")
        );
        drop(exclusive);
        for phase in ["connect", "resume", "confirm-forgotten"] {
            let output = Command::new(&binary)
                .args(["--exact", TEST_NAME])
                .env(TEST_DIRECTORY, &directory.0)
                .env(TEST_PHASE, phase)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{phase}: {}",
                String::from_utf8_lossy(&output.stdout)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        }
    }

    #[test]
    fn child_process() {
        let (Some(path), Ok(phase)) = (std::env::var_os(TEST_DIRECTORY), std::env::var(TEST_PHASE))
        else {
            return;
        };
        let path = PathBuf::from(path);
        assert!(path.starts_with(std::env::temp_dir()));
        assert!(path.join("rufa-synthetic-only").is_file());
        if phase == "busy" {
            assert!(vault::Vault::open_directory(&path, CLIENT, CALLBACK, SLOT).is_err());
            return;
        }
        #[cfg(unix)]
        if matches!(phase.as_str(), "stalled" | "locked") {
            test_runtime().block_on(async {
                let esi = service(&path, Arc::new(FakeEve::default()));
                let task = esi.start_check().unwrap();
                if phase == "stalled" {
                    // The test bus accepts but never replies. The single
                    // executor must stay available to list local state.
                    tokio::time::sleep(Duration::from_millis(75)).await;
                    assert!(matches!(
                        esi.store().unwrap().startup,
                        Some(remembered::Startup::Checking)
                    ));
                }
                tokio::time::timeout(Duration::from_secs(5), task)
                    .await
                    .unwrap()
                    .unwrap();
                assert!(matches!(
                    esi.store().unwrap().startup,
                    Some(remembered::Startup::TemporarilyUnavailable)
                ));
                assert!(esi.store().unwrap().connections.is_empty());
            });
            return;
        }
        #[cfg(target_os = "linux")]
        if phase == "headless" {
            let stored = vault(&path);
            expect_issue(stored.load(), "esi_vault_unavailable");
            expect_issue(stored.write(123, "synthetic"), "esi_vault_unavailable");
            test_runtime().block_on(async {
                let session = setup(12345, Arc::new(FakeEve::default()));
                consent(&session).await;
            });
            return;
        }
        if let Some(operation) = phase.strip_prefix("isolation-") {
            let stored = vault(&path);
            match operation {
                "write" => {
                    assert!(!stored.exists().unwrap());
                    stored.write(123, "synthetic-release-token").unwrap();
                }
                "development" => {
                    assert!(!stored.exists().unwrap());
                    stored.write(124, "synthetic-dev-token").unwrap();
                    assert!(stored.clear().unwrap());
                }
                "verify" => {
                    assert_eq!(stored.load().unwrap().unwrap().character_id, 123);
                    assert!(stored.clear().unwrap());
                }
                _ => panic!("invalid isolation phase"),
            }
            return;
        }
        test_runtime().block_on(async {
            let provider = Arc::new(FakeEve::default());
            let esi = service(&path, provider.clone());
            match phase.as_str() {
                "connect" => {
                    let denied = esi.begin().unwrap();
                    let state = browser_start(&esi, &denied);
                    assert!(!esi.callback(&state, ConsentCallback::Denied).await.unwrap());
                    expect_issue(esi.resume().await, "esi_remembered_grant_missing");
                    let handle = consent(&esi).await;
                    read(&esi, handle.clone()).await.unwrap();
                    esi.release(&handle).await.unwrap();
                    fs::write(path.join("synthetic-handle"), handle).unwrap();
                }
                "resume" => {
                    // This fresh provider expects the already rotated synthetic grant.
                    provider.refreshes.store(1, Ordering::SeqCst);
                    let old = fs::read_to_string(path.join("synthetic-handle")).unwrap();
                    expect_issue(read(&esi, old.clone()).await, "esi_unknown_handle");
                    expect_issue(esi.begin(), "esi_remembered_grant_exists");
                    let session = || {
                        serde_json::to_value(
                            esi.query(ConnectionQuery::Session {
                                operation: SessionOperation::List,
                            })
                            .unwrap(),
                        )
                        .unwrap()
                    };
                    assert_eq!(session(), json!({"connections":[]}));
                    let current = connected(esi.resume().await.unwrap());
                    assert_ne!(current, old);
                    assert_eq!(
                        session(),
                        json!({"connections":[listed(&current, 123, "Fixture Pilot")]})
                    );
                    read(&esi, current.clone()).await.unwrap();
                    assert_eq!(provider.exchanges.load(Ordering::SeqCst), 0);
                    assert_eq!(provider.refreshes.load(Ordering::SeqCst), 2);
                    assert_eq!(
                        serde_json::to_value(esi.forget().await.unwrap()).unwrap(),
                        json!({"forgotten": true})
                    );
                    assert_eq!(session(), json!({"connections":[]}));
                    expect_issue(read(&esi, current).await, "esi_unknown_handle");
                }
                "confirm-forgotten" => {
                    expect_issue(esi.resume().await, "esi_remembered_grant_missing");
                    assert_eq!(provider.refreshes.load(Ordering::SeqCst), 0);
                }
                _ => panic!("unknown test phase"),
            }
        });
    }

    #[test]
    #[cfg_attr(unix, ignore = "requires an isolated native secret store")]
    fn removing_or_replacing_the_saved_grant_stops_an_active_refresh_before_dispatch() {
        let directory = DisposableDirectory::new();
        test_runtime().block_on(async {
            let provider = Arc::new(FakeEve::default());
            let esi = service(&directory.0, provider.clone());
            let handle = consent(&esi).await;
            let remembered = esi.remembered.as_ref().unwrap();
            assert!(remembered.clear().unwrap());
            expect_issue(read(&esi, handle).await, "esi_reauth_required");
            assert_eq!(provider.refreshes.load(Ordering::SeqCst), 0);

            // A different character's replacement must survive the stale read.
            drop(esi);
            let esi = service(&directory.0, provider.clone());
            let handle = consent(&esi).await;
            let mut other = grant("other-access", "other-refresh", 2);
            other.identity.id = 456;
            let remembered = esi.remembered.as_ref().unwrap();
            remembered.clear().unwrap();
            remembered.save(&other).unwrap();
            expect_issue(read(&esi, handle).await, "esi_reauth_required");
            assert_eq!(provider.refreshes.load(Ordering::SeqCst), 0);
            drop(esi);
            let saved = vault(&directory.0);
            assert_eq!(saved.load().unwrap().unwrap().character_id, 456);
            assert!(saved.clear().unwrap());
        });
    }

    #[test]
    #[cfg_attr(unix, ignore = "requires an isolated native secret store")]
    fn idle_and_failed_operations_release_the_slot_but_active_grants_keep_it() {
        test_runtime().block_on(async {
            let dir = DisposableDirectory::new();
            let provider = Arc::new(FakeEve::default());
            let first = service(&dir.0, provider.clone());
            let second = service(&dir.0, provider.clone());
            let available = || vault::Vault::open_directory(&dir.0, CLIENT, CALLBACK, SLOT).is_ok();
            assert!(available());
            let handle = consent(&first).await;
            assert!(!available());
            expect_issue(second.resume().await, "esi_vault_unavailable");
            first.release(&handle).await.unwrap();
            assert!(available());
            provider.fail_discovery.store(true, Ordering::SeqCst);
            first.start_check().unwrap().await.unwrap();
            assert!(available());
            assert!(second.resume().await.is_err());
            assert!(available());
            provider.fail_discovery.store(false, Ordering::SeqCst);
            let handle = connected(second.resume().await.unwrap());
            assert!(!available());
            second.release(&handle).await.unwrap();
            assert!(available());
            first.forget().await.unwrap();
            assert!(available());
        });
    }

    #[test]
    #[cfg_attr(unix, ignore = "requires an isolated native secret store")]
    fn revoked_or_interrupted_dispatched_refresh_cannot_be_resumed() {
        let directory = DisposableDirectory::new();
        test_runtime().block_on(async {
            let provider = Arc::new(FakeEve::default());
            let esi = service(&directory.0, provider.clone());
            let handle = consent(&esi).await;
            esi.release(&handle).await.unwrap();
            provider
                .pause_refresh_discovery
                .store(true, Ordering::SeqCst);
            let resume = tokio::spawn({
                let esi = esi.clone();
                async move { esi.resume().await }
            });
            provider.refresh_discovery_started.notified().await;
            expect_issue(esi.resume().await, "esi_busy");
            resume.abort();
            assert!(resume.await.is_err());
            drop(vault(&directory.0));
            provider
                .pause_refresh_discovery
                .store(false, Ordering::SeqCst);
            provider.pause_refresh.store(true, Ordering::SeqCst);

            let resume = tokio::spawn({
                let esi = esi.clone();
                async move { esi.resume().await }
            });
            provider.refresh_started.notified().await;
            resume.abort();
            assert!(resume.await.is_err());
            drop(vault(&directory.0));
            expect_issue(esi.resume().await, "esi_remembered_grant_missing");

            provider.pause_refresh.store(false, Ordering::SeqCst);
            provider.refreshes.store(0, Ordering::SeqCst);
            provider.revoke.store(true, Ordering::SeqCst);
            let handle = consent(&esi).await;
            expect_issue(read(&esi, handle).await, "esi_reauth_required");
            expect_issue(esi.resume().await, "esi_remembered_grant_missing");
        });
    }

    #[test]
    #[cfg_attr(unix, ignore = "requires an isolated native secret store")]
    fn slot_exclusivity_is_bound_to_registration_and_os_protection() {
        let directory = DisposableDirectory::new();
        let opened = vault(&directory.0);
        assert!(vault::Vault::open_directory(&directory.0, CLIENT, CALLBACK, SLOT).is_err());
        let token = format!("synthetic-token-{}", Uuid::new_v4());
        opened.write(123, &token).unwrap();
        // A grant added independently during provider discovery must survive
        // a late response from an earlier sign-in or rotation.
        let unavailable = opened.write(456, "do-not-replace").unwrap_err();
        assert_eq!(unavailable.code, "esi_vault_unavailable");
        assert!(
            unavailable
                .detail
                .contains("restart with --esi-session-only")
        );
        assert_eq!(
            opened.load().unwrap().unwrap().refresh_token.as_str(),
            token
        );

        let different =
            vault::Vault::open_directory(&directory.0, CLIENT, CALLBACK, "other-slot").unwrap();
        assert!(!different.exists().unwrap());
        different.write(123, "already-present").unwrap();
        let competing = remembered::Remembered::new(different);
        let failed = competing
            .save(&grant("unused", "late-response", 60))
            .unwrap_err();
        assert_eq!(failed.code, "esi_vault_save_failed");
        assert!(failed.detail.contains("restart with --esi-session-only"));
        assert!(competing.clear().unwrap());
        let different =
            vault::Vault::open_directory(&directory.0, "other-client", CALLBACK, SLOT).unwrap();
        assert!(!different.exists().unwrap());

        let different = vault::Vault::open_directory(
            &directory.0,
            CLIENT,
            "http://127.0.0.1:23456/esi/callback",
            SLOT,
        )
        .unwrap();
        assert!(!different.exists().unwrap());
        assert_eq!(
            opened.load().unwrap().unwrap().refresh_token.as_str(),
            token
        );
        #[cfg(unix)]
        for entry in fs::read_dir(&directory.0).unwrap() {
            let path = entry.unwrap().path();
            assert!(
                fs::read(&path).unwrap().is_empty(),
                "unexpected plaintext file"
            );
        }
        #[cfg(windows)]
        {
            let protected: Vec<_> = fs::read_dir(&directory.0)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| {
                    path.extension()
                        .is_some_and(|extension| extension == "dpapi")
                })
                .collect();
            assert_eq!(protected.len(), 1);
            let protected = &protected[0];
            assert!(
                !fs::read(protected)
                    .unwrap()
                    .windows(token.len())
                    .any(|bytes| bytes == token.as_bytes())
            );
            fs::write(protected, b"malformed synthetic credential").unwrap();
            assert!(opened.load().is_err());
        }
        assert!(opened.clear().unwrap());
        assert!(opened.load().unwrap().is_none());
    }

    async fn authorize_write(
        esi: &Esi,
        push: &push::PushManager,
        review_url: &str,
        selected: Vec<usize>,
    ) -> (push::UrlToken, push::HandoffResponse) {
        use sha2::{Digest, Sha256};

        let token = push_tests::url_token_from(review_url);
        let secret = random_secret().unwrap();
        let auth = esi
            .push_authorize(
                token,
                push::AuthorizeRequest {
                    form_token: push
                        .selection_page(token)
                        .unwrap()
                        .unwrap()
                        .authorize_form_token,
                    secret_digest: Sha256::digest(secret.as_bytes()).into(),
                    channel: random_secret().unwrap(),
                    selected_indices: selected,
                },
            )
            .unwrap();
        let oauth_state = auth
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let Some(push::PushCallbackOutcome::Ready { receipt, .. }) = esi
            .push_callback(&oauth_state, &ConsentCallback::Code("write-code"))
            .await
        else {
            panic!("expected ready handoff");
        };
        let handoff = esi.push_handoff(token, &secret, &receipt).unwrap();
        (token, handoff)
    }

    #[test]
    #[cfg_attr(unix, ignore = "requires an isolated native secret store")]
    fn forget_stops_active_push_review_without_deleting_earlier_creations() {
        struct ForgetMatrixProvider {
            clock: Arc<push_tests::ManualClock>,
            pause_post_index: Mutex<Option<usize>>,
            post_replies: Mutex<std::collections::VecDeque<Result<u64, PostFittingError>>>,
            post_started: tokio::sync::Notify,
            finish_post: tokio::sync::Notify,
            post_count: AtomicUsize,
        }
        impl EsiProvider for ForgetMatrixProvider {
            fn exchange<'a>(&'a self, code: &'a str, _: &'a str) -> Reply<'a, Grant> {
                let code = code.to_owned();
                Box::pin(async move {
                    if code == "write-code" {
                        let now = push::Clock::now(self.clock.as_ref());
                        return Ok(Grant {
                            scope: ScopeSet::WriteOnly,
                            identity: Character {
                                id: 123,
                                name: "Fixture Pilot".into(),
                            },
                            access_token: Zeroizing::new("write-token".into()),
                            refresh_token: None,
                            expires_at: now + Duration::from_secs(600),
                        });
                    }
                    Ok(grant("read-access", "read-refresh", 600))
                })
            }
            fn refresh<'a>(
                &'a self,
                _: &'a str,
                before_dispatch: &'a mut provider::BeforeRefresh<'a>,
            ) -> Reply<'a, Grant> {
                Box::pin(async move {
                    before_dispatch()?;
                    Ok(grant("read-access", "read-refresh-2", 600))
                })
            }
            fn read<'a>(&'a self, _: u64, _: &'a str, _: ReadResource) -> Reply<'a, ReadResult> {
                unreachable!()
            }
            fn post_fitting<'a>(
                &'a self,
                _: u64,
                _: &'a str,
                _: &'a str,
            ) -> Pin<Box<dyn Future<Output = Result<u64, PostFittingError>> + Send + 'a>>
            {
                let idx = self.post_count.fetch_add(1, Ordering::SeqCst);
                let pause = self
                    .pause_post_index
                    .lock()
                    .unwrap()
                    .is_some_and(|p| p == idx);
                let reply = self
                    .post_replies
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(Ok(900 + idx as u64));
                Box::pin(async move {
                    if pause {
                        self.post_started.notify_one();
                        self.finish_post.notified().await;
                    }
                    reply
                })
            }
            fn delete_fitting<'a>(&'a self, _: u64, _: &'a str, _: u64) -> Reply<'a, ()> {
                panic!("push mode must never delete")
            }
        }

        let directory = DisposableDirectory::new();
        let clock = push_tests::ManualClock::new();
        test_runtime().block_on(async {
            let provider = Arc::new(ForgetMatrixProvider {
                clock: clock.clone(),
                pause_post_index: Mutex::new(None),
                post_replies: Mutex::new(std::collections::VecDeque::new()),
                post_started: tokio::sync::Notify::new(),
                finish_post: tokio::sync::Notify::new(),
                post_count: AtomicUsize::new(0),
            });
            let mut esi = Esi::new(CLIENT.into(), CALLBACK.into(), 12345, provider.clone());
            esi.remembered = Some(remembered::Remembered::new(vault(&directory.0)));
            let push = Arc::new(push::PushManager::with_clock(
                PushConfig::default(),
                clock.clone(),
            ));
            esi.push = Some(push.clone());
            let esi = Arc::new(esi);
            let make_sample =
                |rev: u64| push_tests::sample_prepared(1, rev, &format!("K{rev}"), rev, "");

            // 1. Forget BEFORE approval: closes with zero sends.
            let handle = consent(&esi).await;
            let conn_id = Uuid::parse_str(&handle).unwrap();
            let preview = esi
                .prepare_push_review_with(
                    &push,
                    push::PrepareTarget {
                        origin_connection_id: conn_id,
                        character: Character {
                            id: 123,
                            name: "Fixture Pilot".into(),
                        },
                        inputs: vec![push::PushFitInput {
                            workspace: 1,
                            revision: 1,
                            loaded_charges: false,
                            include_notes: false,
                        }],
                    },
                    &CancellationToken::new(),
                    |i| Ok(make_sample(i.revision)),
                    |_| true,
                )
                .unwrap();
            assert_eq!(push.list_active().unwrap().len(), 1);
            assert_eq!(
                serde_json::to_value(esi.forget().await.unwrap()).unwrap(),
                json!({"forgotten": true})
            );
            let status = push.status(&preview.review_id, 123).unwrap();
            assert_eq!(status.phase, push::ReviewPhase::Settled);
            assert_eq!(status.stop_reason, Some(push::StopReason::ConnectionClosed));
            assert!(status.stop_detail.is_some());
            assert!(push.list_active().unwrap().is_empty());
            assert_eq!(provider.post_count.load(Ordering::SeqCst), 0);

            // 2. Forget DURING request 2 of 3 + immediate reconnect: blocks new review until settlement,
            //    preserves ID 1, settles fit 2 once (outcome_unknown), never sends fit 3.
            let handle2 = consent(&esi).await;
            let conn_id2 = Uuid::parse_str(&handle2).unwrap();
            let p2 = esi
                .prepare_push_review_with(
                    &push,
                    push::PrepareTarget {
                        origin_connection_id: conn_id2,
                        character: Character {
                            id: 123,
                            name: "Fixture Pilot".into(),
                        },
                        inputs: (1..=3)
                            .map(|revision| push::PushFitInput {
                                workspace: 1,
                                revision,
                                loaded_charges: false,
                                include_notes: false,
                            })
                            .collect(),
                    },
                    &CancellationToken::new(),
                    |i| Ok(make_sample(i.revision)),
                    |_| true,
                )
                .unwrap();
            let (t2, handoff) = authorize_write(&esi, &push, &p2.review_url, vec![0, 1, 2]).await;
            *provider.pause_post_index.lock().unwrap() = Some(1);
            provider.post_replies.lock().unwrap().extend([
                Ok(201),
                Err(PostFittingError::unknown(fittings::unconfirmed())),
            ]);
            esi.push_approve(t2, &handoff.tab_secret, &handoff.approval_token, &[0, 1, 2])
                .unwrap();
            provider.post_started.notified().await;

            // Forget while fit 2 is in flight -> Stopping; status works with zero live handles.
            assert_eq!(
                serde_json::to_value(esi.forget().await.unwrap()).unwrap(),
                json!({"forgotten": true})
            );
            assert!(esi.store().unwrap().connections.is_empty());
            let stopping = push.status(&p2.review_id, 123).unwrap();
            assert_eq!(stopping.phase, push::ReviewPhase::Stopping);
            assert_eq!(stopping.current_entry, Some(2));

            // Reconnect immediately: new handle cannot start another review while Stopping.
            let reconnected = consent(&esi).await;
            let reconnected_id = Uuid::parse_str(&reconnected).unwrap();
            let blocked = esi
                .prepare_push_review_with(
                    &push,
                    push::PrepareTarget {
                        origin_connection_id: reconnected_id,
                        character: Character {
                            id: 123,
                            name: "Fixture Pilot".into(),
                        },
                        inputs: vec![push::PushFitInput {
                            workspace: 1,
                            revision: 9,
                            loaded_charges: false,
                            include_notes: false,
                        }],
                    },
                    &CancellationToken::new(),
                    |i| Ok(make_sample(i.revision)),
                    |_| true,
                )
                .expect_err("blocked while stopping");
            assert_eq!(blocked.code, "review_in_progress");
            assert!(blocked.detail.contains("(stopping)"));

            // Let fit 2 settle as outcome_unknown.
            provider.finish_post.notify_one();
            let mut settled = push.status(&p2.review_id, 123).unwrap();
            for _ in 0..100 {
                if settled.phase == push::ReviewPhase::Settled {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
                settled = push.status(&p2.review_id, 123).unwrap();
            }
            assert_eq!(settled.phase, push::ReviewPhase::Settled);
            assert_eq!(settled.fits[0].fitting_id, Some(201));
            assert_eq!(settled.fits[1].status, push::EntryStatus::OutcomeUnknown);
            assert_eq!(settled.fits[2].status, push::EntryStatus::NotSent);
            assert!(settled.needs_in_game_check);
            assert_eq!(provider.post_count.load(Ordering::SeqCst), 2);
            assert_eq!(settled.remaining_seconds, 300);

            // 3. Forget AFTER settlement + immediate reconnect: keeps exact original retention deadline
            //    and surviving in-game check.
            clock.advance(Duration::from_secs(100));
            assert_eq!(
                push.status(&p2.review_id, 123).unwrap().remaining_seconds,
                200
            );
            assert_eq!(
                serde_json::to_value(esi.forget().await.unwrap()).unwrap(),
                json!({"forgotten": true})
            );
            let _after_reconnect = consent(&esi).await;
            let after_forget = push.status(&p2.review_id, 123).unwrap();
            assert_eq!(after_forget.remaining_seconds, 200);
            assert!(after_forget.needs_in_game_check);
            clock.advance(Duration::from_secs(200));
            assert_eq!(
                push.status(&p2.review_id, 123).unwrap_err().code,
                "review_unavailable"
            );
        });
    }

    #[test]
    #[cfg_attr(unix, ignore = "requires an isolated native secret store")]
    fn remembered_slot_lifecycle_reads_and_reauth_under_push_mode() {
        use sha2::{Digest, Sha256};

        struct RememberedPushProvider {
            write_exchanges: AtomicUsize,
            read_refreshes: AtomicUsize,
            reads: AtomicUsize,
            posts: Mutex<Vec<String>>,
            pause_post_index: Mutex<Option<usize>>,
            post_started: tokio::sync::Notify,
            finish_post: tokio::sync::Notify,
            clock: Arc<push_tests::ManualClock>,
        }
        impl EsiProvider for RememberedPushProvider {
            fn exchange<'a>(&'a self, code: &'a str, _: &'a str) -> Reply<'a, Grant> {
                let code = code.to_owned();
                Box::pin(async move {
                    if code == "write-code" {
                        self.write_exchanges.fetch_add(1, Ordering::SeqCst);
                        let now = push::Clock::now(self.clock.as_ref());
                        return Ok(Grant {
                            scope: ScopeSet::WriteOnly,
                            identity: Character {
                                id: 123,
                                name: "Fixture Pilot".into(),
                            },
                            access_token: Zeroizing::new("write-only-token".into()),
                            refresh_token: Some(Zeroizing::new(
                                "write-refresh-must-be-discarded".into(),
                            )),
                            expires_at: now + Duration::from_secs(600),
                        });
                    }
                    assert_eq!(code, "read-code");
                    Ok(grant("read-access-0", "read-refresh-0", 2))
                })
            }

            fn refresh<'a>(
                &'a self,
                refresh_token: &'a str,
                before_dispatch: &'a mut provider::BeforeRefresh<'a>,
            ) -> Reply<'a, Grant> {
                assert_ne!(
                    refresh_token, "write-refresh-must-be-discarded",
                    "write grant must never refresh"
                );
                let n = self.read_refreshes.fetch_add(1, Ordering::SeqCst);
                let next_refresh = format!("read-refresh-{}", n + 1);
                Box::pin(async move {
                    before_dispatch()?;
                    Ok(grant("read-access-fresh", &next_refresh, 600))
                })
            }

            fn read<'a>(
                &'a self,
                id: u64,
                access: &'a str,
                resource: ReadResource,
            ) -> Reply<'a, ReadResult> {
                assert_eq!(id, 123);
                assert_ne!(access, "write-only-token");
                self.reads.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    Ok(match resource {
                        ReadResource::Skills => ReadResult::Skills(
                            serde_json::from_value(json!({
                                "skills":[{"skill_id":3319,"active_skill_level":3,"trained_skill_level":4,"skillpoints_in_skill":48000}],
                                "total_sp":48000,"unallocated_sp":0
                            }))
                            .unwrap(),
                        ),
                        ReadResource::Fittings => ReadResult::Fittings(vec![
                            serde_json::from_str(SELECTED_FITTING).unwrap(),
                        ]),
                        ReadResource::SecurityStatus => unreachable!(),
                    })
                })
            }

            fn post_fitting<'a>(
                &'a self,
                character_id: u64,
                access_token: &'a str,
                body: &'a str,
            ) -> Pin<Box<dyn Future<Output = Result<u64, PostFittingError>> + Send + 'a>>
            {
                assert_eq!(character_id, 123);
                assert_eq!(access_token, "write-only-token");
                let idx = {
                    let mut posts = self.posts.lock().unwrap();
                    posts.push(body.to_owned());
                    posts.len() - 1
                };
                let pause = self
                    .pause_post_index
                    .lock()
                    .unwrap()
                    .is_some_and(|p| p == idx);
                Box::pin(async move {
                    if pause {
                        self.post_started.notify_one();
                        self.finish_post.notified().await;
                    }
                    Ok(555 + idx as u64)
                })
            }

            fn delete_fitting<'a>(&'a self, _: u64, _: &'a str, _: u64) -> Reply<'a, ()> {
                panic!("push mode must never delete")
            }
        }

        let directory = DisposableDirectory::new();
        let clock = push_tests::ManualClock::new();
        let provider = Arc::new(RememberedPushProvider {
            write_exchanges: AtomicUsize::new(0),
            read_refreshes: AtomicUsize::new(0),
            reads: AtomicUsize::new(0),
            posts: Mutex::new(Vec::new()),
            pause_post_index: Mutex::new(None),
            post_started: tokio::sync::Notify::new(),
            finish_post: tokio::sync::Notify::new(),
            clock: clock.clone(),
        });

        let make_service_with = |provider: Arc<RememberedPushProvider>,
                                 clock: Arc<push_tests::ManualClock>,
                                 config: PushConfig| {
            let push = Arc::new(push::PushManager::with_clock(config, clock));
            let mut esi = Esi::new(CLIENT.into(), CALLBACK.into(), 12345, provider);
            esi.remembered = Some(remembered::Remembered::new(vault(&directory.0)));
            esi.push = Some(push.clone());
            (Arc::new(esi), push)
        };
        let make_service = |provider: Arc<RememberedPushProvider>,
                            clock: Arc<push_tests::ManualClock>| {
            make_service_with(provider, clock, PushConfig::default())
        };

        let sample = |rev: u64, name: &str| push_tests::sample_prepared(1, rev, name, rev, "");

        test_runtime().block_on(async {
            // 1. Initial read-only remembered sign-in, then restart with startup check + resume + reads.
            {
                let (esi, _) = make_service(provider.clone(), clock.clone());
                let begin = esi.begin().unwrap();
                let state = browser_start(&esi, &begin);
                assert!(
                    esi.callback(&state, ConsentCallback::Code("read-code"))
                        .await
                        .unwrap()
                );
                let _ = connected(esi.status(&begin.attempt, false).unwrap());
                assert_eq!(provider.write_exchanges.load(Ordering::SeqCst), 0);
            }

            // 2. Restarted session: startup check, resume, refresh, Skills & Fittings reads,
            //    preview and status make zero write authorization requests.
            {
                let (esi, push) = make_service(provider.clone(), clock.clone());
                esi.start_check().unwrap().await.unwrap();
                let handle = connected(esi.resume().await.unwrap());
                let conn_id = Uuid::parse_str(&handle).unwrap();
                assert!(matches!(
                    esi.read(ReadRequest {
                        connection: handle.clone(),
                        resource: ReadResource::Skills,
                    })
                    .await
                    .unwrap(),
                    ReadResult::Skills(_)
                ));
                assert!(matches!(
                    esi.read(ReadRequest {
                        connection: handle.clone(),
                        resource: ReadResource::Fittings,
                    })
                    .await
                    .unwrap(),
                    ReadResult::Fittings(_)
                ));
                assert_eq!(provider.write_exchanges.load(Ordering::SeqCst), 0);
                assert_eq!(provider.read_refreshes.load(Ordering::SeqCst), 1);

                // Push #1: success (discards write refresh token, leaves vault read-only).
                let p1 = esi
                    .prepare_push_review_with(
                        &push,
                        push::PrepareTarget {
                            origin_connection_id: conn_id,
                            character: Character {
                                id: 123,
                                name: "Fixture Pilot".into(),
                            },
                            inputs: vec![push::PushFitInput {
                                workspace: 1,
                                revision: 1,
                                loaded_charges: false,
                                include_notes: false,
                            }],
                        },
                        &CancellationToken::new(),
                        |_| Ok(sample(1, "Success")),
                        |_| true,
                    )
                    .unwrap();
                let _ = push.status(&p1.review_id, 123).unwrap();
                assert_eq!(provider.write_exchanges.load(Ordering::SeqCst), 0);
                let (t1, h1) = authorize_write(&esi, &push, &p1.review_url, vec![0]).await;
                esi.push_approve(t1, &h1.tab_secret, &h1.approval_token, &[0])
                    .unwrap();
                for _ in 0..200 {
                    if push.status(&p1.review_id, 123).unwrap().phase == push::ReviewPhase::Settled
                    {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
                assert_eq!(
                    push.status(&p1.review_id, 123).unwrap().stop_reason,
                    Some(push::StopReason::Completed)
                );
                assert_eq!(provider.posts.lock().unwrap().len(), 1);
                assert_eq!(provider.write_exchanges.load(Ordering::SeqCst), 1);

                // Push #2: denial.
                let p2 = esi
                    .prepare_push_review_with(
                        &push,
                        push::PrepareTarget {
                            origin_connection_id: conn_id,
                            character: Character {
                                id: 123,
                                name: "Fixture Pilot".into(),
                            },
                            inputs: vec![push::PushFitInput {
                                workspace: 1,
                                revision: 1,
                                loaded_charges: false,
                                include_notes: false,
                            }],
                        },
                        &CancellationToken::new(),
                        |_| Ok(sample(1, "Denied")),
                        |_| true,
                    )
                    .unwrap();
                let t2 = push_tests::url_token_from(&p2.review_url);
                let auth2 = esi
                    .push_authorize(
                        t2,
                        push::AuthorizeRequest {
                            form_token: push
                                .selection_page(t2)
                                .unwrap()
                                .unwrap()
                                .authorize_form_token,
                            secret_digest: Sha256::digest(b"s2").into(),
                            channel: random_secret().unwrap(),
                            selected_indices: vec![0],
                        },
                    )
                    .unwrap();
                let st2 = auth2
                    .query_pairs()
                    .find(|(k, _)| k == "state")
                    .unwrap()
                    .1
                    .into_owned();
                assert!(matches!(
                    esi.push_callback(&st2, &ConsentCallback::Denied).await,
                    Some(push::PushCallbackOutcome::Denied)
                ));
                assert_eq!(
                    push.status(&p2.review_id, 123).unwrap().stop_reason,
                    Some(push::StopReason::Denied)
                );

                // Push #3: review timeout.
                let p3 = esi
                    .prepare_push_review_with(
                        &push,
                        push::PrepareTarget {
                            origin_connection_id: conn_id,
                            character: Character {
                                id: 123,
                                name: "Fixture Pilot".into(),
                            },
                            inputs: vec![push::PushFitInput {
                                workspace: 1,
                                revision: 1,
                                loaded_charges: false,
                                include_notes: false,
                            }],
                        },
                        &CancellationToken::new(),
                        |_| Ok(sample(1, "Timeout")),
                        |_| true,
                    )
                    .unwrap();
                clock.advance(Duration::from_secs(300));
                assert_eq!(
                    push.status(&p3.review_id, 123).unwrap().stop_reason,
                    Some(push::StopReason::ReviewExpired)
                );
            }

            // 3. Interrupt BEFORE dispatch (at AwaitingApproval) and restart without replaying work.
            let pre_dispatch_id = {
                let (esi, push) = make_service(provider.clone(), clock.clone());
                let handle = connected(esi.resume().await.unwrap());
                let conn_id = Uuid::parse_str(&handle).unwrap();
                let p = esi
                    .prepare_push_review_with(
                        &push,
                        push::PrepareTarget {
                            origin_connection_id: conn_id,
                            character: Character {
                                id: 123,
                                name: "Fixture Pilot".into(),
                            },
                            inputs: vec![push::PushFitInput {
                                workspace: 1,
                                revision: 1,
                                loaded_charges: false,
                                include_notes: false,
                            }],
                        },
                        &CancellationToken::new(),
                        |_| Ok(sample(1, "InterruptedBeforeDispatch")),
                        |_| true,
                    )
                    .unwrap();
                let _ = authorize_write(&esi, &push, &p.review_url, vec![0]).await;
                assert_eq!(
                    push.status(&p.review_id, 123).unwrap().phase,
                    push::ReviewPhase::AwaitingApproval
                );
                p.review_id
            };
            {
                let (restarted, restarted_push) = make_service(provider.clone(), clock.clone());
                let old_err = restarted_push
                    .status(&pre_dispatch_id, 123)
                    .expect_err("old review unavailable after restart");
                assert_eq!(old_err.code, "review_unavailable");
                assert!(old_err.detail.contains("Check EVE"));
                assert_eq!(provider.posts.lock().unwrap().len(), 1);
                let _ = connected(restarted.resume().await.unwrap());
                assert_eq!(provider.posts.lock().unwrap().len(), 1);
            }
        });

        // 4. Interrupt AFTER dispatch (mid-request 2 of 3) by shutting down runtime and restarting.
        let during_dispatch_id = {
            let crash_rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            // Run with custom timeouts before restart so step 6 verifies restart without overrides
            // restores default 300 s / 300 s limits on the resumed read-only slot.
            let (esi, push) = make_service_with(
                provider.clone(),
                clock.clone(),
                PushConfig {
                    review_timeout: Duration::from_secs(1800),
                    push_timeout: Duration::from_secs(1200),
                },
            );
            let review_id = crash_rt.block_on(async {
                let handle = connected(esi.resume().await.unwrap());
                let conn_id = Uuid::parse_str(&handle).unwrap();
                let p = esi
                    .prepare_push_review_with(
                        &push,
                        push::PrepareTarget {
                            origin_connection_id: conn_id,
                            character: Character {
                                id: 123,
                                name: "Fixture Pilot".into(),
                            },
                            inputs: (1..=3)
                                .map(|revision| push::PushFitInput {
                                    workspace: 1,
                                    revision,
                                    loaded_charges: false,
                                    include_notes: false,
                                })
                                .collect(),
                        },
                        &CancellationToken::new(),
                        |i| Ok(sample(i.revision, &format!("MidCrash{}", i.revision))),
                        |_| true,
                    )
                    .unwrap();
                assert_eq!(p.review_timeout_seconds, 1800);
                assert_eq!(p.push_timeout_seconds, 1200);
                let (t, h) = authorize_write(&esi, &push, &p.review_url, vec![0, 1, 2]).await;
                // posts currently has 1 entry; fit 1 is index 1 (succeeds), fit 2 is index 2 (pauses).
                *provider.pause_post_index.lock().unwrap() = Some(2);
                esi.push_approve(t, &h.tab_secret, &h.approval_token, &[0, 1, 2])
                    .unwrap();
                provider.post_started.notified().await;
                p.review_id
            });
            drop(crash_rt);
            *provider.pause_post_index.lock().unwrap() = None;
            review_id
        };
        // Only fit 1 and in-flight fit 2 were attempted; fit 3 was never sent.
        assert_eq!(provider.posts.lock().unwrap().len(), 3);

        // 5. Inspect vault directly: zero write tokens stored; only rotated read refresh token remains.
        let stored = vault(&directory.0).load().unwrap().unwrap();
        assert_eq!(stored.character_id, 123);
        assert!(stored.refresh_token.starts_with("read-refresh-"));
        assert_ne!(
            stored.refresh_token.as_str(),
            "write-refresh-must-be-discarded"
        );

        // 6. Restart after mid-dispatch loss: old review is unavailable, zero replay happens,
        //    original read-only slot resumes and a second push requires fresh write authorization.
        test_runtime().block_on(async {
            let (restarted, restarted_push) = make_service(provider.clone(), clock.clone());
            assert_eq!(
                restarted_push
                    .status(&during_dispatch_id, 123)
                    .expect_err("interrupted review unavailable after restart")
                    .code,
                "review_unavailable"
            );
            restarted.start_check().unwrap().await.unwrap();
            let resumed = connected(restarted.resume().await.unwrap());
            assert_eq!(
                restarted.connection(&resumed).unwrap().scope,
                ScopeSet::Read
            );
            assert!(matches!(
                restarted
                    .read(ReadRequest {
                        connection: resumed.clone(),
                        resource: ReadResource::Skills,
                    })
                    .await
                    .unwrap(),
                ReadResult::Skills(_)
            ));
            let next_push = restarted
                .prepare_push_review_with(
                    &restarted_push,
                    push::PrepareTarget {
                        origin_connection_id: Uuid::parse_str(&resumed).unwrap(),
                        character: Character {
                            id: 123,
                            name: "Fixture Pilot".into(),
                        },
                        inputs: vec![push::PushFitInput {
                            workspace: 1,
                            revision: 1,
                            loaded_charges: false,
                            include_notes: false,
                        }],
                    },
                    &CancellationToken::new(),
                    |_| Ok(sample(1, "SecondPush")),
                    |_| true,
                )
                .unwrap();
            assert_eq!(next_push.phase, push::ReviewPhase::PendingSelection);
            assert_eq!(next_push.review_timeout_seconds, 300);
            assert_eq!(next_push.push_timeout_seconds, 300);
            // A successful read-token refresh during an active review must not restart the review clock.
            clock.advance(Duration::from_secs(100));
            assert_eq!(
                restarted_push
                    .status(&next_push.review_id, 123)
                    .unwrap()
                    .remaining_seconds,
                200
            );
            let refreshes_before = provider.read_refreshes.load(Ordering::SeqCst);
            restarted
                .connection(&resumed)
                .unwrap()
                .tokens
                .lock()
                .await
                .as_mut()
                .unwrap()
                .expires_at = Instant::now() - Duration::from_secs(1);
            assert!(matches!(
                restarted
                    .read(ReadRequest {
                        connection: resumed.clone(),
                        resource: ReadResource::Skills,
                    })
                    .await
                    .unwrap(),
                ReadResult::Skills(_)
            ));
            assert_eq!(
                provider.read_refreshes.load(Ordering::SeqCst),
                refreshes_before + 1
            );
            assert_eq!(
                restarted_push
                    .status(&next_push.review_id, 123)
                    .unwrap()
                    .remaining_seconds,
                200
            );
            assert_eq!(provider.posts.lock().unwrap().len(), 3);
            assert_eq!(provider.write_exchanges.load(Ordering::SeqCst), 3);
        });
    }
}
