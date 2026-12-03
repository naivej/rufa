//! Preview Pyfa clipboard imports against one saved combat library snapshot.
mod clipboard;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use rusqlite::{Connection, params, types::ValueRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::{
    CombatProfileKind, Issue, Preview,
    combat_profile_library::finite_values,
    combat_profiles::{CombatProfileRequest, SavedCombatProfiles},
    fit_files::MAX_FILE_BYTES,
    implant_library::NAME_BYTES,
    profile_storage::{db_error, managed_save::validate_operation_id},
};
use crate::TargetProfile;

const MAX_LINES: usize = 128;
const MAX_SAVED_PROFILES: usize = 4096;
const MAX_MATCHES: usize = 1024;
const MAX_SCAN_TICKS: usize = 512;
const FINGERPRINT_BYTES: usize = 64;

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(extend("type" = "object"))]
pub enum ImportCombatProfiles {
    Preview {
        profile: u64,
        kind: CombatProfileKind,
        /// Clipboard text with up to 64 KiB and 128 lines, with names up to 4096 UTF-8 bytes.
        text: String,
    },
    Commit {
        profile: u64,
        kind: CombatProfileKind,
        profile_generation: String,
        operation_id: String,
        expected_library_revision: String,
        /// Clipboard text from the preview.
        text: String,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, JsonSchema)]
pub struct ImportedCombatProfiles {
    pub kind: CombatProfileKind,
    pub outcome: CombatImportOutcome,
    /// Fingerprint of the clipboard text, library kind and matching saved rows.
    pub library_revision: String,
    pub lines: Vec<ImportedCombatProfileLine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<CombatImportReceipt>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CombatImportOutcome {
    Preview,
    Committed,
    Partial,
    Unchanged,
    NoProfiles,
    Invalid,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, JsonSchema)]
pub struct ImportedCombatProfileLine {
    /// One-based physical line in the clipboard.
    pub line: usize,
    pub outcome: CombatImportLineOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Existing row ID, or the ID assigned on commit for a new row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    /// This line's values in the same shape as browse_combat_profiles.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<CombatProfileRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<CombatImportLineIssue>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CombatImportLineOutcome {
    Create,
    Update,
    Unchanged,
    Ignored,
    Malformed,
    Invalid,
    NotProcessed,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
pub struct CombatImportLineIssue {
    pub code: String,
    pub field: String,
    pub detail: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
pub struct CombatImportReceipt {
    pub operation_id: String,
    pub profile_generation: String,
    pub backup_id: String,
    pub backup_sha256: String,
}

pub(super) struct CombatImportCommit<'a> {
    pub profile_generation: &'a str,
    pub operation_id: &'a str,
    pub expected_revision: &'a str,
    pub kind: CombatProfileKind,
    pub text: &'a str,
}

pub(super) fn check_commit_tokens(
    profile_generation: &str,
    expected_library_revision: &str,
) -> Result<(), Issue> {
    if profile_generation.len() != FINGERPRINT_BYTES {
        return Err(Issue::new(
            "profile_changed",
            "profile_generation",
            "Use the profile generation returned by attach_profile.",
            false,
        ));
    }
    if expected_library_revision.len() != FINGERPRINT_BYTES {
        return Err(Issue::new(
            "library_conflict",
            "expected_library_revision",
            "Use the library revision returned by a fresh import preview.",
            false,
        ));
    }
    Ok(())
}

pub(super) struct CombatImportPlan {
    pub result: ImportedCombatProfiles,
    pub writes: Vec<CombatImportWrite>,
    names: Option<String>,
    fingerprint_seed: Sha256,
}

pub(super) struct CombatImportWrite {
    pub line_index: usize,
    pub id: Option<i64>,
    pub name: String,
    pub values: CombatImportValues,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum CombatImportValues {
    Damage([f64; 4]),
    Target {
        resistances: [f64; 4],
        speed: Option<f64>,
        signature: Option<f64>,
        radius: Option<f64>,
    },
}

impl CombatImportPlan {
    pub(super) fn matches_backup(
        &self,
        db: &Connection,
        cancellation: &CancellationToken,
    ) -> Result<bool, Issue> {
        let mut fingerprint = self.fingerprint_seed.clone();
        scan_library(
            db,
            self.result.kind,
            self.names.as_deref(),
            &mut fingerprint,
            cancellation,
            |_, _, _| {},
        )?;
        Ok(format!("{:x}", fingerprint.finalize()) == self.result.library_revision)
    }

    pub(super) fn commit_outcome(&self) -> CombatImportOutcome {
        let mut accepted = false;
        let mut malformed = false;
        let mut invalid = false;
        for line in &self.result.lines {
            match line.outcome {
                CombatImportLineOutcome::Create
                | CombatImportLineOutcome::Update
                | CombatImportLineOutcome::Unchanged => accepted = true,
                CombatImportLineOutcome::Malformed => malformed = true,
                CombatImportLineOutcome::Invalid => invalid = true,
                _ => {}
            }
        }
        match (accepted, invalid, malformed, self.writes.is_empty()) {
            (false, true, _, _) => CombatImportOutcome::Invalid,
            (false, false, _, _) => CombatImportOutcome::NoProfiles,
            (true, true, _, _) | (true, false, true, _) => CombatImportOutcome::Partial,
            (true, false, false, true) => CombatImportOutcome::Unchanged,
            (true, false, false, false) => CombatImportOutcome::Committed,
        }
    }
}

impl Preview {
    pub async fn import_combat_profiles(
        self: &Arc<Self>,
        request: ImportCombatProfiles,
        cancellation: &CancellationToken,
    ) -> Result<ImportedCombatProfiles, Issue> {
        let (profile, text) = match &request {
            ImportCombatProfiles::Preview { profile, text, .. }
            | ImportCombatProfiles::Commit { profile, text, .. } => (*profile, text),
        };
        check_text(text)?;
        check_cancelled(cancellation)?;
        let attachment = self.profiles()?.get(profile)?;
        let coordinator = match &request {
            ImportCombatProfiles::Preview { .. } => None,
            ImportCombatProfiles::Commit {
                operation_id,
                profile_generation,
                expected_library_revision,
                ..
            } => {
                validate_operation_id(operation_id)?;
                let registration = self.offline_registration_for(&attachment)?;
                check_commit_tokens(profile_generation, expected_library_revision)?;
                Some(registration.coordinator.clone())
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
                    "Other library imports are running. Retry shortly.",
                    true,
                )
            })?;
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match request {
                ImportCombatProfiles::Preview { kind, text, .. } => attachment
                    .read_snapshot(|db| plan_import(db, kind, &text, &cancellation))
                    .map(|plan| plan.result),
                ImportCombatProfiles::Commit {
                    kind,
                    profile_generation,
                    operation_id,
                    expected_library_revision,
                    text,
                    ..
                } => coordinator
                    .expect("commit resolved its registration")
                    .import_combat_profiles(
                        CombatImportCommit {
                            profile_generation: &profile_generation,
                            operation_id: &operation_id,
                            expected_revision: &expected_library_revision,
                            kind,
                            text: &text,
                        },
                        &cancellation,
                    ),
            }
        })
        .await
        .map_err(super::offline_mcp::join_error)?
    }
}

fn check_text(text: &str) -> Result<(), Issue> {
    if text.len() > MAX_FILE_BYTES || clipboard::lines(text).take(MAX_LINES + 1).count() > MAX_LINES
    {
        return Err(Issue::new(
            "resource_limit",
            "text",
            format!("Use up to {MAX_FILE_BYTES} UTF-8 bytes and {MAX_LINES} clipboard lines."),
            false,
        ));
    }
    if text.contains('\0') {
        return Err(Issue::new(
            "invalid_combat_profile_text",
            "text",
            "Use clipboard text without NUL.",
            false,
        ));
    }
    Ok(())
}

fn check_cancelled(cancellation: &CancellationToken) -> Result<(), Issue> {
    if cancellation.is_cancelled() {
        return Err(Issue::new(
            "cancelled",
            "profile",
            "Combat profile import was cancelled before commit.",
            true,
        ));
    }
    Ok(())
}

pub(super) fn plan_import(
    db: &Connection,
    kind: CombatProfileKind,
    text: &str,
    cancellation: &CancellationToken,
) -> Result<CombatImportPlan, Issue> {
    let mut parsed = Vec::new();
    let mut lines = Vec::new();
    let mut names = BTreeSet::new();
    let mut stopped = false;
    for (index, text) in clipboard::lines(text).enumerate() {
        check_cancelled(cancellation)?;
        let mut line = ImportedCombatProfileLine {
            line: index + 1,
            outcome: CombatImportLineOutcome::Ignored,
            name: None,
            id: None,
            values: None,
            issue: None,
        };
        if stopped {
            line.outcome = CombatImportLineOutcome::NotProcessed;
        } else if let Some((name, fields)) = clipboard::record(kind, text) {
            if name.len() > NAME_BYTES {
                return Err(Issue::new(
                    "resource_limit",
                    "text",
                    format!(
                        "The name on line {} exceeds {NAME_BYTES} UTF-8 bytes.",
                        line.line
                    ),
                    false,
                ));
            }
            line.name = Some(name.to_owned());
            match clipboard::parse(kind, fields) {
                Ok(values) => {
                    parsed.push((index, name, values));
                    names.insert(name);
                }
                Err(problem) => {
                    stopped = problem.fatal;
                    line.outcome = if stopped {
                        CombatImportLineOutcome::Invalid
                    } else {
                        CombatImportLineOutcome::Malformed
                    };
                    line.issue = Some(CombatImportLineIssue {
                        code: problem.code.to_owned(),
                        field: "text".to_owned(),
                        detail: problem.detail.to_owned(),
                    });
                }
            }
        }
        lines.push(line);
    }
    let outcome = if stopped && parsed.is_empty() {
        CombatImportOutcome::Invalid
    } else {
        CombatImportOutcome::Preview
    };
    let mut fingerprint = Sha256::new();
    fingerprint.update(b"rufa.combat_library.v1");
    fingerprint.update([match kind {
        CombatProfileKind::DamagePatterns => 0,
        CombatProfileKind::Targets => 1,
    }]);
    hash_bytes(&mut fingerprint, text.as_bytes());
    let fingerprint_seed = fingerprint.clone();
    let lookup = if names.is_empty() {
        None
    } else {
        Some(serde_json::to_string(&names).map_err(|error| {
            Issue::new(
                "invalid_combat_profile_text",
                "text",
                error.to_string(),
                false,
            )
        })?)
    };
    let mut library = BTreeMap::new();
    let counts = scan_library(
        db,
        kind,
        lookup.as_deref(),
        &mut fingerprint,
        cancellation,
        |name, id, cells| {
            let name = *names.get(name).expect("SQLite matched a supplied name");
            library.insert(name, (id, cells));
        },
    )?;
    let mut writes = Vec::new();
    for (line_index, name, values) in parsed {
        let line = &mut lines[line_index];
        let cells = values.cells();
        // Pyfa builds its name lookup once, selecting the last existing row for a
        // name. New rows do not enter that lookup during this import.
        line.outcome = match library.get_mut(name) {
            Some((id, saved)) => {
                line.id = Some(*id);
                if *saved == cells {
                    CombatImportLineOutcome::Unchanged
                } else {
                    *saved = cells;
                    CombatImportLineOutcome::Update
                }
            }
            None => CombatImportLineOutcome::Create,
        };
        let reusable = values.reusable();
        if finite_values(&reusable) {
            line.values = Some(reusable);
            line.issue = reusable
                .resolve(
                    SavedCombatProfiles::default(),
                    "values.incoming_damage_weights",
                )
                .err()
                .map(|issue| CombatImportLineIssue {
                    code: issue.code.to_owned(),
                    field: issue.field,
                    detail: issue.detail,
                });
        } else {
            line.issue = Some(CombatImportLineIssue {
                code: "invalid_profile_values".to_owned(),
                field: "values".to_owned(),
                detail: "Pyfa saves this nonfinite profile value, which is unavailable for fitting comparisons.".to_owned(),
            });
        }
        if line.outcome != CombatImportLineOutcome::Unchanged {
            writes.push(CombatImportWrite {
                line_index,
                id: line.id,
                name: name.to_owned(),
                values,
            });
        }
    }
    check_cancelled(cancellation)?;
    counts.check_capacity(writes.iter().filter(|write| write.id.is_none()).count())?;
    Ok(CombatImportPlan {
        result: ImportedCombatProfiles {
            kind,
            outcome,
            library_revision: format!("{:x}", fingerprint.finalize()),
            lines,
            receipt: None,
        },
        writes,
        names: lookup,
        fingerprint_seed,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Cell {
    Null,
    Number(f64),
    Other,
}

#[derive(Default)]
struct LibraryCounts {
    saved_rows: usize,
    matching_rows: usize,
}

impl LibraryCounts {
    fn check_capacity(&self, additions: usize) -> Result<(), Issue> {
        if self.saved_rows + additions > MAX_SAVED_PROFILES {
            return Err(Issue::new(
                "resource_limit",
                "profile",
                format!(
                    "Clipboard import supports up to {MAX_SAVED_PROFILES} saved profiles, including new rows."
                ),
                false,
            ));
        }
        if self.matching_rows + additions > MAX_MATCHES {
            return Err(Issue::new(
                "resource_limit",
                "profile",
                format!(
                    "Clipboard import supports up to {MAX_MATCHES} rows matching the supplied names, including new rows."
                ),
                false,
            ));
        }
        Ok(())
    }
}

impl CombatImportValues {
    fn cells(self) -> [Cell; 8] {
        let (resistances, geometry) = match self {
            Self::Damage(weights) => (weights, [None; 3]),
            Self::Target {
                resistances,
                speed,
                signature,
                radius,
            } => (resistances, [speed, signature, radius]),
        };
        let [em, thermal, kinetic, explosive] = resistances.map(Cell::Number);
        let [speed, signature, radius] =
            geometry.map(|value| value.map_or(Cell::Null, Cell::Number));
        // Both target constructors and updates reset HP to SQL NULL.
        [
            em,
            thermal,
            kinetic,
            explosive,
            speed,
            signature,
            radius,
            Cell::Null,
        ]
    }

    fn reusable(self) -> CombatProfileRequest {
        match self {
            Self::Damage(weights) => CombatProfileRequest {
                incoming_damage_weights: Some(weights),
                target: None,
            },
            Self::Target {
                resistances,
                speed,
                signature,
                radius,
            } => CombatProfileRequest {
                incoming_damage_weights: None,
                target: Some(TargetProfile {
                    resistances,
                    speed_m_per_s: speed.unwrap_or_default(),
                    signature_radius_m: signature
                        .filter(|&value| value != -1.0 && value != f64::INFINITY),
                    radius_m: radius.unwrap_or_default(),
                    hp: None,
                }),
            },
        }
    }
}

fn scan_library(
    db: &Connection,
    kind: CombatProfileKind,
    lookup: Option<&str>,
    fingerprint: &mut Sha256,
    cancellation: &CancellationToken,
    record: impl FnMut(&str, i64, [Cell; 8]),
) -> Result<LibraryCounts, Issue> {
    check_cancelled(cancellation)?;
    let Some(lookup) = lookup else {
        return Ok(LibraryCounts::default());
    };
    with_lookup_budget(db, cancellation, || {
        read_matching_rows(db, kind, lookup, fingerprint, cancellation, record)
    })
}

pub(super) fn with_lookup_budget<T>(
    db: &Connection,
    cancellation: &CancellationToken,
    read: impl FnOnce() -> Result<T, Issue>,
) -> Result<T, Issue> {
    let token = cancellation.clone();
    let exhausted = Arc::new(AtomicBool::new(false));
    let scan_budget = exhausted.clone();
    let mut ticks = 0;
    db.progress_handler(
        1000,
        Some(move || {
            ticks += 1;
            if ticks >= MAX_SCAN_TICKS {
                scan_budget.store(true, Ordering::Relaxed);
            }
            ticks >= MAX_SCAN_TICKS || token.is_cancelled()
        }),
    )
    .map_err(db_error)?;
    let result = read();
    db.progress_handler(0, None::<fn() -> bool>)
        .map_err(db_error)?;
    if cancellation.is_cancelled() {
        return Err(Issue::new(
            "cancelled",
            "profile",
            "The profile library lookup was cancelled before commit.",
            true,
        ));
    }
    if exhausted.load(Ordering::Relaxed) {
        return Err(Issue::new(
            "resource_limit",
            "profile",
            "The profile library lookup exceeded its SQLite work limit.",
            false,
        ));
    }
    result
}

fn read_matching_rows(
    db: &Connection,
    kind: CombatProfileKind,
    lookup: &str,
    fingerprint: &mut Sha256,
    cancellation: &CancellationToken,
    mut record: impl FnMut(&str, i64, [Cell; 8]),
) -> Result<LibraryCounts, Issue> {
    let (table, columns) = match kind {
        CombatProfileKind::DamagePatterns => ("damagePatterns", ""),
        CombatProfileKind::Targets => (
            "targetResists",
            ", maxVelocity, signatureRadius, radius, hp",
        ),
    };
    let saved_rows: u32 = db
        .query_row(
            &format!("SELECT count(*) FROM (SELECT ID FROM {table} ORDER BY ID LIMIT ?1)"),
            [(MAX_SAVED_PROFILES + 1) as i64],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    let mut counts = LibraryCounts {
        saved_rows: saved_rows as usize,
        ..LibraryCounts::default()
    };
    counts.check_capacity(0)?;
    let columns = format!("emAmount, thermalAmount, kineticAmount, explosiveAmount{columns}");
    let columns: Vec<_> = columns.split(", ").collect();
    // Limit transfer of historical text and blobs in numeric cells. The flag
    // lets the planner reject an oversize touched row without hashing a prefix.
    let mut bounded = Vec::new();
    let mut oversize = Vec::new();
    for column in &columns {
        let too_large =
            format!("typeof({column}) IN ('text','blob') AND octet_length({column}) > ?3");
        bounded.push(format!("CASE WHEN {too_large} THEN NULL ELSE {column} END"));
        oversize.push(format!("({too_large})"));
    }
    let sql = format!(
        "SELECT ID, name, {}, {} FROM {table}
         WHERE (CASE WHEN typeof(name) = 'text' AND octet_length(name) <= ?3 THEN name END)
            COLLATE BINARY IN (SELECT value FROM json_each(?1))
         ORDER BY ID LIMIT ?2",
        oversize.join(" OR "),
        bounded.join(", "),
    );
    let mut statement = db.prepare(&sql).map_err(db_error)?;
    let mut rows = statement
        .query(params![
            lookup,
            (MAX_MATCHES + 1) as i64,
            (2 * NAME_BYTES) as i64
        ])
        .map_err(db_error)?;
    while let Some(row) = rows.next().map_err(db_error)? {
        check_cancelled(cancellation)?;
        counts.matching_rows += 1;
        counts.check_capacity(0)?;
        if row.get(2).map_err(db_error)? {
            return Err(Issue::new(
                "resource_limit",
                "profile",
                "A matching saved combat profile contains an oversized numeric field.",
                false,
            ));
        }
        let id: i64 = row.get(0).map_err(db_error)?;
        let name: String = row.get(1).map_err(db_error)?;
        fingerprint.update(id.to_le_bytes());
        hash_bytes(fingerprint, name.as_bytes());
        let mut cells = [Cell::Null; 8];
        for (index, cell) in cells.iter_mut().take(columns.len()).enumerate() {
            *cell = hash_cell(fingerprint, row.get_ref(index + 3).map_err(db_error)?);
        }
        record(&name, id, cells);
    }
    Ok(counts)
}

fn hash_bytes(fingerprint: &mut Sha256, bytes: &[u8]) {
    fingerprint.update((bytes.len() as u64).to_le_bytes());
    fingerprint.update(bytes);
}

fn hash_cell(fingerprint: &mut Sha256, value: ValueRef<'_>) -> Cell {
    match value {
        ValueRef::Null => {
            fingerprint.update([0]);
            Cell::Null
        }
        ValueRef::Integer(number) => {
            fingerprint.update([1]);
            fingerprint.update(number.to_le_bytes());
            Cell::Number(number as f64)
        }
        ValueRef::Real(number) => {
            fingerprint.update([2]);
            fingerprint.update(number.to_bits().to_le_bytes());
            Cell::Number(number)
        }
        ValueRef::Text(bytes) => {
            fingerprint.update([3]);
            hash_bytes(fingerprint, bytes);
            Cell::Other
        }
        ValueRef::Blob(bytes) => {
            fingerprint.update([4]);
            hash_bytes(fingerprint, bytes);
            Cell::Other
        }
    }
}
