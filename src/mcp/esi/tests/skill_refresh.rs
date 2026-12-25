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

#[test]
#[ignore = "requires the pinned Pyfa database via RUFA_EVE_DB"]
fn skill_refresh_and_sign_in_lifetimes_vary_independently() {
    use crate::mcp::esi::skill_refresh::{RefreshRequest, SKILL_REFRESH_PREVIEW_LIFETIME};
    use rufa::preview::{AttachProfile, ProfileAccess};

    assert_eq!(ATTEMPT_LIFETIME, Duration::from_secs(300));
    assert_eq!(SKILL_REFRESH_PREVIEW_LIFETIME, Duration::from_secs(300));

    struct RefreshFakeEve;
    impl EsiProvider for RefreshFakeEve {
        fn exchange<'a>(&'a self, _: &'a str, _: &'a str) -> Reply<'a, Grant> {
            unreachable!()
        }
        fn refresh<'a>(
            &'a self,
            _: &'a str,
            _: &'a mut provider::BeforeRefresh<'a>,
        ) -> Reply<'a, Grant> {
            unreachable!()
        }
        fn read<'a>(&'a self, _: u64, _: &'a str, resource: ReadResource) -> Reply<'a, ReadResult> {
            Box::pin(async move {
                Ok(match resource {
                    ReadResource::Skills => ReadResult::Skills(
                        serde_json::from_value(json!({
                            "skills":[{"skill_id":3319,"active_skill_level":3,"trained_skill_level":4,"skillpoints_in_skill":48000}],
                            "total_sp":48000,"unallocated_sp":0
                        }))
                        .unwrap(),
                    ),
                    ReadResource::SecurityStatus => ReadResult::SecurityStatus(
                        provider::SecurityStatus {
                            security_status: 1.5,
                        },
                    ),
                    ReadResource::Fittings => unreachable!(),
                })
            })
        }
        fn post_fitting<'a>(
            &'a self,
            _: u64,
            _: &'a str,
            _: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<u64, PostFittingError>> + Send + 'a>> {
            unreachable!()
        }
        fn delete_fitting<'a>(&'a self, _: u64, _: &'a str, _: u64) -> Reply<'a, ()> {
            unreachable!()
        }
    }

    let eve_db = PathBuf::from(env::var_os("RUFA_EVE_DB").expect("RUFA_EVE_DB"));
    test_runtime().block_on(async {
        for (label, attempt_ttl, refresh_ttl, expect_attempt_expired, expect_commit_ok) in [
            (
                "short_signin_long_refresh",
                Duration::from_millis(60),
                Duration::from_secs(300),
                true,
                true,
            ),
            (
                "long_signin_short_refresh",
                Duration::from_secs(300),
                Duration::from_millis(60),
                false,
                false,
            ),
        ] {
            let temp = env::temp_dir().join(format!("rufa-skill-ttl-{}", Uuid::new_v4()));
            fs::create_dir_all(&temp).unwrap();
            let profile = temp.join("p");
            let backups = temp.join("b");
            create_private_dir(&profile);
            create_private_dir(&backups);
            let mut lease_opts = fs::File::options();
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                lease_opts.mode(0o600);
            }
            lease_opts
                .write(true)
                .create_new(true)
                .open(profile.join("rufa-profile.lease"))
                .unwrap();
            let db = Connection::open(profile.join("saveddata.db")).unwrap();
            db.execute_batch(concat!(
                include_str!("../../../../tests/fixtures/pyfa-schema-51.sql"),
                include_str!("../../../../tests/fixtures/linked-character.sql")
            ))
            .unwrap();
            drop(db);

            let mut preview = Preview::open(&eve_db).unwrap();
            preview
                .register_offline_deployment(&profile, &backups)
                .unwrap();
            let preview = Arc::new(preview);
            let attached = preview
                .attach_profile(AttachProfile {
                    save_directory: profile.to_string_lossy().into_owned(),
                })
                .unwrap();
            let ProfileAccess::ManagedOffline {
                profile_generation, ..
            } = attached.access
            else {
                panic!("expected managed offline profile");
            };

            let mut esi = Esi::new(
                "fixture-client".into(),
                "http://127.0.0.1:34567/esi/callback".into(),
                34567,
                Arc::new(RefreshFakeEve),
            );
            esi.attempt_lifetime = attempt_ttl;
            esi.skill_refresh_lifetime = refresh_ttl;
            let conn = fitting_session::connect(&esi, 123, false);

            let begin = esi.begin().unwrap();
            let cancel = CancellationToken::new();
            let previewed = esi
                .refresh_character(
                    &preview,
                    RefreshRequest::Preview {
                        profile: attached.profile,
                        character_id: 3,
                        eve_character_id: 123,
                        connection: conn.clone(),
                    },
                    &cancel,
                )
                .await
                .unwrap();

            tokio::time::sleep(Duration::from_millis(90)).await;

            let sign_in_status = esi.status(&begin.attempt, false).unwrap();
            assert_eq!(
                matches!(sign_in_status, AttemptStatus::Expired),
                expect_attempt_expired,
                "{label}"
            );

            let committed = esi
                .refresh_character(
                    &preview,
                    RefreshRequest::Commit {
                        profile: attached.profile,
                        character_id: 3,
                        eve_character_id: 123,
                        connection: conn,
                        profile_generation,
                        operation_id: format!("op-{label}"),
                        expected_character_revision: previewed.edit.character_revision,
                    },
                    &cancel,
                )
                .await;
            assert_eq!(committed.is_ok(), expect_commit_ok, "{label}");
            let _ = fs::remove_dir_all(&temp);
        }
    });
}

fn create_private_dir(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    }
    #[cfg(windows)]
    {
        use std::{
            ffi::c_void,
            os::windows::{
                ffi::OsStrExt,
                io::{AsRawHandle, FromRawHandle},
            },
            ptr,
        };
        use windows_sys::Win32::{
            Foundation::LocalFree,
            Security::{
                Authorization::{
                    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                },
                GetTokenInformation, SECURITY_ATTRIBUTES, SetTokenInformation,
                TOKEN_ADJUST_DEFAULT, TOKEN_OWNER, TOKEN_QUERY, TOKEN_USER, TokenOwner, TokenUser,
            },
            Storage::FileSystem::CreateDirectoryW,
            System::Threading::{GetCurrentProcess, OpenProcessToken},
        };
        struct LocalGuard(*mut c_void);
        impl Drop for LocalGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { LocalFree(self.0) };
                }
            }
        }
        let mut token = ptr::null_mut();
        assert_ne!(
            unsafe {
                OpenProcessToken(
                    GetCurrentProcess(),
                    TOKEN_QUERY | TOKEN_ADJUST_DEFAULT,
                    &mut token,
                )
            },
            0
        );
        let token = unsafe { fs::File::from_raw_handle(token) };
        let mut len = 0u32;
        unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                ptr::null_mut(),
                0,
                &mut len,
            );
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(size_of::<u64>())];
        assert_ne!(
            unsafe {
                GetTokenInformation(
                    token.as_raw_handle(),
                    TokenUser,
                    buf.as_mut_ptr().cast::<c_void>(),
                    len,
                    &mut len,
                )
            },
            0
        );
        let user = unsafe { (*(buf.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        // Match managed_backup/windows.rs so elevated Windows CI runners assign the current user as owner.
        let owner = TOKEN_OWNER { Owner: user };
        assert_ne!(
            unsafe {
                SetTokenInformation(
                    token.as_raw_handle(),
                    TokenOwner,
                    ptr::from_ref(&owner).cast(),
                    size_of::<TOKEN_OWNER>() as u32,
                )
            },
            0
        );
        let mut sid_ptr = ptr::null_mut();
        assert_ne!(unsafe { ConvertSidToStringSidW(user, &mut sid_ptr) }, 0);
        let _sid_guard = LocalGuard(sid_ptr.cast());
        let mut sid_len = 0;
        while unsafe { *sid_ptr.add(sid_len) } != 0 {
            sid_len += 1;
        }
        let sid =
            String::from_utf16(unsafe { std::slice::from_raw_parts(sid_ptr, sid_len) }).unwrap();
        let sddl: Vec<u16> = format!("D:P(A;OICI;FA;;;{sid})\0").encode_utf16().collect();
        let mut sd = ptr::null_mut();
        assert_ne!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    1,
                    &mut sd,
                    ptr::null_mut(),
                )
            },
            0
        );
        let _sd_guard = LocalGuard(sd);
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        assert_ne!(
            unsafe { CreateDirectoryW(wide.as_ptr(), &attrs) },
            0,
            "CreateDirectoryW failed for {}",
            path.display()
        );
    }
}
