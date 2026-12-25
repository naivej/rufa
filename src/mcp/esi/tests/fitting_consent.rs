//! Resolve the exact approved scope set on both sides of a refresh, including scope downgrade.

use super::*;

#[test]
fn consent_and_refresh_cannot_add_or_drop_fitting_writes() {
    test_runtime().block_on(async {
        for requested in [false, true] {
            for granted in [false, true] {
                for refreshed in [false, true] {
                    let provider = Arc::new(FakeEve::default());
                    provider.grant_writes.store(granted, Ordering::SeqCst);
                    let mut service = setup(34567, provider.clone());
                    Arc::get_mut(&mut service).unwrap().allow_fitting_writes = true;
                    let begin = service.begin().unwrap();
                    let start = Uuid::parse_str(begin.sign_in_url.rsplit('/').next().unwrap()).unwrap();
                    let url = service.start_authorization(start, requested).unwrap();
                    let query = |key| url.query_pairs().find(|(name, _)| name == key).unwrap().1.into_owned();
                    assert_eq!(query("scope"), provider::scopes(requested).join(" "));
                    let connected = service.callback(&query("state"), ConsentCallback::Code("test-authorization-code")).await.unwrap();
                    let status = service.status(&begin.attempt, false).unwrap();
                    if requested != granted {
                        assert!(!connected);
                        assert!(matches!(status, AttemptStatus::Failed {issue} if issue.code == "esi_scope_mismatch"));
                        assert!(service.store().unwrap().connections.is_empty());
                        continue;
                    }
                    let AttemptStatus::Connected { connection, granted_scopes, .. } = status else {
                        panic!("the exact consent must connect");
                    };
                    assert!(connected);
                    assert_eq!(granted_scopes, provider::scopes(requested));
                    provider.grant_writes.store(refreshed, Ordering::SeqCst);
                    let read = service.read(ReadRequest {connection: connection.clone(), resource: ReadResource::Skills}).await;
                    if refreshed == requested {
                        assert!(matches!(read.unwrap(), ReadResult::Skills(_)));
                        assert_eq!(
                            service.connection(&connection).unwrap().scope,
                            ScopeSet::from_legacy_flag(requested)
                        );
                    } else {
                        assert_eq!(read.unwrap_err().code, "esi_reauth_required");
                        assert!(service.connection(&connection).is_err());
                    }
                    assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
                }
            }
        }
    });
}

#[test]
fn remembered_grants_cannot_request_writes() {
    let registration = Registration {
        client_id: "fixture-client".into(),
        redirect_uri: "http://127.0.0.1:34567/esi/callback".into(),
        allow_fitting_writes: true,
    };
    assert!(
        matches!(Esi::launch(registration, Some("test"), None), Err(error) if error.code == "esi_registration")
    );
}

#[test]
fn push_on_demand_cannot_combine_with_allow_fitting_writes() {
    let registration = Registration {
        client_id: "fixture-client".into(),
        redirect_uri: "http://127.0.0.1:34567/esi/callback".into(),
        allow_fitting_writes: true,
    };
    assert!(matches!(
        Esi::launch(registration, None, Some(PushConfig::default())),
        Err(error) if error.code == "esi_registration"
    ));
}

#[test]
fn read_sign_in_and_refresh_reject_write_only_grants() {
    test_runtime().block_on(async {
        for requested_writes in [false, true] {
            let provider = Arc::new(FakeEve::default());
            *provider.grant_scope_override.lock().unwrap() = Some(ScopeSet::WriteOnly);
            let mut service = setup(34567, provider.clone());
            Arc::get_mut(&mut service).unwrap().allow_fitting_writes = requested_writes;
            let begin = service.begin().unwrap();
            let start = Uuid::parse_str(begin.sign_in_url.rsplit('/').next().unwrap()).unwrap();
            let url = service
                .start_authorization(start, requested_writes)
                .unwrap();
            let state = url
                .query_pairs()
                .find(|(name, _)| name == "state")
                .unwrap()
                .1
                .into_owned();
            let connected = service
                .callback(&state, ConsentCallback::Code("test-authorization-code"))
                .await
                .unwrap();
            assert!(!connected);
            let status = service.status(&begin.attempt, false).unwrap();
            assert!(
                matches!(status, AttemptStatus::Failed { issue } if issue.code == "esi_scope_mismatch")
            );
            assert!(service.store().unwrap().connections.is_empty());
        }

        // A valid read connection must reject a WriteOnly token on refresh and disconnect.
        let provider = Arc::new(FakeEve::default());
        let service = setup(34567, provider.clone());
        let begin = service.begin().unwrap();
        let start = Uuid::parse_str(begin.sign_in_url.rsplit('/').next().unwrap()).unwrap();
        let url = service.start_authorization(start, false).unwrap();
        let state = url
            .query_pairs()
            .find(|(name, _)| name == "state")
            .unwrap()
            .1
            .into_owned();
        assert!(
            service
                .callback(&state, ConsentCallback::Code("test-authorization-code"))
                .await
                .unwrap()
        );
        let AttemptStatus::Connected { connection, .. } =
            service.status(&begin.attempt, false).unwrap()
        else {
            panic!("expected read connection");
        };
        *provider.grant_scope_override.lock().unwrap() = Some(ScopeSet::WriteOnly);
        let err = service
            .read(ReadRequest {
                connection: connection.clone(),
                resource: ReadResource::Skills,
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, "esi_reauth_required");
        assert!(service.connection(&connection).is_err());
        assert_eq!(provider.refreshes.load(Ordering::SeqCst), 1);
    });
}
