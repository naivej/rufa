//! Read committed data from the pinned Pyfa saved-data schema.
//!
//! Offline settings and attachment file identity are checked by the caller.
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

use rusqlite::{Connection, OpenFlags, OptionalExtension, params, types::ValueRef};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::{
    characters::{CharacterPreset, CharacterSecurityStatus},
    combat_profiles::{
        CapturedCombatProfiles, CombatProfileRef, SavedCombatProfiles, builtin_incoming,
        builtin_target,
    },
    model::{
        CapturedPropulsionContext, Issue, PilotFallback, SavedFitRestrictionInspection,
        SavedFitRestrictionSlot,
    },
    pilot_security,
    skill_text::SkillIndex,
};
mod command_layouts;
pub(super) mod managed_backup;
pub(super) mod managed_save;
#[cfg(test)]
mod managed_save_tests;
#[cfg(test)]
mod offline_save_probe;
mod propulsion;
use crate::FitImplant;
use crate::{
    CargoStack, DroneStack, Fit, ImplantSource, Module, ModuleState, Pilot, Slot, TypeId,
    refine_cargo::MAX_CARGO_STACKS,
    refine_data::{
        CARACAL, CARACAL_HIGH_SLOTS, KESTREL, MJOLNIR_ROCKET, MODULES, PACIFIER, ROCKET_LAUNCHER_I,
        VEXOR,
    },
};

pub(super) struct ProfileStorage {
    directory: PathBuf,
}

#[derive(Clone, Copy)]
pub(super) enum SnapshotScope<'a> {
    Fit,
    CombatProfiles,
    CrystalImplants,
    Propulsion {
        skills: &'a SkillIndex,
        cancellation: &'a CancellationToken,
    },
    Replacement {
        undo_history: bool,
    },
}

#[derive(Clone, Copy)]
enum FitRead<'a> {
    // Only an ordinary read may resolve a missing pilot. Protected copies need an assignment.
    CaptureKestrel,
    KestrelWithCargo,
    CompareOverrides,
    Fit,
    // The Pacifier is read-only. Managed operations use CombatProfiles directly.
    CaptureWithProfiles,
    CombatProfiles,
    CrystalImplants,
    Propulsion(&'a SkillIndex),
}

pub(super) struct PersistedFit {
    /// Hisec and fit implants are admitted together for a saved combat-profile capture.
    pub(super) hisec_fit_implants: bool,
    pub(super) kestrel_local_profiles: bool,
    pub(super) kestrel_ammunition_pilot: bool,
    pub(super) pacifier: Option<pilot_security::Captured>,
    pub(super) crystal_implants: Option<super::model::CrystalImplantContext>,
    pub(super) propulsion: Option<CapturedPropulsionContext>,
    pub(super) title: String,
    pub(super) notes: Result<Option<String>, Issue>,
    pub(super) fit: Fit,
    pub(super) module_positions: SavedModulePositions,
    pub(super) pilot: Pilot,
    pub(super) pilot_id: u64,
    pub(super) pilot_name: String,
    pub(super) pilot_fallback: Option<PilotFallback>,
    pub(super) raw_fit_revision: String,
    pub(super) raw_pilot_revision: String,
    pub(super) undo_rows: Option<(String, String)>,
    pub(super) combat_profiles: Option<CapturedCombatProfiles>,
}

pub(super) const MAX_NAME_BYTES: i64 = 4096;
pub(super) const MAX_NOTE_BYTES: i64 = 64 * 1024;

fn problem(code: &'static str, field: &str, detail: impl Into<String>) -> Issue {
    Issue::new(code, field, detail, false)
}

pub(super) fn db_error(error: rusqlite::Error) -> Issue {
    let retryable = matches!(&error, rusqlite::Error::SqliteFailure(e, _) if matches!(e.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked));
    Issue::new(
        "profile_database_error",
        "profile",
        format!("Cannot read the saved-data database. {error}"),
        retryable,
    )
}

pub(super) fn connect(directory: &Path) -> Result<Connection, Issue> {
    Connection::open_with_flags(
        directory.join("saveddata.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(db_error)
}

fn schema_version(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("PRAGMA user_version", [], |r| r.get(0))
}

pub(super) fn check_schema(db: &Connection) -> Result<(), Issue> {
    check_version(schema_version(db).map_err(db_error)?)
}

fn check_version(version: i64) -> Result<(), Issue> {
    let expected = super::profiles::SAVED_DATA_SCHEMA;
    if version != i64::from(expected) {
        return Err(problem(
            "unsupported_profile_schema",
            "profile",
            format!(
                "This preview requires saved-data schema {expected}. The database has schema {version}."
            ),
        ));
    }
    Ok(())
}

impl ProfileStorage {
    fn resolve(save_dir: &Path) -> Result<PathBuf, Issue> {
        let directory = std::fs::canonicalize(save_dir).map_err(|e| {
            problem(
                "profile_unavailable",
                "profile",
                format!("Cannot resolve the save directory. {e}"),
            )
        })?;
        if !directory.is_dir() {
            return Err(problem(
                "profile_unavailable",
                "profile",
                "The save path is not a directory.",
            ));
        }
        Ok(directory)
    }

    pub(super) fn open(save_dir: &Path) -> Result<Self, Issue> {
        let directory = Self::resolve(save_dir)?;
        let db = connect(&directory)?;
        check_schema(&db)?;
        Ok(Self { directory })
    }

    pub(super) fn directory(&self) -> &Path {
        &self.directory
    }

    #[cfg(test)]
    pub(super) fn capture(&self, fit_id: u64) -> Result<PersistedFit, Issue> {
        self.capture_scoped(fit_id, SnapshotScope::Fit)
    }

    pub(super) fn capture_scoped(
        &self,
        fit_id: u64,
        scope: SnapshotScope<'_>,
    ) -> Result<PersistedFit, Issue> {
        let fit_id = i64::try_from(fit_id).map_err(|_| {
            problem(
                "fit_not_found",
                "fit_id",
                "Fit ID is outside the SQLite integer range.",
            )
        })?;
        let mut db = connect(&self.directory)?;
        if let SnapshotScope::Propulsion { cancellation, .. } = scope {
            let token = cancellation.clone();
            db.progress_handler(1000, Some(move || token.is_cancelled()))
                .map_err(db_error)?;
        }
        let tx = db.transaction().map_err(db_error)?;
        check_schema(&tx)?;
        let fit = match scope {
            SnapshotScope::CrystalImplants => {
                read_versioned_fit(&tx, fit_id, FitRead::CrystalImplants, false)?
            }
            SnapshotScope::Propulsion { skills, .. } => {
                read_versioned_fit(&tx, fit_id, FitRead::Propulsion(skills), false)?
            }
            SnapshotScope::Fit => read_versioned_fit(&tx, fit_id, FitRead::CaptureKestrel, false)?,
            SnapshotScope::CombatProfiles => {
                read_versioned_fit(&tx, fit_id, FitRead::CaptureWithProfiles, false)?
            }
            SnapshotScope::Replacement { undo_history } => {
                managed_save::reject_replacement_links(&tx, fit_id)?;
                read_versioned_fit(&tx, fit_id, FitRead::Fit, undo_history)?
            }
        };
        tx.commit().map_err(db_error)?;
        Ok(fit)
    }
}

fn read_fit_with_revisions(db: &Connection, fit_id: i64) -> Result<PersistedFit, Issue> {
    read_versioned_fit(db, fit_id, FitRead::Fit, false)
}

const PILOT_REVISION_ROWS: [&str; 2] = [
    "SELECT * FROM characters WHERE ID=?1 ORDER BY ID",
    "SELECT * FROM characterSkills WHERE characterID=?1 ORDER BY itemID",
];

pub(super) fn character_selection_revision(db: &Connection, id: i64) -> Result<String, Issue> {
    raw_rows_revision(
        db,
        id,
        &[
            PILOT_REVISION_ROWS[0],
            PILOT_REVISION_ROWS[1],
            "SELECT EXISTS(SELECT 1 FROM ssoCharacterMap WHERE characterID=?1),
                    EXISTS(SELECT 1 FROM charImplants WHERE charID=?1)",
        ],
    )
}

fn read_versioned_fit(
    db: &Connection,
    fit_id: i64,
    scope: FitRead<'_>,
    omit_modified: bool,
) -> Result<PersistedFit, Issue> {
    let mut fit = read_fit(db, fit_id, scope)?;
    let crystal_implants = matches!(scope, FitRead::CrystalImplants);
    let fit_queries = if matches!(scope, FitRead::Propulsion(_)) {
        &[
            "SELECT * FROM fits WHERE ID=?1 ORDER BY ID",
            "SELECT * FROM modules WHERE fitID=?1 ORDER BY position, ID",
            propulsion::FIT_IMPLANT_REVISION_ROWS,
        ][..]
    } else if crystal_implants {
        &[
            "SELECT * FROM fits WHERE ID=?1 ORDER BY ID",
            "SELECT * FROM modules WHERE fitID=?1 ORDER BY position, ID",
            "SELECT links.implantID, implants.itemID, implants.active FROM fitImplants AS links LEFT JOIN implants ON implants.ID=links.implantID WHERE links.fitID=?1 ORDER BY links.implantID",
        ][..]
    } else if fit.fit.ship_type_id == VEXOR {
        &[
            "SELECT * FROM fits WHERE ID=?1 ORDER BY ID",
            "SELECT * FROM modules WHERE fitID=?1 ORDER BY position, ID",
            "SELECT * FROM cargo WHERE fitID=?1 ORDER BY ID",
            "SELECT * FROM drones WHERE fitID=?1 ORDER BY groupID",
        ][..]
    } else if fit.fit.ship_type_id == CARACAL || !fit.fit.cargo.is_empty() {
        &[
            "SELECT * FROM fits WHERE ID=?1 ORDER BY ID",
            "SELECT * FROM modules WHERE fitID=?1 ORDER BY position, ID",
            "SELECT * FROM cargo WHERE fitID=?1 ORDER BY ID",
        ][..]
    } else {
        &[
            "SELECT * FROM fits WHERE ID=?1 ORDER BY ID",
            "SELECT * FROM modules WHERE fitID=?1 ORDER BY position, ID",
        ][..]
    };
    let (raw_fit, history_fit) = revision_rows(db, fit_id, fit_queries, omit_modified)?;
    let pilot_queries = if matches!(scope, FitRead::Propulsion(_)) {
        &[
            PILOT_REVISION_ROWS[0],
            PILOT_REVISION_ROWS[1],
            propulsion::CHARACTER_IMPLANT_REVISION_ROWS,
        ][..]
    } else if crystal_implants {
        &[
            PILOT_REVISION_ROWS[0],
            PILOT_REVISION_ROWS[1],
            "SELECT links.implantID, implants.itemID, implants.active FROM charImplants AS links LEFT JOIN implants ON implants.ID=links.implantID WHERE links.charID=?1 ORDER BY links.implantID",
        ][..]
    } else {
        &PILOT_REVISION_ROWS[..]
    };
    let (raw_pilot, history_pilot) =
        revision_rows(db, fit.pilot_id as i64, pilot_queries, omit_modified)?;
    fit.raw_fit_revision = raw_fit;
    fit.raw_pilot_revision = raw_pilot;
    fit.undo_rows = history_fit.zip(history_pilot);
    Ok(fit)
}

// Hash each SQLite value with a type tag and length. This includes fields that
// capture does not interpret but a schema-51 graph copy would preserve.
fn raw_rows_revision(db: &Connection, id: i64, queries: &[&str]) -> Result<String, Issue> {
    Ok(revision_rows(db, id, queries, false)?.0)
}

// Pyfa stamps a human change, Undo and Redo separately. Ignore only the
// modification timestamp for undo history. Save receipts use every column.
fn revision_rows(
    db: &Connection,
    id: i64,
    queries: &[&str],
    include_history: bool,
) -> Result<(String, Option<String>), Issue> {
    let (revision, history, _) = hash_rows(db, [id], queries, include_history)?;
    Ok((revision, history))
}

// Count the exact rows bound by the revision in the same pass, including
// entire tables such as the price cache that have no fit or pilot selector.
fn hash_rows(
    db: &Connection,
    parameters: impl rusqlite::Params + Copy,
    queries: &[&str],
    include_history: bool,
) -> Result<(String, Option<String>, u64), Issue> {
    let mut count = 0;
    let mut hash = Sha256::new();
    hash.update(b"rufa.profile.raw-rows.v1\0");
    let mut history = include_history.then(|| {
        let mut history = hash.clone();
        history.update(b"rufa.wx-undo.v1\0");
        history
    });
    let mut bytes = 0usize;
    for sql in queries {
        hash.update((sql.len() as u64).to_le_bytes());
        hash.update(sql.as_bytes());
        if let Some(history) = &mut history {
            history.update((sql.len() as u64).to_le_bytes());
            history.update(sql.as_bytes());
        }
        let mut statement = db.prepare(sql).map_err(db_error)?;
        let modified = statement.column_index("modified").ok();
        let columns = statement.column_count();
        let mut rows = statement.query(parameters).map_err(db_error)?;
        while let Some(row) = rows.next().map_err(db_error)? {
            count += 1;
            hash.update(b"row\0");
            if let Some(history) = &mut history {
                history.update(b"row\0");
            }
            for index in 0..columns {
                let value = row.get_ref(index).map_err(db_error)?;
                let value_bytes = match value {
                    ValueRef::Text(v) | ValueRef::Blob(v) => v.len(),
                    ValueRef::Integer(_) | ValueRef::Real(_) => 8,
                    ValueRef::Null => 0,
                };
                bytes = bytes.saturating_add(value_bytes);
                if bytes > 4 * 1024 * 1024 {
                    return Err(problem(
                        "resource_limit",
                        "profile",
                        "The selected saved data exceeds the 4 MiB revision limit.",
                    ));
                }
                let (tag, payload): (u8, Vec<u8>) = match value {
                    ValueRef::Null => (0, Vec::new()),
                    ValueRef::Integer(v) => (1, v.to_le_bytes().to_vec()),
                    ValueRef::Real(v) => (2, v.to_bits().to_le_bytes().to_vec()),
                    ValueRef::Text(v) => (3, v.to_vec()),
                    ValueRef::Blob(v) => (4, v.to_vec()),
                };
                hash.update([tag]);
                hash.update((payload.len() as u64).to_le_bytes());
                hash.update(&payload);
                if modified != Some(index)
                    && let Some(history) = &mut history
                {
                    history.update([tag]);
                    history.update((payload.len() as u64).to_le_bytes());
                    history.update(&payload);
                }
            }
        }
    }
    Ok((
        format!("{:x}", hash.finalize()),
        history.map(|h| format!("{:x}", h.finalize())),
        count,
    ))
}

fn reject_rows(db: &Connection, sql: &str, id: i64, label: &str) -> Result<(), Issue> {
    let found: bool = db.query_row(sql, [id], |r| r.get(0)).map_err(db_error)?;
    if found {
        return Err(problem(
            "unsupported_profile_input",
            label,
            format!("The saved fit has {label}, which this operation does not support."),
        ));
    }
    Ok(())
}

fn check_equipment_tables(
    db: &Connection,
    id: i64,
    hull: TypeId,
    scope: FitRead<'_>,
    command_recipient: bool,
) -> Result<(), Issue> {
    if !matches!(hull, CARACAL | VEXOR) && !matches!(scope, FitRead::KestrelWithCargo) {
        reject_rows(
            db,
            "SELECT EXISTS(SELECT 1 FROM cargo WHERE fitID=?1)",
            id,
            "cargo",
        )?;
    }
    if hull != VEXOR {
        reject_rows(
            db,
            "SELECT EXISTS(SELECT 1 FROM drones WHERE fitID=?1)",
            id,
            "drones",
        )?;
    }
    for (sql, label) in [
        (
            "SELECT EXISTS(SELECT 1 FROM fighters WHERE fitID=?1)",
            "fighters",
        ),
        (
            "SELECT EXISTS(SELECT 1 FROM boosters WHERE fitID=?1)",
            "boosters",
        ),
        (
            "SELECT EXISTS(SELECT 1 FROM projectedFits WHERE victimID=?1)",
            "projected fits",
        ),
    ] {
        reject_rows(db, sql, id, label)?;
    }
    if !command_recipient {
        for (sql, label) in [
            (
                "SELECT EXISTS(SELECT 1 FROM commandFits WHERE boostedID=?1)",
                "command fits",
            ),
            (
                "SELECT EXISTS(SELECT 1 FROM commandLinks WHERE fitID=?1)",
                "command links",
            ),
        ] {
            reject_rows(db, sql, id, label)?;
        }
    }
    for (sql, label) in [
        (
            "SELECT EXISTS(SELECT 1 FROM modules WHERE fitID=?1 AND projected != 0)",
            "projected modules",
        ),
        (
            "SELECT EXISTS(SELECT 1 FROM mutators JOIN modules ON modules.ID=mutators.moduleID WHERE modules.fitID=?1)",
            "module mutations",
        ),
    ] {
        reject_rows(db, sql, id, label)?;
    }
    if !matches!(scope, FitRead::CompareOverrides) {
        reject_rows(
            db,
            "SELECT EXISTS(SELECT 1 FROM overrides WHERE ?1 IS NOT NULL)",
            id,
            "game data overrides",
        )?;
    }
    Ok(())
}

// Only the comparison reads the complete override list in the same transaction.
// Do not admit this read mode to a workspace, a managed save or a live capture.
pub(super) fn override_comparison(
    db: &Connection,
    fit_id: u64,
    cancellation: CancellationToken,
) -> Result<(PersistedFit, Vec<super::market_overrides::StoredItem>), Issue> {
    let id = i64::try_from(fit_id).map_err(|_| {
        problem(
            "fit_not_found",
            "fit_id",
            "Fit ID is outside the SQLite integer range.",
        )
    })?;
    let values = super::market_overrides::comparison_rows(db, cancellation)?;
    let fit = read_fit(db, id, FitRead::CompareOverrides)?;
    Ok((fit, values))
}

fn read_fit(db: &Connection, id: i64, scope: FitRead<'_>) -> Result<PersistedFit, Issue> {
    let capture_with_profiles = matches!(scope, FitRead::CaptureWithProfiles);
    let capture_kestrel = matches!(scope, FitRead::CaptureKestrel);
    let scope = match scope {
        FitRead::CaptureWithProfiles => FitRead::CombatProfiles,
        FitRead::CaptureKestrel => FitRead::KestrelWithCargo,
        scope => scope,
    };
    let include_profiles = matches!(scope, FitRead::CombatProfiles);
    let crystal_implants = matches!(scope, FitRead::CrystalImplants);
    let propulsion = matches!(scope, FitRead::Propulsion(_));
    // UTF-16 can use two storage bytes for one UTF-8 byte. Bound the SQLite value
    // before fetching it, then check the size of the UTF-8 text returned by SQLite.
    let root = db
        .query_row(
            "SELECT shipID, CASE WHEN octet_length(name) <= ?2 * 2 THEN name END,
                characterID, damagePatternID, builtinDamagePatternID, booster, targetResistsID,
                builtinTargetResistsID, modeID, implantLocation, ignoreRestrictions, systemSecurity,
                pilotSecurity, octet_length(name) > ?2 * 2,
                CASE WHEN octet_length(notes) <= ?3 * CASE encoding WHEN 'UTF-8' THEN 1 ELSE 2 END
                     THEN notes END,
                octet_length(notes), encoding = 'UTF-8'
         FROM fits CROSS JOIN pragma_encoding WHERE ID=?1",
            params![id, MAX_NAME_BYTES, MAX_NOTE_BYTES],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                    r.get::<_, i64>(9)?,
                    r.get::<_, Option<i64>>(10)?,
                    r.get::<_, Option<i64>>(11)?,
                    r.get::<_, Option<f64>>(12),
                    r.get::<_, Option<bool>>(13)?,
                    read_notes(r.get_ref(14)?, r.get(15)?, r.get(16)?),
                ))
            },
        )
        .optional()
        .map_err(db_error)?
        .ok_or_else(|| problem("fit_not_found", "fit_id", "The saved fit does not exist."))?;
    let (
        ship,
        title,
        pilot_id,
        damage,
        builtin_damage,
        booster,
        target,
        builtin_target,
        mode,
        implants,
        ignore,
        security,
        pilot_security,
        title_too_long,
        notes,
    ) = root;
    let title = bounded_name(title, title_too_long, "fit.name")?;
    let hisec_fit_implants = include_profiles && security == Some(0) && implants == 0;
    let caracal = include_profiles && ship == i64::from(CARACAL);
    let vexor = matches!(scope, FitRead::CombatProfiles) && ship == i64::from(VEXOR);
    let pacifier = capture_with_profiles && ship == i64::from(PACIFIER);
    let pilot_security = pilot_security.map_err(|error| {
        if pacifier {
            problem(
                "invalid_pilot_security",
                "fit.pilotSecurity",
                "The saved pilot override must be a number from -10 to 5 or NULL.",
            )
        } else {
            db_error(error)
        }
    })?;
    if ship != i64::from(KESTREL) && !caracal && !vexor && !pacifier {
        let detail = if ship == i64::from(VEXOR) {
            "Set combat_profiles=true to capture a qualified committed Vexor.".to_owned()
        } else if ship == i64::from(PACIFIER) && matches!(scope, FitRead::KestrelWithCargo) {
            "Set combat_profiles=true to capture a saved Pacifier with one active Small Shield Booster I.".to_owned()
        } else {
            format!("Ship type {ship} is outside this capture scope.")
        };
        return Err(problem("unsupported_ship", "fit.ship", detail));
    }
    let default_profiles = damage.is_none()
        && matches!(builtin_damage, None | Some(-1))
        && target.is_none()
        && builtin_target.is_none();
    let local_default_profiles = hisec_fit_implants && default_profiles;
    let new_caracal_settings = caracal && security.is_none() && implants == 1;
    if (caracal || vexor || pacifier)
        && !(default_profiles && (hisec_fit_implants || new_caracal_settings))
    {
        let mismatch = if !new_caracal_settings && security != Some(0) {
            "uses an unsupported security and implant combination"
        } else if !new_caracal_settings && implants != 0 {
            "uses an unsupported implant source for high security"
        } else if damage.is_some() || !matches!(builtin_damage, None | Some(-1)) {
            "uses a different incoming damage pattern"
        } else {
            "uses a different target profile"
        };
        let hull = if vexor {
            "Vexor"
        } else if pacifier {
            "Pacifier"
        } else {
            "Caracal"
        };
        let settings = if caracal {
            "high security with fit implants or Pyfa's new-fit defaults"
        } else {
            "high security with fit implants"
        };
        return Err(problem(
            "unsupported_fit_settings",
            "fit.settings",
            format!(
                "The saved {hull} {mismatch}. Use {settings}, Uniform incoming damage and no target."
            ),
        ));
    }
    if (!include_profiles
        && (damage.is_some()
            || !matches!(builtin_damage, None | Some(-1))
            || target.is_some()
            || builtin_target.is_some()))
        || mode.is_some()
        || booster != 0
        || if crystal_implants || propulsion {
            security != Some(0) || !matches!(implants, 0 | 1)
        } else {
            !(hisec_fit_implants || (implants == 1 && matches!(security, None | Some(2))))
        }
        || !matches!(ignore, None | Some(0))
        || (!pacifier && pilot_security.is_some())
    {
        return Err(problem(
            "unsupported_fit_settings",
            "fit.settings",
            "The fit has an unsupported local profile, mode, implant source, restriction, security, or booster setting.",
        ));
    }
    let (pilot_id, (pilot_name, default, alpha), pilot_fallback) =
        resolve_fit_pilot(db, pilot_id, capture_kestrel)?;
    check_equipment_tables(db, id, ship as TypeId, scope, false)?;
    if !crystal_implants && !propulsion {
        reject_rows(
            db,
            "SELECT EXISTS(SELECT 1 FROM fitImplants WHERE fitID=?1)",
            id,
            "fit implants",
        )?;
    }
    if !hisec_fit_implants && !crystal_implants && !propulsion {
        reject_rows(
            db,
            "SELECT EXISTS(SELECT 1 FROM charImplants WHERE charID=?1)",
            pilot_id,
            "pilot implants",
        )?;
    }
    if alpha.is_some() && !propulsion {
        return Err(problem(
            "unsupported_pilot",
            "fit.pilot",
            "Alpha clone skill limits are outside this preview.",
        ));
    }
    // Pyfa resolves the two reserved pilot names before consulting stored skill levels.
    let builtin_level = match CharacterPreset::for_name(&pilot_name) {
        Some(preset) if hisec_fit_implants || new_caracal_settings || capture_kestrel => {
            Some(preset.level())
        }
        Some(_) => {
            return Err(problem(
                "unsupported_pilot",
                "fit.pilot",
                "Saved capture requires a custom pilot skill profile.",
            ));
        }
        None => None,
    };
    // Pyfa's getAll5 uses the first exact name match from the schema-51
    // characters table, whose integer primary key is the rowid.
    let canonical_all_five = (ship == i64::from(KESTREL) || pacifier)
        && builtin_level == Some(5)
        && first_preset_id(db, CharacterPreset::All5)? == pilot_id;
    if capture_kestrel && builtin_level.is_some() && !canonical_all_five && pilot_fallback.is_none()
    {
        return Err(problem(
            "unsupported_pilot",
            "fit.pilot",
            "Use a custom pilot or Pyfa's first All 5 pilot for this saved Kestrel.",
        ));
    }
    let kestrel_ammunition_pilot = ship == i64::from(KESTREL) && canonical_all_five;
    if pacifier && builtin_level.is_some() && !canonical_all_five {
        return Err(problem(
            "unsupported_pilot",
            "fit.pilot",
            "Use Pyfa's canonical All 5 preset or a local All 5 pilot for saved Pacifier repair.",
        ));
    }
    if caracal && builtin_level != Some(5) {
        return Err(problem(
            "unsupported_pilot",
            "fit.pilot",
            "Use Pyfa's built-in All 5 pilot for saved Caracal ammunition.",
        ));
    }
    if vexor && builtin_level != Some(5) {
        return Err(problem(
            "unsupported_pilot",
            "fit.pilot",
            "Use Pyfa's built-in All 5 pilot for the saved Vexor fitting comparison.",
        ));
    }
    let (pilot, propulsion_context) = if let FitRead::Propulsion(skills) = scope {
        let (pilot, context) = propulsion::read_context(
            db,
            id,
            implants,
            (pilot_id, &pilot_name, default, alpha),
            skills,
        )?;
        (pilot, Some(context))
    } else {
        (
            read_pilot_levels(db, pilot_id, default, builtin_level)?,
            None,
        )
    };
    let kestrel_local_profiles = ship == i64::from(KESTREL) && local_default_profiles;
    let admission = if propulsion {
        SavedModuleAdmission::WithPassiveItems(|id| {
            (id == crate::refine_propulsion::IMPROVED_CLOAK).then_some(Slot::High)
        })
    } else if vexor {
        SavedModuleAdmission::Archived(VEXOR)
    } else if kestrel_local_profiles && builtin_level == Some(5) {
        SavedModuleAdmission::RackHeat
    } else {
        SavedModuleAdmission::Ordinary
    };
    // The exact stored hull ID was admitted above, before narrowing to TypeId.
    let hull = ship as TypeId;
    let (modules, module_positions) = read_modules(db, id, hull, admission)?;
    let combat_profiles = if include_profiles {
        Some(read_combat_profiles(
            db,
            damage,
            builtin_damage,
            target,
            builtin_target,
        )?)
    } else {
        None
    };
    let mut fit = Fit::from_modules(hull, modules);
    let pacifier = if pacifier {
        crate::refine_tank::check_pacifier_repair(&fit).map_err(Issue::from)?;
        Some(read_pacifier_pilot(
            db,
            id,
            pilot_id,
            &pilot,
            canonical_all_five,
            pilot_security,
        )?)
    } else {
        None
    };
    if propulsion {
        crate::refine_propulsion::check_loadout(&fit, false).map_err(Issue::from)?;
    }
    if let (FitRead::Propulsion(index), Some(context)) = (scope, propulsion_context.as_ref()) {
        propulsion::check_prerequisites(index, &pilot, &fit, &context.applicable_implants)?;
    }
    let kestrel_cargo = matches!(scope, FitRead::KestrelWithCargo);
    if caracal || vexor || kestrel_cargo {
        fit.cargo = if vexor || kestrel_cargo {
            read_bounded_cargo_rows(db, id).map_err(saved_cargo_error)?
        } else {
            read_cargo_rows(db, id)?
        };
        if fit.cargo.len() > MAX_CARGO_STACKS {
            return Err(problem(
                "resource_limit",
                "fit.cargo",
                "The saved cargo contains too many stacks.",
            ));
        }
        if kestrel_cargo
            && fit
                .cargo
                .iter()
                .any(|stack| !crate::refine_data::SAVED_LIGHT_MISSILES.contains(&stack.type_id))
        {
            return Err(problem(
                "unsupported_profile_input",
                "cargo",
                "Kestrel capture supports loose Scourge and Inferno Light Missiles.",
            ));
        }
    }
    if caracal {
        crate::refine_fitted_ammunition::check_caracal(&fit, false).map_err(Issue::from)?;
    } else if vexor {
        fit.drones = read_vexor_drones(db, id)?;
        if let Some((field, detail)) = crate::refine_data::vexor_eft_scope_issue(&fit) {
            return Err(problem("unsupported_fit_shape", field, detail));
        }
    }
    if fit
        .modules
        .iter()
        .any(|module| module.state == Some(ModuleState::Overheated))
    {
        crate::refine_rack_heat::check_saved_fit(&fit).map_err(Issue::from)?;
    }
    let crystal_implants = if crystal_implants {
        if pilot.default_skill_level != 5 || pilot.skill_levels.values().any(|&level| level != 5) {
            return Err(problem(
                "unsupported_pilot",
                "fit.pilot",
                "Use a custom saved All 5 pilot for the Crystal Kestrel.",
            ));
        }
        let unresolved = || {
            problem(
                "unresolved_implant",
                "fit.implants",
                "A committed implant link has no type or active state.",
            )
        };
        let character_implants = super::characters::read_saved_implants(db, pilot_id)?
            .into_iter()
            .map(|row| {
                Ok(crate::FitImplant {
                    type_id: row
                        .type_id
                        .and_then(|id| TypeId::try_from(id).ok())
                        .ok_or_else(unresolved)?,
                    active: Some(row.active.ok_or_else(unresolved)?),
                })
            })
            .collect::<Result<Vec<_>, Issue>>()?;
        if implants == 1 && character_implants.is_empty() {
            return Err(problem(
                "unsupported_pilot",
                "fit.pilot",
                "Use a saved pilot with Crystal implants.",
            ));
        }
        let mut query = db
            .prepare(
                "SELECT implants.itemID, implants.active FROM fitImplants AS links
             LEFT JOIN implants ON implants.ID=links.implantID
             WHERE links.fitID=?1 ORDER BY links.implantID LIMIT 7",
            )
            .map_err(db_error)?;
        let rows = query
            .query_map([id], |row| {
                Ok((
                    row.get::<_, Option<TypeId>>(0)?,
                    row.get::<_, Option<bool>>(1)?,
                ))
            })
            .map_err(db_error)?;
        for row in rows {
            let (type_id, active) = row.map_err(db_error)?;
            fit.implants.push(crate::FitImplant {
                type_id: type_id.ok_or_else(unresolved)?,
                active: Some(active.ok_or_else(unresolved)?),
            });
        }
        crate::refine_tank::check_crystal_repair(&fit).map_err(Issue::from)?;
        crate::refine_tank::check_crystal_implants(&character_implants).map_err(Issue::from)?;
        if fit
            .implants
            .iter()
            .chain(&character_implants)
            .any(|implant| {
                !super::implant_library::supported_saved_crystal(implant.type_id)
                    || (implant.type_id == crate::refine_data::LOW_GRADE_CRYSTAL_OMEGA
                        && implant.active != Some(false))
            })
        {
            return Err(problem(
                "unsupported_shield_repair_fit",
                "fit.implants",
                "Saved captures support High-grade Crystals and an inactive Low-grade Omega in slot six.",
            ));
        }
        let source = if implants == 1 {
            ImplantSource::Character
        } else {
            if !has_saved_crystal_module_layout(db, id, true)? {
                return Err(problem(
                    "unsupported_fit_settings",
                    "fit.modules",
                    "Use four active Light Missile Launcher I (499) loaded with Scourge Light Missiles (210), active 439 and 399 followed by online 1195 and 377 in the medium rack, online 12274 and 2046 in the low rack, and empty rigs.",
                ));
            }
            ImplantSource::Fit
        };
        Some(super::model::CrystalImplantContext {
            source,
            character_implants,
        })
    } else {
        None
    };
    Ok(PersistedFit {
        hisec_fit_implants,
        kestrel_local_profiles,
        kestrel_ammunition_pilot,
        pacifier,
        crystal_implants,
        propulsion: propulsion_context,
        title,
        notes,
        fit,
        module_positions,
        pilot,
        pilot_id: pilot_id as u64,
        pilot_name,
        pilot_fallback,
        raw_fit_revision: String::new(),
        raw_pilot_revision: String::new(),
        undo_rows: None,
        combat_profiles,
    })
}

fn read_pacifier_pilot(
    db: &Connection,
    fit_id: i64,
    pilot_id: i64,
    pilot: &Pilot,
    canonical_all_five: bool,
    override_value: Option<f64>,
) -> Result<pilot_security::Captured, Issue> {
    let (local, stored) = db
        .query_row(
            "SELECT c.ownerID IS NULL AND f.ownerID IS NULL
                    AND NOT EXISTS(SELECT 1 FROM ssoCharacterMap WHERE characterID=c.ID),
                    c.secStatus
             FROM characters c JOIN fits f ON f.characterID=c.ID WHERE c.ID=?1 AND f.ID=?2",
            (pilot_id, fit_id),
            |row| Ok((row.get::<_, bool>(0)?, row.get::<_, Option<f64>>(1))),
        )
        .map_err(db_error)?;
    if !local || pilot.default_skill_level != 5 || pilot.skill_levels.values().any(|&v| v != 5) {
        return Err(problem(
            "unsupported_pilot",
            "fit.pilot",
            "Use a local Pacifier with Pyfa's All 5 preset or an unlinked local pilot with every skill and the default level at 5.",
        ));
    }
    let stored = CharacterSecurityStatus::stored(stored)?;
    // The fit menu rounds the character status even for an explicit override.
    // Only Pyfa's built-in preset supplies its own value for an empty status.
    if !canonical_all_five
        && stored.is_none_or(|value| refine_core::FitSecStatus::from_f64_checked(value).is_err())
    {
        return Err(problem(
            "invalid_security_status",
            "character.secStatus",
            "Save a character security status between -10 and 5 before capturing this Pacifier.",
        ));
    }
    let preset = canonical_all_five.then_some(CharacterPreset::All5);
    let character = CharacterSecurityStatus::for_character(stored, preset).effective_value;
    Ok(pilot_security::Captured {
        character,
        selection: pilot_security::Selection(override_value).checked("fit.pilotSecurity")?,
    })
}

type CharacterHeader = (String, Option<i64>, Option<i64>);

// Pyfa follows the relationship on a fresh Fit read. Startup repairs the stored
// ID separately. Never invent a row in the saved profile or repair it here.
fn resolve_fit_pilot(
    db: &Connection,
    stored: Option<i64>,
    allow_fallback: bool,
) -> Result<(i64, CharacterHeader, Option<PilotFallback>), Issue> {
    if let Some(id) = stored.filter(|&id| id > 0) {
        if let Some(header) = find_character_header(db, id)? {
            return Ok((id, header, None));
        }
        if !allow_fallback {
            return Err(missing_pilot());
        }
    } else if !allow_fallback || stored.is_some() {
        return Err(problem(
            "unsupported_pilot",
            "fit.pilot",
            "The fit does not reference a supported saved pilot.",
        ));
    }
    let id = first_preset_id(db, CharacterPreset::All0)?;
    let header = read_character_header(db, id)?;
    Ok((
        id,
        header,
        Some(PilotFallback {
            stored_character_id: stored.map(|id| id as u64),
        }),
    ))
}

fn first_preset_id(db: &Connection, preset: CharacterPreset) -> Result<i64, Issue> {
    db.query_row(
        "SELECT ID FROM characters WHERE name = ?1 COLLATE BINARY ORDER BY ID LIMIT 1",
        [preset.name()],
        |row| row.get::<_, i64>(0),
    )
    .optional()
    .map_err(db_error)?
    .filter(|&id| id > 0)
    .ok_or_else(|| {
        problem(
            "unsupported_pilot",
            "fit.pilot",
            format!(
                "The profile has no usable {} pilot. Open the profile in Pyfa and capture again.",
                preset.name()
            ),
        )
    })
}

fn missing_pilot() -> Issue {
    problem(
        "unsupported_pilot",
        "fit.pilot",
        "The referenced pilot does not exist.",
    )
}

fn read_character_header(db: &Connection, id: i64) -> Result<CharacterHeader, Issue> {
    find_character_header(db, id)?.ok_or_else(missing_pilot)
}

fn find_character_header(db: &Connection, id: i64) -> Result<Option<CharacterHeader>, Issue> {
    let Some((name, default, alpha, name_too_long)) = db
        .query_row(
            "SELECT CASE WHEN octet_length(name) <= ?2 * 2 THEN name END,
                    defaultLevel, alphaCloneID, octet_length(name) > ?2 * 2
             FROM characters WHERE ID=?1",
            params![id, MAX_NAME_BYTES],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(db_error)?
    else {
        return Ok(None);
    };
    Ok(Some((
        bounded_name(name, name_too_long, "pilot.name")?,
        default,
        alpha,
    )))
}

fn read_pilot_levels(
    db: &Connection,
    id: i64,
    default: Option<i64>,
    builtin_level: Option<u8>,
) -> Result<Pilot, Issue> {
    let default_skill_level = match builtin_level {
        Some(level) => level,
        None => level(default, "pilot.default_skill_level")?,
    };
    let mut skill_levels = BTreeMap::new();
    visit_pilot_skills(db, id, builtin_level, |skill, level| {
        skill_levels.insert(skill, level.unwrap_or(0));
    })?;
    Ok(Pilot {
        default_skill_level,
        skill_levels,
    })
}

const CRYSTAL_OMEGA: TypeId = crate::refine_data::HIGH_GRADE_CRYSTALS[5];

fn has_saved_crystal_module_layout(
    db: &Connection,
    id: i64,
    allow_omitted_rigs: bool,
) -> Result<bool, Issue> {
    // read_modules has already checked that positions are consecutive and attributes are supported.
    db.query_row(
        "SELECT (count(*)=13 OR (?2 AND count(*)=10)) AND coalesce(sum(CASE
            WHEN position BETWEEN 0 AND 3 THEN itemID IS 499 AND chargeID IS 210 AND state IS 1
            ELSE itemID IS CASE position WHEN 4 THEN 439 WHEN 5 THEN 399 WHEN 6 THEN 1195
                WHEN 7 THEN 377 WHEN 8 THEN 12274 WHEN 9 THEN 2046 END
                AND chargeID IS NULL AND state IS (position IN (4, 5))
                AND dummySlot IS CASE WHEN position >= 10 THEN 4 END
            END),0)=count(*) FROM modules WHERE fitID=?1",
        params![id, allow_omitted_rigs],
        |row| row.get(0),
    )
    .map_err(db_error)
}

fn check_saved_crystal_copy_shape(
    db: &Connection,
    id: i64,
    local: &[FitImplant],
    character_implants: &[FitImplant],
    source: ImplantSource,
) -> Result<(), Issue> {
    use crate::refine_data::{HIGH_GRADE_CRYSTALS, LOW_GRADE_CRYSTAL_OMEGA};

    let qualified = has_saved_crystal_module_layout(db, id, false)?;
    let complete_set = |rows: &[FitImplant], omega_optional: bool| {
        rows.len() == HIGH_GRADE_CRYSTALS.len()
            && HIGH_GRADE_CRYSTALS.iter().all(|&type_id| {
                rows.iter().any(|row| {
                    row.type_id == type_id
                        && (row.active == Some(true)
                            || (type_id == CRYSTAL_OMEGA
                                && omega_optional
                                && row.active == Some(false)))
                })
            })
    };
    let row = |type_id, active| FitImplant {
        type_id,
        active: Some(active),
    };
    let omega_on = row(CRYSTAL_OMEGA, true);
    let omega_off = row(CRYSTAL_OMEGA, false);
    let alpha = row(HIGH_GRADE_CRYSTALS[0], true);
    let clone_omega_on = character_implants.contains(&omega_on);
    let qualified_local = if clone_omega_on {
        match source {
            ImplantSource::Character => local.is_empty() || local == [omega_off],
            ImplantSource::Fit => local == [omega_on] || local == [omega_off],
        }
    } else if complete_set(local, false) {
        true
    } else {
        match source {
            ImplantSource::Character => {
                let collision = row(LOW_GRADE_CRYSTAL_OMEGA, false);
                local == [collision.clone(), alpha.clone()] || local == [alpha, collision]
            }
            ImplantSource::Fit => local == [alpha, omega_on],
        }
    };
    if qualified && complete_set(character_implants, true) && qualified_local {
        return Ok(());
    }
    Err(problem(
        "unsupported_fit_settings",
        "fit.implants",
        "Use the qualified Crystal Kestrel and its saved clone, local Crystal set or Omega Add result.",
    ))
}

pub(super) fn read_notes(
    value: ValueRef<'_>,
    stored_bytes: Option<i64>,
    utf8_storage: bool,
) -> Result<Option<String>, Issue> {
    match value {
        ValueRef::Null => match stored_bytes {
            None => Ok(None),
            Some(bytes) if utf8_storage => Err(notes_size_issue(format!("{bytes} UTF-8 bytes"))),
            Some(bytes) => Err(notes_size_issue(format!(
                "{bytes} bytes in SQLite's UTF-16 encoding"
            ))),
        },
        ValueRef::Text(text) if text.len() > MAX_NOTE_BYTES as usize => {
            Err(notes_size_issue(format!("{} UTF-8 bytes", text.len())))
        }
        ValueRef::Text(text) => std::str::from_utf8(text)
            .map(|text| Some(text.to_owned()))
            .map_err(|_| {
                problem(
                    "invalid_fit_notes",
                    "fit.notes",
                    "The saved notes contain invalid UTF-8. The fitting and pilot were captured.",
                )
            }),
        _ => Err(problem(
            "invalid_fit_notes",
            "fit.notes",
            "The saved notes use an unsupported SQLite type. The fitting and pilot were captured.",
        )),
    }
}

fn notes_size_issue(size: String) -> Issue {
    problem(
        "resource_limit",
        "fit.notes",
        format!(
            "The saved notes use {size} and exceed the {MAX_NOTE_BYTES}-byte UTF-8 limit. The fitting and pilot were captured."
        ),
    )
}

pub(super) fn combat_weights(row: &rusqlite::Row<'_>, start: usize) -> rusqlite::Result<[f64; 4]> {
    Ok([
        row.get(start)?,
        row.get(start + 1)?,
        row.get(start + 2)?,
        row.get(start + 3)?,
    ])
}

pub(super) fn combat_target(
    row: &rusqlite::Row<'_>,
    start: usize,
) -> rusqlite::Result<crate::TargetProfile> {
    Ok(combat_target_values(
        combat_weights(row, start)?,
        [
            row.get(start + 4)?,
            row.get(start + 5)?,
            row.get(start + 6)?,
            row.get(start + 7)?,
        ],
    ))
}

pub(super) fn combat_target_values(
    resistances: [f64; 4],
    [speed, signature, radius, hp]: [Option<f64>; 4],
) -> crate::TargetProfile {
    let unlimited = |&value: &f64| value != -1.0 && value != f64::INFINITY;
    crate::TargetProfile {
        resistances,
        speed_m_per_s: speed.unwrap_or_default(),
        signature_radius_m: signature.filter(unlimited),
        radius_m: radius.unwrap_or_default(),
        hp: hp.filter(unlimited),
    }
}

fn read_combat_profiles(
    db: &Connection,
    damage: Option<i64>,
    builtin_damage: Option<i64>,
    target: Option<i64>,
    builtin_target_id: Option<i64>,
) -> Result<CapturedCombatProfiles, Issue> {
    let mut damage_pattern = builtin_damage.and_then(|id| {
        builtin_incoming(id).map(|weights| (CombatProfileRef::BuiltIn(id), weights))
    });
    if let Some(id) = damage
        && let Some(custom) = persisted_damage_weights(db, id)?
    {
        damage_pattern = Some((CombatProfileRef::Persisted(id), custom));
    }
    let mut target_profile = builtin_target_id
        .and_then(|id| builtin_target(id).map(|target| (CombatProfileRef::BuiltIn(id), target)));
    if let Some(id) = target
        && let Some(custom) = persisted_target_values(db, id)?
    {
        target_profile = Some((CombatProfileRef::Persisted(id), custom));
    }
    let (fit_target, target) = target_profile.unzip();
    let (fit_damage_pattern, incoming_damage_weights) = damage_pattern.unzip();
    if let Some(target) = target {
        target.check().map_err(Issue::from)?;
    }
    if let Some(weights) = incoming_damage_weights {
        crate::refine_tank::damage_profile(weights).map_err(Issue::from)?;
    }
    Ok(CapturedCombatProfiles {
        values: SavedCombatProfiles {
            incoming_damage_weights,
            target,
            global_incoming_damage: false,
        },
        // Pyfa DamagePattern.getDefaultBuiltin() resolves ID -1.
        fit_damage_pattern: fit_damage_pattern.unwrap_or(CombatProfileRef::BuiltIn(-1)),
        fit_target,
    })
}

fn persisted_damage_weights(db: &Connection, id: i64) -> Result<Option<[f64; 4]>, Issue> {
    db.query_row(
        "SELECT emAmount, thermalAmount, kineticAmount, explosiveAmount FROM damagePatterns WHERE ID=?1",
        [id],
        |row| combat_weights(row, 0),
    )
    .optional()
    .map_err(db_error)
}

fn persisted_target_values(
    db: &Connection,
    id: i64,
) -> Result<Option<crate::TargetProfile>, Issue> {
    db.query_row(
        "SELECT emAmount, thermalAmount, kineticAmount, explosiveAmount, maxVelocity, signatureRadius, radius, hp FROM targetResists WHERE ID=?1",
        [id],
        |row| combat_target(row, 0),
    )
    .optional()
    .map_err(db_error)
}

pub(super) fn bounded_name(
    name: Option<String>,
    too_long: Option<bool>,
    field: &str,
) -> Result<String, Issue> {
    if too_long == Some(true)
        || name
            .as_ref()
            .is_some_and(|name| name.len() > MAX_NAME_BYTES as usize)
    {
        return Err(problem(
            "resource_limit",
            field,
            format!("The saved name exceeds the {MAX_NAME_BYTES}-byte limit."),
        ));
    }
    name.ok_or_else(|| {
        problem(
            "unsupported_profile_input",
            field,
            "The saved name is missing.",
        )
    })
}

pub(super) fn level(value: Option<i64>, field: &str) -> Result<u8, Issue> {
    // Pyfa treats an unlearned (NULL) skill as level zero.
    let value = value.unwrap_or(0);
    if !(0..=5).contains(&value) {
        return Err(problem(
            "unsupported_pilot",
            field,
            "A saved skill level is outside 0 through 5.",
        ));
    }
    Ok(value as u8)
}

pub(super) fn visit_pilot_skills(
    db: &Connection,
    pilot_id: i64,
    builtin_level: Option<u8>,
    mut visit: impl FnMut(TypeId, Option<u8>),
) -> Result<(), Issue> {
    const MAX_ROWS: i64 = 10000;
    let mut query = db.prepare(
        "SELECT itemID, \"_Skill__level\" FROM characterSkills WHERE characterID=?1 ORDER BY itemID LIMIT ?2",
    ).map_err(db_error)?;
    let mut rows = query
        .query(params![pilot_id, MAX_ROWS + 1])
        .map_err(db_error)?;
    let mut count = 0;
    while let Some(row) = rows.next().map_err(db_error)? {
        if count == MAX_ROWS {
            return Err(problem(
                "unsupported_pilot",
                "pilot.skills",
                "The pilot has too many skill rows.",
            ));
        }
        let skill: i64 = row.get(0).map_err(db_error)?;
        let skill = TypeId::try_from(skill)
            .ok()
            .filter(|id| *id != 0)
            .ok_or_else(|| {
                problem(
                    "unsupported_pilot",
                    "pilot.skills",
                    "A skill type ID is invalid.",
                )
            })?;
        let saved: Option<i64> = row.get(1).map_err(db_error)?;
        let effective = match builtin_level {
            Some(level) => Some(level),
            None => saved
                .map(|value| level(Some(value), "pilot.skills"))
                .transpose()?,
        };
        visit(skill, effective);
        count += 1;
    }
    Ok(())
}

// Each supported captured rack has at most five positions. Pyfa fills missing rows
// after the stored layout, in low-to-high rack order, when it opens the fit.
#[derive(Clone)]
pub(super) struct SavedModulePositions([[u8; CARACAL_HIGH_SLOTS as usize]; 4]);

impl SavedModulePositions {
    pub(super) fn export_order(&self, slot: Slot, index: u32) -> (u8, u8, u32) {
        (
            self.0[slot as usize][index as usize],
            super::ordinary_rack_order(slot),
            index,
        )
    }
}

fn read_modules(
    db: &Connection,
    fit_id: i64,
    hull: TypeId,
    admission: SavedModuleAdmission,
) -> Result<(Vec<Module>, SavedModulePositions), Issue> {
    let mut positions = SavedModulePositions([[u8::MAX; CARACAL_HIGH_SLOTS as usize]; 4]);
    let saved = read_module_rows(
        db,
        fit_id,
        super::fleet::racks(hull),
        admission,
        false,
        |rack, index, position| positions.0[rack][index] = position,
        |module, charge| {
            if hull == CARACAL && module.id == ROCKET_LAUNCHER_I {
                charge == MJOLNIR_ROCKET
            } else {
                module.charges.contains(&charge)
            }
        },
    )?;
    Ok((saved.modules, positions))
}

pub(super) fn inspect_fit_restrictions(
    db: &Connection,
    profile: u64,
    fit_id: u64,
    cancellation: tokio_util::sync::CancellationToken,
) -> Result<SavedFitRestrictionInspection, Issue> {
    let sqlite_id = i64::try_from(fit_id).map_err(|_| {
        problem(
            "fit_not_found",
            "fit_id",
            "Fit ID is outside the SQLite integer range.",
        )
    })?;
    db.progress_handler(1000, Some(move || cancellation.is_cancelled()))
        .map_err(db_error)?;
    let (ship, title, oversize, flag) = db
        .query_row(
            "SELECT shipID, CASE WHEN octet_length(name) <= ?2 * 2 THEN name END,
                    octet_length(name) > ?2 * 2, ignoreRestrictions
             FROM fits WHERE ID=?1",
            params![sqlite_id, MAX_NAME_BYTES],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<bool>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ))
            },
        )
        .optional()
        .map_err(db_error)?
        .ok_or_else(|| problem("fit_not_found", "fit_id", "The saved fit does not exist."))?;
    if ship != i64::from(KESTREL) {
        return Err(problem(
            "unsupported_ship",
            "fit.ship",
            "Restriction inspection supports ordinary saved Kestrel fitting rows.",
        ));
    }
    let title = bounded_name(title, oversize, "fit.name")?;
    let stored_ignore_restrictions = match flag {
        None => None,
        Some(0) => Some(false),
        Some(1) => Some(true),
        Some(_) => {
            return Err(problem(
                "invalid_fitting_restriction_setting",
                "fit.ignore_restrictions",
                "The stored Pyfa restriction flag must be zero, one or null.",
            ));
        }
    };
    let racks = super::fleet::racks(KESTREL);
    let max_rows: i64 = racks.iter().map(|(_, capacity)| *capacity as i64).sum();
    // Bound the number of matching rows before the shared reader sorts them.
    let row_count: i64 = db
        .query_row(
            "SELECT count(*) FROM (
                 SELECT 1 FROM modules INDEXED BY ix_modules_fitID WHERE fitID=?1 LIMIT ?2
             )",
            params![sqlite_id, max_rows + 1],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if row_count > max_rows {
        return Err(problem(
            "unsupported_module_shape",
            "fit.modules",
            format!("The saved Kestrel has more than {max_rows} module rows."),
        ));
    }
    let (modules, positions) =
        read_modules(db, sqlite_id, KESTREL, SavedModuleAdmission::Ordinary)?;
    let modules_by_position: BTreeMap<_, _> = modules
        .iter()
        .map(|module| {
            let slot = MODULES
                .iter()
                .find(|support| support.id == module.type_id)
                .expect("read_modules decoded an ordinary module")
                .slot();
            let slot_index = module
                .slot_index
                .expect("read_modules decoded a physical index");
            (positions.export_order(slot, slot_index).0, module)
        })
        .collect();
    let mut local_slots = Vec::new();
    for &(slot, capacity) in racks {
        for slot_index in 0..capacity as u32 {
            let (position, _, _) = positions.export_order(slot, slot_index);
            if position == u8::MAX {
                continue;
            }
            let module = modules_by_position.get(&position).copied();
            local_slots.push(SavedFitRestrictionSlot {
                position,
                slot,
                slot_index,
                type_id: module.map(|row| row.type_id),
                charge_type_id: module.and_then(|row| row.charge_type_id),
                state: module.and_then(|row| row.state),
            });
        }
    }
    local_slots.sort_by_key(|row| row.position);
    let effective_ignore_restrictions = stored_ignore_restrictions.unwrap_or(false);
    let restriction_issue = effective_ignore_restrictions.then(|| {
        problem(
            "unsupported_fit_settings",
            "fit.ignore_restrictions",
            "Pyfa saved this fit with fitting restrictions disabled. Inspect the stored slots here. Enable fitting restrictions in Pyfa and recapture to work with its resulting fit.",
        )
    });
    Ok(SavedFitRestrictionInspection {
        source_state: "persisted",
        profile,
        fit_id,
        ship_type_id: KESTREL,
        title,
        stored_ignore_restrictions,
        effective_ignore_restrictions,
        local_slots,
        restriction_issue,
    })
}

pub(super) fn read_cargo_rows(db: &Connection, fit_id: i64) -> Result<Vec<CargoStack>, Issue> {
    read_bounded_cargo_rows(db, fit_id).map_err(db_error)
}

/// Read at most one row beyond the supported cargo limit so the caller can reject truncation.
fn read_bounded_cargo_rows(db: &Connection, fit_id: i64) -> rusqlite::Result<Vec<CargoStack>> {
    db.prepare("SELECT itemID, amount FROM cargo WHERE fitID = ?1 ORDER BY ID LIMIT ?2")?
        .query_map([fit_id, MAX_CARGO_STACKS as i64 + 1], |row| {
            Ok(CargoStack {
                type_id: row.get(0)?,
                quantity: row.get(1)?,
            })
        })?
        .collect()
}

fn saved_cargo_error(error: rusqlite::Error) -> Issue {
    match error {
        rusqlite::Error::IntegralValueOutOfRange(0, type_id) => problem(
            "unsupported_cargo",
            "fit.cargo",
            format!("Saved cargo type ID {type_id} is outside the supported integer range."),
        ),
        rusqlite::Error::IntegralValueOutOfRange(1, amount) => problem(
            "unsupported_cargo_quantity",
            "fit.cargo",
            format!(
                "Saved cargo quantity {amount} must be between 0 and {}.",
                u32::MAX
            ),
        ),
        _ => db_error(error),
    }
}

fn read_vexor_drones(db: &Connection, fit_id: i64) -> Result<Vec<DroneStack>, Issue> {
    let mut statement = db
        .prepare(
            "SELECT itemID, amount, amountActive,
                    projected IS NOT 0 OR projectionRange IS NOT NULL
                    OR baseItemID IS NOT NULL OR mutaplasmidID IS NOT NULL
                    OR EXISTS(SELECT 1 FROM mutatorsDrones WHERE groupID=drones.groupID)
             FROM drones WHERE fitID=?1 ORDER BY groupID LIMIT 2",
        )
        .map_err(db_error)?;
    let mut rows = statement.query([fit_id]).map_err(db_error)?;
    let Some(row) = rows.next().map_err(db_error)? else {
        return Ok(Vec::new());
    };
    if row.get::<_, bool>(3).map_err(db_error)? {
        return Err(problem(
            "unsupported_profile_input",
            "fit.drones",
            "Capture a Vexor with ordinary fit-local drones.",
        ));
    }
    let invalid_quantity = || {
        problem(
            "unsupported_drone_quantity",
            "fit.drones",
            "The saved stack must have a positive carried quantity and a valid active quantity.",
        )
    };
    let type_id: i64 = row.get(0).map_err(db_error)?;
    let stack = DroneStack {
        mutation: None,
        type_id: TypeId::try_from(type_id).map_err(|_| {
            problem(
                "unsupported_fit_shape",
                "fit.drones",
                format!("Drone type ID {type_id} is outside the supported integer range."),
            )
        })?,
        quantity: u32::try_from(row.get::<_, i64>(1).map_err(db_error)?)
            .ok()
            .filter(|&quantity| quantity > 0)
            .ok_or_else(invalid_quantity)?,
        active_quantity: u32::try_from(row.get::<_, i64>(2).map_err(db_error)?)
            .map_err(|_| invalid_quantity())?,
    };
    if rows.next().map_err(db_error)?.is_some() {
        return Err(problem(
            "unsupported_fit_shape",
            "fit.drones",
            "Capture a Vexor with one Hobgoblin I bay stack.",
        ));
    }
    super::drone_stacks::check_total(u64::from(stack.quantity), || "fit.drones".into())?;
    Ok(vec![stack])
}

pub(super) struct SavedModuleRows {
    pub modules: Vec<Module>,
    pub rack_rows: [usize; 4],
}

pub(super) enum SavedModuleAdmission {
    EmptyOnly,
    Ordinary,
    CommandLayout,
    Archived(TypeId),
    RackHeat,
    WithPassiveItems(fn(TypeId) -> Option<Slot>),
}

pub(super) fn read_module_rows(
    db: &Connection,
    fit_id: i64,
    racks: &[(Slot, usize)],
    admission: SavedModuleAdmission,
    local_only: bool,
    mut record_position: impl FnMut(usize, usize, u8),
    supports_charge: impl Fn(&crate::refine_data::ModuleSupport, TypeId) -> bool,
) -> Result<SavedModuleRows, Issue> {
    let mut query = db.prepare("SELECT itemID, baseItemID, mutaplasmidID, dummySlot, chargeID, state, projected, position, spoolType, spoolAmount, projectionRange FROM modules WHERE fitID=?1 AND (NOT ?2 OR coalesce(projected, 0) = 0) ORDER BY position, ID LIMIT 101").map_err(db_error)?;
    let mut rows = query.query((fit_id, local_only)).map_err(db_error)?;
    let mut modules = Vec::new();
    let mut counts = [0usize; 4];
    let mut expected_position = 0i64;
    while let Some(row) = rows.next().map_err(db_error)? {
        let item: Option<i64> = row.get(0).map_err(db_error)?;
        let base: Option<i64> = row.get(1).map_err(db_error)?;
        let mutaplasmid: Option<i64> = row.get(2).map_err(db_error)?;
        let dummy: Option<i64> = row.get(3).map_err(db_error)?;
        let charge: Option<i64> = row.get(4).map_err(db_error)?;
        let state: Option<i64> = row.get(5).map_err(db_error)?;
        let projected: i64 = row.get(6).map_err(db_error)?;
        let position: Option<i64> = row.get(7).map_err(db_error)?;
        let spool_type: Option<i64> = row.get(8).map_err(db_error)?;
        let spool_amount: Option<f64> = row.get(9).map_err(db_error)?;
        let range: Option<f64> = row.get(10).map_err(db_error)?;
        if expected_position >= 100
            || position != Some(expected_position)
            || projected != 0
            || base.is_some()
            || mutaplasmid.is_some()
            || spool_type.is_some()
            || spool_amount.is_some()
            || range.is_some()
        {
            return Err(problem(
                "unsupported_module_shape",
                "fit.modules",
                "Module positions or attributes are outside the supported preview.",
            ));
        }
        expected_position += 1;
        let (slot, supported) = match (item, dummy) {
            (None, Some(slot)) => (
                match slot {
                    1 => Slot::Low,
                    2 => Slot::Med,
                    3 => Slot::High,
                    4 => Slot::Rig,
                    _ => {
                        return Err(problem(
                            "unsupported_slot",
                            "fit.modules",
                            "An empty slot has an unsupported rack.",
                        ));
                    }
                },
                None,
            ),
            (Some(id), None) => {
                if matches!(admission, SavedModuleAdmission::EmptyOnly) {
                    return Err(problem(
                        "unsupported_item",
                        "fit.modules",
                        "The hull only supports empty rack rows in this workflow.",
                    ));
                }
                let id = TypeId::try_from(id).map_err(|_| {
                    problem(
                        "unsupported_item",
                        "fit.modules",
                        "A module type ID is invalid.",
                    )
                })?;
                let ordinary = match admission {
                    SavedModuleAdmission::CommandLayout => super::fleet::module_support(id),
                    SavedModuleAdmission::Archived(hull) => {
                        super::eft::archived_module_support(hull, id)
                    }
                    _ => MODULES.iter().find(|m| m.id == id),
                };
                let slot = ordinary
                    .map(crate::refine_data::ModuleSupport::slot)
                    .or_else(|| match admission {
                        SavedModuleAdmission::WithPassiveItems(slot) => slot(id),
                        _ => None,
                    })
                    .ok_or_else(|| {
                        problem(
                            "unsupported_item",
                            "fit.modules",
                            format!("Module type {id} is outside the preview."),
                        )
                    })?;
                (slot, Some((id, ordinary)))
            }
            _ => {
                return Err(problem(
                    "unsupported_module_shape",
                    "fit.modules",
                    "A module must be an item or an empty slot.",
                ));
            }
        };
        let rack = slot as usize;
        let index = counts[rack];
        counts[rack] += 1;
        if counts[rack] > racks[rack].1 {
            return Err(problem(
                "unsupported_slot",
                "fit.modules",
                "A rack exceeds the supported hull's slot count.",
            ));
        }
        record_position(rack, index, (expected_position - 1) as u8);
        if let Some((type_id, ordinary)) = supported {
            let charge = charge
                .map(|id| {
                    TypeId::try_from(id).map_err(|_| {
                        problem(
                            "unsupported_charge",
                            "fit.modules",
                            "The charge type ID is invalid.",
                        )
                    })
                })
                .transpose()?;
            if charge
                .is_some_and(|id| !ordinary.is_some_and(|support| supports_charge(support, id)))
            {
                return Err(problem(
                    "unsupported_charge",
                    "fit.modules",
                    "The saved charge is outside the supported preview.",
                ));
            }
            let state = match state {
                Some(-1) => ModuleState::Offline,
                Some(0) => ModuleState::Online,
                Some(1) if ordinary.is_some_and(|support| support.has_active_state) => {
                    ModuleState::Active
                }
                Some(2)
                    if matches!(admission, SavedModuleAdmission::RackHeat)
                        && crate::refine_rack_heat::is_heat_launcher(type_id, charge) =>
                {
                    ModuleState::Overheated
                }
                _ => {
                    return Err(problem(
                        "unsupported_module_state",
                        "fit.modules",
                        "The saved module state is outside the supported preview.",
                    ));
                }
            };
            modules.push(Module {
                type_id,
                charge_type_id: charge,
                slot_index: Some(index as u32),
                state: Some(state),
                range_m: None,
                spool: None,
                mutation: None,
            });
        } else if charge.is_some() || !matches!(state, None | Some(0)) {
            return Err(problem(
                "unsupported_module_shape",
                "fit.modules",
                "An empty slot has unexpected charge or state data.",
            ));
        }
    }
    Ok(SavedModuleRows {
        modules,
        rack_rows: counts,
    })
}

const SAVED_FIT_TEXT_BYTES: i64 = 4096;
// UTF-16 uses up to twice the UTF-8 byte count. Limit what SQLite returns,
// then enforce the actual wire limit after conversion in saved_fit_header.
const SAVED_FIT_STORED_BYTES: i64 = SAVED_FIT_TEXT_BYTES * 2;
const SAVED_FIT_HEADER_COLUMNS: &str = "fits.ID,
    CASE WHEN octet_length(fits.name) <= ?2 THEN fits.name END, octet_length(fits.name) > ?2,
    fits.shipID,
    CASE WHEN octet_length(fits.notes) <= ?2 THEN fits.notes END, octet_length(fits.notes) > ?2,
    fits.booster,
    CASE WHEN octet_length(fits.created) <= 128 THEN fits.created END,
    CASE WHEN octet_length(fits.modified) <= 128 THEN fits.modified END,
    fits.timestamp";

fn saved_fit_header(row: &rusqlite::Row<'_>) -> rusqlite::Result<super::saved_browser::SavedFit> {
    let mut fit = super::saved_browser::SavedFit {
        fit_id: row.get(0)?,
        name: row.get(1)?,
        name_oversize: row.get::<_, Option<bool>>(2)?.unwrap_or(false),
        ship_type_id: row.get(3)?,
        ship_name: None,
        notes: row.get(4)?,
        notes_oversize: row.get::<_, Option<bool>>(5)?.unwrap_or(false),
        booster: row.get(6)?,
        created: row.get(7)?,
        modified: row.get(8)?,
        timestamp: row.get(9)?,
    };
    enforce_saved_fit_utf8_limit(&mut fit.name, &mut fit.name_oversize);
    enforce_saved_fit_utf8_limit(&mut fit.notes, &mut fit.notes_oversize);
    Ok(fit)
}

fn enforce_saved_fit_utf8_limit(value: &mut Option<String>, oversize: &mut bool) {
    if value
        .as_ref()
        .is_some_and(|text| text.len() > SAVED_FIT_TEXT_BYTES as usize)
    {
        *value = None;
        *oversize = true;
    }
}

pub(super) fn recent_saved_fit_headers(
    db: &Connection,
    cancellation: tokio_util::sync::CancellationToken,
) -> Result<Vec<super::saved_browser::SavedFit>, Issue> {
    db.progress_handler(1000, Some(move || cancellation.is_cancelled()))
        .map_err(db_error)?;
    // The displayed fallback does not affect row admission or order.
    let sql = format!(
        "SELECT {SAVED_FIT_HEADER_COLUMNS} FROM fits
         ORDER BY fits.modified DESC, fits.timestamp DESC LIMIT ?1"
    );
    let mut query = db.prepare(&sql).map_err(db_error)?;
    query
        .query_map((50, SAVED_FIT_STORED_BYTES), saved_fit_header)
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)
}

pub(super) fn saved_ship_counts(
    db: &Connection,
    ids: &[u32],
    cancellation: tokio_util::sync::CancellationToken,
) -> Result<BTreeMap<u32, u64>, Issue> {
    db.progress_handler(1000, Some(move || cancellation.is_cancelled()))
        .map_err(db_error)?;
    let ids = serde_json::to_string(ids).expect("numeric catalog IDs serialize");
    let mut query = db
        .prepare(
            "SELECT shipID, count(*) FROM fits
             WHERE shipID IN (SELECT value FROM json_each(?1))
             GROUP BY shipID",
        )
        .map_err(db_error)?;
    query
        .query_map([ids], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))
        .map_err(db_error)?
        .collect::<Result<BTreeMap<_, _>, _>>()
        .map_err(db_error)
}

const SAVED_FIT_SCAN_LIMIT: usize = 1000;

/// A page ends at the result limit or the raw scan limit, whichever comes first.
/// Confirm the cursor with an ID seek in the same snapshot. Decoding a lookahead
/// title or notes could make this page fail on a damaged fit in the next one.
pub(super) struct SavedFitWindow {
    remaining: usize,
    pub scanned: usize,
    boundary: Option<i64>,
}

impl SavedFitWindow {
    pub fn new(limit: usize) -> Self {
        Self {
            remaining: limit,
            scanned: 0,
            boundary: None,
        }
    }

    pub fn advance(&mut self, id: i64, included: bool) -> bool {
        self.scanned += 1;
        self.remaining -= usize::from(included);
        if self.remaining == 0 || self.scanned == SAVED_FIT_SCAN_LIMIT {
            self.boundary = Some(id);
            return false;
        }
        true
    }

    pub fn next_after_id(&self, db: &Connection) -> Result<Option<i64>, Issue> {
        let Some(id) = self.boundary else {
            return Ok(None);
        };
        db.query_row(
            "SELECT EXISTS (SELECT 1 FROM fits WHERE ID > ?1)",
            [id],
            |row| Ok(row.get::<_, bool>(0)?.then_some(id)),
        )
        .map_err(db_error)
    }
}

fn saved_fit_window_sql(columns: &str, after_id: Option<i64>) -> String {
    let op = if after_id.is_some() { ">" } else { ">=" };
    format!(
        "SELECT {columns} FROM fits WHERE fits.ID {op} ?1 ORDER BY fits.ID LIMIT {SAVED_FIT_SCAN_LIMIT}"
    )
}

pub(super) struct SavedFitLabel {
    pub fit_id: i64,
    pub name: Option<String>,
    pub name_oversize: bool,
    pub ship_type_id: Option<i64>,
}

fn saved_fit_label(row: &rusqlite::Row<'_>) -> rusqlite::Result<SavedFitLabel> {
    let mut name = row.get(1)?;
    let mut name_oversize = row.get::<_, Option<bool>>(2)?.unwrap_or(false);
    enforce_saved_fit_utf8_limit(&mut name, &mut name_oversize);
    Ok(SavedFitLabel {
        fit_id: row.get(0)?,
        name,
        name_oversize,
        ship_type_id: row.get(3)?,
    })
}

fn command_flag(row: &rusqlite::Row<'_>, index: usize, field: &str) -> Result<bool, Issue> {
    match row.get::<_, i64>(index).map_err(db_error)? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(problem(
            "unsupported_profile_input",
            field,
            "Expected a stored command flag of 0 or 1.",
        )),
    }
}

pub(super) fn saved_command_sources(
    db: &Connection,
    fit_id: i64,
    include_layouts: bool,
) -> Result<super::saved_browser::SavedCommandSources, Issue> {
    use super::saved_browser::{SavedCommandFit, SavedCommandSources, SavedGenericLink};
    const MAX_ROWS: usize = 100;

    fn check_room(len: usize, field: &str) -> Result<(), Issue> {
        if len == MAX_ROWS {
            return Err(problem(
                "resource_limit",
                field,
                format!("More than {MAX_ROWS} entries. No command sources returned."),
            ));
        }
        Ok(())
    }

    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM fits WHERE ID=?1)",
            [fit_id],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if !exists {
        return Err(problem(
            "fit_not_found",
            "fit_id",
            "The saved fit does not exist.",
        ));
    }
    let mut command_fits = Vec::new();
    let mut fitted = db.prepare(
        "SELECT c.boosterID,
            CASE WHEN octet_length(fits.name) <= ?2 THEN fits.name END, octet_length(fits.name) > ?2,
            fits.shipID, fits.ID IS NULL, c.active
         FROM commandFits c LEFT JOIN fits ON fits.ID=c.boosterID
         WHERE c.boostedID=?1 ORDER BY c.boosterID LIMIT ?3"
    ).map_err(db_error)?;
    let mut rows = fitted
        .query((fit_id, SAVED_FIT_STORED_BYTES, MAX_ROWS as i64 + 1))
        .map_err(db_error)?;
    while let Some(row) = rows.next().map_err(db_error)? {
        check_room(command_fits.len(), "command_fits")?;
        let label = saved_fit_label(row).map_err(db_error)?;
        command_fits.push(SavedCommandFit {
            fit_id: label.fit_id,
            active: command_flag(row, 5, "command_fits.active")?,
            missing_fit: row.get(4).map_err(db_error)?,
            name: label.name,
            name_oversize: label.name_oversize,
            ship_type_id: label.ship_type_id,
            ship_name: None,
        });
    }
    let mut generic_links = Vec::new();
    let mut generic = db.prepare(
        "SELECT ID, CASE WHEN octet_length(linkType) <= ?2 THEN linkType END, strength, mindlink, active
         FROM commandLinks WHERE fitID=?1 ORDER BY ID LIMIT ?3"
    ).map_err(db_error)?;
    let mut rows = generic
        .query((fit_id, SAVED_FIT_STORED_BYTES, MAX_ROWS as i64 + 1))
        .map_err(db_error)?;
    while let Some(row) = rows.next().map_err(db_error)? {
        check_room(generic_links.len(), "generic_links")?;
        let link_type = row
            .get::<_, Option<String>>(1)
            .map_err(db_error)?
            .filter(|key| key.len() <= SAVED_FIT_TEXT_BYTES as usize)
            .ok_or_else(|| {
                problem(
                    "resource_limit",
                    "generic_links.link_type",
                    "The stored link type exceeds 4096 UTF-8 bytes. No command sources returned.",
                )
            })?;
        generic_links.push(SavedGenericLink {
            link_id: row.get(0).map_err(db_error)?,
            link_type,
            strength: row.get(2).map_err(db_error)?,
            mindlink: command_flag(row, 3, "generic_links.mindlink")?,
            active: command_flag(row, 4, "generic_links.active")?,
        });
    }
    let mut sources = SavedCommandSources {
        source_state: "persisted",
        fit_id,
        command_fits,
        generic_links,
        layouts: None,
    };
    if include_layouts {
        sources.layouts = Some(command_layouts::read(db, &sources)?);
    }
    Ok(sources)
}

pub(super) fn scan_saved_fit_labels(
    db: &Connection,
    after_id: Option<i64>,
    mut visit: impl FnMut(SavedFitLabel) -> bool,
) -> Result<(), Issue> {
    let columns = "fits.ID,
        CASE WHEN octet_length(fits.name) <= ?2 THEN fits.name END, octet_length(fits.name) > ?2,
        fits.shipID";
    let mut query = db
        .prepare(&saved_fit_window_sql(columns, after_id))
        .map_err(db_error)?;
    // Allow any title that can fit after UTF-16 conversion, then enforce the UTF-8 cap.
    let rows = query
        .query_map(
            (after_id.unwrap_or(i64::MIN), SAVED_FIT_STORED_BYTES),
            saved_fit_label,
        )
        .map_err(db_error)?;
    for row in rows {
        if !visit(row.map_err(db_error)?) {
            break;
        }
    }
    Ok(())
}

/// Scan one raw fit-ID window. Each fitted item filter can match a fit at most once.
pub(super) fn scan_saved_fit_headers(
    db: &Connection,
    after_id: Option<i64>,
    module_ids: Option<&[i64]>,
    mut visit: impl FnMut(i64, Option<super::saved_browser::SavedFit>) -> bool,
) -> Result<(), Issue> {
    if module_ids == Some(&[]) {
        return Ok(());
    }
    let Some(ids) = module_ids else {
        let start = after_id.unwrap_or(i64::MIN);
        let mut query = db
            .prepare(&saved_fit_window_sql(SAVED_FIT_HEADER_COLUMNS, after_id))
            .map_err(db_error)?;
        let headers = query
            .query_map((start, SAVED_FIT_STORED_BYTES), saved_fit_header)
            .map_err(db_error)?;
        for row in headers {
            let header = row.map_err(db_error)?;
            if !visit(header.fit_id, Some(header)) {
                break;
            }
        }
        return Ok(());
    };

    // Read only IDs until a module matches. A prepared primary-key lookup
    // avoids loading titles and notes for skipped fits in the same snapshot.
    let mut headers = db
        .prepare(&format!(
            "SELECT {SAVED_FIT_HEADER_COLUMNS} FROM fits WHERE ID=?1"
        ))
        .map_err(db_error)?;
    scan_module_matches(db, after_id, ids, |id, matched| {
        let header = matched
            .then(|| headers.query_row((id, SAVED_FIT_STORED_BYTES), saved_fit_header))
            .transpose()?;
        Ok(visit(id, header))
    })
    .map_err(db_error)
}

/// Visit the raw ID window, including misses so the cursor never skips a fit.
fn scan_module_matches(
    db: &Connection,
    after_id: Option<i64>,
    ids: &[i64],
    mut visit: impl FnMut(i64, bool) -> rusqlite::Result<bool>,
) -> rusqlite::Result<()> {
    let start = after_id.unwrap_or(i64::MIN);
    // ?1 is the cursor, even when it follows the module list in the SQL.
    let slots = (2..=ids.len() + 1)
        .map(|position| format!("?{position}"))
        .collect::<Vec<_>>()
        .join(",");
    let parameters = rusqlite::params_from_iter(std::iter::once(&start).chain(ids));
    let indexed: bool = db.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM pragma_index_list('modules') AS idx
            JOIN pragma_index_xinfo(idx.name) AS col ON col.seqno = 0
            WHERE idx.name='ix_modules_fitID' COLLATE NOCASE AND NOT idx.partial
              AND col.name='fitID' COLLATE NOCASE AND col.coll='BINARY'
        )",
        [],
        |row| row.get(0),
    )?;
    if indexed {
        // With Pyfa's index both loops stop early: one matching module per
        // fit and no scans past the visitor's requested prefix of the page.
        let columns = format!(
            "fits.ID, EXISTS (
            SELECT 1 FROM modules INDEXED BY ix_modules_fitID
            WHERE fitID=fits.ID AND itemID IN ({slots})
        )"
        );
        let mut query = db.prepare(&saved_fit_window_sql(&columns, after_id))?;
        let mut rows = query.query(parameters)?;
        while let Some(row) = rows.next()? {
            if !visit(row.get(0)?, row.get(1)?)? {
                break;
            }
        }
        return Ok(());
    }

    // A profile without Pyfa's index still gets one pass through modules.
    // Filter items before testing window membership. Accept unordered hits
    // and retain only distinct fit IDs from this page.
    let window = saved_fit_window_sql("fits.ID", after_id);
    let mut modules = db.prepare(&format!(
        "SELECT DISTINCT fitID FROM modules WHERE itemID IN ({slots}) AND fitID IN ({window})"
    ))?;
    let mut hits = modules.query_map(parameters, |row| row.get::<_, i64>(0))?;
    let mut matched = HashSet::new();
    let mut query = db.prepare(&window)?;
    let mut rows = query.query([start])?;
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        while !matched.contains(&id) {
            let Some(hit) = hits.next() else { break };
            matched.insert(hit?);
        }
        if !visit(id, matched.contains(&id))? {
            break;
        }
    }
    Ok(())
}

impl ProfileStorage {
    pub(super) fn search_saved_fit_headers(
        &self,
        pattern: &str,
    ) -> Result<Vec<super::saved_browser::SavedFit>, Issue> {
        let mut db = connect(&self.directory)?;
        // Python sorts Unicode code points. SQLite's BINARY collation uses
        // the database encoding, which gives a different order on UTF-16.
        db.create_collation("pyfa_title", |left, right| left.cmp(right))
            .map_err(db_error)?;
        let tx = db.transaction().map_err(db_error)?;
        check_schema(&tx)?;
        let headers = {
            // Pyfa takes 100 matches before inspecting the hulls and sorting.
            // Sort by the full title here while keeping oversized text off the wire.
            let mut query = tx
                .prepare(&format!(
                    "WITH matched AS MATERIALIZED (
                    SELECT ID FROM fits WHERE name LIKE ?1 ESCAPE '\\' ORDER BY ID LIMIT 100
                 ) SELECT {SAVED_FIT_HEADER_COLUMNS} FROM matched JOIN fits USING (ID)
                   ORDER BY fits.name COLLATE pyfa_title, fits.ID"
                ))
                .map_err(db_error)?;
            query
                .query_map((pattern, SAVED_FIT_STORED_BYTES), saved_fit_header)
                .map_err(db_error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(db_error)?
        };
        tx.commit().map_err(db_error)?;
        Ok(headers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn module_search_profile() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE fits (ID INTEGER PRIMARY KEY, name TEXT, shipID INTEGER, notes TEXT,
                   booster INTEGER, created TEXT, modified TEXT, timestamp INTEGER);
             CREATE TABLE modules (fitID INTEGER NOT NULL, itemID INTEGER);
             WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n < 1001)
             INSERT INTO fits SELECT n, 'fit', 602, NULL, 0, NULL, NULL, 0 FROM ids;
             INSERT INTO modules SELECT f.ID, CASE WHEN f.ID % 139 = 0 THEN 6205 ELSE 499 END
             FROM fits f CROSS JOIN (SELECT ID FROM fits LIMIT 13) ORDER BY f.ID DESC;",
        )
        .unwrap();
        db
    }

    fn limit_sql_steps(db: &Connection, budget: usize) {
        let mut remaining = budget;
        db.progress_handler(
            100,
            Some(move || {
                remaining = remaining.saturating_sub(100);
                remaining == 0
            }),
        )
        .unwrap();
    }

    #[test]
    fn a_dense_module_page_reads_only_the_requested_index_prefix() {
        let db = module_search_profile();
        db.execute_batch("CREATE INDEX ix_modules_fitID ON modules(fitID)")
            .unwrap();
        for start in [None, Some(0), Some(513), Some(975)] {
            for limit in [1, 4, 16] {
                // An indexed seek can stop at the first hit for each fit. Reading
                // 1,000 IDs up front exceeds this budget even for a one-row page.
                limit_sql_steps(&db, 1500 + 150 * limit);
                let mut seen = 0;
                let result = scan_saved_fit_headers(&db, start, Some(&[499, 6205]), |id, row| {
                    seen += 1;
                    assert_eq!(id, start.unwrap_or(0) + seen as i64);
                    assert_eq!(row.unwrap().fit_id, id);
                    seen < limit
                });
                db.progress_handler(0, None::<fn() -> bool>).unwrap();
                assert!(result.is_ok(), "after={start:?}, limit={limit}, {result:?}");
                assert_eq!(seen, limit);
            }
        }
    }

    #[test]
    fn module_filter_work_is_linear_even_without_a_fit_id_index() {
        let db = module_search_profile();
        for indexed in [false, true] {
            if indexed {
                db.execute_batch("CREATE INDEX ix_modules_fitID ON modules(fitID)")
                    .unwrap();
            }
            for (filter, expected) in [(&[77][..], 0), (&[6205, 6205], 7), (&[499, 6205], 1000)] {
                // Bound SQLite work, independent of machine speed. One pass over
                // 13,013 modules fits comfortably in a million VM instructions.
                limit_sql_steps(&db, 1_000_000);
                let (mut scanned, mut hits) = (0, 0);
                let result = scan_saved_fit_headers(&db, None, Some(filter), |id, row| {
                    scanned += 1;
                    assert_eq!(id, scanned);
                    hits += usize::from(row.is_some());
                    true
                });
                db.progress_handler(0, None::<fn() -> bool>).unwrap();
                assert!(result.is_ok(), "indexed={indexed} {filter:?} {result:?}");
                assert_eq!((scanned, hits), (1000, expected));
            }
        }
    }

    #[test]
    fn chooser_fit_labels_use_utf8_size_in_utf16_profiles() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "PRAGMA encoding = 'UTF-16le';
             CREATE TABLE fits (ID INTEGER PRIMARY KEY, name TEXT, shipID INTEGER);",
        )
        .unwrap();
        let allowed = "A".repeat(4096);
        let oversized = "\u{732b}".repeat(1366);
        db.execute(
            "INSERT INTO fits VALUES (1, ?1, 602), (2, ?2, 602)",
            (&allowed, &oversized),
        )
        .unwrap();

        let mut labels = Vec::new();
        scan_saved_fit_labels(&db, None, |label| {
            labels.push(label);
            true
        })
        .unwrap();
        assert_eq!(labels.len(), 2);
        assert_eq!(labels[0].name.as_deref(), Some(allowed.as_str()));
        assert!(!labels[0].name_oversize);
        assert!(labels[1].name.is_none());
        assert!(labels[1].name_oversize);

        let mut ids = Vec::new();
        scan_saved_fit_labels(&db, Some(1), |label| {
            ids.push(label.fit_id);
            true
        })
        .unwrap();
        assert_eq!(ids, [2]);
    }

    #[test]
    fn a_missing_pilot_requires_an_existing_exact_all_zero_and_a_read_only_capture() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE characters (ID INTEGER PRIMARY KEY, name TEXT COLLATE NOCASE, defaultLevel INTEGER, alphaCloneID INTEGER);
             INSERT INTO characters VALUES (1, 'ALL 0', 0, NULL), (3, 'Local', 3, NULL);",
        ).unwrap();
        assert_eq!(
            resolve_fit_pilot(&db, None, true).unwrap_err().code,
            "unsupported_pilot"
        );
        db.execute("INSERT INTO characters VALUES (2, 'All 0', NULL, NULL)", [])
            .unwrap();
        for stored in [None, Some(999)] {
            assert_eq!(
                resolve_fit_pilot(&db, stored, false).unwrap_err().code,
                "unsupported_pilot"
            );
            let (id, _, fallback) = resolve_fit_pilot(&db, stored, true).unwrap();
            assert_eq!(id, 2);
            assert_eq!(
                fallback.unwrap().stored_character_id,
                stored.map(|id| id as u64)
            );
        }
        for stored in [0, -1] {
            assert_eq!(
                resolve_fit_pilot(&db, Some(stored), true).unwrap_err().code,
                "unsupported_pilot"
            );
        }
        let (id, _, fallback) = resolve_fit_pilot(&db, Some(3), true).unwrap();
        assert_eq!(id, 3);
        assert!(fallback.is_none());
    }

    #[test]
    fn saved_hold_keeps_duplicate_and_zero_stacks_but_strict_reads_still_refuse_cargo() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE cargo (ID INTEGER, fitID INTEGER, itemID INTEGER, amount INTEGER);
             INSERT INTO cargo VALUES (3,1,211,0), (2,1,210,4), (4,2,211,1), (1,1,210,3);",
        )
        .unwrap();
        let cargo = read_bounded_cargo_rows(&db, 1).unwrap();
        let rows: Vec<_> = cargo.iter().map(|s| (s.type_id, s.quantity)).collect();
        assert_eq!(rows, [(210, 3), (210, 4), (211, 0)]);
        for scope in [FitRead::Fit, FitRead::CombatProfiles] {
            let issue = check_equipment_tables(&db, 1, KESTREL, scope, false).unwrap_err();
            assert_eq!(
                (issue.code, issue.field.as_str()),
                ("unsupported_profile_input", "cargo")
            );
        }
        db.execute("UPDATE cargo SET amount=-1 WHERE ID=2", [])
            .unwrap();
        let issue = saved_cargo_error(read_bounded_cargo_rows(&db, 1).unwrap_err());
        assert_eq!(issue.code, "unsupported_cargo_quantity");
    }

    #[test]
    fn saved_crystal_capture_accepts_omitted_rig_rows_without_widening_copy_layout() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE modules (fitID INTEGER, position INTEGER, itemID INTEGER,
                 chargeID INTEGER, state INTEGER, dummySlot INTEGER);
             INSERT INTO modules VALUES
                 (1,0,499,210,1,NULL), (1,1,499,210,1,NULL),
                 (1,2,499,210,1,NULL), (1,3,499,210,1,NULL),
                 (1,4,439,NULL,1,NULL), (1,5,399,NULL,1,NULL),
                 (1,6,1195,NULL,0,NULL), (1,7,377,NULL,0,NULL),
                 (1,8,12274,NULL,0,NULL), (1,9,2046,NULL,0,NULL);",
        )
        .unwrap();
        assert!(has_saved_crystal_module_layout(&db, 1, true).unwrap());
        assert!(!has_saved_crystal_module_layout(&db, 1, false).unwrap());

        db.execute_batch(
            "INSERT INTO modules VALUES (1,10,NULL,NULL,0,4),
                (1,11,NULL,NULL,0,4), (1,12,NULL,NULL,0,4);",
        )
        .unwrap();
        assert!(has_saved_crystal_module_layout(&db, 1, true).unwrap());
        assert!(has_saved_crystal_module_layout(&db, 1, false).unwrap());

        db.execute("UPDATE modules SET chargeID=211 WHERE position=0", [])
            .unwrap();
        assert!(!has_saved_crystal_module_layout(&db, 1, true).unwrap());
    }

    #[test]
    fn saved_pilot_selection_revision_binds_id_and_committed_training() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE characters (ID INTEGER PRIMARY KEY, name TEXT);
             CREATE TABLE characterSkills (characterID INTEGER, itemID INTEGER,
                 level INTEGER, modified TEXT);
             CREATE TABLE ssoCharacterMap (characterID INTEGER);
             CREATE TABLE charImplants (charID INTEGER);
             INSERT INTO characters VALUES (1,'Same name'), (2,'Same name');
             INSERT INTO characterSkills VALUES (1,3319,3,'original'), (2,3319,3,'original');",
        )
        .unwrap();
        let revision = |id| character_selection_revision(&db, id).unwrap();
        let original = revision(1);
        let other = revision(2);
        assert_ne!(original, other);

        db.execute(
            "UPDATE characterSkills SET modified='retrained' WHERE characterID=1",
            [],
        )
        .unwrap();
        assert_ne!(revision(1), original);
        assert_eq!(revision(2), other);

        let retrained = revision(1);
        db.execute("INSERT INTO ssoCharacterMap VALUES (1)", [])
            .unwrap();
        assert_ne!(revision(1), retrained);
        assert_eq!(revision(2), other);
    }

    #[test]
    fn replacement_history_ignores_only_modified_and_preserves_raw_receipt_identity() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE modules (ID INTEGER, chargeID INTEGER, modified TEXT, notes TEXT);
            INSERT INTO modules VALUES (1,210,'original',NULL)",
        )
        .unwrap();
        let revisions =
            || revision_rows(&db, 1, &["SELECT * FROM modules WHERE ID=?1"], true).unwrap();
        let (raw, original) = revisions();
        db.execute("UPDATE modules SET modified='human undo'", [])
            .unwrap();
        let (edited, history) = revisions();
        assert_ne!(raw, edited);
        assert_eq!(original, history);
        db.execute("UPDATE modules SET chargeID=211", []).unwrap();
        assert_ne!(original, revisions().1);
        db.execute("UPDATE modules SET chargeID=210,notes=''", [])
            .unwrap();
        assert_ne!(original, revisions().1);
    }

    #[test]
    #[ignore = "requires the generated disposable Pyfa profile"]
    fn oversized_saved_names_return_resource_limit() {
        let source = PathBuf::from(
            std::env::var_os("RUFA_PYFA_DISPOSABLE_PROFILE")
                .expect("set RUFA_PYFA_DISPOSABLE_PROFILE to the generated profile"),
        );
        let directory = std::env::temp_dir().join(format!(
            "rufa-name-limit-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let database = directory.join("saveddata.db");
        fs::copy(source.join("saveddata.db"), &database).unwrap();
        let db = Connection::open(&database).unwrap();
        let storage = ProfileStorage::open(&directory).unwrap();
        let oversized = "é".repeat(MAX_NAME_BYTES as usize / 2 + 1);
        db.execute("UPDATE fits SET name=?1 WHERE ID=1", [&oversized])
            .unwrap();
        let error = storage.capture(1).err().unwrap();
        assert_eq!(
            (error.code, error.field.as_str()),
            ("resource_limit", "fit.name")
        );
        db.execute("UPDATE fits SET name='Test fit' WHERE ID=1", [])
            .unwrap();
        db.execute("UPDATE characters SET name=?1 WHERE ID=2", [&oversized])
            .unwrap();
        let error = storage.capture(1).err().unwrap();
        assert_eq!(
            (error.code, error.field.as_str()),
            ("resource_limit", "pilot.name")
        );
        drop(db);
        fs::remove_file(database).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}
