//! Persisted prices and refresh eligibility from Pyfa v2.70.0.
use std::{
    collections::BTreeSet,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OptionalExtension};
use schemars::JsonSchema;
use serde::Serialize;

use super::issue;
use crate::{
    TypeId,
    preview::{
        Issue,
        preferences::{Preference, text, value},
        profile_settings::{FITTING, read_primitive_settings},
        profile_storage::db_error,
    },
};

pub(super) const FUZZWORK: &str = "fuzzwork market";
pub(super) const SERENITY: &str = "ceve-market.org (Serenity)";
pub(super) const TRANQUILITY: &str = "ceve-market.org (Tranquility)";
pub(super) const EVE_TYCOON: &str = "evetycoon";

// Pyfa falls back to the first registered source and then stays on its server group.
const PROVIDER_ORDER: [&str; 4] = [FUZZWORK, SERENITY, TRANQUILITY, EVE_TYCOON];

#[derive(Debug, Serialize, JsonSchema)]
pub(in crate::preview) struct PriceProviderSettings {
    configured_provider: Preference<String>,
    configured_system: Preference<String>,
    /// Provider order for the configured provider's server. The first entry is the effective choice.
    pub(super) provider_order: Vec<&'static str>,
    /// Pyfa passes this solar system ID to providers. Null means the saved name has no mapping.
    pub(super) system_id: Option<TypeId>,
}

impl PriceProviderSettings {
    pub(in crate::preview) fn read(directory: &Path) -> Result<(Option<String>, Self), Issue> {
        let (hash, settings) = read_primitive_settings(directory, FITTING, true)?;
        let configured_provider = value(&settings, FITTING, "priceSource", FUZZWORK.into(), text)?;
        let configured_system = value(&settings, FITTING, "priceSystem", "Jita".into(), text)?;
        let primary = PROVIDER_ORDER
            .into_iter()
            .find(|&source| source == configured_provider.value)
            .unwrap_or(PROVIDER_ORDER[0]);
        let provider_order = std::iter::once(primary)
            .chain(PROVIDER_ORDER.into_iter().filter(|&provider| {
                provider != primary && (provider == SERENITY) == (primary == SERENITY)
            }))
            .collect();
        let system_id = match configured_system.value.as_str() {
            "Jita" => Some(30000142),
            "Amarr" => Some(30002187),
            "Dodixie" => Some(30002659),
            "Rens" => Some(30002510),
            "Hek" => Some(30002053),
            _ => None,
        };
        Ok((
            hash,
            Self {
                configured_provider,
                configured_system,
                provider_order,
                system_id,
            },
        ))
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum CacheStatus {
    Initialized,
    NotSupported,
    FetchSuccess,
    FetchFail,
    FetchTimeout,
}

impl CacheStatus {
    fn from_saved(status: i64) -> Option<Self> {
        match status {
            0 => Some(Self::Initialized),
            1 => Some(Self::NotSupported),
            2 => Some(Self::FetchSuccess),
            3 => Some(Self::FetchFail),
            4 => Some(Self::FetchTimeout),
            _ => None,
        }
    }

    fn validity_seconds(&self, validity_override_seconds: Option<f64>) -> Option<f64> {
        match self {
            Self::Initialized | Self::NotSupported => None,
            Self::FetchSuccess => Some(validity_override_seconds.unwrap_or(86_400.0)),
            Self::FetchFail => Some(14_400.0),
            Self::FetchTimeout => Some(900.0),
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub(in crate::preview) struct PriceCache {
    /// Always offline. This tool reads the cache and does not contact providers.
    provider_access: ProviderAccess,
    providers: PriceProviderSettings,
    /// Time used for all validity comparisons.
    as_of_unix_seconds: f64,
    /// The explicit validity period used for successful fetches.
    #[serde(skip_serializing_if = "Option::is_none")]
    validity_override_seconds: Option<f64>,
    pub(super) items: Vec<ObservedPrice>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum ProviderAccess {
    Offline,
}

#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct ObservedPrice {
    pub(super) type_id: TypeId,
    /// Null when there is no matching persisted row.
    pub(super) stored: Option<StoredPrice>,
    /// Inclusive expiration of Pyfa's success validity or retry window.
    pub(super) valid_through_unix_seconds: Option<f64>,
    /// Pyfa considers this row valid at the observation time. Failure and timeout can be valid
    /// while Pyfa waits to retry, so use the stored status when judging the quote.
    pub(super) valid: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct StoredPrice {
    status: CacheStatus,
    /// Pyfa updates this timestamp after each attempt, including failure and timeout.
    updated_at_unix_seconds: f64,
    /// Positive retained prices still contribute to Pyfa's displayed totals. Zero is unavailable.
    pub unit_isk: f64,
}

#[derive(Serialize)]
pub(in crate::preview) struct CacheSnapshot {
    pub(super) providers: PriceProviderSettings,
    items: Vec<(TypeId, Option<StoredPrice>)>,
}

impl CacheSnapshot {
    pub(in crate::preview) fn read(
        database: &Connection,
        ids: BTreeSet<TypeId>,
        providers: PriceProviderSettings,
    ) -> Result<Self, Issue> {
        let mut statement = database
            .prepare("SELECT status, time, price FROM prices WHERE typeID = ?1")
            .map_err(db_error)?;
        let items = ids
            .into_iter()
            .map(|id| {
                let row = statement
                    .query_row([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                    .optional()
                    .map_err(db_error)?;
                match row {
                    Some((status, updated_at_unix_seconds, unit_isk))
                        if let Some(status) = CacheStatus::from_saved(status)
                            && nonnegative_finite(updated_at_unix_seconds)
                            && nonnegative_finite(unit_isk) =>
                    {
                        Ok((
                            id,
                            Some(StoredPrice {
                                status,
                                updated_at_unix_seconds,
                                unit_isk,
                            }),
                        ))
                    }
                    None => Ok((id, None)),
                    _ => Err(issue(
                        "unsupported_price_cache_row",
                        "profile",
                        format!(
                            "Pyfa cache row for type {id} has an unsupported status, time or price."
                        ),
                    )),
                }
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { providers, items })
    }

    pub(in crate::preview) fn quotes(&self) -> impl Iterator<Item = (TypeId, Option<f64>)> + '_ {
        self.items.iter().map(|(id, row)| {
            let price = row
                .as_ref()
                .map(|r| r.unit_isk)
                .filter(|&price| price > 0.0);
            (*id, price)
        })
    }

    pub(in crate::preview) fn observe(
        self,
        as_of_unix_seconds: f64,
        validity_override_seconds: Option<f64>,
    ) -> Result<PriceCache, Issue> {
        let items = self
            .items
            .into_iter()
            .map(|(type_id, stored)| {
                let valid_through_unix_seconds = stored.as_ref().and_then(|row| {
                    row.status
                        .validity_seconds(validity_override_seconds)
                        .map(|seconds| row.updated_at_unix_seconds + seconds)
                });
                if valid_through_unix_seconds.is_some_and(|until| !until.is_finite()) {
                    return Err(issue(
                        "invalid_price_validity",
                        "validity_override_seconds",
                        format!(
                            "Use a duration that gives type {type_id} a finite cache expiration."
                        ),
                    ));
                }
                Ok(ObservedPrice {
                    type_id,
                    stored,
                    valid_through_unix_seconds,
                    valid: valid_through_unix_seconds
                        .is_some_and(|until| as_of_unix_seconds <= until),
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(PriceCache {
            provider_access: ProviderAccess::Offline,
            providers: self.providers,
            as_of_unix_seconds,
            validity_override_seconds,
            items,
        })
    }
}

fn nonnegative_finite(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

pub(in crate::preview) fn observation_time(requested: Option<f64>) -> Result<f64, Issue> {
    match requested {
        Some(time) if nonnegative_finite(time) => Ok(time),
        Some(_) => Err(issue(
            "invalid_observation_time",
            "as_of_unix_seconds",
            "Supply a finite Unix time of zero or more seconds.",
        )),
        None => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64())
            .map_err(|_| {
                issue(
                    "invalid_observation_time",
                    "as_of_unix_seconds",
                    "The system clock is before the Unix epoch.",
                )
            }),
    }
}
