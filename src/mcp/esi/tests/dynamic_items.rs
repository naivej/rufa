//! Real MCP dispatch with a loopback copy of the public dynamic-item endpoint.

use super::*;
use crate::mcp::dynamic_items::DynamicItems;
use axum::{
    Router,
    extract::Request,
    http::header,
    response::{IntoResponse, Response},
};
use rufa::preview::DynamicItemKey;
use tokio::sync::{mpsc, oneshot};

type Get = (String, oneshot::Sender<Response>);
const MODULE: &str = "<url=showinfo:47732//12345>Abyssal Warp Scrambler</url>";
const DRONE: &str = "<url=showinfo:60478//123>Light Mutated Drone</url>";

fn payload() -> Value {
    json!({"source_type_id":448,"mutator_type_id":47730,"dogma_attributes":[
        {"attribute_id":6,"value":6.0},{"attribute_id":50,"value":36.0},{"attribute_id":54,"value":10600.0}]})
}

async fn provider() -> (
    Arc<DynamicItems>,
    mpsc::UnboundedReceiver<Get>,
    JoinHandle<()>,
) {
    let (requests, receiver) = mpsc::unbounded_channel();
    let router = Router::new().fallback(move |request: Request| {
        let requests = requests.clone();
        async move {
            assert_eq!(request.method(), "GET");
            for name in [header::AUTHORIZATION, header::COOKIE, header::REFERER] {
                assert!(!request.headers().contains_key(name));
            }
            let (send, response) = oneshot::channel();
            let url = request.uri().path_and_query().unwrap().to_string();
            requests.send((url, send)).unwrap();
            response
                .await
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
    });
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let client = DynamicItems::loopback(listener.local_addr().unwrap().port());
    (
        Arc::new(client),
        receiver,
        tokio::spawn(http::serve(listener, router)),
    )
}

async fn next_get(
    incoming: &mut mpsc::UnboundedReceiver<Get>,
    ids: &str,
) -> oneshot::Sender<Response> {
    let (url, reply) = tokio::time::timeout(Duration::from_secs(4), incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        url,
        format!("/v1/dogma/dynamic/items/{ids}/?datasource=tranquility")
    );
    reply
}

#[test]
fn pending_lookups_share_work_until_the_last_waiter_leaves() {
    test_runtime().block_on(async {
        let (items, mut incoming, service) = provider().await;
        let key = |id| DynamicItemKey {
            type_id: 47732,
            item_id: id,
        };
        let first = items.lookup(key(1));
        let second = items.lookup(key(1));
        let held = async {
            let reply = next_get(&mut incoming, "47732/1").await;
            let mut others = Vec::new();
            for id in 2..=4 {
                let job = {
                    let items = Arc::clone(&items);
                    tokio::spawn(async move {
                        items
                            .lookup(DynamicItemKey {
                                type_id: 47732,
                                item_id: id,
                            })
                            .await
                    })
                };
                let tx = next_get(&mut incoming, &format!("47732/{id}")).await;
                others.push((job, tx));
            }
            let error = items.lookup(key(5)).await.unwrap_err();
            assert_eq!(error.code, "dynamic_item_busy");
            reply.send(payload().to_string().into_response()).unwrap();
            for (job, mut sender) in others {
                job.abort();
                tokio::time::timeout(Duration::from_secs(4), sender.closed())
                    .await
                    .unwrap();
            }
        };
        let (one, two, ()) = tokio::join!(first, second, held);
        assert!(one.is_ok() && two.is_ok());
        // The completed item is fetched again on a new, independent request.
        let retry = items.lookup(key(1));
        let response = async {
            next_get(&mut incoming, "47732/1")
                .await
                .send(StatusCode::NOT_FOUND.into_response())
                .unwrap();
        };
        let (retry, ()) = tokio::join!(retry, response);
        assert_eq!(retry.unwrap_err().code, "dynamic_item_not_found");
        assert!(incoming.try_recv().is_err());
        service.abort();
    });
}

fn edit(parent: &Value, link: &str) -> Value {
    json!({"operation":"edit","workspace":parent["workspace"],"base":parent["revision"]["id"],
        "edits":{"dynamic_item":{"source":"eve","link":link}}})
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn a_public_item_get_is_bound_to_the_checked_fit_and_never_publishes_on_error() {
    test_runtime().block_on(async {
        let (items, mut incoming, service) = provider().await;
        let (mut read,mut write,server) = mcp_session(None, items, false).await;
        let kestrel = call_tool(&mut read, &mut write, 2, "derive_fit", json!({
            "operation":"create","ship_type_id":602,"title":"Incoming item"})).await;
        let base = &kestrel["structuredContent"];
        let module = edit(base, MODULE);
        for (index,(bad,code)) in [
            (edit(base,"<url=showinfo:47732//>bad</url>"),"invalid_dynamic_item_link"),
            (edit(base,DRONE),"unsupported_bay_fit"),
            (edit(base,"<url=showinfo:448//12345>ordinary</url>"),"unsupported_dynamic_item"),
        ].into_iter().enumerate() {
            let result = call_tool(&mut read, &mut write, 3+index as u32, "derive_fit", bad).await;
            assert_eq!(result["structuredContent"]["code"],code,"{result}");
        }
        assert!(incoming.try_recv().is_err());
        for (index,(status,body,code,retryable)) in [
            (StatusCode::NOT_FOUND, "unknown".to_string(), "dynamic_item_not_found", false),
            (StatusCode::TOO_MANY_REQUESTS, "limited".into(), "dynamic_item_http_error", true),
            (StatusCode::FOUND, String::new(), "dynamic_item_http_error", false),
            (StatusCode::OK,"{}".into(),"invalid_dynamic_item_response",true),
            (StatusCode::OK,"x".repeat(256*1024+1),"provider_response_too_large",false),
        ].into_iter().enumerate() {
            let failed = call_tool(&mut read, &mut write, 10+index as u32,"derive_fit",module.clone());
            let reply = async {
                let tx = next_get(&mut incoming,"47732/12345").await;
                tx.send((status, [(header::LOCATION,"/other")],body).into_response()).unwrap();
            };
            let (result,()) = tokio::join!(failed,reply);
            assert_eq!(result["isError"], true);
            assert_eq!(result["structuredContent"]["code"],code,"{result}");
            assert_eq!(result["structuredContent"]["retryable"],retryable);
        }
        send(&mut write,json!({"jsonrpc":"2.0","id":20,"method":"tools/call",
            "params":{"name":"derive_fit","arguments":module}})).await;
        let mut held = next_get(&mut incoming,"47732/12345").await;
        send(&mut write,json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":20}})).await;
        tokio::time::timeout(Duration::from_secs(4),held.closed()).await.unwrap();

        let accepted = call_tool(&mut read, &mut write, 21,"derive_fit",module.clone());
        let reply = async {
            next_get(&mut incoming,"47732/12345").await.send(payload().to_string().into_response()).unwrap();
        };
        let (accepted,()) = tokio::join!(accepted,reply);
        let child = &accepted["structuredContent"];
        assert_eq!(child["dynamic_item"], json!({"type_id":47732,"item_id":12345,"source":"eve"}));
        assert_eq!(child["revision"]["racks"]["med"][0]["mutation"]["attribute_values"], json!({"54":10600.0}));
        let full = call_tool(&mut read, &mut write, 22, "derive_fit", edit(child, MODULE)).await;
        assert_eq!(full["structuredContent"]["code"], "unsupported_scrambler_fit");
        let done = call_tool(&mut read,&mut write,23,"release_workspace",json!({"workspace":base["workspace"]})).await;
        assert_eq!(done["structuredContent"]["released_revisions"], 2);
        let stale = call_tool(&mut read, &mut write, 24,"derive_fit",module).await;
        assert_eq!(stale["isError"],true);

        let registered = call_tool(&mut read, &mut write, 25, "derive_fit", json!({
            "operation":"register","title":"Drone link","fit":{"ship_type_id":645,"modules":[],"drones":[
                {"type_id":2454,"quantity":3,"active_quantity":2},{"type_id":2488,"quantity":2,"active_quantity":1},
                {"type_id":2454,"quantity":2,"active_quantity":0}]}})).await;
        let parent = &registered["structuredContent"];
        let paste = call_tool(&mut read, &mut write, 26,"derive_fit",edit(parent, DRONE));
        let reply = async {
            next_get(&mut incoming,"60478/123").await.send(json!({"source_type_id":2454,"mutator_type_id":60461,
                "dogma_attributes":[{"attribute_id":64,"value":1.8},{"attribute_id":9,"value":200.0}]}).to_string().into_response()).unwrap();
        };
        let (result,()) = tokio::join!(paste,reply);
        let drone = &result["structuredContent"];
        assert_eq!(drone["dynamic_item"], json!({"type_id":60478,"item_id":123,"source":"eve"}));
        let stack = &drone["revision"]["drones"][3];
        assert_eq!(stack["type_id"],60478);
        assert_eq!(stack["quantity"],1);
        assert_eq!(stack["active_quantity"],0);
        assert_eq!(stack["mutation"]["attribute_values"]["64"],1.8);
        assert!(incoming.try_recv().is_err());
        println!("linked_items_mcp: {}",json!({"scrambler":child,"drone":drone}));
        write.shutdown().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
        service.abort();
    });
}
