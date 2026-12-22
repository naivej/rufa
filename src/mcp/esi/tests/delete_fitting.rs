//! Prove the actual selected ESI requests, resulting provider state and safe confirmation recovery.

use super::fitting_session::{Session, TOOL, connect};
use super::*;
use axum::{
    Router,
    body::to_bytes,
    extract::Request,
    http::header,
    response::{IntoResponse, Response},
};
use std::collections::BTreeMap;

fn fitting(id: u64, name: &str, rounds: u32) -> Value {
    json!({"fitting_id":id, "name":name,"description":"","ship_type_id":602,
        "items":[{"flag":"HiSlot0","type_id":499,"quantity":1},{"flag":"Cargo","type_id":210,"quantity":rounds}]})
}

struct Saved {
    rows: BTreeMap<u64, Vec<Value>>,
    calls: Vec<Value>,
    fail: Option<(u64, u16)>,
    get_status: u16,
    pages: Option<&'static str>,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            rows: BTreeMap::from([
                (
                    123,
                    vec![
                        fitting(31, "Lead", 31),
                        fitting(17, "Twin", 17),
                        fitting(23, "Twin", 23),
                    ],
                ),
                (124, vec![fitting(17, "Peer", 7), fitting(42, "Last", 42)]),
            ]),
            calls: vec![],
            fail: None,
            get_status: 200,
            pages: None,
        }
    }
}

impl Saved {
    fn surviving(&self) -> Value {
        let ids = |id| {
            self.rows[&id]
                .iter()
                .map(|r| r["fitting_id"].clone())
                .collect::<Vec<_>>()
        };
        json!({"123":ids(123),"124":ids(124)})
    }

    fn serve(&mut self, request: &Request) -> Option<Response> {
        let path = request.uri().path_and_query().unwrap().as_str();
        assert_eq!(request.uri().query(), Some("datasource=tranquility"));
        let pieces: Vec<_> = request.uri().path().split('/').collect();
        let id: u64 = pieces[3].parse().unwrap();
        assert_eq!(
            request.headers()[header::AUTHORIZATION],
            if id == 123 {
                "Bearer fixture-active-token"
            } else {
                "Bearer fixture-access-token"
            }
        );
        let rows = self.rows.get_mut(&id).unwrap();
        let method = request.method().as_str();
        let (key, status, row) = match method {
            "GET" => {
                assert_eq!(
                    path,
                    format!("/v2/characters/{id}/fittings/?datasource=tranquility")
                );
                (None, self.get_status, None)
            }
            "DELETE" => {
                let key: u64 = pieces[5].parse().unwrap();
                assert_eq!(
                    path,
                    format!("/v1/characters/{id}/fittings/{key}/?datasource=tranquility")
                );
                let index = rows.iter().position(|r| r["fitting_id"] == key);
                let row = index.map(|i| rows[i].clone());
                let status = if index.is_none() {
                    404
                } else {
                    self.fail
                        .filter(|(target, _)| *target == key)
                        .map_or(204, |(_, code)| code)
                };
                if status == 204 {
                    rows.remove(index.unwrap());
                }
                (Some(key), status, row)
            }
            other => panic!("unexpected method {other}"),
        };
        self.calls.push(
            json!({"path":path,"method":method,"character_id":id,"fitting_id":key,
            "http_status":(status!=0).then_some(status),"provider_row":row}),
        );
        if status == 0 {
            return None;
        }
        let body = match (method, status) {
            ("GET", 200 | 206) => serde_json::to_string(rows).unwrap(),
            ("DELETE", 204) => String::new(),
            _ => "private error".into(),
        };
        let mut response = (StatusCode::from_u16(status).unwrap(), body).into_response();
        if let Some(pages) = self.pages {
            response
                .headers_mut()
                .insert("x-pages", pages.parse().unwrap());
        }
        Some(response)
    }
}

#[derive(Default)]
struct Remote {
    saved: Mutex<Saved>,
    held: Notify,
}

impl Remote {
    fn router(self: &Arc<Self>) -> Router {
        let remote = self.clone();
        Router::new().fallback(move |request: Request| {
            let remote = remote.clone();
            async move {
                let reply = remote.saved.lock().unwrap().serve(&request);
                assert!(to_bytes(request.into_body(), 64).await.unwrap().is_empty());
                if let Some(reply) = reply {
                    return reply;
                }
                remote.held.notify_one();
                std::future::pending::<Response>().await
            }
        })
    }
}

fn select(handle: &str, id: u64, key: Option<u64>) -> Value {
    if let Some(key) = key {
        json!({"action":"preview_delete","connection":handle,"character_id":id,"fitting_id":key})
    } else {
        json!({"action":"preview_delete_all","connection":handle,"character_id":id})
    }
}

fn confirm(selection: &Value, preview: &Value) -> Value {
    let mut result = selection.clone();
    result["action"] = json!(if preview["all"] == true {
        "delete_all"
    } else {
        "delete"
    });
    result["confirmation"] = preview["confirmation"].clone();
    result
}

async fn release(session: &mut Session, handle: &str) {
    let result = session
        .call("release_esi_connection", json!({"connection":handle}))
        .await;
    assert_eq!(result["structuredContent"]["released"], true);
}

async fn read(session: &mut Session, handle: &str) -> Value {
    let result = session
        .call(
            "read_esi_character",
            json!({"connection":handle,"resource":"fittings"}),
        )
        .await;
    result["structuredContent"].clone()
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn deletion_preserves_the_reviewed_character_and_reports_the_exact_stop_point() {
    test_runtime().block_on(async {
        let remote = Arc::new(Remote::default());
        let (mut session, service) = Session::start(remote.router()).await;
        let reader = connect(&service, 123, false);
        let peer = connect(&service, 124, true);
        let other = connect(&service, 123, true);
        let read_only = session.fitting(select(&reader, 123, None)).await;
        assert_eq!(read_only["code"], "permission_denied");
        assert_eq!(
            session.fitting(select(&peer, 123, Some(17))).await["code"],
            "esi_character_mismatch"
        );
        assert_eq!(
            session.fitting(select(&peer, 124, Some(0))).await["code"],
            "invalid_input"
        );
        assert!(remote.saved.lock().unwrap().calls.is_empty());
        let mut cases = Vec::new();
        for (label, key, failure) in [
            ("selected", Some(17), None),
            ("all", None, None),
            ("partial", None, Some((17, 503))),
            ("cancel_one", Some(17), None),
            ("cancel_all", None, None),
            ("changed", Some(17), None),
            ("missing", Some(17), None),
            ("expanded", None, None),
            ("quantity", Some(17), None),
            ("reordered", None, None),
            ("forbidden", Some(17), Some((17, 403))),
            ("failed_all", None, Some((31, 503))),
            ("refused", Some(17), Some((17, 404))),
            ("limited", None, Some((17, 429))),
            ("disconnected", Some(17), Some((17, 0))),
            ("unexpected", None, Some((17, 200))),
        ] {
            *remote.saved.lock().unwrap() = Saved {
                fail: failure,
                ..Saved::default()
            };
            let first = connect(&service, 123, true);
            let selection = select(&first, 123, key);
            let start = Instant::now();
            let preview = session.fitting(selection.clone()).await;
            let preview_us = start.elapsed().as_micros();
            assert_eq!(preview["status"], "delete_preview", "{preview}");
            assert_eq!(preview["character"]["id"], 123);
            assert_eq!(preview["all"], key.is_none());
            let request = confirm(&selection, &preview);
            assert_eq!(remote.saved.lock().unwrap().calls.len(), 1);
            if label == "selected" {
                for (handle, id, code) in [
                    (&first, 124, "esi_character_mismatch"),
                    (&peer, 124, "esi_confirmation_unavailable"),
                    (&reader, 123, "permission_denied"),
                    (&other, 123, "esi_confirmation_unavailable"),
                ] {
                    let mut wrong = request.clone();
                    wrong["connection"] = json!(handle);
                    wrong["character_id"] = json!(id);
                    assert_eq!(session.fitting(wrong).await["code"], code);
                }
                let mut wrong = request.clone();
                wrong["fitting_id"] = json!(23);
                assert_eq!(
                    session.fitting(wrong).await["code"],
                    "esi_confirmation_mismatch"
                );
                for action in ["post", "delete_all"] {
                    let args = json!({"connection":first,"character_id":123,"action":action,
                        "confirmation":preview["confirmation"]});
                    assert_eq!(
                        session.fitting(args).await["code"],
                        "esi_confirmation_mismatch"
                    );
                }
                assert_eq!(remote.saved.lock().unwrap().calls.len(), 1);
            }
            {
                let mut saved = remote.saved.lock().unwrap();
                let rows = saved.rows.get_mut(&123).unwrap();
                match label {
                    "changed" => rows[1] = fitting(17, "Revised", 18),
                    "missing" => {
                        rows.remove(1);
                    }
                    "quantity" => rows[1]["items"][1]["quantity"] = json!(18),
                    "reordered" => rows.swap(0, 2),
                    "expanded" => rows.push(fitting(52, "New", 52)),
                    _ => {}
                }
            }
            let cancel = json!({"action":"cancel_preview","connection":first,"character_id":123,
                "confirmation":preview["confirmation"]});
            if label.starts_with("cancel") {
                assert_eq!(session.fitting(cancel.clone()).await["status"], "cancelled");
            }
            let start = Instant::now();
            let result = session.fitting(request.clone()).await;
            let delete_us = start.elapsed().as_micros();
            let count = remote.saved.lock().unwrap().calls.len();
            let start = Instant::now();
            assert_eq!(session.fitting(request).await, result);
            let recovery_us = start.elapsed().as_micros();
            assert_eq!(remote.saved.lock().unwrap().calls.len(), count);
            if failure.is_some() {
                assert_eq!(result["status"], "delete_stopped", "{result}");
                assert!(!result.to_string().contains("private error"));
                if label == "partial" {
                    assert_eq!(result["deleted"], json!([31]));
                    assert_eq!(result["unconfirmed"], 17);
                    assert_eq!(result["unattempted"], json!([23]));
                }
            } else if label.starts_with("cancel") {
                assert_eq!(result["code"], "esi_confirmation_unavailable");
                assert_eq!(count, 1);
            } else if matches!(
                label,
                "changed" | "missing" | "expanded" | "quantity" | "reordered"
            ) {
                assert_eq!(result["code"], "esi_fittings_changed");
                assert_eq!(session.fitting(cancel).await["code"], "esi_preview_closed");
                assert_eq!(count, 2);
            } else {
                assert_eq!(result["status"], "deleted");
                assert_eq!(
                    result["deleted"],
                    if key.is_some() {
                        json!([17])
                    } else {
                        json!([31, 17, 23])
                    }
                );
                assert_eq!(session.fitting(cancel).await["code"], "esi_preview_closed");
            }
            let (calls, surviving) = {
                let saved = remote.saved.lock().unwrap();
                (saved.calls.clone(), saved.surviving())
            };
            if label == "disconnected" {
                remote.held.notified().await;
            }
            let remaining = read(&mut session, &first).await;
            let alternate = read(&mut session, &peer).await;
            assert_eq!(alternate["data"][0], fitting(17, "Peer", 7), "{alternate}");
            let ids: Vec<_> = remaining["data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| &r["fitting_id"])
                .collect();
            assert_eq!(json!(ids), surviving["123"]);
            cases.push(
                json!({"case":label,"selection":preview["fittings"],"result":result,
                "calls":calls,"surviving":surviving,"preview_us":preview_us,"delete_us":delete_us,
                "recovery_us":recovery_us,"alternate":alternate["data"]}),
            );
            release(&mut session, &first).await;
        }
        session.stop().await;
        println!(
            "esi_delete_mcp: {}",
            json!({"cases":cases,"read_only":read_only})
        );
    });
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn identical_names_and_overlapping_ids_never_delete_another_characters_fitting() {
    test_runtime().block_on(async {
        let remote = Arc::new(Remote::default());
        let (mut session, service) = Session::start(remote.router()).await;
        for (id, peer) in [(123, 124), (124, 123)] {
            for rotation in 0..3 {
                for key in [17, 23, 31] {
                    let mut saved = Saved::default();
                    for (owner, rows) in &mut saved.rows {
                        *rows = [17, 23, 31]
                            .map(|i| fitting(i, "Identical", *owner as u32))
                            .to_vec();
                        rows.rotate_left(rotation);
                    }
                    let mut expected = saved.rows.clone();
                    expected
                        .get_mut(&id)
                        .unwrap()
                        .retain(|row| row["fitting_id"] != key);
                    *remote.saved.lock().unwrap() = saved;

                    let handle = connect(&service, id, true);
                    let selection = select(&handle, id, Some(key));
                    let preview = session.fitting(selection.clone()).await;
                    assert_eq!(preview["character"]["id"], id);
                    let request = confirm(&selection, &preview);
                    let mut wrong = request.clone();
                    wrong["character_id"] = json!(peer);
                    assert_eq!(
                        session.fitting(wrong).await["code"],
                        "esi_character_mismatch"
                    );
                    assert_eq!(session.fitting(request).await["deleted"], json!([key]));
                    {
                        let provider = remote.saved.lock().unwrap();
                        assert_eq!(provider.rows, expected);
                        let deletes: Vec<_> = provider
                            .calls
                            .iter()
                            .filter(|c| c["method"] == "DELETE")
                            .collect();
                        assert_eq!(deletes.len(), 1);
                        assert_eq!(deletes[0]["character_id"], id);
                        assert_eq!(deletes[0]["fitting_id"], key);
                    }
                    release(&mut session, &handle).await;
                }
            }
        }
        session.stop().await;
    });
}

// Keep bad lists out of destructive previews, without changing ordinary reads of valid lists.
#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn incomplete_or_ambiguous_lists_never_authorize_delete_all() {
    test_runtime().block_on(async {
        let remote = Arc::new(Remote::default());
        let (mut session, service) = Session::start(remote.router()).await;
        let first = connect(&service, 123, true);
        for (case, code) in [
            ("empty", "esi_no_fittings"),
            ("duplicate", "esi_invalid_fittings"),
            ("zero", "esi_invalid_fittings"),
            ("too_many", "resource_limit"),
            ("partial", "esi_incomplete_fittings"),
            ("pages", "esi_incomplete_fittings"),
            ("offline", "provider_unavailable"),
            ("forbidden", "permission_denied"),
        ] {
            let mut state = Saved::default();
            match case {
                "empty" => state.rows.get_mut(&123).unwrap().clear(),
                "duplicate" => state
                    .rows
                    .get_mut(&123)
                    .unwrap()
                    .push(fitting(17, "Other", 92)),
                "zero" => state
                    .rows
                    .get_mut(&123)
                    .unwrap()
                    .push(fitting(0, "Zero", 1)),
                "too_many" => {
                    state
                        .rows
                        .insert(123, (1..=257).map(|i| fitting(i, "Many", 1)).collect());
                }
                "partial" => state.get_status = 206,
                "pages" => state.pages = Some("2"),
                "offline" => state.get_status = 503,
                "forbidden" => state.get_status = 403,
                _ => unreachable!(),
            }
            *remote.saved.lock().unwrap() = state;
            let result = session.fitting(select(&first, 123, None)).await;
            assert_eq!(result["code"], code, "{case}: {result}");
            assert!(result.get("confirmation").is_none());
            if matches!(case, "pages" | "partial") {
                assert_eq!(read(&mut session, &first).await["code"], code);
            }
            assert!(
                remote
                    .saved
                    .lock()
                    .unwrap()
                    .calls
                    .iter()
                    .all(|r| r["method"] == "GET")
            );
        }
        let mut state = Saved {
            pages: Some("1"),
            ..Saved::default()
        };
        state
            .rows
            .insert(123, (1..=256).map(|i| fitting(i, "Many", 1)).collect());
        *remote.saved.lock().unwrap() = state;
        let start = Instant::now();
        let all = session.fitting(select(&first, 123, None)).await;
        let elapsed = start.elapsed().as_micros();
        assert_eq!(all["fittings"].as_array().unwrap().len(), 256);
        assert_eq!(read(&mut session, &first).await["data"], all["fittings"]);
        println!(
            "esi_delete_limit: {}",
            json!({"rows":256,"preview_us":elapsed,"json_bytes":all.to_string().len()})
        );
        session.stop().await;
    });
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn another_handle_cannot_reuse_an_old_list_after_a_change() {
    test_runtime().block_on(async {
        let remote = Arc::new(Remote::default());
        let (mut session, service) = Session::start(remote.router()).await;
        let first = connect(&service, 123, true);
        let second = connect(&service, 123, true);
        let peer = connect(&service, 124, true);
        let old = select(&second, 123, None);
        let stale = session.fitting(old.clone()).await;
        let alternate = select(&peer, 124, Some(42));
        let reviewed = session.fitting(alternate.clone()).await;
        let selection = select(&first, 123, Some(17));
        let one = session.fitting(selection.clone()).await;
        let done = session.fitting(confirm(&selection, &one)).await;
        assert_eq!(done["deleted"], json!([17]));
        let calls = remote.saved.lock().unwrap().calls.len();
        let guard = session.fitting(confirm(&old, &stale)).await;
        assert_eq!(guard["code"], "esi_fittings_changed");
        assert_eq!(remote.saved.lock().unwrap().calls.len(), calls);
        assert_eq!(
            session.fitting(selection).await["code"],
            "esi_fitting_not_found"
        );
        let next = session.fitting(old.clone()).await;
        let cleared = session.fitting(confirm(&old, &next)).await;
        assert_eq!(cleared["deleted"], json!([31, 23]));
        let empty = session.fitting(old).await;
        assert_eq!(empty["code"], "esi_no_fittings");
        let removed = session.fitting(confirm(&alternate, &reviewed)).await;
        assert_eq!(removed["deleted"], json!([42]));
        let remaining = read(&mut session, &peer).await;
        assert_eq!(remaining["data"], json!([fitting(17, "Peer", 7)]));
        session.stop().await;
        let saved = remote.saved.lock().unwrap();
        println!(
            "esi_delete_selection: {}",
            json!({"calls":saved.calls,"surviving":saved.surviving(),
            "changed":guard["code"],"empty":empty["code"],"cleared":cleared["deleted"]})
        );
    });
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn lost_second_response_keeps_the_first_deletion_and_never_replays_the_request() {
    test_runtime().block_on(async {
        let remote = Arc::new(Remote::default());
        remote.saved.lock().unwrap().fail = Some((17, 0));
        let (mut session, service) = Session::start(remote.router()).await;
        let first = connect(&service, 123, true);
        let other = connect(&service, 123, true);
        let selection = select(&first, 123, None);
        let all = session.fitting(selection.clone()).await;
        let confirm = confirm(&selection, &all);
        session.next += 1;
        let interrupted = session.next;
        send(
            &mut session.write,
            json!({"jsonrpc":"2.0","id":interrupted,"method":"tools/call",
            "params":{"name":TOOL,"arguments":confirm}}),
        )
        .await;
        tokio::time::timeout(Duration::from_secs(2), remote.held.notified())
            .await
            .unwrap();
        assert_eq!(session.fitting(confirm.clone()).await["code"], "esi_busy");
        assert_eq!(
            session.fitting(select(&other, 123, None)).await["code"],
            "esi_busy"
        );
        send(
            &mut session.write,
            json!({"jsonrpc":"2.0","method":"notifications/cancelled",
            "params":{"requestId":interrupted,"reason":"stop waiting"}}),
        )
        .await;
        let recovered = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let data = session.fitting(confirm.clone()).await;
                if data["code"] != "esi_busy" {
                    break data;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(recovered["status"], "delete_stopped", "{recovered}");
        assert_eq!(recovered["deleted"], json!([31]));
        assert_eq!(recovered["unconfirmed"], 17);
        assert_eq!(recovered["unattempted"], json!([23]));
        assert_eq!(recovered["issue"]["code"], "outcome_unknown");
        assert_eq!(session.fitting(confirm).await, recovered);
        session.stop().await;
        let saved = remote.saved.lock().unwrap();
        assert_eq!(saved.calls.len(), 4);
        assert_eq!(saved.surviving()["123"], json!([17, 23]));
        println!(
            "esi_delete_interrupted: {}",
            json!({"calls":saved.calls,"result":recovered,"surviving":saved.surviving()})
        );
    });
}
