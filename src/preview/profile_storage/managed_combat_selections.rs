//! Validate saved combat profile choices in the fit metadata transaction.
use super::{Connection, Issue, PersistedFit, params, problem, pyfa_modified_now, storage_error};
use crate::{
    TargetProfile,
    preview::{
        combat_profiles::{
            CombatProfileRef, SavedCombatProfiles, builtin_incoming, builtin_target,
        },
        profile_storage::{
            FitRead, persisted_damage_weights, persisted_target_values, read_versioned_fit,
        },
    },
    refine_tank::damage_profile,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
pub struct OfflineCombatSelections {
    pub profile_generation: String,
    pub fit_id: u64,
    pub expected_source_revision: String,
    pub expected_pilot_revision: String,
    pub operation_id: String,
    /// Omit to keep the current selection. Built-in ID -1 selects Uniform.
    #[serde(default, deserialize_with = "selection")]
    #[schemars(with = "DamagePatternSelection")]
    pub incoming_damage_pattern: Option<DamagePatternSelection>,
    /// Omit to keep the current selection, or use source "clear" to select No Profile.
    #[serde(default, deserialize_with = "selection")]
    #[schemars(with = "TargetSelection")]
    pub target: Option<TargetSelection>,
}

fn selection<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum DamagePatternSelection {
    BuiltIn {
        id: i64,
    },
    Persisted {
        id: i64,
        expected_values: DamagePatternValues,
    },
}

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DamagePatternValues {
    pub incoming_damage_weights: [f64; 4],
}

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum TargetSelection {
    BuiltIn {
        id: i64,
    },
    Persisted {
        id: i64,
        expected_values: TargetValues,
    },
    Clear {},
}

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetValues {
    pub target: TargetProfile,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SelectionIds {
    persisted: Option<i64>,
    built_in: Option<i64>,
}

impl SelectionIds {
    fn new(reference: CombatProfileRef) -> Self {
        match reference {
            CombatProfileRef::BuiltIn(id) => Self {
                built_in: Some(id),
                ..Self::default()
            },
            CombatProfileRef::Persisted(id) => Self {
                persisted: Some(id),
                ..Self::default()
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FitSelectionIds {
    damage: SelectionIds,
    target: SelectionIds,
}

impl FitSelectionIds {
    fn read(db: &Connection, id: i64) -> Result<Self, Issue> {
        db.query_row(
            "SELECT damagePatternID, builtinDamagePatternID, targetResistsID, builtinTargetResistsID
             FROM fits WHERE ID=?1",
            [id],
            |row| {
                Ok(Self {
                    damage: SelectionIds {
                        persisted: row.get(0)?,
                        built_in: row.get(1)?,
                    },
                    target: SelectionIds {
                        persisted: row.get(2)?,
                        built_in: row.get(3)?,
                    },
                })
            },
        )
        .map_err(storage_error)
    }

    fn check(self, loaded: &PersistedFit) -> Result<Self, Issue> {
        let profiles = loaded
            .combat_profiles
            .expect("combat scopes include profiles");
        let damage = SelectionIds::new(profiles.fit_damage_pattern);
        let target = profiles
            .fit_target
            .map(SelectionIds::new)
            .unwrap_or_default();
        // The Pyfa reader falls back to Uniform for NULL or missing damage IDs.
        // Admit its uninitialized default, but reject broken or ambiguous links.
        let default_damage = self.damage == SelectionIds::default()
            && profiles.fit_damage_pattern == CombatProfileRef::BuiltIn(-1);
        if !default_damage && self.damage != damage {
            return Err(unresolved("incoming_damage_pattern"));
        }
        if self.target != target {
            return Err(unresolved("target"));
        }
        Ok(self)
    }
}

pub(super) fn read_fit(db: &Connection, id: i64) -> Result<PersistedFit, Issue> {
    let loaded = read_versioned_fit(db, id, FitRead::CombatProfiles, false)?;
    if loaded.hisec_fit_implants {
        return Err(problem(
            "unsupported_capture_scope",
            "fit.settings",
            "This saved selection requires the Kestrel qualified for combat profile comparisons.",
        ));
    }
    FitSelectionIds::read(db, id)?.check(&loaded)?;
    Ok(loaded)
}

pub(super) fn check_write_columns(db: &Connection) -> Result<(), Issue> {
    // Generated values can change during the same UPDATE without adding to
    // SQLite's row change count. Stock schema 51 uses only ordinary columns.
    let has_nonordinary_columns: bool = db
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM pragma_table_xinfo('fits', 'main') WHERE hidden <> 0
                UNION ALL
                SELECT 1 FROM pragma_table_xinfo('miscdata', 'main') WHERE hidden <> 0
             )",
            [],
            |row| row.get(0),
        )
        .map_err(storage_error)?;
    if has_nonordinary_columns {
        return Err(problem(
            "unsupported_combat_profile_selection",
            "profile.schema",
            "Combat profile selection requires ordinary columns on fits and miscdata.",
        ));
    }
    Ok(())
}

pub(super) struct SelectionUpdate {
    proposed: FitSelectionIds,
    values: SavedCombatProfiles,
    unchanged: bool,
}

impl SelectionUpdate {
    pub(super) fn plan(
        db: &Connection,
        id: i64,
        loaded: &PersistedFit,
        command: &OfflineCombatSelections,
    ) -> Result<Self, Issue> {
        let previous = FitSelectionIds::read(db, id)?;
        let mut proposed = previous;
        let mut values = loaded
            .combat_profiles
            .expect("combat scopes include profiles")
            .values;
        if let Some(selection) = &command.incoming_damage_pattern {
            let (reference, weights) = damage_choice(db, selection)?;
            proposed.damage = SelectionIds::new(reference);
            values.incoming_damage_weights = Some(weights);
        }
        if let Some(selection) = &command.target {
            let (reference, target) = target_choice(db, selection)?;
            proposed.target = reference.map(SelectionIds::new).unwrap_or_default();
            values.target = target;
        }
        Ok(Self {
            proposed,
            values,
            unchanged: previous == proposed,
        })
    }

    pub(super) fn unchanged(&self) -> bool {
        self.unchanged
    }

    pub(super) fn write(&self, db: &Connection, id: i64) -> Result<usize, Issue> {
        db.execute(
            "UPDATE OR ABORT fits SET damagePatternID=?1, builtinDamagePatternID=?2,
                    targetResistsID=?3, builtinTargetResistsID=?4, modified=?5 WHERE ID=?6",
            params![
                self.proposed.damage.persisted,
                self.proposed.damage.built_in,
                self.proposed.target.persisted,
                self.proposed.target.built_in,
                pyfa_modified_now(db)?,
                id,
            ],
        )
        .map_err(|error| {
            super::metadata::write_error(error, "fit.combat_profiles", "combat profile selection")
        })
    }

    pub(super) fn matches(
        &self,
        db: &Connection,
        id: i64,
        written: &PersistedFit,
    ) -> Result<bool, Issue> {
        Ok(FitSelectionIds::read(db, id)? == self.proposed
            && written
                .combat_profiles
                .is_some_and(|profiles| profiles.values == self.values))
    }
}

fn damage_choice(
    db: &Connection,
    selection: &DamagePatternSelection,
) -> Result<(CombatProfileRef, [f64; 4]), Issue> {
    let field = "incoming_damage_pattern";
    let (reference, weights) = match selection {
        DamagePatternSelection::BuiltIn { id } => (
            CombatProfileRef::BuiltIn(*id),
            builtin_incoming(*id).ok_or_else(|| missing(field, *id))?,
        ),
        DamagePatternSelection::Persisted {
            id,
            expected_values,
        } => {
            let weights = persisted_damage_weights(db, *id)?.ok_or_else(|| missing(field, *id))?;
            if weights != expected_values.incoming_damage_weights {
                return Err(conflict(field));
            }
            (CombatProfileRef::Persisted(*id), weights)
        }
    };
    damage_profile(weights).map_err(Issue::from)?;
    Ok((reference, weights))
}

fn target_choice(
    db: &Connection,
    selection: &TargetSelection,
) -> Result<(Option<CombatProfileRef>, Option<TargetProfile>), Issue> {
    let field = "target";
    let (reference, target) = match selection {
        TargetSelection::BuiltIn { id } => (
            CombatProfileRef::BuiltIn(*id),
            builtin_target(*id).ok_or_else(|| missing(field, *id))?,
        ),
        TargetSelection::Persisted {
            id,
            expected_values,
        } => {
            let target = persisted_target_values(db, *id)?.ok_or_else(|| missing(field, *id))?;
            if target != expected_values.target {
                return Err(conflict(field));
            }
            (CombatProfileRef::Persisted(*id), target)
        }
        TargetSelection::Clear {} => return Ok((None, None)),
    };
    Ok((Some(reference), Some(target.check().map_err(Issue::from)?)))
}

fn unresolved(field: &str) -> Issue {
    problem(
        "unresolved_combat_profile",
        field,
        "The current fit references a missing or ambiguous combat profile.",
    )
}

fn missing(field: &str, id: i64) -> Issue {
    problem(
        "combat_profile_not_found",
        field,
        format!("Combat profile ID {id} was not found in the selected library."),
    )
}

fn conflict(field: &str) -> Issue {
    problem(
        "combat_profile_conflict",
        field,
        "The selected row's values changed. Browse and compare its current values before saving.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_writes_require_ordinary_columns_on_both_tables() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE fits(ID INTEGER PRIMARY KEY, damagePatternID INTEGER);
             CREATE TABLE miscdata(fieldValue TEXT, fieldName TEXT PRIMARY KEY);",
        )
        .unwrap();
        check_write_columns(&db).unwrap();

        for table in ["fits", "miscdata"] {
            db.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN computed INTEGER GENERATED ALWAYS AS (1) VIRTUAL;",
            ))
            .unwrap();
            let issue = check_write_columns(&db).unwrap_err();
            assert_eq!(
                (issue.code, issue.field.as_str()),
                ("unsupported_combat_profile_selection", "profile.schema")
            );
            db.execute_batch(&format!("ALTER TABLE {table} DROP COLUMN computed;"))
                .unwrap();
        }
    }
}
