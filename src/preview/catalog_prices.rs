//! Committed prices for the variation family shown by Pyfa Item Compare.

use std::{cmp::Ordering, collections::BTreeSet, sync::Arc};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    Issue, Preview, content_hash,
    price::cache::{CacheSnapshot, PriceCache, PriceProviderSettings, observation_time},
    profiles::Attachment,
};
use crate::TypeId;

const MAX_COMPARE_ITEMS: usize = 512;
const PRICE_FIELD: &str = "compare_prices";

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompareCatalogPrices {
    /// The handle returned by attach_profile.
    pub profile: u64,
    /// Defaults to Pyfa's initial Meta Level and name ordering.
    #[serde(default)]
    pub order: CatalogPriceOrder,
    /// Inspect validity at this Unix time in seconds. Defaults to the current time.
    pub as_of_unix_seconds: Option<f64>,
}

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogPriceOrder {
    #[default]
    Default,
    PriceAscending,
    PriceDescending,
}

impl CatalogPriceOrder {
    fn compare(self, left: Option<f64>, right: Option<f64>) -> Ordering {
        let left = left.unwrap_or(f64::INFINITY);
        let right = right.unwrap_or(f64::INFINITY);
        match self {
            Self::Default => Ordering::Equal,
            Self::PriceAscending => left.total_cmp(&right),
            Self::PriceDescending => right.total_cmp(&left),
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CatalogPriceComparison {
    profile: u64,
    source_state: &'static str,
    /// SHA-256 of the variation family's committed cache rows and effective provider settings.
    snapshot_sha256: String,
    order: CatalogPriceOrder,
    rows: Vec<CatalogPriceRow>,
    price_cache: PriceCache,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CatalogPriceRow {
    type_id: TypeId,
    name: Arc<str>,
    /// Positive cached ISK, including retained stale prices. A blank Pyfa cell is null.
    unit_isk: Option<f64>,
}

impl Preview {
    pub(super) async fn compare_catalog_prices(
        &self,
        family: &[TypeId],
        request: CompareCatalogPrices,
        cancellation: CancellationToken,
    ) -> Result<CatalogPriceComparison, Issue> {
        if family.len() < 2 {
            return Err(Issue::new(
                "no_item_comparison",
                PRICE_FIELD,
                "Pyfa Item Compare requires at least two variations.",
                false,
            ));
        }
        if family.len() > MAX_COMPARE_ITEMS {
            return Err(Issue::new(
                "resource_limit",
                PRICE_FIELD,
                format!("Item Compare supports up to {MAX_COMPARE_ITEMS} variations."),
                false,
            ));
        }
        let at = observation_time(request.as_of_unix_seconds)?;
        let attachment = self.profiles()?.get(request.profile)?;
        let ids = family.iter().copied().collect();
        let worker_cancel = cancellation.clone();
        let snapshot = tokio::task::spawn_blocking(move || {
            attachment.read_catalog_price_cache(ids, &worker_cancel)
        })
        .await
        .map_err(|_| {
            Issue::new(
                "read_failed",
                PRICE_FIELD,
                "The price cache reader stopped.",
                true,
            )
        })??;
        let mut rows: Vec<_> = snapshot
            .quotes()
            .map(|(type_id, unit_isk)| {
                let (item, meta_level) = self.browse_index.item_compare_identity(type_id);
                (
                    meta_level,
                    CatalogPriceRow {
                        type_id,
                        name: item.name.clone(),
                        unit_isk,
                    },
                )
            })
            .collect();
        // A fresh Pyfa Compare panel starts by raw meta level and name. Its
        // stable price sort preserves that ordering for both directions.
        rows.sort_unstable_by(|(left_meta, left), (right_meta, right)| {
            request
                .order
                .compare(left.unit_isk, right.unit_isk)
                .then_with(|| {
                    (left_meta, &left.name, left.type_id).cmp(&(
                        right_meta,
                        &right.name,
                        right.type_id,
                    ))
                })
        });
        let snapshot_hash = content_hash(&snapshot, PRICE_FIELD)?;
        let price_cache = snapshot.observe(at, None)?;
        ensure_active(&cancellation)?;
        Ok(CatalogPriceComparison {
            profile: request.profile,
            source_state: "persisted",
            snapshot_sha256: format!("{snapshot_hash:x}"),
            order: request.order,
            rows: rows.into_iter().map(|(_, row)| row).collect(),
            price_cache,
        })
    }
}

impl Attachment {
    fn read_catalog_price_cache(
        &self,
        ids: BTreeSet<TypeId>,
        cancellation: &CancellationToken,
    ) -> Result<CacheSnapshot, Issue> {
        ensure_active(cancellation)?;
        let (before, providers) = PriceProviderSettings::read(self.directory_checked()?)?;
        let snapshot =
            self.read_snapshot(|database| CacheSnapshot::read(database, ids, providers))?;
        ensure_active(cancellation)?;
        let (after, _) = PriceProviderSettings::read(self.directory_checked()?)?;
        self.directory_checked()?;
        if before != after {
            return Err(Issue::new(
                "profile_busy",
                "profile.settings",
                "The persisted price settings changed during Item Compare. Retry.",
                true,
            ));
        }
        Ok(snapshot)
    }
}

fn ensure_active(cancellation: &CancellationToken) -> Result<(), Issue> {
    if cancellation.is_cancelled() {
        Err(Issue::new(
            "cancelled",
            PRICE_FIELD,
            "Item Compare cancelled.",
            true,
        ))
    } else {
        Ok(())
    }
}
