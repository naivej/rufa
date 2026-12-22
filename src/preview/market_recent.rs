//! Read saved recently used Market items and project the pinned Pyfa reader's first pass.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{CatalogItem, Issue, Preview, profile_settings::read_recent_market_settings};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrowseRecentMarketItems {
    /// Language for returned game names. Defaults to English.
    #[serde(default)]
    pub game_data_language: super::GameDataLanguage,
    pub profile: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecentMarketSource {
    Stored,
    Default,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RecentMarketEntry {
    pub type_id: i64,
    /// The known catalog item, or null for an unresolved stored ID.
    pub item: Option<CatalogItem>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RecentMarketItems {
    pub profile: u64,
    pub source: RecentMarketSource,
    /// SHA-256 of the settings file, or null when it was absent.
    pub settings_sha256: Option<String>,
    /// Stored order and duplicate occurrences, indexed from zero.
    pub entries: Vec<RecentMarketEntry>,
    /// Positions the pinned Pyfa service would visit on the first read of these stored IDs.
    pub pyfa_first_read_positions: Vec<usize>,
    /// Positions left in the pinned Pyfa service's in-memory list after that read.
    pub pyfa_remaining_positions: Vec<usize>,
    /// The pinned desktop view failure when the first service read contains an unresolved item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pyfa_view_issue: Option<Issue>,
}

impl Preview {
    pub fn browse_recent_market_items(
        &self,
        request: BrowseRecentMarketItems,
    ) -> Result<RecentMarketItems, Issue> {
        let attachment = self.profiles()?.get(request.profile)?;
        let (settings_sha256, ids) = read_recent_market_settings(attachment.directory_checked()?)?;
        attachment.directory_checked()?;
        let (source, ids) = match ids {
            Some(ids) => (RecentMarketSource::Stored, ids),
            None => (RecentMarketSource::Default, Vec::new()),
        };
        let entries: Vec<_> = ids
            .into_iter()
            .map(|type_id| RecentMarketEntry {
                type_id,
                item: u32::try_from(type_id)
                    .ok()
                    .and_then(|id| self.browse_index.item(id))
                    .map(|item| CatalogItem {
                        name: self
                            .browse_index
                            .display_name(item, request.game_data_language),
                        ..item.clone()
                    }),
            })
            .collect();

        // Python's list iterator advances its index after each visit even when
        // remove() shifts later entries left. remove() finds the first matching
        // ID, which can be an earlier, skipped occurrence of the same missing ID.
        let mut pyfa_remaining_positions: Vec<_> = (0..entries.len()).collect();
        let mut pyfa_first_read_positions = Vec::with_capacity(entries.len());
        let mut has_unresolved_visit = false;
        while let Some(&position) = pyfa_remaining_positions.get(pyfa_first_read_positions.len()) {
            let entry = &entries[position];
            pyfa_first_read_positions.push(position);
            if entry.item.is_none() {
                has_unresolved_visit = true;
                let first = pyfa_remaining_positions
                    .iter()
                    .position(|&index| entries[index].type_id == entry.type_id)
                    .expect("the visited position is still in the projected list");
                pyfa_remaining_positions.remove(first);
            }
        }
        let pyfa_view_issue = has_unresolved_visit.then(|| Issue::new(
            "pyfa_recent_market_view_failed",
            "entries",
            "Pinned Pyfa's Recently Used view accesses the name of an unresolved item on the first read.",
            false,
        ));
        Ok(RecentMarketItems {
            profile: request.profile,
            source,
            settings_sha256,
            entries,
            pyfa_first_read_positions,
            pyfa_remaining_positions,
            pyfa_view_issue,
        })
    }
}
