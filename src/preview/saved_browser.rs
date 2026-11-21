//! Bounded, read-only access to saved fit headers. Capture support is independent.
use super::{
    Preview,
    catalog_browse::{BrowseIndex, CatalogItem},
    model::Issue,
    profile_storage,
    profiles::Attachment,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseSavedFits {
    pub profile: u64,
    /// All whitespace-separated tokens must occur in the fit or full ship name, case-insensitively.
    pub text: Option<String>,
    pub ship_type_id: Option<i64>,
    /// Match saved module item IDs, including projected and offline rows.
    pub module_filter: Option<SavedModuleFilter>,
    /// Resume after this fit ID. Results are ordered by ID, not Pyfa's displayed order.
    #[serde(default)]
    pub after_id: Option<i64>,
    /// Maximum returned rows, 1 through 100; defaults to 50.
    #[serde(default = "default_limit")]
    pub limit: usize,
}
fn default_limit() -> usize {
    50
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SavedModuleFilter {
    /// Match any of at most 32 stored module item IDs.
    AnyOf {
        #[schemars(length(max = 32))]
        type_ids: Vec<i64>,
    },
    /// Use all members of Pyfa's Command Burst group.
    CommandBursts {},
}

#[derive(Serialize, JsonSchema)]
pub struct SavedFit {
    pub fit_id: i64,
    pub name: Option<String>,
    pub name_oversize: bool,
    pub ship_type_id: Option<i64>,
    /// Pinned catalog name for the saved type, when resolved by this view.
    pub ship_name: Option<String>,
    pub notes: Option<String>,
    pub notes_oversize: bool,
    pub booster: Option<i64>,
    pub created: Option<String>,
    pub modified: Option<String>,
    /// Seconds since the Unix epoch, including fractions stored by Pyfa.
    pub timestamp: Option<f64>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SavedFitTimeSource {
    Modified,
    Created,
    Timestamp,
}

impl SavedFit {
    pub(super) fn modified_source(&self) -> Option<SavedFitTimeSource> {
        if self.modified.is_some() {
            Some(SavedFitTimeSource::Modified)
        } else if self.created.is_some() {
            Some(SavedFitTimeSource::Created)
        } else {
            self.timestamp
                .filter(|value| value.is_finite())
                .map(|_| SavedFitTimeSource::Timestamp)
        }
    }

    fn recent_modified_source(&self) -> Option<SavedFitTimeSource> {
        let field = self.modified_source()?;
        // The pinned Windows Pyfa's datetime.fromtimestamp rounds to microseconds
        // and uses the Windows CRT's nonnegative, bounded seconds range.
        if cfg!(windows)
            && matches!(field, SavedFitTimeSource::Timestamp)
            && self
                .timestamp
                .is_some_and(|time| !(-0.000_000_5..32_536_800_000.0).contains(&time))
        {
            return None;
        }
        Some(field)
    }

    fn catalog_type<'a>(&self, catalog: &'a BrowseIndex) -> Option<&'a CatalogItem> {
        self.ship_type_id
            .and_then(|id| u32::try_from(id).ok())
            .and_then(|type_id| catalog.item(type_id))
    }
}

#[derive(Serialize, JsonSchema)]
pub struct SavedFitPage {
    pub source_state: &'static str,
    pub items: Vec<SavedFit>,
    /// Resume from this ID; null means the scan reached the end at this snapshot.
    pub next_after_id: Option<i64>,
    pub scanned: usize,
    /// Scanned rows that might match text in an omitted name over 4096 UTF-8 bytes.
    pub unresolved_name_matches: usize,
    /// With a module filter, matching invalid-hull IDs excluded from the list and preserved in the profile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invalid_hull_fit_ids: Option<Vec<i64>>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecentSavedFits {
    pub profile: u64,
}

#[derive(Serialize, JsonSchema)]
pub struct RecentSavedFit {
    #[serde(flatten)]
    pub fit: SavedFit,
    /// The stored date field used by Pyfa. Null when absent or unusable by the pinned Windows runtime.
    pub modified_source: Option<SavedFitTimeSource>,
}

#[derive(Serialize, JsonSchema)]
pub struct RecentSavedFitList {
    pub source_state: &'static str,
    /// At most 50 committed headers in Pyfa's raw modified and timestamp order.
    pub items: Vec<RecentSavedFit>,
    /// IDs of retained recent rows whose saved type cannot be resolved.
    pub invalid_hull_fit_ids: Vec<i64>,
}

impl Preview {
    pub async fn recent_saved_fits(
        &self,
        request: RecentSavedFits,
        cancellation: CancellationToken,
    ) -> Result<RecentSavedFitList, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        let headers = tokio::task::spawn_blocking(move || {
            let ensure_active = || {
                if cancellation.is_cancelled() {
                    Err(Issue::new(
                        "cancelled",
                        "profile",
                        "Reading recent saved fits was cancelled.",
                        true,
                    ))
                } else {
                    Ok(())
                }
            };
            ensure_active()?;
            let result = attachment.read_snapshot(|db| {
                profile_storage::recent_saved_fit_headers(db, cancellation.clone())
            });
            ensure_active()?;
            result
        })
        .await
        .map_err(|_| {
            Issue::new(
                "read_failed",
                "profile",
                "The recent saved fits reader stopped.",
                true,
            )
        })??;
        let mut items = Vec::with_capacity(headers.len());
        let mut invalid_hull_fit_ids = Vec::new();
        for mut fit in headers {
            // The recent service resolves the stored ID without requiring a hull category.
            fit.ship_name = fit
                .catalog_type(&self.browse_index)
                .map(|item| item.name.to_string());
            if fit.ship_name.is_none() {
                invalid_hull_fit_ids.push(fit.fit_id);
            }
            let modified_source = fit.recent_modified_source();
            items.push(RecentSavedFit {
                fit,
                modified_source,
            });
        }
        Ok(RecentSavedFitList {
            source_state: "persisted",
            items,
            invalid_hull_fit_ids,
        })
    }
}

impl Attachment {
    pub(super) fn browse_saved_fits(
        &self,
        request: BrowseSavedFits,
        catalog: &BrowseIndex,
        cancellation: Option<CancellationToken>,
    ) -> Result<SavedFitPage, Issue> {
        if !(1..=100).contains(&request.limit) {
            return Err(Issue::new(
                "invalid_page",
                "limit",
                "Use a limit from 1 to 100.",
                false,
            ));
        }
        if request.text.as_ref().is_some_and(|s| s.len() > 256) {
            return Err(Issue::new(
                "invalid_text",
                "text",
                "Search text must be at most 256 UTF-8 bytes.",
                false,
            ));
        }
        let module_ids = match request.module_filter {
            Some(SavedModuleFilter::AnyOf { ref type_ids }) if type_ids.len() > 32 => {
                return Err(Issue::new(
                    "resource_limit",
                    "module_filter.type_ids",
                    "Use at most 32 module type IDs.",
                    false,
                ));
            }
            Some(SavedModuleFilter::AnyOf { mut type_ids }) => {
                type_ids.sort_unstable();
                type_ids.dedup();
                Some(std::borrow::Cow::Owned(type_ids))
            }
            Some(SavedModuleFilter::CommandBursts {}) => {
                Some(std::borrow::Cow::Borrowed(catalog.command_burst_ids()))
            }
            None => None,
        };
        let ensure_active = || {
            if cancellation
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            {
                Err(Issue::new(
                    "cancelled",
                    "profile",
                    "Reading saved fits was cancelled.",
                    true,
                ))
            } else {
                Ok(())
            }
        };
        ensure_active()?;
        let tokens: Vec<String> = request
            .text
            .as_deref()
            .unwrap_or("")
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let mut items = Vec::new();
        let mut invalid_hull_fit_ids = module_ids.is_some().then(Vec::new);
        let mut scanned = 0;
        let mut unresolved_name_matches = 0;
        let mut last = None;
        let mut more = false;
        let result = self.read_snapshot(|db| {
            if let Some(token) = cancellation.clone() {
                db.progress_handler(1000, Some(move || token.is_cancelled()))
                    .map_err(profile_storage::db_error)?;
            }
            profile_storage::scan_saved_fit_headers(
                db,
                request.after_id,
                module_ids.as_deref(),
                |fit_id, row| {
                    let invalid_count = invalid_hull_fit_ids.as_ref().map_or(0, Vec::len);
                    if scanned == profile_storage::SAVED_FIT_SCAN_LIMIT
                        || items.len() + invalid_count == request.limit
                    {
                        more = true;
                        return false;
                    }
                    scanned += 1;
                    last = Some(fit_id);
                    let Some(mut row) = row else {
                        return true;
                    };
                    if request
                        .ship_type_id
                        .is_some_and(|id| Some(id) != row.ship_type_id)
                    {
                        return true;
                    }
                    row.ship_name = row
                        .catalog_type(catalog)
                        .filter(|item| matches!(item.category_id, 6 | 65))
                        .map(|item| item.name.to_string());
                    let name = row.name.as_deref().unwrap_or("").to_lowercase();
                    let ship = row.ship_name.as_deref().unwrap_or("").to_lowercase();
                    if tokens.iter().all(|t| name.contains(t) || ship.contains(t)) {
                        if row.ship_name.is_none()
                            && let Some(invalid) = &mut invalid_hull_fit_ids
                        {
                            invalid.push(fit_id);
                        } else {
                            items.push(row);
                        }
                    } else if row.name_oversize {
                        unresolved_name_matches += 1;
                    }
                    true
                },
            )
        });
        ensure_active()?;
        result?;
        Ok(SavedFitPage {
            source_state: "persisted",
            items,
            next_after_id: if more { last } else { None },
            scanned,
            unresolved_name_matches,
            invalid_hull_fit_ids,
        })
    }
}
