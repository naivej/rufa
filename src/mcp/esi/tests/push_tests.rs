//! Controlled-clock, concurrency, memory, scope and loopback HTTP tests for 0.1.4 fitting pushes.

use super::*;
use axum::Router;
use push::{
    AuthorizeRequest, Clock, EntryStatus, PrepareTarget, PushConfig, PushFitInput, PushManager,
    ReviewPhase, StopReason,
};
use rufa::preview::{EsiPushItem, PreparedEsiPush};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;

pub(super) struct ManualClock {
    now: Mutex<Instant>,
}

impl ManualClock {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(Instant::now()),
        })
    }

    pub(super) fn advance(&self, delta: Duration) {
        *self.now.lock().unwrap() += delta;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }
}

#[derive(Default)]
struct PushFakeEve {
    exchange_reply: Mutex<Option<Grant>>,
    fail_exchange: AtomicBool,
    pause_exchange: AtomicBool,
    exchange_started: Notify,
    finish_exchange: Notify,
    fail_refresh_reauth: AtomicBool,
    exchanges: AtomicUsize,
    post_replies: Mutex<VecDeque<Result<u64, PostFittingError>>>,
    post_bodies: Mutex<Vec<(u64, String, String)>>,
    pause_post_index: Mutex<Option<usize>>,
    post_started: Notify,
    finish_post: Notify,
}

impl PushFakeEve {
    fn with_write_grant(
        &self,
        char_id: u64,
        scope: ScopeSet,
        expires_at: Instant,
        with_refresh: bool,
    ) {
        *self.exchange_reply.lock().unwrap() = Some(Grant {
            scope,
            identity: Character {
                id: char_id,
                name: format!("Pilot {char_id}"),
            },
            access_token: Zeroizing::new("push-only-access-token".into()),
            refresh_token: with_refresh
                .then(|| Zeroizing::new("should-be-discarded-refresh".into())),
            expires_at,
        });
    }
}

impl EsiProvider for PushFakeEve {
    fn delete_fitting<'a>(&'a self, _: u64, _: &'a str, _: u64) -> Reply<'a, ()> {
        panic!("one-time push mode must never issue DELETE requests")
    }

    fn exchange<'a>(&'a self, code: &'a str, _: &'a str) -> Reply<'a, Grant> {
        let code = code.to_owned();
        Box::pin(async move {
            self.exchanges.fetch_add(1, Ordering::SeqCst);
            if self.pause_exchange.load(Ordering::SeqCst) {
                self.exchange_started.notify_one();
                self.finish_exchange.notified().await;
            }
            if self.fail_exchange.load(Ordering::SeqCst) {
                return Err(issue(
                    "provider_unavailable",
                    "provider",
                    "Exchange failed.",
                    true,
                ));
            }
            if let Some(grant) = self.exchange_reply.lock().unwrap().take() {
                return Ok(grant);
            }
            if let Some(id) = code
                .strip_prefix("char:")
                .and_then(|raw| raw.parse::<u64>().ok())
            {
                return Ok(Grant {
                    scope: ScopeSet::WriteOnly,
                    identity: Character {
                        id,
                        name: format!("Pilot {id}"),
                    },
                    access_token: Zeroizing::new("push-only-access-token".into()),
                    refresh_token: None,
                    expires_at: Instant::now() + Duration::from_secs(600),
                });
            }
            panic!("configured exchange grant")
        })
    }

    fn refresh<'a>(
        &'a self,
        _: &'a str,
        _: &'a mut provider::BeforeRefresh<'a>,
    ) -> Reply<'a, Grant> {
        if self.fail_refresh_reauth.load(Ordering::SeqCst) {
            return Box::pin(async { Err(reauthorize()) });
        }
        panic!("one-time push write grant must never refresh")
    }

    fn read<'a>(&'a self, _: u64, _: &'a str, _: ReadResource) -> Reply<'a, ReadResult> {
        panic!("no unexpected read")
    }

    fn post_fitting<'a>(
        &'a self,
        character_id: u64,
        access_token: &'a str,
        body: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<u64, PostFittingError>> + Send + 'a>> {
        Box::pin(async move {
            let index = {
                let mut calls = self.post_bodies.lock().unwrap();
                calls.push((character_id, access_token.to_owned(), body.to_owned()));
                calls.len() - 1
            };
            if self
                .pause_post_index
                .lock()
                .unwrap()
                .is_some_and(|target| target == index)
            {
                self.post_started.notify_one();
                self.finish_post.notified().await;
            }
            self.post_replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("queued POST reply")
        })
    }
}

fn push_service(provider: Arc<dyn EsiProvider>, push: Arc<PushManager>) -> Arc<Esi> {
    let mut esi = Esi::new(
        "fixture-client".into(),
        "http://127.0.0.1:34567/esi/callback".into(),
        34567,
        provider,
    );
    esi.push = Some(push);
    Arc::new(esi)
}

fn connect_read(esi: &Esi, id: u64) -> (Uuid, String) {
    let mut g = grant("read-access-token", "read-refresh-token", 3600);
    g.identity = Character {
        id,
        name: format!("Pilot {id}"),
    };
    let AttemptStatus::Connected { connection, .. } = esi.store().unwrap().connect(g) else {
        unreachable!()
    };
    (Uuid::parse_str(&connection).unwrap(), connection)
}

pub(super) fn sample_prepared(
    ws: u64,
    rev: u64,
    name: &str,
    cargo_qty: u64,
    notes: &str,
) -> PreparedEsiPush {
    let body = format!(
        r#"{{"name": "{name}", "ship_type_id": 602, "description": "{notes}", "items": [{{"flag": "Cargo", "quantity": {cargo_qty}, "type_id": 210}}]}}"#
    );
    let eft_text = format!("[Kestrel, {name}]\n\nScourge Light Missile x{cargo_qty}");
    PreparedEsiPush {
        workspace: ws,
        revision: rev,
        loaded_charges: cargo_qty > 0,
        include_notes: !notes.is_empty(),
        body,
        eft_text,
        ship_type_id: 602,
        ship_name: "Kestrel".into(),
        origin: "eft".into(),
        final_name: name.into(),
        name_truncated: false,
        description_for_browser: notes.into(),
        notes_truncated: false,
        items: vec![EsiPushItem {
            flag: "Cargo".into(),
            type_id: 210,
            name: "Scourge Light Missile".into(),
            quantity: cargo_qty,
            is_loaded_magazine: true,
        }],
        differences: vec!["Magazines moved to Cargo.".into()],
        warnings: vec!["EVE omits activation state.".into()],
        fitting_diagnostics: Vec::new(),
    }
}

fn pilot(id: u64, name: &str) -> Character {
    Character {
        id,
        name: name.into(),
    }
}

fn target(
    origin_connection_id: Uuid,
    character: Character,
    inputs: Vec<PushFitInput>,
) -> PrepareTarget {
    PrepareTarget {
        origin_connection_id,
        character,
        inputs,
    }
}

pub(super) fn url_token_from(url: &str) -> push::UrlToken {
    push::UrlToken::parse(url.rsplit('/').next().unwrap()).unwrap()
}

fn sha256_bytes(secret: &str) -> [u8; 32] {
    Sha256::digest(secret.as_bytes()).into()
}

async fn wait_settled(esi: &Esi, review_id: &str, char_id: u64) -> push::PushReviewStatus {
    let push = esi.push.as_ref().unwrap();
    for _ in 0..500 {
        let status = push.status(review_id, char_id).unwrap();
        if status.phase == ReviewPhase::Settled {
            return status;
        }
        tokio::task::yield_now().await;
    }
    panic!("review did not settle")
}

async fn authorize_and_handoff(
    esi: &Esi,
    push: &PushManager,
    provider: &PushFakeEve,
    url_token: push::UrlToken,
    char_id: u64,
    selected: Vec<usize>,
    token_expires_at: Instant,
) -> push::HandoffResponse {
    let secret = random_secret().unwrap();
    let page = push.selection_page(url_token).unwrap().unwrap();
    let auth = esi
        .push_authorize(
            url_token,
            AuthorizeRequest {
                form_token: page.authorize_form_token,
                secret_digest: sha256_bytes(&secret),
                channel: random_secret().unwrap(),
                selected_indices: selected,
            },
        )
        .unwrap();
    let state = auth
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    provider.with_write_grant(char_id, ScopeSet::WriteOnly, token_expires_at, false);
    let Some(push::PushCallbackOutcome::Ready { receipt, .. }) =
        esi.push_callback(&state, &ConsentCallback::Code("c")).await
    else {
        panic!("expected ready handoff")
    };
    esi.push_handoff(url_token, &secret, &receipt).unwrap()
}

#[test]
fn push_selection_callback_scope_isolation_and_single_post_per_selected_fit() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        let push = Arc::new(PushManager::with_clock(
            PushConfig::default(),
            clock.clone(),
        ));
        let esi = push_service(provider.clone(), push.clone());
        let (conn_id, _) = connect_read(&esi, 123);

        let listing = serde_json::to_value(
            esi.query(ConnectionQuery::Session {
                operation: SessionOperation::List,
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(listing["push_on_demand"], true);
        assert_eq!(listing["active_reviews"], json!([]));
        assert_eq!(
            listing["connections"][0]["granted_scopes"],
            json!(provider::SCOPES)
        );

        let inputs = vec![
            PushFitInput {
                workspace: 1,
                revision: 1,
                loaded_charges: true,
                include_notes: true,
            },
            PushFitInput {
                workspace: 2,
                revision: 2,
                loaded_charges: true,
                include_notes: false,
            },
            PushFitInput {
                workspace: 3,
                revision: 3,
                loaded_charges: false,
                include_notes: false,
            },
        ];
        let cancel = CancellationToken::new();
        let preview = esi
            .prepare_push_review_with(
                &push,
                target(conn_id, pilot(123, "Pilot 123"), inputs),
                &cancel,
                |input| {
                    let qty = match input.revision {
                        1 => 160,
                        2 => 80,
                        _ => 40,
                    };
                    Ok(sample_prepared(
                        input.workspace,
                        input.revision,
                        &format!("Kestrel {qty}"),
                        qty,
                        if input.include_notes {
                            "SECRET_PRIVATE_NOTE"
                        } else {
                            ""
                        },
                    ))
                },
                |_| true,
            )
            .unwrap();
        assert_eq!(preview.status, "pending");
        assert_eq!(preview.review_timeout_seconds, 300);
        assert_eq!(preview.push_timeout_seconds, 300);
        assert!(
            !serde_json::to_string(&preview)
                .unwrap()
                .contains("SECRET_PRIVATE_NOTE")
        );

        let listed = push.list_active().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].review_id, preview.review_id);
        assert_eq!(listed[0].phase, ReviewPhase::PendingSelection);

        // Concurrent preview for the same character returns review_in_progress.
        let conflict = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 9,
                        revision: 9,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &cancel,
                |_| Ok(sample_prepared(9, 9, "Other", 1, "")),
                |_| true,
            )
            .unwrap_err();
        assert_eq!(conflict.code, "review_in_progress");

        let url_token = url_token_from(&preview.review_url);
        let page = push.selection_page(url_token).unwrap().unwrap();
        let (bytes_before_select, accounted) = push.snapshot_bytes();
        assert_eq!(bytes_before_select, accounted);

        // Start a concurrent ordinary read sign-in attempt to compare OAuth parameters and test
        // bidirectional callback swapping.
        let read_begin = esi.begin().unwrap();
        let read_start =
            Uuid::parse_str(read_begin.sign_in_url.rsplit('/').next().unwrap()).unwrap();
        let read_auth_url = esi.start_authorization(read_start, false).unwrap();
        let query = |url: &reqwest::Url, key: &str| {
            url.query_pairs()
                .find(|(k, _)| k == key)
                .unwrap()
                .1
                .into_owned()
        };

        // Select fits 0 and 2 (skipping fit 1).
        let browser_secret = random_secret().unwrap();
        let channel = random_secret().unwrap();
        let auth_url = esi
            .push_authorize(
                url_token,
                AuthorizeRequest {
                    form_token: page.authorize_form_token,
                    secret_digest: sha256_bytes(&browser_secret),
                    channel: channel.clone(),
                    selected_indices: vec![0, 2],
                },
            )
            .unwrap();
        assert_eq!(
            query(&auth_url, "client_id"),
            query(&read_auth_url, "client_id")
        );
        assert_eq!(
            query(&auth_url, "redirect_uri"),
            query(&read_auth_url, "redirect_uri")
        );
        assert_eq!(query(&read_auth_url, "scope"), provider::SCOPES.join(" "));
        assert_eq!(query(&auth_url, "scope"), provider::WRITE_SCOPE);
        let state = query(&auth_url, "state");
        let read_state = query(&read_auth_url, "state");
        assert_ne!(state, read_state);
        assert_ne!(
            query(&auth_url, "code_challenge"),
            query(&read_auth_url, "code_challenge")
        );
        let (bytes_after_select, accounted) = push.snapshot_bytes();
        assert_eq!(bytes_after_select, accounted);
        assert!(bytes_after_select < bytes_before_select);

        // Unselected workspace 2 can now be released without stopping the batch.
        push.release_workspace(2, || Ok(())).unwrap();
        assert_eq!(
            push.status(&preview.review_id, 123).unwrap().phase,
            ReviewPhase::Authorizing
        );

        // Bidirectional callback swap: push state cannot match read attempt, and active read
        // state cannot match push review.
        assert!(
            esi.callback(&state, ConsentCallback::Code("code"))
                .await
                .is_err()
        );
        assert!(
            esi.push_callback(&read_state, &ConsentCallback::Code("code"))
                .await
                .is_none()
        );
        assert!(matches!(
            esi.status(&read_begin.attempt, true).unwrap(),
            AttemptStatus::Cancelled
        ));

        // Callback exchanges write-only grant (with refresh token that must be discarded).
        provider.with_write_grant(
            123,
            ScopeSet::WriteOnly,
            clock.now() + Duration::from_secs(1200),
            true,
        );
        let Some(push::PushCallbackOutcome::Ready {
            channel: out_ch,
            receipt,
        }) = esi
            .push_callback(&state, &ConsentCallback::Code("code"))
            .await
        else {
            panic!("expected ready handoff");
        };
        assert_eq!(out_ch, channel);
        // Replaying the callback must fail to match.
        assert!(
            esi.push_callback(&state, &ConsentCallback::Code("code"))
                .await
                .is_none()
        );

        // Wrong browser secret fails handoff.
        assert!(
            esi.push_handoff(url_token, "wrong-secret", &receipt)
                .is_err()
        );
        let handoff = esi
            .push_handoff(url_token, &browser_secret, &receipt)
            .unwrap();
        assert_eq!(handoff.selected_indices, vec![0, 2]);
        assert_eq!(handoff.fits.len(), 2);
        assert_eq!(handoff.fits[0].description, "SECRET_PRIVATE_NOTE");
        // Reopening the link after sign-in starts shows read-only progress only.
        assert!(push.selection_page(url_token).unwrap().is_none());

        // Altered selection rejected.
        assert!(
            esi.push_approve(
                url_token,
                &handoff.tab_secret,
                &handoff.approval_token,
                &[0, 1]
            )
            .is_err()
        );

        // Queue two 201 replies.
        provider.post_replies.lock().unwrap().push_back(Ok(17));
        provider.post_replies.lock().unwrap().push_back(Ok(18));

        // Race two identical approvals -> exactly one worker and one POST per selected fit.
        let runtime = tokio::runtime::Handle::current();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let approve = || {
                let _entered = runtime.enter();
                barrier.wait();
                esi.push_approve(
                    url_token,
                    &handoff.tab_secret,
                    &handoff.approval_token,
                    &[0, 2],
                )
                .unwrap()
            };
            let first = scope.spawn(approve);
            let second = approve();
            assert_eq!(first.join().unwrap().phase, second.phase);
        });

        let settled = wait_settled(&esi, &preview.review_id, 123).await;
        assert_eq!(settled.stop_reason, Some(StopReason::Completed));
        assert_eq!(settled.counts.created, 2);
        assert_eq!(settled.counts.excluded, 1);
        assert_eq!(settled.fits[0].fitting_id, Some(17));
        assert_eq!(settled.fits[1].status, EntryStatus::Excluded);
        assert_eq!(settled.fits[2].fitting_id, Some(18));
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 2);
        // Active review list omits settled reviews.
        assert!(push.list_active().unwrap().is_empty());
        // Original read connection stayed untouched and read-only.
        assert_eq!(
            esi.connection(&conn_id.to_string()).unwrap().scope,
            ScopeSet::Read
        );
    });
}

#[test]
fn push_rejects_combined_scope_read_scope_and_character_mismatch_on_callback() {
    test_runtime().block_on(async {
        for (label, char_id, scope, expected_reason) in [
            (
                "combined",
                123,
                ScopeSet::ReadAndWrite,
                StopReason::ScopeMismatch,
            ),
            ("read_only", 123, ScopeSet::Read, StopReason::ScopeRefused),
            (
                "wrong_char",
                999,
                ScopeSet::WriteOnly,
                StopReason::CharacterMismatch,
            ),
        ] {
            let clock = ManualClock::new();
            let provider = Arc::new(PushFakeEve::default());
            provider.with_write_grant(char_id, scope, clock.now() + Duration::from_secs(600), true);
            let push = Arc::new(PushManager::with_clock(PushConfig::default(), clock));
            let esi = push_service(provider.clone(), push.clone());
            let (conn_id, _) = connect_read(&esi, 123);
            let preview = esi
                .prepare_push_review_with(
                    &push,
                    target(
                        conn_id,
                        pilot(123, "Pilot 123"),
                        vec![PushFitInput {
                            workspace: 1,
                            revision: 1,
                            loaded_charges: false,
                            include_notes: false,
                        }],
                    ),
                    &CancellationToken::new(),
                    |i| Ok(sample_prepared(i.workspace, i.revision, "Fit", 0, "")),
                    |_| true,
                )
                .unwrap();
            let url_token = url_token_from(&preview.review_url);
            let page = push.selection_page(url_token).unwrap().unwrap();
            let auth = esi
                .push_authorize(
                    url_token,
                    AuthorizeRequest {
                        form_token: page.authorize_form_token,
                        secret_digest: sha256_bytes(&random_secret().unwrap()),
                        channel: random_secret().unwrap(),
                        selected_indices: vec![0],
                    },
                )
                .unwrap();
            let state = auth
                .query_pairs()
                .find(|(k, _)| k == "state")
                .unwrap()
                .1
                .into_owned();
            let outcome = esi
                .push_callback(&state, &ConsentCallback::Code("code"))
                .await;
            match expected_reason {
                StopReason::ScopeMismatch => assert!(
                    matches!(
                        outcome,
                        Some(push::PushCallbackOutcome::CombinedScopeRejected)
                    ),
                    "{label}"
                ),
                StopReason::ScopeRefused => assert!(
                    matches!(outcome, Some(push::PushCallbackOutcome::ScopeRefused)),
                    "{label}"
                ),
                _ => assert!(
                    matches!(outcome, Some(push::PushCallbackOutcome::Unavailable)),
                    "{label}"
                ),
            }
            let status = push.status(&preview.review_id, 123).unwrap();
            assert_eq!(status.phase, ReviewPhase::Settled, "{label}");
            assert_eq!(status.stop_reason, Some(expected_reason), "{label}");
            let detail = status.stop_detail.as_deref().unwrap_or("");
            assert!(
                !detail.is_empty(),
                "{label} must explain why nothing was sent"
            );
            if matches!(
                expected_reason,
                StopReason::ScopeRefused | StopReason::ScopeMismatch
            ) {
                assert!(detail.contains("esi-fittings.write_fittings.v1"), "{label}");
                assert!(detail.contains("eft"), "{label}");
            }
            if expected_reason == StopReason::ScopeMismatch {
                assert!(detail.contains("combined"), "{label}");
            }
            assert!(provider.post_bodies.lock().unwrap().is_empty(), "{label}");
        }
    });
}

#[test]
fn uncertain_outcome_blocks_future_creation_across_expiry_and_reconnect_until_acked() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        let push = Arc::new(PushManager::with_clock(
            PushConfig::default(),
            clock.clone(),
        ));
        let esi = push_service(provider.clone(), push.clone());
        let (conn_id, conn_str) = connect_read(&esi, 123);

        let prepare = |esi: &Esi, conn: Uuid, rev: u64, count: usize| {
            let inputs = (0..count)
                .map(|i| PushFitInput {
                    workspace: 1,
                    revision: rev + i as u64,
                    loaded_charges: false,
                    include_notes: false,
                })
                .collect();
            esi.prepare_push_review_with(
                &push,
                target(conn, pilot(123, "Pilot 123"), inputs),
                &CancellationToken::new(),
                |input| {
                    Ok(sample_prepared(
                        1,
                        input.revision,
                        &format!("K{}", input.revision),
                        input.revision,
                        "",
                    ))
                },
                |_| true,
            )
            .unwrap()
        };

        let p1 = prepare(&esi, conn_id, 1, 3);
        let t1 = url_token_from(&p1.review_url);
        let h1 = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t1,
            123,
            vec![0, 1, 2],
            clock.now() + Duration::from_secs(600),
        )
        .await;

        provider.post_replies.lock().unwrap().push_back(Ok(17));
        provider
            .post_replies
            .lock()
            .unwrap()
            .push_back(Err(PostFittingError::unknown(fittings::unconfirmed())));
        esi.push_approve(t1, &h1.tab_secret, &h1.approval_token, &[0, 1, 2])
            .unwrap();
        let settled = wait_settled(&esi, &p1.review_id, 123).await;
        assert_eq!(settled.stop_reason, Some(StopReason::OutcomeUnknown));
        assert!(settled.needs_in_game_check);
        assert_eq!(settled.fits[0].status, EntryStatus::Created);
        assert_eq!(settled.fits[0].fitting_id, Some(17));
        assert_eq!(settled.fits[1].status, EntryStatus::OutcomeUnknown);
        assert_eq!(settled.fits[2].status, EntryStatus::NotSent);

        // Expire detailed results and release old handle; slot frees, block survives!
        clock.advance(Duration::from_secs(300));
        esi.release(&conn_str).await.unwrap();
        assert_eq!(
            push.status(&p1.review_id, 123).unwrap_err().code,
            "review_unavailable"
        );
        assert_eq!(push.slot_count(conn_id), 0);
        let (proc_bytes, accounted) = push.snapshot_bytes();
        assert_eq!(proc_bytes, accounted);
        assert!(proc_bytes > 0);

        // A different pilot is isolated from pilot 123's block and cannot clear it.
        let (other_conn, _) = connect_read(&esi, 456);
        let other_p = esi
            .prepare_push_review_with(
                &push,
                target(
                    other_conn,
                    pilot(456, "Pilot 456"),
                    vec![PushFitInput {
                        workspace: 9,
                        revision: 9,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |_| Ok(sample_prepared(9, 9, "OtherPilot", 1, "")),
                |_| true,
            )
            .unwrap();
        assert!(!other_p.needs_in_game_check);
        let other_t = url_token_from(&other_p.review_url);
        let other_h = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            other_t,
            456,
            vec![0],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        assert!(!other_h.needs_in_game_check);
        assert!(other_h.ack_token.is_none());
        provider.post_replies.lock().unwrap().push_back(Ok(4560));
        esi.push_approve(other_t, &other_h.tab_secret, &other_h.approval_token, &[0])
            .unwrap();
        let other_settled = wait_settled(&esi, &other_p.review_id, 456).await;
        assert_eq!(other_settled.stop_reason, Some(StopReason::Completed));
        assert!(!other_settled.needs_in_game_check);

        // Reconnect pilot 123 and prepare a new review -> still blocked until acknowledged in verified tab.
        let (conn2, _) = connect_read(&esi, 123);
        let p2 = prepare(&esi, conn2, 10, 1);
        assert!(p2.needs_in_game_check);
        assert_eq!(p2.unresolved_check.unwrap().entry_position, 2);
        let t2 = url_token_from(&p2.review_url);
        let h2 = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t2,
            123,
            vec![0],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        assert!(h2.needs_in_game_check);
        let ack_token = h2.ack_token.unwrap();
        // Another pilot's tab secret cannot acknowledge pilot 123's block.
        assert!(
            push.acknowledge_by_tab(t2, &other_h.tab_secret, &ack_token)
                .is_err()
        );
        assert_eq!(
            esi.push_approve(t2, &h2.tab_secret, &h2.approval_token, &[0])
                .unwrap_err()
                .code,
            "needs_in_game_check"
        );
        push.acknowledge_by_tab(t2, &h2.tab_secret, &ack_token)
            .unwrap();
        // Replay rejected; acknowledgement itself sent zero POSTs (count still 3: 2 for pilot 123 + 1 for pilot 456).
        assert!(
            push.acknowledge_by_tab(t2, &h2.tab_secret, &ack_token)
                .is_err()
        );
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 3);

        provider.post_replies.lock().unwrap().push_back(Ok(99));
        esi.push_approve(t2, &h2.tab_secret, &h2.approval_token, &[0])
            .unwrap();
        let settled2 = wait_settled(&esi, &p2.review_id, 123).await;
        assert_eq!(settled2.stop_reason, Some(StopReason::Completed));
        assert!(!settled2.needs_in_game_check);
    });
}

#[test]
fn acknowledgement_cannot_clear_a_different_uncertain_send() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        let push = Arc::new(PushManager::with_clock(
            PushConfig::default(),
            clock.clone(),
        ));
        let esi = push_service(provider.clone(), push.clone());
        let (conn, _) = connect_read(&esi, 123);
        let mut previous: Option<(push::UrlToken, String, String)> = None;
        for revision in [1, 2] {
            let preview = esi
                .prepare_push_review_with(
                    &push,
                    target(
                        conn,
                        pilot(123, "Pilot"),
                        vec![PushFitInput {
                            workspace: 1,
                            revision,
                            loaded_charges: false,
                            include_notes: false,
                        }],
                    ),
                    &CancellationToken::new(),
                    |_| Ok(sample_prepared(1, revision, "K", 1, "")),
                    |_| true,
                )
                .unwrap();
            let url = url_token_from(&preview.review_url);
            let tab = authorize_and_handoff(
                &esi,
                &push,
                &provider,
                url,
                123,
                vec![0],
                clock.now() + Duration::from_secs(600),
            )
            .await;
            if let Some(ack) = tab.ack_token {
                push.acknowledge_by_tab(url, &tab.tab_secret, &ack).unwrap();
            }
            provider
                .post_replies
                .lock()
                .unwrap()
                .push_back(Err(PostFittingError::unknown(fittings::unconfirmed())));
            esi.push_approve(url, &tab.tab_secret, &tab.approval_token, &[0])
                .unwrap();
            assert!(
                wait_settled(&esi, &preview.review_id, 123)
                    .await
                    .needs_in_game_check
            );
            if let Some((old_url, old_secret, old_ack)) = previous.take() {
                assert!(
                    push.acknowledge_by_tab(old_url, &old_secret, &old_ack)
                        .is_err()
                );
                assert!(
                    push.status(&preview.review_id, 123)
                        .unwrap()
                        .needs_in_game_check
                );
                assert!(
                    push.verified_status_by_url(old_url, &old_secret)
                        .unwrap()
                        .ack_token
                        .is_none()
                );
            }
            let ack = push
                .verified_status_by_url(url, &tab.tab_secret)
                .unwrap()
                .ack_token
                .unwrap();
            previous = Some((url, tab.tab_secret, ack));
        }
    });
}

#[test]
fn publication_checks_workspace_and_starts_review_time_after_preparation() {
    let clock = ManualClock::new();
    let push = Arc::new(PushManager::with_clock(
        PushConfig::default(),
        clock.clone(),
    ));
    let esi = push_service(Arc::new(PushFakeEve::default()), push.clone());
    let (conn, _) = connect_read(&esi, 123);
    let prepare = |exists| {
        esi.prepare_push_review_with(
            &push,
            target(
                conn,
                pilot(123, "Pilot"),
                vec![PushFitInput {
                    workspace: 1,
                    revision: 1,
                    loaded_charges: false,
                    include_notes: false,
                }],
            ),
            &CancellationToken::new(),
            |_| {
                clock.advance(Duration::from_secs(20));
                Ok(sample_prepared(1, 1, "K", 1, ""))
            },
            |_| exists,
        )
    };
    assert_eq!(prepare(false).unwrap_err().code, "unknown_workspace");
    assert_eq!(push.slot_count(conn), 0);
    assert_eq!(push.snapshot_bytes(), (0, 0));
    let review = prepare(true).unwrap();
    assert_eq!(review.remaining_seconds, 300);
    // No client activity until after both the review and retention deadlines.
    clock.advance(Duration::from_secs(601));
    assert_eq!(
        push.status(&review.review_id, 123).unwrap_err().code,
        "review_unavailable"
    );
    assert_eq!(push.slot_count(conn), 0);
}

#[test]
fn idle_review_releases_payload_without_status_requests() {
    test_runtime().block_on(async {
        let push = Arc::new(PushManager::new(PushConfig {
            review_timeout: Duration::from_millis(50),
            ..Default::default()
        }));
        let worker = push.clone();
        let task = tokio::spawn(async move { worker.expire_idle().await });
        tokio::task::yield_now().await;
        let esi = push_service(Arc::new(PushFakeEve::default()), push.clone());
        let (conn, _) = connect_read(&esi, 123);
        esi.prepare_push_review_with(
            &push,
            target(
                conn,
                pilot(123, "Pilot"),
                vec![PushFitInput {
                    workspace: 1,
                    revision: 1,
                    loaded_charges: false,
                    include_notes: false,
                }],
            ),
            &CancellationToken::new(),
            |_| Ok(sample_prepared(1, 1, "K", 1, "")),
            |_| true,
        )
        .unwrap();
        // snapshot_bytes only reads counters and never runs expiry itself.
        let before = push.snapshot_bytes().0;
        tokio::time::timeout(Duration::from_secs(3), async {
            while push.snapshot_bytes().0 == before {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(push.slot_count(conn), 1);
        assert!(push.snapshot_bytes().0 < before);
        task.abort();
    });
}

#[test]
fn rate_limit_tracks_retry_after_countdown_and_omits_unknown_delay() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        let push = Arc::new(PushManager::with_clock(
            PushConfig::default(),
            clock.clone(),
        ));
        let esi = push_service(provider.clone(), push.clone());
        let (conn_id, _) = connect_read(&esi, 123);

        let p = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![
                        PushFitInput {
                            workspace: 1,
                            revision: 1,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: 1,
                            revision: 2,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: 1,
                            revision: 3,
                            loaded_charges: false,
                            include_notes: false,
                        },
                    ],
                ),
                &CancellationToken::new(),
                |i| {
                    Ok(sample_prepared(
                        1,
                        i.revision,
                        &format!("R{}", i.revision),
                        i.revision,
                        "",
                    ))
                },
                |_| true,
            )
            .unwrap();
        let t = url_token_from(&p.review_url);
        let h = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t,
            123,
            vec![0, 1, 2],
            clock.now() + Duration::from_secs(600),
        )
        .await;

        provider.post_replies.lock().unwrap().push_back(Ok(11));
        provider
            .post_replies
            .lock()
            .unwrap()
            .push_back(Err(PostFittingError::rate_limited(
                issue("esi_rate_limited", "provider", "Rate limited.", false),
                Some(60),
                clock.now() - Duration::from_secs(5),
            )));
        esi.push_approve(t, &h.tab_secret, &h.approval_token, &[0, 1, 2])
            .unwrap();
        let settled = wait_settled(&esi, &p.review_id, 123).await;
        assert_eq!(settled.stop_reason, Some(StopReason::RateLimited));
        assert_eq!(settled.fits[0].fitting_id, Some(11));
        assert_eq!(settled.fits[1].retry_after_seconds, Some(60));
        assert_eq!(settled.fits[1].retry_remaining_seconds, Some(55));
        assert_eq!(settled.fits[2].status, EntryStatus::NotSent);

        clock.advance(Duration::from_secs(10));
        let poll15 = push.status(&p.review_id, 123).unwrap();
        assert_eq!(poll15.fits[1].retry_after_seconds, Some(60));
        assert_eq!(poll15.fits[1].retry_remaining_seconds, Some(45));

        clock.advance(Duration::from_secs(50));
        let poll65 = push.status(&p.review_id, 123).unwrap();
        assert_eq!(poll65.fits[1].retry_after_seconds, Some(60));
        assert_eq!(poll65.fits[1].retry_remaining_seconds, Some(0));

        // Delay beyond 300 s result retention expires at 5 min without extending retention or retrying.
        let p_long = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 10,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |i| Ok(sample_prepared(1, i.revision, "LongWait", 10, "")),
                |_| true,
            )
            .unwrap();
        let t_long = url_token_from(&p_long.review_url);
        let h_long = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_long,
            123,
            vec![0],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        provider
            .post_replies
            .lock()
            .unwrap()
            .push_back(Err(PostFittingError::rate_limited(
                issue("esi_rate_limited", "provider", "Long delay.", false),
                Some(900),
                clock.now(),
            )));
        esi.push_approve(t_long, &h_long.tab_secret, &h_long.approval_token, &[0])
            .unwrap();
        let st_long = wait_settled(&esi, &p_long.review_id, 123).await;
        assert_eq!(st_long.stop_reason, Some(StopReason::RateLimited));
        assert_eq!(st_long.fits[0].retry_after_seconds, Some(900));
        assert_eq!(st_long.fits[0].retry_remaining_seconds, Some(900));
        assert_eq!(st_long.remaining_seconds, 300);
        clock.advance(Duration::from_secs(100));
        let mid_long = push.status(&p_long.review_id, 123).unwrap();
        assert_eq!(mid_long.fits[0].retry_remaining_seconds, Some(800));
        assert_eq!(mid_long.remaining_seconds, 200);
        clock.advance(Duration::from_secs(200));
        assert_eq!(
            push.status(&p_long.review_id, 123).unwrap_err().code,
            "review_unavailable"
        );

        // Retry-After: 0 is preserved explicitly as Some(0), distinct from unknown/omitted delay.
        let p_zero = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 11,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |i| Ok(sample_prepared(1, i.revision, "ZeroWait", 11, "")),
                |_| true,
            )
            .unwrap();
        let t_zero = url_token_from(&p_zero.review_url);
        let h_zero = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_zero,
            123,
            vec![0],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        provider
            .post_replies
            .lock()
            .unwrap()
            .push_back(Err(PostFittingError::rate_limited(
                issue("esi_rate_limited", "provider", "Zero delay.", false),
                Some(0),
                clock.now(),
            )));
        esi.push_approve(t_zero, &h_zero.tab_secret, &h_zero.approval_token, &[0])
            .unwrap();
        let st_zero = wait_settled(&esi, &p_zero.review_id, 123).await;
        assert_eq!(st_zero.fits[0].retry_after_seconds, Some(0));
        assert_eq!(st_zero.fits[0].retry_remaining_seconds, Some(0));
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 4);
    });
}

#[test]
fn independent_deadlines_honor_custom_durations_and_exact_boundaries() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        let cfg = PushConfig {
            review_timeout: Duration::from_secs(1800),
            push_timeout: Duration::from_secs(1200),
        };
        let push = Arc::new(PushManager::with_clock(cfg, clock.clone()));
        let esi = push_service(provider.clone(), push.clone());
        let (conn_id, _) = connect_read(&esi, 123);

        let p = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |i| Ok(sample_prepared(1, i.revision, "Long", 1, "")),
                |_| true,
            )
            .unwrap();
        assert_eq!(p.review_timeout_seconds, 1800);
        assert_eq!(p.push_timeout_seconds, 1200);
        assert_eq!(p.remaining_seconds, 1800);

        // Start sign-in at 26:00 -> only 4 minutes left (review cutoff beats 5-min sign-in).
        clock.advance(Duration::from_secs(26 * 60));
        let t = url_token_from(&p.review_url);
        let h = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t,
            123,
            vec![0],
            clock.now() + Duration::from_secs(3600),
        )
        .await;

        // Approve 1 second before review expiry (29:59) -> review deadline retired, full 20 min push granted!
        clock.advance(Duration::from_secs(3 * 60 + 59));
        provider.post_replies.lock().unwrap().push_back(Ok(77));
        let approved = esi
            .push_approve(t, &h.tab_secret, &h.approval_token, &[0])
            .unwrap();
        assert_eq!(approved.phase, ReviewPhase::Approved);
        assert_eq!(approved.remaining_seconds, 1200);
        // Crossing old review deadline (30:00) must NOT cancel the approved batch.
        clock.advance(Duration::from_secs(5));
        let settled = wait_settled(&esi, &p.review_id, 123).await;
        assert_eq!(settled.stop_reason, Some(StopReason::Completed));
        assert_eq!(settled.fits[0].fitting_id, Some(77));

        // Second review: approve exactly at review deadline -> rejected with zero sends.
        let p2 = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 2,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |i| Ok(sample_prepared(1, i.revision, "Boundary", 2, "")),
                |_| true,
            )
            .unwrap();
        let t2 = url_token_from(&p2.review_url);
        let h2 = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t2,
            123,
            vec![0],
            clock.now() + Duration::from_secs(3600),
        )
        .await;
        clock.advance(Duration::from_secs(1800));
        assert!(
            esi.push_approve(t2, &h2.tab_secret, &h2.approval_token, &[0])
                .is_err()
        );
        let expired = push.status(&p2.review_id, 123).unwrap();
        assert_eq!(expired.stop_reason, Some(StopReason::ReviewExpired));
        assert!(
            expired
                .stop_detail
                .as_deref()
                .unwrap()
                .contains("review deadline")
        );
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 1);
    });
}

#[test]
fn duplicate_bodies_and_memory_budgets_fail_cleanly_without_leaking_reservations() {
    let clock = ManualClock::new();
    let provider = Arc::new(PushFakeEve::default());
    let dup_push = Arc::new(PushManager::with_budgets(
        PushConfig::default(),
        clock.clone(),
        32_768,
        32_768,
    ));
    let dup_esi = push_service(provider.clone(), dup_push.clone());
    let (dup_conn, _) = connect_read(&dup_esi, 123);

    // Identical final payloads from different revisions fail with both positions.
    let dup = dup_esi
        .prepare_push_review_with(
            &dup_push,
            target(
                dup_conn,
                pilot(123, "Pilot 123"),
                vec![
                    PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: false,
                    },
                    PushFitInput {
                        workspace: 2,
                        revision: 9,
                        loaded_charges: false,
                        include_notes: false,
                    },
                ],
            ),
            &CancellationToken::new(),
            |i| Ok(sample_prepared(i.workspace, i.revision, "Same", 0, "")),
            |_| true,
        )
        .unwrap_err();
    assert_eq!(dup.code, "duplicate_fitting");
    assert!(dup.detail.contains("1") && dup.detail.contains("2"));
    assert_eq!(dup_push.snapshot_bytes(), (0, 0));
    assert!(dup_push.list_active().unwrap().is_empty());

    // Both representations retain their allocated capacity until the review closes.
    for pad_eft in [false, true] {
        let padded = dup_esi
            .prepare_push_review_with(
                &dup_push,
                target(
                    dup_conn,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |_| {
                    let mut p = sample_prepared(1, 1, "Small", 0, "");
                    if pad_eft {
                        p.eft_text.reserve(32_768);
                    } else {
                        p.body.reserve(32_768);
                    }
                    Ok(p)
                },
                |_| true,
            )
            .unwrap_err();
        assert_eq!(padded.code, "resource_limit");
        assert_eq!(dup_push.snapshot_bytes(), (0, 0));
    }

    // Measure exact single-fit cost and verify exact limit succeeds while limit - 1 fails.
    let sample = sample_prepared(1, 1, "Exact", 0, "");
    let one_fit_cost = {
        let probe_push = Arc::new(PushManager::with_budgets(
            PushConfig::default(),
            clock.clone(),
            32_768,
            32_768,
        ));
        let probe_esi = push_service(provider.clone(), probe_push.clone());
        let (c, _) = connect_read(&probe_esi, 123);
        let _ = probe_esi
            .prepare_push_review_with(
                &probe_push,
                target(
                    c,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |_| Ok(sample_prepared(1, 1, "Exact", 0, "")),
                |_| true,
            )
            .unwrap();
        let (proc_bytes, accounted) = probe_push.snapshot_bytes();
        assert_eq!(proc_bytes, accounted);
        assert!(proc_bytes >= sample.retained_bytes() + provider::MAX_TOKEN_BYTES);
        proc_bytes
    };

    let exact_push = Arc::new(PushManager::with_budgets(
        PushConfig::default(),
        clock.clone(),
        one_fit_cost,
        one_fit_cost,
    ));
    let exact_esi = push_service(provider.clone(), exact_push.clone());
    let (exact_conn, _) = connect_read(&exact_esi, 123);
    assert!(
        exact_esi
            .prepare_push_review_with(
                &exact_push,
                target(
                    exact_conn,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |_| Ok(sample_prepared(1, 1, "Exact", 0, "")),
                |_| true,
            )
            .is_ok()
    );
    assert_eq!(exact_push.snapshot_bytes(), (one_fit_cost, one_fit_cost));

    let tight_review_push = Arc::new(PushManager::with_budgets(
        PushConfig::default(),
        clock.clone(),
        one_fit_cost - 1,
        32_768,
    ));
    let tight_review_esi = push_service(provider.clone(), tight_review_push.clone());
    let (tc, _) = connect_read(&tight_review_esi, 123);
    let over = tight_review_esi
        .prepare_push_review_with(
            &tight_review_push,
            target(
                tc,
                pilot(123, "Pilot 123"),
                vec![PushFitInput {
                    workspace: 1,
                    revision: 1,
                    loaded_charges: false,
                    include_notes: false,
                }],
            ),
            &CancellationToken::new(),
            |_| Ok(sample_prepared(1, 1, "Exact", 0, "")),
            |_| true,
        )
        .unwrap_err();
    assert_eq!(over.code, "resource_limit");
    assert!(over.detail.contains("per_review"));
    assert_eq!(tight_review_push.snapshot_bytes(), (0, 0));
    assert_eq!(tight_review_push.slot_count(tc), 0);

    let tight_proc_push = Arc::new(PushManager::with_budgets(
        PushConfig::default(),
        clock,
        32_768,
        one_fit_cost - 1,
    ));
    let tight_proc_esi = push_service(provider, tight_proc_push.clone());
    let (pc, _) = connect_read(&tight_proc_esi, 123);
    let over_proc = tight_proc_esi
        .prepare_push_review_with(
            &tight_proc_push,
            target(
                pc,
                pilot(123, "Pilot 123"),
                vec![PushFitInput {
                    workspace: 1,
                    revision: 1,
                    loaded_charges: false,
                    include_notes: false,
                }],
            ),
            &CancellationToken::new(),
            |_| Ok(sample_prepared(1, 1, "Exact", 0, "")),
            |_| true,
        )
        .unwrap_err();
    assert_eq!(over_proc.code, "resource_limit");
    assert!(over_proc.detail.contains("process"));
    assert_eq!(tight_proc_push.snapshot_bytes(), (0, 0));
    assert_eq!(tight_proc_push.slot_count(pc), 0);
}

#[test]
fn thirty_fit_batch_uses_eighth_slot_and_unknown_429_and_503_behave_distinctly() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        let push = Arc::new(PushManager::with_clock(
            PushConfig::default(),
            clock.clone(),
        ));
        let esi = push_service(provider.clone(), push.clone());
        let (conn_id, _) = connect_read(&esi, 123);

        // Fill 7 confirmation slots with cancelled reviews.
        for slot in 0..7 {
            let p = esi
                .prepare_push_review_with(
                    &push,
                    target(
                        conn_id,
                        pilot(123, "Pilot 123"),
                        vec![PushFitInput {
                            workspace: 1,
                            revision: slot,
                            loaded_charges: false,
                            include_notes: false,
                        }],
                    ),
                    &CancellationToken::new(),
                    |i| {
                        Ok(sample_prepared(
                            1,
                            i.revision,
                            &format!("S{}", i.revision),
                            i.revision,
                            "",
                        ))
                    },
                    |_| true,
                )
                .unwrap();
            push.cancel(&p.review_id, 123).unwrap();
        }
        assert_eq!(push.slot_count(conn_id), 7);

        // Eighth slot holds a 30-fit batch with one authorization and 30 ordered POSTs.
        // Measure preview latency and retained bytes at 8-slot capacity and after settlement.
        let inputs: Vec<_> = (0..30)
            .map(|i| PushFitInput {
                workspace: 1,
                revision: 100 + i,
                loaded_charges: false,
                include_notes: false,
            })
            .collect();
        let preview_start = Instant::now();
        let batch = esi
            .prepare_push_review_with(
                &push,
                target(conn_id, pilot(123, "Pilot 123"), inputs),
                &CancellationToken::new(),
                |i| {
                    Ok(sample_prepared(
                        1,
                        i.revision,
                        &format!("B{}", i.revision),
                        i.revision,
                        "",
                    ))
                },
                |_| true,
            )
            .unwrap();
        let preview_elapsed = preview_start.elapsed();
        let (bytes_at_capacity, accounted_at_capacity) = push.snapshot_bytes();
        assert_eq!(bytes_at_capacity, accounted_at_capacity);
        assert!(bytes_at_capacity < 4 * 1024 * 1024);
        assert!(preview_elapsed < Duration::from_secs(2));
        assert_eq!(push.slot_count(conn_id), 8);
        assert_eq!(batch.fits.len(), 30);

        // Ninth slot rejected while all 8 are retained.
        let ninth = esi.prepare_push_review_with(
            &push,
            target(
                conn_id,
                pilot(123, "Pilot 123"),
                vec![PushFitInput {
                    workspace: 1,
                    revision: 999,
                    loaded_charges: false,
                    include_notes: false,
                }],
            ),
            &CancellationToken::new(),
            |i| Ok(sample_prepared(1, i.revision, "Overflow", 1, "")),
            |_| true,
        );
        assert!(ninth.is_err());

        let t = url_token_from(&batch.review_url);
        let h = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t,
            123,
            (0..30).collect(),
            clock.now() + Duration::from_secs(600),
        )
        .await;
        for id in 1..=30u64 {
            provider
                .post_replies
                .lock()
                .unwrap()
                .push_back(Ok(1000 + id));
        }
        esi.push_approve(
            t,
            &h.tab_secret,
            &h.approval_token,
            &(0..30).collect::<Vec<_>>(),
        )
        .unwrap();
        let settled = wait_settled(&esi, &batch.review_id, 123).await;
        assert_eq!(settled.stop_reason, Some(StopReason::Completed));
        assert_eq!(settled.counts.created, 30);
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 30);
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 1);
        let (bytes_after_settle, accounted_after_settle) = push.snapshot_bytes();
        assert_eq!(bytes_after_settle, accounted_after_settle);
        assert!(bytes_after_settle < bytes_at_capacity);

        // Expire all 8 results, then test 429 with unknown Retry-After omitting both fields.
        clock.advance(Duration::from_secs(300));
        let p_rl = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |i| Ok(sample_prepared(1, i.revision, "RL", 1, "")),
                |_| true,
            )
            .unwrap();
        let t_rl = url_token_from(&p_rl.review_url);
        let h_rl = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_rl,
            123,
            vec![0],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        provider
            .post_replies
            .lock()
            .unwrap()
            .push_back(Err(PostFittingError::rate_limited(
                issue("esi_rate_limited", "provider", "Unknown delay.", false),
                None,
                clock.now(),
            )));
        esi.push_approve(t_rl, &h_rl.tab_secret, &h_rl.approval_token, &[0])
            .unwrap();
        let settled_rl = wait_settled(&esi, &p_rl.review_id, 123).await;
        assert_eq!(settled_rl.stop_reason, Some(StopReason::RateLimited));
        assert!(settled_rl.fits[0].retry_after_seconds.is_none());
        assert!(settled_rl.fits[0].retry_remaining_seconds.is_none());
    });
}

#[test]
fn sign_in_timeout_beats_longer_review_and_final_inflight_reply_completes() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        let cfg = PushConfig {
            review_timeout: Duration::from_secs(1800),
            push_timeout: Duration::from_secs(10),
        };
        let push = Arc::new(PushManager::with_clock(cfg, clock.clone()));
        let esi = push_service(provider.clone(), push.clone());
        let (conn_id, _) = connect_read(&esi, 123);

        // 1. Start sign-in at 0:00 with a 30-min review -> 5-min sign-in deadline wins.
        let p1 = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |i| Ok(sample_prepared(1, i.revision, "SignIn", 1, "")),
                |_| true,
            )
            .unwrap();
        let t1 = url_token_from(&p1.review_url);
        let page1 = push.selection_page(t1).unwrap().unwrap();
        let auth1 = esi
            .push_authorize(
                t1,
                AuthorizeRequest {
                    form_token: page1.authorize_form_token,
                    secret_digest: sha256_bytes(&random_secret().unwrap()),
                    channel: random_secret().unwrap(),
                    selected_indices: vec![0],
                },
            )
            .unwrap();
        let st1 = auth1
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        clock.advance(Duration::from_secs(300));
        provider.with_write_grant(
            123,
            ScopeSet::WriteOnly,
            clock.now() + Duration::from_secs(600),
            false,
        );
        assert!(
            esi.push_callback(&st1, &ConsentCallback::Code("c"))
                .await
                .is_none()
        );
        assert_eq!(provider.exchanges.load(Ordering::SeqCst), 0);
        assert_eq!(
            push.status(&p1.review_id, 123).unwrap().stop_reason,
            Some(StopReason::SignInExpired)
        );

        // 2. Final in-flight request completes after push_timeout -> still reported completed!
        *provider.pause_post_index.lock().unwrap() = Some(0);
        let p2 = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 2,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |i| Ok(sample_prepared(1, i.revision, "Last", 2, "")),
                |_| true,
            )
            .unwrap();
        let t2 = url_token_from(&p2.review_url);
        let h2 = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t2,
            123,
            vec![0],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        provider.post_replies.lock().unwrap().push_back(Ok(501));
        esi.push_approve(t2, &h2.tab_secret, &h2.approval_token, &[0])
            .unwrap();
        provider.post_started.notified().await;
        // Advance past push_timeout while the only request is in flight.
        clock.advance(Duration::from_secs(20));
        provider.finish_post.notify_one();
        let settled2 = wait_settled(&esi, &p2.review_id, 123).await;
        assert_eq!(settled2.stop_reason, Some(StopReason::Completed));
        assert_eq!(settled2.fits[0].fitting_id, Some(501));
    });
}

#[test]
fn connection_loss_during_dispatch_preserves_earlier_id_and_stops_remaining_sends() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        *provider.pause_post_index.lock().unwrap() = Some(1);
        let push = Arc::new(PushManager::with_clock(
            PushConfig::default(),
            clock.clone(),
        ));
        let esi = push_service(provider.clone(), push.clone());
        let (conn_id, conn_str) = connect_read(&esi, 123);

        let p = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![
                        PushFitInput {
                            workspace: 1,
                            revision: 1,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: 1,
                            revision: 2,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: 1,
                            revision: 3,
                            loaded_charges: false,
                            include_notes: false,
                        },
                    ],
                ),
                &CancellationToken::new(),
                |i| {
                    Ok(sample_prepared(
                        1,
                        i.revision,
                        &format!("C{}", i.revision),
                        i.revision,
                        "",
                    ))
                },
                |_| true,
            )
            .unwrap();
        let t = url_token_from(&p.review_url);
        let h = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t,
            123,
            vec![0, 1, 2],
            clock.now() + Duration::from_secs(600),
        )
        .await;

        provider.post_replies.lock().unwrap().push_back(Ok(101));
        provider.post_replies.lock().unwrap().push_back(Ok(102));
        esi.push_approve(t, &h.tab_secret, &h.approval_token, &[0, 1, 2])
            .unwrap();
        provider.post_started.notified().await;

        // Release connection while request 2 of 3 is in flight.
        esi.release(&conn_str).await.unwrap();
        let stopping = push.status(&p.review_id, 123).unwrap();
        assert_eq!(stopping.phase, ReviewPhase::Stopping);
        assert_eq!(stopping.current_entry, Some(2));
        // Stopping review remains visible in active_reviews even after disconnect.
        assert_eq!(push.list_active().unwrap().len(), 1);
        // Controls revoked immediately on connection loss.
        let vstatus = push.verified_status_by_url(t, &h.tab_secret).unwrap();
        assert!(!vstatus.controls_active);
        assert!(vstatus.stop_token.is_none());

        provider.finish_post.notify_one();
        let settled = wait_settled(&esi, &p.review_id, 123).await;
        assert_eq!(settled.stop_reason, Some(StopReason::ConnectionClosed));
        assert_eq!(settled.fits[0].fitting_id, Some(101));
        assert_eq!(settled.fits[1].fitting_id, Some(102));
        assert_eq!(settled.fits[2].status, EntryStatus::NotSent);
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 2);
        // Wrong character cannot view the review.
        assert_eq!(
            push.status(&p.review_id, 999).unwrap_err().code,
            "review_unavailable"
        );
    });
}

// The development pilot drives the real pages and intercepts the SSO redirect.
// This test supplies only a loopback listener and in-memory credentials.
#[test]
#[ignore = "run via tests.mcp.esi_push_browser with Playwright"]
fn interactive_push_browser_fixture() {
    let Some(python) = std::env::var_os("RUFA_BROWSER_PYTHON") else {
        eprintln!("Skipping interactive push browser fixture without tests.mcp.esi_push_browser");
        return;
    };
    let script = std::env::var_os("RUFA_BROWSER_PILOT").expect("run the browser pilot");
    test_runtime().block_on(async {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let provider = Arc::new(PushFakeEve::default());
        *provider.pause_post_index.lock().unwrap() = Some(0);
        provider.post_replies.lock().unwrap().extend([
            Ok(17),
            Err(PostFittingError::rate_limited(
                issue("esi_rate_limited", "provider", "Rate limited.", false),
                Some(60),
                Instant::now(),
            )),
            Ok(77),
            Err(PostFittingError::unknown(
                crate::mcp::esi::fittings::unconfirmed(),
            )),
        ]);
        let mut esi = Esi::new(
            "fixture-client".into(),
            format!("http://127.0.0.1:{port}/esi/callback"),
            port,
            provider.clone(),
        );
        let push = Arc::new(PushManager::new(PushConfig::default()));
        esi.push = Some(push.clone());
        let esi = Arc::new(esi);
        let prepare = |revision| sample_prepared(1, revision, &format!("Test {revision}"), 160, "");
        let make_review = |char_id: u64, count: u64| {
            let (conn, _) = connect_read(&esi, char_id);
            let fits: Vec<_> = (1..=count)
                .map(|revision| PushFitInput {
                    workspace: 1,
                    revision,
                    loaded_charges: true,
                    include_notes: false,
                })
                .collect();
            esi.prepare_push_review_with(
                &push,
                target(conn, pilot(char_id, &format!("Pilot {char_id}")), fits),
                &CancellationToken::new(),
                |i| Ok(prepare(i.revision)),
                |_| true,
            )
            .unwrap()
        };
        let main_review = make_review(123, 3);
        let crossed_review = make_review(124, 1);
        let crossed_peer_review = make_review(131, 1);
        let reload_review = make_review(125, 1);
        let cancel_pre_review = make_review(126, 1);
        let cancel_post_review = make_review(127, 1);
        let lost_handoff_review = make_review(128, 1);
        let late_callback_review = make_review(129, 1);
        let lost_approve_review = make_review(130, 1);
        let unknown_review = make_review(132, 1);
        let cancel_push = push.clone();
        let prep_esi = esi.clone();
        let prep_push = push.clone();
        let sending = provider.clone();
        let router = browser::router(esi.clone())
            .route(
                "/test-finish-post",
                axum::routing::post(move || async move {
                    sending.finish_post.notify_one();
                    StatusCode::OK
                }),
            )
            .route(
                "/test-cancel/{review_id}/{char_id}",
                axum::routing::post(
                    move |axum::extract::Path((review_id, char_id)): axum::extract::Path<(
                        String,
                        u64,
                    )>| {
                        let cancel_push = cancel_push.clone();
                        async move {
                            let _ = cancel_push.cancel(&review_id, char_id);
                            StatusCode::OK
                        }
                    },
                ),
            )
            .route(
                "/test-prepare/{char_id}",
                axum::routing::post(
                    move |axum::extract::Path(char_id): axum::extract::Path<u64>| {
                        let prep_esi = prep_esi.clone();
                        let prep_push = prep_push.clone();
                        async move {
                            let (conn, _) = connect_read(&prep_esi, char_id);
                            let p = prep_esi
                                .prepare_push_review_with(
                                    &prep_push,
                                    target(
                                        conn,
                                        pilot(char_id, &format!("Pilot {char_id}")),
                                        vec![PushFitInput {
                                            workspace: 1,
                                            revision: 1,
                                            loaded_charges: true,
                                            include_notes: false,
                                        }],
                                    ),
                                    &CancellationToken::new(),
                                    |i| Ok(sample_prepared(1, i.revision, "Test 1", 160, "")),
                                    |_| true,
                                )
                                .unwrap();
                            (
                                [(axum::http::header::CONTENT_TYPE, "application/json")],
                                serde_json::json!({ "review_url": p.review_url }).to_string(),
                            )
                        }
                    },
                ),
            );
        let server = tokio::spawn(http::serve(listener, router));
        let urls = [
            main_review.review_url,
            crossed_review.review_url,
            crossed_peer_review.review_url,
            reload_review.review_url,
            cancel_pre_review.review_url,
            cancel_post_review.review_url,
            lost_handoff_review.review_url,
            late_callback_review.review_url,
            late_callback_review.review_id,
            lost_approve_review.review_url,
            unknown_review.review_url,
        ];
        let status = tokio::task::spawn_blocking(move || {
            let mut cmd = std::process::Command::new(python);
            cmd.arg("-B").arg(script).arg("--fixture");
            for url in urls {
                cmd.arg(url);
            }
            cmd.status().unwrap()
        })
        .await
        .unwrap();
        server.abort();
        assert!(status.success());
        let calls = provider.post_bodies.lock().unwrap();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0].0, 123);
        assert_eq!(calls[0].2, prepare(1).body);
        assert_eq!(calls[1].0, 123);
        assert_eq!(calls[1].2, prepare(3).body);
        assert_eq!(calls[2].0, 130);
        assert_eq!(calls[2].2, prepare(1).body);
        assert_eq!(calls[3].0, 132);
        assert_eq!(calls[3].2, prepare(1).body);
    });
}

#[test]
fn loopback_browser_routes_enforce_host_origin_csp_and_html_escaping() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        let push = Arc::new(PushManager::with_clock(PushConfig::default(), clock));
        let esi = push_service(provider, push.clone());
        let (conn_id, _) = connect_read(&esi, 123);

        let p = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot <script>"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: true,
                    }],
                ),
                &CancellationToken::new(),
                |i| {
                    let mut prepared = sample_prepared(
                        1,
                        i.revision,
                        "<img src=x onerror=alert(1)>",
                        1,
                        "<script>evil()</script>",
                    );
                    prepared
                        .fitting_diagnostics
                        .push("powergrid_exceeded: Online equipment requires 55 MW.".into());
                    Ok(prepared)
                },
                |_| true,
            )
            .unwrap();
        let token = url_token_from(&p.review_url);

        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut esi_mut = Esi::new(
            "fixture-client".into(),
            format!("http://127.0.0.1:{port}/esi/callback"),
            port,
            Arc::new(PushFakeEve::default()),
        );
        esi_mut.push = Some(push.clone());
        let esi_server = Arc::new(esi_mut);
        let router: Router = browser::router(esi_server.clone());
        let server = tokio::spawn(http::serve(listener, router));

        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let url = format!("http://127.0.0.1:{port}/esi/push/{token}");

        // Valid Host returns escaped HTML with strict CSP, no-store, same-origin referrer, COOP.
        let resp = client.get(&url).send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let headers = resp.headers().clone();
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers["referrer-policy"], "same-origin");
        assert_eq!(headers["cross-origin-opener-policy"], "same-origin");
        assert!(
            headers["content-security-policy"]
                .to_str()
                .unwrap()
                .contains("script-src 'self'")
        );
        let body = resp.text().await.unwrap();
        assert!(!body.contains("<script>evil()</script>"));
        assert!(!body.contains("<img src=x"));
        assert!(body.contains("&lt;img src=x onerror=alert(1)&gt;"));
        assert!(body.contains("&lt;script&gt;evil()&lt;/script&gt;"));
        assert!(body.contains("Pilot &lt;script&gt;"));
        assert!(body.contains("One-time EVE push"));
        assert!(body.contains("<details class=fit-tab open>"));
        assert!(body.contains("<pre class=eft>[Kestrel, "));
        assert!(body.contains("Copy EFT"));
        assert!(!body.contains("LoSlot0"));
        assert!(!body.contains("MedSlot0"));
        assert!(!body.contains("HiSlot0"));
        assert!(body.contains("Fitting diagnostics"));
        assert!(body.contains("powergrid_exceeded: Online equipment requires 55 MW."));

        // Wrong Host rejected on review page and on all asset routes.
        let bad_host = client
            .get(&url)
            .header("Host", format!("localhost:{port}"))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_host.status(), StatusCode::NOT_FOUND);
        for asset in ["review.css", "review.js", "handoff.js"] {
            let asset_url = format!("http://127.0.0.1:{port}/esi/push-assets/{asset}");
            let bad = client
                .get(&asset_url)
                .header("Host", format!("localhost:{port}"))
                .send()
                .await
                .unwrap();
            assert_eq!(bad.status(), StatusCode::NOT_FOUND, "{asset} wrong host");
            let with_query = client.get(format!("{asset_url}?v=1")).send().await.unwrap();
            assert_eq!(with_query.status(), StatusCode::NOT_FOUND, "{asset} query");
            let ok = client.get(&asset_url).send().await.unwrap();
            assert_eq!(ok.status(), StatusCode::OK, "{asset} valid host");
            assert_eq!(ok.headers()["x-content-type-options"], "nosniff");
            assert_eq!(ok.headers()["cache-control"], "no-store");
        }

        // Missing or foreign Origin POST rejected.
        let no_origin = client
            .post(format!("{url}/cancel"))
            .body("form_token=abc")
            .send()
            .await
            .unwrap();
        assert_eq!(no_origin.status(), StatusCode::FORBIDDEN);

        // Status endpoint never leaks description/notes or tokens.
        let status = client.get(format!("{url}/status")).send().await.unwrap();
        assert_eq!(status.status(), StatusCode::OK);
        let text = status.text().await.unwrap();
        assert!(!text.contains("evil()"));
        assert!(!text.contains("form_token"));
        assert!(!text.contains("tab_secret"));

        server.abort();
    });
}

#[test]
fn inflight_reply_past_push_cutoff_retains_full_five_minutes_from_settlement() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        *provider.pause_post_index.lock().unwrap() = Some(0);
        let cfg = PushConfig {
            review_timeout: Duration::from_secs(300),
            push_timeout: Duration::from_secs(300),
        };
        let push = Arc::new(PushManager::with_clock(cfg, clock.clone()));
        let esi = push_service(provider.clone(), push.clone());
        let (conn_id, _) = connect_read(&esi, 123);

        let p = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![
                        PushFitInput {
                            workspace: 1,
                            revision: 1,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: 1,
                            revision: 2,
                            loaded_charges: false,
                            include_notes: false,
                        },
                    ],
                ),
                &CancellationToken::new(),
                |i| {
                    Ok(sample_prepared(
                        1,
                        i.revision,
                        &format!("Fit {}", i.revision),
                        i.revision,
                        "",
                    ))
                },
                |_| true,
            )
            .unwrap();
        let t = url_token_from(&p.review_url);
        let h = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t,
            123,
            vec![0, 1],
            clock.now() + Duration::from_secs(3600),
        )
        .await;

        // Approve at 4:30 -> push deadline is 9:30.
        clock.advance(Duration::from_secs(270));
        provider.post_replies.lock().unwrap().push_back(Ok(17));
        esi.push_approve(t, &h.tab_secret, &h.approval_token, &[0, 1])
            .unwrap();
        provider.post_started.notified().await;

        // First (non-final) request settles at 9:34 with NO mid-flight reap/poll.
        clock.advance(Duration::from_secs(304));
        provider.finish_post.notify_one();
        let settled = wait_settled(&esi, &p.review_id, 123).await;
        assert_eq!(settled.stop_reason, Some(StopReason::PushExpired));
        assert_eq!(settled.fits[0].status, EntryStatus::Created);
        assert_eq!(settled.fits[0].fitting_id, Some(17));
        assert_eq!(settled.fits[1].status, EntryStatus::NotSent);
        assert_eq!(settled.remaining_seconds, 300);

        // Detailed results must remain available for a full 5 min from 9:34 (until 14:34),
        // not backdated to 9:30 (which would have expired at 14:30).
        clock.advance(Duration::from_secs(299));
        let still_there = push.status(&p.review_id, 123).unwrap();
        assert_eq!(still_there.remaining_seconds, 1);
        clock.advance(Duration::from_secs(1));
        assert_eq!(
            push.status(&p.review_id, 123).unwrap_err().code,
            "review_unavailable"
        );
    });
}

#[test]
fn closed_listener_blocks_new_reviews_while_idle_reaper_keeps_reclaiming() {
    test_runtime().block_on(async {
        let push = Arc::new(PushManager::new(PushConfig {
            review_timeout: Duration::from_millis(50),
            ..Default::default()
        }));
        let esi = push_service(Arc::new(PushFakeEve::default()), push.clone());
        let (conn_id, conn_str) = connect_read(&esi, 123);
        let reaper_push = push.clone();
        let reaper_shutdown = esi.reaper_shutdown.clone();
        let reaper = tokio::spawn(async move {
            tokio::select! {
                _ = reaper_shutdown.cancelled() => {},
                _ = reaper_push.expire_idle() => {},
            }
        });
        tokio::task::yield_now().await;

        esi.prepare_push_review_with(
            &push,
            target(
                conn_id,
                pilot(123, "Pilot 123"),
                vec![PushFitInput {
                    workspace: 1,
                    revision: 1,
                    loaded_charges: false,
                    include_notes: false,
                }],
            ),
            &CancellationToken::new(),
            |_| Ok(sample_prepared(1, 1, "Existing", 1, "")),
            |_| true,
        )
        .unwrap();
        let before = push.snapshot_bytes().0;

        // Closing the listener rejects new previews without needing RUFA_EVE_DB,
        // and does NOT halt idle reaping.
        esi.listener_closed.cancel();
        let preview_err = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 2,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |_| Ok(sample_prepared(1, 2, "Blocked", 1, "")),
                |_| true,
            )
            .unwrap_err();
        assert_eq!(preview_err.code, "esi_callback_unavailable");
        let _ = conn_str;

        tokio::time::timeout(Duration::from_secs(3), async {
            while push.snapshot_bytes().0 == before {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(push.snapshot_bytes().0 < before);

        // Dropping Esi cancels reaper_shutdown so the background task terminates cleanly.
        drop(esi);
        tokio::time::timeout(Duration::from_secs(2), reaper)
            .await
            .unwrap()
            .unwrap();
    });
}

#[test]
fn ccp_write_scope_refusal_names_missing_permission_and_offers_eft_export() {
    test_runtime().block_on(async {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let provider = Arc::new(PushFakeEve::default());
        let push = Arc::new(PushManager::new(PushConfig::default()));
        let mut esi_mut = Esi::new(
            "fixture-client".into(),
            format!("http://127.0.0.1:{port}/esi/callback"),
            port,
            provider.clone(),
        );
        esi_mut.push = Some(push.clone());
        let esi = Arc::new(esi_mut);
        let (conn_id, _) = connect_read(&esi, 123);
        let server = tokio::spawn(http::serve(listener, browser::router(esi.clone())));
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();

        let cases = [
            (
                "invalid_scope_callback",
                None,
                StopReason::ScopeRefused,
                "Write permission missing",
            ),
            (
                "read_only_exchange",
                Some(ScopeSet::Read),
                StopReason::ScopeRefused,
                "Write permission missing",
            ),
            (
                "combined_scope_exchange",
                Some(ScopeSet::ReadAndWrite),
                StopReason::ScopeMismatch,
                "Combined permission rejected",
            ),
        ];
        for (label, exchange_scope, expected_reason, expected_heading) in cases {
            let p = esi
                .prepare_push_review_with(
                    &push,
                    target(
                        conn_id,
                        pilot(123, "Pilot 123"),
                        vec![PushFitInput {
                            workspace: 1,
                            revision: 1,
                            loaded_charges: false,
                            include_notes: false,
                        }],
                    ),
                    &CancellationToken::new(),
                    |_| Ok(sample_prepared(1, 1, label, 1, "")),
                    |_| true,
                )
                .unwrap();
            let t = url_token_from(&p.review_url);
            let page = push.selection_page(t).unwrap().unwrap();
            let auth = esi
                .push_authorize(
                    t,
                    AuthorizeRequest {
                        form_token: page.authorize_form_token,
                        secret_digest: sha256_bytes(&random_secret().unwrap()),
                        channel: random_secret().unwrap(),
                        selected_indices: vec![0],
                    },
                )
                .unwrap();
            let st = auth
                .query_pairs()
                .find(|(k, _)| k == "state")
                .unwrap()
                .1
                .into_owned();
            let callback_url = match exchange_scope {
                None => {
                    format!("http://127.0.0.1:{port}/esi/callback?state={st}&error=invalid_scope")
                }
                Some(scope) => {
                    provider.with_write_grant(
                        123,
                        scope,
                        Instant::now() + Duration::from_secs(600),
                        false,
                    );
                    format!("http://127.0.0.1:{port}/esi/callback?state={st}&code=code")
                }
            };
            let resp = client.get(&callback_url).send().await.unwrap();
            assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{label}");
            let html = resp.text().await.unwrap();
            assert!(html.contains(expected_heading), "{label}");
            assert!(html.contains("esi-fittings.write_fittings.v1"), "{label}");
            assert!(
                html.contains("export_fit") && html.contains("eft"),
                "{label}"
            );

            let status = push.status(&p.review_id, 123).unwrap();
            assert_eq!(status.phase, ReviewPhase::Settled, "{label}");
            assert_eq!(status.stop_reason, Some(expected_reason), "{label}");
            let detail = status.stop_detail.as_deref().unwrap_or("");
            assert!(detail.contains("esi-fittings.write_fittings.v1"), "{label}");
            assert!(
                detail.contains("export_fit") && detail.contains("eft"),
                "{label}"
            );
        }
        server.abort();
    });
}

#[test]
fn long_batch_survives_40s_and_midflight_cancel_and_tab_stop_halt_next_send() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        *provider.pause_post_index.lock().unwrap() = Some(0);
        let push = Arc::new(PushManager::with_clock(
            PushConfig::default(),
            clock.clone(),
        ));
        let esi = push_service(provider.clone(), push.clone());
        let (conn_id, _) = connect_read(&esi, 123);

        let batch = |rev_base: u64| {
            let inputs: Vec<_> = (0..3)
                .map(|i| PushFitInput {
                    workspace: 1,
                    revision: rev_base + i,
                    loaded_charges: false,
                    include_notes: false,
                })
                .collect();
            esi.prepare_push_review_with(
                &push,
                target(conn_id, pilot(123, "Pilot 123"), inputs),
                &CancellationToken::new(),
                |i| {
                    Ok(sample_prepared(
                        1,
                        i.revision,
                        &format!("B{}", i.revision),
                        i.revision,
                        "",
                    ))
                },
                |_| true,
            )
            .unwrap()
        };

        // 1. Batch running > 40 s (90 s total) with reopened link matching post_status
        //    and mid-flight cancel_preview stopping fit 3.
        let p1 = batch(1);
        let t1 = url_token_from(&p1.review_url);
        let h1 = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t1,
            123,
            vec![0, 1, 2],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        provider
            .post_replies
            .lock()
            .unwrap()
            .extend([Ok(201), Ok(202), Ok(203)]);
        let approved = esi
            .push_approve(t1, &h1.tab_secret, &h1.approval_token, &[0, 1, 2])
            .unwrap();
        assert_eq!(approved.phase, ReviewPhase::Approved);

        provider.post_started.notified().await;
        // Simulate fit 1 taking 45 s (> 40 s local HTTP connection limit).
        clock.advance(Duration::from_secs(45));
        *provider.pause_post_index.lock().unwrap() = Some(1);
        provider.finish_post.notify_one();

        provider.post_started.notified().await;
        clock.advance(Duration::from_secs(45));
        // Reopened link and post_status agree during long-running dispatch.
        let via_url = push.status_by_url(t1).unwrap();
        let via_mcp = push.status(&p1.review_id, 123).unwrap();
        assert_eq!(
            serde_json::to_value(&via_url).unwrap(),
            serde_json::to_value(&via_mcp).unwrap()
        );
        assert_eq!(via_mcp.phase, ReviewPhase::Sending);
        assert_eq!(via_mcp.current_entry, Some(2));
        assert_eq!(via_mcp.fits[0].fitting_id, Some(201));

        let stopping = push.cancel(&p1.review_id, 123).unwrap();
        assert_eq!(stopping.phase, ReviewPhase::Stopping);
        assert_eq!(stopping.current_entry, Some(2));
        provider.finish_post.notify_one();
        let settled = wait_settled(&esi, &p1.review_id, 123).await;
        assert_eq!(settled.stop_reason, Some(StopReason::Cancelled));
        assert!(
            settled
                .stop_detail
                .as_deref()
                .unwrap()
                .contains("cancelled")
        );
        assert_eq!(settled.fits[0].fitting_id, Some(201));
        assert_eq!(settled.fits[1].fitting_id, Some(202));
        assert_eq!(settled.fits[2].status, EntryStatus::NotSent);
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 2);

        // 2. Mid-flight stop_by_tab from the verified browser tab stops fit 3.
        provider.post_replies.lock().unwrap().clear();
        *provider.pause_post_index.lock().unwrap() = Some(3);
        let p2 = batch(10);
        let t2 = url_token_from(&p2.review_url);
        let h2 = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t2,
            123,
            vec![0, 1, 2],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        provider
            .post_replies
            .lock()
            .unwrap()
            .extend([Ok(301), Ok(302), Ok(303)]);
        esi.push_approve(t2, &h2.tab_secret, &h2.approval_token, &[0, 1, 2])
            .unwrap();
        provider.post_started.notified().await;
        let tab_stopping = push
            .stop_by_tab(t2, &h2.tab_secret, &h2.stop_token)
            .unwrap();
        assert_eq!(tab_stopping.phase, ReviewPhase::Stopping);
        provider.finish_post.notify_one();
        let settled2 = wait_settled(&esi, &p2.review_id, 123).await;
        assert_eq!(settled2.stop_reason, Some(StopReason::Cancelled));
        assert_eq!(settled2.fits[0].fitting_id, Some(301));
        assert_eq!(settled2.fits[1].fitting_id, Some(302));
        assert_eq!(settled2.fits[2].status, EntryStatus::NotSent);
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 4);
    });
}

#[test]
fn token_expiry_delayed_worker_paused_exchange_stale_signin_and_final_timeout() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        let cfg = PushConfig {
            review_timeout: Duration::from_secs(1800),
            push_timeout: Duration::from_secs(300),
        };
        let push = Arc::new(PushManager::with_clock(cfg, clock.clone()));
        let esi = push_service(provider.clone(), push.clone());
        let (conn_id, _) = connect_read(&esi, 123);

        let prep = |rev: u64, count: usize| {
            let inputs: Vec<_> = (0..count)
                .map(|i| PushFitInput {
                    workspace: 1,
                    revision: rev + i as u64,
                    loaded_charges: false,
                    include_notes: false,
                })
                .collect();
            esi.prepare_push_review_with(
                &push,
                target(conn_id, pilot(123, "Pilot 123"), inputs),
                &CancellationToken::new(),
                |i| {
                    Ok(sample_prepared(
                        1,
                        i.revision,
                        &format!("T{}", i.revision),
                        i.revision,
                        "",
                    ))
                },
                |_| true,
            )
            .unwrap()
        };

        // A. Token expires before approval -> TokenExpired, zero sends.
        let p_a = prep(1, 1);
        let t_a = url_token_from(&p_a.review_url);
        let h_a = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_a,
            123,
            vec![0],
            clock.now() + Duration::from_secs(120),
        )
        .await;
        // Repeated status polls never extend any deadline.
        let r0 = push.status(&p_a.review_id, 123).unwrap().remaining_seconds;
        clock.advance(Duration::from_secs(30));
        let r1 = push.status(&p_a.review_id, 123).unwrap().remaining_seconds;
        assert_eq!(r0 - r1, 30);
        clock.advance(Duration::from_secs(90));
        assert!(
            esi.push_approve(t_a, &h_a.tab_secret, &h_a.approval_token, &[0])
                .is_err()
        );
        let st_a = push.status(&p_a.review_id, 123).unwrap();
        assert_eq!(st_a.stop_reason, Some(StopReason::TokenExpired));
        assert!(st_a.stop_detail.as_deref().unwrap().contains("token"));
        assert!(provider.post_bodies.lock().unwrap().is_empty());

        // B. Token expires between sends -> fit 1 created, fit 2 not_sent, TokenExpired.
        *provider.pause_post_index.lock().unwrap() = Some(0);
        let p_b = prep(10, 2);
        let t_b = url_token_from(&p_b.review_url);
        let h_b = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_b,
            123,
            vec![0, 1],
            clock.now() + Duration::from_secs(60),
        )
        .await;
        provider.post_replies.lock().unwrap().push_back(Ok(401));
        esi.push_approve(t_b, &h_b.tab_secret, &h_b.approval_token, &[0, 1])
            .unwrap();
        provider.post_started.notified().await;
        clock.advance(Duration::from_secs(60));
        provider.finish_post.notify_one();
        let st_b = wait_settled(&esi, &p_b.review_id, 123).await;
        assert_eq!(st_b.stop_reason, Some(StopReason::TokenExpired));
        assert_eq!(st_b.fits[0].fitting_id, Some(401));
        assert_eq!(st_b.fits[1].status, EntryStatus::NotSent);
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 1);
        *provider.pause_post_index.lock().unwrap() = None;

        // C1. Worker delayed past push_deadline before first send -> zero sends.
        let p_c1 = prep(20, 1);
        let t_c1 = url_token_from(&p_c1.review_url);
        let h_c1 = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_c1,
            123,
            vec![0],
            clock.now() + Duration::from_secs(1200),
        )
        .await;
        esi.push_approve(t_c1, &h_c1.tab_secret, &h_c1.approval_token, &[0])
            .unwrap();
        // On current_thread runtime, worker has not polled yet; advance past push_deadline.
        clock.advance(Duration::from_secs(300));
        let st_c1 = wait_settled(&esi, &p_c1.review_id, 123).await;
        assert_eq!(st_c1.stop_reason, Some(StopReason::PushExpired));
        assert_eq!(st_c1.fits[0].status, EntryStatus::NotSent);
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 1);

        // C2. Worker delayed past token_expires before first send -> zero sends.
        let p_c2 = prep(30, 1);
        let t_c2 = url_token_from(&p_c2.review_url);
        let h_c2 = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_c2,
            123,
            vec![0],
            clock.now() + Duration::from_secs(90),
        )
        .await;
        esi.push_approve(t_c2, &h_c2.tab_secret, &h_c2.approval_token, &[0])
            .unwrap();
        clock.advance(Duration::from_secs(90));
        let st_c2 = wait_settled(&esi, &p_c2.review_id, 123).await;
        assert_eq!(st_c2.stop_reason, Some(StopReason::TokenExpired));
        assert_eq!(st_c2.fits[0].status, EntryStatus::NotSent);
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 1);

        // D1. Crossing sign_in_deadline (< review_deadline) during paused token exchange -> SignInExpired, zero sends.
        let p_d1 = prep(40, 1);
        let t_d1 = url_token_from(&p_d1.review_url);
        let page_d1 = push.selection_page(t_d1).unwrap().unwrap();
        let auth_d1 = esi
            .push_authorize(
                t_d1,
                AuthorizeRequest {
                    form_token: page_d1.authorize_form_token,
                    secret_digest: sha256_bytes(&random_secret().unwrap()),
                    channel: random_secret().unwrap(),
                    selected_indices: vec![0],
                },
            )
            .unwrap();
        let st_d1_param = auth_d1
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        provider.with_write_grant(
            123,
            ScopeSet::WriteOnly,
            clock.now() + Duration::from_secs(1200),
            false,
        );
        provider.pause_exchange.store(true, Ordering::SeqCst);
        let cb_d1 = tokio::spawn({
            let esi = esi.clone();
            async move {
                esi.push_callback(&st_d1_param, &ConsentCallback::Code("c"))
                    .await
            }
        });
        provider.exchange_started.notified().await;
        clock.advance(Duration::from_secs(300));
        provider.finish_exchange.notify_one();
        assert!(matches!(
            cb_d1.await.unwrap(),
            Some(push::PushCallbackOutcome::Unavailable)
        ));
        assert_eq!(
            push.status(&p_d1.review_id, 123).unwrap().stop_reason,
            Some(StopReason::SignInExpired)
        );
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 1);

        // D2. Crossing review_deadline (< sign_in_deadline) during paused token exchange -> ReviewExpired, zero sends.
        let p_d2 = prep(50, 1);
        clock.advance(Duration::from_secs(1700)); // 100 s left before 1800 s review_deadline
        let t_d2 = url_token_from(&p_d2.review_url);
        let page_d2 = push.selection_page(t_d2).unwrap().unwrap();
        let auth_d2 = esi
            .push_authorize(
                t_d2,
                AuthorizeRequest {
                    form_token: page_d2.authorize_form_token,
                    secret_digest: sha256_bytes(&random_secret().unwrap()),
                    channel: random_secret().unwrap(),
                    selected_indices: vec![0],
                },
            )
            .unwrap();
        let st_d2_param = auth_d2
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        provider.with_write_grant(
            123,
            ScopeSet::WriteOnly,
            clock.now() + Duration::from_secs(1200),
            false,
        );
        let cb_d2 = tokio::spawn({
            let esi = esi.clone();
            async move {
                esi.push_callback(&st_d2_param, &ConsentCallback::Code("c"))
                    .await
            }
        });
        provider.exchange_started.notified().await;
        clock.advance(Duration::from_secs(100));
        provider.finish_exchange.notify_one();
        assert!(matches!(
            cb_d2.await.unwrap(),
            Some(push::PushCallbackOutcome::Unavailable)
        ));
        assert_eq!(
            push.status(&p_d2.review_id, 123).unwrap().stop_reason,
            Some(StopReason::ReviewExpired)
        );
        provider.pause_exchange.store(false, Ordering::SeqCst);

        // E. Finish sign-in early at 0:10 in a 30-min review, approve at 10:00 (past stale 5-min sign-in timer) -> succeeds!
        let p_e = prep(60, 1);
        clock.advance(Duration::from_secs(10));
        let t_e = url_token_from(&p_e.review_url);
        let h_e = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_e,
            123,
            vec![0],
            clock.now() + Duration::from_secs(3600),
        )
        .await;
        clock.advance(Duration::from_secs(590));
        provider.post_replies.lock().unwrap().push_back(Ok(601));
        esi.push_approve(t_e, &h_e.tab_secret, &h_e.approval_token, &[0])
            .unwrap();
        let st_e = wait_settled(&esi, &p_e.review_id, 123).await;
        assert_eq!(st_e.stop_reason, Some(StopReason::Completed));
        assert_eq!(st_e.fits[0].fitting_id, Some(601));

        // F. Final in-flight request times out after push cutoff -> outcome_unknown, needs_in_game_check, full 5-min retention.
        // Expire older settled reviews so slot capacity is fresh.
        clock.advance(Duration::from_secs(300));
        let next_idx = provider.post_bodies.lock().unwrap().len();
        *provider.pause_post_index.lock().unwrap() = Some(next_idx);
        let p_f = prep(70, 1);
        let t_f = url_token_from(&p_f.review_url);
        let h_f = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_f,
            123,
            vec![0],
            clock.now() + Duration::from_secs(3600),
        )
        .await;
        provider
            .post_replies
            .lock()
            .unwrap()
            .push_back(Err(PostFittingError::unknown(fittings::unconfirmed())));
        esi.push_approve(t_f, &h_f.tab_secret, &h_f.approval_token, &[0])
            .unwrap();
        provider.post_started.notified().await;
        clock.advance(Duration::from_secs(305));
        provider.finish_post.notify_one();
        let st_f = wait_settled(&esi, &p_f.review_id, 123).await;
        assert_eq!(st_f.stop_reason, Some(StopReason::OutcomeUnknown));
        assert_eq!(st_f.fits[0].status, EntryStatus::OutcomeUnknown);
        assert!(st_f.needs_in_game_check);
        assert_eq!(st_f.remaining_seconds, 300);
        clock.advance(Duration::from_secs(299));
        assert_eq!(
            push.status(&p_f.review_id, 123).unwrap().remaining_seconds,
            1
        );

        // G. When token_expires < push_deadline <= now during an in-flight POST, stop_reason
        //    reports the earlier deadline (TokenExpired, not PushExpired).
        clock.advance(Duration::from_secs(1));
        let next_idx = provider.post_bodies.lock().unwrap().len();
        *provider.pause_post_index.lock().unwrap() = Some(next_idx);
        let p_g = prep(80, 2);
        let t_g = url_token_from(&p_g.review_url);
        let h_g = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_g,
            123,
            vec![0, 1],
            clock.now() + Duration::from_secs(200),
        )
        .await;
        // Ack unresolved check from step F so approval proceeds.
        push.acknowledge_by_tab(t_g, &h_g.tab_secret, h_g.ack_token.as_deref().unwrap())
            .unwrap();
        provider.post_replies.lock().unwrap().push_back(Ok(801));
        esi.push_approve(t_g, &h_g.tab_secret, &h_g.approval_token, &[0, 1])
            .unwrap();
        provider.post_started.notified().await;
        // Advance past BOTH token_expires (200 s) and push_deadline (300 s) before reply arrives.
        clock.advance(Duration::from_secs(310));
        provider.finish_post.notify_one();
        let st_g = wait_settled(&esi, &p_g.review_id, 123).await;
        assert_eq!(st_g.stop_reason, Some(StopReason::TokenExpired));
        assert_eq!(st_g.fits[0].fitting_id, Some(801));
        assert_eq!(st_g.fits[1].status, EntryStatus::NotSent);
    });
}

#[test]
fn workspace_release_reauth_denial_and_large_selection_forms() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        let push = Arc::new(PushManager::with_clock(
            PushConfig::default(),
            clock.clone(),
        ));
        let esi = push_service(provider.clone(), push.clone());
        let (conn_id, _) = connect_read(&esi, 123);

        // 1. Pre-selection workspace release stops the review with zero sends.
        let p_ws1 = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![
                        PushFitInput {
                            workspace: 10,
                            revision: 1,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: 20,
                            revision: 2,
                            loaded_charges: false,
                            include_notes: false,
                        },
                    ],
                ),
                &CancellationToken::new(),
                |i| {
                    Ok(sample_prepared(
                        i.workspace,
                        i.revision,
                        &format!("W{}", i.workspace),
                        i.revision,
                        "",
                    ))
                },
                |_| true,
            )
            .unwrap();
        push.release_workspace(20, || Ok(())).unwrap();
        let st_ws1 = push.status(&p_ws1.review_id, 123).unwrap();
        assert_eq!(st_ws1.phase, ReviewPhase::Settled);
        assert_eq!(st_ws1.stop_reason, Some(StopReason::WorkspaceReleased));
        assert!(
            st_ws1
                .stop_detail
                .as_deref()
                .unwrap()
                .contains("No fitting was sent")
        );

        // 2. Post-selection: releasing an excluded workspace does NOT stop, releasing a selected one DOES.
        let p_ws2 = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![
                        PushFitInput {
                            workspace: 11,
                            revision: 1,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: 21,
                            revision: 2,
                            loaded_charges: false,
                            include_notes: false,
                        },
                    ],
                ),
                &CancellationToken::new(),
                |i| {
                    Ok(sample_prepared(
                        i.workspace,
                        i.revision,
                        &format!("W{}", i.workspace),
                        i.revision,
                        "",
                    ))
                },
                |_| true,
            )
            .unwrap();
        let t_ws2 = url_token_from(&p_ws2.review_url);
        let _h_ws2 = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_ws2,
            123,
            vec![0],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        push.release_workspace(21, || Ok(())).unwrap();
        assert_eq!(
            push.status(&p_ws2.review_id, 123).unwrap().phase,
            ReviewPhase::AwaitingApproval
        );
        push.release_workspace(11, || Ok(())).unwrap();
        let st_ws2 = push.status(&p_ws2.review_id, 123).unwrap();
        assert_eq!(st_ws2.stop_reason, Some(StopReason::WorkspaceReleased));

        // 3. Denied callback and pre-auth form cancel both report clear stop_detail.
        let p_deny = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |_| Ok(sample_prepared(1, 1, "Deny", 1, "")),
                |_| true,
            )
            .unwrap();
        let t_deny = url_token_from(&p_deny.review_url);
        let auth_deny = esi
            .push_authorize(
                t_deny,
                AuthorizeRequest {
                    form_token: push
                        .selection_page(t_deny)
                        .unwrap()
                        .unwrap()
                        .authorize_form_token,
                    secret_digest: sha256_bytes(&random_secret().unwrap()),
                    channel: random_secret().unwrap(),
                    selected_indices: vec![0],
                },
            )
            .unwrap();
        let st_param = auth_deny
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        assert!(matches!(
            esi.push_callback(&st_param, &ConsentCallback::Denied).await,
            Some(push::PushCallbackOutcome::Denied)
        ));
        let st_deny = push.status(&p_deny.review_id, 123).unwrap();
        assert_eq!(st_deny.stop_reason, Some(StopReason::Denied));
        assert!(
            st_deny
                .stop_detail
                .as_deref()
                .unwrap()
                .contains("No fitting was sent")
        );

        // 4. esi_reauth_required on a read stops an active push review for that connection.
        let mut expiring = grant("expired-read", "stale-refresh", 0);
        expiring.identity = pilot(456, "Pilot 456");
        let AttemptStatus::Connected {
            connection: conn_456_str,
            ..
        } = esi.store().unwrap().connect(expiring)
        else {
            unreachable!()
        };
        let conn_456 = Uuid::parse_str(&conn_456_str).unwrap();
        let p_reauth = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_456,
                    pilot(456, "Pilot 456"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |_| Ok(sample_prepared(1, 1, "Reauth", 1, "")),
                |_| true,
            )
            .unwrap();
        provider.fail_refresh_reauth.store(true, Ordering::SeqCst);
        let err = esi
            .read(ReadRequest {
                connection: conn_456_str,
                resource: ReadResource::Skills,
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, "esi_reauth_required");
        let st_reauth = push.status(&p_reauth.review_id, 456).unwrap();
        assert_eq!(st_reauth.phase, ReviewPhase::Settled);
        assert_eq!(st_reauth.stop_reason, Some(StopReason::ConnectionClosed));

        // 5. Large batch (> 16 KiB form and approve JSON) succeeds over loopback HTTP.
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let large_provider = Arc::new(PushFakeEve::default());
        let large_push = Arc::new(PushManager::with_clock(
            PushConfig::default(),
            clock.clone(),
        ));
        let mut large_esi = Esi::new(
            "fixture-client".into(),
            format!("http://127.0.0.1:{port}/esi/callback"),
            port,
            large_provider.clone(),
        );
        large_esi.push = Some(large_push.clone());
        let large_esi = Arc::new(large_esi);
        let (large_conn, _) = connect_read(&large_esi, 777);
        let count = 1800usize;
        let inputs: Vec<_> = (0..count)
            .map(|i| PushFitInput {
                workspace: 1,
                revision: (i + 1) as u64,
                loaded_charges: false,
                include_notes: false,
            })
            .collect();
        let p_large = large_esi
            .prepare_push_review_with(
                &large_push,
                target(large_conn, pilot(777, "Pilot 777"), inputs),
                &CancellationToken::new(),
                |i| {
                    Ok(PreparedEsiPush {
                        workspace: 1,
                        revision: i.revision,
                        loaded_charges: false,
                        include_notes: false,
                        body: format!(
                            r#"{{"name":"F{}","ship_type_id":602,"description":"","items":[{{"flag":"Cargo","quantity":1,"type_id":210}}]}}"#,
                            i.revision
                        ),
                        eft_text: format!("[K, F{}]\n\nScourge Light Missile x1", i.revision),
                        ship_type_id: 602,
                        ship_name: "K".into(),
                        origin: "eft".into(),
                        final_name: format!("F{}", i.revision),
                        name_truncated: false,
                        description_for_browser: String::new(),
                        notes_truncated: false,
                        items: vec![],
                        differences: vec![],
                        warnings: vec![],
                        fitting_diagnostics: vec![],
                    })
                },
                |_| true,
            )
            .unwrap();
        let t_large = url_token_from(&p_large.review_url);
        let page_large = large_push.selection_page(t_large).unwrap().unwrap();
        let secret_large = random_secret().unwrap();
        let digest_hex: String = sha256_bytes(&secret_large)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let channel_large = random_secret().unwrap();
        let mut form = format!(
            "form_token={}&secret_digest={digest_hex}&channel={channel_large}",
            page_large.authorize_form_token
        );
        for i in 0..count {
            form.push_str(&format!("&selected={i}"));
        }
        assert!(form.len() > 16 * 1024);

        let server = tokio::spawn(http::serve(listener, browser::router(large_esi.clone())));
        let http_client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");
        let auth_resp = http_client
            .post(format!("{origin}/esi/push/{t_large}/authorize"))
            .header("Origin", &origin)
            .body(form)
            .send()
            .await
            .unwrap();
        assert_eq!(auth_resp.status(), StatusCode::SEE_OTHER);
        let loc = reqwest::Url::parse(auth_resp.headers()["location"].to_str().unwrap()).unwrap();
        let st_large = loc
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        large_provider.with_write_grant(
            777,
            ScopeSet::WriteOnly,
            clock.now() + Duration::from_secs(600),
            false,
        );
        let Some(push::PushCallbackOutcome::Ready { receipt, .. }) = large_esi
            .push_callback(&st_large, &ConsentCallback::Code("c"))
            .await
        else {
            panic!()
        };
        let h_large = large_esi
            .push_handoff(t_large, &secret_large, &receipt)
            .unwrap();
        // Queue one rejection so the 1800-fit batch settles on entry 1 after accepting the > 16 KiB JSON.
        large_provider
            .post_replies
            .lock()
            .unwrap()
            .push_back(Err(PostFittingError::rejected(issue(
                "esi_fitting_rejected",
                "revision",
                "Rejected.",
                false,
            ))));
        let approve_json = serde_json::to_string(&json!({
            "tab_secret": h_large.tab_secret,
            "approval_token": h_large.approval_token,
            "selected_indices": (0..count).collect::<Vec<_>>(),
        }))
        .unwrap();
        let approve_resp = http_client
            .post(format!("{origin}/esi/push/{t_large}/approve"))
            .header("Origin", &origin)
            .body(approve_json)
            .send()
            .await
            .unwrap();
        assert_eq!(approve_resp.status(), StatusCode::OK);
        let settled_large = wait_settled(&large_esi, &p_large.review_id, 777).await;
        assert_eq!(settled_large.stop_reason, Some(StopReason::Rejected));
        assert_eq!(settled_large.counts.selected, count);
        server.abort();
    });
}

#[test]
fn concurrent_preparations_two_handle_listing_and_pre_publication_cancellation() {
    let clock = ManualClock::new();
    let provider = Arc::new(PushFakeEve::default());

    // Measure exact cost of one single-fit review so we can test concurrent process-budget limits.
    let one_fit_cost = {
        let probe_push = Arc::new(PushManager::with_budgets(
            PushConfig::default(),
            clock.clone(),
            32_768,
            32_768,
        ));
        let probe_esi = push_service(provider.clone(), probe_push.clone());
        let (c, _) = connect_read(&probe_esi, 123);
        let _ = probe_esi
            .prepare_push_review_with(
                &probe_push,
                target(
                    c,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |_| Ok(sample_prepared(1, 1, "Exact", 0, "")),
                |_| true,
            )
            .unwrap();
        probe_push.snapshot_bytes().0
    };

    // 1. Concurrent in-flight preparations: same-character contention returns review_in_progress
    //    telling the agent to wait and list again, and cross-character contention hitting the
    //    process byte budget fails cleanly without leaking reservations.
    // While thread 1 is paused in prepare_one, it holds REVIEW_OVERHEAD_BYTES + size_of::<ReviewEntry>().
    // Giving the process budget one_fit_cost + 1 byte over thread 1's single-fit cost is enough for
    // thread 1 to publish, while thread 2 trying to add a full one_fit_cost concurrently exceeds it.
    let push = Arc::new(PushManager::with_budgets(
        PushConfig::default(),
        clock.clone(),
        32_768,
        one_fit_cost + 1,
    ));
    let esi = push_service(provider.clone(), push.clone());
    let (conn1, _) = connect_read(&esi, 123);
    let (conn2, _) = connect_read(&esi, 123);
    let (conn_other, _) = connect_read(&esi, 456);

    let entered = std::sync::Barrier::new(2);
    let release = std::sync::Barrier::new(2);
    let (same_char_res, cross_char_res, first_review) = std::thread::scope(|scope| {
        let handle = scope.spawn(|| {
            esi.prepare_push_review_with(
                &push,
                target(
                    conn1,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |_| {
                    let prepared = sample_prepared(1, 1, "Exact", 0, "");
                    entered.wait();
                    release.wait();
                    Ok(prepared)
                },
                |_| true,
            )
        });
        entered.wait();

        // While char 123 is mid-preparation, a second preparation on handle 2 is rejected.
        let same_char_res = esi.prepare_push_review_with(
            &push,
            target(
                conn2,
                pilot(123, "Pilot 123"),
                vec![PushFitInput {
                    workspace: 2,
                    revision: 2,
                    loaded_charges: false,
                    include_notes: false,
                }],
            ),
            &CancellationToken::new(),
            |_| Ok(sample_prepared(2, 2, "Second", 0, "")),
            |_| true,
        );

        // Simultaneously, another character exceeding the shared process budget fails
        // cleanly and releases its provisional reservation.
        let cross_char_res = esi.prepare_push_review_with(
            &push,
            target(
                conn_other,
                pilot(456, "Pilot 456"),
                vec![PushFitInput {
                    workspace: 3,
                    revision: 3,
                    loaded_charges: false,
                    include_notes: false,
                }],
            ),
            &CancellationToken::new(),
            |_| Ok(sample_prepared(3, 3, "Exact", 0, "")),
            |_| true,
        );

        release.wait();
        (same_char_res, cross_char_res, handle.join().unwrap())
    });
    let same_char_err = same_char_res.unwrap_err();
    assert_eq!(same_char_err.code, "review_in_progress");
    assert!(same_char_err.retryable);
    assert!(same_char_err.detail.contains("currently being prepared"));
    let cross_char_err = cross_char_res.unwrap_err();
    assert_eq!(cross_char_err.code, "resource_limit");
    assert!(cross_char_err.detail.contains("process"));
    let first_review = first_review.unwrap();
    assert_eq!(push.snapshot_bytes(), (one_fit_cost, one_fit_cost));

    // 2. Listing with two handles for the same pilot returns two connections and one active_review
    //    row, with zero provider calls; racing another preview on handle 2 cannot replace it.
    let listing = serde_json::to_value(
        esi.query(ConnectionQuery::Session {
            operation: SessionOperation::List,
        })
        .unwrap(),
    )
    .unwrap();
    let pilot_conns: Vec<_> = listing["connections"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["character"]["id"] == 123)
        .collect();
    assert_eq!(pilot_conns.len(), 2);
    let active = listing["active_reviews"].as_array().unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["review_id"], first_review.review_id);
    assert_eq!(active[0]["review_url"], first_review.review_url);
    assert_eq!(push.slot_count(conn1), 1);
    assert_eq!(push.slot_count(conn2), 0);
    assert_eq!(provider.exchanges.load(Ordering::SeqCst), 0);

    let race = esi
        .prepare_push_review_with(
            &push,
            target(
                conn2,
                pilot(123, "Pilot 123"),
                vec![PushFitInput {
                    workspace: 9,
                    revision: 9,
                    loaded_charges: false,
                    include_notes: false,
                }],
            ),
            &CancellationToken::new(),
            |_| Ok(sample_prepared(9, 9, "Race", 0, "")),
            |_| true,
        )
        .unwrap_err();
    assert_eq!(race.code, "review_in_progress");
    assert_eq!(
        push.list_active().unwrap()[0].review_id,
        first_review.review_id
    );

    // 3. Concurrent preparations for two characters succeed at the exact process byte limit.
    let exact_push = Arc::new(PushManager::with_budgets(
        PushConfig::default(),
        clock.clone(),
        32_768,
        one_fit_cost * 2,
    ));
    let exact_esi = push_service(provider.clone(), exact_push.clone());
    let (ec1, _) = connect_read(&exact_esi, 123);
    let (ec2, _) = connect_read(&exact_esi, 456);
    let sync_barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let t1 = scope.spawn(|| {
            exact_esi.prepare_push_review_with(
                &exact_push,
                target(
                    ec1,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 1,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |_| {
                    sync_barrier.wait();
                    Ok(sample_prepared(1, 1, "Exact", 0, ""))
                },
                |_| true,
            )
        });
        let t2 = exact_esi.prepare_push_review_with(
            &exact_push,
            target(
                ec2,
                pilot(456, "Pilot 456"),
                vec![PushFitInput {
                    workspace: 2,
                    revision: 2,
                    loaded_charges: false,
                    include_notes: false,
                }],
            ),
            &CancellationToken::new(),
            |_| {
                sync_barrier.wait();
                Ok(sample_prepared(2, 2, "Exact", 0, ""))
            },
            |_| true,
        );
        t1.join().unwrap().unwrap();
        t2.unwrap();
    });
    assert_eq!(
        exact_push.snapshot_bytes(),
        (one_fit_cost * 2, one_fit_cost * 2)
    );

    // 4. Pre-publication cancellation leaves zero active rows, zero slots, and zero reserved bytes.
    let cancel_push = Arc::new(PushManager::with_clock(PushConfig::default(), clock));
    let cancel_esi = push_service(provider, cancel_push.clone());
    let (cc, _) = connect_read(&cancel_esi, 789);
    let token = CancellationToken::new();
    let cancelled = cancel_esi
        .prepare_push_review_with(
            &cancel_push,
            target(
                cc,
                pilot(789, "Pilot 789"),
                vec![PushFitInput {
                    workspace: 1,
                    revision: 1,
                    loaded_charges: false,
                    include_notes: false,
                }],
            ),
            &token,
            |_| {
                token.cancel();
                Ok(sample_prepared(1, 1, "Cancelled", 0, ""))
            },
            |_| true,
        )
        .unwrap_err();
    assert_eq!(cancelled.code, "cancelled");
    assert!(cancel_push.list_active().unwrap().is_empty());
    assert_eq!(cancel_push.slot_count(cc), 0);
    assert_eq!(cancel_push.snapshot_bytes(), (0, 0));
}

#[test]
fn custom_timeouts_match_across_preview_status_and_browser_and_reject_form_overrides() {
    test_runtime().block_on(async {
        for (label, cfg, expected_review, expected_push) in [
            ("defaults", PushConfig::default(), 300u64, 300u64),
            (
                "example_30_20",
                PushConfig {
                    review_timeout: Duration::from_secs(1800),
                    push_timeout: Duration::from_secs(1200),
                },
                1800u64,
                1200u64,
            ),
        ] {
            let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let port = listener.local_addr().unwrap().port();
            let push = Arc::new(PushManager::new(cfg));
            let mut esi_mut = Esi::new(
                "fixture-client".into(),
                format!("http://127.0.0.1:{port}/esi/callback"),
                port,
                Arc::new(PushFakeEve::default()),
            );
            esi_mut.push = Some(push.clone());
            let esi = Arc::new(esi_mut);
            let (conn_id, _) = connect_read(&esi, 123);
            let server = tokio::spawn(http::serve(listener, browser::router(esi.clone())));

            let preview = esi
                .prepare_push_review_with(
                    &push,
                    target(
                        conn_id,
                        pilot(123, "Pilot 123"),
                        vec![PushFitInput {
                            workspace: 1,
                            revision: 1,
                            loaded_charges: false,
                            include_notes: false,
                        }],
                    ),
                    &CancellationToken::new(),
                    |_| Ok(sample_prepared(1, 1, label, 1, "")),
                    |_| true,
                )
                .unwrap();
            assert_eq!(preview.review_timeout_seconds, expected_review, "{label}");
            assert_eq!(preview.push_timeout_seconds, expected_push, "{label}");

            let status = push.status(&preview.review_id, 123).unwrap();
            assert_eq!(status.review_timeout_seconds, expected_review, "{label}");
            assert_eq!(status.push_timeout_seconds, expected_push, "{label}");

            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap();
            let html = client
                .get(&preview.review_url)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            assert!(
                html.contains(&format!(
                    "Review limit {expected_review} s · Push limit {expected_push} s"
                )),
                "{label}: {html}"
            );

            // Browser form attempting to override timeouts is rejected with 400 and leaves limits untouched.
            let token = url_token_from(&preview.review_url);
            let page = push.selection_page(token).unwrap().unwrap();
            let secret = random_secret().unwrap();
            let digest_hex: String = sha256_bytes(&secret)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let channel = random_secret().unwrap();
            let origin = format!("http://127.0.0.1:{port}");
            let bad_form = format!(
                "form_token={}&secret_digest={digest_hex}&channel={channel}&selected=0&review_timeout_seconds=9999&push_timeout_seconds=9999",
                page.authorize_form_token
            );
            let rejected = client
                .post(format!("{}/authorize", preview.review_url))
                .header("Origin", &origin)
                .body(bad_form)
                .send()
                .await
                .unwrap();
            assert_eq!(rejected.status(), StatusCode::BAD_REQUEST, "{label}");
            let after = push.status(&preview.review_id, 123).unwrap();
            assert_eq!(after.phase, ReviewPhase::PendingSelection, "{label}");
            assert_eq!(after.review_timeout_seconds, expected_review, "{label}");
            assert_eq!(after.push_timeout_seconds, expected_push, "{label}");

            server.abort();
        }
    });
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn manage_esi_fittings_enforces_malformed_and_permission_boundaries_in_both_modes() {
    test_runtime().block_on(async {
        // 1. Legacy write mode: unadvertised push actions return untyped parameter errors.
        let mut legacy = Esi::new(
            "fixture-client".into(),
            "http://127.0.0.1:34567/esi/callback".into(),
            34567,
            Arc::new(PushFakeEve::default()),
        );
        legacy.allow_fitting_writes = true;
        let (mut read, mut write, task) = mcp_fixture(Arc::new(legacy)).await;
        for (id, args) in [
            (
                2,
                json!({"action":"post_status","review_id":"x","character_id":123}),
            ),
            (
                3,
                json!({"action":"preview_post","server":"Tranquility","connection":"c","character_id":123,"workspace":1,"revision":1,"loaded_charges":false}),
            ),
        ] {
            let reply = call_tool(&mut read, &mut write, id, "manage_esi_fittings", args).await;
            assert_eq!(reply["isError"], true, "{reply}");
            assert!(
                reply.get("structuredContent").is_none(),
                "malformed push payload in legacy mode must not return a typed Issue: {reply}"
            );
            assert!(
                reply["content"][0]["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains("failed to deserialize parameters"),
                "{reply}"
            );
        }
        write.shutdown().await.unwrap();
        task.await.unwrap();

        // 2. Push mode: disabled write/delete actions return typed permission_denied;
        //    malformed preview_post (missing server, with or without include_notes, or with
        //    timeout override fields) returns an untyped parameter deserialization error;
        //    Thunderdome returns typed unsupported_server.
        let mut push_esi = Esi::new(
            "fixture-client".into(),
            "http://127.0.0.1:34567/esi/callback".into(),
            34567,
            Arc::new(PushFakeEve::default()),
        );
        push_esi.push = Some(Arc::new(PushManager::new(PushConfig::default())));
        let (mut read, mut write, task) = mcp_fixture(Arc::new(push_esi)).await;
        let mut id = 2u32;
        for disabled in [
            json!({"action":"post","connection":"c","character_id":123,"confirmation":"x"}),
            json!({"action":"preview_delete","connection":"c","character_id":123,"fitting_id":1}),
            json!({"action":"preview_delete_all","connection":"c","character_id":123}),
            json!({"action":"delete","connection":"c","character_id":123,"fitting_id":1,"confirmation":"x"}),
            json!({"action":"delete_all","connection":"c","character_id":123,"confirmation":"x"}),
        ] {
            let result =
                call_tool(&mut read, &mut write, id, "manage_esi_fittings", disabled).await;
            id += 1;
            assert_eq!(result["isError"], true, "{result}");
            assert_eq!(result["structuredContent"]["code"], "permission_denied");
        }
        for malformed in [
            json!({"action":"preview_post","connection":"c","character_id":123,"workspace":1,"revision":1,"loaded_charges":false}),
            json!({"action":"preview_post","connection":"c","character_id":123,"workspace":1,"revision":1,"loaded_charges":false,"include_notes":true}),
            json!({"action":"preview_post","server":"Tranquility","connection":"c","character_id":123,"workspace":1,"revision":1,"loaded_charges":false,"review_timeout_seconds":9999}),
            json!({"action":"preview_post","server":"Tranquility","connection":"c","character_id":123,"workspace":1,"revision":1,"loaded_charges":false,"push_timeout_seconds":9999}),
            json!({"action":"preview_post","server":"Tranquility","connection":"c","character_id":123,"workspace":1,"revision":1,"loaded_charges":false,"review_minutes":99}),
        ] {
            let reply =
                call_tool(&mut read, &mut write, id, "manage_esi_fittings", malformed).await;
            id += 1;
            assert_eq!(reply["isError"], true, "{reply}");
            assert!(
                reply.get("structuredContent").is_none(),
                "malformed push preview_post must not return a typed Issue: {reply}"
            );
            assert!(
                reply["content"][0]["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains("failed to deserialize parameters"),
                "{reply}"
            );
        }
        let td = call_tool(
            &mut read,
            &mut write,
            id,
            "manage_esi_fittings",
            json!({"action":"preview_post","server":"Thunderdome","connection":"c","character_id":123,"workspace":1,"revision":1,"loaded_charges":false}),
        )
        .await;
        assert_eq!(td["isError"], true);
        assert_eq!(td["structuredContent"]["code"], "unsupported_server");
        write.shutdown().await.unwrap();
        task.await.unwrap();
    });
}

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn push_batch_rejects_equivalent_bodies_and_invalid_middle_fit_and_accepts_distinct_cargo() {
    use rufa::preview::{DeriveFit, ImportFormat};

    let eve_db = std::path::PathBuf::from(std::env::var_os("RUFA_EVE_DB").expect("RUFA_EVE_DB"));
    let preview = Preview::open(&eve_db).unwrap();
    test_runtime().block_on(async {
        let cancel = CancellationToken::new();
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        let push = Arc::new(PushManager::with_clock(PushConfig::default(), clock));
        let esi = push_service(provider, push.clone());
        let (conn_123_id, conn_123) = connect_read(&esi, 123);
        let (_, _conn_456) = connect_read(&esi, 456);

        let import_one = |format: ImportFormat, input: String| {
            let preview = &preview;
            let cancel = &cancel;
            async move {
                let derived = preview
                    .derive(
                        DeriveFit::Import {
                            workspace: None,
                            format,
                            inputs: vec![input],
                            ship_type_id: None,
                        },
                        cancel,
                    )
                    .await
                    .unwrap();
                let value = serde_json::to_value(derived).unwrap();
                let workspace = value["workspace"].as_u64().unwrap();
                let rev = value["inputs"][0]["revision"]["id"].as_u64().unwrap();
                (workspace, rev)
            }
        };

        // 1. Notes omitted equivalence: two ESI imports with different notes produce byte-identical bodies
        //    when include_notes=false -> rejected as duplicate_fitting with zero leaked reservations.
        let esi_a = r#"{"name":"Kestrel Notes","ship_type_id":602,"description":"Private Alpha","items":[{"flag":"HiSlot0","quantity":1,"type_id":499}]}"#.to_owned();
        let esi_b = r#"{"name":"Kestrel Notes","ship_type_id":602,"description":"Private Beta","items":[{"flag":"HiSlot0","quantity":1,"type_id":499}]}"#.to_owned();
        let (ws_na, rev_na) = import_one(ImportFormat::Esi, esi_a).await;
        let (ws_nb, rev_nb) = import_one(ImportFormat::Esi, esi_b).await;
        let dup_notes = esi
            .manage_push_fittings(
                &preview,
                push::PushFittingAction::PreviewPost {
                    server: "Tranquility".into(),
                    connection: conn_123.clone(),
                    character_id: 123,
                    workspace: None,
                    revision: None,
                    loaded_charges: None,
                    include_notes: None,
                    fits: Some(vec![
                        PushFitInput {
                            workspace: ws_na,
                            revision: rev_na,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: ws_nb,
                            revision: rev_nb,
                            loaded_charges: false,
                            include_notes: false,
                        },
                    ]),
                },
                &cancel,
            )
            .unwrap_err();
        assert_eq!(dup_notes.code, "duplicate_fitting");
        assert!(dup_notes.detail.contains("1") && dup_notes.detail.contains("2"));
        assert_eq!(push.snapshot_bytes(), (0, 0));
        assert_eq!(push.slot_count(conn_123_id), 0);

        // 2. 50-char name truncation collision (first 47 chars identical, suffixes differ).
        let prefix47 = "A".repeat(47);
        let (ws_ta, rev_ta) = import_one(
            ImportFormat::Eft,
            format!("[Kestrel, {prefix47}11111]\n\nLight Missile Launcher I\n"),
        )
        .await;
        let (ws_tb, rev_tb) = import_one(
            ImportFormat::Eft,
            format!("[Kestrel, {prefix47}22222]\n\nLight Missile Launcher I\n"),
        )
        .await;
        let dup_trunc = esi
            .manage_push_fittings(
                &preview,
                push::PushFittingAction::PreviewPost {
                    server: "Tranquility".into(),
                    connection: conn_123.clone(),
                    character_id: 123,
                    workspace: None,
                    revision: None,
                    loaded_charges: None,
                    include_notes: None,
                    fits: Some(vec![
                        PushFitInput {
                            workspace: ws_ta,
                            revision: rev_ta,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: ws_tb,
                            revision: rev_tb,
                            loaded_charges: false,
                            include_notes: false,
                        },
                    ]),
                },
                &cancel,
            )
            .unwrap_err();
        assert_eq!(dup_trunc.code, "duplicate_fitting");
        assert_eq!(push.snapshot_bytes(), (0, 0));

        // 3. No-op loaded_charges option on an unloaded fit -> byte-identical body -> duplicate_fitting.
        let dup_charge = esi
            .manage_push_fittings(
                &preview,
                push::PushFittingAction::PreviewPost {
                    server: "Tranquility".into(),
                    connection: conn_123.clone(),
                    character_id: 123,
                    workspace: None,
                    revision: None,
                    loaded_charges: None,
                    include_notes: None,
                    fits: Some(vec![
                        PushFitInput {
                            workspace: ws_ta,
                            revision: rev_ta,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: ws_ta,
                            revision: rev_ta,
                            loaded_charges: true,
                            include_notes: false,
                        },
                    ]),
                },
                &cancel,
            )
            .unwrap_err();
        assert_eq!(dup_charge.code, "duplicate_fitting");
        assert_eq!(push.snapshot_bytes(), (0, 0));

        // 4. Invalid middle fit (unresolved unknown module omission) fails entire batch cleanly.
        let unknown_eft = include_str!("../../../../tests/fixtures/kestrel-unknown-middle-slot.eft").to_owned();
        let (ws_bad, rev_bad) = import_one(ImportFormat::Eft, unknown_eft).await;
        let (ws_c1, rev_c1) = import_one(
            ImportFormat::Eft,
            "[Kestrel, Shared Name]\n\nLight Missile Launcher I\n\n\nScourge Light Missile x80\n".into(),
        )
        .await;
        let (ws_c2, rev_c2) = import_one(
            ImportFormat::Eft,
            "[Kestrel, Shared Name]\n\nLight Missile Launcher I\n\n\nScourge Light Missile x160\n".into(),
        )
        .await;
        let bad_mid = esi
            .manage_push_fittings(
                &preview,
                push::PushFittingAction::PreviewPost {
                    server: "Tranquility".into(),
                    connection: conn_123.clone(),
                    character_id: 123,
                    workspace: None,
                    revision: None,
                    loaded_charges: None,
                    include_notes: None,
                    fits: Some(vec![
                        PushFitInput {
                            workspace: ws_c1,
                            revision: rev_c1,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: ws_bad,
                            revision: rev_bad,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: ws_c2,
                            revision: rev_c2,
                            loaded_charges: false,
                            include_notes: false,
                        },
                    ]),
                },
                &cancel,
            )
            .unwrap_err();
        assert!(bad_mid.field.starts_with("fits[1]."), "{bad_mid:?}");
        assert!(
            bad_mid
                .detail
                .contains(&format!("Entry 2 (workspace {ws_bad} revision {rev_bad})")),
            "{bad_mid:?}"
        );
        assert!(bad_mid.detail.contains("omit it"), "{bad_mid:?}");
        assert!(push.list_active().unwrap().is_empty());
        assert_eq!(push.slot_count(conn_123_id), 0);
        assert_eq!(push.snapshot_bytes(), (0, 0));

        // 5. Unknown handle and mixed character mismatch are both rejected before preparation.
        let bad_handle = esi
            .manage_push_fittings(
                &preview,
                push::PushFittingAction::PreviewPost {
                    server: "Tranquility".into(),
                    connection: "00000000-0000-0000-0000-000000000000".into(),
                    character_id: 123,
                    workspace: Some(ws_c1),
                    revision: Some(rev_c1),
                    loaded_charges: Some(false),
                    include_notes: None,
                    fits: None,
                },
                &cancel,
            )
            .unwrap_err();
        assert_eq!(bad_handle.code, "esi_unknown_handle");

        let wrong_char = esi
            .manage_push_fittings(
                &preview,
                push::PushFittingAction::PreviewPost {
                    server: "Tranquility".into(),
                    connection: conn_123.clone(),
                    character_id: 456,
                    workspace: Some(ws_c1),
                    revision: Some(rev_c1),
                    loaded_charges: Some(false),
                    include_notes: None,
                    fits: None,
                },
                &cancel,
            )
            .unwrap_err();
        assert_eq!(wrong_char.code, "esi_character_mismatch");

        // 6. Equal names with different final cargo are accepted as one batch.
        let push::PushFittingOutcome::Preview(accepted) = esi
            .manage_push_fittings(
                &preview,
                push::PushFittingAction::PreviewPost {
                    server: "Tranquility".into(),
                    connection: conn_123,
                    character_id: 123,
                    workspace: None,
                    revision: None,
                    loaded_charges: None,
                    include_notes: None,
                    fits: Some(vec![
                        PushFitInput {
                            workspace: ws_c1,
                            revision: rev_c1,
                            loaded_charges: false,
                            include_notes: false,
                        },
                        PushFitInput {
                            workspace: ws_c2,
                            revision: rev_c2,
                            loaded_charges: false,
                            include_notes: false,
                        },
                    ]),
                },
                &cancel,
            )
            .unwrap()
        else {
            panic!("expected preview");
        };
        assert_eq!(accepted.fits.len(), 2);
        assert_eq!(accepted.fits[0].meta.final_name, "Shared Name");
        assert_eq!(accepted.fits[1].meta.final_name, "Shared Name");
    });
}

#[test]
fn disconnect_recovery_matrix_covers_release_and_reauth_across_all_phases() {
    test_runtime().block_on(async {
        let clock = ManualClock::new();
        let provider = Arc::new(PushFakeEve::default());
        let push = Arc::new(PushManager::with_clock(
            PushConfig::default(),
            clock.clone(),
        ));
        let other_session_push = Arc::new(PushManager::with_clock(
            PushConfig::default(),
            clock.clone(),
        ));
        let esi = push_service(provider.clone(), push.clone());

        let prep_three = |conn_id: Uuid, char_id: u64, tag: &str| {
            let tag = tag.to_owned();
            esi.prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(char_id, &format!("Pilot {char_id}")),
                    (1..=3)
                        .map(|revision| PushFitInput {
                            workspace: 1,
                            revision,
                            loaded_charges: false,
                            include_notes: false,
                        })
                        .collect(),
                ),
                &CancellationToken::new(),
                move |i| {
                    Ok(sample_prepared(
                        1,
                        i.revision,
                        &format!("{tag}{}", i.revision),
                        i.revision,
                        "",
                    ))
                },
                |_| true,
            )
        };

        // 1. Release BEFORE approval (after handoff): zero sends, zero-handle status works,
        //    cross-session & wrong-character lookups fail, immediate reconnect allows a new review.
        let (conn1, conn1_str) = connect_read(&esi, 123);
        let p_pre = prep_three(conn1, 123, "Pre").unwrap();
        let t_pre = url_token_from(&p_pre.review_url);
        let h_pre = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_pre,
            123,
            vec![0, 1, 2],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        esi.release(&conn1_str).await.unwrap();
        assert!(esi.store().unwrap().connections.is_empty());
        let st_pre = push.status(&p_pre.review_id, 123).unwrap();
        assert_eq!(st_pre.phase, ReviewPhase::Settled);
        assert_eq!(st_pre.stop_reason, Some(StopReason::ConnectionClosed));
        assert_eq!(
            esi.push_approve(t_pre, &h_pre.tab_secret, &h_pre.approval_token, &[0, 1, 2])
                .unwrap_err()
                .code,
            "permission_denied"
        );
        assert!(provider.post_bodies.lock().unwrap().is_empty());
        assert_eq!(
            push.status(&p_pre.review_id, 999).unwrap_err().code,
            "review_unavailable"
        );
        assert_eq!(
            other_session_push
                .status(&p_pre.review_id, 123)
                .unwrap_err()
                .code,
            "review_unavailable"
        );

        // 2. Release DURING request 2 of 3 + immediate reconnect:
        //    blocks new review while Stopping, preserves ID 1, settles 2 once, never sends 3.
        let (conn2, conn2_str) = connect_read(&esi, 123);
        let p_mid = prep_three(conn2, 123, "Mid").unwrap();
        let t_mid = url_token_from(&p_mid.review_url);
        let h_mid = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_mid,
            123,
            vec![0, 1, 2],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        *provider.pause_post_index.lock().unwrap() = Some(1);
        provider.post_replies.lock().unwrap().extend([
            Ok(301),
            Err(PostFittingError::unknown(
                crate::mcp::esi::fittings::unconfirmed(),
            )),
        ]);
        esi.push_approve(t_mid, &h_mid.tab_secret, &h_mid.approval_token, &[0, 1, 2])
            .unwrap();
        provider.post_started.notified().await;

        esi.release(&conn2_str).await.unwrap();
        assert!(esi.store().unwrap().connections.is_empty());
        assert_eq!(
            push.status(&p_mid.review_id, 123).unwrap().phase,
            ReviewPhase::Stopping
        );

        // Reconnect immediately while Stopping: new handle is blocked from preparing another review.
        let (conn2_re, conn2_re_str) = connect_read(&esi, 123);
        let blocked = prep_three(conn2_re, 123, "Blocked").expect_err("blocked");
        assert_eq!(blocked.code, "review_in_progress");
        assert!(blocked.detail.contains("(stopping)"));

        // Finish request 2 as outcome_unknown.
        provider.finish_post.notify_one();
        let settled_mid = wait_settled(&esi, &p_mid.review_id, 123).await;
        assert_eq!(settled_mid.fits[0].fitting_id, Some(301));
        assert_eq!(settled_mid.fits[1].status, EntryStatus::OutcomeUnknown);
        assert_eq!(settled_mid.fits[2].status, EntryStatus::NotSent);
        assert!(settled_mid.needs_in_game_check);
        assert_eq!(settled_mid.remaining_seconds, 300);
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 2);

        // 3. Release AFTER settlement + immediate reconnect: original retention deadline unchanged
        //    and in-game check survives release, reconnect and result expiry.
        clock.advance(Duration::from_secs(100));
        assert_eq!(
            push.status(&p_mid.review_id, 123)
                .unwrap()
                .remaining_seconds,
            200
        );
        esi.release(&conn2_re_str).await.unwrap();
        let (conn_after_rel, _) = connect_read(&esi, 123);
        let after_rel = push.status(&p_mid.review_id, 123).unwrap();
        assert_eq!(after_rel.remaining_seconds, 200);
        assert!(after_rel.needs_in_game_check);
        clock.advance(Duration::from_secs(200));
        assert_eq!(
            push.status(&p_mid.review_id, 123).unwrap_err().code,
            "review_unavailable"
        );
        // Unresolved in-game check survives result expiry and reconnect.
        let check_survives = prep_three(conn_after_rel, 123, "AfterExp").unwrap();
        assert!(check_survives.needs_in_game_check);
        push.cancel(&check_survives.review_id, 123).unwrap();

        // 4. esi_reauth_required DURING request 2 of 3 and AFTER settlement (pilot 456).
        let connect_expiring_456 = || {
            let mut g = grant("expired-read-456", "stale-refresh-456", 0);
            g.identity = pilot(456, "Pilot 456");
            let AttemptStatus::Connected { connection, .. } = esi.store().unwrap().connect(g)
            else {
                unreachable!()
            };
            (Uuid::parse_str(&connection).unwrap(), connection)
        };
        let (conn456, conn456_str) = connect_expiring_456();
        let p_reauth = prep_three(conn456, 456, "ReauthMid").unwrap();
        let t_reauth = url_token_from(&p_reauth.review_url);
        let h_reauth = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_reauth,
            456,
            vec![0, 1, 2],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        // post_bodies already has 2 entries; pause at index 3 (request 2 of this 3-fit batch).
        *provider.pause_post_index.lock().unwrap() = Some(3);
        provider.post_replies.lock().unwrap().extend([
            Ok(401),
            Err(PostFittingError::unknown(
                crate::mcp::esi::fittings::unconfirmed(),
            )),
        ]);
        esi.push_approve(
            t_reauth,
            &h_reauth.tab_secret,
            &h_reauth.approval_token,
            &[0, 1, 2],
        )
        .unwrap();
        provider.post_started.notified().await;

        provider.fail_refresh_reauth.store(true, Ordering::SeqCst);
        let reauth_err = esi
            .read(ReadRequest {
                connection: conn456_str,
                resource: ReadResource::Skills,
            })
            .await
            .unwrap_err();
        assert_eq!(reauth_err.code, "esi_reauth_required");
        assert_eq!(
            push.status(&p_reauth.review_id, 456).unwrap().phase,
            ReviewPhase::Stopping
        );

        // Immediate reconnect while Stopping still blocks another review until settlement.
        let (conn456_re, conn456_re_str) = connect_expiring_456();
        let blocked_456 =
            prep_three(conn456_re, 456, "Blocked456").expect_err("blocked while stopping");
        assert_eq!(blocked_456.code, "review_in_progress");
        assert!(blocked_456.detail.contains("(stopping)"));

        provider.finish_post.notify_one();
        let settled_456 = wait_settled(&esi, &p_reauth.review_id, 456).await;
        assert_eq!(settled_456.fits[0].fitting_id, Some(401));
        assert_eq!(settled_456.fits[1].status, EntryStatus::OutcomeUnknown);
        assert_eq!(settled_456.fits[2].status, EntryStatus::NotSent);
        assert!(settled_456.needs_in_game_check);
        assert_eq!(settled_456.remaining_seconds, 300);
        assert_eq!(provider.post_bodies.lock().unwrap().len(), 4);

        // esi_reauth_required AFTER settlement + immediate reconnect keeps original retention clock.
        clock.advance(Duration::from_secs(120));
        let reauth_after = esi
            .read(ReadRequest {
                connection: conn456_re_str,
                resource: ReadResource::Skills,
            })
            .await
            .unwrap_err();
        assert_eq!(reauth_after.code, "esi_reauth_required");
        let _reconnected_456 = connect_read(&esi, 456);
        let retained_456 = push.status(&p_reauth.review_id, 456).unwrap();
        assert_eq!(retained_456.remaining_seconds, 180);
        assert!(retained_456.needs_in_game_check);
        clock.advance(Duration::from_secs(180));
        assert_eq!(
            push.status(&p_reauth.review_id, 456).unwrap_err().code,
            "review_unavailable"
        );
    });
}

#[test]
fn task_creation_failure_exchange_abort_worker_abort_and_64kib_guidance() {
    // 1. Over-64 KiB body rejection identifies 1-based position, source revision and how to fix/omit.
    let clock = ManualClock::new();
    let provider = Arc::new(PushFakeEve::default());
    let push = Arc::new(PushManager::with_clock(
        PushConfig::default(),
        clock.clone(),
    ));
    let esi = push_service(provider.clone(), push.clone());
    let (conn_id, _) = connect_read(&esi, 123);
    let oversized = esi
        .prepare_push_review_with(
            &push,
            target(
                conn_id,
                pilot(123, "Pilot 123"),
                vec![
                    PushFitInput {
                        workspace: 7,
                        revision: 11,
                        loaded_charges: false,
                        include_notes: false,
                    },
                    PushFitInput {
                        workspace: 7,
                        revision: 12,
                        loaded_charges: false,
                        include_notes: false,
                    },
                ],
            ),
            &CancellationToken::new(),
            |i| {
                let mut prepared =
                    sample_prepared(7, i.revision, &format!("Fit {}", i.revision), 1, "");
                if i.revision == 12 {
                    prepared.body = "x".repeat(65 * 1024);
                }
                Ok(prepared)
            },
            |_| true,
        )
        .expect_err("over 64 KiB body rejected");
    assert_eq!(oversized.code, "resource_limit");
    assert_eq!(oversized.field, "fits[1].revision");
    assert!(
        oversized
            .detail
            .contains("Entry 2 (workspace 7 revision 12)")
    );
    assert!(oversized.detail.contains("64 KiB"));
    assert!(oversized.detail.contains("omit this entry"));
    assert_eq!(push.snapshot_bytes(), (0, 0));

    // 2. Approval when no Tokio runtime is available closes the review with zero sends.
    let p_no_rt = esi
        .prepare_push_review_with(
            &push,
            target(
                conn_id,
                pilot(123, "Pilot 123"),
                vec![PushFitInput {
                    workspace: 1,
                    revision: 1,
                    loaded_charges: false,
                    include_notes: false,
                }],
            ),
            &CancellationToken::new(),
            |i| Ok(sample_prepared(1, i.revision, "NoRt", 1, "")),
            |_| true,
        )
        .unwrap();
    let t_no_rt = url_token_from(&p_no_rt.review_url);
    let h_no_rt = test_runtime().block_on(authorize_and_handoff(
        &esi,
        &push,
        &provider,
        t_no_rt,
        123,
        vec![0],
        clock.now() + Duration::from_secs(600),
    ));
    let no_rt_err = esi
        .push_approve(t_no_rt, &h_no_rt.tab_secret, &h_no_rt.approval_token, &[0])
        .expect_err("task creation fails outside runtime");
    assert_eq!(no_rt_err.code, "esi_unavailable");
    let st_no_rt = push.status(&p_no_rt.review_id, 123).unwrap();
    assert_eq!(st_no_rt.phase, ReviewPhase::Settled);
    assert_eq!(st_no_rt.stop_reason, Some(StopReason::DispatchUnavailable));
    assert!(provider.post_bodies.lock().unwrap().is_empty());

    // 3. Dropping an in-flight token exchange future invokes PushExchangeGuard -> AuthorizationFailed.
    test_runtime().block_on(async {
        let p_ex = esi
            .prepare_push_review_with(
                &push,
                target(
                    conn_id,
                    pilot(123, "Pilot 123"),
                    vec![PushFitInput {
                        workspace: 1,
                        revision: 2,
                        loaded_charges: false,
                        include_notes: false,
                    }],
                ),
                &CancellationToken::new(),
                |i| Ok(sample_prepared(1, i.revision, "AbortEx", 1, "")),
                |_| true,
            )
            .unwrap();
        let t_ex = url_token_from(&p_ex.review_url);
        let page = push.selection_page(t_ex).unwrap().unwrap();
        let auth = esi
            .push_authorize(
                t_ex,
                AuthorizeRequest {
                    form_token: page.authorize_form_token,
                    secret_digest: sha256_bytes("ex-sec"),
                    channel: random_secret().unwrap(),
                    selected_indices: vec![0],
                },
            )
            .unwrap();
        let oauth_state = auth
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        provider.pause_exchange.store(true, Ordering::SeqCst);
        let esi_ex = esi.clone();
        let task = tokio::spawn(async move {
            let _ = esi_ex
                .push_callback(&oauth_state, &ConsentCallback::Code("abort-code"))
                .await;
        });
        provider.exchange_started.notified().await;
        task.abort();
        let _ = task.await;
        provider.pause_exchange.store(false, Ordering::SeqCst);
        let st_ex = push.status(&p_ex.review_id, 123).unwrap();
        assert_eq!(st_ex.phase, ReviewPhase::Settled);
        assert_eq!(st_ex.stop_reason, Some(StopReason::AuthorizationFailed));
        assert!(provider.post_bodies.lock().unwrap().is_empty());
    });

    // 4. Aborting a worker task while fit 2 of 3 is in flight invokes WorkerGuard -> OutcomeUnknown.
    let worker_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let p_abort = esi
        .prepare_push_review_with(
            &push,
            target(
                conn_id,
                pilot(123, "Pilot 123"),
                (1..=3)
                    .map(|revision| PushFitInput {
                        workspace: 1,
                        revision,
                        loaded_charges: false,
                        include_notes: false,
                    })
                    .collect(),
            ),
            &CancellationToken::new(),
            |i| {
                Ok(sample_prepared(
                    1,
                    i.revision,
                    &format!("W{}", i.revision),
                    i.revision,
                    "",
                ))
            },
            |_| true,
        )
        .unwrap();
    let t_abort = url_token_from(&p_abort.review_url);
    worker_rt.block_on(async {
        let h_abort = authorize_and_handoff(
            &esi,
            &push,
            &provider,
            t_abort,
            123,
            vec![0, 1, 2],
            clock.now() + Duration::from_secs(600),
        )
        .await;
        *provider.pause_post_index.lock().unwrap() = Some(1);
        provider.post_replies.lock().unwrap().push_back(Ok(801));
        esi.push_approve(
            t_abort,
            &h_abort.tab_secret,
            &h_abort.approval_token,
            &[0, 1, 2],
        )
        .unwrap();
        provider.post_started.notified().await;
    });
    // Shutting down the runtime cancels the in-flight worker task and runs WorkerGuard::drop.
    drop(worker_rt);
    let st_abort = push.status(&p_abort.review_id, 123).unwrap();
    assert_eq!(st_abort.phase, ReviewPhase::Settled);
    assert_eq!(st_abort.stop_reason, Some(StopReason::OutcomeUnknown));
    assert_eq!(st_abort.fits[0].fitting_id, Some(801));
    assert_eq!(st_abort.fits[1].status, EntryStatus::OutcomeUnknown);
    assert_eq!(st_abort.fits[2].status, EntryStatus::NotSent);
    assert!(st_abort.needs_in_game_check);
    assert_eq!(provider.post_bodies.lock().unwrap().len(), 2);
}
