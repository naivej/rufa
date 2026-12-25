use std::collections::VecDeque;

use axum::{Router, extract::Request, http::header};

use super::*;

const CASES: &str = include_str!("../remote_security_cases.json");
const PRIMARY_ID: u64 = 90001234;
const SECONDARY_ID: u64 = 90005678;
const PRIMARY_BEARER: &str = "fixture-security-primary";
const SECONDARY_BEARER: &str = "fixture-security-secondary";
const PRIMARY_REFRESH: &str = "fixture-security-refresh";
const REFRESHED_BEARER: &str = "fixture-security-refreshed";

#[derive(Deserialize)]
struct Case {
    name: String,
    character_id: u64,
    status: u16,
    body: Value,
}

struct FixtureResponse {
    character_id: u64,
    bearer: &'static str,
    status: StatusCode,
    body: String,
}

impl FixtureResponse {
    fn primary(status: StatusCode, body: impl Into<String>) -> Self {
        Self {
            character_id: PRIMARY_ID,
            bearer: PRIMARY_BEARER,
            status,
            body: body.into(),
        }
    }
}

struct FixtureProvider {
    eve: EveProvider,
    refreshes: AtomicUsize,
}

impl EsiProvider for FixtureProvider {
    fn delete_fitting<'a>(&'a self, _: u64, _: &'a str, _: u64) -> Reply<'a, ()> {
        panic!("a read-only fixture must not delete a fitting")
    }

    fn post_fitting<'a>(
        &'a self,
        _: u64,
        _: &'a str,
        _: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<u64, provider::PostFittingError>> + Send + 'a>> {
        panic!("a security read must not post a fitting")
    }

    fn exchange<'a>(&'a self, _: &'a str, _: &'a str) -> Reply<'a, Grant> {
        panic!("this fixture starts with synthetic connections")
    }

    fn refresh<'a>(
        &'a self,
        refresh: &'a str,
        before_dispatch: &'a mut provider::BeforeRefresh<'a>,
    ) -> Reply<'a, Grant> {
        Box::pin(async move {
            assert_eq!(refresh, PRIMARY_REFRESH);
            before_dispatch()?;
            self.refreshes.fetch_add(1, Ordering::SeqCst);
            let mut refreshed = grant(REFRESHED_BEARER, PRIMARY_REFRESH, 600);
            refreshed.identity.id = PRIMARY_ID;
            Ok(refreshed)
        })
    }

    fn read<'a>(
        &'a self,
        id: u64,
        access: &'a str,
        resource: ReadResource,
    ) -> Reply<'a, ReadResult> {
        self.eve.read(id, access, resource)
    }
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn remote_security_status_matches_controlled_responses_over_mcp() {
    test_runtime().block_on(async {
        let cases: Vec<Case> = serde_json::from_str(CASES).unwrap();
        let invalid = ["{}", r#"{"security_status":null}"#, r#"{"security_status":"1.5"}"#, r#"{"security_status":1e999}"#, "{"];
        let mut replies: VecDeque<_> = cases.iter().map(|case| FixtureResponse {
            character_id: case.character_id,
            bearer: if case.character_id == PRIMARY_ID { PRIMARY_BEARER } else { SECONDARY_BEARER },
            status: StatusCode::from_u16(case.status).unwrap(),
            body: case.body.to_string(),
        }).collect();
        replies.extend(invalid.map(|body| FixtureResponse::primary(StatusCode::OK, body)));
        replies.push_back(FixtureResponse::primary(StatusCode::OK, "x".repeat(2 * 1024 * 1024 + 1)));
        replies.push_back(FixtureResponse::primary(StatusCode::UNAUTHORIZED, "{}"));
        replies.push_back(FixtureResponse {
            bearer: REFRESHED_BEARER,
            ..FixtureResponse::primary(StatusCode::OK, r#"{"security_status":-0.0}"#)
        });
        let replies = Arc::new(Mutex::new(replies));
        let router = Router::new().fallback({
            let replies = replies.clone();
            move |request: Request| async move {
                let mut replies = replies.lock().unwrap();
                let expected = replies.front().expect("an expected ESI read");
                assert_eq!(request.method(), "GET");
                assert_eq!(
                    request.uri().path_and_query().unwrap().as_str(),
                    format!("/v5/characters/{}/?datasource=tranquility", expected.character_id),
                );
                assert_eq!(request.headers()[header::AUTHORIZATION], format!("Bearer {}", expected.bearer));
                let reply = replies.pop_front().unwrap();
                (reply.status, [(header::CONTENT_TYPE, "application/json")], reply.body)
            }
        });
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let http_fixture = tokio::spawn(http::serve(listener, router));

        let client_id = "fixture-client".to_string();
        let redirect_uri = "http://127.0.0.1:34567/esi/callback".to_string();
        let provider = Arc::new(FixtureProvider {
            eve: EveProvider::new(client_id.clone(), redirect_uri.clone()).unwrap().with_esi_fixture(port),
            refreshes: AtomicUsize::new(0),
        });
        let esi = Arc::new(Esi::new(client_id, redirect_uri, 34567, provider.clone()));
        let connect = |id, bearer: &str, refresh: Option<&str>| {
            let grant = Grant {
                scope: provider::ScopeSet::Read,
                identity: Character { id, name: "Fixture Pilot".into() },
                access_token: Zeroizing::new(String::from(bearer)),
                refresh_token: refresh.map(|value: &str| Zeroizing::new(value.to_string())),
                expires_at: Instant::now() + Duration::from_secs(600),
            };
            let AttemptStatus::Connected { connection, .. } = esi.store().unwrap().connect(grant) else {
                unreachable!("the synthetic grant created a connection")
            };
            connection
        };
        let primary = connect(PRIMARY_ID, PRIMARY_BEARER, Some(PRIMARY_REFRESH));
        let secondary = connect(SECONDARY_ID, SECONDARY_BEARER, None);
        let (mut read, mut write, task) = mcp_fixture(esi).await;

        send(&mut write, json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}})).await;
        let discovery = receive(&mut read).await;
        let tool = discovery["result"]["tools"].as_array().unwrap().iter()
            .find(|tool| tool["name"] == "read_esi_character").unwrap();
        let input = &tool["inputSchema"];
        let resource = &input["properties"]["resource"];
        let variants = resource["$ref"].as_str().map_or(resource, |reference| input.pointer(&reference[1..]).unwrap());
        assert_eq!(variants["enum"], json!(["skills", "fittings", "security_status"]));
        assert!(tool["description"].as_str().unwrap().contains("data.security_status"));
        assert!(tool["outputSchema"].to_string().contains("security_status"));

        let rows = connections(&mut read, &mut write, 100).await;
        assert_eq!(rows, [listed(&primary, PRIMARY_ID, "Fixture Pilot"),
                         listed(&secondary, SECONDARY_ID, "Fixture Pilot")]);
        let primary = rows[0]["connection"].as_str().unwrap();
        let secondary = rows[1]["connection"].as_str().unwrap();

        let spoofed = call_tool(&mut read, &mut write, 3, "read_esi_character", json!({
            "connection": primary, "resource": "security_status", "character_id": SECONDARY_ID,
        })).await;
        assert_eq!(spoofed["isError"], true, "{spoofed}");
        assert!(spoofed.get("structuredContent").is_none());

        let mut next_id = 4;
        let mut observed = Vec::new();
        for case in &cases {
            let connection = if case.character_id == PRIMARY_ID { primary } else { secondary };
            let response = call_tool(&mut read, &mut write, next_id, "read_esi_character", json!({
                "connection": connection, "resource": "security_status",
            })).await;
            let mut observation = json!({"name": case.name, "character_id": case.character_id, "status": case.status});
            let data = &response["structuredContent"];
            if case.status == 200 {
                let expected = case.body["security_status"].as_f64().unwrap();
                assert_eq!(response["isError"], false, "{response}");
                assert_eq!(*data, json!({"resource": "security_status", "data": {"security_status": expected}}));
                observation["security_status"] = data["data"]["security_status"].clone();
            } else {
                let (code, retryable) = match case.status {
                    403 => ("permission_denied", false),
                    503 => ("provider_unavailable", true),
                    _ => panic!("unexpected fixture status {}", case.status),
                };
                assert_eq!(response["isError"], true, "{response}");
                assert_eq!(data["code"], code);
                assert_eq!(data["retryable"], retryable);
                observation["issue"] = data["code"].clone();
                observation["retryable"] = data["retryable"].clone();
            }
            observed.push(observation);
            next_id += 1;
        }

        for (code, retryable) in std::iter::repeat_n(("provider_unavailable", true), invalid.len())
            .chain([("provider_response_too_large", false)])
        {
            let rejected = call_tool(&mut read, &mut write, next_id, "read_esi_character", json!({
                "connection": primary, "resource": "security_status",
            })).await;
            assert_eq!(rejected["isError"], true, "{rejected}");
            assert_eq!(rejected["structuredContent"]["code"], code);
            assert_eq!(rejected["structuredContent"]["retryable"], retryable);
            next_id += 1;
        }
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 0);
        let recovered = call_tool(&mut read, &mut write, next_id, "read_esi_character", json!({
            "connection": primary, "resource": "security_status",
        })).await;
        assert_eq!(recovered["isError"], false, "{recovered}");
        let value = recovered["structuredContent"]["data"]["security_status"].as_f64().unwrap();
        assert_eq!(value.to_bits(), (-0.0_f64).to_bits());
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);

        let released = call_tool(&mut read, &mut write, next_id + 1, "release_esi_connection", json!({
            "connection": primary,
        })).await;
        assert_eq!(released["structuredContent"]["released"], true);
        let after = call_tool(&mut read, &mut write, next_id + 2, "read_esi_character", json!({
            "connection": primary, "resource": "security_status",
        })).await;
        assert_eq!(after["structuredContent"]["code"], "esi_unknown_handle");
        assert!(replies.lock().unwrap().is_empty());
        write.shutdown().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();
        http_fixture.abort();
        println!("remote_security_status_mcp: {}", json!(observed));
    });
}
