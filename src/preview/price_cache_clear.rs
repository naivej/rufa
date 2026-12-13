//! Preview and confirm Pyfa's profile-wide Delete Prices action.
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Issue, Preview,
    profile_storage::managed_save::{
        inspect_profile_generation, preview_cache_clear, validate_operation_id,
    },
};

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(extend("type" = "object"))]
pub enum ClearPriceCache {
    Preview {
        profile: u64,
    },
    /// Confirm removal of every price in the previewed cache.
    Commit {
        profile: u64,
        profile_generation: String,
        operation_id: String,
        expected_cache_revision: String,
    },
}

#[derive(Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PriceCacheClearOutcome {
    Preview,
    Committed,
    Unchanged,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct PriceCacheClear {
    pub outcome: PriceCacheClearOutcome,
    /// Binds the profile generation and all original price rows, including stale prices.
    pub cache_revision: String,
    /// Number of rows in the original preview.
    pub rows_before: u64,
    /// A retry can observe prices added after the original commit.
    pub current_rows: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<PriceCacheClearReceipt>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct PriceCacheClearReceipt {
    pub operation_id: String,
    pub profile_generation: String,
    pub backup_id: String,
    pub backup_sha256: String,
}

impl Preview {
    pub async fn clear_price_cache(
        self: &Arc<Self>,
        request: ClearPriceCache,
        cancellation: &CancellationToken,
    ) -> Result<PriceCacheClear, Issue> {
        let profile = match &request {
            ClearPriceCache::Preview { profile } | ClearPriceCache::Commit { profile, .. } => {
                *profile
            }
        };
        let attachment = self.profiles()?.get(profile)?;
        let coordinator = if let ClearPriceCache::Commit { operation_id, .. } = &request {
            validate_operation_id(operation_id)?;
            Some(
                self.offline_registration_for(&attachment)?
                    .coordinator
                    .clone(),
            )
        } else {
            None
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
                ClearPriceCache::Preview { .. } => attachment.read_snapshot(|db| {
                    let generation = inspect_profile_generation(attachment.directory_checked()?)?;
                    preview_cache_clear(db, &generation, &cancellation)
                }),
                ClearPriceCache::Commit {
                    profile_generation,
                    operation_id,
                    expected_cache_revision,
                    ..
                } => coordinator
                    .expect("commit resolved its registration")
                    .clear_price_cache(
                        &profile_generation,
                        &operation_id,
                        &expected_cache_revision,
                        &cancellation,
                    ),
            }
        })
        .await
        .map_err(super::offline_mcp::join_error)?
    }
}
