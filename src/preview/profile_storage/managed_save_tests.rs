use super::{
    managed_backup::provision_test_root,
    managed_save::{CoordinatedOfflineProfile, ManagedLiveProfile, OfflineSaveCommand},
    *,
};
use crate::preview::profiles::Attachment;
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

static NEXT_TEST: AtomicU64 = AtomicU64::new(0);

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
#[ignore = "requires the generated disposable Pyfa profile and a local NTFS volume"]
fn managed_save_rejects_conflicts_and_retries_the_same_receipt() {
    for journal in ["delete", "wal"] {
        verify_managed_save(journal);
    }
}

fn verify_managed_save(journal: &str) {
    let seed = PathBuf::from(std::env::var_os("RUFA_PYFA_DISPOSABLE_PROFILE").unwrap());
    assert!(seed.join("rufa-fixture-owner").is_file());
    let root = DisposableRoot::new(journal);
    let profile_dir = root.0.join("profile");
    let backup_dir = root.0.join("backup");
    fs::create_dir(&profile_dir).unwrap();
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
    fs::write(&lease_path, [0]).unwrap();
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
    let snapshot = attachment.capture(1, 42).unwrap();
    let mut candidate = snapshot.fit;
    candidate
        .modules
        .iter_mut()
        .find(|module| module.type_id == 499 && module.slot_index == Some(0))
        .unwrap()
        .charge_type_id = Some(211);
    let command = OfflineSaveCommand {
        operation_id: "save-1".to_owned(),
        profile_generation: coordinated.generation().to_owned(),
        source_fit_id: 42,
        expected_source_revision: snapshot.origin.provenance.saved_fit_revision.clone(),
        expected_pilot_revision: snapshot.origin.provenance.pilot_revision.clone(),
        name: "M6 managed copy".to_owned(),
        candidate,
        open_after_save: false,
    };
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
    initial.execute_batch("CREATE TRIGGER reject_receipt BEFORE INSERT ON miscdata WHEN NEW.fieldName GLOB 'rufa.operation.v1/*' BEGIN SELECT RAISE(ABORT, 'injected receipt failure'); END;").unwrap();
    assert_eq!(
        coordinated
            .create(&command, &cancellation)
            .unwrap_err()
            .code,
        "save_failed"
    );
    assert_eq!(count_fits(&initial), 1);
    assert_eq!(receipt_count(&initial), 0);
    initial.execute("DROP TRIGGER reject_receipt", []).unwrap();

    initial
        .execute_batch(
            "CREATE TRIGGER reject_new_module BEFORE INSERT ON modules
         WHEN NEW.fitID <> 42 BEGIN SELECT RAISE(ABORT, 'injected test rollback'); END;",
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
    initial
        .execute("DROP TRIGGER reject_new_module", [])
        .unwrap();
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
    fs::create_dir(&raw_dir).unwrap();
    fs::write(raw_dir.join("rufa-profile.lease"), [0]).unwrap();
    let raw_database = raw_dir.join("saveddata.db");
    initial
        .execute("VACUUM INTO ?1", [raw_database.to_str().unwrap()])
        .unwrap();
    let raw_generation = super::managed_save::inspect_profile_generation(&raw_dir).unwrap();
    let insecure_backup = root.0.join("unprotected-backup");
    fs::create_dir(&insecure_backup).unwrap();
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
        ManagedLiveProfile::acquire(&raw_dir, &backup_dir, &raw_generation)
            .err()
            .unwrap()
            .code,
        "backup_unavailable"
    );
    assert_eq!(upgrade_files(&backup_dir), before_upgrades);
    drop(held);
    let migration_backup_started = Instant::now();
    let raw = ManagedLiveProfile::acquire(&raw_dir, &backup_dir, &raw_generation).unwrap();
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
        .strip_prefix(&format!("rufa-upgrade-50-51-{raw_generation}-"))
        .unwrap()
        .strip_suffix(".db")
        .unwrap();
    assert!(
        capture_suffix.parse::<u128>().is_ok(),
        "upgrade filename must include its capture timestamp"
    );
    let predecessor =
        Connection::open_with_flags(backup_dir.join(filename), OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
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
        ManagedLiveProfile::acquire(&raw_dir, &backup_dir, &raw_generation)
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
        ManagedLiveProfile::acquire(&raw_dir, &independent_root, &raw_generation).unwrap();
    assert_eq!(upgrade_files(&independent_root).len(), 1);
    drop(independent);
    // A root filled with unrelated entries cannot force an unbounded startup scan.
    let crowded_root = root.0.join("bounded-upgrade-scan");
    provision_test_root(&crowded_root).unwrap();
    for i in 0..257 {
        fs::write(crowded_root.join(format!("unrelated-{i}")), []).unwrap();
    }
    assert_eq!(
        ManagedLiveProfile::acquire(&raw_dir, &crowded_root, &raw_generation)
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
    drop(raw_connection);

    let copy_dir = root.0.join("copied-profile");
    fs::create_dir(&copy_dir).unwrap();
    fs::write(copy_dir.join("rufa-profile.lease"), [0]).unwrap();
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
