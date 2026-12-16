//! Check the real ESI POST transport on loopback and the matching MCP confirmation lifecycle.

use super::*;
use axum::{Router, body::to_bytes, extract::Request, http::header};
use std::collections::VecDeque;

const TOOL: &str = "manage_esi_fittings";
const CREATED: &str = r#"{"fitting_id":17}"#;

#[derive(Default)]
struct Transport {
    replies: Mutex<VecDeque<(u16, &'static str)>>,
    requests: Mutex<Vec<Value>>,
    held: Notify,
}

impl Transport {
    async fn respond(&self, request: Request) -> (StatusCode, &'static str) {
        let path = request.uri().path_and_query().unwrap().as_str().to_owned();
        let content = request.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .to_owned();
        let authorized = request.headers()[header::AUTHORIZATION]
            == if path.contains("/123/") {
                "Bearer fixture-active-token"
            } else {
                "Bearer fixture-access-token"
            };
        let method = request.method().to_string();
        let bytes = to_bytes(request.into_body(), 65536).await.unwrap();
        let body = std::str::from_utf8(&bytes).unwrap();
        self.requests.lock().unwrap().push(json!({
            "path":path, "content_type":content, "method":method, "authorized":authorized, "body":body,
        }));
        let (status, reply) = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected POST");
        if status == 0 {
            self.held.notify_one();
            std::future::pending::<()>().await;
        }
        (StatusCode::from_u16(status).unwrap(), reply)
    }

    fn received(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

fn connect(esi: &Esi, id: u64, writes: bool) -> String {
    let mut grant = grant(
        if id == 123 {
            "fixture-active-token"
        } else {
            "fixture-access-token"
        },
        "",
        3600,
    );
    grant.fitting_writes = writes;
    grant.refresh_token = None;
    if id == 124 {
        grant.identity = Character {
            id,
            name: "Fixture Invalid Grant".into(),
        };
    }
    let AttemptStatus::Connected { connection, .. } = esi.store().unwrap().connect(grant) else {
        unreachable!()
    };
    connection
}

struct Session {
    read: BufReader<ReadHalf<DuplexStream>>,
    write: WriteHalf<DuplexStream>,
    next: u32,
}

impl Session {
    async fn call(&mut self, name: &str, args: Value) -> Value {
        self.next += 1;
        let result = call_tool(&mut self.read, &mut self.write, self.next, name, args).await;
        assert!(!result.is_null(), "{name}: protocol error");
        result
    }

    async fn fitting(&mut self, args: Value) -> Value {
        let result = self.call(TOOL, args).await;
        let data = &result["structuredContent"];
        assert!(data.is_object(), "{result}");
        assert_eq!(result["isError"], data.get("code").is_some(), "{data}");
        data.clone()
    }

    async fn selected(&mut self) -> (Value, Value, &'static str) {
        if let Some(directory) = std::env::var_os("RUFA_ESI_POST_PROFILE") {
            let directory = Path::new(&directory);
            assert!(directory.join("rufa-fixture-owner").is_file());
            // Only this pre-approved, credential-free Kestrel may enter a recorded run.
            use sha2::{Digest, Sha256};
            let seed = std::fs::read(directory.join("saveddata.db")).unwrap();
            assert_eq!(
                format!("{:x}", Sha256::digest(&seed)),
                "5097fd34b765b895c7ba9da5d0d1f272cb875c25b2f18b203f2da607a3ef842e"
            );
            let attached = self
                .call("attach_profile", json!({"save_directory":directory}))
                .await;
            let captured = self
                .call(
                    "capture_fit",
                    json!({
                        "profile":attached["structuredContent"]["profile"], "fit_id":1,
                    }),
                )
                .await;
            assert_eq!(captured["isError"], false, "{captured}");
            let selected = &captured["structuredContent"];
            return (
                selected["workspace"].clone(),
                selected["revision"]["id"].clone(),
                "saved_fit_1",
            );
        }
        let eft = concat!(
            "[Kestrel, Four missiles with active tank]\n\nBallistic Control System I\nDamage Control I\n\n",
            "1MN Afterburner I\nSmall Shield Booster I\nCap Recharger I\nSmall Shield Extender I\n\n",
            "Light Missile Launcher I, Scourge Light Missile\nLight Missile Launcher I, Scourge Light Missile\n",
            "Light Missile Launcher I, Scourge Light Missile\nLight Missile Launcher I, Scourge Light Missile\n"
        );
        let imported = self
            .call(
                "derive_fit",
                json!({"operation":"import","format":"eft","inputs":[eft]}),
            )
            .await;
        let result = &imported["structuredContent"];
        assert_eq!(result["inputs"][0]["outcome"], "accepted", "{result}");
        (
            result["workspace"].clone(),
            result["inputs"][0]["revision"]["id"].clone(),
            "eft",
        )
    }
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn selected_fitting_posts_once_to_the_authorized_character() {
    test_runtime().block_on(async {
        let transport = Arc::new(Transport::default());
        let router = Router::new().fallback({
            let transport = transport.clone();
            move |request: Request| {
                let transport = transport.clone();
                async move { transport.respond(request).await }
            }
        });
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let fixture = tokio::spawn(http::serve(listener, router));
        let uri = "http://127.0.0.1:34567/esi/callback";
        let provider = EveProvider::new("fixture-client".into(), uri.into())
            .unwrap()
            .with_esi_fixture(port);
        let mut service = Esi::new(
            "fixture-client".into(),
            uri.into(),
            34567,
            Arc::new(provider),
        );
        service.allow_fitting_writes = true;
        let service = Arc::new(service);
        let first = connect(&service, 123, true);
        let second = connect(&service, 124, true);
        let reader = connect(&service, 123, false);
        let other = connect(&service, 123, true);
        let (read, write, task) = mcp_fixture(service.clone()).await;
        let mut mcp = Session {
            read,
            write,
            next: 1,
        };
        let (workspace, revision, source) = mcp.selected().await;
        let list = mcp
            .call("get_esi_connection", json!({"operation":"list"}))
            .await;
        let all = list["structuredContent"]["connections"].as_array().unwrap();
        assert_eq!(all.len(), 4);
        for row in all {
            assert_eq!(
                row["granted_scopes"],
                json!(provider::scopes(row["connection"] != reader))
            );
        }
        let preview = |connection: &str, id: u64, loaded: bool| {
            json!({
                "action":"preview_post", "connection":connection, "character_id":id,
                "workspace":workspace, "revision":revision, "loaded_charges":loaded,
            })
        };
        let post = |connection: &str, id: u64, key: &Value| {
            json!({
                "action":"post","connection":connection,"character_id":id,"confirmation":key,
            })
        };
        let mut missing = preview(&first, 123, true);
        missing["revision"] = json!(999999);
        let no_fit = mcp.fitting(missing).await;
        assert_eq!(no_fit["code"], "unknown_revision");
        let unknown = mcp
            .fitting(preview(&Uuid::new_v4().to_string(), 123, true))
            .await;
        assert_eq!(unknown["code"], "esi_unknown_handle");
        let read_only = mcp.fitting(preview(&reader, 123, true)).await;
        assert_eq!(read_only["code"], "permission_denied");
        let wrong_character = mcp.fitting(preview(&first, 124, true)).await;
        assert_eq!(wrong_character["code"], "esi_character_mismatch");
        // A preserved zero-sized cargo row is useful for interchange, never a valid POST.
        let imported = mcp.call("derive_fit",
            json!({"operation":"import","format":"dna","inputs":["602:210;0::"]})).await;
        let item = &imported["structuredContent"];
        assert_eq!(item["inputs"][0]["outcome"], "accepted", "{item}");
        let mut empty = preview(&first, 123, false);
        empty["workspace"] = item["workspace"].clone();
        empty["revision"] = item["inputs"][0]["revision"]["id"].clone();
        let export = mcp.call("export_fit", json!({"workspace":empty["workspace"],"revision":empty["revision"],"format":"esi"})).await;
        let offline: Value = serde_json::from_str(export["structuredContent"]["text"].as_str().unwrap()).unwrap();
        assert_eq!(offline["items"], json!([{"flag":5,"quantity":0,"type_id":210}]));
        let invalid = mcp.fitting(empty).await;
        assert_eq!(invalid["code"], "invalid_fitting", "{invalid}");
        assert_eq!(transport.received(), 0);
        let mut results = Vec::new();
        for (case, id, loaded, status, response, problem) in [
            ("loaded", 123, true, 201, CREATED, ""),
            ("unloaded", 124, false, 201, CREATED, ""),
            ("alternate_loaded", 124, true, 201, CREATED, ""),
            (
                "forbidden",
                123,
                true,
                403,
                "private detail",
                "permission_denied",
            ),
            (
                "service_error",
                124,
                false,
                503,
                "private detail",
                "outcome_unknown",
            ),
            ("connection_error", 123, true, 0, "", "outcome_unknown"),
            (
                "unauthorized",
                124,
                true,
                401,
                "private detail",
                "esi_access_denied",
            ),
            ("missing_id", 123, true, 201, "{}", "outcome_unknown"),
            (
                "zero_id",
                124,
                true,
                201,
                r#"{"fitting_id":0}"#,
                "outcome_unknown",
            ),
            (
                "rate_limit",
                123,
                true,
                429,
                "private detail",
                "esi_rate_limited",
            ),
            (
                "bad_fit",
                124,
                true,
                400,
                "private detail",
                "esi_fitting_rejected",
            ),
            (
                "unconfirmed_status",
                123,
                true,
                200,
                CREATED,
                "outcome_unknown",
            ),
        ] {
            let handle = if id == 123 { &first } else { &second };
            let before = transport.received();
            let started = Instant::now();
            let selected = mcp.fitting(preview(handle, id, loaded)).await;
            let preview_us = started.elapsed().as_micros();
            assert_eq!(selected["status"], "preview", "{selected}");
            assert_eq!(selected["character"]["id"], id);
            assert_eq!(selected["loaded_charges"], loaded);
            assert_eq!(selected["workspace"], workspace);
            assert_eq!(selected["revision"], revision);
            let body: Value = serde_json::from_str(selected["body"].as_str().unwrap()).unwrap();
            assert_eq!(
                body["items"].as_array().unwrap().len(),
                if loaded { 11 } else { 10 }
            );
            assert_eq!(body["items"][0]["flag"], "LoSlot0");
            assert_eq!(body["items"][5]["flag"], "MedSlot3");
            assert_eq!(body["items"][9]["flag"], "HiSlot3");
            if loaded {
                assert_eq!(
                    body["items"][10],
                    json!({"flag":"Cargo","quantity":160,"type_id":210})
                );
            }
            let key = &selected["confirmation"];
            if case == "loaded" {
                assert_eq!(
                    mcp.fitting(post(&second, 124, key)).await["code"],
                    "esi_confirmation_unavailable"
                );
                assert_eq!(
                    mcp.fitting(post(&other, 123, key)).await["code"],
                    "esi_confirmation_unavailable"
                );
                assert_eq!(
                    mcp.fitting(post(&reader, 123, key)).await["code"],
                    "permission_denied"
                );
                assert_eq!(
                    mcp.fitting(post(&first, 124, key)).await["code"],
                    "esi_character_mismatch"
                );
                let mut altered = post(handle, id, key);
                altered["body"] = json!("different");
                assert_eq!(mcp.call(TOOL, altered).await["isError"], true);
            }
            assert_eq!(transport.received(), before);
            transport
                .replies
                .lock()
                .unwrap()
                .push_back((status, response));
            let started = Instant::now();
            let result = mcp.fitting(post(handle, id, key)).await;
            let post_us = started.elapsed().as_micros();
            assert_eq!(transport.received(), before + 1);
            let sent = transport.requests.lock().unwrap().last().unwrap().clone();
            assert_eq!(sent["method"], "POST");
            assert_eq!(sent["authorized"], true);
            assert_eq!(sent["content_type"], "application/json");
            assert_eq!(
                sent["path"],
                format!("/v2/characters/{id}/fittings/?datasource=tranquility")
            );
            assert_eq!(sent["body"], selected["body"]);
            if problem.is_empty() {
                assert_eq!(result["status"], "created");
                assert_eq!(result["fitting_id"], 17);
                assert_eq!(result["character"], selected["character"]);
                assert_eq!(result["workspace"], workspace);
                assert_eq!(result["revision"], revision);
                assert_eq!(result["loaded_charges"], loaded);
            } else {
                assert_eq!(result["code"], problem, "{case}");
                assert_eq!(result["retryable"], false);
                assert!(!result.to_string().contains("private detail"));
            }
            let started = Instant::now();
            assert_eq!(mcp.fitting(post(handle, id, key)).await, result);
            let recovery_us = started.elapsed().as_micros();
            assert_eq!(transport.received(), before + 1);
            if status == 0 {
                transport.held.notified().await;
            }
            results.push(
                json!({"case":case,"request":sent,"result":result,"http_status":status,
                "preview_us":preview_us,"post_us":post_us,"recovery_us":recovery_us}),
            );
        }
        // The server received this fitting, but no reply will reach the caller.
        let held = mcp.fitting(preview(&first, 123, true)).await;
        let confirm = post(&first, 123, &held["confirmation"]);
        let before = transport.received();
        transport.replies.lock().unwrap().push_back((0, ""));
        mcp.next += 1;
        let interrupted = mcp.next;
        send(
            &mut mcp.write,
            json!({"jsonrpc":"2.0","id":interrupted,"method":"tools/call",
            "params":{"name":TOOL,"arguments":confirm}}),
        )
        .await;
        tokio::time::timeout(Duration::from_secs(2), transport.held.notified())
            .await
            .unwrap();
        assert_eq!(mcp.fitting(confirm.clone()).await["code"], "esi_busy");
        send(
            &mut mcp.write,
            json!({"jsonrpc":"2.0","method":"notifications/cancelled",
            "params":{"requestId":interrupted,"reason":"stop waiting"}}),
        )
        .await;
        let recovered = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let data = mcp.fitting(confirm.clone()).await;
                if data["code"] != "esi_busy" {
                    break data;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(recovered["code"], "outcome_unknown");
        assert_eq!(recovered["retryable"], false);
        assert_eq!(transport.received(), before + 1);
        assert!(transport.replies.lock().unwrap().is_empty());
        let released = mcp
            .call("release_esi_connection", json!({"connection":first}))
            .await;
        assert_eq!(released["structuredContent"]["released"], true);
        assert_eq!(mcp.fitting(confirm).await["code"], "esi_unknown_handle");
        mcp.write.shutdown().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        fixture.abort();
        println!(
            "esi_post_mcp: {}",
            json!({"source":source,"requests":transport.received(),
            "no_fit":no_fit,"no_selection":unknown,"read_only":read_only,
            "wrong_character":wrong_character,"zero_stack":invalid,"cases":results,"interrupted":recovered})
        );
    });
}
