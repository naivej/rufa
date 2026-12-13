//! Preview edits against the committed Pyfa library.
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    CombatProfileKind, Issue, Preview,
    combat_profile_import::{CombatImportReceipt, with_lookup_budget},
    combat_profile_library::{damage, finite_values, target},
    combat_profiles::CombatProfileRequest,
    content_hash,
    implant_library::NAME_BYTES,
    profile_storage::{
        combat_target_values, db_error,
        managed_save::{
            check_edit_schema, check_edit_table, inspect_profile_generation, plan_combat_clear,
            validate_operation_id,
        },
    },
};

// A name within the UTF-8 input limit may take twice as many stored UTF-16 bytes.
const MAX_STORED_CELL_BYTES: i64 = (2 * NAME_BYTES) as i64;

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(extend("type" = "object"))]
pub enum EditCombatProfiles {
    Inspect {
        profile: u64,
        kind: CombatProfileKind,
        id: i64,
    },
    Preview {
        profile: u64,
        kind: CombatProfileKind,
        edit: CombatProfileEdit,
    },
    Commit {
        profile: u64,
        kind: CombatProfileKind,
        edit: CombatProfileEdit,
        profile_generation: String,
        operation_id: String,
        expected_library_revision: String,
    },
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum CombatProfileEdit {
    Create {
        name: String,
    },
    Copy {
        id: i64,
        name: String,
    },
    Rename {
        id: i64,
        name: String,
    },
    /// Replace the row's numerical values. Omitted target values act like blank Pyfa fields.
    Update {
        id: i64,
        values: CombatProfileEditValues,
    },
    Delete {
        id: i64,
    },
    /// Apply the Database preference for the selected library. Takes no ID.
    Clear {},
}

impl CombatProfileEdit {
    fn id(&self) -> Option<i64> {
        match *self {
            Self::Create { .. } | Self::Clear {} => None,
            Self::Copy { id, .. }
            | Self::Rename { id, .. }
            | Self::Update { id, .. }
            | Self::Delete { id } => Some(id),
        }
    }

    fn name(&self) -> Option<&str> {
        match self {
            Self::Create { name } | Self::Copy { name, .. } | Self::Rename { name, .. } => {
                Some(name)
            }
            Self::Update { .. } | Self::Delete { .. } | Self::Clear {} => None,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum CombatProfileEditValues {
    Damage {
        /// Nonnegative EM, thermal, kinetic and explosive amounts.
        incoming_damage_weights: [f64; 4],
    },
    Target {
        target: EditedTargetValues,
    },
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditedTargetValues {
    /// Resistance fractions in EM, thermal, kinetic and explosive order. Defaults to zeroes.
    #[serde(default)]
    pub resistances: [f64; 4],
    /// Omit or pass null for zero effective speed.
    pub speed_m_per_s: Option<CombatGeometryValue>,
    /// Omit or pass null for unlimited signature.
    pub signature_radius_m: Option<CombatGeometryValue>,
    /// Omit or pass null for zero effective radius.
    pub radius_m: Option<CombatGeometryValue>,
    /// Omit or pass null for unlimited HP.
    pub hp: Option<CombatGeometryValue>,
}

/// A raw target geometry field. An edit can retain an existing infinity marker.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum CombatGeometryValue {
    Number(f64),
    Infinite(CombatGeometryInfinity),
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CombatGeometryInfinity {
    Infinity,
    NegativeInfinity,
}

impl From<f64> for CombatGeometryValue {
    fn from(value: f64) -> Self {
        match value {
            f64::INFINITY => Self::Infinite(CombatGeometryInfinity::Infinity),
            f64::NEG_INFINITY => Self::Infinite(CombatGeometryInfinity::NegativeInfinity),
            _ => Self::Number(value),
        }
    }
}

impl From<CombatGeometryValue> for f64 {
    fn from(value: CombatGeometryValue) -> Self {
        match value {
            CombatGeometryValue::Number(number) => number,
            CombatGeometryValue::Infinite(CombatGeometryInfinity::Infinity) => f64::INFINITY,
            CombatGeometryValue::Infinite(CombatGeometryInfinity::NegativeInfinity) => {
                f64::NEG_INFINITY
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize, JsonSchema)]
pub struct StoredCombatGeometry {
    pub speed_m_per_s: Option<CombatGeometryValue>,
    pub signature_radius_m: Option<CombatGeometryValue>,
    pub radius_m: Option<CombatGeometryValue>,
    pub hp: Option<CombatGeometryValue>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, JsonSchema)]
pub struct CombatClearCounts {
    /// Saved rows selected by Pyfa's Database action.
    pub remove: u64,
    /// Current saved row count, refreshed even on receipt recovery.
    pub current_rows: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, JsonSchema)]
pub struct EditedCombatProfiles {
    pub kind: CombatProfileKind,
    pub outcome: CombatProfileEditOutcome,
    /// Binds the edit to this offline profile generation and the affected saved state.
    pub library_revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear: Option<CombatClearCounts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<CombatProfileEditRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<CombatProfileEditRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<CombatImportReceipt>,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
#[schemars(extend("type" = "object"))]
pub enum CombatProfileEditResult {
    Edit(Box<EditedCombatProfiles>),
    Inspect {
        kind: CombatProfileKind,
        row: Box<CombatProfileEditRow>,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CombatProfileEditOutcome {
    Preview,
    Committed,
    Unchanged,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, JsonSchema)]
pub struct CombatProfileEditRow {
    /// A preview of an insert has no assigned ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub name: Option<String>,
    /// Fitting values, when all required amounts are present and finite.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<CombatProfileRequest>,
    /// Target-only database values. Null represents a blank stored field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stored_geometry: Option<StoredCombatGeometry>,
}

#[derive(Clone, Copy)]
pub(super) struct CombatEditRequest<'a> {
    pub generation: &'a str,
    pub kind: CombatProfileKind,
    pub edit: &'a CombatProfileEdit,
}

pub(super) struct CombatEditCommit<'a> {
    pub request: CombatEditRequest<'a>,
    pub operation_id: &'a str,
    pub expected_revision: &'a str,
}

pub(super) struct CombatEditPlan {
    pub result: EditedCombatProfiles,
    pub after: Option<StoredCombatProfile>,
    pub allocated_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct StoredCombatProfile {
    pub id: Option<i64>,
    pub name: Option<String>,
    pub amounts: [Option<f64>; 4],
    pub geometry: [Option<f64>; 4],
    pub owner: Option<i64>,
    pub created: Option<String>,
    pub modified: Option<String>,
}

impl StoredCombatProfile {
    fn new(name: String) -> Self {
        Self {
            id: None,
            name: Some(name),
            amounts: [Some(0.0); 4],
            geometry: [None; 4],
            owner: None,
            created: None,
            modified: None,
        }
    }

    fn revision_values(&self) -> impl Serialize + '_ {
        let bits = |value: Option<f64>| value.map(f64::to_bits);
        (
            self.id,
            &self.name,
            self.amounts.map(bits),
            self.geometry.map(bits),
            self.owner,
            &self.created,
            &self.modified,
        )
    }

    pub(super) fn view(&self, kind: CombatProfileKind) -> CombatProfileEditRow {
        let values = match self.amounts {
            [Some(em), Some(thermal), Some(kinetic), Some(explosive)] => {
                let amounts = [em, thermal, kinetic, explosive];
                let values = match kind {
                    CombatProfileKind::DamagePatterns => damage(amounts),
                    CombatProfileKind::Targets => {
                        target(combat_target_values(amounts, self.geometry))
                    }
                };
                finite_values(&values).then_some(values)
            }
            _ => None,
        };
        let stored_geometry = (kind == CombatProfileKind::Targets).then(|| {
            let [speed_m_per_s, signature_radius_m, radius_m, hp] = self
                .geometry
                .map(|value| value.map(CombatGeometryValue::from));
            StoredCombatGeometry {
                speed_m_per_s,
                signature_radius_m,
                radius_m,
                hp,
            }
        });
        CombatProfileEditRow {
            id: self.id,
            name: self.name.clone(),
            values,
            stored_geometry,
        }
    }
}

impl Preview {
    pub async fn edit_combat_profiles(
        self: &Arc<Self>,
        request: EditCombatProfiles,
        cancellation: &CancellationToken,
    ) -> Result<CombatProfileEditResult, Issue> {
        check_cancelled(cancellation)?;
        let profile = match &request {
            EditCombatProfiles::Inspect { profile, .. }
            | EditCombatProfiles::Preview { profile, .. }
            | EditCombatProfiles::Commit { profile, .. } => *profile,
        };
        let attachment = self.profiles()?.get(profile)?;
        let coordinator = match &request {
            EditCombatProfiles::Inspect { .. } | EditCombatProfiles::Preview { .. } => None,
            EditCombatProfiles::Commit { operation_id, .. } => {
                validate_operation_id(operation_id)?;
                Some(
                    self.offline_registration_for(&attachment)?
                        .coordinator
                        .clone(),
                )
            }
        };
        let permit = self
            .library_imports
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                Issue::new(
                    "profile_busy",
                    "profile",
                    "Other library operations are running. Retry shortly.",
                    true,
                )
            })?;
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match request {
                EditCombatProfiles::Inspect { kind, id, .. } => attachment.read_snapshot(|db| {
                    check_cancelled(&cancellation)?;
                    if id <= 0 {
                        return Err(missing_row("id"));
                    }
                    check_edit_table(db, kind)?;
                    let row = read_row(db, kind, id).map_err(|mut issue| {
                        if issue.field == "edit.id" {
                            issue.field = "id".to_owned();
                        }
                        issue
                    })?;
                    check_cancelled(&cancellation)?;
                    let row = row.ok_or_else(|| missing_row("id"))?;
                    Ok(CombatProfileEditResult::Inspect {
                        kind,
                        row: Box::new(row.view(kind)),
                    })
                }),
                EditCombatProfiles::Preview { kind, edit, .. } => attachment.read_snapshot(|db| {
                    check_cancelled(&cancellation)?;
                    check_edit_schema(db, kind)?;
                    let generation = inspect_profile_generation(attachment.directory_checked()?)?;
                    let request = CombatEditRequest {
                        generation: &generation,
                        kind,
                        edit: &edit,
                    };
                    plan_edit(db, request, None, &cancellation)
                        .map(|plan| CombatProfileEditResult::Edit(Box::new(plan.result)))
                }),
                EditCombatProfiles::Commit {
                    kind,
                    edit,
                    profile_generation,
                    operation_id,
                    expected_library_revision,
                    ..
                } => coordinator
                    .expect("commit resolved its registration")
                    .edit_combat_profiles(
                        CombatEditCommit {
                            request: CombatEditRequest {
                                generation: &profile_generation,
                                kind,
                                edit: &edit,
                            },
                            operation_id: &operation_id,
                            expected_revision: &expected_library_revision,
                        },
                        &cancellation,
                    )
                    .map(|result| CombatProfileEditResult::Edit(Box::new(result))),
            }
        })
        .await
        .map_err(super::offline_mcp::join_error)?
    }
}

pub(super) fn plan_edit(
    db: &Connection,
    request: CombatEditRequest<'_>,
    expected: Option<&str>,
    cancellation: &CancellationToken,
) -> Result<CombatEditPlan, Issue> {
    check_cancelled(cancellation)?;
    if matches!(request.edit, CombatProfileEdit::Clear {}) {
        return plan_combat_clear(db, request, expected, cancellation);
    }
    let CombatEditRequest {
        generation,
        kind,
        edit,
    } = request;
    let table = combat_table(kind);
    let name = edit.name().map(|name| edit_name(kind, name)).transpose()?;
    let before = match edit.id() {
        Some(id) if id > 0 => read_row(db, kind, id)?,
        Some(_) if expected.is_none() => return Err(missing_row("edit.id")),
        _ => None,
    };
    let taken = match name {
        Some(name) => with_lookup_budget(db, cancellation, || {
            let sql = format!(
                "SELECT EXISTS(SELECT 1 FROM {table}
                 WHERE (CASE WHEN typeof(name) = 'text' AND octet_length(name) <= ?2 THEN name END)
                       COLLATE BINARY = ?1)"
            );
            db.query_row(&sql, params![name, MAX_STORED_CELL_BYTES], |row| {
                row.get::<_, bool>(0)
            })
            .map_err(db_error)
        })?,
        None => false,
    };
    let allocated_id = match (edit, before.is_some(), taken) {
        (CombatProfileEdit::Create { .. }, _, false)
        | (CombatProfileEdit::Copy { .. }, true, false) => {
            let maximum: Option<i64> = db
                .query_row(&format!("SELECT MAX(ID) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .map_err(db_error)?;
            // The pinned tables have an INTEGER PRIMARY KEY and no AUTOINCREMENT.
            // SQLite falls back to candidate rowids when the largest rowid is i64::MAX.
            maximum.unwrap_or(0).checked_add(1)
        }
        _ => None,
    };
    let guarded_id = match (edit, &before) {
        (CombatProfileEdit::Delete { id }, Some(_)) => Some(*id),
        (CombatProfileEdit::Create { .. } | CombatProfileEdit::Copy { .. }, _) => allocated_id,
        _ => None,
    };
    let in_use = match guarded_id {
        Some(id) => fit_uses_row(db, kind, id, cancellation)?.map(|fit_id| (id, fit_id)),
        None => None,
    };
    check_cancelled(cancellation)?;
    let library_revision = format!(
        "{:x}",
        content_hash(
            &(
                "rufa.combat_profile_edit.v1",
                generation,
                kind,
                edit,
                before.as_ref().map(StoredCombatProfile::revision_values),
                taken,
                in_use,
            ),
            "edit"
        )?
    );
    if expected.is_some_and(|expected| expected != library_revision) {
        return Err(Issue::new(
            "library_conflict",
            "expected_library_revision",
            "The requested edit, selected profile, destination name or fit references changed. Preview the edit again.",
            false,
        ));
    }
    if edit.id().is_some() && before.is_none() {
        return Err(missing_row("edit.id"));
    }
    if taken {
        return Err(Issue::new(
            "combat_profile_name_in_use",
            "edit.name",
            "Choose an unused saved name in this library.",
            false,
        ));
    }
    if let Some(row) = &before {
        check_editable(kind, edit, row.name.as_deref())?;
    }
    if let Some((id, fit_id)) = in_use {
        if allocated_id.is_some() {
            return Err(dangling_fit_reference(id, fit_id));
        }
        let label = match kind {
            CombatProfileKind::DamagePatterns => "damage pattern",
            CombatProfileKind::Targets => "target profile",
        };
        return Err(Issue::new(
            "combat_profile_in_use",
            "edit.id",
            format!(
                "Saved fit {fit_id} selects {label} {id}. Change its selection in Pyfa, close Pyfa and preview the deletion again."
            ),
            false,
        ));
    }

    let after = match (edit, before.clone(), name) {
        (CombatProfileEdit::Create { .. }, _, Some(name)) => {
            Some(StoredCombatProfile::new(name.to_owned()))
        }
        (CombatProfileEdit::Copy { .. }, Some(row), Some(name)) => {
            let [speed, signature, radius, _hp] = row.geometry;
            // Pyfa's target copy preserves raw geometry and leaves HP unlimited.
            Some(StoredCombatProfile {
                amounts: selected_amounts(kind, row.amounts),
                geometry: [speed, signature, radius, None],
                ..StoredCombatProfile::new(name.to_owned())
            })
        }
        (CombatProfileEdit::Rename { .. }, Some(mut row), Some(name)) => {
            row.name = Some(name.to_owned());
            row.amounts = selected_amounts(kind, row.amounts);
            Some(row)
        }
        (CombatProfileEdit::Update { values, .. }, Some(mut row), _) => {
            (row.amounts, row.geometry) = edit_values(kind, values, row.geometry)?;
            Some(row)
        }
        (CombatProfileEdit::Delete { .. }, _, _) => None,
        _ => return Err(missing_row("edit.id")),
    };
    let plan = CombatEditPlan {
        result: EditedCombatProfiles {
            kind,
            outcome: if before.is_some() && before == after {
                CombatProfileEditOutcome::Unchanged
            } else {
                CombatProfileEditOutcome::Preview
            },
            library_revision,
            clear: None,
            before: before.as_ref().map(|row| row.view(kind)),
            after: after.as_ref().map(|row| row.view(kind)),
            receipt: None,
        },
        after,
        allocated_id,
    };
    check_cancelled(cancellation)?;
    Ok(plan)
}

fn check_cancelled(cancellation: &CancellationToken) -> Result<(), Issue> {
    if cancellation.is_cancelled() {
        return Err(Issue::new(
            "cancelled",
            "profile",
            "The combat profile edit was cancelled before commit.",
            true,
        ));
    }
    Ok(())
}

fn selected_amounts(kind: CombatProfileKind, amounts: [Option<f64>; 4]) -> [Option<f64>; 4] {
    match kind {
        // The stock editor selects a copied or renamed pattern and saves the
        // rounded values it displayed when the input timer fires.
        CombatProfileKind::DamagePatterns => amounts.map(|amount| amount.map(f64::round_ties_even)),
        CombatProfileKind::Targets => amounts,
    }
}

fn edit_name(kind: CombatProfileKind, name: &str) -> Result<&str, Issue> {
    let trimmed = name.trim_matches(|character: char| {
        character.is_whitespace() || matches!(character, '\u{1c}'..='\u{1f}')
    });
    if name.len() > NAME_BYTES || trimmed.is_empty() || trimmed.contains(['\0', '\r', '\n']) {
        return Err(Issue::new(
            "invalid_combat_profile_name",
            "edit.name",
            format!("Supply a nonempty single-line name of at most {NAME_BYTES} UTF-8 bytes."),
            false,
        ));
    }
    if kind == CombatProfileKind::DamagePatterns && trimmed == "Selected Ammo" {
        return Err(Issue::new(
            "reserved_combat_profile",
            "edit.name",
            "Pyfa reserves Selected Ammo for a generated damage pattern.",
            false,
        ));
    }
    Ok(trimmed)
}

fn check_editable(
    kind: CombatProfileKind,
    edit: &CombatProfileEdit,
    name: Option<&str>,
) -> Result<(), Issue> {
    if kind == CombatProfileKind::DamagePatterns
        && (name == Some("Selected Ammo")
            || (name == Some("Uniform") && !matches!(edit, CombatProfileEdit::Copy { .. })))
    {
        return Err(Issue::new(
            "reserved_combat_profile",
            "edit.id",
            "The selected damage pattern is protected in Pyfa's editor.",
            false,
        ));
    }
    Ok(())
}

type NumericValues = ([Option<f64>; 4], [Option<f64>; 4]);

fn edit_values(
    kind: CombatProfileKind,
    values: &CombatProfileEditValues,
    existing_geometry: [Option<f64>; 4],
) -> Result<NumericValues, Issue> {
    let (amounts, geometry) = match (kind, values) {
        (
            CombatProfileKind::DamagePatterns,
            CombatProfileEditValues::Damage {
                incoming_damage_weights,
            },
        ) => (incoming_damage_weights.map(Some), [None; 4]),
        (CombatProfileKind::Targets, CombatProfileEditValues::Target { target }) => (
            target.resistances.map(Some),
            [
                target.speed_m_per_s,
                target.signature_radius_m,
                target.radius_m,
                target.hp,
            ]
            .map(|value| value.map(f64::from)),
        ),
        _ => {
            return Err(Issue::new(
                "invalid_combat_profile_values",
                "edit.values",
                "Supply incoming_damage_weights for damage_patterns or target for targets.",
                false,
            ));
        }
    };
    let invalid = |value: f64| !value.is_finite() || value < 0.0;
    if amounts.into_iter().flatten().any(invalid)
        || geometry
            .into_iter()
            .zip(existing_geometry)
            .any(|(value, existing)| value != existing && value.is_some_and(invalid))
    {
        return Err(Issue::new(
            "invalid_combat_profile_values",
            "edit.values",
            "Use finite, nonnegative numerical values.",
            false,
        ));
    }
    Ok((amounts, geometry))
}

pub(super) fn combat_table(kind: CombatProfileKind) -> &'static str {
    match kind {
        CombatProfileKind::DamagePatterns => "damagePatterns",
        CombatProfileKind::Targets => "targetResists",
    }
}

pub(super) fn fit_uses_row(
    db: &Connection,
    kind: CombatProfileKind,
    id: i64,
    cancellation: &CancellationToken,
) -> Result<Option<i64>, Issue> {
    let column = match kind {
        CombatProfileKind::DamagePatterns => "damagePatternID",
        CombatProfileKind::Targets => "targetResistsID",
    };
    let sql = format!(
        "SELECT ID FROM fits
         WHERE (CASE WHEN typeof({column}) IN ('integer', 'real') THEN {column} END) = ?1
         ORDER BY ID LIMIT 1"
    );
    with_lookup_budget(db, cancellation, || {
        db.query_row(&sql, [id], |row| row.get(0))
            .optional()
            .map_err(db_error)
    })
}

pub(super) fn read_row(
    db: &Connection,
    kind: CombatProfileKind,
    id: i64,
) -> Result<Option<StoredCombatProfile>, Issue> {
    let table = combat_table(kind);
    let geometry = match kind {
        CombatProfileKind::DamagePatterns => ["NULL"; 4],
        CombatProfileKind::Targets => ["maxVelocity", "signatureRadius", "radius", "hp"],
    };
    let (bounded, oversize): (Vec<_>, Vec<_>) = [
        "name",
        "emAmount",
        "thermalAmount",
        "kineticAmount",
        "explosiveAmount",
    ]
    .into_iter()
    .chain(geometry)
    .chain(["ownerID", "created", "modified"])
    .map(|column| {
        // Direct column tests let SQLite read type and size from the record header.
        // Never select the original text or blob when it exceeds the byte limit.
        let too_large =
            format!("typeof({column}) IN ('text', 'blob') AND octet_length({column}) > ?2");
        (
            format!("CASE WHEN {too_large} THEN NULL ELSE {column} END"),
            format!("({too_large})"),
        )
    })
    .unzip();
    let sql = format!(
        "SELECT {}, {} FROM {table} WHERE ID = ?1",
        oversize.join(" OR "),
        bounded.join(", "),
    );
    let mut statement = db.prepare(&sql).map_err(db_error)?;
    let mut rows = statement
        .query(params![id, MAX_STORED_CELL_BYTES])
        .map_err(db_error)?;
    let Some(row) = rows.next().map_err(db_error)? else {
        return Ok(None);
    };
    if row.get::<_, bool>(0).map_err(db_error)? {
        return Err(oversize_row());
    }
    let name: Option<String> = row.get(1).map_err(db_error)?;
    if name.as_ref().is_some_and(|name| name.len() > NAME_BYTES) {
        return Err(oversize_row());
    }
    let numbers = |index| -> Result<_, Issue> {
        Ok([
            row.get(index).map_err(db_error)?,
            row.get(index + 1).map_err(db_error)?,
            row.get(index + 2).map_err(db_error)?,
            row.get(index + 3).map_err(db_error)?,
        ])
    };
    Ok(Some(StoredCombatProfile {
        id: Some(id),
        name,
        amounts: numbers(2)?,
        geometry: numbers(6)?,
        owner: row.get(10).map_err(db_error)?,
        created: row.get(11).map_err(db_error)?,
        modified: row.get(12).map_err(db_error)?,
    }))
}

pub(super) fn dangling_fit_reference(id: i64, fit_id: i64) -> Issue {
    Issue::new(
        "combat_profile_in_use",
        "edit.name",
        format!(
            "Saved fit {fit_id} still selects ID {id}, which Pyfa would assign to the new profile. Resolve its selection in Pyfa and preview the edit again."
        ),
        false,
    )
}

fn missing_row(field: &str) -> Issue {
    Issue::new(
        "combat_profile_not_found",
        field,
        "Choose an existing saved custom ID from browse_combat_profiles for this profile and kind.",
        false,
    )
}

fn oversize_row() -> Issue {
    Issue::new(
        "resource_limit",
        "edit.id",
        "The selected combat profile contains oversized stored data.",
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Connection {
        encoded_profile("UTF-8")
    }

    fn encoded_profile(encoding: &str) -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "encoding", encoding).unwrap();
        db.execute_batch(
            "CREATE TABLE fits (ID INTEGER PRIMARY KEY, damagePatternID, targetResistsID);
             CREATE TABLE targetResists (ID INTEGER PRIMARY KEY, name, emAmount, thermalAmount,
                 kineticAmount, explosiveAmount, maxVelocity, signatureRadius, radius, hp,
                 ownerID, created, modified);
             INSERT INTO targetResists VALUES
                 (1, 'Twin', 0.1, 0.2, 0.3, 0.4, NULL, 50, 30, 2000, 42, 'first', NULL),
                 (2, 'Twin', 0.4, 0.3, 0.2, 0.1, 100, 40, 20, 4000, 43, 'second', NULL);
             INSERT INTO fits VALUES (3, NULL, 1);",
        )
        .unwrap();
        db
    }

    #[test]
    fn destination_guard_keeps_max_length_names_and_ignores_oversized_cells() {
        for encoding in ["UTF-8", "UTF-16le", "UTF-16be"] {
            let db = encoded_profile(encoding);
            let name = "R".repeat(NAME_BYTES);
            db.execute(
                "UPDATE targetResists SET name=?1 WHERE ID=1",
                [name.clone() + &"z".repeat(NAME_BYTES)],
            )
            .unwrap();
            db.execute(
                "UPDATE targetResists SET name=zeroblob(65536) WHERE ID=2",
                [],
            )
            .unwrap();
            let cancellation = CancellationToken::new();
            let edit = CombatProfileEdit::Create { name: name.clone() };
            let request = CombatEditRequest {
                generation: "profile",
                kind: CombatProfileKind::Targets,
                edit: &edit,
            };
            let preview = plan_edit(&db, request, None, &cancellation).unwrap();
            db.execute("UPDATE targetResists SET name=?1 WHERE ID=1", [&name])
                .unwrap();
            let conflict = plan_edit(
                &db,
                request,
                Some(&preview.result.library_revision),
                &cancellation,
            )
            .err()
            .unwrap();
            assert_eq!(conflict.code, "library_conflict", "{encoding}");
            assert_eq!(
                plan_edit(&db, request, None, &cancellation)
                    .err()
                    .unwrap()
                    .code,
                "combat_profile_name_in_use",
                "{encoding}"
            );
            assert_eq!(
                read_row(&db, CombatProfileKind::Targets, 1)
                    .unwrap()
                    .unwrap()
                    .name
                    .as_deref(),
                Some(name.as_str()),
                "{encoding}"
            );
        }
    }

    #[test]
    fn selected_row_reports_oversized_names_metadata_and_numbers_before_decoding() {
        for encoding in ["UTF-8", "UTF-16le"] {
            let db = encoded_profile(encoding);
            let kind = CombatProfileKind::Targets;
            for (field, value) in [
                ("name", "zeroblob(65536)"),
                ("created", "zeroblob(65536)"),
                ("modified", "zeroblob(65536)"),
                ("ownerID", "zeroblob(65536)"),
                ("emAmount", "zeroblob(65536)"),
                ("hp", "printf('%16384s', 'large')"),
            ] {
                let tx = db.unchecked_transaction().unwrap();
                tx.execute(
                    &format!("UPDATE targetResists SET {field}={value} WHERE ID=1"),
                    [],
                )
                .unwrap();
                let issue = read_row(&tx, kind, 1).unwrap_err();
                assert_eq!(
                    (issue.code, issue.field.as_str()),
                    ("resource_limit", "edit.id"),
                    "{encoding} {field}"
                );
            }

            db.execute(
                "UPDATE targetResists SET name=?1 WHERE ID=1",
                ["x".repeat(NAME_BYTES + 1)],
            )
            .unwrap();
            assert_eq!(
                read_row(&db, kind, 1).unwrap_err().code,
                "resource_limit",
                "{encoding}"
            );
            db.execute(
                "UPDATE targetResists SET name=NULL, hp='broken' WHERE ID=1",
                [],
            )
            .unwrap();
            assert_eq!(
                read_row(&db, kind, 1).unwrap_err().code,
                "profile_database_error",
                "{encoding}"
            );
            db.execute("UPDATE targetResists SET hp=NULL WHERE ID=1", [])
                .unwrap();
            let row = read_row(&db, kind, 1).unwrap().unwrap();
            assert_eq!(row.name, None, "{encoding}");
            assert_eq!(
                row.geometry,
                [None, Some(50.0), Some(30.0), None],
                "{encoding}"
            );
        }
    }

    #[test]
    fn cancelled_edits_stop_before_planning_an_update_or_missing_delete() {
        let db = profile();
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        for edit in [
            CombatProfileEdit::Delete { id: 10 },
            CombatProfileEdit::Update {
                id: 1,
                values: CombatProfileEditValues::Target {
                    target: EditedTargetValues {
                        resistances: [0.1, 0.2, 0.3, 0.4],
                        speed_m_per_s: None,
                        signature_radius_m: Some(50.0.into()),
                        radius_m: Some(30.0.into()),
                        hp: Some(2000.0.into()),
                    },
                },
            },
        ] {
            let request = CombatEditRequest {
                generation: "profile",
                kind: CombatProfileKind::Targets,
                edit: &edit,
            };
            let issue = plan_edit(&db, request, None, &cancellation).err().unwrap();
            assert_eq!(issue.code, "cancelled", "{edit:?}");
            assert!(issue.retryable);
        }
    }

    #[test]
    fn copy_uses_selected_id_and_guards_raw_preimage() {
        let db = profile();
        let cancellation = CancellationToken::new();
        let edit = CombatProfileEdit::Copy {
            id: 1,
            name: "  New twin  ".into(),
        };
        let request = CombatEditRequest {
            generation: "profile",
            kind: CombatProfileKind::Targets,
            edit: &edit,
        };
        let preview = plan_edit(&db, request, None, &cancellation).unwrap();
        let before = preview.result.before.unwrap();
        assert_eq!(before.id, Some(1));
        assert_eq!(before.values.unwrap().target.unwrap().hp, Some(2000.0));
        let after = preview.after.unwrap();
        assert_eq!(after.name.as_deref(), Some("New twin"));
        assert_eq!(after.id, None);
        assert_eq!(after.owner, None);
        assert_eq!(after.amounts, [Some(0.1), Some(0.2), Some(0.3), Some(0.4)]);
        assert_eq!(after.geometry, [None, Some(50.0), Some(30.0), None]);

        db.execute("UPDATE targetResists SET radius=99 WHERE ID=2", [])
            .unwrap();
        let commit = || {
            plan_edit(
                &db,
                request,
                Some(&preview.result.library_revision),
                &cancellation,
            )
        };
        assert!(commit().is_ok());
        db.execute("UPDATE targetResists SET maxVelocity=0 WHERE ID=1", [])
            .unwrap();
        assert_eq!(commit().err().unwrap().code, "library_conflict");
    }

    #[test]
    fn delete_guard_observes_new_fit_reference_after_preview() {
        let db = profile();
        let cancellation = CancellationToken::new();
        let edit = CombatProfileEdit::Delete { id: 2 };
        let request = CombatEditRequest {
            generation: "profile",
            kind: CombatProfileKind::Targets,
            edit: &edit,
        };
        let preview = plan_edit(&db, request, None, &cancellation).unwrap();
        assert!(preview.after.is_none());
        db.execute("INSERT INTO fits VALUES (10, NULL, 2)", [])
            .unwrap();
        assert_eq!(
            plan_edit(
                &db,
                request,
                Some(&preview.result.library_revision),
                &cancellation
            )
            .err()
            .unwrap()
            .code,
            "library_conflict"
        );
        let issue = plan_edit(&db, request, None, &cancellation).err().unwrap();
        assert_eq!(issue.code, "combat_profile_in_use");
        assert!(issue.detail.contains("Saved fit 10"));
    }

    #[test]
    fn insertion_guard_refuses_to_revive_a_dangling_fit_selection() {
        let db = profile();
        let cancellation = CancellationToken::new();
        let edit = CombatProfileEdit::Copy {
            id: 1,
            name: "Target copy".into(),
        };
        let request = CombatEditRequest {
            generation: "profile",
            kind: CombatProfileKind::Targets,
            edit: &edit,
        };
        let preview = plan_edit(&db, request, None, &cancellation).unwrap();
        assert_eq!(preview.allocated_id, Some(3));
        db.execute("INSERT INTO fits VALUES (10, NULL, 3)", [])
            .unwrap();
        assert_eq!(
            plan_edit(
                &db,
                request,
                Some(&preview.result.library_revision),
                &cancellation
            )
            .err()
            .unwrap()
            .code,
            "library_conflict"
        );
        let issue = plan_edit(&db, request, None, &cancellation).err().unwrap();
        assert_eq!(
            (issue.code, issue.field.as_str()),
            ("combat_profile_in_use", "edit.name")
        );
        assert!(issue.detail.contains("Saved fit 10 still selects ID 3"));
    }

    #[test]
    fn raw_target_geometry_round_trips_without_changing_effective_zero_or_unlimited() {
        use serde_json::{json, to_value};
        let db = profile();
        db.execute(
            "UPDATE targetResists SET signatureRadius=?1, hp=-1 WHERE ID=1",
            [f64::INFINITY],
        )
        .unwrap();
        let cancellation = CancellationToken::new();
        let kind = CombatProfileKind::Targets;
        let inspected = read_row(&db, kind, 1).unwrap().unwrap().view(kind);
        let stored = to_value(inspected.stored_geometry).unwrap();
        assert_eq!(
            stored,
            json!({"speed_m_per_s": null, "signature_radius_m": "infinity", "radius_m": 30.0, "hp": -1.0})
        );
        let mut target = stored.as_object().unwrap().clone();
        target.insert("resistances".into(), json!([0.1, 0.2, 0.3, 0.4]));
        target.insert("speed_m_per_s".into(), json!(0.0));
        let edit = serde_json::from_value(
            json!({"action": "update", "id": 1, "values": {"target": target}}),
        )
        .unwrap();
        let request = CombatEditRequest {
            generation: "profile",
            kind,
            edit: &edit,
        };
        let updated = plan_edit(&db, request, None, &cancellation).unwrap().result;
        assert_eq!(updated.outcome, CombatProfileEditOutcome::Preview);
        let after = updated.after.unwrap();
        assert_eq!(inspected.values, after.values);
        assert_eq!(
            to_value(after.stored_geometry).unwrap()["speed_m_per_s"],
            json!(0.0)
        );
        assert_eq!(
            after.stored_geometry.unwrap().signature_radius_m,
            inspected.stored_geometry.unwrap().signature_radius_m
        );
        assert_eq!(
            after.stored_geometry.unwrap().hp,
            inspected.stored_geometry.unwrap().hp
        );
        let changed_sign = serde_json::from_value(json!({"action": "update", "id": 1,
            "values": {"target": {"signature_radius_m": "negative_infinity"}}}))
        .unwrap();
        assert_eq!(
            plan_edit(
                &db,
                CombatEditRequest {
                    edit: &changed_sign,
                    ..request
                },
                None,
                &cancellation
            )
            .err()
            .unwrap()
            .code,
            "invalid_combat_profile_values"
        );
    }

    #[test]
    fn damage_copy_and_rename_round_ties_to_even_after_explicit_fractional_edit() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE fits (ID INTEGER PRIMARY KEY, damagePatternID, targetResistsID);
             CREATE TABLE damagePatterns (ID INTEGER PRIMARY KEY, name, emAmount, thermalAmount,
                kineticAmount, explosiveAmount, ownerID, created, modified);
             INSERT INTO damagePatterns VALUES
                 (1, 'Fractional', 5.5, 6.5, 7.25, 8.75, NULL, 'created', NULL);",
        )
        .unwrap();
        let cancellation = CancellationToken::new();
        for (edit, expected_id) in [
            (
                CombatProfileEdit::Copy {
                    id: 1,
                    name: "Copy".into(),
                },
                None,
            ),
            (
                CombatProfileEdit::Rename {
                    id: 1,
                    name: "Renamed".into(),
                },
                Some(1),
            ),
        ] {
            let request = CombatEditRequest {
                generation: "profile",
                kind: CombatProfileKind::DamagePatterns,
                edit: &edit,
            };
            let plan = plan_edit(&db, request, None, &cancellation).unwrap();
            let original = plan.result.before.unwrap().values.unwrap();
            assert_eq!(
                original.incoming_damage_weights,
                Some([5.5, 6.5, 7.25, 8.75])
            );
            let after = plan.result.after.unwrap();
            assert_eq!(after.id, expected_id);
            assert_eq!(
                after.values.unwrap().incoming_damage_weights,
                Some([6.0, 6.0, 7.0, 9.0])
            );
        }
        let values = CombatProfileEditValues::Damage {
            incoming_damage_weights: [5.5, 6.5, 7.25, 8.75],
        };
        assert_eq!(
            edit_values(CombatProfileKind::DamagePatterns, &values, [None; 4])
                .unwrap()
                .0,
            [Some(5.5), Some(6.5), Some(7.25), Some(8.75)]
        );
    }
}
