//! The loopback browser entry point. Only an explicit same-origin form starts consent.

use std::sync::Arc;

use axum::{
    Router,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use serde::Deserialize;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{CALLBACK_PATH, ConsentCallback, Esi};

pub(super) fn router(esi: Arc<Esi>) -> Router {
    Router::new()
        .route("/esi/connect/{start}", get(start_page).post(start))
        .route(
            CALLBACK_PATH,
            get(callback).head(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        )
        .route("/esi/result/{outcome}", get(result))
        .with_state(esi)
}

async fn start_page(
    State(esi): State<Arc<Esi>>,
    Path(start): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(start) = Uuid::parse_str(&start)
        .ok()
        .filter(|_| trusted_host(&esi, &headers))
    else {
        return unavailable();
    };
    if !esi.start_page_is_pending(start) {
        return unavailable();
    }
    #[cfg(feature = "esi-development-vault")]
    let mut response = if esi.remembers_grant() {
        page(
            StatusCode::OK,
            concat!(
                "<h1>Connect an EVE character and remember access</h1>",
                "<p>Rufa requests permission to read this character’s trained skills and saved fittings.</p>",
                "<p>Continuing also allows Rufa to protect a refresh grant for this Windows user so a later development process can reconnect without opening the browser.</p>",
                "<p>Continue only if you want Rufa to remember this access. Close this page to decline. You can ask Rufa to forget the grant later.</p>",
                "<form method=post><button type=submit>Continue to EVE Online</button></form>",
            ),
        )
    } else {
        session_start_page()
    };
    #[cfg(not(feature = "esi-development-vault"))]
    let mut response = session_start_page();
    // `no-referrer` makes browsers submit this form with `Origin: null`.
    // Keep the origin for this loopback POST and suppress cross-origin referrals.
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    response
}

fn session_start_page() -> Response {
    page(
        StatusCode::OK,
        concat!(
            "<h1>Connect an EVE character to Rufa</h1>",
            "<p>Rufa requests permission to read this character’s skills and saved fittings.</p>",
            "<p>Continue to EVE Online to sign in and choose a character.</p>",
            "<form method=post><button type=submit>Continue to EVE Online</button></form>",
        ),
    )
}

async fn start(
    State(esi): State<Arc<Esi>>,
    Path(start): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !trusted_host(&esi, &headers)
        || !one_header(
            &headers,
            header::ORIGIN,
            &format!("http://{}", esi.authority()),
        )
    {
        return page(
            StatusCode::FORBIDDEN,
            "<h1>Open the sign-in link from Rufa</h1>",
        );
    }
    match Uuid::parse_str(&start)
        .ok()
        .and_then(|start| esi.start_authorization(start).ok())
    {
        Some(url) => protected(Redirect::to(url.as_str()).into_response()),
        None => unavailable(),
    }
}

#[derive(Deserialize)]
struct Callback {
    state: String,
    code: Option<String>,
    error: Option<String>,
}

async fn callback(
    State(esi): State<Arc<Esi>>,
    headers: HeaderMap,
    request: Result<Query<Callback>, QueryRejection>,
) -> Response {
    if !trusted_host(&esi, &headers) {
        return unavailable();
    }
    let Ok(Query(Callback { state, code, error })) = request else {
        return unavailable();
    };
    if state.len() != 43
        || code.is_some() == error.is_some()
        || code
            .as_ref()
            .is_some_and(|code| code.is_empty() || code.len() > 4096)
        || error
            .as_ref()
            .is_some_and(|error| error.is_empty() || error.len() > 128)
    {
        return unavailable();
    }
    let code = code.map(Zeroizing::new);
    let callback = match (&code, error.as_deref()) {
        (Some(code), None) => ConsentCallback::Code(code.as_str()),
        (None, Some("access_denied")) => ConsentCallback::Denied,
        (None, Some(error)) => ConsentCallback::ProviderError {
            retryable: matches!(error, "server_error" | "temporarily_unavailable"),
        },
        _ => return unavailable(),
    };
    let outcome = match esi.callback(&state, callback).await {
        Ok(true) => "connected",
        _ => "unavailable",
    };
    protected(Redirect::to(&format!("/esi/result/{outcome}")).into_response())
}

async fn result(
    State(esi): State<Arc<Esi>>,
    Path(outcome): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !trusted_host(&esi, &headers) {
        return unavailable();
    }
    match outcome.as_str() {
        "connected" => page(
            StatusCode::OK,
            "<h1>Character connected to Rufa</h1><p>Return to your MCP session.</p>",
        ),
        _ => unavailable(),
    }
}

fn trusted_host(esi: &Esi, headers: &HeaderMap) -> bool {
    one_header(headers, header::HOST, &esi.authority())
}

fn one_header(headers: &HeaderMap, name: header::HeaderName, expected: &str) -> bool {
    let mut values = headers.get_all(name).iter();
    values
        .next()
        .is_some_and(|value| value.as_bytes() == expected.as_bytes())
        && values.next().is_none()
}

fn unavailable() -> Response {
    page(
        StatusCode::BAD_REQUEST,
        "<h1>Sign-in unavailable</h1><p>Return to your MCP session for the connection status.</p>",
    )
}

fn page(status: StatusCode, body: &'static str) -> Response {
    protected((status, Html(format!("<!doctype html><html lang=en><meta charset=utf-8><title>Rufa EVE sign-in</title><main>{body}</main></html>"))).into_response())
}

fn protected(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'none'; form-action 'self' https://login.eveonline.com; frame-ancestors 'none'; base-uri 'none'",
    ));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}
