//! Launcher copies and saved-fit operations that preserve ordered cargo.
use super::{
    BackupGuard, Connection, CoordinatedOfflineProfile, Fit, Issue, ManagedBackup,
    OfflineSaveCommand, OfflineSaveReceipt, PersistedFit, check_cancel, check_kestrel_save_pilot,
    combat_profile_import::{RECEIPT_SCHEMA, check_table},
    content_hash, metadata, params, problem,
    recovery_graph::KESTREL_MODULE_ROWS,
    saved_fit, saved_revisions, storage_error, verify_candidate,
};
use crate::{
    ModuleState, Slot, TypeId,
    preview::{
        profile_settings::ProfileSettings,
        profiles::{CARACAL_HIGH_ORDER, MAX_CARGO_EDITS, SavedCargoEdit},
    },
    refine_data::{CARACAL, KESTREL, ROCKET_LAUNCHER_I},
    refine_fitted_ammunition,
};
use tokio_util::sync::CancellationToken;

pub(super) const CARACAL_MODULE_ROWS: usize = 17;

// Check every table reconstructed from explicit columns. A profile extension
// must not disappear from an otherwise verified Kestrel copy.
pub(super) const FITS: &str = "CREATE TABLE fits (
    ID INTEGER NOT NULL, ownerID INTEGER, shipID INTEGER NOT NULL, name VARCHAR NOT NULL,
    timestamp INTEGER NOT NULL, characterID INTEGER, damagePatternID INTEGER,
    builtinDamagePatternID INTEGER, booster BOOLEAN NOT NULL, targetResistsID INTEGER,
    builtinTargetResistsID INTEGER, modeID INTEGER, implantLocation INTEGER NOT NULL,
    notes VARCHAR, ignoreRestrictions BOOLEAN, created DATETIME, modified DATETIME,
    systemSecurity INTEGER, pilotSecurity FLOAT, PRIMARY KEY (ID),
    FOREIGN KEY(ownerID) REFERENCES users (ID), FOREIGN KEY(characterID) REFERENCES characters (ID),
    FOREIGN KEY(damagePatternID) REFERENCES damagePatterns (ID),
    FOREIGN KEY(targetResistsID) REFERENCES targetResists (ID))";
const MODULES: &str = "CREATE TABLE modules (
    ID INTEGER NOT NULL, fitID INTEGER NOT NULL, itemID INTEGER, baseItemID INTEGER,
    mutaplasmidID INTEGER, dummySlot INTEGER, chargeID INTEGER, state INTEGER CHECK (state >= -1)
    CHECK (state <= 2), projected BOOLEAN NOT NULL, position INTEGER, created DATETIME,
    modified DATETIME, spoolType INTEGER, spoolAmount FLOAT, projectionRange FLOAT,
    PRIMARY KEY (ID), CHECK ((dummySlot = NULL OR itemID = NULL) AND dummySlot != itemID),
    FOREIGN KEY(fitID) REFERENCES fits (ID))";
const CARGO: &str = "CREATE TABLE cargo (
    ID INTEGER NOT NULL, fitID INTEGER NOT NULL, itemID INTEGER NOT NULL,
    amount INTEGER NOT NULL, created DATETIME, modified DATETIME,
    PRIMARY KEY (ID), FOREIGN KEY(fitID) REFERENCES fits (ID))";

pub(super) fn has_cargo(db: &Connection, id: i64) -> Result<bool, Issue> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM cargo WHERE fitID=?1)",
        [id],
        |row| row.get(0),
    )
    .map_err(storage_error)
}

/// Metadata edits and duplication preserve loose missiles and include them in the fit revision.
pub(super) fn read_browser_fit(db: &Connection, id: i64) -> Result<PersistedFit, Issue> {
    if has_cargo(db, id)? {
        read(db, id, KESTREL)
    } else {
        super::read_fit_with_revisions(db, id)
    }
}

pub(super) fn check_launcher_tables(db: &Connection) -> Result<(), Issue> {
    for (name, schema) in [
        ("fits", FITS),
        ("modules", MODULES),
        ("cargo", CARGO),
        ("miscdata", RECEIPT_SCHEMA),
    ] {
        check_table(db, name, schema, "unsupported_save")?;
    }
    Ok(())
}

pub(super) fn read(db: &Connection, id: i64, hull: TypeId) -> Result<PersistedFit, Issue> {
    use super::super::FitRead;
    let (scope, count, name) = match hull {
        CARACAL => (FitRead::CaracalCopy, CARACAL_MODULE_ROWS, "Caracal"),
        KESTREL => {
            check_launcher_tables(db)?;
            (FitRead::KestrelWithCargo, KESTREL_MODULE_ROWS, "Kestrel")
        }
        _ => {
            return Err(problem(
                "unsupported_save",
                "candidate",
                "Unsupported launcher copy.",
            ));
        }
    };
    read_layout(db, id, scope, hull, count, name)
}

// Deletion and restoration preserve both the high-security layout and Pyfa's
// new-fit defaults. Named copies have a narrower write contract.
pub(super) fn read_saved_caracal(db: &Connection, id: i64) -> Result<PersistedFit, Issue> {
    check_launcher_tables(db)?;
    read_layout(
        db,
        id,
        super::super::FitRead::CombatProfiles,
        CARACAL,
        CARACAL_MODULE_ROWS,
        "Caracal",
    )
}

fn read_layout(
    db: &Connection,
    id: i64,
    scope: super::super::FitRead<'_>,
    hull: TypeId,
    count: usize,
    name: &str,
) -> Result<PersistedFit, Issue> {
    let loaded = super::super::read_versioned_fit(db, id, scope, false)?;
    if loaded.fit.ship_type_id != hull {
        return Err(problem(
            "source_conflict",
            "source_fit_id",
            format!("The committed source is no longer a {name}."),
        ));
    }
    metadata::check_independent_local_fit(db, id)?;
    let complete: bool = db
        .query_row(
            "SELECT count(*)=?2 AND count(DISTINCT position)=?2
                    AND min(position)=0 AND max(position)=?2-1 FROM modules WHERE fitID=?1",
            params![id, count as i64],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    if !complete {
        return Err(problem(
            "unsupported_save",
            "fit.modules",
            format!(
                "The committed {name} must have all {count} positioned module and empty-slot rows."
            ),
        ));
    }
    Ok(loaded)
}

struct SlotEdit {
    position: u8,
    launcher: TypeId,
    charge: Option<TypeId>,
    state: i64,
}

pub(super) fn check_cargo_edits(
    edits: &[SavedCargoEdit],
    hull: TypeId,
    other_scope: bool,
) -> Result<(), Issue> {
    if edits.len() > MAX_CARGO_EDITS {
        return Err(problem(
            "resource_limit",
            "candidate.cargo",
            format!(
                "Save supports up to {MAX_CARGO_EDITS} cargo changes since capture. Recapture the Kestrel and apply the desired changes."
            ),
        ));
    }
    if other_scope
        || hull != KESTREL
        || edits
            .iter()
            .any(|edit| !crate::refine_data::SAVED_LIGHT_MISSILES.contains(&edit.type_id))
    {
        return Err(problem(
            "unsupported_save",
            "candidate.cargo",
            "Edit only Scourge and Inferno Light Missile stacks on an ordinary offline Kestrel copy.",
        ));
    }
    Ok(())
}

fn kestrel_charges(
    loaded: &PersistedFit,
    candidate: &Fit,
    cargo_edited: bool,
) -> Result<Vec<SlotEdit>, Issue> {
    check_kestrel_save_pilot(loaded)?;
    // The separately replayed cargo changes must match the complete saved hold on readback.
    let mut edited;
    let source = if cargo_edited {
        edited = loaded.fit.clone();
        edited.cargo.clone_from(&candidate.cargo);
        if content_hash(&edited, "candidate")? == content_hash(candidate, "candidate")? {
            return Ok(Vec::new());
        }
        &edited
    } else {
        &loaded.fit
    };
    let (_, after) = verify_candidate(source, candidate, false)?;
    let (position, _, _) = loaded.module_positions.export_order(Slot::High, 0);
    Ok(vec![SlotEdit {
        position,
        launcher: 499,
        charge: Some(after),
        state: 1,
    }])
}

pub(super) fn stored_launcher_state(state: Option<ModuleState>) -> Option<i64> {
    match state {
        Some(ModuleState::Offline) => Some(-1),
        Some(ModuleState::Online) => Some(0),
        Some(ModuleState::Active) => Some(1),
        _ => None,
    }
}

fn charge_and_states(
    loaded: &PersistedFit,
    candidate: &Fit,
    order: &[u8; 5],
) -> Result<Vec<SlotEdit>, Issue> {
    let invalid = || {
        problem(
            "unsupported_save",
            "candidate",
            "Keep the committed Caracal's launchers and cargo. Change high-slot order, launcher charges or ordinary states.",
        )
    };
    let mut expected = loaded.fit.clone();
    let mut edits = Vec::new();
    if expected.modules.len() != candidate.modules.len() {
        return Err(invalid());
    }
    for module in &mut expected.modules {
        let old = module.slot_index.ok_or_else(invalid)?;
        let destination = order
            .iter()
            .position(|&source| u32::from(source) == old)
            .ok_or_else(invalid)?;
        module.slot_index = Some(destination as u32);
    }
    expected.modules.sort_by_key(|module| module.slot_index);
    for (source, proposed) in expected.modules.iter_mut().zip(&candidate.modules) {
        if proposed.slot_index != source.slot_index || proposed.type_id != source.type_id {
            return Err(invalid());
        }
        if proposed.charge_type_id == source.charge_type_id && proposed.state == source.state {
            continue;
        }
        let index = source.slot_index.ok_or_else(invalid)?;
        let (position, _, _) = loaded.module_positions.export_order(Slot::High, index);
        let state = stored_launcher_state(proposed.state).ok_or_else(invalid)?;
        edits.push(SlotEdit {
            position,
            launcher: ROCKET_LAUNCHER_I,
            charge: proposed.charge_type_id,
            state,
        });
        source.charge_type_id = proposed.charge_type_id;
        source.state = proposed.state;
    }
    if content_hash(&expected, "candidate")? != content_hash(candidate, "candidate")? {
        return Err(invalid());
    }
    Ok(edits)
}

fn move_rows(
    tx: &Connection,
    loaded: &PersistedFit,
    saved: i64,
    order: &[u8; 5],
    modified: &str,
) -> Result<usize, Issue> {
    if order == &CARACAL_HIGH_ORDER {
        return Ok(0);
    }
    let positions = CARACAL_HIGH_ORDER.map(|slot| {
        loaded
            .module_positions
            .export_order(Slot::High, u32::from(slot))
            .0
    });
    let origin = order.map(|slot| positions[slot as usize]);
    let changed = tx
        .execute(
            "WITH high_moves (src,dst) AS (VALUES (?1,?2),(?3,?4),(?5,?6),(?7,?8),(?9,?10))
         UPDATE OR ABORT modules
         SET position=(SELECT dst FROM high_moves WHERE src=modules.position), modified=?11
         WHERE fitID=?12 AND position IN (SELECT src FROM high_moves WHERE src<>dst)",
            params![
                origin[0],
                positions[0],
                origin[1],
                positions[1],
                origin[2],
                positions[2],
                origin[3],
                positions[3],
                origin[4],
                positions[4],
                modified,
                saved
            ],
        )
        .map_err(storage_error)?;
    if changed
        != origin
            .iter()
            .zip(positions)
            .filter(|(from, to)| **from != *to)
            .count()
    {
        return Err(problem(
            "save_failed",
            "fit.modules",
            "The copy did not retain every moved module and empty-slot row.",
        ));
    }
    Ok(changed)
}

pub(super) fn reject_cargo_triggers(tx: &Connection, code: &'static str) -> Result<(), Issue> {
    let cargo_trigger: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='trigger' AND tbl_name='cargo' COLLATE NOCASE)",
        [], |row| row.get(0),
    ).map_err(storage_error)?;
    if cargo_trigger {
        return Err(problem(
            code,
            "profile.schema",
            "A trigger on cargo can change other profile data.",
        ));
    }
    Ok(())
}

pub(super) fn insert_cargo(
    tx: &Connection,
    source: i64,
    saved: i64,
    created: &str,
    expected: usize,
) -> Result<(), Issue> {
    let cargo = tx
        .execute(
            "INSERT OR ABORT INTO cargo (fitID,itemID,amount,created,modified)
             SELECT ?1,itemID,amount,?2,NULL FROM cargo WHERE fitID=?3 ORDER BY ID",
            params![saved, created, source],
        )
        .map_err(storage_error)?;
    if cargo != expected {
        return Err(problem(
            "source_conflict",
            "fit.cargo",
            "The source cargo changed during copy.",
        ));
    }
    Ok(())
}

/// Pyfa removes or changes the first matching stack. Apply edits to the
/// copied rows so later duplicates keep their own IDs and timestamps.
fn edit_cargo(
    tx: &Connection,
    saved: i64,
    copied: usize,
    edits: &[SavedCargoEdit],
    modified: &str,
    cancellation: &CancellationToken,
) -> Result<(), Issue> {
    if edits.is_empty() {
        return Ok(());
    }
    // Read the new IDs once, then use primary keys even without a fitID
    // index. One extra row detects orphaned cargo at the newly allocated ID.
    let mut stacks = tx
        .prepare("SELECT ID,itemID FROM cargo WHERE fitID=?1 ORDER BY ID LIMIT ?2")
        .and_then(|mut query| {
            query
                .query_map([saved, copied as i64 + 1], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, TypeId>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(storage_error)?;
    if stacks.len() != copied {
        return Err(problem(
            "save_failed",
            "candidate.cargo",
            "The new fit ID already owns cargo rows. The copy was rolled back.",
        ));
    }
    for edit in edits {
        check_cancel(cancellation)?;
        let index = stacks.iter().position(|&(_, item)| item == edit.type_id);
        let rows = match (index, edit.before, edit.after) {
            (None, None, Some(amount)) => {
                let count = tx
                    .execute(
                        "INSERT OR ABORT INTO cargo (fitID,itemID,amount,created,modified)
                     VALUES (?1,?2,?3,?4,NULL)",
                        params![saved, edit.type_id, amount, modified],
                    )
                    .map_err(storage_error)?;
                stacks.push((tx.last_insert_rowid(), edit.type_id));
                count
            }
            (Some(i), Some(before), Some(after)) => tx
                .execute(
                    "UPDATE OR ABORT cargo SET amount=?4,modified=?5
                 WHERE ID=?1 AND fitID=?2 AND amount=?3",
                    params![stacks[i].0, saved, before, after, modified],
                )
                .map_err(storage_error)?,
            (Some(i), Some(before), None) => tx
                .execute(
                    "DELETE FROM cargo WHERE ID=?1 AND fitID=?2 AND amount=?3",
                    params![stacks.remove(i).0, saved, before],
                )
                .map_err(storage_error)?,
            _ => 0,
        };
        if rows != 1 {
            return Err(problem(
                "save_failed",
                "candidate.cargo",
                "The copied stack did not match the captured edit.",
            ));
        }
    }
    Ok(())
}

impl CoordinatedOfflineProfile {
    pub(super) fn stage_launcher_copy(
        &self,
        tx: &Connection,
        command: &OfflineSaveCommand,
        source_id: i64,
        (key, request_hash): (&str, String),
        cargo_edits: &[SavedCargoEdit],
        cancellation: &CancellationToken,
    ) -> Result<(OfflineSaveReceipt, ManagedBackup), Issue> {
        let settings = ProfileSettings::read(self.storage.directory())?;
        let hull = command.candidate.ship_type_id;
        let loaded = read(tx, source_id, hull)?;
        let (fit_revision, pilot_revision) =
            saved_revisions(command.source_fit_id, &loaded, &settings)?;
        if pilot_revision != command.expected_pilot_revision {
            return Err(problem(
                "pilot_conflict",
                "expected_pilot_revision",
                "The persisted pilot revision changed.",
            ));
        }
        if fit_revision != command.expected_source_revision {
            return Err(problem(
                "source_conflict",
                "expected_source_revision",
                "The persisted fit or settings revision changed.",
            ));
        }
        if loaded.notes.is_err() {
            return Err(problem(
                "unsupported_save",
                "fit.notes",
                "The committed notes cannot be copied within the supported saved-note scope.",
            ));
        }
        let order = command.caracal_high_order.as_ref();
        let (module_rows, edits) = match order {
            Some(order) => (
                CARACAL_MODULE_ROWS,
                charge_and_states(&loaded, &command.candidate, order)?,
            ),
            None => (
                KESTREL_MODULE_ROWS,
                kestrel_charges(&loaded, &command.candidate, !cargo_edits.is_empty())?,
            ),
        };
        saved_fit::reject_standalone_triggers(tx, "unsupported_save")?;
        reject_cargo_triggers(tx, "unsupported_save")?;
        let (backup_id, backup_attestation, backup) = self.prepare_backup(
            tx,
            BackupGuard::LauncherCopy {
                hull,
                source: source_id,
                fit_revision: &fit_revision,
                pilot_revision: &pilot_revision,
            },
            &settings,
            cancellation,
        )?;
        check_cancel(cancellation)?;

        let before = tx.total_changes();
        let saved = saved_fit::insert_copy(tx, source_id, &command.name, module_rows, None)?;
        let created = super::pyfa_modified_now(tx)?;
        let moved = match order {
            Some(order) => move_rows(tx, &loaded, saved, order, &created)?,
            None => 0,
        };
        let cargo = loaded.fit.cargo.len();
        insert_cargo(tx, source_id, saved, &created, cargo)?;
        edit_cargo(tx, saved, cargo, cargo_edits, &created, cancellation)?;
        for edit in &edits {
            check_cancel(cancellation)?;
            let changed = tx
                .execute(
                    "UPDATE OR ABORT modules SET chargeID=?1,state=?2,modified=?3
                 WHERE fitID=?4 AND position=?5 AND itemID=?6",
                    params![
                        edit.charge,
                        edit.state,
                        created,
                        saved,
                        edit.position,
                        edit.launcher
                    ],
                )
                .map_err(storage_error)?;
            if changed != 1 {
                return Err(problem(
                    "save_failed",
                    "fit.modules",
                    "Could not apply an edit to the copied physical slot.",
                ));
            }
        }

        let written = read(tx, saved, hull)?;
        let saved_fit_id = u64::try_from(saved).map_err(storage_error)?;
        let (saved_revision, written_pilot_revision) =
            saved_revisions(saved_fit_id, &written, &settings)?;
        if written.title != command.name
            || written_pilot_revision != pilot_revision
            || written.notes.as_ref().ok() != loaded.notes.as_ref().ok()
            || content_hash(&written.fit, "candidate")?
                != content_hash(&command.candidate, "candidate")?
        {
            return Err(problem(
                "save_failed",
                "candidate",
                "The copied fit differs from the candidate.",
            ));
        }
        let receipt = OfflineSaveReceipt {
            operation_id: command.operation_id.clone(),
            profile_generation: self.generation.clone(),
            request_hash,
            saved_fit_id,
            saved_revision,
            backup_id,
            backup_attestation,
            open_after_save: command.open_after_save,
            replacement: None,
            renamed: None,
            notes_edited: false,
            copied_from: Some(command.source_fit_id),
            deleted: None,
            undo_revisions: None,
            history_step: None,
            recovered_from: None,
            new_fit: None,
        };
        self.stage_fit_receipt(tx, key, &receipt, &settings, cancellation)?;
        let expected_changes = 2 + module_rows + moved + cargo + cargo_edits.len() + edits.len();
        if tx.total_changes().checked_sub(before) != Some(expected_changes as u64) {
            return Err(problem(
                "unexpected_fit_changes",
                "candidate",
                "The copy changed rows outside the new fit, its modules, cargo and receipt.",
            ));
        }
        Ok((receipt, backup))
    }
}

pub(super) fn check_caracal_candidate(command: &OfflineSaveCommand) -> Result<(), Issue> {
    refine_fitted_ammunition::check_caracal(&command.candidate, false).map_err(Issue::from)?;
    if command.caracal_high_order.is_none_or(|mut order| {
        order.sort_unstable();
        order != CARACAL_HIGH_ORDER
    }) {
        return Err(problem(
            "invalid_input",
            "candidate",
            "Use a Caracal revision that retains the committed high-slot order.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_pyfa_module_check_orders_require_both_state_bounds() {
        let schema = MODULES
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let bounds = "CHECK (state >= -1) CHECK (state <= 2)";
        for (checks, valid) in [
            (bounds, true),
            ("CHECK (state <= 2) CHECK (state >= -1)", true),
            ("CHECK (state <= 2) CHECK (state >= -2)", false),
            ("CHECK (state >= -1)", false),
        ] {
            let db = Connection::open_in_memory().unwrap();
            db.execute(&schema.replace(bounds, checks), []).unwrap();
            assert_eq!(
                check_table(&db, "modules", MODULES, "unsupported_save").is_ok(),
                valid,
                "{checks}"
            );
        }
    }
}
