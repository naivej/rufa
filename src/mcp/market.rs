//! Explicit read-only price resolution through the pinned Pyfa market providers.

mod providers;
#[cfg(test)]
mod tests;
mod transport;

use std::{sync::Arc, time::Duration};

use schemars::JsonSchema;
use serde::Serialize;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use rufa::{
    TypeId,
    preview::{
        Issue, MarketNetwork, MarketPriceInputs, MarketPriceItem, MarketProvider,
        MarketQuotePurpose, Preview, Quote, ResolveMarketQuotes, StoredPrice,
    },
};

use transport::{DirectTransport, Hub, QuoteScope, Request, RequestFailure, Response, Transport};

const MAX_ACTIVE_RESOLVERS: usize = 2;
const MIN_PROVIDER_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct MarketClient {
    slots: Arc<Semaphore>,
    transport: Box<dyn Transport>,
}

impl Default for MarketClient {
    fn default() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(MAX_ACTIVE_RESOLVERS)),
            transport: Box::<DirectTransport>::default(),
        }
    }
}

#[derive(Serialize, JsonSchema)]
pub(super) struct MarketQuotes {
    profile: u64,
    purpose: MarketQuotePurpose,
    pricing_snapshot_sha256: String,
    as_of_unix_seconds: f64,
    system_id: Option<TypeId>,
    provider_order: Vec<MarketProvider>,
    provider_access: ProviderAccess,
    /// Quotes for supported fitting and purchase items can be passed to their pricing tools.
    quotes: Vec<Quote>,
    items: Vec<MarketQuoteRow>,
    attempts: Vec<ProviderAttempt>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum ProviderAccess {
    NoRefreshNeeded,
    Disabled,
    Attempted,
}

#[derive(Serialize, JsonSchema)]
struct MarketQuoteRow {
    type_id: TypeId,
    stored: Option<StoredPrice>,
    valid_through_unix_seconds: Option<f64>,
    outcome: QuoteOutcome,
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum QuoteOutcome {
    Cached,
    NotMarketed,
    Disabled,
    Resolved {
        provider: MarketProvider,
        received_isk: f64,
    },
    UnrepresentableQuote {
        provider: MarketProvider,
        /// A finite provider value when it can be retained safely in the receipt.
        received_isk: Option<f64>,
    },
    FetchTimeout,
    FetchFail,
}

#[derive(Serialize, JsonSchema)]
struct ProviderAttempt {
    provider: MarketProvider,
    scope: QuoteScope,
    type_ids: Vec<TypeId>,
    http_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    issue: Option<RequestFailure>,
}

struct QuoteEntry {
    item: MarketPriceItem,
    outcome: Option<QuoteOutcome>,
}

impl QuoteEntry {
    fn new(item: MarketPriceItem) -> Self {
        let outcome = if item.valid {
            Some(QuoteOutcome::Cached)
        } else if !item.marketable {
            Some(QuoteOutcome::NotMarketed)
        } else {
            None
        };
        Self { item, outcome }
    }

    fn output(self, fallback: QuoteOutcome) -> (Quote, MarketQuoteRow) {
        let outcome = self.outcome.unwrap_or(fallback);
        let price = match outcome {
            QuoteOutcome::NotMarketed | QuoteOutcome::UnrepresentableQuote { .. } => None,
            QuoteOutcome::Resolved { received_isk, .. } => Some(received_isk),
            _ => self.item.stored.as_ref().map(|price| price.unit_isk),
        };
        (
            Quote {
                type_id: self.item.type_id,
                unit_isk: price.filter(|&price| price > 0.0),
            },
            MarketQuoteRow {
                type_id: self.item.type_id,
                stored: self.item.stored,
                valid_through_unix_seconds: self.item.valid_through_unix_seconds,
                outcome,
            },
        )
    }
}

impl MarketClient {
    pub(super) async fn resolve(
        &self,
        preview: Arc<Preview>,
        request: ResolveMarketQuotes,
        cancellation: &CancellationToken,
    ) -> Result<MarketQuotes, Issue> {
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map(Arc::new)
            .map_err(|_| {
                issue(
                    "resource_limit",
                    "profile",
                    "Wait for an active market quote request to finish.",
                    true,
                )
            })?;
        let task_permit = permit.clone();
        let mut inputs = run_blocking(cancellation, move || {
            let _permit = task_permit;
            preview.market_price_inputs(request)
        })
        .await?;
        let mut entries: Vec<_> = std::mem::take(&mut inputs.items)
            .into_iter()
            .map(QuoteEntry::new)
            .collect();
        let inputs = Arc::new(inputs);
        let mut attempts = Vec::new();
        let (provider_access, all_timeout) = if inputs.network == MarketNetwork::Disabled {
            (ProviderAccess::Disabled, false)
        } else if entries.iter().all(|entry| entry.outcome.is_some()) {
            (ProviderAccess::NoRefreshNeeded, false)
        } else {
            let hub = valid_transport_settings(&inputs, self.transport.as_ref())?;
            let all_timeout = self
                .refresh(
                    &inputs,
                    hub,
                    &mut entries,
                    &mut attempts,
                    &permit,
                    cancellation,
                )
                .await?;
            (ProviderAccess::Attempted, all_timeout)
        };
        let inputs = run_blocking(cancellation, move || {
            let _permit = permit;
            inputs.ensure_unchanged()?;
            Ok(inputs)
        })
        .await?;
        let (quotes, items) = entries
            .into_iter()
            .map(|entry| {
                let fallback = match provider_access {
                    ProviderAccess::Disabled => QuoteOutcome::Disabled,
                    _ if all_timeout => QuoteOutcome::FetchTimeout,
                    _ => QuoteOutcome::FetchFail,
                };
                entry.output(fallback)
            })
            .unzip();
        Ok(MarketQuotes {
            profile: inputs.profile,
            purpose: inputs.purpose,
            pricing_snapshot_sha256: inputs.pricing_snapshot_sha256.clone(),
            as_of_unix_seconds: inputs.as_of_unix_seconds,
            system_id: inputs.system_id,
            provider_order: inputs.providers.clone(),
            provider_access,
            quotes,
            items,
            attempts,
        })
    }

    async fn refresh(
        &self,
        inputs: &Arc<MarketPriceInputs>,
        hub: Hub,
        entries: &mut [QuoteEntry],
        attempts: &mut Vec<ProviderAttempt>,
        permit: &Arc<OwnedSemaphorePermit>,
        cancellation: &CancellationToken,
    ) -> Result<bool, Issue> {
        let deadline = Instant::now() + Duration::from_secs(inputs.purpose.fetch_timeout_seconds());
        let mut all_timeout = true;
        for (index, &provider) in inputs.providers.iter().enumerate() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() || entries.iter().all(|entry| entry.outcome.is_some()) {
                break;
            }
            // The primary provider gets the greatest weight. Pyfa removes spent
            // providers and allocates the remaining time again before each fallback.
            let weight = (inputs.providers.len() - index) as f64;
            let provider_time = remaining.mul_f64(2.0 / (weight + 1.0));
            let mut fetch = ProviderFetch {
                transport: self.transport.as_ref(),
                inputs,
                permit,
                cancellation,
                provider,
                deadline,
                entries,
                attempts,
            };
            let failure = fetch.run_provider(hub, provider_time).await?;
            all_timeout &= failure == Some(RequestFailure::Timeout);
        }
        Ok(all_timeout)
    }
}

struct ProviderFetch<'a> {
    transport: &'a dyn Transport,
    inputs: &'a Arc<MarketPriceInputs>,
    permit: &'a Arc<OwnedSemaphorePermit>,
    cancellation: &'a CancellationToken,
    provider: MarketProvider,
    deadline: Instant,
    entries: &'a mut [QuoteEntry],
    attempts: &'a mut Vec<ProviderAttempt>,
}

impl ProviderFetch<'_> {
    async fn run_provider(
        &mut self,
        hub: Hub,
        budget: Duration,
    ) -> Result<Option<RequestFailure>, Issue> {
        let ids = pending(self.entries);
        let local_time = budget.mul_f64(2.0 / 3.0).max(MIN_PROVIDER_TIMEOUT);
        if self.provider == MarketProvider::EveTycoon {
            for id in ids {
                if let Some(error) = self.run(vec![id], Some(hub), local_time).await? {
                    return Ok(Some(error));
                }
            }
            return Ok(None);
        }
        if let Some(error) = self.run(ids, Some(hub), local_time).await? {
            return Ok(Some(error));
        }
        let remaining = pending(self.entries);
        if remaining.is_empty() {
            return Ok(None);
        }
        let global_time = budget.div_f64(3.0).max(MIN_PROVIDER_TIMEOUT);
        self.run(remaining, None, global_time).await
    }

    async fn run(
        &mut self,
        ids: Vec<TypeId>,
        hub: Option<Hub>,
        timeout: Duration,
    ) -> Result<Option<RequestFailure>, Issue> {
        if self.cancellation.is_cancelled() {
            return Err(cancelled());
        }
        if self.deadline <= Instant::now() {
            return Ok(Some(RequestFailure::Timeout));
        }
        let inputs = self.inputs.clone();
        let permit = self.permit.clone();
        let recheck = run_blocking(self.cancellation, move || {
            let _permit = permit;
            inputs.ensure_network_unchanged()
        });
        match tokio::time::timeout_at(self.deadline, recheck).await {
            Ok(result) => result?,
            Err(_) => return Ok(Some(RequestFailure::Timeout)),
        }
        let timeout = timeout.min(self.deadline.saturating_duration_since(Instant::now()));
        if timeout.is_zero() {
            return Ok(Some(RequestFailure::Timeout));
        }
        let request = Request::new(self.provider, ids, hub, timeout);
        let response = get_response(self.transport, &request, self.cancellation).await?;
        let mut status = None;
        let error = match response {
            Ok(response) => {
                status = Some(response.status);
                providers::apply_response(&request, &response, |id, price| {
                    if let Some(entry) = self
                        .entries
                        .iter_mut()
                        .find(|entry| entry.item.type_id == id && entry.outcome.is_none())
                    {
                        entry.outcome = Some(
                            if let Some(received_isk) =
                                price.filter(|p: &f64| p.is_finite() && *p >= 0.0)
                            {
                                QuoteOutcome::Resolved {
                                    provider: self.provider,
                                    received_isk,
                                }
                            } else {
                                QuoteOutcome::UnrepresentableQuote {
                                    provider: self.provider,
                                    received_isk: price.filter(|value| value.is_finite()),
                                }
                            },
                        );
                        true
                    } else {
                        false
                    }
                })
                .err()
            }
            Err(error) => Some(error),
        };
        self.attempts.push(ProviderAttempt {
            provider: self.provider,
            scope: request.scope,
            type_ids: request.ids,
            http_status: status,
            issue: error,
        });
        Ok(error)
    }
}

async fn get_response(
    transport: &dyn Transport,
    request: &Request,
    cancellation: &CancellationToken,
) -> Result<Result<Response, RequestFailure>, Issue> {
    tokio::select! {
        biased;
        _ = cancellation.cancelled() => Err(cancelled()),
        result = tokio::time::timeout(request.timeout, transport.get(request)) =>
            Ok(result.unwrap_or(Err(RequestFailure::Timeout))),
    }
}

fn pending(entries: &[QuoteEntry]) -> Vec<TypeId> {
    entries
        .iter()
        .filter(|entry| entry.outcome.is_none())
        .map(|entry| entry.item.type_id)
        .collect()
}

fn valid_transport_settings(
    input: &MarketPriceInputs,
    transport: &dyn Transport,
) -> Result<Hub, Issue> {
    let hub = input.system_id.and_then(Hub::from_system).ok_or_else(|| {
        issue(
            "unsupported_market_system",
            "profile",
            "Select a supported Pyfa market hub.",
            false,
        )
    })?;
    if input.network == MarketNetwork::UnsupportedProxyMode {
        return Err(issue(
            "unsupported_market_proxy",
            "profile",
            "Market quote requests require Pyfa direct mode or automatic mode without a configured proxy.",
            false,
        ));
    }
    match transport.has_proxy() {
        Ok(false) => Ok(hub),
        Ok(true) => Err(issue(
            "unsupported_market_proxy",
            "profile",
            "A system or environment proxy is configured.",
            false,
        )),
        Err(()) => Err(issue(
            "market_proxy_unknown",
            "profile",
            "Rufa could not verify the system proxy configuration.",
            true,
        )),
    }
}

async fn run_blocking<T: Send + 'static>(
    cancellation: &CancellationToken,
    action: impl FnOnce() -> Result<T, Issue> + Send + 'static,
) -> Result<T, Issue> {
    if cancellation.is_cancelled() {
        return Err(cancelled());
    }
    let permit_check = cancellation.clone();
    let task = tokio::task::spawn_blocking(move || {
        if permit_check.is_cancelled() {
            Err(cancelled())
        } else {
            action()
        }
    });
    tokio::select! {
        biased;
        _ = cancellation.cancelled() => Err(cancelled()),
        result = task =>
            result.map_err(|_| issue("market_request_failed", "profile", "The market profile read failed.", true))?,
    }
}

fn cancelled() -> Issue {
    issue(
        "cancelled",
        "profile",
        "Market quote request cancelled.",
        true,
    )
}

fn issue(code: &'static str, field: &'static str, detail: &'static str, retryable: bool) -> Issue {
    Issue::new(code, field, detail, retryable)
}
