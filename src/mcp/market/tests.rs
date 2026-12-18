use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use rmcp::{RoleServer, ServiceExt, transport::async_rw::AsyncRwTransport};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream},
    sync::Notify,
};

use super::{transport::GetResponse, *};
use crate::mcp::Server;

struct Exchange {
    trace: Value,
    reply: Value,
}

#[derive(Default)]
struct Playback {
    exchanges: Mutex<VecDeque<Exchange>>,
    has_proxy: bool,
    hold_first: AtomicBool,
    entered: Notify,
    release: Notify,
    dropped: Notify,
}

struct DropSignal<'a>(&'a Notify);

impl Drop for DropSignal<'_> {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

impl Transport for Arc<Playback> {
    fn has_proxy(&self) -> Result<bool, ()> {
        Ok(self.has_proxy)
    }

    fn get<'a>(&'a self, request: &'a Request) -> GetResponse<'a> {
        Box::pin(async move {
            if self.hold_first.swap(false, Ordering::SeqCst) {
                let _drop = DropSignal(&self.dropped);
                self.entered.notify_one();
                self.release.notified().await;
            }
            let exchange = self
                .exchanges
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected provider GET");
            let mut params: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for (key, value) in &request.query {
                params.entry(key).or_default().push(value);
            }
            for values in params.values_mut() {
                values.sort_unstable();
            }
            let trace = exchange.trace;
            assert_eq!(json!(request.provider), trace["provider"]);
            assert_eq!(json!(request.scope), trace["scope"]);
            assert_eq!(request.url, trace["url"].as_str().unwrap());
            assert_eq!(json!(params), trace["params"]);
            let seconds = request.timeout.as_secs_f64();
            let expected = trace["timeout"].as_f64().unwrap();
            assert!(
                seconds <= expected + 0.001 && seconds > expected - 0.5,
                "{seconds} vs {expected}"
            );
            if exchange.reply[0] == "timeout" {
                Err(RequestFailure::Timeout)
            } else {
                Ok(Response {
                    status: exchange.reply[0].as_u64().unwrap() as u16,
                    body: exchange.reply[1].as_str().unwrap().as_bytes().to_vec(),
                })
            }
        })
    }
}

struct Session {
    wire: BufReader<DuplexStream>,
    server: tokio::task::JoinHandle<()>,
    next_id: u64,
}

impl Session {
    async fn start(preview: Arc<Preview>, playback: Arc<Playback>) -> Self {
        let server = Server {
            preview,
            tool_router: Server::tool_router(None, false),
            live: None,
            esi: None,
            dynamic_items: Arc::default(),
            market: Arc::new(MarketClient {
                transport: Box::new(playback),
                ..Default::default()
            }),
        };
        let (stream, served) = tokio::io::duplex(256 * 1024);
        let server = tokio::spawn(async move {
            let (read, write) = tokio::io::split(served);
            server
                .serve(AsyncRwTransport::<RoleServer, _, _>::new(read, write))
                .await
                .unwrap()
                .waiting()
                .await
                .unwrap();
        });
        let mut client = Self {
            wire: BufReader::new(stream),
            server,
            next_id: 1,
        };
        let result = client
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-03-26", "capabilities": {},
                    "clientInfo": {"name": "controlled-market", "version": "1"},
                }),
            )
            .await;
        assert!(result["serverInfo"].is_object());
        client
            .send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        client
    }

    async fn send(&mut self, message: Value) {
        let mut bytes = serde_json::to_vec(&message).unwrap();
        bytes.push(b'\n');
        self.wire.write_all(&bytes).await.unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await;
        self.read_result(id).await
    }

    async fn read_result(&mut self, id: u64) -> Value {
        let mut response = String::new();
        let size =
            tokio::time::timeout(Duration::from_secs(10), self.wire.read_line(&mut response))
                .await
                .unwrap()
                .unwrap();
        assert!(size != 0, "MCP server closed early");
        let result: Value = serde_json::from_str(&response).unwrap();
        assert_eq!(result["id"], id, "{result}");
        assert!(result["result"].is_object(), "{result}");
        result["result"].clone()
    }

    async fn call(&mut self, name: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name":name,"arguments":args}))
            .await["structuredContent"]
            .clone()
    }

    async fn close(mut self) {
        self.wire.shutdown().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), self.server)
            .await
            .unwrap()
            .unwrap();
    }
}

#[test]
#[ignore = "requires RUFA_EVE_DB"]
fn native_provider_fallback_obeys_committed_settings_and_proxy_refusal() {
    // Captured by tools.mcp.market_quotes --prepare on v2.71.0. Reuse
    // the real dispatcher, parser, provider requests and response playback.
    let root = std::env::temp_dir().join(format!("rufa-quotes-{}", uuid::Uuid::new_v4()));
    let profile = root.join("profile");
    let settings = profile.join("settings");
    fs::create_dir_all(&settings).unwrap();
    fs::write(profile.join("rufa-fixture-owner"), b"native-quote").unwrap();
    fs::write(settings.join("pyfaServiceFittingOptions"),
        b"\x80\x05\x954\0\0\0\0\0\0\0}\x94(\x8c\x0bpriceSource\x94\x8c\tevetycoon\x94\x8c\x0bpriceSystem\x94\x8c\x04Jita\x94u.").unwrap();
    fs::write(
        settings.join("pyfaServiceNetworkSettings"),
        b"\x80\x05\x95\x19\0\0\0\0\0\0\0}\x94(\x8c\x06access\x94K\x0f\x8c\x04mode\x94K\0u.",
    )
    .unwrap();
    rusqlite::Connection::open(profile.join("saveddata.db")).unwrap().execute_batch(
        "PRAGMA user_version=51;
         CREATE TABLE prices (typeID INTEGER NOT NULL, price FLOAT, time INTEGER NOT NULL, status INTEGER NOT NULL, PRIMARY KEY (typeID));
         INSERT INTO prices VALUES(499,42,1,2),(602,42,1,2);").unwrap();
    let root = root.canonicalize().unwrap();
    let db = PathBuf::from(std::env::var_os("RUFA_EVE_DB").unwrap());
    let mut case: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/market-fallback.json")).unwrap();
    case["profile"] = json!(profile);
    runtime().block_on(async {
        replay_case(&db, &root, &case).await;
        let refused = json!({"name":"proxy_refusal", "profile": profile, "type_ids":[602,499],
            "system_proxy":true, "error":"unsupported_market_proxy","trace":[],"replies":[]});
        replay_case(&db, &root, &refused).await;
    });
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "requires RUFA_EVE_DB and RUFA_MARKET_CASES from tools.mcp.market_quotes --prepare"]
fn market_stdio_resolves_the_pinned_pyfa_provider_requests() {
    replay_cases("RUFA_MARKET_CASES", 17);
}

#[test]
#[ignore = "requires RUFA_EVE_DB and RUFA_NETWORK_MARKET_CASES from tools.mcp.network_access --check"]
fn market_stdio_obeys_saved_pyfa_network_access() {
    replay_cases("RUFA_NETWORK_MARKET_CASES", 7);
}

fn replay_cases(fixture_variable: &str, count: usize) {
    runtime().block_on(async {
        let db = PathBuf::from(std::env::var_os("RUFA_EVE_DB").unwrap());
        let fixture = PathBuf::from(std::env::var_os(fixture_variable).unwrap());
        let cases: Vec<Value> = serde_json::from_slice(&fs::read(&fixture).unwrap()).unwrap();
        assert_eq!(cases.len(), count);
        let root = fs::canonicalize(fixture.parent().unwrap()).unwrap();
        for case in &cases {
            replay_case(&db, &root, case).await;
        }
    });
}

async fn replay_case(db: &Path, root: &Path, case: &Value) {
    let name = case["name"].as_str().unwrap();
    println!("Market provider fixture {name}");
    let profile = fs::canonicalize(case["profile"].as_str().unwrap()).unwrap();
    assert_eq!(profile.parent(), Some(root));
    assert!(profile.join("rufa-fixture-owner").is_file());
    let before = files(&profile);
    if let Some(expected_hash) = case["settings_sha256"].as_str() {
        assert_eq!(format!("{:x}", Sha256::digest(&before[2])), expected_hash);
    }
    let trace = case["trace"].as_array().unwrap();
    let replies = case["replies"].as_array().unwrap();
    assert_eq!(trace.len(), replies.len());
    let exchanges = trace
        .iter()
        .zip(replies)
        .map(|(trace, reply)| Exchange {
            trace: trace.clone(),
            reply: reply.clone(),
        })
        .collect();
    let playback = Arc::new(Playback {
        exchanges: Mutex::new(exchanges),
        has_proxy: case["system_proxy"] == true,
        hold_first: AtomicBool::new(
            name == "eve_partial_then_fuzzwork" || case.get("change").is_some(),
        ),
        ..Default::default()
    });
    let preview = Arc::new(Preview::open(db).unwrap());
    let mut session = Session::start(preview, playback.clone()).await;
    let id = session
        .call("attach_profile", json!({"save_directory": profile}))
        .await["profile"]
        .as_u64()
        .expect("expected attached Pyfa profile");
    let mut args = json!({"profile":id,"type_ids":case["type_ids"]});
    if let Some(purpose) = case.get("purpose") {
        args["purpose"] = purpose.clone();
    }
    if name == "eve_partial_then_fuzzwork" {
        cancel_first(&mut session, &playback, &args).await;
    }
    let result = if let Some(change) = case["change"].as_str() {
        change_profile(&mut session, &playback, &profile, &args, change).await
    } else {
        session.call("resolve_market_quotes", args).await
    };
    if let Some(error) = case["error"].as_str() {
        assert_eq!(result["code"], error, "{result}");
    } else {
        let expected = case["expected"].as_array().unwrap();
        let quotes = result["quotes"]
            .as_array()
            .unwrap_or_else(|| panic!("expected resolved quotes for {name}: {result}"));
        let rows = result["items"]
            .as_array()
            .expect("expected provider receipt rows");
        assert_eq!(rows.len(), expected.len());
        assert_eq!(quotes.len(), expected.len());
        assert_eq!(
            result["purpose"],
            case["purpose"].as_str().unwrap_or("ordinary")
        );
        for ((row, quote), expected) in rows.iter().zip(quotes).zip(expected) {
            assert_eq!(row["type_id"], expected["type_id"]);
            assert_eq!(quote["type_id"], expected["type_id"]);
            assert_eq!(quote["unit_isk"], expected["unit_isk"], "{name} {row}");
            assert_eq!(row["outcome"], expected["outcome"], "{name} {row}");
        }
        assert_eq!(
            result["attempts"].as_array().unwrap().len(),
            trace.len(),
            "{name}"
        );
        if let Some(expected_access) = case["provider_access"].as_str() {
            assert_eq!(result["provider_access"], expected_access, "{name}");
            println!(
                "{}",
                json!({"case":name, "settings_sha256":case["settings_sha256"], "quotes":result})
            );
        }
        if name == "eve_partial_then_fuzzwork" {
            assert_eq!(result["attempts"][1]["http_status"], 429);
            assert_eq!(result["attempts"][1]["issue"], "http_status");
        }
        replay_downstream(&mut session, id, case, &result).await;
    }
    assert!(
        playback.exchanges.lock().unwrap().is_empty(),
        "{name} did not consume every stock request"
    );
    assert_eq!(
        files(&profile),
        before,
        "{name} changed the persisted price cache or settings"
    );
    session.close().await;
}

async fn start_held(session: &mut Session, playback: &Playback, args: &Value) -> u64 {
    let id = session.next_id;
    session.next_id += 1;
    session
        .send(json!({
            "jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":"resolve_market_quotes","arguments":args},
        }))
        .await;
    tokio::time::timeout(Duration::from_secs(5), playback.entered.notified())
        .await
        .unwrap();
    id
}

async fn cancel_first(session: &mut Session, playback: &Playback, args: &Value) {
    let id = start_held(session, playback, args).await;
    session
        .send(json!({
            "jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id},
        }))
        .await;
    tokio::time::timeout(Duration::from_secs(5), playback.dropped.notified())
        .await
        .unwrap();
    session.request("ping", json!({})).await;
}

async fn change_profile(
    session: &mut Session,
    playback: &Playback,
    profile: &Path,
    args: &Value,
    change: &str,
) -> Value {
    let id = start_held(session, playback, args).await;
    match change {
        "disable_access" => {
            let name = "settings/pyfaServiceNetworkSettings";
            let settings = profile.join(name);
            let before = fs::read(&settings).unwrap();
            let disabled = profile.parent().unwrap().join("disabled").join(name);
            fs::copy(disabled, &settings).unwrap();
            playback.release.notify_one();
            let result = session.read_result(id).await["structuredContent"].clone();
            let retry = session.call("resolve_market_quotes", args.clone()).await;
            fs::write(settings, before).unwrap();
            assert_eq!(retry["provider_access"], "disabled", "{retry}");
            assert_eq!(retry["attempts"], json!([]), "{retry}");
            result
        }
        "replace_database" => {
            let database = profile.join("saveddata.db");
            let original = profile.join("original-saveddata.db");
            assert!(!original.exists());
            fs::rename(&database, &original).unwrap();
            fs::copy(&original, &database).unwrap();
            playback.release.notify_one();
            let result = session.read_result(id).await["structuredContent"].clone();
            fs::remove_file(&database).unwrap();
            fs::rename(original, database).unwrap();
            result
        }
        _ => panic!("unknown fixture mutation"),
    }
}

async fn replay_downstream(session: &mut Session, id: u64, case: &Value, result: &Value) {
    if let Some(estimate) = case.get("estimate") {
        let fixed = session
            .call(
                "estimate_fit_price",
                json!({
                    "profile":id, "fit_id":estimate["fit_id"], "quotes":result["quotes"],
                }),
            )
            .await;
        assert_eq!(fixed["total"]["known_isk"], estimate["total"], "{fixed}");
        assert_eq!(fixed["total"]["complete"], true, "{fixed}");
        let cached = session
            .call(
                "estimate_fit_price",
                json!({
                    "profile":id, "fit_id":estimate["fit_id"], "quote_source":"pyfa_cache",
                }),
            )
            .await;
        assert_eq!(
            cached["total"]["known_isk"].as_f64(),
            Some(84.0),
            "{cached}"
        );
    }
    if let Some(purchase) = case.get("purchase") {
        let plan = session
            .call(
                "plan_saved_fit_purchase",
                json!({
                    "profile":id, "fit_id":purchase["fit_id"], "quotes":result["quotes"],
                }),
            )
            .await;
        assert_eq!(plan["original"]["text"], purchase["original"], "{plan}");
        assert_eq!(plan["proposed"]["text"], purchase["proposed"], "{plan}");
    }
}

fn files(profile: &Path) -> [Vec<u8>; 3] {
    [
        "saveddata.db",
        "settings/pyfaServiceFittingOptions",
        "settings/pyfaServiceNetworkSettings",
    ]
    .map(|file| fs::read(profile.join(file)).unwrap())
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn market_deadline_drops_a_held_transport() {
    runtime().block_on(async {
        let playback = Arc::new(Playback {
            hold_first: AtomicBool::new(true),
            ..Default::default()
        });
        let request = Request::new(
            MarketProvider::Fuzzwork,
            vec![602],
            Hub::from_system(30000142),
            Duration::from_millis(50),
        );
        let response = get_response(&playback, &request, &CancellationToken::new())
            .await
            .unwrap();
        assert!(matches!(response, Err(RequestFailure::Timeout)));
        tokio::time::timeout(Duration::from_secs(1), playback.dropped.notified())
            .await
            .unwrap();
    });
}

#[test]
fn ceve_market_refuses_nested_type_rows() {
    let request = Request::new(
        MarketProvider::Serenity,
        vec![602],
        Hub::from_system(30000142),
        Duration::from_secs(2),
    );
    let response = Response {
        status: 200,
        body: b"<marketstat><type id='602'><type id='499'><sell><percentile>35</percentile></sell></type></type></marketstat>".to_vec(),
    };
    assert_eq!(
        providers::apply_response(&request, &response, |_, _| {
            panic!("nested type row was used as a quote")
        }),
        Err(RequestFailure::InvalidPayload)
    );
}
