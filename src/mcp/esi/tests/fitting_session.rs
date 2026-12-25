//! Run ESI fitting changes through the public MCP dispatcher against a loopback HTTP service.
use super::*;
use axum::Router;

pub(super) const TOOL: &str = "manage_esi_fittings";

pub(super) fn connect(esi: &Esi, id: u64, writes: bool) -> String {
    let mut grant = grant(
        if id == 123 {
            "fixture-active-token"
        } else {
            "fixture-access-token"
        },
        "",
        3600,
    );
    grant.scope = ScopeSet::from_legacy_flag(writes);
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

pub(super) struct Session {
    pub(super) read: BufReader<ReadHalf<DuplexStream>>,
    pub(super) write: WriteHalf<DuplexStream>,
    pub(super) next: u32,
    task: JoinHandle<()>,
    fixture: JoinHandle<()>,
}

impl Session {
    pub(super) async fn call(&mut self, name: &str, args: Value) -> Value {
        self.next += 1;
        let result = call_tool(&mut self.read, &mut self.write, self.next, name, args).await;
        assert!(!result.is_null(), "{name}: protocol error");
        result
    }

    pub(super) async fn fitting(&mut self, args: Value) -> Value {
        let result = self.call(TOOL, args).await;
        let data = &result["structuredContent"];
        assert!(data.is_object(), "{result}");
        assert_eq!(result["isError"], data.get("code").is_some(), "{data}");
        data.clone()
    }

    pub(super) async fn start(router: Router) -> (Self, Arc<Esi>) {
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
        let (read, write, task) = mcp_fixture(service.clone()).await;

        (
            Self {
                read,
                write,
                next: 1,
                task,
                fixture,
            },
            service,
        )
    }

    pub(super) async fn stop(mut self) {
        self.write.shutdown().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), self.task)
            .await
            .unwrap()
            .unwrap();
        self.fixture.abort();
    }
}
