//! A startup check cannot open a session or request character data.

use super::*;
use development_vault::{DisposableDirectory, connected, consent, expect_issue, read, service};
use tokio::time::timeout;

const LIMIT: Duration = Duration::from_secs(5);

fn list(esi: &Esi) -> Value {
    serde_json::to_value(
        esi.query(ConnectionQuery::Session {
            operation: SessionOperation::List,
        })
        .unwrap(),
    )
    .unwrap()
}

async fn check(esi: &Arc<Esi>, expected: &str) {
    let task = esi.start_check().unwrap();
    timeout(LIMIT, async {
        while list(esi)["startup_check"] == "checking" {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("startup check did not settle");
    task.await.unwrap();
    assert_eq!(
        list(esi),
        json!({"connections":[], "startup_check":expected})
    );
}

#[test]
#[cfg_attr(unix, ignore = "requires an isolated native secret store")]
fn only_an_explicit_resume_turns_a_ready_check_into_a_fresh_handle() {
    test_runtime().block_on(async {
        let directory = DisposableDirectory::new();
        let provider = Arc::new(FakeEve::default());
        let restart = || service(&directory.0, provider.clone());
        let old = consent(&restart()).await;

        let esi = restart();
        check(&esi, "ready").await;
        expect_issue(read(&esi, old.clone()).await, "esi_unknown_handle");
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
        let handle = connected(esi.resume().await.unwrap());
        assert_ne!(handle, old);
        assert_eq!(
            list(&esi),
            json!({"connections":[listed(&handle, 123, "Fixture Pilot")], "startup_check":"unchecked"})
        );
        assert_eq!(provider.reads.load(Ordering::SeqCst), 0);
        read(&esi, handle.clone()).await.unwrap();
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
        esi.release(&handle).await.unwrap();
        drop(esi);

        // A previous opt-in does not opt the next launch in.
        let disabled = restart();
        tokio::task::yield_now().await;
        assert_eq!(list(&disabled), json!({"connections":[]}));
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
        drop(disabled);

        let esi = restart();
        check(&esi, "ready").await;
        assert_ne!(connected(esi.resume().await.unwrap()), handle);
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 2);
        assert_eq!(provider.reads.load(Ordering::SeqCst), 1);
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 1);
    });
}

#[test]
#[cfg_attr(unix, ignore = "requires an isolated native secret store")]
fn a_ready_check_cannot_resume_a_grant_removed_in_the_meantime() {
    test_runtime().block_on(async {
        let directory = DisposableDirectory::new();
        let provider = Arc::new(FakeEve::default());
        consent(&service(&directory.0, provider.clone())).await;
        let esi = service(&directory.0, provider.clone());
        check(&esi, "ready").await;
        assert!(esi.remembered.as_ref().unwrap().clear().unwrap());
        expect_issue(esi.resume().await, "esi_reauth_required");
        assert_eq!(
            list(&esi),
            json!({"connections":[], "startup_check":"sign_in_required"})
        );
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
    });
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires disposable login and session collections"]
fn a_new_default_collection_blocks_ready_resume_rotation_and_forget() {
    use dbus_secret_service::{EncryptionType, SecretService};
    require_disposable_bus();
    let secrets = SecretService::connect_with_max_prompt_timeout(EncryptionType::Dh, 0).unwrap();
    let initial = secrets.get_default_collection().unwrap();
    let other = secrets.get_collection_by_alias("session").unwrap();
    assert_ne!(initial.path, other.path);
    // The harness runs on a private bus with no player keyrings.
    let bus = dbus::blocking::Connection::new_session().unwrap();
    let proxy = bus.with_proxy(
        "org.freedesktop.secrets",
        "/org/freedesktop/secrets",
        Duration::from_secs(2),
    );
    let set_default = |path: &dbus::Path<'static>| {
        let _: () = proxy
            .method_call(
                "org.freedesktop.Secret.Service",
                "SetAlias",
                ("default", path),
            )
            .unwrap();
    };
    test_runtime().block_on(async {
        let directory = DisposableDirectory::new();
        let provider = Arc::new(FakeEve::default());
        consent(&service(&directory.0, provider.clone())).await;
        let esi = service(&directory.0, provider.clone());
        check(&esi, "ready").await;
        set_default(&other.path);
        let resumed = esi.resume().await;
        let saved = esi
            .remembered
            .as_ref()
            .unwrap()
            .save(&grant("wrong", "wrong", 60));
        let forgotten = esi.forget().await;
        set_default(&initial.path);
        expect_issue(resumed, "esi_vault_unavailable");
        expect_issue(saved, "esi_vault_save_failed");
        expect_issue(forgotten, "esi_vault_unavailable");
        assert_eq!(
            list(&esi),
            json!({"connections":[], "startup_check":"temporarily_unavailable"})
        );
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
        connected(esi.resume().await.unwrap());
        esi.forget().await.unwrap();
    });
}

#[test]
#[cfg_attr(unix, ignore = "requires an isolated native secret store")]
fn an_empty_installation_cannot_resume_a_grant_saved_elsewhere() {
    test_runtime().block_on(async {
        let saved = DisposableDirectory::new();
        let empty = DisposableDirectory::new();
        let provider = Arc::new(FakeEve::default());
        consent(&service(&saved.0, provider.clone())).await;

        let esi = service(&empty.0, provider.clone());
        check(&esi, "sign_in_required").await;
        expect_issue(esi.resume().await, "esi_remembered_grant_missing");
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 0);
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 1);
        let original = service(&saved.0, provider.clone());
        check(&original, "ready").await;
        original.forget().await.unwrap();
        expect_issue(original.resume().await, "esi_remembered_grant_missing");
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
        assert_eq!(provider.reads.load(Ordering::SeqCst), 0);
    });
}

#[test]
#[cfg_attr(unix, ignore = "requires an isolated native secret store")]
fn denial_changed_identity_or_added_writes_require_new_consent_across_restarts() {
    test_runtime().block_on(async {
        for case in ["denied", "changed character", "write scopes"] {
            let directory = DisposableDirectory::new();
            let provider = Arc::new(FakeEve::default());
            let restart = || service(&directory.0, provider.clone());
            consent(&restart()).await;
            let flag = match case {
                "denied" => &provider.revoke,
                "changed character" => &provider.wrong_character,
                _ => &provider.grant_writes,
            };
            flag.store(true, Ordering::SeqCst);
            let denied = restart();
            check(&denied, "sign_in_required").await;
            expect_issue(denied.resume().await, "esi_remembered_grant_missing");
            drop(denied);
            flag.store(false, Ordering::SeqCst);
            let esi = restart();
            check(&esi, "sign_in_required").await;
            expect_issue(esi.resume().await, "esi_remembered_grant_missing");
            assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1, "{case}");
            assert_eq!(provider.reads.load(Ordering::SeqCst), 0, "{case}");
        }
    });
}

#[test]
#[cfg_attr(unix, ignore = "requires an isolated native secret store")]
fn failed_discovery_preserves_the_grant_for_manual_retry() {
    test_runtime().block_on(async {
        let directory = DisposableDirectory::new();
        let provider = Arc::new(FakeEve::default());
        consent(&service(&directory.0, provider.clone())).await;
        let esi = service(&directory.0, provider.clone());
        provider.fail_discovery.store(true, Ordering::SeqCst);
        check(&esi, "temporarily_unavailable").await;
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 0);
        provider.fail_discovery.store(false, Ordering::SeqCst);
        connected(esi.resume().await.unwrap());
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
        assert_eq!(provider.reads.load(Ordering::SeqCst), 0);
    });
}

#[test]
#[cfg_attr(unix, ignore = "requires an isolated native secret store")]
fn a_check_near_expiry_must_refresh_again_before_resume() {
    test_runtime().block_on(async {
        let directory = DisposableDirectory::new();
        let provider = Arc::new(FakeEve::default());
        consent(&service(&directory.0, provider.clone())).await;
        provider.short_refresh.store(true, Ordering::SeqCst);
        let esi = service(&directory.0, provider.clone());
        check(&esi, "unchecked").await;
        provider.short_refresh.store(false, Ordering::SeqCst);
        connected(esi.resume().await.unwrap());
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 2);
        assert_eq!(provider.reads.load(Ordering::SeqCst), 0);
    });
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn startup_is_visible_over_mcp_without_creating_a_session_or_blocking_discovery() {
    test_runtime().block_on(async {
        let directory = DisposableDirectory::new();
        let provider = Arc::new(FakeEve::default());
        consent(&service(&directory.0, provider.clone())).await;
        provider
            .pause_refresh_discovery
            .store(true, Ordering::SeqCst);
        let esi = service(&directory.0, provider.clone());
        let (mut reader, mut writer, server) = mcp_session(Some(esi), Arc::default(), true).await;
        timeout(LIMIT, provider.refresh_discovery_started.notified())
            .await
            .unwrap();
        send(
            &mut writer,
            json!({"jsonrpc":"2.0","id":6,"method":"tools/list","params":{}}),
        )
        .await;
        let discovery = receive(&mut reader).await;
        assert_eq!(discovery["id"], 6);
        let tools = discovery["result"]["tools"].as_array().unwrap();
        for name in [
            "get_esi_connection",
            "resume_esi_connection",
            "forget_esi_connection",
        ] {
            assert!(tools.iter().any(|tool| tool["name"] == name));
        }
        let query = json!({"operation":"list"});
        let list = call_tool(
            &mut reader,
            &mut writer,
            2,
            "get_esi_connection",
            query.clone(),
        )
        .await;
        assert_eq!(
            list["structuredContent"],
            json!({"connections":[], "startup_check":"checking"})
        );
        let resume = call_tool(
            &mut reader,
            &mut writer,
            3,
            "resume_esi_connection",
            json!({}),
        )
        .await;
        assert_eq!(resume["structuredContent"]["code"], "esi_busy");
        let forget = call_tool(
            &mut reader,
            &mut writer,
            4,
            "forget_esi_connection",
            json!({}),
        )
        .await;
        assert_eq!(forget["structuredContent"], json!({"forgotten":true}));
        let after = call_tool(&mut reader, &mut writer, 5, "get_esi_connection", query).await;
        assert_eq!(
            after["structuredContent"],
            json!({"connections":[], "startup_check":"sign_in_required"})
        );
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 0);
        assert_eq!(provider.reads.load(Ordering::SeqCst), 0);
        writer.shutdown().await.unwrap();
        timeout(LIMIT, server).await.unwrap().unwrap();
    });
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn eof_finishes_a_dispatched_check_and_the_next_launch_can_disable_checks() {
    test_runtime().block_on(async {
        let directory = DisposableDirectory::new();
        let provider = Arc::new(FakeEve::default());
        let restart = || service(&directory.0, provider.clone());
        consent(&restart()).await;
        provider.pause_refresh.store(true, Ordering::SeqCst);
        let (_reader, mut writer, mut server) =
            mcp_session(Some(restart()), Arc::default(), true).await;
        timeout(LIMIT, provider.refresh_started.notified())
            .await
            .unwrap();
        writer.shutdown().await.unwrap();
        assert!(
            timeout(Duration::from_millis(100), &mut server)
                .await
                .is_err()
        );
        provider.pause_refresh.store(false, Ordering::SeqCst);
        provider.finish_refresh.notify_one();
        timeout(LIMIT, server).await.unwrap().unwrap();

        let (mut reader, mut writer, server) = mcp_fixture(restart()).await;
        let result = call_tool(
            &mut reader,
            &mut writer,
            2,
            "get_esi_connection",
            json!({"operation":"list"}),
        )
        .await;
        assert_eq!(result["structuredContent"], json!({"connections":[]}));
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
        let resumed = call_tool(
            &mut reader,
            &mut writer,
            3,
            "resume_esi_connection",
            json!({}),
        )
        .await;
        assert_eq!(resumed["structuredContent"]["status"], "connected");
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 2);
        assert_eq!(provider.reads.load(Ordering::SeqCst), 0);
        writer.shutdown().await.unwrap();
        timeout(LIMIT, server).await.unwrap().unwrap();
    });
}

#[test]
#[cfg_attr(unix, ignore = "requires an isolated native secret store")]
fn forget_interrupts_a_pending_check_before_or_after_dispatch_and_survives_restart() {
    test_runtime().block_on(async {
        for dispatched in [false, true] {
            let directory = DisposableDirectory::new();
            let provider = Arc::new(FakeEve::default());
            let restart = || service(&directory.0, provider.clone());
            consent(&restart()).await;
            let (pause, started) = if dispatched {
                (&provider.pause_refresh, &provider.refresh_started)
            } else {
                (
                    &provider.pause_refresh_discovery,
                    &provider.refresh_discovery_started,
                )
            };
            pause.store(true, Ordering::SeqCst);
            let esi = restart();
            let task = esi.start_check().unwrap();
            timeout(LIMIT, started.notified()).await.unwrap();
            assert_eq!(
                list(&esi),
                json!({"connections":[], "startup_check":"checking"})
            );
            expect_issue(timeout(LIMIT, esi.resume()).await.unwrap(), "esi_busy");
            let result = timeout(LIMIT, esi.forget()).await.unwrap().unwrap();
            assert_eq!(
                serde_json::to_value(result).unwrap(),
                json!({"forgotten":true})
            );
            task.await.unwrap();
            assert_eq!(
                list(&esi),
                json!({"connections":[], "startup_check":"sign_in_required"})
            );
            expect_issue(esi.resume().await, "esi_remembered_grant_missing");
            drop(esi);
            pause.store(false, Ordering::SeqCst);
            check(&restart(), "sign_in_required").await;
            assert_eq!(
                provider.refreshes.load(Ordering::SeqCst),
                usize::from(dispatched)
            );
            assert_eq!(provider.reads.load(Ordering::SeqCst), 0);
        }
    });
}
