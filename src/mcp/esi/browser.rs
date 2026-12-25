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
        .merge(super::push_browser::routes())
        .with_state(esi)
}

async fn start_page(
    State(esi): State<Arc<Esi>>,
    Path(start): Path<String>,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
    headers: HeaderMap,
) -> Response {
    // A form with no action inherits any query on the URL the player opened.
    if query.is_some() {
        return unavailable();
    }
    let Some(start) = Uuid::parse_str(&start)
        .ok()
        .filter(|_| trusted_host(&esi, &headers))
    else {
        return unavailable();
    };
    if !esi.start_page_is_pending(start) {
        return unavailable();
    }
    let mut response = if esi.remembers_grant() {
        let startup = if esi.store().is_ok_and(|store| store.startup.is_some()) {
            "When started with these options, Rufa will check this account with EVE in the background. It will not read skills or fittings until requested."
        } else {
            "Automatic checks are off. You can opt in later with --esi-check-on-start."
        };
        page(
            StatusCode::OK,
            &format!(
                concat!(
                    "<h1>Connect an EVE character and remember access</h1>",
                    "<p>Rufa requests permission to read this character’s trained skills and saved fittings.</p>",
                    "<p>Continuing also allows Rufa to protect a refresh grant for this OS user so you can reconnect without opening the browser.</p>",
                    "<p>{}</p>",
                    "<p>Continue only if you want Rufa to remember this access. Close this page to decline. You can ask Rufa to forget the grant later.</p>",
                    "<form method=post><button type=submit>Continue to EVE Online</button></form>",
                ),
                startup
            ),
        )
    } else {
        session_start_page(esi.allow_fitting_writes)
    };
    // `no-referrer` makes browsers submit this form with `Origin: null`.
    // Keep the origin for this loopback POST and suppress cross-origin referrals.
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    response
}

fn session_start_page(allow_writes: bool) -> Response {
    if allow_writes {
        return page(
            StatusCode::OK,
            concat!(
                "<h1>Connect an EVE character to Rufa</h1>",
                "<p>Choose the access for this MCP session. You will select the character on EVE Online.</p>",
                "<form method=post action=\"?fitting_writes=false\"><button type=submit>Read skills and saved fittings</button></form>",
                "<p>Rufa can create fittings and delete individual or all saved fittings for this character. ",
                "Allow it only if you trust the agent to make changes you approve. Rufa keeps the grant in this process.</p>",
                "<form method=post action=\"?fitting_writes=true\"><button type=submit>Also allow fitting changes</button></form>",
            ),
        );
    }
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Consent {
    #[serde(default)]
    fitting_writes: bool,
}

async fn start(
    State(esi): State<Arc<Esi>>,
    selection: Result<Query<Consent>, QueryRejection>,
    Path(start): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !trusted_same_origin(&esi, &headers) {
        return page(
            StatusCode::FORBIDDEN,
            "<h1>Open the sign-in link from Rufa</h1>",
        );
    }
    let Ok(Query(selection)) = selection else {
        return unavailable();
    };
    match Uuid::parse_str(&start).ok().and_then(|start| {
        esi.start_authorization(start, selection.fitting_writes)
            .ok()
    }) {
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
        (None, Some("invalid_scope")) => ConsentCallback::InvalidScope,
        (None, Some(error)) => ConsentCallback::ProviderError {
            retryable: matches!(error, "server_error" | "temporarily_unavailable"),
        },
        _ => return unavailable(),
    };
    if let Some(response) = super::push_browser::handle_callback(&esi, &state, &callback).await {
        return response;
    }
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

pub(super) fn trusted_host(esi: &Esi, headers: &HeaderMap) -> bool {
    one_header(headers, header::HOST, &esi.authority())
}

pub(super) fn trusted_same_origin(esi: &Esi, headers: &HeaderMap) -> bool {
    trusted_host(esi, headers)
        && one_header(
            headers,
            header::ORIGIN,
            &format!("http://{}", esi.authority()),
        )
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

fn page(status: StatusCode, body: &str) -> Response {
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
