//! Pyfa's clipboard format for a saved implant set library.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use rusqlite::{Connection, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Issue, Preview, content_hash, eft,
    fit_files::MAX_FILE_BYTES,
    implant_library::{IMPLANT_CATEGORY_ID, NAME_BYTES},
    profile_storage::{db_error, managed_save::validate_operation_id},
};
use crate::{TypeId, refine_tank::crystal_slot};

const MAX_LINES: usize = 128;
const MAX_BLOCKS: usize = 32;
const MAX_SAVED_SETS: i64 = 4096;
const MAX_MATCHED_ROWS: i64 = 1024;
const SCAN_PROGRESS_INTERVAL: i32 = 1000;
const MAX_SCAN_TICKS: u32 = 512;

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(extend("type" = "object"))]
pub enum ImportSavedImplantSets {
    Preview {
        profile: u64,
        /// English clipboard text, up to 64 KiB and 128 lines.
        text: String,
    },
    Commit {
        profile: u64,
        profile_generation: String,
        operation_id: String,
        expected_library_revision: String,
        /// The same clipboard text sent for preview.
        text: String,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ImportedSavedImplantSets {
    pub outcome: ImportOutcome,
    /// Fingerprint of the exact clipboard text and the named sets' committed rows.
    pub library_revision: String,
    pub blocks: Vec<ImportedBlock>,
    pub lines: Vec<ImportedLine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<ImplantImportReceipt>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImportOutcome {
    Preview,
    Committed,
    Partial,
    Unchanged,
    NoSets,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ImportedBlock {
    /// One-based line containing this set header.
    pub line: usize,
    pub name: String,
    pub outcome: BlockOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_id: Option<i64>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlockOutcome {
    Create,
    Merge,
    Unchanged,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ImportedLine {
    /// One-based line containing this entry.
    pub line: usize,
    pub outcome: LineOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_id: Option<TypeId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occupied_by_type_id: Option<TypeId>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LineOutcome {
    Accepted,
    Duplicate,
    SlotOccupied,
    MissingHeader,
    UnknownItem,
    NotImplant,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ImplantImportReceipt {
    pub operation_id: String,
    pub profile_generation: String,
    pub backup_id: String,
    pub backup_sha256: String,
}

pub(super) struct LibraryCommit<'a> {
    pub profile_generation: &'a str,
    pub operation_id: &'a str,
    pub expected_revision: &'a str,
    pub text: &'a str,
}

#[derive(Default)]
pub(super) struct Clipboard<'a> {
    text: &'a str,
    pub names: BTreeSet<&'a str>,
    blocks: Vec<ClipboardBlock<'a>>,
    before_header: Vec<ImportedLine>,
}

struct ClipboardBlock<'a> {
    name: &'a str,
    line: usize,
    implants: Vec<(ImportedLine, Option<i64>)>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct SavedSet {
    pub name: String,
    pub implants: Vec<SavedImplant>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct SavedImplant {
    pub id: i64,
    pub type_id: Option<i64>,
    pub active: Option<i64>,
}

pub(super) type Library = BTreeMap<i64, SavedSet>;

pub(super) struct ImportPlan {
    pub result: ImportedSavedImplantSets,
    pub additions: Vec<Vec<TypeId>>,
}

impl ImportedLine {
    fn new(line: usize, outcome: LineOutcome, type_id: Option<TypeId>) -> Self {
        Self {
            line,
            outcome,
            type_id,
            occupied_by_type_id: None,
        }
    }
}

impl ImportPlan {
    pub(super) fn commit_outcome(&self) -> ImportOutcome {
        if self.result.blocks.is_empty() {
            ImportOutcome::NoSets
        } else if self
            .result
            .blocks
            .iter()
            .all(|block| block.outcome == BlockOutcome::Unchanged)
        {
            ImportOutcome::Unchanged
        } else if self.result.lines.iter().any(|line| {
            matches!(
                line.outcome,
                LineOutcome::MissingHeader | LineOutcome::UnknownItem | LineOutcome::NotImplant
            )
        }) {
            ImportOutcome::Partial
        } else {
            ImportOutcome::Committed
        }
    }
}

fn cancelled() -> Issue {
    Issue::new(
        "cancelled",
        "profile",
        "Implant set import was cancelled before commit.",
        true,
    )
}

fn check_text(text: &str) -> Result<(), Issue> {
    if text.len() > MAX_FILE_BYTES || eft::lines(text).take(MAX_LINES + 1).count() > MAX_LINES {
        return Err(Issue::new(
            "resource_limit",
            "text",
            format!("Use up to {MAX_FILE_BYTES} UTF-8 bytes and {MAX_LINES} clipboard lines."),
            false,
        ));
    }
    if text.contains('\0') {
        return Err(Issue::new(
            "invalid_implant_set_text",
            "text",
            "Use clipboard text without NUL.",
            false,
        ));
    }
    Ok(())
}

impl Preview {
    pub async fn import_saved_implant_sets(
        self: &Arc<Self>,
        request: ImportSavedImplantSets,
        cancellation: &CancellationToken,
    ) -> Result<ImportedSavedImplantSets, Issue> {
        let (profile, text) = match &request {
            ImportSavedImplantSets::Preview { profile, text }
            | ImportSavedImplantSets::Commit { profile, text, .. } => (*profile, text),
        };
        check_text(text)?;
        let attachment = self.profiles()?.get(profile)?;
        let coordinator = if let ImportSavedImplantSets::Commit { operation_id, .. } = &request {
            validate_operation_id(operation_id)?;
            Some(
                self.offline_registration_for(&attachment)?
                    .coordinator
                    .clone(),
            )
        } else {
            None
        };
        if cancellation.is_cancelled() {
            return Err(cancelled());
        }
        let permit = self
            .implant_set_imports
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                Issue::new(
                    "profile_busy",
                    "profile",
                    "Other implant set imports are running. Retry shortly.",
                    true,
                )
            })?;
        let cancellation = cancellation.clone();
        let preview = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match request {
                ImportSavedImplantSets::Preview { text, .. } => {
                    let clipboard = preview.parse_implant_sets(&text)?;
                    let library = attachment
                        .read_snapshot(|db| read_library(db, &clipboard.names, &cancellation))?;
                    let plan = preview.plan_implant_sets(clipboard, &library)?;
                    if cancellation.is_cancelled() {
                        return Err(cancelled());
                    }
                    Ok(plan.result)
                }
                ImportSavedImplantSets::Commit {
                    profile_generation,
                    operation_id,
                    expected_library_revision,
                    text,
                    ..
                } => coordinator
                    .expect("commit resolved its registration")
                    .import_implant_sets(
                        &preview,
                        LibraryCommit {
                            profile_generation: &profile_generation,
                            operation_id: &operation_id,
                            expected_revision: &expected_library_revision,
                            text: &text,
                        },
                        &cancellation,
                    ),
            }
        })
        .await
        .map_err(super::offline_mcp::join_error)?
    }

    pub(super) fn parse_implant_sets<'a>(&self, text: &'a str) -> Result<Clipboard<'a>, Issue> {
        let mut clipboard = Clipboard {
            text,
            ..Clipboard::default()
        };
        for (index, line) in eft::lines(text).enumerate() {
            let number = index + 1;
            let line = line.trim_matches(eft::is_pyfa_whitespace);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(name) = line
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
            {
                if name.len() > NAME_BYTES || clipboard.blocks.len() == MAX_BLOCKS {
                    return Err(Issue::new(
                        "resource_limit",
                        "text",
                        format!(
                            "Use up to {MAX_BLOCKS} set headers with names of up to {NAME_BYTES} UTF-8 bytes."
                        ),
                        false,
                    ));
                }
                clipboard.names.insert(name);
                clipboard.blocks.push(ClipboardBlock {
                    name,
                    line: number,
                    implants: Vec::new(),
                });
                continue;
            }
            let Some(block) = clipboard.blocks.last_mut() else {
                clipboard.before_header.push(ImportedLine::new(
                    number,
                    LineOutcome::MissingHeader,
                    None,
                ));
                continue;
            };
            let type_id = self.catalog.type_id(eft::port_type_name(line));
            let (outcome, slot) = match type_id {
                None => (LineOutcome::UnknownItem, None),
                Some(type_id) => {
                    if let Some(slot) = self.saved_implant_slot(type_id) {
                        if crystal_slot(type_id).is_none() {
                            return Err(Issue::new(
                                "unsupported_implant_set_import",
                                "text",
                                format!(
                                    "Line {number} is outside the qualified Crystal clipboard scope."
                                ),
                                false,
                            ));
                        }
                        (LineOutcome::Accepted, Some(slot))
                    } else {
                        (LineOutcome::NotImplant, None)
                    }
                }
            };
            block
                .implants
                .push((ImportedLine::new(number, outcome, type_id), slot));
        }
        Ok(clipboard)
    }

    fn saved_implant_slot(&self, type_id: TypeId) -> Option<i64> {
        let item = self.browse_index.item(type_id)?;
        if item.category_id == IMPLANT_CATEGORY_ID {
            self.browse_index.implant_slot(type_id)
        } else {
            None
        }
    }

    pub(super) fn plan_implant_sets(
        &self,
        clipboard: Clipboard<'_>,
        library: &Library,
    ) -> Result<ImportPlan, Issue> {
        let library_revision = library_revision(clipboard.text, library)?;
        // Pyfa snapshots the name lookup once. Last saved ID wins for names
        // already present. Repeated new names create separate independent sets.
        let saved_by_name: BTreeMap<_, _> = library
            .iter()
            .map(|(&id, set)| (set.name.as_str(), id))
            .collect();
        let mut saved_slots = BTreeMap::new();
        for &id in saved_by_name.values() {
            let mut slots = BTreeMap::new();
            for row in &library[&id].implants {
                let resolved = row
                    .type_id
                    .and_then(|type_id| TypeId::try_from(type_id).ok())
                    .and_then(|type_id| {
                        self.saved_implant_slot(type_id).map(|slot| (slot, type_id))
                    });
                let Some((slot, type_id)) = resolved.filter(|_| matches!(row.active, Some(0 | 1)))
                else {
                    return Err(unsupported_saved_set(id));
                };
                if slots.insert(slot, type_id).is_some() {
                    return Err(unsupported_saved_set(id));
                }
            }
            saved_slots.insert(id, slots);
        }
        let mut blocks = Vec::new();
        let mut additions = Vec::new();
        let mut lines = clipboard.before_header;
        for block in clipboard.blocks {
            let set_id = saved_by_name.get(block.name).copied();
            let mut incoming_slots = BTreeMap::new();
            let mut accepted = Vec::new();
            for (mut entry, slot) in block.implants {
                if let (Some(type_id), Some(slot)) = (entry.type_id, slot) {
                    // The temporary clipboard set applies its slot rule
                    // before merging into the original saved set.
                    let occupant = claim_slot(&mut incoming_slots, slot, type_id).or_else(|| {
                        let slots = saved_slots.get_mut(&set_id?)?;
                        claim_slot(slots, slot, type_id)
                    });
                    if let Some(occupant) = occupant {
                        entry.outcome = if occupant == type_id {
                            LineOutcome::Duplicate
                        } else {
                            LineOutcome::SlotOccupied
                        };
                        entry.occupied_by_type_id = Some(occupant);
                    } else {
                        accepted.push(type_id);
                    }
                }
                lines.push(entry);
            }
            let outcome = if set_id.is_none() {
                BlockOutcome::Create
            } else if accepted.is_empty() {
                BlockOutcome::Unchanged
            } else {
                BlockOutcome::Merge
            };
            blocks.push(ImportedBlock {
                line: block.line,
                name: block.name.to_owned(),
                outcome,
                set_id,
            });
            additions.push(accepted);
        }
        Ok(ImportPlan {
            result: ImportedSavedImplantSets {
                outcome: ImportOutcome::Preview,
                library_revision,
                blocks,
                lines,
                receipt: None,
            },
            additions,
        })
    }
}

fn claim_slot(slots: &mut BTreeMap<i64, TypeId>, slot: i64, implant: TypeId) -> Option<TypeId> {
    use std::collections::btree_map::Entry;
    match slots.entry(slot) {
        Entry::Occupied(entry) => Some(*entry.get()),
        Entry::Vacant(entry) => {
            entry.insert(implant);
            None
        }
    }
}

fn unsupported_saved_set(id: i64) -> Issue {
    Issue::new(
        "unsupported_implant_set_import",
        "profile",
        format!(
            "Saved implant set {id} has an unresolved implant, invalid state or repeated slot."
        ),
        false,
    )
}

pub(super) fn library_revision(text: &str, library: &Library) -> Result<String, Issue> {
    Ok(format!(
        "{:x}",
        content_hash(
            &("rufa.implant_library.v1", text, library),
            "library_revision"
        )?
    ))
}

pub(super) fn read_library(
    db: &Connection,
    names: &BTreeSet<&str>,
    cancellation: &CancellationToken,
) -> Result<Library, Issue> {
    if cancellation.is_cancelled() {
        return Err(cancelled());
    }
    if names.is_empty() {
        return Ok(Library::new());
    }
    let token = cancellation.clone();
    let exhausted = Arc::new(AtomicBool::new(false));
    let scan_budget = Arc::clone(&exhausted);
    let mut ticks = 0;
    db.progress_handler(
        SCAN_PROGRESS_INTERVAL,
        Some(move || {
            ticks += 1;
            if ticks >= MAX_SCAN_TICKS {
                scan_budget.store(true, Ordering::Relaxed);
            }
            ticks >= MAX_SCAN_TICKS || token.is_cancelled()
        }),
    )
    .map_err(db_error)?;
    let result = read_named_sets(db, names);
    db.progress_handler(0, None::<fn() -> bool>)
        .map_err(db_error)?;
    if cancellation.is_cancelled() {
        return Err(cancelled());
    }
    if exhausted.load(Ordering::Relaxed) {
        return Err(Issue::new(
            "resource_limit",
            "profile",
            "The saved implant set lookup exceeded its SQLite work limit.",
            false,
        ));
    }
    result
}

fn read_named_sets(db: &Connection, names: &BTreeSet<&str>) -> Result<Library, Issue> {
    // Pyfa's table has no index on name. Stop at the first row past the scan
    // budget before attempting a name lookup or joining saved implant links.
    let oversized: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM implantSets ORDER BY ID LIMIT 1 OFFSET ?1)",
            [MAX_SAVED_SETS],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if oversized {
        return Err(Issue::new(
            "resource_limit",
            "profile",
            format!("Clipboard import supports libraries with up to {MAX_SAVED_SETS} saved sets."),
            false,
        ));
    }
    let names = serde_json::to_string(names).map_err(|error| {
        Issue::new("invalid_implant_set_text", "text", error.to_string(), false)
    })?;
    let mut statement = db
        .prepare(
            "SELECT sets.ID, sets.name, links.implantID,
                    CASE WHEN typeof(implants.itemID) = 'integer' THEN implants.itemID END,
                    CASE WHEN typeof(implants.active) = 'integer' THEN implants.active END
         FROM implantSets AS sets
         LEFT JOIN implantSetMap AS links ON links.setID=sets.ID
         LEFT JOIN implants ON implants.ID=links.implantID
         WHERE (CASE WHEN typeof(sets.name) = 'text' AND octet_length(sets.name) <= ?3
                     THEN sets.name END) COLLATE BINARY IN (SELECT value FROM json_each(?1))
         ORDER BY sets.ID, links.implantID LIMIT ?2",
        )
        .map_err(db_error)?;
    let mut rows = statement
        // The fastest growing UTF-16 representation uses two bytes per byte
        // of UTF-8. The SQL guard avoids materializing oversized legacy values.
        .query(params![
            names,
            MAX_MATCHED_ROWS + 1,
            (2 * NAME_BYTES) as i64
        ])
        .map_err(db_error)?;
    let mut library = Library::new();
    let mut count = 0;
    while let Some(row) = rows.next().map_err(db_error)? {
        count += 1;
        if count > MAX_MATCHED_ROWS {
            return Err(Issue::new(
                "resource_limit",
                "profile",
                "Too many saved rows match the clipboard set names.",
                false,
            ));
        }
        let set_id = row.get(0).map_err(db_error)?;
        let set = match library.entry(set_id) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => entry.insert(SavedSet {
                name: row.get(1).map_err(db_error)?,
                implants: Vec::new(),
            }),
        };
        if let Some(id) = row.get(2).map_err(db_error)? {
            set.implants.push(SavedImplant {
                id,
                type_id: row.get(3).map_err(db_error)?,
                active: row.get(4).map_err(db_error)?,
            });
        }
    }
    Ok(library)
}
