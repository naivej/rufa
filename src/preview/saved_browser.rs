//! Bounded, read-only access to saved fit headers. Capture support is independent.
use std::borrow::Cow;

use super::{
    Preview,
    catalog_browse::{BrowseIndex, CatalogItem, GameDataLanguage},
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
pub struct BrowseAddFits {
    pub profile: u64,
    /// Each whitespace-separated token must occur in the title, full hull name or short hull name. At most 256 UTF-8 bytes.
    pub text: Option<String>,
    /// Effective Eos language for full and short hull names. Defaults to the session game-data language.
    pub game_data_language: Option<GameDataLanguage>,
    /// Resume after this fit ID.
    pub after_id: Option<i64>,
    /// Maximum choices and invalid hull IDs combined, from 1 to 100. Defaults to 50.
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Serialize, JsonSchema)]
pub struct AddFitChoice {
    pub fit_id: i64,
    pub name: Option<String>,
    pub name_oversize: bool,
    pub ship_type_id: u32,
    pub ship_name: String,
    pub ship_name_short: String,
}

#[derive(Serialize, JsonSchema)]
pub struct AddFitPage {
    pub source_state: &'static str,
    /// Choices in saved fit ID order.
    pub items: Vec<AddFitChoice>,
    /// Resume from this ID even if items is empty. Null at the end of the snapshot.
    pub next_after_id: Option<i64>,
    /// Committed rows inspected in this page, at most 1000.
    pub scanned: usize,
    /// Scanned rows that might match text in an omitted title over 4096 UTF-8 bytes.
    pub unresolved_name_matches: usize,
    /// Scanned saved fits omitted because the chooser could not resolve their stored type.
    pub invalid_hull_fit_ids: Vec<i64>,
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

#[derive(Serialize, JsonSchema)]
pub struct SavedCommandSources {
    pub source_state: &'static str,
    /// Recipient of these committed links.
    pub fit_id: i64,
    /// In booster fit ID order, including disabled and dangling associations.
    pub command_fits: Vec<SavedCommandFit>,
    /// In link ID order, including disabled and unrecognized presets.
    pub generic_links: Vec<SavedGenericLink>,
    /// When requested, the recipient followed by every fitted booster in command_fits order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layouts: Option<Vec<SavedCommandLayout>>,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedCommandLayout {
    pub fit_id: i64,
    pub title: String,
    pub pilot: super::characters::CharacterPreset,
    /// Pass to derive_fit with operation register in a common workspace.
    pub fit: crate::Fit,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedCommandFit {
    /// Saved booster ID, independent of any workspace revision.
    pub fit_id: i64,
    pub active: bool,
    pub missing_fit: bool,
    pub name: Option<String>,
    pub name_oversize: bool,
    pub ship_type_id: Option<i64>,
    pub ship_name: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedGenericLink {
    pub link_id: i64,
    pub link_type: String,
    pub strength: i64,
    pub mindlink: bool,
    pub active: bool,
}

impl Preview {
    pub fn saved_command_sources(
        &self,
        profile: u64,
        fit_id: i64,
        cancellation: CancellationToken,
    ) -> Result<SavedCommandSources, Issue> {
        self.browse_command_sources(profile, fit_id, false, cancellation)
    }

    pub fn browse_command_sources(
        &self,
        profile: u64,
        fit_id: i64,
        include_layouts: bool,
        cancellation: CancellationToken,
    ) -> Result<SavedCommandSources, Issue> {
        let attachment = self.profiles()?.get(profile)?;
        let mut sources = attachment.read_saved_fit_page(Some(cancellation), |db| {
            profile_storage::saved_command_sources(db, fit_id, include_layouts)
        })?;
        for source in &mut sources.command_fits {
            source.ship_name = source
                .ship_type_id
                .and_then(|id| u32::try_from(id).ok())
                .and_then(|id| self.browse_index.item(id))
                .filter(|item| matches!(item.category_id, 6 | 65))
                .map(|item| self.browse_index.display_name(item).to_string());
        }
        Ok(sources)
    }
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
                .map(|item| self.browse_index.display_name(item).to_string());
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

fn validate_saved_fit_page(limit: usize, text: Option<&str>) -> Result<(), Issue> {
    if !(1..=100).contains(&limit) {
        return Err(Issue::new(
            "invalid_page",
            "limit",
            "Use a limit from 1 to 100.",
            false,
        ));
    }
    if text.is_some_and(|s| s.len() > 256) {
        return Err(Issue::new(
            "invalid_text",
            "text",
            "Search text must be at most 256 UTF-8 bytes.",
            false,
        ));
    }
    Ok(())
}

fn pyfa_whitespace(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\u{1c}'..='\u{1f}')
}

fn pyfa_short_name(name: &str) -> Cow<'_, str> {
    let trimmed = name.trim_matches(pyfa_whitespace);
    if name.chars().count() <= 12 || !trimmed.contains(' ') {
        return Cow::Borrowed(name);
    }

    // In the pinned game data, each abbreviated initial capitalizes to its uppercase form.
    Cow::Owned(
        trimmed
            .split(' ')
            .filter_map(|word| word.chars().next())
            .flat_map(char::to_uppercase)
            .collect(),
    )
}

impl Attachment {
    fn read_saved_fit_page<T>(
        &self,
        cancellation: Option<CancellationToken>,
        scan: impl FnOnce(&rusqlite::Connection) -> Result<T, Issue>,
    ) -> Result<T, Issue> {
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
        let result = self.read_snapshot(|db| {
            if let Some(token) = cancellation.clone() {
                db.progress_handler(1000, Some(move || token.is_cancelled()))
                    .map_err(profile_storage::db_error)?;
            }
            scan(db)
        });
        ensure_active()?;
        result
    }

    pub(super) fn browse_add_fits(
        &self,
        request: BrowseAddFits,
        catalog: &BrowseIndex,
        cancellation: CancellationToken,
    ) -> Result<AddFitPage, Issue> {
        validate_saved_fit_page(request.limit, request.text.as_deref())?;
        let language = request
            .game_data_language
            .unwrap_or(catalog.game_data_language);
        let tokens: Vec<String> = request
            .text
            .as_deref()
            .unwrap_or("")
            .split(pyfa_whitespace)
            .filter(|token| !token.is_empty())
            .map(str::to_lowercase)
            .collect();
        let mut page = AddFitPage {
            source_state: "persisted",
            items: Vec::new(),
            next_after_id: None,
            scanned: 0,
            unresolved_name_matches: 0,
            invalid_hull_fit_ids: Vec::new(),
        };
        let mut last = None;
        self.read_saved_fit_page(Some(cancellation), |db| {
            profile_storage::scan_saved_fit_labels(db, request.after_id, |row| {
                if page.scanned == profile_storage::SAVED_FIT_SCAN_LIMIT
                    || page.items.len() + page.invalid_hull_fit_ids.len() == request.limit
                {
                    page.next_after_id = last;
                    return false;
                }
                page.scanned += 1;
                last = Some(row.fit_id);

                // The chooser resolves every known stored type, including unpublished and non-ship types.
                let resolved = row
                    .ship_type_id
                    .and_then(|id| u32::try_from(id).ok())
                    .and_then(|id| {
                        catalog
                            .saved_fit_type_name(id, language)
                            .map(|name| (id, name))
                    });
                let Some((ship_type_id, ship_name)) = resolved else {
                    page.invalid_hull_fit_ids.push(row.fit_id);
                    return true;
                };
                let ship_name_short = pyfa_short_name(ship_name);

                if !tokens.is_empty() {
                    let title = row.name.as_deref().unwrap_or("").to_lowercase();
                    let hull = ship_name.to_lowercase();
                    let short = ship_name_short.to_lowercase();
                    if !tokens.iter().all(|token| {
                        title.contains(token) || hull.contains(token) || short.contains(token)
                    }) {
                        page.unresolved_name_matches += usize::from(row.name_oversize);
                        return true;
                    }
                }
                page.items.push(AddFitChoice {
                    fit_id: row.fit_id,
                    name: row.name,
                    name_oversize: row.name_oversize,
                    ship_type_id,
                    ship_name: ship_name.to_owned(),
                    ship_name_short: ship_name_short.into_owned(),
                });
                true
            })
        })?;
        Ok(page)
    }

    pub(super) fn browse_saved_fits(
        &self,
        request: BrowseSavedFits,
        catalog: &BrowseIndex,
        cancellation: Option<CancellationToken>,
    ) -> Result<SavedFitPage, Issue> {
        validate_saved_fit_page(request.limit, request.text.as_deref())?;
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
        self.read_saved_fit_page(cancellation, |db| {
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
                    let hull = row
                        .catalog_type(catalog)
                        .filter(|item| matches!(item.category_id, 6 | 65));
                    row.ship_name = hull.map(|item| catalog.display_name(item).to_string());
                    let name = row.name.as_deref().unwrap_or("").to_lowercase();
                    let ship = row.ship_name.as_deref().unwrap_or("").to_lowercase();
                    let english = hull
                        .filter(|_| catalog.game_data_language != GameDataLanguage::En)
                        .map(|item| item.name.to_lowercase());
                    if tokens.iter().all(|t| {
                        name.contains(t)
                            || ship.contains(t)
                            || english.as_ref().is_some_and(|alias| alias.contains(t))
                    }) {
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
        })?;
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

#[cfg(test)]
mod tests {
    use super::pyfa_short_name;

    #[test]
    fn chooser_shorten_type_name_uses_pyfa_character_and_space_rules() {
        assert_eq!(pyfa_short_name("Imperial Navy Slicer"), "INS");
        assert_eq!(pyfa_short_name("Slicer de la Navy imp\u{e9}riale"), "SDLNI");
        assert_eq!(pyfa_short_name("  Imperial  Navy Slicer "), "INS");
        assert_eq!(pyfa_short_name("Imperial\u{a0}Navy Slicer"), "IS");
        assert_eq!(
            pyfa_short_name("\u{732b} abcdefghij"),
            "\u{732b} abcdefghij"
        );
        assert_eq!(pyfa_short_name("LongSingleWord"), "LongSingleWord");
    }
}
