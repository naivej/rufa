//! Check the supported saved pilot transition within the fit metadata transaction.
use super::{
    Connection, Issue, PersistedFit, ProfileSettings, params, problem, pyfa_modified_now,
    recovery_graph::KESTREL_MODULE_ROWS, storage_error,
};
use crate::{
    preview::{
        characters::CharacterPreset,
        model::SETTINGS,
        profile_settings::CaptureSettings,
        profile_storage::{
            character_selection_revision, read_character_header, read_fit_with_revisions,
            read_pilot_levels,
        },
    },
    refine_evaluation::check_saved_skill_comparison,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
pub struct OfflinePilotSelection {
    pub profile_generation: String,
    pub fit_id: u64,
    pub expected_source_revision: String,
    pub expected_pilot_revision: String,
    pub character_id: i64,
    /// The selection_revision from inspect_pyfa_character for character_id.
    pub expected_selection_revision: String,
    pub operation_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub struct SelectedPilot {
    pub character_id: i64,
    /// Version of the selected character's saved record and training.
    pub selection_revision: String,
}

pub(super) fn read_settings(directory: &Path) -> Result<ProfileSettings, Issue> {
    let settings = ProfileSettings::read_for_capture(directory, Some(CaptureSettings::Fit))?;
    if settings.factor_reload {
        return Err(problem(
            "unsupported_profile_settings",
            "profile.settings",
            "Turn off Factor Reload before assigning a saved pilot to this Kestrel.",
        ));
    }
    Ok(settings)
}

pub(super) fn read_fit(db: &Connection, id: i64) -> Result<PersistedFit, Issue> {
    let loaded = read_fit_with_revisions(db, id)?;
    check_scope(db, id, &loaded)?;
    Ok(loaded)
}

pub(super) fn check_scope(db: &Connection, id: i64, loaded: &PersistedFit) -> Result<(), Issue> {
    check_saved_skill_comparison(&loaded.fit, &SETTINGS.scenario(loaded.pilot.clone()))
        .map_err(Issue::from)?;
    let module_rows: i64 = db
        .query_row("SELECT count(*) FROM modules WHERE fitID=?1", [id], |row| {
            row.get(0)
        })
        .map_err(storage_error)?;
    if module_rows != KESTREL_MODULE_ROWS as i64 {
        return Err(problem(
            "unsupported_pilot_selection",
            "fit.modules",
            "The Kestrel must have all 13 ordered module and empty slot rows.",
        ));
    }
    Ok(())
}

impl SelectedPilot {
    pub(super) fn plan(
        db: &Connection,
        command: &OfflinePilotSelection,
        fit: &PersistedFit,
    ) -> Result<Self, Issue> {
        let id = command.character_id;
        if id <= 0 {
            return Err(problem(
                "invalid_character_id",
                "character_id",
                "Use a positive ID from browse_saved_characters.",
            ));
        }
        let selection_revision = character_selection_revision(db, id)?;
        if selection_revision != command.expected_selection_revision {
            return Err(problem(
                "pilot_conflict",
                "expected_selection_revision",
                "The selected pilot changed or is missing. Inspect this saved ID again before selecting it.",
            ));
        }
        let selected = Self {
            character_id: id,
            selection_revision,
        };
        if Some(fit.pilot_id) == u64::try_from(id).ok() {
            return Ok(selected);
        }
        let (name, default, alpha) = read_character_header(db, id)?;
        let blocked: bool = db
            .query_row(
                "SELECT ownerID IS NOT NULL
                        OR EXISTS(SELECT 1 FROM ssoCharacterMap WHERE characterID=?1)
                        OR EXISTS(SELECT 1 FROM charImplants WHERE charID=?1)
                 FROM characters WHERE ID=?1",
                [id],
                |row| row.get(0),
            )
            .map_err(storage_error)?;
        if blocked || alpha.is_some() || CharacterPreset::for_name(&name).is_some() {
            return Err(problem(
                "unsupported_pilot",
                "character_id",
                "Select a local, custom Omega pilot with no character implants or account association.",
            ));
        }
        let pilot = read_pilot_levels(db, id, default, None)?;
        check_saved_skill_comparison(&fit.fit, &SETTINGS.scenario(pilot)).map_err(|error| {
            let issue = Issue::from(error);
            problem("unsupported_pilot", "character_id", issue.detail)
        })?;
        Ok(selected)
    }

    pub(super) fn has_expected_revision(&self, db: &Connection) -> Result<bool, Issue> {
        Ok(character_selection_revision(db, self.character_id)? == self.selection_revision)
    }

    pub(super) fn matches(&self, db: &Connection, fit: &PersistedFit) -> Result<bool, Issue> {
        Ok(Some(fit.pilot_id) == u64::try_from(self.character_id).ok()
            && self.has_expected_revision(db)?)
    }

    pub(super) fn write(
        &self,
        db: &Connection,
        fit_id: i64,
        previous: i64,
    ) -> Result<usize, Issue> {
        db.execute(
            "UPDATE OR ABORT fits SET characterID=?1, modified=?2 WHERE ID=?3 AND characterID=?4",
            params![self.character_id, pyfa_modified_now(db)?, fit_id, previous],
        )
        .map_err(|error| super::metadata::write_error(error, "fit.pilot", "pilot selection"))
    }
}
