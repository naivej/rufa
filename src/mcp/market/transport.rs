//! Direct HTTPS transport limited to the provider requests prepared by the resolver.

use std::{future::Future, pin::Pin, sync::OnceLock, time::Duration};

use reqwest::{Client, Url, redirect::Policy};
use schemars::JsonSchema;
use serde::Serialize;

use rufa::{TypeId, preview::MarketProvider};

const MAX_RESPONSE_BYTES: usize = 256 * 1024;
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

pub(super) struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum RequestFailure {
    Timeout,
    TransportError,
    ResponseTooLarge,
    InvalidPayload,
    HttpStatus,
}

pub(super) type GetResponse<'a> =
    Pin<Box<dyn Future<Output = Result<Response, RequestFailure>> + Send + 'a>>;

pub(super) trait Transport: Send + Sync {
    fn has_proxy(&self) -> Result<bool, ()>;
    fn get<'a>(&'a self, request: &'a Request) -> GetResponse<'a>;
}

#[derive(Default)]
pub(super) struct DirectTransport {
    client: OnceLock<Result<Client, ()>>,
}

impl DirectTransport {
    async fn request(&self, request: &Request) -> Result<Response, RequestFailure> {
        let client = self
            .client
            .get_or_init(|| {
                Client::builder()
                    .https_only(true)
                    .redirect(Policy::none())
                    .no_proxy()
                    .retry(reqwest::retry::never())
                    .user_agent(concat!("Rufa/", env!("CARGO_PKG_VERSION")))
                    .build()
                    .map_err(|_| ())
            })
            .as_ref()
            .map_err(|()| RequestFailure::TransportError)?;
        let mut url =
            Url::parse(&request.url).expect("market request URLs are prepared from constants");
        url.query_pairs_mut().extend_pairs(&request.query);
        let mut response = client
            .get(url)
            .timeout(request.timeout)
            .send()
            .await
            .map_err(request_failure)?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        if response.status().is_success() {
            if response
                .content_length()
                .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
            {
                return Err(RequestFailure::ResponseTooLarge);
            }
            while let Some(chunk) = response.chunk().await.map_err(request_failure)? {
                if chunk.len() > MAX_RESPONSE_BYTES - body.len() {
                    return Err(RequestFailure::ResponseTooLarge);
                }
                body.extend_from_slice(&chunk);
            }
        }
        Ok(Response { status, body })
    }
}

impl Transport for DirectTransport {
    fn has_proxy(&self) -> Result<bool, ()> {
        has_windows_proxy()
    }

    fn get<'a>(&'a self, request: &'a Request) -> GetResponse<'a> {
        Box::pin(self.request(request))
    }
}

fn has_windows_proxy() -> Result<bool, ()> {
    use std::ptr;

    use windows_sys::{
        Win32::{
            Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
            System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW},
        },
        w,
    };

    if ["http_proxy", "https_proxy", "all_proxy"]
        .into_iter()
        .any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()))
    {
        return Ok(true);
    }
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");
    let mut enabled = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // Check for configured proxies without reading proxy addresses or credentials.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("ProxyEnable"),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            ptr::from_mut(&mut enabled).cast(),
            &mut size,
        )
    };
    match result {
        ERROR_SUCCESS if enabled != 0 => return Ok(true),
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => (),
        _ => return Err(()),
    }
    let mut size = 0;
    // A configured PAC URL also prevents using a direct provider route.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("AutoConfigURL"),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut size,
        )
    };
    match result {
        ERROR_SUCCESS => Ok(size > std::mem::size_of::<u16>() as u32),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(false),
        _ => Err(()),
    }
}

fn request_failure(error: reqwest::Error) -> RequestFailure {
    if error.is_timeout() {
        RequestFailure::Timeout
    } else {
        RequestFailure::TransportError
    }
}
