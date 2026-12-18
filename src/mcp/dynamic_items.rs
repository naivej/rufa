//! Look up a public Tranquility dynamic item. This route never receives an EVE connection.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use reqwest::Url;
use rufa::preview::{DynamicItemKey, DynamicItemResponse, Issue};
use tokio::sync::watch;

use super::public_http::{DirectTransport, RequestFailure, has_system_proxy};

const MAX_REQUESTS: usize = 4;
const TIMEOUT: Duration = Duration::from_secs(10);
const FIELD: &str = "edits.dynamic_item";
type Reply = Result<DynamicItemResponse, Issue>;
type Pending = watch::Receiver<Option<Reply>>;

#[derive(Default)]
pub(super) struct DynamicItems {
    pending: Mutex<HashMap<DynamicItemKey, Weak<Pending>>>,
    transport: Arc<DirectTransport>,
    #[cfg(test)]
    fixture_port: Option<u16>,
}

fn unavailable() -> Issue {
    Issue::new(
        "provider_unavailable",
        FIELD,
        "EVE did not return a usable dynamic item. Retry or supply the ESI response with source provided.",
        true,
    )
}

#[test]
fn configured_proxy_prevents_building_a_direct_item_request() {
    // Exercise the process environment without mutating another test's
    // transport or making a request to the public endpoint.
    const PROXY: &str = "http://127.0.0.1:1";
    if std::env::var("HtTpS_pRoXy").as_deref() == Ok(PROXY) {
        let key = DynamicItemKey {
            type_id: 47732,
            item_id: 12345,
        };
        let issue = DynamicItems::default().url(key).unwrap_err();
        assert_eq!(issue.code, "unsupported_dynamic_item_proxy");
        return;
    }
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "mcp::dynamic_items::configured_proxy_prevents_building_a_direct_item_request",
        ])
        .env_remove("http_proxy")
        .env_remove("HTTP_PROXY")
        .env_remove("https_proxy")
        .env_remove("HTTPS_PROXY")
        .env_remove("all_proxy")
        .env_remove("ALL_PROXY")
        .env("HtTpS_pRoXy", PROXY)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
}

impl DynamicItems {
    #[cfg(test)]
    pub(super) fn loopback(port: u16) -> Self {
        Self {
            fixture_port: Some(port),
            transport: Arc::new(DirectTransport::loopback()),
            ..Self::default()
        }
    }

    fn url(&self, key: DynamicItemKey) -> Result<Url, Issue> {
        let path = format!(
            "/v1/dogma/dynamic/items/{}/{}/?datasource=tranquility",
            key.type_id, key.item_id
        );
        #[cfg(test)]
        if let Some(port) = self.fixture_port {
            return Ok(Url::parse(&format!("http://127.0.0.1:{port}{path}")).unwrap());
        }
        match has_system_proxy() {
            Ok(false) => (),
            Ok(true) => {
                return Err(Issue::new(
                    "unsupported_dynamic_item_proxy",
                    FIELD,
                    "A proxy is configured. Direct EVE lookup is unavailable. Supply the ESI response with source provided.",
                    false,
                ));
            }
            Err(()) => {
                return Err(Issue::new(
                    "dynamic_item_proxy_unknown",
                    FIELD,
                    "Rufa could not verify the proxy settings. Retry or supply the ESI response with source provided.",
                    true,
                ));
            }
        }
        Ok(Url::parse(&format!("https://esi.evetech.net{path}")).expect("numeric item URL"))
    }

    fn subscribe(&self, key: DynamicItemKey) -> Result<Arc<Pending>, Issue> {
        let url = self.url(key)?;
        let mut pending = self.pending.lock().map_err(|_| unavailable())?;
        pending.retain(|_, entry| entry.strong_count() > 0);
        if let Some(entry) = pending.get(&key).and_then(Weak::upgrade) {
            return Ok(entry);
        }
        if pending.len() >= MAX_REQUESTS {
            return Err(Issue::new(
                "dynamic_item_busy",
                FIELD,
                "Four item lookups are in progress. Wait for one to finish and retry.",
                true,
            ));
        }
        let (tx, rx) = watch::channel(None);
        let entry = Arc::new(rx);
        pending.insert(key, Arc::downgrade(&entry));
        let transport = self.transport.clone();
        // The last subscriber dropping its receiver cancels the request. No
        // response is kept for a later, independent import of the same item.
        tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = tx.closed() => (),
                reply = fetch(&transport, url) => { let _ = tx.send(Some(reply)); }
            }
        });
        Ok(entry)
    }

    pub(super) async fn lookup(&self, key: DynamicItemKey) -> Reply {
        let group = self.subscribe(key)?;
        let mut response = group.as_ref().clone();
        let delivered = response
            .wait_for(Option::is_some)
            .await
            .map_err(|_| unavailable())?;
        delivered.as_ref().expect("present response").clone()
    }
}

async fn fetch(transport: &DirectTransport, url: Url) -> Reply {
    let response = transport.fetch(url, TIMEOUT).await.map_err(|error| match error {
        RequestFailure::ResponseTooLarge => Issue::new("provider_response_too_large", FIELD,
            "The EVE item response exceeds 256 KiB. The item was not added.", false),
        RequestFailure::Timeout => Issue::new("dynamic_item_timeout", FIELD,
            "The EVE lookup timed out after 10 seconds. Retry or supply the ESI response with source provided.", true),
        _ => unavailable(),
    })?;
    match response.status {
        200 => serde_json::from_slice(&response.body).map_err(|_| Issue::new(
            "invalid_dynamic_item_response", FIELD,
            "EVE returned an unreadable item. Expected source_type_id, mutator_type_id and numeric dogma_attributes.", true)),
        404 => Err(Issue::new("dynamic_item_not_found", "edits.dynamic_item.link",
            "EVE could not find this item. Check the type and item IDs or supply a recorded response.", false)),
        status => Err(Issue::new("dynamic_item_http_error", FIELD,
            format!("EVE returned HTTP {status}. The item was not added."),
            matches!(status, 408 | 420 | 429 | 500..=599))),
    }
}
