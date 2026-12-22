use super::{
    managed_backup::provision_test_root,
    managed_save::{
        CoordinatedOfflineProfile, LiveReplacement, ManagedLiveProfile, OfflineSaveCommand,
        ReplacementBase, read_offline_receipt, verify_offline_save,
    },
    *,
};
use crate::preview::profiles::Attachment;
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

fn provision_lease(path: &Path) {
    let mut options = fs::File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.write(true).create_new(true).open(path).unwrap();
}

static NEXT_TEST: AtomicU64 = AtomicU64::new(0);

#[test]
#[ignore = "requires RUFA_EVE_DB"]
fn native_linked_refresh_rejects_wrong_account_and_recovers_without_a_grant() {
    use crate::preview::{AttachProfile, CharacterRefreshCommit, Preview, ProfileAccess};
    use std::sync::Arc;
    let eve_db = PathBuf::from(std::env::var_os("RUFA_EVE_DB").unwrap());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let token = CancellationToken::new();
    for journal in ["delete", "wal"] {
        let root = DisposableRoot::new(&format!("refresh-{journal}"));
        let profile = root.0.join("p");
        let backups = root.0.join("b");
        provision_test_root(&profile).unwrap();
        provision_test_root(&backups).unwrap();
        provision_lease(&profile.join("rufa-profile.lease"));
        let path = profile.join("saveddata.db");
        let db = Connection::open(&path).unwrap();
        db.pragma_update(None, "journal_mode", journal).unwrap();
        db.execute_batch(concat!(
            include_str!("../../../tests/fixtures/pyfa-schema-51.sql"),
            include_str!("../../../tests/fixtures/linked-character.sql")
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
            panic!("expected a private profile")
        };
        let handle = attached.profile;
        runtime.block_on(async {
            assert_eq!(preview.character_refresh_target(handle, 3, 124, &token).await.err().unwrap().code, "esi_character_not_saved");
            let target = preview.character_refresh_target(handle, 3, 123, &token).await.unwrap();
            let plan = preview.prepare_skill_refresh(target, BTreeMap::from([(3319, 4)]), Ok(1.0)).unwrap();
            let revision = plan.result().edit.character_revision;
            let request = || CharacterRefreshCommit {
                profile: handle, character_id: 3, eve_character_id: 123, profile_generation: profile_generation.clone(),
                operation_id: "native-refresh".into(), expected_character_revision: revision.clone(),
            };
            let saved = preview.commit_skill_refresh(request(), Some(Arc::new(plan)), &token).await.unwrap();
            let receipt = saved.edit.receipt.unwrap();
            let recovered = preview.commit_skill_refresh(request(), None, &token).await.unwrap();
            assert_eq!(recovered.edit.receipt.unwrap().backup_id, receipt.backup_id);
            let backup = managed_save::open_immutable_backup(&backups.join(receipt.backup_id)).unwrap();
            let count = |db: &Connection| db.query_row("SELECT count(*) FROM characterSkills WHERE characterID=3 AND itemID=3319 AND _Skill__level=4", [], |row| row.get::<_, i64>(0)).unwrap();
            assert_eq!(count(&backup), 0);
            assert_eq!(count(&Connection::open(&path).unwrap()), 1);
        });
    }
}

#[test]
fn price_clear_attests_committed_pages_and_retries_after_a_refresh() {
    use managed_save::preview_cache_clear;
    use sha2::{Digest, Sha256};
    for journal in ["delete", "wal"] {
        let root = DisposableRoot::new(&format!("cache-{journal}"));
        let profile = root.0.join("p");
        let backups = root.0.join("b");
        provision_test_root(&profile).unwrap();
        provision_test_root(&backups).unwrap();
        provision_lease(&profile.join("rufa-profile.lease"));
        let writer = Connection::open(profile.join("saveddata.db")).unwrap();
        writer.pragma_update(None, "journal_mode", journal).unwrap();
        writer.execute_batch("PRAGMA user_version=51;
            PRAGMA wal_autocheckpoint=0;
            CREATE TABLE miscdata (fieldName VARCHAR NOT NULL, fieldValue VARCHAR, PRIMARY KEY (fieldName));
            CREATE TABLE prices (typeID INTEGER NOT NULL, price FLOAT, time INTEGER NOT NULL, status INTEGER NOT NULL, PRIMARY KEY (typeID));
            INSERT INTO prices VALUES (34,4.5,120,2);").unwrap();
        let open = || CoordinatedOfflineProfile::open(&profile, &backups).unwrap();
        let original = open();
        let token = CancellationToken::new();
        let generation = original.generation();
        let preview = preview_cache_clear(&writer, generation, &token).unwrap();
        let clear = |deployment: &CoordinatedOfflineProfile| {
            deployment.clear_price_cache(generation, "cache-1", &preview.cache_revision, &token)
        };
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert_eq!(clear(&original).err().unwrap().code, "profile_busy");
        writer.execute_batch("ROLLBACK").unwrap();
        let saved = clear(&original).unwrap();
        let receipt = saved.receipt.unwrap();
        let path = backups.join(&receipt.backup_id);
        assert_eq!(
            format!("{:x}", Sha256::digest(fs::read(&path).unwrap())),
            receipt.backup_sha256
        );
        let backup = managed_save::open_immutable_backup(&path).unwrap();
        assert_eq!(
            backup
                .query_row("SELECT typeID FROM prices", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            34
        );
        assert_eq!(saved.current_rows, 0);
        writer
            .execute("INSERT INTO prices VALUES (35,5,125,2)", [])
            .unwrap();
        let retry = clear(&open()).unwrap();
        assert_eq!(retry.receipt.unwrap().backup_id, receipt.backup_id);
        assert_eq!(retry.current_rows, 1);
        assert_eq!(
            writer
                .query_row("SELECT typeID FROM prices", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            35
        );
    }
}

#[test]
fn process_exit_releases_lease_and_recovers_uncommitted_pages() {
    use managed_backup::ManagedBackup;
    use managed_save::inspect_profile_generation;
    use std::{ffi::OsStr, process::Command};
    const CHILD: &str = "RUFA_TEST_INTERRUPTED_SAVE";
    if let Some(path) = std::env::var_os(CHILD) {
        let root = PathBuf::from(path);
        let profile = root.join("p");
        let backups = root.join("b");
        assert_eq!(
            fs::read_to_string(root.join("rufa-fixture-owner")).unwrap(),
            std::env::var("RUFA_TEST_OWNER").unwrap()
        );
        let generation = inspect_profile_generation(&profile).unwrap();
        let live = ManagedLiveProfile::acquire(&profile, &backups, &generation);
        if std::env::var_os("RUFA_TEST_BUSY").is_some() {
            assert_eq!(live.err().unwrap().code, "profile_busy");
            return;
        }
        let _lease = live.unwrap();
        let _stage = ManagedBackup::create(&backups, OsStr::new("rufa-interrupted.db")).unwrap();
        let db = Connection::open_with_flags(
            profile.join("saveddata.db"),
            OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .unwrap();
        db.execute_batch(
            "PRAGMA cache_size=3; BEGIN IMMEDIATE;
            UPDATE example SET value=zeroblob(524288);",
        )
        .unwrap();
        // Bypass Drop for the writer, profile lease and backup root.
        std::process::exit(91);
    }
    for journal in ["delete", "wal"] {
        let root = DisposableRoot::new(&format!("exit-{journal}"));
        let owner = uuid::Uuid::new_v4().to_string();
        fs::write(root.0.join("rufa-fixture-owner"), &owner).unwrap();
        let profile = root.0.join("p");
        let backups = root.0.join("b");
        provision_test_root(&profile).unwrap();
        provision_test_root(&backups).unwrap();
        provision_lease(&profile.join("rufa-profile.lease"));
        let path = profile.join("saveddata.db");
        let db = Connection::open(&path).unwrap();
        db.pragma_update(None, "journal_mode", journal).unwrap();
        db.execute_batch(
            "PRAGMA user_version=51; CREATE TABLE example(value);
            INSERT INTO example VALUES('committed');",
        )
        .unwrap();
        drop(db);
        let generation = inspect_profile_generation(&profile).unwrap();
        let live = ManagedLiveProfile::acquire(&profile, &backups, &generation).unwrap();
        let child = |busy| {
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.args(["--exact", "preview::profile_storage::managed_save_tests::process_exit_releases_lease_and_recovers_uncommitted_pages"])
                .env(CHILD, &root.0).env("RUFA_TEST_OWNER", &owner);
            if busy {
                cmd.env("RUFA_TEST_BUSY", "1");
            }
            cmd.output().unwrap()
        };
        let contender = child(true);
        assert!(contender.status.success(), "{contender:?}");
        drop(live);
        let interrupted = child(false);
        assert_eq!(interrupted.status.code(), Some(91), "{interrupted:?}");
        let suffix = if journal == "wal" { "-wal" } else { "-journal" };
        assert!(
            fs::metadata(profile.join(format!("saveddata.db{suffix}")))
                .unwrap()
                .len()
                > 0
        );
        assert!(backups.join("rufa-stage.tmp").is_file());
        // Reopen offline first. A live startup or a writable test connection
        // would conceal a failure to recover a hot rollback journal.
        if journal == "delete" {
            assert!(ProfileStorage::open(&profile).is_err());
            let other = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(profile.join("rufa-profile.lease"))
                .unwrap();
            other.try_lock().unwrap();
            let denied = CoordinatedOfflineProfile::open(&profile, &backups)
                .err()
                .unwrap();
            assert_eq!(denied.code, "profile_busy");
            assert!(profile.join("saveddata.db-journal").is_file());
        }
        let offline = CoordinatedOfflineProfile::open(&profile, &backups).unwrap();
        assert_eq!(offline.generation(), generation);
        let recovered = connect(&profile).unwrap();
        assert_eq!(
            recovered
                .query_row("SELECT value FROM example", [], |row| row
                    .get::<_, String>(0))
                .unwrap(),
            "committed"
        );
        assert_eq!(
            recovered
                .query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
        drop(recovered);
        let _next = ManagedLiveProfile::acquire(&profile, &backups, &generation).unwrap();
        drop(ManagedBackup::create(&backups, OsStr::new("rufa-retry.db")).unwrap());
        assert!(!backups.join("rufa-stage.tmp").exists());
        assert!(!backups.join("rufa-interrupted.db").exists());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_private_root_rejects_extended_acl_even_when_mode_is_owner_only() {
    use std::{os::unix::fs::PermissionsExt, process::Command};
    let root = DisposableRoot::new("macos-acl");
    let directory = root.0.join("empty");
    provision_test_root(&directory).unwrap();
    crate::unix_files::directory(&directory).unwrap();
    let chmod = |args: &[&str]| {
        assert!(
            Command::new("/bin/chmod")
                .args(args)
                .arg(&directory)
                .status()
                .unwrap()
                .success()
        );
    };
    chmod(&["+a", "everyone allow readattr"]);
    let mode = fs::metadata(&directory).unwrap().permissions().mode() & 0o777;
    let result = crate::unix_files::directory(&directory);
    chmod(&["-N"]);
    assert_eq!(mode, 0o700);
    assert!(result.unwrap_err().to_string().contains("extended ACL"));
    crate::unix_files::directory(&directory).unwrap();
}

#[cfg(unix)]
#[test]
fn managed_profiles_reject_shared_roots_leases_and_database_aliases() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = DisposableRoot::new("unix-profile");
    let profile = root.0.join("p");
    let backups = root.0.join("b");
    provision_test_root(&profile).unwrap();
    provision_test_root(&backups).unwrap();
    let path = profile.join("saveddata.db");
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 51)
        .unwrap();
    let lease = profile.join("rufa-profile.lease");
    let open = || CoordinatedOfflineProfile::open(&profile, &backups);
    symlink(&path, &lease).unwrap();
    assert!(open().is_err());
    fs::remove_file(&lease).unwrap();
    provision_lease(&lease);
    open().unwrap();
    for name in [&profile, &lease, &backups] {
        let before = fs::metadata(name).unwrap().permissions();
        fs::set_permissions(name, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(open().is_err());
        fs::set_permissions(name, before).unwrap();
    }
    for name in [&lease, &path] {
        let link = root.0.join("alias");
        fs::hard_link(name, &link).unwrap();
        assert!(open().is_err());
        fs::remove_file(&link).unwrap();
        fs::rename(name, &link).unwrap();
        symlink(&link, name).unwrap();
        assert!(open().is_err());
        fs::remove_file(name).unwrap();
        fs::rename(&link, name).unwrap();
    }
    let generation = open().unwrap().generation().to_owned();
    fs::rename(&path, profile.join("old.db")).unwrap();
    fs::copy(profile.join("old.db"), &path).unwrap();
    assert_ne!(open().unwrap().generation(), generation);
}

#[test]
#[ignore = "requires a marked disposable M6 handoff profile"]
fn selective_restore_preserves_newer_fit_and_rejects_conflicts_and_replays() {
    use super::managed_save::SelectiveRestoreCommand;
    let seed = PathBuf::from(std::env::var_os("RUFA_RECOVERY_TEST_SEED").unwrap());
    assert!(seed.join("rufa-fixture-owner").is_file());
    for journal in ["delete", "wal"] {
        let root = DisposableRoot::new(journal);
        let profile = root.0.join("profile");
        let backups = root.0.join("backups");
        provision_test_root(&profile).unwrap();
        fs::create_dir(profile.join("settings")).unwrap();
        for entry in fs::read_dir(seed.join("settings")).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                fs::copy(
                    entry.path(),
                    profile.join("settings").join(entry.file_name()),
                )
                .unwrap();
            }
        }
        connect(&seed)
            .unwrap()
            .execute(
                "VACUUM INTO ?1",
                [profile.join("saveddata.db").to_str().unwrap()],
            )
            .unwrap();
        provision_lease(&profile.join("rufa-profile.lease"));
        provision_test_root(&backups).unwrap();
        let db = Connection::open(profile.join("saveddata.db")).unwrap();
        db.pragma_update(None, "journal_mode", journal).unwrap();
        let coordinator = CoordinatedOfflineProfile::open(&profile, &backups).unwrap();
        let captured = Attachment::open(&profile).unwrap().capture(1, 42).unwrap();
        let original_revision = captured.origin.provenance.saved_fit_revision.clone();
        let mut candidate = captured.fit;
        candidate
            .modules
            .iter_mut()
            .find(|m| m.type_id == 499 && m.slot_index == Some(0))
            .unwrap()
            .charge_type_id = Some(211);
        let command = OfflineSaveCommand {
            operation_id: "recovery-original".into(),
            profile_generation: coordinator.generation().into(),
            source_fit_id: 42,
            expected_source_revision: original_revision.clone(),
            expected_pilot_revision: captured.origin.provenance.pilot_revision.clone(),
            name: "Recovery original".into(),
            candidate,
            open_after_save: false,
            caracal_high_order: None,
        };
        let cancellation = CancellationToken::new();
        // Existing create supports a source projecting at another fit. Recovery must
        // refuse that preimage because it only restores the independent graph.
        db.execute(
            "INSERT INTO projectedFits(sourceID,victimID,active,amount) VALUES(42,43,1,1)",
            [],
        )
        .unwrap();
        let linked_create = OfflineSaveCommand {
            operation_id: "recovery-linked".into(),
            name: "Linked recovery preimage".into(),
            ..command.clone()
        };
        assert!(
            coordinator
                .create(&linked_create, &cancellation)
                .unwrap()
                .backup_attestation
                .is_some()
        );
        db.execute("DELETE FROM projectedFits WHERE sourceID=42", [])
            .unwrap();
        db.execute(
            "INSERT INTO users(ID,username,password,admin) VALUES(810001,'fixture owner','fixture',0)",
            [],
        )
        .unwrap();
        db.execute("UPDATE fits SET ownerID=810001 WHERE ID=42", [])
            .unwrap();
        let owned_source = Attachment::open(&profile).unwrap().capture(1, 42).unwrap();
        let owned_create = OfflineSaveCommand {
            operation_id: "recovery-owned".into(),
            name: "Account-owned recovery preimage".into(),
            expected_source_revision: owned_source.origin.provenance.saved_fit_revision.clone(),
            ..command.clone()
        };
        assert!(
            coordinator
                .create(&owned_create, &cancellation)
                .unwrap()
                .backup_attestation
                .is_some()
        );
        db.execute("UPDATE fits SET ownerID=NULL WHERE ID=42", [])
            .unwrap();
        let saved = coordinator.create(&command, &cancellation).unwrap();
        assert!(saved.backup_attestation.is_some());
        let restore = SelectiveRestoreCommand {
            operation_id: "recover-1".into(),
            profile_generation: coordinator.generation().into(),
            original_operation_id: command.operation_id.clone(),
            open_after_save: true,
        };
        assert_eq!(
            coordinator
                .selective_restore(&restore, &cancellation)
                .unwrap_err()
                .code,
            "target_exists"
        );
        let source_module_id: i64 = db
            .query_row(
                "SELECT ID FROM modules WHERE fitID=42 ORDER BY ID LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        db.execute("DELETE FROM modules WHERE fitID=42", [])
            .unwrap();
        db.execute("DELETE FROM fits WHERE ID=42", []).unwrap();
        db.execute("UPDATE fits SET notes='new human edit' WHERE ID=43", [])
            .unwrap();
        let linked_restore = SelectiveRestoreCommand {
            original_operation_id: linked_create.operation_id,
            ..restore.clone()
        };
        let checkpoint_count = fs::read_dir(&backups).unwrap().count();
        assert_eq!(
            coordinator
                .selective_restore(&linked_restore, &cancellation)
                .unwrap_err()
                .code,
            "dependency_conflict"
        );
        assert_eq!(fs::read_dir(&backups).unwrap().count(), checkpoint_count);
        db.execute(
            "UPDATE users SET username='different owner' WHERE ID=810001",
            [],
        )
        .unwrap();
        let owned_restore = SelectiveRestoreCommand {
            original_operation_id: owned_create.operation_id,
            ..restore.clone()
        };
        assert_eq!(
            coordinator
                .selective_restore(&owned_restore, &cancellation)
                .unwrap_err()
                .code,
            "dependency_conflict"
        );
        assert_eq!(fs::read_dir(&backups).unwrap().count(), checkpoint_count);
        let original_key = format!("rufa.operation.v1/{}", command.operation_id);
        let encoded: String = db
            .query_row(
                "SELECT fieldValue FROM miscdata WHERE fieldName=?1",
                [&original_key],
                |r| r.get(0),
            )
            .unwrap();
        let mut legacy: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        legacy.as_object_mut().unwrap().remove("backup_attestation");
        db.execute(
            "UPDATE miscdata SET fieldValue=?1 WHERE fieldName=?2",
            params![legacy.to_string(), original_key],
        )
        .unwrap();
        assert_eq!(
            coordinator
                .selective_restore(&restore, &cancellation)
                .unwrap_err()
                .code,
            "unsupported_recovery"
        );
        db.execute(
            "UPDATE miscdata SET fieldValue=?1 WHERE fieldName=?2",
            params![encoded, original_key],
        )
        .unwrap();
        let backup_path = backups.join(&saved.backup_id);
        let backup_bytes = fs::read(&backup_path).unwrap();
        let mut altered = backup_bytes.clone();
        let last = altered.len() - 1;
        altered[last] ^= 1;
        fs::write(&backup_path, altered).unwrap();
        assert_eq!(
            coordinator
                .selective_restore(&restore, &cancellation)
                .unwrap_err()
                .code,
            "backup_unavailable"
        );
        fs::write(&backup_path, backup_bytes).unwrap();
        let other_module_id: i64 = db
            .query_row(
                "SELECT ID FROM modules WHERE fitID=43 ORDER BY ID LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        db.execute(
            "UPDATE modules SET ID=?1 WHERE ID=?2",
            params![source_module_id, other_module_id],
        )
        .unwrap();
        assert_eq!(
            coordinator
                .selective_restore(&restore, &cancellation)
                .unwrap_err()
                .code,
            "target_exists"
        );
        db.execute(
            "UPDATE modules SET ID=?1 WHERE ID=?2",
            params![other_module_id, source_module_id],
        )
        .unwrap();
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert_eq!(
            coordinator
                .selective_restore(&restore, &cancelled)
                .unwrap_err()
                .code,
            "cancelled"
        );
        let pilot: i64 = db
            .query_row("SELECT characterID FROM fits WHERE ID=43", [], |r| r.get(0))
            .unwrap();
        db.execute("UPDATE characters SET defaultLevel=0 WHERE ID=?1", [pilot])
            .unwrap();
        assert_eq!(
            coordinator
                .selective_restore(&restore, &cancellation)
                .unwrap_err()
                .code,
            "pilot_conflict"
        );
        db.execute("UPDATE characters SET defaultLevel=3 WHERE ID=?1", [pilot])
            .unwrap();
        let settings = profile.join("settings/pyfaEOSSettings");
        let original_settings = fs::read(&settings).unwrap();
        fs::remove_file(&settings).unwrap();
        assert_eq!(
            coordinator
                .selective_restore(&restore, &cancellation)
                .unwrap_err()
                .code,
            "source_conflict"
        );
        fs::write(&settings, original_settings).unwrap();
        let receipt = coordinator
            .selective_restore(&restore, &cancellation)
            .unwrap();
        assert_eq!(receipt.saved_fit_id, 42);
        assert_eq!(receipt.saved_revision, original_revision);
        assert!(receipt.open_after_save);
        assert_eq!(
            super::managed_save::verify_offline_save(&profile, &restore.operation_id).unwrap(),
            receipt
        );
        assert_eq!(
            db.query_row("SELECT notes FROM fits WHERE ID=43", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "new human edit"
        );
        let fresh = Attachment::open(&profile).unwrap().capture(1, 42).unwrap();
        assert_eq!(
            fresh.origin.provenance.saved_fit_revision,
            original_revision
        );
        let copies = fs::read_dir(&backups).unwrap().count();
        // A retry resolves the durable receipt before checking target existence or backup availability.
        fs::remove_file(backups.join(&saved.backup_id)).unwrap();
        assert_eq!(
            coordinator
                .selective_restore(&restore, &cancellation)
                .unwrap(),
            receipt
        );
        assert_eq!(fs::read_dir(&backups).unwrap().count(), copies - 1);
        let conflict = SelectiveRestoreCommand {
            original_operation_id: "different".into(),
            ..restore
        };
        assert_eq!(
            coordinator
                .selective_restore(&conflict, &cancellation)
                .unwrap_err()
                .code,
            "operation_id_conflict"
        );
    }
}

#[test]
#[ignore = "requires a marked disposable M6 handoff profile"]
fn burst_retains_each_attested_checkpoint_and_rejects_ninth_write() {
    let seed = PathBuf::from(std::env::var_os("RUFA_RECOVERY_TEST_SEED").unwrap());
    assert!(seed.join("rufa-fixture-owner").is_file());
    for journal in ["delete", "wal"] {
        let root = DisposableRoot::new(journal);
        let profile = root.0.join("profile");
        let backups = root.0.join("backups");
        provision_test_root(&profile).unwrap();
        fs::create_dir(profile.join("settings")).unwrap();
        for entry in fs::read_dir(seed.join("settings")).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                fs::copy(
                    entry.path(),
                    profile.join("settings").join(entry.file_name()),
                )
                .unwrap();
            }
        }
        connect(&seed)
            .unwrap()
            .execute(
                "VACUUM INTO ?1",
                [profile.join("saveddata.db").to_str().unwrap()],
            )
            .unwrap();
        provision_lease(&profile.join("rufa-profile.lease"));
        provision_test_root(&backups).unwrap();
        let db = Connection::open(profile.join("saveddata.db")).unwrap();
        db.pragma_update(None, "journal_mode", journal).unwrap();
        let coordinator = CoordinatedOfflineProfile::open(&profile, &backups).unwrap();
        let capture = Attachment::open(&profile).unwrap().capture(1, 42).unwrap();
        let mut candidate = capture.fit;
        candidate
            .modules
            .iter_mut()
            .find(|m| m.type_id == 499 && m.slot_index == Some(0))
            .unwrap()
            .charge_type_id = Some(211);
        let base = OfflineSaveCommand {
            operation_id: "burst-0".into(),
            profile_generation: coordinator.generation().into(),
            source_fit_id: 42,
            expected_source_revision: capture.origin.provenance.saved_fit_revision.clone(),
            expected_pilot_revision: capture.origin.provenance.pilot_revision.clone(),
            name: "Burst".into(),
            candidate,
            open_after_save: false,
            caracal_high_order: None,
        };
        let cancellation = CancellationToken::new();
        let before = count_fits(&db);
        let mut receipts = Vec::new();
        for i in 0..8 {
            let command = OfflineSaveCommand {
                operation_id: format!("burst-{i}"),
                ..base.clone()
            };
            let receipt = coordinator.create(&command, &cancellation).unwrap();
            let mut held =
                super::managed_backup::HeldBackup::open(&backups, &receipt.backup_id).unwrap();
            assert_eq!(
                held.sha256(128 * 1024 * 1024).unwrap(),
                receipt.backup_attestation.as_ref().unwrap().sha256
            );
            let snapshot =
                Connection::open_with_flags(held.path(), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_eq!(count_fits(&snapshot), before + i);
            receipts.push(receipt);
        }
        let ninth = OfflineSaveCommand {
            operation_id: "burst-8".into(),
            ..base.clone()
        };
        assert_eq!(
            coordinator.create(&ninth, &cancellation).unwrap_err().code,
            "resource_limit"
        );
        assert_eq!(count_fits(&db), before + 8);
        for receipt in receipts {
            let mut held =
                super::managed_backup::HeldBackup::open(&backups, &receipt.backup_id).unwrap();
            assert_eq!(
                held.sha256(128 * 1024 * 1024).unwrap(),
                receipt.backup_attestation.unwrap().sha256
            );
        }
    }
}

struct DisposableRoot(PathBuf, bool);

impl DisposableRoot {
    fn new(journal: &str) -> Self {
        let export = std::env::var_os("RUFA_M6_DISPOSABLE_EXPORT");
        let path = export
            .as_ref()
            .map(|root| PathBuf::from(root).join(journal))
            .unwrap_or_else(|| {
                std::env::temp_dir().join(format!(
                    "rufa-managed-save-{}-{}",
                    std::process::id(),
                    NEXT_TEST.fetch_add(1, Ordering::Relaxed),
                ))
            });
        fs::create_dir(&path).unwrap();
        // macOS TMPDIR often starts at /var, an alias of /private/var.
        // Use the physical fixture path for SQLite's NOFOLLOW assertions.
        #[cfg(unix)]
        let path = path.canonicalize().unwrap();
        Self(path, export.is_some())
    }
}

impl Drop for DisposableRoot {
    fn drop(&mut self) {
        if !self.1 {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

#[test]
#[ignore = "requires the generated disposable Pyfa profile"]
fn managed_save_rejects_conflicts_and_retries_the_same_receipt() {
    for journal in ["delete", "wal"] {
        verify_managed_save(journal);
    }
}

#[test]
#[ignore = "requires a marked disposable Pyfa profile"]
fn live_replace_preserves_row_identity_and_undo_survives_a_retried_operation() {
    for journal in ["delete", "wal"] {
        verify_live_replacement(journal);
    }
}

fn replacement_from(
    attachment: &Attachment,
    generation: &str,
    id: &str,
    after: u32,
    effective: &str,
) -> (LiveReplacement, ReplacementBase) {
    let snapshot = attachment.capture(1, 1).unwrap();
    let base = ReplacementBase {
        source_revision: snapshot.origin.provenance.saved_fit_revision.clone(),
        pilot_revision: snapshot.origin.provenance.pilot_revision.clone(),
        effective_revision: effective.to_owned(),
    };
    let mut candidate = snapshot.fit;
    candidate
        .modules
        .iter_mut()
        .find(|module| module.type_id == 499 && module.slot_index == Some(0))
        .unwrap()
        .charge_type_id = Some(after);
    let command = OfflineSaveCommand {
        operation_id: id.to_owned(),
        profile_generation: generation.to_owned(),
        source_fit_id: 1,
        expected_source_revision: base.source_revision.clone(),
        expected_pilot_revision: base.pilot_revision.clone(),
        candidate,
        name: snapshot.title,
        open_after_save: true,
        caracal_high_order: None,
    };
    (
        LiveReplacement {
            command,
            expected_effective_revision: effective.to_owned(),
        },
        base,
    )
}

fn ordered_rows(db: &Connection, sql: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let mut query = db.prepare(sql).unwrap();
    let columns = query.column_count();
    query
        .query_map([], |row| (0..columns).map(|index| row.get(index)).collect())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
#[ignore = "requires a marked disposable Pyfa profile, pinned eve.db"]
fn combat_profile_import_preserves_preimages_rolls_back_and_resolves_receipts() {
    use crate::preview::{
        CombatProfileKind, Preview,
        combat_profile_import::{CombatImportCommit, plan_import},
        implant_set_import::{LibraryCommit, read_library},
    };
    let seed = PathBuf::from(std::env::var_os("RUFA_PYFA_DISPOSABLE_PROFILE").unwrap());
    let eve_db = PathBuf::from(std::env::var_os("RUFA_EVE_DB").unwrap());
    assert!(seed.join("rufa-fixture-owner").is_file());
    let preview = Preview::open(&eve_db).unwrap();
    let token = CancellationToken::new();
    for journal in ["delete", "wal"] {
        let root = DisposableRoot::new(&format!("combat-import-{journal}"));
        let profile = root.0.join("profile");
        let backups = root.0.join("backups");
        provision_test_root(&profile).unwrap();
        let settings = profile.join("settings");
        fs::create_dir(&settings).unwrap();
        for entry in fs::read_dir(seed.join("settings")).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                fs::copy(entry.path(), settings.join(entry.file_name())).unwrap();
            }
        }
        let lease_path = profile.join("rufa-profile.lease");
        provision_lease(&lease_path);
        let database = profile.join("saveddata.db");
        connect(&seed)
            .unwrap()
            .execute("VACUUM INTO ?1", [database.to_str().unwrap()])
            .unwrap();
        provision_test_root(&backups).unwrap();
        let db = Connection::open(&database).unwrap();
        db.pragma_update(None, "journal_mode", journal).unwrap();
        db.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        db.execute_batch(
            "INSERT INTO users (ID, username, password, admin) VALUES (820001, 'import control', 'fixture', 0);
             INSERT INTO damagePatterns (ID, name, emAmount, thermalAmount, kineticAmount, explosiveAmount)
                VALUES (820001, '[Control] Other library', 1, 2, 3, 4);
             INSERT INTO targetResists
                (ID, name, emAmount, thermalAmount, kineticAmount, explosiveAmount,
                 maxVelocity, signatureRadius, radius, hp, ownerID, created)
                VALUES (820001, '[Control] Seed target', 0, 0, 0, 0, 1, 1, 1, 99, 820001, '2000-01-01');
             INSERT INTO miscdata VALUES ('rufa.combat.test', 'committed preimage marker');",
        ).unwrap();
        if journal == "wal" {
            assert!(
                fs::metadata(profile.join("saveddata.db-wal"))
                    .unwrap()
                    .len()
                    > 32
            );
        }

        let coordinator = CoordinatedOfflineProfile::open(&profile, &backups).unwrap();
        let generation = coordinator.generation();
        let kind = CombatProfileKind::Targets;
        let text = "TargetProfile = [Control] New target,10,20,30,40\n\
                    TargetProfile = [Control] Seed target,10,20,30,40,300,inf,45";
        let revision = |kind, text| {
            plan_import(&db, kind, text, &token)
                .unwrap()
                .result
                .library_revision
        };
        let expected_revision = revision(kind, text);
        let commit = |operation_id: &str,
                      expected_revision: &str,
                      text: &str,
                      cancellation: &CancellationToken| {
            coordinator.import_combat_profiles(
                CombatImportCommit {
                    kind,
                    profile_generation: generation,
                    operation_id,
                    expected_revision,
                    text,
                },
                cancellation,
            )
        };
        let backup_count = || {
            fs::read_dir(&backups)
                .unwrap()
                .map(|entry| entry.unwrap())
                .filter(|entry| {
                    entry
                        .path()
                        .extension()
                        .is_some_and(|extension| extension == "db")
                })
                .count()
        };
        let before = ordered_rows(&db, "SELECT * FROM targetResists ORDER BY ID");
        let fits = ordered_rows(&db, "SELECT * FROM fits ORDER BY ID");
        let modules = ordered_rows(&db, "SELECT * FROM modules ORDER BY ID");
        let miscdata = ordered_rows(&db, "SELECT * FROM miscdata ORDER BY fieldName");
        let damage = ordered_rows(&db, "SELECT * FROM damagePatterns ORDER BY ID");

        let empty = "# no importable lines";
        assert!(
            commit("combat-noop", &revision(kind, empty), empty, &token)
                .unwrap()
                .receipt
                .is_none()
        );
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert_eq!(
            commit("combat-commit", &expected_revision, text, &cancelled)
                .unwrap_err()
                .code,
            "cancelled"
        );
        assert_eq!(
            commit("combat-commit", &"0".repeat(64), text, &token)
                .unwrap_err()
                .code,
            "library_conflict"
        );
        assert_eq!(
            coordinator
                .import_combat_profiles(
                    CombatImportCommit {
                        kind,
                        profile_generation: &"0".repeat(64),
                        operation_id: "combat-commit",
                        expected_revision: &expected_revision,
                        text,
                    },
                    &token,
                )
                .unwrap_err()
                .code,
            "profile_changed"
        );
        let lease = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(lease_path)
            .unwrap();
        lease.try_lock().unwrap();
        assert_eq!(
            commit("combat-commit", &expected_revision, text, &token)
                .unwrap_err()
                .code,
            "profile_busy"
        );
        drop(lease);

        db.execute_batch(
            "CREATE TRIGGER combat_wrong_fit AFTER INSERT ON miscdata BEGIN
               UPDATE fits SET notes='would clobber a fit';
             END;",
        )
        .unwrap();
        assert_eq!(
            commit("combat-commit", &expected_revision, text, &token)
                .unwrap_err()
                .code,
            "unsupported_combat_profile_import"
        );
        db.execute_batch(
            "DROP TRIGGER combat_wrong_fit;
             ALTER TABLE targetResists ADD COLUMN unexpected REAL;",
        )
        .unwrap();
        assert_eq!(
            commit("combat-commit", &expected_revision, text, &token)
                .unwrap_err()
                .code,
            "unsupported_combat_profile_import"
        );
        db.execute("ALTER TABLE targetResists DROP COLUMN unexpected", [])
            .unwrap();

        if journal == "delete" {
            // The reader admits BEGIN IMMEDIATE and the backup but blocks COMMIT.
            let mut blocker = connect(&profile).unwrap();
            let snapshot = blocker.transaction().unwrap();
            assert_eq!(
                before,
                ordered_rows(&snapshot, "SELECT * FROM targetResists ORDER BY ID")
            );
            assert_eq!(
                commit("combat-commit", &expected_revision, text, &token)
                    .unwrap_err()
                    .code,
                "profile_busy"
            );
            snapshot.rollback().unwrap();
        }
        assert_eq!(backup_count(), 0);
        assert_eq!(
            before,
            ordered_rows(&db, "SELECT * FROM targetResists ORDER BY ID")
        );
        assert_eq!(
            miscdata,
            ordered_rows(&db, "SELECT * FROM miscdata ORDER BY fieldName")
        );

        let first = commit("combat-commit", &expected_revision, text, &token).unwrap();
        let receipt = first.receipt.as_ref().unwrap();
        let mut held =
            super::managed_backup::HeldBackup::open(&backups, &receipt.backup_id).unwrap();
        assert_eq!(
            held.sha256(128 * 1024 * 1024).unwrap(),
            receipt.backup_sha256
        );
        let copied =
            Connection::open_with_flags(held.path(), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(
            before,
            ordered_rows(&copied, "SELECT * FROM targetResists ORDER BY ID")
        );
        assert_eq!(
            miscdata,
            ordered_rows(&copied, "SELECT * FROM miscdata ORDER BY fieldName")
        );
        assert_eq!(fits, ordered_rows(&db, "SELECT * FROM fits ORDER BY ID"));
        assert_eq!(
            modules,
            ordered_rows(&db, "SELECT * FROM modules ORDER BY ID")
        );
        assert_eq!(
            damage,
            ordered_rows(&db, "SELECT * FROM damagePatterns ORDER BY ID")
        );
        drop(copied);
        drop(held);
        assert!(
            db.query_row(
                "SELECT hp IS NULL AND ownerID=820001 AND created='2000-01-01' AND modified IS NOT NULL
                     AND maxVelocity=300 AND signatureRadius=?1 AND radius=45 AND emAmount=0.1
                 FROM targetResists WHERE ID=820001",
                [f64::INFINITY],
                |row| row.get::<_, bool>(0),
            ).unwrap()
        );
        let unchanged = "# reduce to the existing row\nTargetProfile = [Control] Seed target,10,20,30,40,300,inf,45";
        assert!(
            commit(
                "combat-unchanged",
                &revision(kind, unchanged),
                unchanged,
                &token
            )
            .unwrap()
            .receipt
            .is_none()
        );
        db.execute("UPDATE targetResists SET radius=71 WHERE ID=820001", [])
            .unwrap();
        assert_eq!(
            serde_json::to_value(
                commit("combat-commit", &expected_revision, text, &token).unwrap()
            )
            .unwrap(),
            serde_json::to_value(first).unwrap()
        );
        assert_eq!(
            commit("combat-commit", &revision(kind, text), text, &token)
                .unwrap_err()
                .code,
            "operation_id_conflict"
        );
        assert_eq!(
            commit("combat-stale", &expected_revision, text, &token)
                .unwrap_err()
                .code,
            "library_conflict"
        );
        assert_eq!(
            coordinator
                .import_combat_profiles(
                    CombatImportCommit {
                        kind: CombatProfileKind::DamagePatterns,
                        profile_generation: generation,
                        operation_id: "combat-commit",
                        expected_revision: &expected_revision,
                        text,
                    },
                    &token,
                )
                .unwrap_err()
                .code,
            "operation_id_conflict"
        );
        assert_eq!(backup_count(), 1);
        assert_eq!(
            db.query_row(
                "SELECT radius FROM targetResists WHERE ID=820001",
                [],
                |row| row.get::<_, f64>(0)
            )
            .unwrap(),
            71.0
        );

        let implant_text = "[Combat profile collision control]";
        let clipboard = preview.parse_implant_sets(implant_text).unwrap();
        let library = read_library(&db, &clipboard.names, &token).unwrap();
        let implant_revision = preview
            .plan_implant_sets(clipboard, &library)
            .unwrap()
            .result
            .library_revision;
        let implant_commit = |operation_id| {
            coordinator.import_implant_sets(
                &preview,
                LibraryCommit {
                    profile_generation: generation,
                    operation_id,
                    expected_revision: &implant_revision,
                    text: implant_text,
                },
                &token,
            )
        };
        assert_eq!(
            implant_commit("combat-commit").unwrap_err().code,
            "operation_id_conflict"
        );
        let implant_result = implant_commit("implant-commit").unwrap();
        assert!(implant_result.receipt.is_some());
        assert_eq!(implant_commit("implant-commit").unwrap(), implant_result);
        assert_eq!(
            commit("implant-commit", &expected_revision, text, &token)
                .unwrap_err()
                .code,
            "operation_id_conflict"
        );

        let captured = Attachment::open(&profile).unwrap().capture(1, 1).unwrap();
        let mut candidate = captured.fit;
        candidate
            .modules
            .iter_mut()
            .find(|module| module.type_id == 499 && module.slot_index == Some(0))
            .unwrap()
            .charge_type_id = Some(211);
        let mut fit_command = OfflineSaveCommand {
            operation_id: "combat-commit".into(),
            profile_generation: generation.into(),
            source_fit_id: 1,
            expected_source_revision: captured.origin.provenance.saved_fit_revision.clone(),
            expected_pilot_revision: captured.origin.provenance.pilot_revision.clone(),
            name: "Combat profile collision control".into(),
            candidate,
            open_after_save: false,
            caracal_high_order: None,
        };
        assert_eq!(
            coordinator.create(&fit_command, &token).unwrap_err().code,
            "operation_id_conflict"
        );
        fit_command.operation_id = "fit-commit".into();
        assert_eq!(
            coordinator
                .create(&fit_command, &token)
                .unwrap()
                .operation_id,
            "fit-commit"
        );
        assert_eq!(
            commit("fit-commit", &expected_revision, text, &token)
                .unwrap_err()
                .code,
            "operation_id_conflict"
        );
        assert_eq!(backup_count(), 3);
    }
}

fn verify_live_replacement(journal: &str) {
    let seed = PathBuf::from(std::env::var_os("RUFA_PYFA_DISPOSABLE_PROFILE").unwrap());
    assert!(seed.join("rufa-fixture-owner").is_file());
    let root = DisposableRoot::new(&format!("replace-{journal}"));
    let profile = root.0.join("profile");
    let backup = root.0.join("backup");
    provision_test_root(&profile).unwrap();
    fs::write(profile.join("rufa-fixture-owner"), "rufa-replacement-test").unwrap();
    provision_lease(&profile.join("rufa-profile.lease"));
    fs::create_dir(profile.join("settings")).unwrap();
    for entry in fs::read_dir(seed.join("settings")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            fs::copy(
                entry.path(),
                profile.join("settings").join(entry.file_name()),
            )
            .unwrap();
        }
    }
    provision_test_root(&backup).unwrap();
    let database = profile.join("saveddata.db");
    connect(&seed)
        .unwrap()
        .execute("VACUUM INTO ?1", [database.to_str().unwrap()])
        .unwrap();
    let db = Connection::open(database).unwrap();
    db.pragma_update(None, "journal_mode", journal).unwrap();
    db.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    db.execute(
        "INSERT INTO fits(ID,shipID,name,timestamp,booster,implantLocation,notes)
                VALUES(810001,602,'Other fit',0,0,1,'newer human edit')",
        [],
    )
    .unwrap();
    let attachment = Attachment::open(&profile).unwrap();
    let generation = super::managed_save::inspect_profile_generation(&profile).unwrap();
    let live = ManagedLiveProfile::acquire(&profile, &backup, &generation).unwrap();
    let cancellation = CancellationToken::new();
    let effective = "a".repeat(64);
    let (request, base) = replacement_from(&attachment, &generation, "replace-a", 211, &effective);
    let apply = |request: &LiveReplacement| {
        live.replace_captured(request, &base, &effective, &cancellation)
    };
    let charge = || -> u32 {
        db.query_row(
            "SELECT chargeID FROM modules WHERE fitID=1 AND position=6",
            [],
            |row| row.get(0),
        )
        .unwrap()
    };
    let backups = || {
        fs::read_dir(&backup)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|f| f.path().extension().is_some_and(|e| e == "db"))
            .count()
    };
    let original_receipts = receipt_count(&db);
    let original_modules = ordered_rows(&db, "SELECT * FROM modules WHERE fitID=1 ORDER BY ID");
    let original_other = ordered_rows(&db, "SELECT * FROM fits WHERE ID=810001");
    let module_ids = ordered_rows(
        &db,
        "SELECT ID FROM modules WHERE fitID=1 ORDER BY position",
    );
    assert_eq!(live.resolve_replacement(&request).unwrap(), None);
    assert_eq!(charge(), 210);
    assert_eq!(
        live.replace_captured(&request, &base, &"b".repeat(64), &cancellation)
            .unwrap_err()
            .code,
        "effective_conflict"
    );
    let false_base = ReplacementBase {
        effective_revision: "b".repeat(64),
        ..base.clone()
    };
    assert_eq!(
        live.replace_captured(&request, &false_base, &effective, &cancellation)
            .unwrap_err()
            .code,
        "effective_conflict"
    );
    let mut renamed = request.clone();
    renamed.command.name = "Rename is outside replacement".into();
    assert_eq!(apply(&renamed).unwrap_err().code, "unsupported_replace");
    let mut unchanged = request.clone();
    unchanged
        .command
        .candidate
        .modules
        .iter_mut()
        .find(|module| module.type_id == 499)
        .unwrap()
        .charge_type_id = Some(210);
    assert_eq!(apply(&unchanged).unwrap_err().code, "unsupported_save");
    let mut changed_settings = request.clone();
    changed_settings
        .command
        .candidate
        .cargo
        .push(crate::CargoStack {
            type_id: 210,
            quantity: 1,
        });
    assert_eq!(
        apply(&changed_settings).unwrap_err().code,
        "unsupported_save"
    );
    // A live coordinator cannot dispatch or resolve an offline-only cargo copy.
    let cargo = &changed_settings.command;
    assert_eq!(live.resolve(cargo).unwrap_err().code, "unsupported_save");
    assert_eq!(
        live.create_captured(
            cargo,
            &base.source_revision,
            &base.pilot_revision,
            &cancellation
        )
        .unwrap_err()
        .code,
        "unsupported_save"
    );
    assert_eq!(backups(), 0);
    assert_eq!(receipt_count(&db), original_receipts);
    let notes: Option<String> = db
        .query_row("SELECT notes FROM fits WHERE ID=1", [], |r| r.get(0))
        .unwrap();
    db.execute("UPDATE fits SET notes='intervening edit' WHERE ID=1", [])
        .unwrap();
    assert_eq!(apply(&request).unwrap_err().code, "source_conflict");
    db.execute("UPDATE fits SET notes=?1 WHERE ID=1", [notes])
        .unwrap();
    let pilot_name: String = db
        .query_row(
            "SELECT name FROM characters WHERE ID=(SELECT characterID FROM fits WHERE ID=1)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    db.execute("UPDATE characters SET name='intervening pilot' WHERE ID=(SELECT characterID FROM fits WHERE ID=1)", []).unwrap();
    assert_eq!(apply(&request).unwrap_err().code, "pilot_conflict");
    db.execute(
        "UPDATE characters SET name=?1 WHERE ID=(SELECT characterID FROM fits WHERE ID=1)",
        [pilot_name],
    )
    .unwrap();
    for (table, first, second, extra) in [
        ("projectedFits", "sourceID", "victimID", ",amount"),
        ("commandFits", "boosterID", "boostedID", ""),
    ] {
        for (source, victim) in [(1, 810001), (810001, 1)] {
            let value = if extra.is_empty() { "" } else { ",1" };
            db.execute(
                &format!(
                    "INSERT INTO {table}({first},{second},active{extra}) VALUES(?1,?2,1{value})"
                ),
                [source, victim],
            )
            .unwrap();
            assert_eq!(apply(&request).unwrap_err().code, "dependency_conflict");
            db.execute(
                &format!("DELETE FROM {table} WHERE {first}=?1 AND {second}=?2"),
                [source, victim],
            )
            .unwrap();
        }
    }
    // A change between two supported persisted settings representations still
    // invalidates the original source and dependency fingerprint.
    let settings_file = profile.join("settings/pyfaServiceFittingOptions");
    let settings_bytes = fs::read(&settings_file).ok();
    let empty_defaults = b"\x80\x05\x95\x03\0\0\0\0\0\0\0}\x94.";
    assert_ne!(settings_bytes.as_deref(), Some(empty_defaults.as_slice()));
    fs::write(&settings_file, empty_defaults).unwrap();
    assert_eq!(apply(&request).unwrap_err().code, "source_conflict");
    match settings_bytes {
        Some(bytes) => fs::write(settings_file, bytes).unwrap(),
        None => fs::remove_file(settings_file).unwrap(),
    }
    let already_cancelled = CancellationToken::new();
    already_cancelled.cancel();
    assert_eq!(
        live.replace_captured(&request, &base, &effective, &already_cancelled)
            .unwrap_err()
            .code,
        "cancelled"
    );
    assert_eq!(backups(), 0);
    assert_eq!(receipt_count(&db), original_receipts);

    // Failing receipt insertion rolls back both row updates. The verified
    // checkpoint published before the failed transaction remains available.
    db.execute_batch(
        "CREATE TRIGGER reject_replacement_receipt BEFORE INSERT ON miscdata
                      WHEN NEW.fieldName GLOB 'rufa.operation.v1/*'
                      BEGIN SELECT RAISE(ABORT,'injected receipt failure'); END",
    )
    .unwrap();
    assert_eq!(apply(&request).unwrap_err().code, "save_failed");
    assert_eq!(
        original_modules,
        ordered_rows(&db, "SELECT * FROM modules WHERE fitID=1 ORDER BY ID")
    );
    assert_eq!((backups(), receipt_count(&db)), (1, original_receipts));
    db.execute_batch("DROP TRIGGER reject_replacement_receipt")
        .unwrap();

    // Independent agents start from the same captured base. SQLite's writer
    // reservation must let at most one of them replace the original graph.
    let mut competing = request.clone();
    competing.command.operation_id = "replace-b".into();
    let barrier = std::sync::Barrier::new(2);
    let (one, two) = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            apply(&request)
        });
        let b = scope.spawn(|| {
            barrier.wait();
            apply(&competing)
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    let (winner, loser, write, lost) = match (one, two) {
        (Ok(write), Err(issue)) => (&request, &competing, write, issue),
        (Err(issue), Ok(write)) => (&competing, &request, write, issue),
        others => panic!("Expected just one replacement: {others:?}"),
    };
    assert!(matches!(lost.code, "source_conflict" | "profile_busy"));
    assert_eq!(apply(loser).unwrap_err().code, "source_conflict");
    assert!(write.newly_committed);
    let receipt = write.receipt;
    assert_eq!(receipt.saved_fit_id, 1);
    let delta = receipt.replacement.as_ref().unwrap();
    assert_eq!(
        (delta.position, delta.before_type_id, delta.after_type_id),
        (6, 210, 211)
    );
    assert_eq!(charge(), 211);
    assert_eq!(
        module_ids,
        ordered_rows(
            &db,
            "SELECT ID FROM modules WHERE fitID=1 ORDER BY position"
        )
    );
    let preimage = Connection::open_with_flags(
        backup.join(&receipt.backup_id),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(
        original_modules,
        ordered_rows(&preimage, "SELECT * FROM modules WHERE fitID=1 ORDER BY ID")
    );
    assert_eq!(
        original_other,
        ordered_rows(&db, "SELECT * FROM fits WHERE ID=810001")
    );
    assert_eq!(
        ordered_rows(
            &preimage,
            "SELECT * FROM modules WHERE fitID=1 AND position!=6 ORDER BY ID"
        ),
        ordered_rows(
            &db,
            "SELECT * FROM modules WHERE fitID=1 AND position!=6 ORDER BY ID"
        )
    );
    assert_eq!(
        verify_offline_save(&profile, &winner.command.operation_id).unwrap(),
        receipt
    );
    assert!(!apply(winner).unwrap().newly_committed);
    assert_eq!(
        live.resolve(&winner.command).unwrap_err().code,
        "operation_id_conflict"
    );
    let changed_identity = LiveReplacement {
        expected_effective_revision: "c".repeat(64),
        ..winner.clone()
    };
    assert_eq!(
        live.resolve_replacement(&changed_identity)
            .unwrap_err()
            .code,
        "operation_id_conflict"
    );
    assert_eq!((backups(), receipt_count(&db)), (2, original_receipts + 1));

    // Undo/redo in wx changes the active graph. A later retry of the original
    // operation must leave that work alone and cannot enroll a second command.
    let new_effective = "d".repeat(64);
    let (inverse, inverse_base) = replacement_from(
        &attachment,
        &generation,
        "new-explicit-reverse",
        210,
        &new_effective,
    );
    let reversed = live
        .replace_captured(&inverse, &inverse_base, &new_effective, &cancellation)
        .unwrap();
    assert!(reversed.newly_committed);
    let reverse_delta = reversed.receipt.replacement.as_ref().unwrap();
    assert_eq!(
        (reverse_delta.before_type_id, reverse_delta.after_type_id),
        (211, 210)
    );
    assert_eq!(charge(), 210);
    let retry = live
        .replace_captured(winner, &false_base, "state after undo", &cancellation)
        .unwrap();
    assert_eq!(retry.receipt, receipt);
    assert!(!retry.newly_committed);
    assert_eq!(charge(), 210);
    assert_eq!((backups(), receipt_count(&db)), (3, original_receipts + 2));
    assert_eq!(
        verify_offline_save(&profile, &winner.command.operation_id)
            .unwrap_err()
            .code,
        "saved_revision_changed"
    );
    assert_eq!(
        read_offline_receipt(&profile, &winner.command.operation_id).unwrap(),
        receipt
    );
    drop(live);
    let restarted = ManagedLiveProfile::acquire(&profile, &backup, &generation).unwrap();
    assert_eq!(
        restarted.resolve_replacement(winner).unwrap(),
        Some(receipt.clone())
    );
    assert_eq!(charge(), 210);
    // Losing the native result after COMMIT still resolves the original
    // receipt. Any pending UI enrollment belongs to the original attempt.
    let after_undo = "e".repeat(64);
    let (uncertain, uncertain_base) = replacement_from(
        &attachment,
        &generation,
        "test-injected-postcommit-unknown",
        211,
        &after_undo,
    );
    assert_eq!(
        restarted
            .replace_captured(&uncertain, &uncertain_base, &after_undo, &cancellation)
            .unwrap_err()
            .code,
        "outcome_unknown"
    );
    let durable = restarted.resolve_replacement(&uncertain).unwrap().unwrap();
    assert_eq!(charge(), 211);
    let recovered = restarted
        .replace_captured(&uncertain, &uncertain_base, &after_undo, &cancellation)
        .unwrap();
    assert_eq!(recovered.receipt, durable);
    assert!(!recovered.newly_committed);
    assert_eq!((backups(), receipt_count(&db)), (4, original_receipts + 3));

    // Every prior operation can be retried at every history depth, including
    // after filling the backup directory. A retry must never enroll a command.
    let mut history = vec![
        (winner.clone(), receipt),
        (inverse, reversed.receipt),
        (uncertain, durable),
    ];
    for depth in 0..=4 {
        let current = if depth % 2 == 0 { 211 } else { 210 };
        let target = if current == 211 { 210 } else { 211 };
        let effective = format!("{depth:064x}");
        let (change, observed) = replacement_from(
            &attachment,
            &generation,
            &format!("history-step-{depth}"),
            target,
            &effective,
        );
        for (prior, saved) in history.iter().rev() {
            let replay = restarted
                .replace_captured(prior, &observed, &effective, &cancellation)
                .unwrap();
            assert!(!replay.newly_committed);
            assert_eq!(&replay.receipt, saved);
            assert_eq!(charge(), current);
        }
        assert_eq!(receipt_count(&db), original_receipts + history.len() as i64);
        assert_eq!(backups(), history.len() + 1);
        assert_eq!(
            module_ids,
            ordered_rows(
                &db,
                "SELECT ID FROM modules WHERE fitID=1 ORDER BY position"
            )
        );
        assert_eq!(
            original_other,
            ordered_rows(&db, "SELECT * FROM fits WHERE ID=810001")
        );
        let write = restarted.replace_captured(&change, &observed, &effective, &cancellation);
        if depth == 4 {
            assert_eq!(write.unwrap_err().code, "resource_limit");
            assert_eq!(charge(), current);
            assert!(restarted.resolve_replacement(&change).unwrap().is_none());
        } else {
            let write = write.unwrap();
            assert!(write.newly_committed);
            assert_eq!(charge(), target);
            history.push((change, write.receipt));
        }
    }
}

fn kestrel_copy(
    attachment: &Attachment,
    coordinated: &CoordinatedOfflineProfile,
    source: u64,
) -> OfflineSaveCommand {
    let snapshot = attachment.capture(1, source).unwrap();
    let mut candidate = snapshot.fit;
    candidate
        .modules
        .iter_mut()
        .find(|module| module.type_id == 499 && module.slot_index == Some(0))
        .unwrap()
        .charge_type_id = Some(211);
    OfflineSaveCommand {
        operation_id: "save-1".to_owned(),
        profile_generation: coordinated.generation().to_owned(),
        source_fit_id: source,
        expected_source_revision: snapshot.origin.provenance.saved_fit_revision.clone(),
        expected_pilot_revision: snapshot.origin.provenance.pilot_revision.clone(),
        name: "M6 managed copy".to_owned(),
        candidate,
        open_after_save: false,
        caracal_high_order: None,
    }
}

// PRAGMA max_page_count belongs to one SQLite connection. Arm it on the
// writer only after it has staged the fit and immediately before its receipt.
thread_local! {
    static LIMIT_NEXT_RECEIPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn limit_next_receipt(db: &Connection, bytes: usize) {
    if !LIMIT_NEXT_RECEIPT.take() {
        return;
    }
    let value = |sql| db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
    assert!(!db.is_autocommit());
    assert_eq!((count_fits(db), receipt_count(db)), (2, 0));
    assert_eq!(value("PRAGMA main.page_size"), 512);
    assert!(bytes > 512);
    assert_eq!(value("PRAGMA main.freelist_count"), 0);
    let pages = value("PRAGMA main.page_count");
    assert_eq!(value(&format!("PRAGMA main.max_page_count={pages}")), pages);
}

#[test]
fn receipt_page_exhaustion_rolls_back_before_same_id_retry() {
    for journal in ["delete", "wal"] {
        for length in [1, 32, 96] {
            let root = DisposableRoot::new(&format!("full-{journal}-{length}"));
            let profile = root.0.join("profile");
            let backups = root.0.join("backups");
            provision_test_root(&profile).unwrap();
            provision_test_root(&backups).unwrap();
            provision_lease(&profile.join("rufa-profile.lease"));
            let db = Connection::open(profile.join("saveddata.db")).unwrap();
            db.pragma_update(None, "page_size", 512).unwrap();
            db.pragma_update(None, "journal_mode", journal).unwrap();
            db.execute_batch(concat!(
                include_str!("../../../tests/fixtures/pyfa-schema-51.sql"),
                include_str!("../../../tests/fixtures/kestrel-save.sql"),
            ))
            .unwrap();
            let graph = |db: &Connection| {
                [
                    "SELECT * FROM fits ORDER BY ID",
                    "SELECT * FROM modules ORDER BY ID",
                    "SELECT * FROM miscdata ORDER BY fieldName",
                ]
                .map(|sql| ordered_rows(db, sql))
            };
            let before = graph(&db);
            drop(db);
            let open = || CoordinatedOfflineProfile::open(&profile, &backups).unwrap();
            let writer = open();
            let mut command = kestrel_copy(&Attachment::open(&profile).unwrap(), &writer, 1);
            command.operation_id = "k".repeat(length);
            let token = CancellationToken::new();
            LIMIT_NEXT_RECEIPT.set(true);
            let issue = writer.create(&command, &token).unwrap_err();
            assert!(!LIMIT_NEXT_RECEIPT.take());
            assert_eq!(issue.code, "save_failed");
            assert!(
                issue.detail.contains("database or disk is full"),
                "{issue:?}"
            );
            let fresh = connect(&profile).unwrap();
            let pragma = |sql| fresh.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap();
            assert_eq!(pragma("PRAGMA journal_mode"), journal);
            assert_eq!(pragma("PRAGMA integrity_check"), "ok");
            assert_eq!(graph(&fresh), before);
            assert_eq!(
                read_offline_receipt(&profile, &command.operation_id)
                    .unwrap_err()
                    .code,
                "unknown_operation"
            );
            let mut published = fs::read_dir(&backups)
                .unwrap()
                .map(|entry| entry.unwrap())
                .filter(|entry| entry.file_name() != "rufa-backup.lock");
            let backup = published.next().unwrap().path();
            assert!(published.next().is_none());
            let preimage = managed_save::open_immutable_backup(&backup).unwrap();
            assert_eq!(graph(&preimage), before);
            drop(preimage);

            let saved = open().create(&command, &token).unwrap();
            let replay = open().create(&command, &token).unwrap();
            assert_eq!(saved, replay);
            assert_eq!((count_fits(&fresh), receipt_count(&fresh)), (2, 1));
        }
    }
}

fn verify_managed_save(journal: &str) {
    let seed = PathBuf::from(std::env::var_os("RUFA_PYFA_DISPOSABLE_PROFILE").unwrap());
    assert!(seed.join("rufa-fixture-owner").is_file());
    let root = DisposableRoot::new(journal);
    let profile_dir = root.0.join("profile");
    let backup_dir = root.0.join("backup");
    provision_test_root(&profile_dir).unwrap();
    fs::write(
        profile_dir.join("rufa-fixture-owner"),
        "rufa-managed-save-pilot\n",
    )
    .unwrap();
    let settings = profile_dir.join("settings");
    fs::create_dir(&settings).unwrap();
    for entry in fs::read_dir(seed.join("settings")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            fs::copy(entry.path(), settings.join(entry.file_name())).unwrap();
        }
    }
    provision_test_root(&backup_dir).unwrap();
    let database = profile_dir.join("saveddata.db");
    connect(&seed)
        .unwrap()
        .execute("VACUUM INTO ?1", [database.to_str().unwrap()])
        .unwrap();
    let lease_path = profile_dir.join("rufa-profile.lease");
    provision_lease(&lease_path);
    let initial = Connection::open(&database).unwrap();
    initial
        .pragma_update(None, "journal_mode", journal)
        .unwrap();
    initial
        .pragma_update(None, "wal_autocheckpoint", 0)
        .unwrap();
    initial
        .execute(
            "INSERT INTO miscdata (fieldName, fieldValue) VALUES ('rufa.test.before', 'committed')",
            [],
        )
        .unwrap();
    if journal == "wal" {
        assert!(
            fs::metadata(profile_dir.join("saveddata.db-wal"))
                .unwrap()
                .len()
                > 32
        );
    }
    // Use a different fit ID to catch an accidental fixture-only source lookup.
    initial.execute("PRAGMA foreign_keys=OFF", []).unwrap();
    initial
        .execute("UPDATE fits SET ID=42 WHERE ID=1", [])
        .unwrap();
    initial
        .execute("UPDATE modules SET fitID=42 WHERE fitID=1", [])
        .unwrap();

    let attachment = Attachment::open(&profile_dir).unwrap();
    let coordinated = CoordinatedOfflineProfile::open(&profile_dir, &backup_dir).unwrap();
    let command = kestrel_copy(&attachment, &coordinated, 42);
    let serialized = serde_json::to_value(&command).unwrap();
    assert!(
        serialized.get("open_after_save").is_none(),
        "false must preserve the old durable request hash"
    );
    let decoded: OfflineSaveCommand = serde_json::from_value(serialized).unwrap();
    assert!(!decoded.open_after_save);
    let cancellation = CancellationToken::new();
    let holder = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lease_path)
        .unwrap();
    holder.try_lock().unwrap();
    assert_eq!(
        coordinated
            .create(&command, &cancellation)
            .unwrap_err()
            .code,
        "profile_busy"
    );
    drop(holder);
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert_eq!(
        coordinated.create(&command, &cancelled).unwrap_err().code,
        "cancelled"
    );
    initial
        .execute("UPDATE fits SET notes='external edit' WHERE ID=42", [])
        .unwrap();
    assert_eq!(
        coordinated
            .create(&command, &cancellation)
            .unwrap_err()
            .code,
        "source_conflict"
    );
    let original_notes: Option<String> = connect(&seed)
        .unwrap()
        .query_row("SELECT notes FROM fits WHERE ID=1", [], |row| row.get(0))
        .unwrap();
    initial
        .execute("UPDATE fits SET notes=?1 WHERE ID=42", [original_notes])
        .unwrap();
    initial.execute("UPDATE characters SET defaultLevel=0 WHERE ID=(SELECT characterID FROM fits WHERE ID=42)", []).unwrap();
    assert_eq!(
        coordinated
            .create(&command, &cancellation)
            .unwrap_err()
            .code,
        "pilot_conflict"
    );
    let changed_pilot = attachment.capture(1, 42).unwrap();
    let fresh_outside_scope = OfflineSaveCommand {
        expected_source_revision: changed_pilot.origin.provenance.saved_fit_revision.clone(),
        expected_pilot_revision: changed_pilot.origin.provenance.pilot_revision.clone(),
        ..command.clone()
    };
    assert_eq!(
        coordinated
            .create(&fresh_outside_scope, &cancellation)
            .unwrap_err()
            .code,
        "unsupported_pilot"
    );
    initial.execute("UPDATE characters SET defaultLevel=3 WHERE ID=(SELECT characterID FROM fits WHERE ID=42)", []).unwrap();
    assert_eq!(fs::read_dir(&backup_dir).unwrap().count(), 0);

    // A locked backup root must reject before either the fit or receipt is written.
    let held_backup = super::managed_backup::ManagedBackup::create(
        &backup_dir,
        std::ffi::OsStr::new("rufa-held.db"),
    )
    .unwrap();
    assert_eq!(
        coordinated
            .create(&command, &cancellation)
            .unwrap_err()
            .code,
        "backup_unavailable"
    );
    assert_eq!(count_fits(&initial), 1);
    assert_eq!(receipt_count(&initial), 0);
    drop(held_backup);

    // Receipt insertion failure must roll back the fit in the same transaction.
    // A partial unique index fails at the write. Custom triggers are refused before backup.
    initial
        .execute_batch(
            "CREATE UNIQUE INDEX reject_receipt ON miscdata((1))
        WHERE fieldName GLOB 'rufa.operation.v1/*' OR fieldName='rufa.test.before'",
        )
        .unwrap();
    assert_eq!(
        coordinated
            .create(&command, &cancellation)
            .unwrap_err()
            .code,
        "save_failed"
    );
    assert_eq!(count_fits(&initial), 1);
    assert_eq!(receipt_count(&initial), 0);
    initial.execute("DROP INDEX reject_receipt", []).unwrap();

    initial
        .execute_batch("CREATE UNIQUE INDEX reject_new_module ON modules(fitID) WHERE fitID <> 42")
        .unwrap();
    assert_eq!(
        coordinated
            .create(&command, &cancellation)
            .unwrap_err()
            .code,
        "save_failed"
    );
    assert_eq!(count_fits(&initial), 1);
    assert_eq!(receipt_count(&initial), 0);
    initial.execute("DROP INDEX reject_new_module", []).unwrap();
    if journal == "delete" {
        let mut blocker = connect(&profile_dir).unwrap();
        let snapshot = blocker.transaction().unwrap();
        assert_eq!(count_fits(&snapshot), 1);
        assert_eq!(
            coordinated
                .create(&command, &cancellation)
                .unwrap_err()
                .code,
            "profile_busy"
        );
        assert_eq!(receipt_count(&snapshot), 0);
        snapshot.rollback().unwrap();
        assert_eq!(count_fits(&initial), 1);
        assert_eq!(receipt_count(&initial), 0);
    }
    let start = Instant::now();
    let receipt = coordinated.create(&command, &cancellation).unwrap();
    eprintln!(
        "{journal} managed save with verified backup took {:?}",
        start.elapsed()
    );
    let encoded_receipt = serde_json::to_value(&receipt).unwrap();
    assert!(
        encoded_receipt.get("open_after_save").is_none(),
        "old receipts must keep their shape"
    );
    let decoded_receipt: super::managed_save::OfflineSaveReceipt =
        serde_json::from_value(encoded_receipt).unwrap();
    assert_eq!(decoded_receipt, receipt);
    assert_eq!(receipt.operation_id, command.operation_id);
    assert_ne!(receipt.saved_fit_id, command.source_fit_id);
    let backup = Connection::open_with_flags(
        backup_dir.join(&receipt.backup_id),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(count_fits(&backup), 1);
    assert_eq!(receipt_count(&backup), 0);
    assert_eq!(
        backup
            .query_row(
                "SELECT fieldValue FROM miscdata WHERE fieldName='rufa.test.before'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "committed"
    );
    let original = read_fit_with_revisions(&backup, 42).unwrap();
    let observer = Attachment::open(&profile_dir).unwrap();
    let saved = observer.capture(1, receipt.saved_fit_id).unwrap();
    assert_eq!(
        saved.origin.provenance.saved_fit_revision,
        receipt.saved_revision
    );
    assert_eq!(
        saved.origin.provenance.pilot_revision,
        command.expected_pilot_revision
    );
    assert_eq!(
        observer
            .capture(1, 42)
            .unwrap()
            .origin
            .provenance
            .saved_fit_revision,
        command.expected_source_revision
    );
    assert_eq!(content(&saved.fit), content(&command.candidate));
    assert_ne!(content(&original.fit), content(&saved.fit));

    drop(coordinated);
    let restarted = CoordinatedOfflineProfile::open(&profile_dir, &backup_dir).unwrap();
    assert_eq!(restarted.create(&command, &cancellation).unwrap(), receipt);
    // A committed operation is resolved before checking later capture provenance.
    assert_eq!(
        restarted
            .create_captured(&command, "changed source", "changed pilot", &cancellation)
            .unwrap(),
        receipt
    );
    // A new operation cannot borrow a revision that its candidate did not capture.
    let borrowed = OfflineSaveCommand {
        operation_id: "borrowed".into(),
        ..command.clone()
    };
    assert_eq!(
        restarted
            .create_captured(
                &borrowed,
                "changed source",
                &command.expected_pilot_revision,
                &cancellation
            )
            .unwrap_err()
            .code,
        "source_conflict"
    );
    assert_eq!(
        restarted
            .create_captured(
                &borrowed,
                &command.expected_source_revision,
                "changed pilot",
                &cancellation
            )
            .unwrap_err()
            .code,
        "pilot_conflict"
    );
    let different_open = OfflineSaveCommand {
        open_after_save: true,
        ..command.clone()
    };
    assert_eq!(
        restarted
            .create(&different_open, &cancellation)
            .unwrap_err()
            .code,
        "operation_id_conflict"
    );
    let different = OfflineSaveCommand {
        name: "Different title".into(),
        ..command.clone()
    };
    assert_eq!(
        restarted
            .create(&different, &cancellation)
            .unwrap_err()
            .code,
        "operation_id_conflict"
    );
    assert_eq!(count_fits(&initial), 2);
    assert_eq!(receipt_count(&initial), 1);
    // A lost post-commit acknowledgement must recover exactly one committed result.
    let uncertain = OfflineSaveCommand {
        operation_id: "test-injected-postcommit-unknown".into(),
        ..command.clone()
    };
    assert_eq!(
        restarted
            .create(&uncertain, &cancellation)
            .unwrap_err()
            .code,
        "outcome_unknown"
    );
    assert_eq!(count_fits(&initial), 3);
    assert_eq!(receipt_count(&initial), 2);
    let recovered = restarted.create(&uncertain, &cancellation).unwrap();
    assert_eq!(recovered.operation_id, uncertain.operation_id);
    assert_eq!(count_fits(&initial), 3);
    assert_eq!(receipt_count(&initial), 2);
    // A live owner uses the same transaction without reacquiring its own lease.
    let live = ManagedLiveProfile::acquire(&profile_dir, &backup_dir, &command.profile_generation)
        .unwrap();
    assert_eq!(live.generation().unwrap(), command.profile_generation);
    assert_eq!(live.resolve(&command).unwrap(), Some(receipt.clone()));
    assert_eq!(
        live.resolve(&different_open).unwrap_err().code,
        "operation_id_conflict"
    );
    assert_eq!(
        restarted.create(&borrowed, &cancellation).unwrap_err().code,
        "profile_busy"
    );
    assert_eq!(
        live.create_captured(&command, "later source", "later pilot", &cancellation)
            .unwrap(),
        receipt
    );
    let live_command = OfflineSaveCommand {
        operation_id: "live-shared".into(),
        ..command.clone()
    };
    assert_eq!(
        live.create_captured(
            &live_command,
            "wrong source",
            &command.expected_pilot_revision,
            &cancellation
        )
        .unwrap_err()
        .code,
        "source_conflict"
    );
    assert_eq!(
        live.create_captured(
            &live_command,
            &command.expected_source_revision,
            "wrong pilot",
            &cancellation
        )
        .unwrap_err()
        .code,
        "pilot_conflict"
    );
    let cancelled_live = CancellationToken::new();
    cancelled_live.cancel();
    assert_eq!(
        live.create_captured(
            &live_command,
            &command.expected_source_revision,
            &command.expected_pilot_revision,
            &cancelled_live
        )
        .unwrap_err()
        .code,
        "cancelled"
    );
    assert!(live.resolve(&live_command).unwrap().is_none());
    let live_receipt = live
        .create_captured(
            &live_command,
            &command.expected_source_revision,
            &command.expected_pilot_revision,
            &cancellation,
        )
        .unwrap();
    assert_eq!(
        live.resolve(&live_command).unwrap(),
        Some(live_receipt.clone())
    );
    drop(live);
    assert_eq!(
        restarted
            .create_captured(
                &live_command,
                &command.expected_source_revision,
                &command.expected_pilot_revision,
                &cancellation
            )
            .unwrap(),
        live_receipt
    );

    // The live guard takes the raw lease before inspecting the schema.
    let raw_dir = root.0.join("raw-startup-profile");
    provision_test_root(&raw_dir).unwrap();
    provision_lease(&raw_dir.join("rufa-profile.lease"));
    let raw_database = raw_dir.join("saveddata.db");
    initial
        .execute("VACUUM INTO ?1", [raw_database.to_str().unwrap()])
        .unwrap();
    let raw_generation = super::managed_save::inspect_profile_generation(&raw_dir).unwrap();
    let insecure_backup = root.0.join("unprotected-backup");
    fs::create_dir(&insecure_backup).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&insecure_backup, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        ManagedLiveProfile::acquire(&raw_dir, &insecure_backup, &raw_generation)
            .err()
            .unwrap()
            .code,
        "backup_unavailable"
    );
    let raw_connection = Connection::open(&raw_database).unwrap();
    raw_connection
        .pragma_update(None, "journal_mode", journal)
        .unwrap();
    raw_connection
        .pragma_update(None, "wal_autocheckpoint", 0)
        .unwrap();
    let before_upgrades = upgrade_files(&backup_dir);
    // Schema 51 starts with no pre-upgrade backup.
    raw_connection
        .pragma_update(None, "user_version", 51)
        .unwrap();
    let raw = ManagedLiveProfile::acquire(&raw_dir, &backup_dir, &raw_generation).unwrap();
    assert_eq!(raw.generation().unwrap(), raw_generation);
    assert_eq!(upgrade_files(&backup_dir), before_upgrades);
    drop(raw);
    // Unknown predecessor and future schemas fail closed and release the lease.
    for schema in [0, 49, 52] {
        raw_connection
            .pragma_update(None, "user_version", schema)
            .unwrap();
        assert_eq!(
            ManagedLiveProfile::acquire(&raw_dir, &backup_dir, &raw_generation)
                .err()
                .unwrap()
                .code,
            "unsupported_profile_schema"
        );
        assert_eq!(upgrade_files(&backup_dir), before_upgrades);
    }
    // The 50-to-51 copy contains the predecessor and receipts, with metadata in its name.
    raw_connection
        .pragma_update(None, "user_version", 50)
        .unwrap();
    raw_connection.execute("INSERT INTO miscdata (fieldName, fieldValue) VALUES ('rufa.test.migration', 'preserved')", []).unwrap();
    if journal == "wal" {
        assert!(
            fs::metadata(raw_dir.join("saveddata.db-wal"))
                .unwrap()
                .len()
                > 32
        );
    }
    let predecessor_generation = managed_save::inspect_profile_generation(&raw_dir).unwrap();
    assert_ne!(predecessor_generation, raw_generation);
    assert_eq!(
        ManagedLiveProfile::acquire(&raw_dir, &backup_dir, &raw_generation)
            .err()
            .unwrap()
            .code,
        "profile_changed"
    );
    // A stale operator registration must not publish a pre-upgrade copy.
    let entries_before = fs::read_dir(&backup_dir).unwrap().count();
    assert_eq!(
        ManagedLiveProfile::acquire(&raw_dir, &backup_dir, "wrong-generation")
            .err()
            .unwrap()
            .code,
        "profile_changed"
    );
    assert_eq!(
        ManagedLiveProfile::acquire(&raw_dir, &root.0.join("missing-backup"), "wrong-generation")
            .err()
            .unwrap()
            .code,
        "profile_changed"
    );
    assert_eq!(fs::read_dir(&backup_dir).unwrap().count(), entries_before);
    assert_eq!(upgrade_files(&backup_dir), before_upgrades);
    assert_eq!(
        raw_connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        50
    );
    let held = super::managed_backup::ManagedBackup::create(
        &backup_dir,
        std::ffi::OsStr::new("rufa-held-upgrade.db"),
    )
    .unwrap();
    assert_eq!(
        ManagedLiveProfile::acquire(&raw_dir, &backup_dir, &predecessor_generation)
            .err()
            .unwrap()
            .code,
        "backup_unavailable"
    );
    assert_eq!(upgrade_files(&backup_dir), before_upgrades);
    drop(held);
    let migration_backup_started = Instant::now();
    let raw = ManagedLiveProfile::acquire(&raw_dir, &backup_dir, &predecessor_generation).unwrap();
    eprintln!(
        "{journal} private schema-50 startup backup took {:?}",
        migration_backup_started.elapsed()
    );
    assert_eq!(raw.generation().unwrap(), raw_generation);
    assert_eq!(
        raw_connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        50
    );
    let upgrades = upgrade_files(&backup_dir);
    assert_eq!(upgrades.len(), before_upgrades.len() + 1);
    let filename = upgrades
        .iter()
        .find(|name| !before_upgrades.contains(name))
        .unwrap();
    let capture_suffix = filename
        .strip_prefix(&format!("rufa-upgrade-50-51-{predecessor_generation}-"))
        .unwrap()
        .strip_suffix(".db")
        .unwrap();
    assert!(
        capture_suffix.parse::<u128>().is_ok(),
        "upgrade filename must include its capture timestamp"
    );
    let predecessor = managed_save::open_immutable_backup(&backup_dir.join(filename)).unwrap();
    assert_eq!(
        predecessor
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        50
    );
    assert_eq!(
        predecessor
            .query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    assert_eq!(
        predecessor
            .query_row(
                "SELECT fieldValue FROM miscdata WHERE fieldName='rufa.test.migration'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "preserved"
    );
    assert_eq!(receipt_count(&predecessor), receipt_count(&raw_connection));
    drop(predecessor);
    drop(raw);
    // Upgrade copies have a separate fixed budget and exhaustion fails before startup.
    for i in 0..3 {
        fs::copy(
            backup_dir.join(filename),
            backup_dir.join(format!("rufa-upgrade-50-51-test-{i}.db")),
        )
        .unwrap();
    }
    assert_eq!(
        ManagedLiveProfile::acquire(&raw_dir, &backup_dir, &predecessor_generation)
            .err()
            .unwrap()
            .code,
        "resource_limit"
    );
    assert_eq!(upgrade_files(&backup_dir).len(), 4);
    // Existing upgrade copies do not consume the separate pre-write budget.
    let normal = OfflineSaveCommand {
        operation_id: "normal-after-upgrades".into(),
        ..command.clone()
    };
    assert_eq!(
        restarted
            .create(&normal, &cancellation)
            .unwrap()
            .operation_id,
        normal.operation_id
    );
    // A full pre-write budget likewise cannot block a pre-upgrade copy.
    let independent_root = root.0.join("separate-upgrade-budget");
    provision_test_root(&independent_root).unwrap();
    for i in 0..8 {
        fs::copy(
            backup_dir.join(filename),
            independent_root.join(format!("rufa-normal-{i}.db")),
        )
        .unwrap();
    }
    let independent =
        ManagedLiveProfile::acquire(&raw_dir, &independent_root, &predecessor_generation).unwrap();
    assert_eq!(upgrade_files(&independent_root).len(), 1);
    drop(independent);
    // A root filled with unrelated entries cannot force an unbounded startup scan.
    let crowded_root = root.0.join("bounded-upgrade-scan");
    provision_test_root(&crowded_root).unwrap();
    for i in 0..257 {
        fs::write(crowded_root.join(format!("unrelated-{i}")), []).unwrap();
    }
    assert_eq!(
        ManagedLiveProfile::acquire(&raw_dir, &crowded_root, &predecessor_generation)
            .err()
            .unwrap()
            .code,
        "resource_limit"
    );
    assert!(upgrade_files(&crowded_root).is_empty());
    assert_eq!(
        raw_connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        50
    );
    // A completed in-place upgrade must retire the predecessor registration.
    raw_connection
        .pragma_update(None, "user_version", 51)
        .unwrap();
    assert_eq!(
        managed_save::inspect_profile_generation(&raw_dir).unwrap(),
        raw_generation
    );
    assert_eq!(
        ManagedLiveProfile::acquire(&raw_dir, &backup_dir, &predecessor_generation)
            .err()
            .unwrap()
            .code,
        "profile_changed"
    );
    ManagedLiveProfile::acquire(&raw_dir, &backup_dir, &raw_generation).unwrap();
    drop(raw_connection);

    let copy_dir = root.0.join("copied-profile");
    provision_test_root(&copy_dir).unwrap();
    provision_lease(&copy_dir.join("rufa-profile.lease"));
    initial
        .execute(
            "VACUUM INTO ?1",
            [copy_dir.join("saveddata.db").to_str().unwrap()],
        )
        .unwrap();
    let wrong = CoordinatedOfflineProfile::open(&copy_dir, &backup_dir).unwrap();
    assert_eq!(
        wrong.create(&command, &cancellation).unwrap_err().code,
        "profile_changed"
    );
    if root.1 {
        fs::write(
            root.0.join("receipt.json"),
            serde_json::to_vec_pretty(&receipt).unwrap(),
        )
        .unwrap();
    }
}

fn upgrade_files(directory: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("rufa-upgrade-50-51-") && name.ends_with(".db"))
        .collect();
    names.sort();
    names
}

fn count_fits(db: &Connection) -> i64 {
    db.query_row("SELECT count(*) FROM fits", [], |row| row.get(0))
        .unwrap()
}

fn receipt_count(db: &Connection) -> i64 {
    db.query_row(
        "SELECT count(*) FROM miscdata WHERE fieldName GLOB 'rufa.operation.v1/*'",
        [],
        |row| row.get(0),
    )
    .unwrap()
}

fn content(fit: &Fit) -> Vec<u8> {
    serde_json::to_vec(fit).unwrap()
}
