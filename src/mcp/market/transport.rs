//! Direct HTTPS transport limited to the provider requests prepared by the resolver.

use std::{future::Future, pin::Pin, time::Duration};

use reqwest::Url;
use schemars::JsonSchema;
use serde::Serialize;

use rufa::{TypeId, preview::MarketProvider};

use super::super::public_http::has_windows_proxy;
pub(super) use super::super::public_http::{DirectTransport, RequestFailure, Response};

const FUZZWORK: &str = "https://market.fuzzwork.co.uk/aggregates/";
const CEVE_SERENITY: &str = "https://www.ceve-market.org/api/marketstat";
const CEVE_TRANQUILITY: &str = "https://www.ceve-market.org/tqapi/marketstat";
const EVE_TYCOON: &str = "https://evetycoon.com/api/v1/market/stats";

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum QuoteScope {
    Hub,
    Global,
}

#[derive(Debug)]
pub(super) struct Request {
    pub provider: MarketProvider,
    pub scope: QuoteScope,
    pub ids: Vec<TypeId>,
    pub url: String,
    pub query: Vec<(&'static str, String)>,
    pub timeout: Duration,
}

impl Request {
    pub fn new(
        provider: MarketProvider,
        ids: Vec<TypeId>,
        hub: Option<Hub>,
        timeout: Duration,
    ) -> Self {
        let scope = if hub.is_some() {
            QuoteScope::Hub
        } else {
            QuoteScope::Global
        };
        let mut query = Vec::new();
        let url = match provider {
            MarketProvider::Fuzzwork => {
                let types = ids
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                query.push(("types", types));
                if let Some(hub) = hub {
                    query.push(("station", hub.station.to_string()));
                }
                FUZZWORK.into()
            }
            MarketProvider::Serenity | MarketProvider::Tranquility => {
                query.extend(ids.iter().map(|id| ("typeid", id.to_string())));
                if let Some(hub) = hub {
                    query.push(("usesystem", hub.system.to_string()));
                }
                match provider {
                    MarketProvider::Serenity => CEVE_SERENITY,
                    _ => CEVE_TRANQUILITY,
                }
                .into()
            }
            MarketProvider::EveTycoon => {
                let hub = hub.expect("EveTycoon requests one type at its configured hub");
                query.push(("locationId", hub.station.to_string()));
                format!("{EVE_TYCOON}/{}/{}", hub.region, ids[0])
            }
        };
        Self {
            provider,
            scope,
            ids,
            url,
            query,
            timeout,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Hub {
    pub system: TypeId,
    region: TypeId,
    station: TypeId,
}

impl Hub {
    pub fn from_system(system: TypeId) -> Option<Self> {
        let (region, station) = match system {
            30000142 => (10000002, 60003760),
            30002187 => (10000043, 60008494),
            30002659 => (10000032, 60011866),
            30002510 => (10000030, 60004588),
            30002053 => (10000042, 60005686),
            _ => return None,
        };
        Some(Self {
            system,
            region,
            station,
        })
    }
}

pub(super) type GetResponse<'a> =
    Pin<Box<dyn Future<Output = Result<Response, RequestFailure>> + Send + 'a>>;

pub(super) trait Transport: Send + Sync {
    fn has_proxy(&self) -> Result<bool, ()>;
    fn get<'a>(&'a self, request: &'a Request) -> GetResponse<'a>;
}

impl Transport for DirectTransport {
    fn has_proxy(&self) -> Result<bool, ()> {
        has_windows_proxy()
    }

    fn get<'a>(&'a self, request: &'a Request) -> GetResponse<'a> {
        let mut url =
            Url::parse(&request.url).expect("market request URLs are prepared from constants");
        url.query_pairs_mut().extend_pairs(&request.query);
        Box::pin(self.fetch(url, request.timeout))
    }
}
