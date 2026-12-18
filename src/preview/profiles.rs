use std::{collections::HashMap, path::Path, sync::Arc};

use rusqlite::Connection;
#[cfg(windows)]
use same_file::Handle as DatabaseIdentity;

use super::{
    combat_profiles::SavedCombatProfiles,
    content_hash,
    model::{CapturedPropulsionContext, Issue, SETTINGS, SavedProvenance},
    profile_settings::{CaptureSettings, ProfileSettings},
    profile_storage::{
        PersistedFit, ProfileStorage, SavedModulePositions, SnapshotScope, check_schema, connect,
        db_error,
    },
};
use crate::{Fit, ModuleState, Scenario};

pub(super) const SAVED_DATA_SCHEMA: u32 = 51;
pub(super) const MAX_PROFILES: usize = 8;

#[derive(Default)]
pub(super) struct Profiles {
    entries: HashMap<u64, Arc<Attachment>>,
    next_id: u64,
}

impl Profiles {
    pub(super) fn register(&mut self, attachment: Attachment) -> Result<u64, Issue> {
        let mut stale = None;
        for (&id, existing) in &self.entries {
            if existing.storage.directory() == attachment.storage.directory() {
                if existing.identity == attachment.identity {
                    return Ok(id);
                }
                stale = Some(id);
                break;
            }
        }
        if let Some(stale) = stale {
            self.entries.remove(&stale);
        }
        if self.entries.len() >= MAX_PROFILES {
            return Err(Issue::new(
                "resource_limit",
                "profile",
                "Start a new preview session to attach another profile.",
                true,
            ));
        }
        self.next_id += 1;
        self.entries.insert(self.next_id, Arc::new(attachment));
        Ok(self.next_id)
    }

    pub(super) fn get(&self, id: u64) -> Result<Arc<Attachment>, Issue> {
        self.entries.get(&id).cloned().ok_or_else(|| {
            Issue::new(
                "unknown_profile",
                "profile",
                format!("Profile {id} is unavailable."),
                false,
            )
        })
    }
}

pub(super) struct Attachment {
    storage: ProfileStorage,
    identity: DatabaseIdentity,
}

pub(super) struct Captured {
    pub title: String,
    pub fit: Fit,
    pub origin: Arc<SavedSource>,
}

pub(super) const CARACAL_HIGH_ORDER: [u8; 5] = [0, 1, 2, 3, 4];

// Carry the physical changes across forks. Two equal final stacks need not
// come from the same copied rows. Retain one extra entry to flag overflow.
pub(super) const MAX_CARGO_EDITS: usize = super::MAX_REVISIONS * super::MAX_EDITS;

#[derive(Clone, Copy, serde::Serialize)]
pub(super) struct SavedCargoEdit {
    pub type_id: crate::TypeId,
    pub before: Option<u32>,
    pub after: Option<u32>,
}

#[derive(Clone)]
pub(super) struct SavedSource {
    pub pacifier: Option<super::pilot_security::Captured>,
    pub crystal_implants: Option<super::model::CrystalImplantContext>,
    pub propulsion: Option<CapturedPropulsionContext>,
    pub module_positions: SavedModulePositions,
    pub caracal_high_order: Option<[u8; 5]>,
    pub kestrel_cargo_edits: Vec<SavedCargoEdit>,
    pub all_five: bool,
    pub kestrel_local_settings: bool,
    pub kestrel_ammunition_pilot: bool,
    pub ordinary_preset: Option<super::characters::CharacterPreset>,
    pub captured_overheat: bool,
    pub notes: Result<Option<String>, Issue>,
    pub provenance: SavedProvenance,
    pub scenario: Arc<Scenario>,
    pub scenario_hash: [u8; 32],
}

impl SavedSource {
    pub(super) fn export_notes(&self) -> Result<&str, Issue> {
        Ok(self
            .notes
            .as_ref()
            .map_err(Clone::clone)?
            .as_deref()
            .unwrap_or(""))
    }
}

impl Attachment {
    pub(super) fn open(directory: &Path) -> Result<Self, Issue> {
        if !directory.is_absolute() {
            return Err(Issue::new(
                "relative_profile_path",
                "save_directory",
                "Supply the absolute path to the Pyfa save directory.",
                false,
            ));
        }
        let storage = ProfileStorage::open(directory)?;
        let identity = database_identity(storage.directory())?;
        Ok(Self { storage, identity })
    }

    pub(super) fn capture(&self, profile: u64, fit_id: u64) -> Result<Captured, Issue> {
        self.capture_with_profiles(profile, fit_id, false)
    }

    pub(super) fn capture_with_profiles(
        &self,
        profile: u64,
        fit_id: u64,
        include_profiles: bool,
    ) -> Result<Captured, Issue> {
        let scope = if include_profiles {
            SnapshotScope::CombatProfiles
        } else {
            SnapshotScope::Fit
        };
        self.capture_scoped(profile, fit_id, scope)
    }

    pub(super) fn capture_scoped(
        &self,
        profile: u64,
        fit_id: u64,
        scope: SnapshotScope<'_>,
    ) -> Result<Captured, Issue> {
        let capture = match scope {
            SnapshotScope::Fit => Some(CaptureSettings::Fit),
            SnapshotScope::CrystalImplants => Some(CaptureSettings::CrystalImplants),
            SnapshotScope::CombatProfiles => Some(CaptureSettings::CombatProfiles),
            SnapshotScope::Propulsion { .. } => None,
            SnapshotScope::Replacement { .. } => None,
        };
        let (mut loaded, before) =
            self.with_settings(capture, || self.storage.capture_scoped(fit_id, scope))?;
        if let Some(profiles) = &mut loaded.combat_profiles {
            profiles.values.global_incoming_damage = before.global_incoming_damage;
        }
        if loaded.crystal_implants.is_some() && before.factor_reload {
            return Err(Issue::new(
                "unsupported_reload",
                "fit.settings",
                "Disable Factor Reload in Pyfa and capture the Crystal Kestrel again.",
                false,
            ));
        }
        let hull = loaded.fit.ship_type_id;
        if matches!(
            hull,
            crate::refine_data::CARACAL | crate::refine_data::VEXOR | crate::refine_data::PACIFIER
        ) && before.global_incoming_damage
        {
            let hull_name = match hull {
                crate::refine_data::VEXOR => "Vexor",
                crate::refine_data::PACIFIER => "Pacifier",
                _ => "Caracal",
            };
            return Err(Issue::new(
                "unsupported_fit_settings",
                "fit.settings",
                format!(
                    "The profile uses a global damage pattern. The saved {hull_name} comparison uses the fit's default incoming damage pattern."
                ),
                false,
            ));
        }
        let kestrel_local_settings = loaded.kestrel_local_profiles
            && !before.factor_reload
            && !before.global_incoming_damage;
        let captured_overheat = loaded
            .fit
            .modules
            .iter()
            .any(|module| module.state == Some(ModuleState::Overheated));
        if captured_overheat && !kestrel_local_settings {
            return Err(Issue::new(
                "unsupported_rack_heat_settings",
                "fit.settings",
                "Turn off the global damage pattern and Factor Reload before capturing saved Heat.",
                false,
            ));
        }
        let settings = super::model::Settings {
            spool: None,
            factor_reload: before.factor_reload,
            spool_scale: Some(f64::from(before.default_spool_percent) / 100.0),
            strict_skill_levels: before.strict_skill_levels,
            ..if let Some(propulsion) = &loaded.propulsion {
                super::model::Settings {
                    security: "hisec",
                    implant_source: match propulsion.source {
                        crate::ImplantSource::Character => "character",
                        crate::ImplantSource::Fit => "fit",
                    },
                    ..SETTINGS
                }
            } else if loaded.hisec_fit_implants {
                super::model::LOCAL_SETTINGS
            } else if let Some(crystal) = &loaded.crystal_implants {
                super::model::Settings {
                    security: "hisec",
                    implant_source: match crystal.source {
                        crate::ImplantSource::Character => "character",
                        crate::ImplantSource::Fit => "fit",
                    },
                    ..SETTINGS
                }
            } else {
                SETTINGS
            }
        };
        let (saved_fit_revision, pilot_revision) = if let Some((fit, pilot)) = &loaded.undo_rows {
            revisions_from_rows(fit_id, &loaded, &before, fit, pilot)?
        } else {
            saved_revisions(fit_id, &loaded, &before)?
        };
        let mut scenario = settings.scenario(loaded.pilot.clone());
        let ordinary_preset = matches!(scope, SnapshotScope::Fit)
            .then(|| super::characters::CharacterPreset::for_name(&loaded.pilot_name))
            .flatten();
        if ordinary_preset.is_some() {
            if settings != SETTINGS || before.global_incoming_damage {
                return Err(Issue::new(
                    "unsupported_fit_settings",
                    "fit.settings",
                    "Use default settings, Strict Skill Levels on, global overrides and Factor Reload off to capture this Kestrel with a built-in pilot.",
                    false,
                ));
            }
            crate::refine_evaluation::check_saved_skill_fit(&loaded.fit).map_err(Issue::from)?;
        } else if !settings.strict_skill_levels {
            crate::refine_evaluation::check_saved_skill_comparison(&loaded.fit, &scenario)
                .map_err(Issue::from)?;
        }
        if matches!(
            hull,
            crate::refine_data::CARACAL | crate::refine_data::VEXOR | crate::refine_data::PACIFIER
        ) {
            // The admitted pilots have only level-five skills. Keep the original
            // rows in provenance while sharing work with an inline All 5 pilot.
            scenario.pilot.skill_levels.clear();
        }
        let scenario_hash = content_hash(&scenario, "scenario")?.into();
        let caracal_high_order =
            (hull == crate::refine_data::CARACAL).then_some(CARACAL_HIGH_ORDER);
        Ok(Captured {
            title: loaded.title,
            fit: loaded.fit,
            origin: Arc::new(SavedSource {
                pacifier: loaded.pacifier,
                crystal_implants: loaded.crystal_implants,
                propulsion: loaded.propulsion,
                module_positions: loaded.module_positions,
                caracal_high_order,
                kestrel_cargo_edits: Vec::new(),
                all_five: loaded.pilot.default_skill_level == 5
                    && loaded.pilot.skill_levels.values().all(|&v| v == 5),
                kestrel_local_settings,
                kestrel_ammunition_pilot: loaded.kestrel_ammunition_pilot,
                ordinary_preset,
                captured_overheat,
                notes: loaded.notes,
                provenance: SavedProvenance {
                    source_state: "persisted",
                    profile,
                    saved_data_schema: SAVED_DATA_SCHEMA,
                    saved_fit_id: fit_id,
                    saved_fit_revision,
                    pilot_id: loaded.pilot_id,
                    pilot_name: loaded.pilot_name,
                    pilot_fallback: loaded.pilot_fallback,
                    pilot_revision,
                    pilot: loaded.pilot,
                    settings_files: before.files,
                    settings,
                    combat_profiles: loaded.combat_profiles,
                },
                scenario: Arc::new(scenario),
                scenario_hash,
            }),
        })
    }

    pub(super) fn with_settings<T>(
        &self,
        capture: Option<CaptureSettings>,
        read: impl FnOnce() -> Result<T, Issue>,
    ) -> Result<(T, ProfileSettings), Issue> {
        let read_settings = || ProfileSettings::read_for_capture(self.storage.directory(), capture);
        self.check_identity()?;
        let before = read_settings()?;
        let loaded = read()?;
        let after = read_settings()?;
        self.check_identity()?;
        if before != after {
            return Err(Issue::new(
                "profile_busy",
                "profile.settings",
                "The persisted settings changed during capture. Retry capture.",
                true,
            ));
        }
        Ok((loaded, before))
    }

    pub(super) fn directory_checked(&self) -> Result<&Path, Issue> {
        self.check_identity()?;
        Ok(self.storage.directory())
    }

    /// Run a read-only transaction on the attached database's committed state.
    pub(super) fn read_snapshot<T>(
        &self,
        read: impl FnOnce(&Connection) -> Result<T, Issue>,
    ) -> Result<T, Issue> {
        let mut db = connect(self.directory_checked()?)?;
        let tx = db.transaction().map_err(db_error)?;
        check_schema(&tx)?;
        let result = read(&tx)?;
        tx.commit().map_err(db_error)?;
        self.check_identity()?;
        Ok(result)
    }

    fn check_identity(&self) -> Result<(), Issue> {
        if database_identity(self.storage.directory())? != self.identity {
            return Err(Issue::new(
                "profile_changed",
                "profile",
                "The saved-data file was replaced. Attach the profile again.",
                false,
            ));
        }
        Ok(())
    }
}

pub(super) fn saved_revisions(
    fit_id: u64,
    loaded: &PersistedFit,
    settings: &ProfileSettings,
) -> Result<(String, String), Issue> {
    revisions_from_rows(
        fit_id,
        loaded,
        settings,
        &loaded.raw_fit_revision,
        &loaded.raw_pilot_revision,
    )
}

pub(super) fn revisions_from_rows(
    fit_id: u64,
    loaded: &PersistedFit,
    settings: &ProfileSettings,
    fit_rows: &str,
    pilot_rows: &str,
) -> Result<(String, String), Issue> {
    let pilot = saved_pilot_revision(
        loaded.pilot_id,
        &loaded.pilot_name,
        &loaded.pilot,
        pilot_rows,
    )?;
    let fit = format!(
        "{:x}",
        content_hash(
            &(
                fit_id,
                &loaded.title,
                &loaded.fit,
                fit_rows,
                &pilot,
                settings
            ),
            "fit",
        )?
    );
    let fit = if let Some(profiles) = loaded
        .combat_profiles
        .map(|profiles| profiles.values)
        .filter(|profiles| *profiles != SavedCombatProfiles::default())
    {
        format!(
            "{:x}",
            content_hash(&(fit, profiles), "fit.combat_profiles")?
        )
    } else {
        fit
    };
    Ok((fit, pilot))
}

pub(super) fn saved_pilot_revision(
    id: u64,
    name: &str,
    pilot: &crate::Pilot,
    rows: &str,
) -> Result<String, Issue> {
    Ok(format!(
        "{:x}",
        content_hash(&(id, name, pilot, rows), "pilot")?
    ))
}

// Closing *any* descriptor for the database can release every POSIX record
// lock this process holds on it, including SQLite's pending transaction.
// stat does not open the file. Birth time is stable across ordinary edits.
#[cfg(unix)]
#[derive(PartialEq, serde::Serialize)]
pub(super) struct DatabaseIdentity(u64, u64, Option<std::time::SystemTime>);

#[cfg(unix)]
impl DatabaseIdentity {
    pub(super) fn from_metadata(data: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self(data.dev(), data.ino(), data.created().ok())
    }
}

fn database_identity(directory: &Path) -> Result<DatabaseIdentity, Issue> {
    let path = directory.join("saveddata.db");
    #[cfg(windows)]
    let result = DatabaseIdentity::from_path(path);
    #[cfg(unix)]
    let result = std::fs::metadata(path).map(|m| DatabaseIdentity::from_metadata(&m));
    result.map_err(|error| {
        Issue::new(
            "profile_unavailable",
            "save_directory",
            format!("Cannot identify saveddata.db. {error}"),
            true,
        )
    })
}

impl Attachment {
    pub(super) fn search_saved_fit_headers(
        &self,
        pattern: &str,
    ) -> Result<Vec<super::saved_browser::SavedFit>, Issue> {
        self.check_identity()?;
        let headers = self.storage.search_saved_fit_headers(pattern)?;
        self.check_identity()?;
        Ok(headers)
    }
}

// SQLite tracks same-process writers itself. Only an independent process can
// prove that a read or identity check did not release the kernel's locks.
#[cfg(all(test, unix))]
pub(super) mod writer_probe {
    use std::{env, fs, path::Path, process::Command, time::Duration};

    const DIRECTORY: &str = "RUFA_TEST_LOCK_DIRECTORY";
    const OWNER: &str = "RUFA_TEST_LOCK_OWNER";

    pub(in crate::preview) fn assert_locked(directory: &Path) {
        let nonce = uuid::Uuid::new_v4().to_string();
        let marker = directory.join("rufa-fixture-owner");
        fs::write(&marker, &nonce).unwrap();
        let result = Command::new(env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "preview::profiles::writer_probe::competing_writer",
                "--nocapture",
            ])
            .env(DIRECTORY, directory)
            .env(OWNER, &nonce)
            .output()
            .unwrap();
        fs::remove_file(marker).unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains(&nonce),
            "{result:?}"
        );
    }

    #[test]
    #[ignore = "spawned against a marked, locked disposable database"]
    fn competing_writer() {
        let Some(directory) = env::var_os(DIRECTORY) else {
            return;
        };
        let directory = Path::new(&directory).canonicalize().unwrap();
        assert_eq!(
            directory.parent().unwrap(),
            env::temp_dir().canonicalize().unwrap()
        );
        let nonce = env::var(OWNER).unwrap();
        assert_eq!(
            fs::read_to_string(directory.join("rufa-fixture-owner")).unwrap(),
            nonce
        );
        let db = rusqlite::Connection::open_with_flags(
            directory.join("saveddata.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .unwrap();
        db.busy_timeout(Duration::ZERO).unwrap();
        assert_eq!(
            db.execute_batch("BEGIN IMMEDIATE")
                .unwrap_err()
                .sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy)
        );
        println!("{nonce}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    struct DisposableProfile(PathBuf);

    impl DisposableProfile {
        fn empty() -> Self {
            let directory = std::env::temp_dir().join(format!(
                "rufa-attachment-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&directory).unwrap();
            Self(directory)
        }

        fn copy() -> Self {
            let source = PathBuf::from(
                std::env::var_os("RUFA_PYFA_DISPOSABLE_PROFILE")
                    .expect("set RUFA_PYFA_DISPOSABLE_PROFILE to the generated profile"),
            );
            let profile = Self::empty();
            fs::copy(source.join("saveddata.db"), profile.0.join("saveddata.db")).unwrap();
            profile
        }
    }

    #[cfg(unix)]
    #[test]
    fn identity_checks_preserve_sqlite_writer_locks() {
        use crate::preview::profile_storage::managed_save::inspect_profile_identity;
        for mode in ["DELETE", "WAL"] {
            let profile = DisposableProfile::empty();
            let path = profile.0.join("saveddata.db");
            let db = Connection::open(&path).unwrap();
            db.pragma_update(None, "journal_mode", mode).unwrap();
            db.pragma_update(None, "user_version", SAVED_DATA_SCHEMA)
                .unwrap();
            let attachment = Attachment::open(&profile.0).unwrap();
            let generation = inspect_profile_identity(&profile.0).unwrap();
            db.execute_batch("BEGIN IMMEDIATE").unwrap();
            attachment.directory_checked().unwrap();
            assert_eq!(inspect_profile_identity(&profile.0).unwrap(), generation);
            writer_probe::assert_locked(&profile.0);
            db.execute_batch("ROLLBACK").unwrap();
        }
    }

    impl Drop for DisposableProfile {
        fn drop(&mut self) {
            for name in ["saveddata.db", "previous.db"] {
                let _ = fs::remove_file(self.0.join(name));
            }
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    #[ignore = "requires the generated disposable Pyfa profile"]
    fn replacing_saveddata_requires_a_new_attachment() {
        let profile = DisposableProfile::copy();
        let mut profiles = Profiles::default();
        let first = profiles
            .register(Attachment::open(&profile.0).unwrap())
            .unwrap();
        let original = profiles.get(first).unwrap();
        let saveddata = profile.0.join("saveddata.db");
        let previous = profile.0.join("previous.db");
        fs::rename(&saveddata, &previous).unwrap();
        fs::copy(&previous, &saveddata).unwrap();
        let error = original.capture(first, 1).err().unwrap();
        assert_eq!(error.code, "profile_changed");
        let second = profiles
            .register(Attachment::open(&profile.0).unwrap())
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(profiles.get(first).err().unwrap().code, "unknown_profile");
        let captured = profiles.get(second).unwrap().capture(second, 1).unwrap();
        assert_eq!(captured.origin.provenance.pilot.default_skill_level, 3);
    }

    #[test]
    #[ignore = "requires the generated disposable Pyfa profile"]
    fn a_schema_change_is_checked_again_at_capture() {
        let profile = DisposableProfile::copy();
        let attachment = Attachment::open(&profile.0).unwrap();
        let connection = rusqlite::Connection::open(profile.0.join("saveddata.db")).unwrap();
        connection
            .pragma_update(None, "user_version", SAVED_DATA_SCHEMA + 1)
            .unwrap();
        drop(connection);
        let error = attachment.capture(1, 1).err().unwrap();
        assert_eq!(error.code, "unsupported_profile_schema");
    }

    #[test]
    #[ignore = "requires the generated disposable Pyfa profile"]
    fn revisions_track_notes_and_other_copied_fields() {
        let profile = DisposableProfile::copy();
        let attachment = Attachment::open(&profile.0).unwrap();
        let before = attachment.capture(1, 1).unwrap();
        let with_profiles = attachment.capture_with_profiles(1, 1, true).unwrap();
        assert_eq!(
            before.origin.provenance.saved_fit_revision,
            with_profiles.origin.provenance.saved_fit_revision,
            "requesting profiles for a default fit preserves its guarded save revision"
        );
        let db = rusqlite::Connection::open(profile.0.join("saveddata.db")).unwrap();
        db.execute("UPDATE fits SET notes='changed notes' WHERE ID=1", [])
            .unwrap();
        let after_notes = attachment.capture(1, 1).unwrap();
        assert_eq!(
            after_notes.origin.notes.as_ref().unwrap().as_deref(),
            Some("changed notes")
        );
        assert_ne!(
            before.origin.provenance.saved_fit_revision,
            after_notes.origin.provenance.saved_fit_revision
        );
        assert_eq!(
            before.origin.provenance.pilot_revision,
            after_notes.origin.provenance.pilot_revision
        );
        db.execute(
            "UPDATE characterSkills SET modified='2000-01-01' WHERE characterID=2 AND itemID=3319",
            [],
        )
        .unwrap();
        let after_pilot = attachment.capture(1, 1).unwrap();
        assert_ne!(
            after_notes.origin.provenance.pilot_revision,
            after_pilot.origin.provenance.pilot_revision
        );
        assert_ne!(
            after_notes.origin.provenance.saved_fit_revision,
            after_pilot.origin.provenance.saved_fit_revision
        );
    }

    #[test]
    #[ignore = "requires the generated disposable Pyfa profile"]
    fn capture_reads_only_committed_fit_and_pilot_values() {
        let profile = DisposableProfile::copy();
        let attachment = Attachment::open(&profile.0).unwrap();
        let mut writer = rusqlite::Connection::open(profile.0.join("saveddata.db")).unwrap();
        writer
            .execute("UPDATE fits SET notes = ?1 WHERE ID = 1", ["Before Ω"])
            .unwrap();
        let change = writer
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(
            change
                .execute(
                    "UPDATE modules SET chargeID = 211 WHERE fitID = 1 AND position = 6",
                    []
                )
                .unwrap(),
            1
        );
        assert_eq!(
            change
                .execute(
                    "UPDATE characterSkills SET \"_Skill__level\" = 3 WHERE characterID = 2 AND itemID = 3319",
                    [],
                )
                .unwrap(),
            1
        );
        assert_eq!(
            change
                .execute("UPDATE fits SET notes = ?1 WHERE ID = 1", ["After 😀\n"])
                .unwrap(),
            1
        );

        let before_commit = attachment.capture(1, 1).unwrap();
        assert_eq!(before_commit.fit.modules[6].charge_type_id, Some(210));
        assert_eq!(before_commit.origin.provenance.pilot.skill_levels[&3319], 4);
        assert_eq!(
            before_commit.origin.notes.as_ref().unwrap().as_deref(),
            Some("Before Ω")
        );
        change.commit().unwrap();
        let after_commit = attachment.capture(1, 1).unwrap();
        assert_eq!(after_commit.fit.modules[6].charge_type_id, Some(211));
        assert_eq!(after_commit.origin.provenance.pilot.skill_levels[&3319], 3);
        assert_eq!(
            after_commit.origin.notes.as_ref().unwrap().as_deref(),
            Some("After 😀\n")
        );
        assert_ne!(
            before_commit.origin.provenance.saved_fit_revision,
            after_commit.origin.provenance.saved_fit_revision
        );
        assert_eq!(before_commit.origin.scenario.pilot.skill_levels[&3319], 4);
    }
}
