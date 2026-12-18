//! Create a new Caracal with the guarded defaults of a fresh Pyfa session.
use std::collections::BTreeMap;

use super::{
    BackupGuard, Connection, CoordinatedOfflineProfile, Issue, OfflineSaveReceipt, PersistedFit,
    SystemTime, UNIX_EPOCH, acquire_lease, begin_error, check_cancel, check_commit, check_schema,
    content_hash, launcher_copy, lookup_receipt, metadata, params, pilot_raw_revision, problem,
    pyfa_modified_now, recovery_graph, saved_fit, saved_revisions, storage_error,
    validate_operation_id, validate_save_title, write_connection,
};
use crate::{
    Fit, Pilot,
    preview::{
        model::SETTINGS,
        profile_settings::ProfileSettings,
        profiles::{Attachment, saved_pilot_revision},
    },
    refine_cargo::MAX_CARGO_STACKS,
    refine_data::{CARACAL, CARACAL_HIGH_SLOTS, MJOLNIR_ROCKET, ROCKET_LAUNCHER_I},
};
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

const EMPTY_RACKS: [i64; 17] = [1, 1, 1, 1, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 4, 4, 4];

#[derive(Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct NewFitDefaults {
    pub pilot_id: u64,
    pub pilot_name: &'static str,
    pub pilot_revision: String,
    pub settings_revision: String,
    pub security: &'static str,
    pub implant_source: &'static str,
    pub incoming_damage_weights: [f64; 4],
    pub target_profile: Option<()>,
    pub booster: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, schemars::JsonSchema)]
pub struct NewFitAttestation {
    pub sha256: String,
    pub pilot_id: u64,
    pub pilot_revision: String,
    pub settings_revision: String,
}

#[derive(Serialize)]
pub(in crate::preview) struct NewFitCommand {
    pub operation_id: String,
    pub profile_generation: String,
    pub workspace: u64,
    pub revision: u64,
    pub pilot_id: u64,
    pub expected_pilot_revision: String,
    pub expected_settings_revision: String,
    pub title: String,
    pub open_after_save: bool,
    // Bare create requests must retain their original receipt hashes across upgrades.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imported: Option<NewCaracal>,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
struct Launcher {
    state: i64,
    charge: Option<u32>,
}

#[derive(Default, Eq, PartialEq, Serialize)]
pub(in crate::preview) struct NewCaracal {
    high: [Option<Launcher>; CARACAL_HIGH_SLOTS as usize],
    rockets: Vec<u32>,
    notes: Option<String>,
}

impl NewCaracal {
    pub(in crate::preview) fn from_fit(fit: &Fit, notes: Option<&str>) -> Result<Self, Issue> {
        let unsupported = || {
            problem(
                "unsupported_save",
                "revision",
                "Use a Caracal with up to five positioned Rocket Launcher I, optional Mjolnir Rocket charges and only Mjolnir Rocket cargo. Use active, online or offline launchers.",
            )
        };
        crate::refine_fitted_ammunition::check_caracal(fit, false).map_err(|_| unsupported())?;
        if fit.cargo.len() > MAX_CARGO_STACKS {
            return Err(problem(
                "unsupported_save",
                "fit.cargo",
                format!("Use at most {MAX_CARGO_STACKS} cargo stacks."),
            ));
        }
        if notes.is_some_and(|text| {
            text.contains('\0') || text.len() > super::super::MAX_NOTE_BYTES as usize
        }) {
            return Err(problem(
                "unsupported_save",
                "fit.notes",
                "Use a description without NUL characters and within the saved note limit.",
            ));
        }
        let mut high = [None; CARACAL_HIGH_SLOTS as usize];
        for module in &fit.modules {
            let index = module.slot_index.ok_or_else(unsupported)? as usize;
            high[index] = Some(Launcher {
                state: launcher_copy::stored_launcher_state(module.state)
                    .ok_or_else(unsupported)?,
                charge: module.charge_type_id,
            });
        }
        Ok(Self {
            high,
            rockets: fit.cargo.iter().map(|stack| stack.quantity).collect(),
            notes: notes.map(str::to_owned),
        })
    }
}

fn settings_revision(settings: &ProfileSettings) -> Result<String, Issue> {
    Ok(format!("{:x}", content_hash(settings, "profile.settings")?))
}

pub(super) fn read_pilot(db: &Connection) -> Result<(u64, String), Issue> {
    let mut query = db
        .prepare(
            "SELECT ID, defaultLevel, alphaCloneID,
                    ownerID IS NOT NULL OR EXISTS(SELECT 1 FROM charImplants WHERE charID=characters.ID)
                    OR EXISTS(SELECT 1 FROM ssoCharacterMap WHERE characterID=characters.ID)
             FROM characters WHERE name='All 5' COLLATE BINARY LIMIT 2",
        )
        .map_err(storage_error)?;
    let mut rows = query.query([]).map_err(storage_error)?;
    let invalid_pilot = || {
        problem(
            "unsupported_pilot",
            "pilot_id",
            "Use the single local built-in All 5 pilot with stock skill levels and no implants.",
        )
    };
    let row = rows
        .next()
        .map_err(storage_error)?
        .ok_or_else(invalid_pilot)?;
    let id: i64 = row.get(0).map_err(storage_error)?;
    if id <= 0
        || row.get::<_, Option<i64>>(1).map_err(storage_error)? != Some(5)
        || row
            .get::<_, Option<i64>>(2)
            .map_err(storage_error)?
            .is_some()
        || row.get::<_, bool>(3).map_err(storage_error)?
        || rows.next().map_err(storage_error)?.is_some()
    {
        return Err(invalid_pilot());
    }
    let mut skill_levels = BTreeMap::new();
    let mut canonical_skills = true;
    // Pyfa normalizes corrupted preset levels on access. Refuse this input so
    // stock can reopen the new fit without repairing its guarded pilot rows.
    super::super::visit_pilot_skills(db, id, None, |type_id, level| {
        canonical_skills &= level == Some(5);
        skill_levels.insert(type_id, 5);
    })?;
    if !canonical_skills {
        return Err(invalid_pilot());
    }
    let pilot = Pilot {
        default_skill_level: 5,
        skill_levels,
    };
    let raw = pilot_raw_revision(db, id)?;
    Ok((
        id as u64,
        saved_pilot_revision(id as u64, "All 5", &pilot, &raw)?,
    ))
}

pub(in crate::preview) fn read_new_fit_defaults(
    attachment: &Attachment,
    preference_files: &BTreeMap<String, Option<String>>,
) -> Result<NewFitDefaults, Issue> {
    let directory = attachment.directory_checked()?;
    let before = ProfileSettings::read_new_fit_defaults(directory)?;
    let (pilot_id, pilot_revision) = attachment.read_snapshot(read_pilot)?;
    let after = ProfileSettings::read_new_fit_defaults(directory)?;
    attachment.directory_checked()?;
    if before != after
        || before
            .files
            .iter()
            .any(|(name, hash)| preference_files.get(name) != Some(hash))
    {
        return Err(Issue::new(
            "profile_busy",
            "profile.settings",
            "The profile settings changed while reading the new-fit defaults. Retry.",
            true,
        ));
    }
    Ok(NewFitDefaults {
        pilot_id,
        pilot_name: "All 5",
        pilot_revision,
        settings_revision: settings_revision(&before)?,
        security: SETTINGS.security,
        implant_source: SETTINGS.implant_source,
        incoming_damage_weights: SETTINGS.incoming_damage_weights,
        target_profile: None,
        booster: false,
    })
}

pub(super) fn read_written(db: &Connection, fit_id: i64) -> Result<PersistedFit, Issue> {
    let fit =
        super::super::read_versioned_fit(db, fit_id, super::super::FitRead::CombatProfiles, false)?;
    metadata::check_independent_local_fit(db, fit_id)?;
    let stock_root: bool = db
        .query_row(
            "SELECT shipID=?2 AND ownerID IS NULL AND systemSecurity IS NULL
                AND builtinDamagePatternID IS NULL AND implantLocation=1 AND ignoreRestrictions=0
         FROM fits WHERE ID=?1",
            params![fit_id, CARACAL],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    let mut query = db
        .prepare(
            "SELECT position, coalesce(dummySlot,3) FROM modules WHERE fitID=?1
         AND ((itemID IS NULL AND state=0 AND chargeID IS NULL)
           OR (itemID=?2 AND dummySlot IS NULL)) ORDER BY position LIMIT 18",
        )
        .map_err(storage_error)?;
    let slots = query
        .query_map(params![fit_id, ROCKET_LAUNCHER_I], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(storage_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage_error)?;
    if !stock_root
        || fit.notes.is_err()
        || slots.into_iter().ne(EMPTY_RACKS
            .into_iter()
            .enumerate()
            .map(|(position, rack)| (position as i64, rack)))
    {
        return Err(problem(
            "saved_revision_changed",
            "fit",
            "The new Caracal differs from the supported stock rack layout or defaults.",
        ));
    }
    Ok(fit)
}

impl CoordinatedOfflineProfile {
    pub(in crate::preview) fn create_new_fit(
        &self,
        command: &NewFitCommand,
        cancellation: &CancellationToken,
    ) -> Result<OfflineSaveReceipt, Issue> {
        validate_operation_id(&command.operation_id)?;
        validate_save_title(&command.title)?;
        let request_hash = format!(
            "{:x}",
            content_hash(&("create_new", CARACAL, command), "save")?
        );
        check_cancel(cancellation)?;
        let profile = self.storage.directory();
        let _lease = acquire_lease(profile)?;
        self.check_identity()?;
        if command.profile_generation != self.generation {
            return Err(problem(
                "profile_changed",
                "profile_generation",
                "The request refers to a different profile generation.",
            ));
        }
        let (mut db, backup_source) = write_connection(profile)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(begin_error)?;
        check_schema(&tx)?;
        check_cancel(cancellation)?;
        let key = format!("rufa.operation.v1/{}", command.operation_id);
        if let Some(receipt) = lookup_receipt(&tx, &key)? {
            if receipt.operation_id == command.operation_id
                && receipt.profile_generation == self.generation
                && receipt.request_hash == request_hash
                && receipt.new_fit.is_some()
            {
                return Ok(receipt);
            }
            return Err(problem(
                "operation_id_conflict",
                "operation_id",
                "Use a new operation ID for changed save inputs.",
            ));
        }
        let settings = ProfileSettings::read(profile)?;
        if settings_revision(&settings)? != command.expected_settings_revision {
            return Err(problem(
                "settings_conflict",
                "expected_settings_revision",
                "The persisted new-fit settings changed.",
            ));
        }
        if ProfileSettings::read_new_fit_defaults(profile)? != settings {
            return Err(problem(
                "settings_conflict",
                "expected_settings_revision",
                "The persisted new-fit settings changed.",
            ));
        }
        let (pilot_id, pilot_revision) = read_pilot(&tx).map_err(|issue| {
            if issue.code == "unsupported_pilot" {
                problem("pilot_conflict", "expected_pilot_revision", issue.detail)
            } else {
                issue
            }
        })?;
        if pilot_id != command.pilot_id || pilot_revision != command.expected_pilot_revision {
            return Err(problem(
                "pilot_conflict",
                "expected_pilot_revision",
                "The persisted All 5 pilot changed.",
            ));
        }
        saved_fit::reject_standalone_triggers(&tx, "unsupported_save")?;
        let empty = NewCaracal::default();
        let layout = command.imported.as_ref().unwrap_or(&empty);
        if command.imported.is_some() {
            launcher_copy::check_launcher_tables(&tx)?;
            launcher_copy::reject_cargo_triggers(&tx, "unsupported_save")?;
        }

        let (backup_id, _, mut backup) = self.prepare_backup(
            &backup_source,
            BackupGuard::NewFit {
                pilot_id,
                pilot_revision: &pilot_revision,
            },
            &settings,
            cancellation,
        )?;
        let sha256 = backup
            .sha256(super::BACKUP_LIMIT_BYTES as u64)
            .map_err(super::backup_error)?;
        check_cancel(cancellation)?;
        let before = tx.total_changes();
        let fit_id = insert_stock_fit(&tx, &command.title, pilot_id, layout)?;
        let written = read_written(&tx, fit_id)?;
        let saved_fit_id = u64::try_from(fit_id).map_err(storage_error)?;
        let (saved_revision, observed_pilot) = saved_revisions(saved_fit_id, &written, &settings)?;
        if written.title != command.title
            || written.pilot_id != pilot_id
            || observed_pilot != pilot_revision
            || NewCaracal::from_fit(
                &written.fit,
                written.notes.as_ref().map_err(Clone::clone)?.as_deref(),
            )? != *layout
        {
            return Err(problem(
                "save_failed",
                "fit",
                "The saved fit does not match the candidate and pilot.",
            ));
        }
        let receipt = OfflineSaveReceipt {
            operation_id: command.operation_id.clone(),
            profile_generation: self.generation.clone(),
            request_hash,
            saved_fit_id,
            saved_revision,
            backup_id,
            backup_attestation: None,
            new_fit: Some(NewFitAttestation {
                sha256,
                pilot_id,
                pilot_revision,
                settings_revision: command.expected_settings_revision.clone(),
            }),
            open_after_save: command.open_after_save,
            replacement: None,
            renamed: None,
            notes_edited: false,
            copied_from: None,
            deleted: None,
            undo_revisions: None,
            history_step: None,
            recovered_from: None,
        };
        self.stage_fit_receipt(&tx, &key, &receipt, &settings, cancellation)?;
        if tx.total_changes() - before != (EMPTY_RACKS.len() + 2 + layout.rockets.len()) as u64 {
            return Err(problem(
                "save_failed",
                "fit",
                "Creating the fit changed unexpected profile rows.",
            ));
        }
        let (tx, backup) = recovery_graph::publish_backup(tx, Some(backup), cancellation)?;
        recovery_graph::finish_backup(backup, check_commit(tx.commit(), &db))?;
        Ok(receipt)
    }
}

fn insert_stock_fit(
    tx: &Connection,
    title: &str,
    pilot_id: u64,
    layout: &NewCaracal,
) -> Result<i64, Issue> {
    let pilot_id = i64::try_from(pilot_id).map_err(storage_error)?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(storage_error)?
        .as_secs_f64();
    let created = pyfa_modified_now(tx)?;
    tx.execute(
        "INSERT OR ABORT INTO fits (shipID, name, timestamp, characterID, booster, implantLocation,
           ignoreRestrictions, created, modified, notes) VALUES (?1, ?2, ?3, ?4, 0, 1, 0, ?5, ?5, ?6)",
        params![CARACAL, title, timestamp, pilot_id, created, layout.notes],
    )
    .map_err(storage_error)?;
    let id = tx.last_insert_rowid();
    let mut insert = tx
        .prepare(
            "INSERT OR ABORT INTO modules (fitID,dummySlot,itemID,chargeID,state,projected,position,created)
             VALUES (?1,?2,?3,?4,?5,0,?6,?7)",
        )
        .map_err(storage_error)?;
    let mut high = layout.high.iter();
    for (position, rack) in EMPTY_RACKS.into_iter().enumerate() {
        let launcher = if rack == 3 {
            high.next().copied().flatten()
        } else {
            None
        };
        let (dummy, item, charge, state) = match launcher {
            Some(row) => (None, Some(ROCKET_LAUNCHER_I), row.charge, row.state),
            None => (Some(rack), None, None, 0),
        };
        insert
            .execute(params![
                id,
                dummy,
                item,
                charge,
                state,
                position as i64,
                created
            ])
            .map_err(storage_error)?;
    }
    if !layout.rockets.is_empty() {
        let mut cargo = tx
            .prepare(
                "INSERT OR ABORT INTO cargo (fitID,itemID,amount,created) VALUES (?1,?2,?3,?4)",
            )
            .map_err(storage_error)?;
        for amount in &layout.rockets {
            cargo
                .execute(params![id, MJOLNIR_ROCKET, amount, created])
                .map_err(storage_error)?;
        }
    }
    Ok(id)
}
