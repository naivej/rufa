//! Committed inputs for an explicit, read-only market price request.

use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    sync::Arc,
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::cache::{
    CacheSnapshot, EVE_TYCOON, FUZZWORK, PriceProviderSettings, SERENITY, TRANQUILITY,
    observation_time,
};
pub use super::{Quote, cache::StoredPrice};
use crate::{
    TypeId,
    preview::{
        Issue, Preview, content_hash,
        profile_settings::{
            FITTING, NETWORK, NetworkAccess, Value, primitive_settings_hash, read_network_settings,
        },
        profiles::Attachment,
    },
};

pub const MAX_MARKET_TYPES: usize = 32;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolveMarketQuotes {
    pub profile: u64,
    /// Distinct verified type IDs in the desired result order. Supply 1 to 32.
    #[schemars(length(min = 1, max = MAX_MARKET_TYPES))]
    pub type_ids: Vec<TypeId>,
    /// Use replacement for Pyfa's shorter MultiBuy freshness and fetch deadline.
    #[serde(default)]
    pub purpose: MarketQuotePurpose,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MarketQuotePurpose {
    #[default]
    Ordinary,
    Replacement,
}

impl MarketQuotePurpose {
    const fn success_validity(self) -> Option<f64> {
        match self {
            Self::Ordinary => None,
            Self::Replacement => Some(7_200.0),
        }
    }

    pub const fn fetch_timeout_seconds(self) -> u64 {
        match self {
            Self::Ordinary => 30,
            Self::Replacement => 10,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
pub enum MarketProvider {
    #[serde(rename = "fuzzwork market")]
    Fuzzwork,
    #[serde(rename = "ceve-market.org (Serenity)")]
    Serenity,
    #[serde(rename = "ceve-market.org (Tranquility)")]
    Tranquility,
    #[serde(rename = "evetycoon")]
    EveTycoon,
}

impl MarketProvider {
    fn from_name(name: &str) -> Self {
        match name {
            FUZZWORK => Self::Fuzzwork,
            SERENITY => Self::Serenity,
            TRANQUILITY => Self::Tranquility,
            EVE_TYCOON => Self::EveTycoon,
            _ => unreachable!("provider order comes from the verified Pyfa provider table"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MarketNetwork {
    Disabled,
    DirectAllowed,
    UnsupportedProxyMode,
}

pub struct MarketPriceItem {
    pub type_id: TypeId,
    /// Eligibility uses the original invtypes market group, as in Pyfa Price.fetchPrices.
    pub marketable: bool,
    pub stored: Option<StoredPrice>,
    pub valid: bool,
    pub valid_through_unix_seconds: Option<f64>,
}

pub struct MarketPriceInputs {
    pub profile: u64,
    pub purpose: MarketQuotePurpose,
    pub pricing_snapshot_sha256: String,
    pub as_of_unix_seconds: f64,
    pub providers: Vec<MarketProvider>,
    pub system_id: Option<TypeId>,
    pub network: MarketNetwork,
    pub items: Vec<MarketPriceItem>,
    attachment: Arc<Attachment>,
    provider_settings_hash: Option<String>,
    network_settings_hash: Option<String>,
}

impl MarketPriceInputs {
    pub fn ensure_unchanged(&self) -> Result<(), Issue> {
        let directory = self.attachment.directory_checked()?;
        self.check_network_settings(directory)?;
        let provider_hash = primitive_settings_hash(directory, FITTING)?;
        if provider_hash != self.provider_settings_hash {
            return Err(changed_settings());
        }
        Ok(())
    }

    pub fn ensure_network_unchanged(&self) -> Result<(), Issue> {
        self.check_network_settings(self.attachment.directory_checked()?)
    }

    fn check_network_settings(&self, directory: &Path) -> Result<(), Issue> {
        let network_hash = primitive_settings_hash(directory, NETWORK)?;
        if network_hash != self.network_settings_hash {
            return Err(changed_settings());
        }
        Ok(())
    }
}

fn changed_settings() -> Issue {
    Issue::new(
        "profile_changed",
        "profile",
        "The market or network preferences changed. Retry with the current settings.",
        true,
    )
}

impl Preview {
    pub fn market_price_inputs(
        &self,
        request: ResolveMarketQuotes,
    ) -> Result<MarketPriceInputs, Issue> {
        if !(1..=MAX_MARKET_TYPES).contains(&request.type_ids.len()) {
            return Err(Issue::new(
                "invalid_count",
                "type_ids",
                "Supply 1 to 32 distinct type IDs.",
                false,
            ));
        }
        let mut ids = BTreeSet::new();
        let mut marketable = Vec::with_capacity(request.type_ids.len());
        for (index, &id) in request.type_ids.iter().enumerate() {
            let item = self.browse_index.item(id).ok_or_else(|| {
                Issue::new(
                    "unknown_type_id",
                    format!("type_ids[{index}]"),
                    format!("Type {id} is outside the pinned Pyfa catalog."),
                    false,
                )
            })?;
            if !ids.insert(id) {
                return Err(Issue::new(
                    "duplicate_type_id",
                    format!("type_ids[{index}]"),
                    format!("Type {id} is already in the request."),
                    false,
                ));
            }
            marketable.push(item.market_group_id.is_some_and(|id| id != 0));
        }
        let attachment = self.profiles()?.get(request.profile)?;
        let directory = attachment.directory_checked()?;
        let (provider_settings_hash, providers) = PriceProviderSettings::read(directory)?;
        let (network_settings_hash, network) = network_settings(directory)?;
        let provider_order = providers
            .provider_order
            .iter()
            .map(|name| MarketProvider::from_name(name))
            .collect();
        let system_id = providers.system_id;
        let snapshot =
            attachment.read_snapshot(move |db| CacheSnapshot::read(db, ids, providers))?;
        let pricing_snapshot_sha256 = format!("{:x}", content_hash(&snapshot, "profile")?);
        let as_of_unix_seconds = observation_time(None)?;
        let mut rows: HashMap<_, _> = snapshot
            .observe(as_of_unix_seconds, request.purpose.success_validity())?
            .items
            .into_iter()
            .map(|row| (row.type_id, row))
            .collect();
        let items = request
            .type_ids
            .into_iter()
            .zip(marketable)
            .map(|(type_id, marketable)| {
                let row = rows
                    .remove(&type_id)
                    .expect("one committed cache lookup per supplied ID");
                MarketPriceItem {
                    type_id,
                    marketable,
                    stored: row.stored,
                    valid: row.valid,
                    valid_through_unix_seconds: row.valid_through_unix_seconds,
                }
            })
            .collect();
        let inputs = MarketPriceInputs {
            profile: request.profile,
            purpose: request.purpose,
            pricing_snapshot_sha256,
            as_of_unix_seconds,
            providers: provider_order,
            system_id,
            network,
            items,
            attachment,
            provider_settings_hash,
            network_settings_hash,
        };
        inputs.ensure_unchanged()?;
        Ok(inputs)
    }
}

fn network_settings(directory: &Path) -> Result<(Option<String>, MarketNetwork), Issue> {
    let (hash, settings) = read_network_settings(directory)?;
    let invalid_integer = |name| {
        Issue::new(
            "unsupported_profile_setting",
            format!("profile.settings.{NETWORK}.{name}"),
            "Expected a persisted Pyfa network setting as an integer.",
            false,
        )
    };
    let access = match settings.get(NetworkAccess::KEY) {
        Some(value) => {
            NetworkAccess::from_setting(value).ok_or_else(|| invalid_integer(NetworkAccess::KEY))?
        }
        None => NetworkAccess::default(),
    };
    let network = if !access.allows_pricing() {
        MarketNetwork::Disabled
    } else {
        match settings.get("mode") {
            None | Some(Value::Int(0 | 1)) => MarketNetwork::DirectAllowed,
            Some(Value::Int(_)) => MarketNetwork::UnsupportedProxyMode,
            _ => return Err(invalid_integer("mode")),
        }
    };
    Ok((hash, network))
}
