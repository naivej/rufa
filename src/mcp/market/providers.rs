//! Parsers for responses from the four pinned Pyfa market providers.

use std::fmt;

use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use serde_json::Value;

use rufa::{TypeId, preview::MarketProvider};

use super::transport::{QuoteScope, Request, RequestFailure, Response};

pub(super) fn apply_response(
    request: &Request,
    response: &Response,
    accept: impl FnMut(TypeId, Option<f64>) -> bool,
) -> Result<(), RequestFailure> {
    if !(200..300).contains(&response.status) {
        return Err(RequestFailure::HttpStatus);
    }
    match request.provider {
        MarketProvider::Fuzzwork => fuzzwork(&response.body, accept),
        MarketProvider::Serenity | MarketProvider::Tranquility => {
            ceve_market(&response.body, request.scope, accept)
        }
        MarketProvider::EveTycoon => eve_tycoon(request.ids[0], response, accept),
    }
}

// Pyfa updates a price map in response order. Keep earlier successful results
// if the provider aborts when it reaches a later malformed item.
struct OrderedItems(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for OrderedItems {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Items;

        impl<'de> Visitor<'de> for Items {
            type Value = OrderedItems;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object keyed by type IDs")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = map.next_entry()? {
                    items.push(item);
                }
                Ok(OrderedItems(items))
            }
        }

        deserializer.deserialize_map(Items)
    }
}

fn fuzzwork(
    body: &[u8],
    mut accept: impl FnMut(TypeId, Option<f64>) -> bool,
) -> Result<(), RequestFailure> {
    let items: OrderedItems =
        serde_json::from_slice(body).map_err(|_| RequestFailure::InvalidPayload)?;
    for (key, data) in items.0 {
        let id = key.parse().map_err(|_| RequestFailure::InvalidPayload)?;
        let Some(raw) = data.get("sell").and_then(|sell| sell.get("percentile")) else {
            continue;
        };
        let Some(price) = (match raw {
            Value::String(value) => Some(
                value
                    .trim()
                    .parse()
                    .map_err(|_| RequestFailure::InvalidPayload)?,
            ),
            // Pyfa float() treats true as a found value. Preserve that
            // dispatch decision without returning a boolean as a quote.
            Value::Bool(true) => {
                accept(id, None);
                continue;
            }
            _ => raw.as_f64(),
        }) else {
            continue;
        };
        if price != 0.0 {
            accept(id, Some(price));
        }
    }
    Ok(())
}

fn ceve_market(
    body: &[u8],
    scope: QuoteScope,
    mut accept: impl FnMut(TypeId, Option<f64>) -> bool,
) -> Result<(), RequestFailure> {
    let text = std::str::from_utf8(body).map_err(|_| RequestFailure::InvalidPayload)?;
    let document = roxmltree::Document::parse(text).map_err(|_| RequestFailure::InvalidPayload)?;
    let root = document.root_element();
    let market = if root.has_tag_name("marketstat") {
        root
    } else {
        root.children()
            .find(|node| node.has_tag_name("marketstat"))
            .ok_or(RequestFailure::InvalidPayload)?
    };
    // Provider XML places each type directly beneath marketstat.
    for item in market.children().filter(|node| node.has_tag_name("type")) {
        let id = item
            .attribute("id")
            .and_then(|id| id.parse().ok())
            .ok_or(RequestFailure::InvalidPayload)?;
        let percentile = item
            .children()
            .find(|node| node.has_tag_name("sell"))
            .and_then(|sell| sell.children().find(|node| node.has_tag_name("percentile")))
            .and_then(|node| node.text())
            .ok_or(RequestFailure::InvalidPayload)?;
        let Ok(price) = percentile.trim().parse::<f64>() else {
            continue;
        };
        if price == 0.0 && matches!(scope, QuoteScope::Hub) {
            continue;
        }
        if !accept(id, Some(price)) {
            // CEve updates by type ID and Pyfa aborts this provider for an unexpected row.
            return Err(RequestFailure::InvalidPayload);
        }
    }
    Ok(())
}

fn eve_tycoon(
    id: TypeId,
    response: &Response,
    mut accept: impl FnMut(TypeId, Option<f64>) -> bool,
) -> Result<(), RequestFailure> {
    if response.status != 200 {
        return Ok(());
    }
    #[derive(Deserialize)]
    struct Quote {
        #[serde(rename = "sellAvgFivePercent")]
        price: Value,
    }
    let quote: Quote =
        serde_json::from_slice(&response.body).map_err(|_| RequestFailure::InvalidPayload)?;
    let price = quote.price.as_f64();
    if price != Some(0.0) && quote.price != Value::Bool(false) {
        accept(id, price);
    }
    Ok(())
}
