//! Serve only the controlled Get Skills replay on a marked, credential-free Pyfa copy.

use super::*;
use rusqlite::{Connection, OpenFlags};
use std::{env, fs, path::PathBuf};

fn deployment() -> Preview {
    let profile = PathBuf::from(env::var_os("RUFA_SKILL_PROFILE").unwrap());
    let backup = PathBuf::from(env::var_os("RUFA_SKILL_BACKUP").unwrap());
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join(".pyfa-fixture-work/esi-skill-sync")
        .canonicalize()
        .unwrap();
    let parent = profile.parent().unwrap().canonicalize().unwrap();
    assert!(parent.starts_with(root));
    for path in [&profile, &backup] {
        assert_eq!(
            path.canonicalize().unwrap().parent(),
            Some(parent.as_path())
        );
    }
    let owner = fs::read_to_string(profile.join("rufa-fixture-owner")).unwrap();
    assert!(Uuid::parse_str(&owner).is_ok());
    assert_eq!(owner, env::var("RUFA_SKILL_OWNER").unwrap());
    let db = Connection::open_with_flags(
        profile.join("saveddata.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let synthetic: bool = db
        .query_row(
            "SELECT COUNT(*)=3 AND MIN(characterID)=123 AND MAX(characterID)=125
             AND COUNT(DISTINCT characterID)=3 AND SUM(accessToken='' AND refreshToken='')=3
             AND EXISTS(SELECT 1 FROM characters WHERE ID=3 AND name='Controlled refresh pilot')
             FROM ssoCharacter",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(synthetic);
    drop(db);
    let mut preview = Preview::open(Path::new(&env::var_os("RUFA_EVE_DB").unwrap())).unwrap();
    preview
        .register_offline_deployment(&profile, &backup)
        .unwrap();
    preview
}

#[test]
#[ignore = "run only through tools.mcp.esi_skill_refresh with the stock Pyfa snapshots"]
fn controlled_refresh() {
    if env::var_os("RUFA_SKILL_PROFILE").is_none() {
        eprintln!("Skipping controlled Get Skills without tools.mcp.esi_skill_refresh");
        return;
    }
    let preview = Arc::new(deployment());
    test_runtime().block_on(async {
        let port: u16 = env::var("RUFA_SKILL_PORT").unwrap().parse().unwrap();
        let uri = "http://127.0.0.1:34567/esi/callback";
        let provider = EveProvider::new("fixture-client".into(), uri.into())
            .unwrap()
            .with_esi_fixture(port);
        let esi = Esi::new(
            "fixture-client".into(),
            uri.into(),
            34567,
            Arc::new(provider),
        );
        for id in [123, 124] {
            fitting_session::connect(&esi, id, false);
        }
        let esi = Some(Ok(Arc::new(esi)));
        let mut tool_router = Server::tool_router(esi.as_ref(), false);
        for tool in tool_router.list_all() {
            if !matches!(
                tool.name.as_ref(),
                "attach_profile"
                    | "get_esi_connection"
                    | "release_esi_connection"
                    | "refresh_saved_character"
                    | "describe_environment"
            ) {
                tool_router.remove_route(&tool.name);
            }
        }
        let server = Server {
            preview,
            tool_router,
            esi,
            dynamic_items: Arc::default(),
            live: None,
            market: Default::default(),
        };
        // Separate the test harness preamble from the first JSON-RPC response.
        println!("RUFA_SKILL_READY");
        let (read, write) = rmcp::transport::stdio();
        server
            .serve(AsyncRwTransport::<RoleServer, _, _>::new(read, write))
            .await
            .unwrap()
            .waiting()
            .await
            .unwrap();
    });
}
