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
                        assert_eq!(service.connection(&connection).unwrap().fitting_writes, requested);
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

#[cfg(feature = "esi-development-vault")]
#[test]
fn remembered_grants_cannot_request_writes() {
    let registration = Registration {
        client_id: "fixture-client".into(),
        redirect_uri: "http://127.0.0.1:34567/esi/callback".into(),
        allow_fitting_writes: true,
    };
    assert!(
        matches!(Esi::launch(registration, Some("test")), Err(error) if error.code == "esi_registration")
    );
}
