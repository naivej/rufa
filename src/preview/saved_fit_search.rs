//! The pinned Pyfa saved-title search and its committed result fields.
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    catalog_browse::BrowseIndex, model::Issue, profiles::Attachment, saved_browser::SavedFit,
};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchSavedFits {
    pub profile: u64,
    /// Saved title substring with Pyfa's * wildcard. At most 256 UTF-8 bytes.
    pub text: String,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedFitSearch {
    pub source_state: &'static str,
    /// Raw title matches before omitting invalid hulls, capped at 100 as in Pyfa.
    pub matched_rows: usize,
    pub items: Vec<SavedFitMatch>,
    /// Matching saved fits whose hull cannot be resolved. The rows are preserved.
    pub invalid_hull_fit_ids: Vec<i64>,
}

#[derive(Serialize, JsonSchema)]
pub struct SavedFitMatch {
    #[serde(flatten)]
    pub fit: SavedFit,
    /// Raw English ship group used by the Pyfa service for ordering.
    pub ship_group: Arc<str>,
    /// The normal Pyfa Market's visibility used by the desktop search stage.
    pub pyfa_published: bool,
    /// Selects the timestamp field that Pyfa uses for its effective modified time.
    pub modified_source: Option<SavedFitTimeSource>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SavedFitTimeSource {
    Modified,
    Created,
    Timestamp,
}

impl Attachment {
    pub(super) fn search_saved_fits(
        &self,
        text: &str,
        catalog: &BrowseIndex,
    ) -> Result<SavedFitSearch, Issue> {
        if text.len() > 256 {
            return Err(Issue::new(
                "invalid_text",
                "text",
                "Search text must be at most 256 UTF-8 bytes.",
                false,
            ));
        }
        let mut pattern = String::with_capacity(text.len() + 2);
        pattern.push('%');
        for char in text.chars() {
            match char {
                '*' => pattern.push('%'),
                '\\' | '%' | '_' => {
                    pattern.push('\\');
                    pattern.push(char);
                }
                _ => pattern.push(char),
            }
        }
        pattern.push('%');

        let matched = self.search_saved_fit_headers(&pattern)?;
        let matched_rows = matched.len();
        let mut items = Vec::with_capacity(matched_rows);
        let mut invalid_hull_fit_ids = Vec::new();
        for mut fit in matched {
            let ship = fit.ship_type_id.and_then(|id| u32::try_from(id).ok());
            let Some((name, ship_group, pyfa_published)) =
                ship.and_then(|id| catalog.saved_search_ship(id))
            else {
                invalid_hull_fit_ids.push(fit.fit_id);
                continue;
            };
            fit.ship_name = Some(name.to_string());
            let modified_source = if fit.modified.is_some() {
                Some(SavedFitTimeSource::Modified)
            } else if fit.created.is_some() {
                Some(SavedFitTimeSource::Created)
            } else {
                fit.timestamp
                    .filter(|value| value.is_finite())
                    .map(|_| SavedFitTimeSource::Timestamp)
            };
            items.push(SavedFitMatch {
                fit,
                ship_group,
                pyfa_published,
                modified_source,
            });
        }
        // A stable sort retains SQLite's full-title and ID order within each hull.
        items.sort_by(|left, right| {
            (&left.ship_group, &left.fit.ship_name).cmp(&(&right.ship_group, &right.fit.ship_name))
        });
        invalid_hull_fit_ids.sort_unstable();
        Ok(SavedFitSearch {
            source_state: "persisted",
            matched_rows,
            items,
            invalid_hull_fit_ids,
        })
    }
}
