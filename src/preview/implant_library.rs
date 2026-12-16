use std::sync::Arc;

use rusqlite::{OptionalExtension, Row, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Change, FitEdit, Issue, Preview, eft::is_pyfa_whitespace, fit_files::MAX_FILE_BYTES,
    profile_storage::db_error,
};
use crate::{Fit, FitImplant, TypeId, refine_data::HIGH_GRADE_CRYSTALS, refine_tank::crystal_slot};

pub(super) const NAME_BYTES: usize = 4096;
pub(super) const IMPLANT_CATEGORY_ID: u32 = 20;
const EXPORT_HEADER: &str = "# Exported from pyfa\n#\n# Values are in following format:\n# [Implant Set name]\n# [Implant name]\n# [Implant name]\n# ...\n\n";

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseSavedImplantSets {
    pub profile: u64,
    pub after_id: Option<i64>,
    /// 1 to 100 sets, default 50.
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectSavedImplantSet {
    pub profile: u64,
    pub set_id: i64,
    pub after_implant_id: Option<i64>,
    /// 1 to 100 implant links, default 50.
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportSavedImplantSets {
    pub profile: u64,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedImplantSet {
    pub id: i64,
    /// Saved name, verbatim. Null if missing, unreadable or over 4096 UTF-8 bytes.
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<Issue>,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedImplantSetPage {
    pub entries: Vec<SavedImplantSet>,
    pub next_after_id: Option<i64>,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedImplantSetDetail {
    pub set: SavedImplantSet,
    pub implants: Vec<SavedImplantSetRow>,
    pub next_after_implant_id: Option<i64>,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedImplantSetRow {
    pub implant_id: i64,
    pub type_id: Option<i64>,
    pub active: Option<bool>,
    /// English catalog name when the type resolves to an implant.
    pub name: Option<Arc<str>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<Issue>,
}

#[derive(Serialize, JsonSchema)]
pub struct ExportedSavedImplantSets {
    pub entries: usize,
    pub text: String,
}

fn default_limit() -> usize {
    50
}

fn check_limit(limit: usize) -> Result<(), Issue> {
    if !(1..=100).contains(&limit) {
        return Err(Issue::new(
            "invalid_page",
            "limit",
            "Use a limit from 1 to 100.",
            false,
        ));
    }
    Ok(())
}

// Saved-set text and profile captures have a narrower scope than typed fit comparisons.
pub(super) fn supported_saved_crystal(type_id: TypeId) -> bool {
    HIGH_GRADE_CRYSTALS.contains(&type_id) || type_id == crate::refine_data::LOW_GRADE_CRYSTAL_OMEGA
}

pub(super) fn normalize_crystal_kestrel(mut fit: Fit) -> Result<Fit, Issue> {
    crate::refine_tank::check_crystal_repair(&fit).map_err(Issue::from)?;
    let mut implants = std::mem::take(&mut fit.implants);
    let mut normalized = super::fleet::normalize_fit(fit)?;
    for implant in &mut implants {
        implant.active.get_or_insert(true);
    }
    normalized.implants = implants;
    Ok(normalized)
}

pub(super) fn add_crystal(implants: &mut Vec<FitImplant>, type_id: TypeId) -> Option<FitImplant> {
    let slot = crystal_slot(type_id);
    let replaced = implants
        .iter()
        .position(|implant| crystal_slot(implant.type_id) == slot)
        .map(|position| implants.remove(position));
    implants.push(FitImplant {
        type_id,
        active: Some(true),
    });
    replaced
}

fn fitted_implant(implants: &[FitImplant], type_id: TypeId, field: String) -> Result<usize, Issue> {
    implants
        .iter()
        .position(|implant| implant.type_id == type_id)
        .ok_or_else(|| {
            Issue::new(
                "implant_not_fitted",
                field,
                format!("Implant {type_id} is absent from the fit."),
                false,
            )
        })
}

pub(super) fn edit_fit_implants(
    fit: &mut Fit,
    edit: FitEdit,
    index: usize,
    source_before: Option<crate::ImplantSource>,
) -> Result<Change, Issue> {
    let field = |name| format!("edits[{index}].{name}");
    let selected_positions = |ids: &[TypeId], implants: &[FitImplant]| {
        if ids.len() > HIGH_GRADE_CRYSTALS.len()
            || ids
                .iter()
                .enumerate()
                .any(|(position, id)| ids[..position].contains(id))
        {
            return Err(Issue::new(
                "invalid_implant_selection",
                field("type_ids"),
                "Select up to six distinct fitted implants.",
                false,
            ));
        }
        ids.iter()
            .map(|&type_id| fitted_implant(implants, type_id, field("type_ids")))
            .collect::<Result<Vec<_>, _>>()
    };
    let implants_before = fit.implants.clone();
    match edit {
        FitEdit::AddImplant { type_id } => {
            if crystal_slot(type_id).is_none()
                || source_before.is_some() && !HIGH_GRADE_CRYSTALS.contains(&type_id)
            {
                return Err(Issue::new(
                    "unsupported_implant_type",
                    field("type_id"),
                    if source_before.is_some() {
                        "Select a High-grade Crystal implant for a saved Kestrel."
                    } else {
                        "Select a High-, Mid- or Low-grade Crystal implant."
                    },
                    false,
                ));
            }
            if !fit
                .implants
                .iter()
                .any(|implant| implant.type_id == type_id)
            {
                add_crystal(&mut fit.implants, type_id);
            }
        }
        FitEdit::SetImplantVariation {
            main_type_id,
            type_id,
        } => {
            let position = fitted_implant(&fit.implants, main_type_id, field("main_type_id"))?;
            if crystal_slot(main_type_id) != crystal_slot(type_id) {
                return Err(Issue::new(
                    "unsupported_implant_variation",
                    field("type_id"),
                    format!(
                        "Select another grade of the fitted Crystal implant {main_type_id}. Read its variation_type_ids with inspect_catalog_item."
                    ),
                    false,
                ));
            }
            if main_type_id != type_id {
                // Pyfa removes the old implant and appends its replacement without enabling it.
                let mut implant = fit.implants.remove(position);
                implant.type_id = type_id;
                fit.implants.push(implant);
            }
        }
        FitEdit::RemoveImplants { type_ids } => {
            selected_positions(&type_ids, &fit.implants)?;
            fit.implants
                .retain(|implant| !type_ids.contains(&implant.type_id));
        }
        FitEdit::ToggleImplantStates {
            main_type_id,
            type_ids,
        } => {
            let main = fitted_implant(&fit.implants, main_type_id, field("main_type_id"))?;
            let active = !fit.implants[main].active.unwrap_or(true);
            let mut positions = selected_positions(&type_ids, &fit.implants)?;
            if !positions.contains(&main) {
                positions.push(main);
            }
            for position in positions {
                fit.implants[position].active = Some(active);
            }
        }
        _ => unreachable!("expected a direct implant edit"),
    }
    Ok(Change::Implants {
        implants_before,
        implants_after: fit.implants.clone(),
        source_before,
        source_after: source_before.map(|_| crate::ImplantSource::Fit),
    })
}

fn read_set(row: &Row<'_>) -> rusqlite::Result<SavedImplantSet> {
    let id = row.get(0)?;
    let name = row
        .get::<_, Option<String>>(1)
        .ok()
        .flatten()
        .filter(|name| name.len() <= NAME_BYTES);
    let issues = if name.is_none() {
        vec![Issue::new(
            "set_name_unavailable",
            "name",
            format!(
                "The name for saved implant set {id} is absent, unreadable or exceeds 4096 UTF-8 bytes."
            ),
            false,
        )]
    } else {
        Vec::new()
    };
    Ok(SavedImplantSet { id, name, issues })
}

impl Preview {
    pub(super) fn apply_saved_implant_set(
        &self,
        fit: &mut Fit,
        profile: u64,
        set_id: i64,
        index: usize,
    ) -> Result<Change, Issue> {
        let field = |name: &str| format!("edits[{index}].{name}");
        let set = self
            .inspect_saved_implant_set(InspectSavedImplantSet {
                profile,
                set_id,
                after_implant_id: None,
                limit: HIGH_GRADE_CRYSTALS.len(),
            })
            .map_err(|mut issue| {
                issue.field = field(if issue.code == "implant_set_not_found" {
                    "set_id"
                } else {
                    "profile"
                });
                issue
            })?;
        if set.next_after_implant_id.is_some() {
            return Err(Issue::new(
                "unsupported_implant_set",
                field("set_id"),
                "Use a saved set with up to six distinct High-grade Crystal implants.",
                false,
            ));
        }
        let mut types = Vec::with_capacity(set.implants.len());
        for row in set.implants {
            let id = row.type_id.and_then(|id| id.try_into().ok());
            let Some(id) = id.filter(|_| row.name.is_some()) else {
                return Err(Issue::new(
                    "implant_type_unavailable",
                    field("set_id"),
                    format!(
                        "Saved implant link {} has no resolved implant type.",
                        row.implant_id
                    ),
                    false,
                ));
            };
            if !HIGH_GRADE_CRYSTALS.contains(&id) || types.contains(&id) {
                return Err(Issue::new(
                    "unsupported_implant_set",
                    field("set_id"),
                    format!(
                        "Saved implant link {} must be a distinct High-grade Crystal.",
                        row.implant_id
                    ),
                    false,
                ));
            }
            types.push(id);
        }

        let mut added_type_ids = Vec::new();
        let mut already_fitted_type_ids = Vec::new();
        let mut replaced_implants = Vec::new();
        for type_id in types {
            if fit
                .implants
                .iter()
                .any(|implant| implant.type_id == type_id)
            {
                already_fitted_type_ids.push(type_id);
                continue;
            }
            if let Some(replaced) = add_crystal(&mut fit.implants, type_id) {
                replaced_implants.push(replaced);
            }
            added_type_ids.push(type_id);
        }
        Ok(Change::ImplantSet {
            set_id,
            added_type_ids,
            already_fitted_type_ids,
            replaced_implants,
        })
    }

    pub fn browse_saved_implant_sets(
        &self,
        request: BrowseSavedImplantSets,
    ) -> Result<SavedImplantSetPage, Issue> {
        check_limit(request.limit)?;
        self.profiles()?.get(request.profile)?.read_snapshot(|db| {
            let mut statement = db
                .prepare(
                    "SELECT ID, CASE WHEN octet_length(name) <= ?1 THEN name END
                 FROM implantSets WHERE ID >= ?2 AND ID IS NOT ?3 ORDER BY ID LIMIT ?4",
                )
                .map_err(db_error)?;
            let mut entries = statement
                .query_map(
                    params![
                        (2 * NAME_BYTES) as i64,
                        request.after_id.unwrap_or(i64::MIN),
                        request.after_id,
                        (request.limit + 1) as i64
                    ],
                    read_set,
                )
                .map_err(db_error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(db_error)?;
            let next_after_id = if entries.len() > request.limit {
                entries.truncate(request.limit);
                entries.last().map(|entry| entry.id)
            } else {
                None
            };
            Ok(SavedImplantSetPage {
                entries,
                next_after_id,
            })
        })
    }

    pub fn inspect_saved_implant_set(
        &self,
        request: InspectSavedImplantSet,
    ) -> Result<SavedImplantSetDetail, Issue> {
        check_limit(request.limit)?;
        self.profiles()?.get(request.profile)?.read_snapshot(|db| {
            let set = db.query_row(
                "SELECT ID, CASE WHEN octet_length(name) <= ?1 THEN name END FROM implantSets WHERE ID=?2",
                params![(2 * NAME_BYTES) as i64, request.set_id],
                read_set,
            ).optional().map_err(db_error)?.ok_or_else(|| Issue::new(
                "implant_set_not_found", "set_id", "The attached profile has no saved implant set with this ID.",
                false,
            ))?;
            let mut statement = db.prepare(
                "SELECT links.implantID, implants.itemID, implants.active
                 FROM implantSetMap AS links LEFT JOIN implants ON implants.ID=links.implantID
                 WHERE links.setID=?1 AND links.implantID >= ?2 AND links.implantID IS NOT ?3
                 ORDER BY links.implantID LIMIT ?4",
            ).map_err(db_error)?;
            let mut rows = statement.query(params![
                request.set_id, request.after_implant_id.unwrap_or(i64::MIN),
                request.after_implant_id, (request.limit + 1) as i64,
            ]).map_err(db_error)?;
            let mut implants = Vec::new();
            while let Some(row) = rows.next().map_err(db_error)? {
                let implant_id = row.get(0).map_err(db_error)?;
                let type_id = row.get::<_, Option<i64>>(1).ok().flatten();
                let active = row.get::<_, Option<bool>>(2).ok().flatten();
                let name = type_id.and_then(|id| self.saved_implant_name(id)).cloned();
                let mut issues = Vec::new();
                if name.is_none() {
                    issues.push(Issue::new("implant_type_unavailable", "type_id",
                        "This saved link has no readable type ID or the type does not resolve to an implant.", false));
                }
                if active.is_none() {
                    issues.push(Issue::new("implant_state_unavailable", "active",
                        "This saved link has no readable enabled state.", false));
                }
                implants.push(SavedImplantSetRow { implant_id, type_id, active, name, issues });
            }
            let next_after_implant_id = if implants.len() > request.limit {
                implants.truncate(request.limit);
                implants.last().map(|row| row.implant_id)
            } else {
                None
            };
            Ok(SavedImplantSetDetail { set, implants, next_after_implant_id })
        })
    }

    fn saved_implant_name(&self, id: i64) -> Option<&Arc<str>> {
        self.browse_index
            .item(id.try_into().ok()?)
            .filter(|item| item.category_id == IMPLANT_CATEGORY_ID)
            .map(|item| &item.name)
    }

    pub async fn export_saved_implant_sets(
        self: &Arc<Self>,
        request: ExportSavedImplantSets,
        cancellation: CancellationToken,
    ) -> Result<ExportedSavedImplantSets, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        let preview = self.clone();
        tokio::task::spawn_blocking(move || {
            let cancelled = || Issue::new("cancelled", "profile", "Implant set export was cancelled.", true);
            if cancellation.is_cancelled() {
                return Err(cancelled());
            }
            let result = attachment.read_snapshot(|db| {
                let token = cancellation.clone();
                db.progress_handler(1000, Some(move || token.is_cancelled())).map_err(db_error)?;
                let mut statement = db.prepare(
                    "SELECT sets.ID, CASE WHEN typeof(sets.name) = 'text' AND octet_length(sets.name) <= ?1 THEN sets.name END,
                        coalesce(typeof(sets.name) = 'text' AND octet_length(sets.name) > ?1, 0),
                        links.implantID, implants.itemID
                     FROM implantSets AS sets
                     LEFT JOIN implantSetMap AS links ON links.setID=sets.ID
                     LEFT JOIN implants ON implants.ID=links.implantID
                     ORDER BY sets.ID, links.implantID",
                ).map_err(db_error)?;
                let mut rows = statement.query([(2 * MAX_FILE_BYTES) as i64]).map_err(db_error)?;
                let mut entries: Vec<(String, String)> = Vec::new();
                let mut last_set = None;
                let mut bytes = EXPORT_HEADER.len();
                while let Some(row) = rows.next().map_err(db_error)? {
                    if cancellation.is_cancelled() {
                        return Err(cancelled());
                    }
                    let set_id: i64 = row.get(0).map_err(db_error)?;
                    if last_set != Some(set_id) {
                        let name = export_set_name(row, set_id)?;
                        if !entries.is_empty() {
                            bytes += 2;
                        }
                        bytes += name.len() + 2;
                        if bytes > MAX_FILE_BYTES {
                            return Err(export_limit(set_id, None));
                        }
                        entries.push((name, String::new()));
                        last_set = Some(set_id);
                    }
                    let implant_id: Option<i64> = row.get(3).map_err(db_error)?;
                    if let Some(implant_id) = implant_id {
                        let item_name = row.get::<_, Option<i64>>(4).ok().flatten()
                            .and_then(|id| preview.saved_implant_name(id))
                            .ok_or_else(|| Issue::new("implant_type_unavailable", "profile",
                                format!("Cannot export saved set {set_id}: implant link {implant_id} has no resolved implant type."), false))?;
                        bytes += item_name.len() + 1;
                        if bytes > MAX_FILE_BYTES {
                            return Err(export_limit(set_id, Some(implant_id)));
                        }
                        let (_, body) = entries.last_mut().expect("active implant set");
                        body.push('\n');
                        body.push_str(item_name);
                    }
                }
                // Pyfa sorts set names stably and keeps each saved relationship's order.
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                let count = entries.len();
                let mut text = String::with_capacity(bytes);
                text.push_str(EXPORT_HEADER);
                for (index, (name, body)) in entries.into_iter().enumerate() {
                    if index > 0 {
                        text.push_str("\n\n");
                    }
                    text.push('[');
                    text.push_str(&name);
                    text.push(']');
                    text.push_str(&body);
                }
                text.truncate(text.trim_end_matches(is_pyfa_whitespace).len());
                Ok(ExportedSavedImplantSets { entries: count, text })
            });
            if cancellation.is_cancelled() {
                return Err(cancelled());
            }
            result
        })
        .await
        .map_err(|_| Issue::new("export_failed", "profile", "The implant set export worker stopped.", true))?
    }
}

fn export_set_name(row: &Row<'_>, set_id: i64) -> Result<String, Issue> {
    if row.get::<_, bool>(2).map_err(db_error)? {
        return Err(export_limit(set_id, None));
    }
    row.get::<_, String>(1).map_err(|_| {
        Issue::new(
            "set_name_unavailable",
            "profile",
            format!("Cannot export saved implant set {set_id}: its name is missing or unreadable."),
            false,
        )
    })
}

fn export_limit(set_id: i64, implant_id: Option<i64>) -> Issue {
    let location = match implant_id {
        Some(implant_id) => format!("implant link {implant_id} in saved set {set_id}"),
        None => format!("the name of saved set {set_id}"),
    };
    Issue::new(
        "resource_limit",
        "profile",
        format!(
            "The complete implant set text exceeds 64 KiB at {location}. Use browse_saved_implant_sets and inspect_saved_implant_set to read pages."
        ),
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_saved_implant_set_name_is_unavailable() {
        // The current Pyfa table requires a name. Exercise the defensive NULL
        // branch with a synthetic result row.
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let issue = db
            .query_row("SELECT 42, NULL, 0", [], |row| {
                Ok(export_set_name(row, row.get(0)?))
            })
            .unwrap()
            .unwrap_err();
        assert_eq!(issue.code, "set_name_unavailable");
        assert!(issue.detail.contains("saved implant set 42"));
    }
}
