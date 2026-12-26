//! Loopback browser endpoints for one-time, player-approved EVE fitting pushes.

use std::sync::Arc;

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, RawQuery, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use serde::Deserialize;

use super::{
    ConsentCallback, Esi,
    browser::{trusted_host, trusted_same_origin},
    push::{
        AuthorizeRequest, BrowserFitView, COMBINED_SCOPE_REJECTED_DETAIL, PushCallbackOutcome,
        PushManager, SelectionPageData, UrlToken, WRITE_SCOPE_REFUSED_DETAIL,
    },
};

const MAX_FORM_BYTES: usize = 256 * 1024;
const MAX_JSON_BYTES: usize = 128 * 1024;
const REVIEW_CSS: &str = include_str!("push_review.css");
const REVIEW_JS: &str = include_str!("push_review.js");
const HANDOFF_JS: &str = include_str!("push_handoff.js");

pub(super) fn routes() -> Router<Arc<Esi>> {
    Router::new()
        .route("/esi/push-assets/review.css", get(asset_css))
        .route("/esi/push-assets/review.js", get(asset_review_js))
        .route("/esi/push-assets/handoff.js", get(asset_handoff_js))
        .route("/esi/push/{token}", get(review_page))
        .route("/esi/push/{token}/status", get(status_endpoint))
        .route(
            "/esi/push/{token}/verified-status",
            post(verified_status_endpoint),
        )
        .route("/esi/push/{token}/authorize", post(authorize_endpoint))
        .route("/esi/push/{token}/cancel", post(cancel_endpoint))
        .route("/esi/push/{token}/handoff", post(handoff_endpoint))
        .route("/esi/push/{token}/approve", post(approve_endpoint))
        .route("/esi/push/{token}/stop", post(stop_endpoint))
        .route("/esi/push/{token}/acknowledge", post(acknowledge_endpoint))
        .layer(DefaultBodyLimit::max(MAX_FORM_BYTES))
}

async fn asset_css(
    State(esi): State<Arc<Esi>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    serve_asset(&esi, query, &headers, "text/css; charset=utf-8", REVIEW_CSS)
}

async fn asset_review_js(
    State(esi): State<Arc<Esi>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    serve_asset(
        &esi,
        query,
        &headers,
        "text/javascript; charset=utf-8",
        REVIEW_JS,
    )
}

async fn asset_handoff_js(
    State(esi): State<Arc<Esi>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    serve_asset(
        &esi,
        query,
        &headers,
        "text/javascript; charset=utf-8",
        HANDOFF_JS,
    )
}

fn serve_asset(
    esi: &Esi,
    query: Option<String>,
    headers: &HeaderMap,
    content_type: &'static str,
    body: &'static str,
) -> Response {
    if query.is_some() || !trusted_host(esi, headers) {
        return unavailable_page();
    }
    let mut response = (StatusCode::OK, body).into_response();
    let response_headers = response.headers_mut();
    response_headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

pub(super) async fn handle_callback(
    esi: &Arc<Esi>,
    state: &str,
    callback: &ConsentCallback<'_>,
) -> Option<Response> {
    match esi.push_callback(state, callback).await? {
        PushCallbackOutcome::Ready { channel, receipt } => {
            let body = format!(
                concat!(
                    "<!doctype html><html lang=en><head><meta charset=utf-8>",
                    "<title>Rufa EVE sign-in received</title>",
                    "<link rel=stylesheet href=\"/esi/push-assets/review.css\">",
                    "</head><body><main id=handoff-data class=card data-channel=\"{}\" data-receipt=\"{}\">",
                    "<span class=label>Rufa</span>",
                    "<h1>Sign-in received</h1>",
                    "<p id=handoff-note>Passing confirmation to your original review tab. Closing this tab sends nothing.</p>",
                    "</main><script src=\"/esi/push-assets/handoff.js\"></script></body></html>"
                ),
                escape_html(&channel),
                escape_html(&receipt),
            );
            Some(handoff_protected(
                (StatusCode::OK, Html(body)).into_response(),
            ))
        }
        PushCallbackOutcome::ScopeRefused => Some(page_error_titled(
            StatusCode::FORBIDDEN,
            "Write permission missing",
            WRITE_SCOPE_REFUSED_DETAIL,
        )),
        PushCallbackOutcome::CombinedScopeRejected => Some(page_error_titled(
            StatusCode::FORBIDDEN,
            "Combined permission rejected",
            COMBINED_SCOPE_REJECTED_DETAIL,
        )),
        PushCallbackOutcome::Denied | PushCallbackOutcome::Unavailable => Some(handoff_protected(
            Redirect::to("/esi/result/unavailable").into_response(),
        )),
    }
}

async fn review_page(
    State(esi): State<Arc<Esi>>,
    Path(token): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if query.is_some() || !trusted_host(&esi, &headers) {
        return unavailable_page();
    }
    let Some(url_token) = UrlToken::parse(&token) else {
        return unavailable_page();
    };
    let Some(push) = esi.push.as_ref() else {
        return unavailable_page();
    };
    match push.selection_page(url_token) {
        Ok(Some(data)) => render_selection_page(&data),
        Ok(None) => render_progress_page(&token),
        Err(_) => unavailable_page(),
    }
}

struct JsonError {
    status: StatusCode,
    code: &'static str,
    detail: &'static str,
}

impl JsonError {
    const fn new(status: StatusCode, code: &'static str, detail: &'static str) -> Self {
        Self {
            status,
            code,
            detail,
        }
    }
}

impl IntoResponse for JsonError {
    fn into_response(self) -> Response {
        json_error(self.status, self.code, self.detail)
    }
}

const REVIEW_UNAVAILABLE_ERR: JsonError = JsonError::new(
    StatusCode::NOT_FOUND,
    "review_unavailable",
    "Review unavailable.",
);

fn require_review_target<'a>(
    esi: &'a Esi,
    token: &str,
) -> Result<(UrlToken, &'a PushManager), JsonError> {
    let url_token = UrlToken::parse(token).ok_or(REVIEW_UNAVAILABLE_ERR)?;
    let push = esi.push.as_deref().ok_or(REVIEW_UNAVAILABLE_ERR)?;
    Ok((url_token, push))
}

fn require_same_origin_review<'a>(
    esi: &'a Esi,
    token: &str,
    headers: &HeaderMap,
) -> Result<(UrlToken, &'a PushManager), JsonError> {
    if !trusted_same_origin(esi, headers) {
        return Err(JsonError::new(
            StatusCode::FORBIDDEN,
            "permission_denied",
            "Untrusted origin.",
        ));
    }
    require_review_target(esi, token)
}

fn require_same_origin_json<'a, T: serde::de::DeserializeOwned>(
    esi: &'a Esi,
    token: &str,
    headers: &HeaderMap,
    body: &Bytes,
    invalid_message: &'static str,
) -> Result<(UrlToken, &'a PushManager, T), JsonError> {
    let (url_token, push) = require_same_origin_review(esi, token, headers)?;
    let parsed = parse_json::<T>(body)
        .map_err(|_| JsonError::new(StatusCode::BAD_REQUEST, "invalid_input", invalid_message))?;
    Ok((url_token, push, parsed))
}

fn json_result<T: serde::Serialize>(result: Result<T, rufa::preview::Issue>) -> Response {
    match result {
        Ok(value) => json_ok(&value),
        Err(err) => json_error(issue_status(err.code), err.code, &err.detail),
    }
}

async fn status_endpoint(
    State(esi): State<Arc<Esi>>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Result<Response, JsonError> {
    if !trusted_host(&esi, &headers) {
        return Err(JsonError::new(
            StatusCode::BAD_REQUEST,
            "invalid_host",
            "Untrusted host.",
        ));
    }
    let (url_token, push) = require_review_target(&esi, &token)?;
    Ok(match push.status_by_url(url_token) {
        Ok(status) => json_ok(&status),
        Err(err) => json_error(StatusCode::NOT_FOUND, err.code, &err.detail),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifiedStatusBody {
    tab_secret: String,
}

async fn verified_status_endpoint(
    State(esi): State<Arc<Esi>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, JsonError> {
    let (url_token, push, req) = require_same_origin_json::<VerifiedStatusBody>(
        &esi,
        &token,
        &headers,
        &body,
        "Invalid request body.",
    )?;
    Ok(json_result(
        push.verified_status_by_url(url_token, &req.tab_secret),
    ))
}

async fn authorize_endpoint(
    State(esi): State<Arc<Esi>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !trusted_same_origin(&esi, &headers) {
        return page_error(
            StatusCode::FORBIDDEN,
            "Open the review link from Rufa and submit from that page.",
        );
    }
    let Some(url_token) = UrlToken::parse(&token) else {
        return unavailable_page();
    };
    let Some(req) = parse_authorize_form(&body) else {
        return page_error(
            StatusCode::BAD_REQUEST,
            "The authorization request was invalid. Return to Rufa to review the selection.",
        );
    };
    match esi.push_authorize(url_token, req) {
        Ok(url) => handoff_protected(Redirect::to(url.as_str()).into_response()),
        Err(err) => page_error(issue_status(err.code), &err.detail),
    }
}

async fn cancel_endpoint(
    State(esi): State<Arc<Esi>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, JsonError> {
    let (url_token, push) = require_same_origin_review(&esi, &token, &headers)?;
    let form_token = parse_single_form_field(&body, "form_token").ok_or_else(|| {
        JsonError::new(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "Invalid cancel form.",
        )
    })?;
    Ok(json_result(
        push.cancel_by_form(url_token, &form_token)
            .map(|()| serde_json::json!({ "cancelled": true })),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandoffBody {
    browser_secret: String,
    receipt: String,
}

async fn handoff_endpoint(
    State(esi): State<Arc<Esi>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, JsonError> {
    let (url_token, _, req) = require_same_origin_json::<HandoffBody>(
        &esi,
        &token,
        &headers,
        &body,
        "Invalid handoff body.",
    )?;
    Ok(json_result(esi.push_handoff(
        url_token,
        &req.browser_secret,
        &req.receipt,
    )))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApproveBody {
    tab_secret: String,
    approval_token: String,
    selected_indices: Vec<usize>,
}

async fn approve_endpoint(
    State(esi): State<Arc<Esi>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, JsonError> {
    let (url_token, _, req) = require_same_origin_json::<ApproveBody>(
        &esi,
        &token,
        &headers,
        &body,
        "Invalid approval body.",
    )?;
    Ok(json_result(esi.push_approve(
        url_token,
        &req.tab_secret,
        &req.approval_token,
        &req.selected_indices,
    )))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopBody {
    tab_secret: String,
    stop_token: String,
}

async fn stop_endpoint(
    State(esi): State<Arc<Esi>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, JsonError> {
    let (url_token, push, req) =
        require_same_origin_json::<StopBody>(&esi, &token, &headers, &body, "Invalid stop body.")?;
    Ok(json_result(push.stop_by_tab(
        url_token,
        &req.tab_secret,
        &req.stop_token,
    )))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AcknowledgeBody {
    tab_secret: String,
    ack_token: String,
}

async fn acknowledge_endpoint(
    State(esi): State<Arc<Esi>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, JsonError> {
    let (url_token, push, req) = require_same_origin_json::<AcknowledgeBody>(
        &esi,
        &token,
        &headers,
        &body,
        "Invalid acknowledgement body.",
    )?;
    Ok(json_result(push.acknowledge_by_tab(
        url_token,
        &req.tab_secret,
        &req.ack_token,
    )))
}

fn parse_json<T: serde::de::DeserializeOwned>(bytes: &Bytes) -> Result<T, ()> {
    if bytes.is_empty() || bytes.len() > MAX_JSON_BYTES {
        return Err(());
    }
    serde_json::from_slice(bytes).map_err(|_| ())
}

fn parse_form_pairs(bytes: &Bytes) -> Option<Vec<(String, String)>> {
    if bytes.is_empty() || bytes.len() > MAX_FORM_BYTES {
        return None;
    }
    let raw = std::str::from_utf8(bytes).ok()?;
    if raw.contains('#') {
        return None;
    }
    let url = reqwest::Url::parse(&format!("http://127.0.0.1/?{raw}")).ok()?;
    Some(
        url.query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect(),
    )
}

fn parse_single_form_field(bytes: &Bytes, expected_key: &str) -> Option<String> {
    let pairs = parse_form_pairs(bytes)?;
    if pairs.len() != 1 || pairs[0].0 != expected_key {
        return None;
    }
    Some(pairs.into_iter().next()?.1)
}

fn parse_authorize_form(bytes: &Bytes) -> Option<AuthorizeRequest> {
    let pairs = parse_form_pairs(bytes)?;
    let mut form_token = None;
    let mut secret_digest = None;
    let mut channel = None;
    let mut selected_indices = Vec::new();
    for (key, value) in pairs {
        match key.as_str() {
            "form_token" if form_token.is_none() => form_token = Some(value),
            "secret_digest" if secret_digest.is_none() => {
                secret_digest = Some(parse_hex_32(&value)?);
            }
            "channel" if channel.is_none() => {
                if value.len() != 43
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    return None;
                }
                channel = Some(value);
            }
            "selected" => {
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                selected_indices.push(value.parse::<usize>().ok()?);
            }
            _ => return None,
        }
    }
    Some(AuthorizeRequest {
        form_token: form_token?,
        secret_digest: secret_digest?,
        channel: channel?,
        selected_indices,
    })
}

fn parse_hex_32(raw: &str) -> Option<[u8; 32]> {
    if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&raw[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn issue_status(code: &str) -> StatusCode {
    match code {
        "permission_denied" => StatusCode::FORBIDDEN,
        "review_unavailable" => StatusCode::NOT_FOUND,
        "needs_in_game_check" => StatusCode::CONFLICT,
        _ => StatusCode::BAD_REQUEST,
    }
}

fn render_selection_page(data: &SelectionPageData) -> Response {
    let mut html = String::with_capacity(4096);
    let heading = if data.fits.len() == 1 {
        "Review a fitting to send"
    } else {
        "Review fittings to send"
    };
    let single = data.fits.len() == 1;
    html.push_str(&format!(
        concat!(
            "<!doctype html><html lang=en><head><meta charset=utf-8>",
            "<meta name=viewport content=\"width=device-width, initial-scale=1\">",
            "<title>Rufa · {}</title>",
            "<link rel=stylesheet href=\"/esi/push-assets/review.css\">",
            "</head><body>",
            "<header><div class=head-main><span class=label>Rufa · One-time EVE push</span>",
            "<h1>{}</h1>",
            "<p class=meta>{} · <strong>{}</strong> (ID {}) · Review limit {} s · Push limit {} s</p></div>",
            "<span id=deadline class=deadline-pill>Review · {} s left</span></header>",
            "<main id=push-app data-mode=select data-token=\"{}\" data-auth-token=\"{}\" data-cancel-token=\"{}\">",
            "<section id=status-box class=\"card status-banner\" hidden role=status><p id=status-text></p></section>",
            "<section id=selection-section class=card>",
            "<p>Your character connection stays read-only. EVE’s write permission covers both creation and deletion. ",
            "Rufa will only create the fittings you confirm. Keep this review tab open while you sign in on a separate tab.</p>"
        ),
        escape_html(heading),
        escape_html(heading),
        escape_html(data.server),
        escape_html(&data.character.name),
        data.character.id,
        data.review_timeout_seconds,
        data.push_timeout_seconds,
        data.remaining_seconds,
        escape_html(&data.review_url_token),
        escape_html(&data.authorize_form_token),
        escape_html(&data.cancel_form_token),
    ));

    if !single {
        html.push_str(&format!(
            concat!(
                "<div class=toolbar><div class=row>",
                "<button type=button id=select-all class=sm>Select all</button>",
                "<button type=button id=deselect-all class=sm>Deselect all</button>",
                "<button type=button id=expand-all class=sm>Expand all</button>",
                "<button type=button id=collapse-all class=sm>Collapse all</button>",
                "</div><span class=meta id=selected-count role=status>{} of {} selected</span></div>"
            ),
            data.fits.len(),
            data.fits.len(),
        ));
    }

    html.push_str("<div class=fit-list>");
    for (idx, fit) in data.fits.iter().enumerate() {
        html.push_str(&render_fit_tab(idx, fit, single));
    }
    html.push_str(concat!(
        "</div>",
        "<div class=actions>",
        "<button type=button id=cancel-btn>Cancel</button>",
        "<button type=button id=authorize-btn class=primary>Authorize with EVE</button>",
        "</div></section>",
        "<div id=dynamic-area></div>",
        "</main><script src=\"/esi/push-assets/review.js\"></script></body></html>"
    ));
    review_protected((StatusCode::OK, Html(html)).into_response())
}

fn render_fit_tab(idx: usize, fit: &BrowserFitView, expanded_by_default: bool) -> String {
    let open_attr = if expanded_by_default { " open" } else { "" };
    let checkbox = if expanded_by_default {
        String::new()
    } else {
        format!(
            "<input type=checkbox name=fit-select value=\"{idx}\" checked aria-label=\"Select {}\">",
            escape_html(&fit.meta.final_name)
        )
    };
    let item_word = if fit.item_count == 1 { "item" } else { "items" };
    let mut out = format!(
        concat!(
            "<details class=fit-tab{}>",
            "<summary><div class=tab-left>",
            "{}",
            "<span class=chev aria-hidden=true>&#9656;</span>",
            "<div class=tab-title><h3 class=fit-name>{} · {}</h3>",
            "<div class=tab-sub>Fit #{} · ws {} rev {} ({}) · {} {}</div></div>",
            "</div><div class=tab-right>",
            "<button type=button class=\"sm copy-eft-btn\">Copy EFT</button>",
            "</div></summary><div class=tab-body>",
            "<pre class=eft>{}</pre>"
        ),
        open_attr,
        checkbox,
        escape_html(&fit.meta.ship_name),
        escape_html(&fit.meta.final_name),
        fit.meta.position,
        fit.meta.workspace,
        fit.meta.revision,
        escape_html(&fit.meta.origin),
        fit.item_count,
        item_word,
        escape_html(&fit.eft_text),
    );
    if !fit.description.is_empty() {
        out.push_str(&format!(
            "<p class=meta>Description sent to EVE:</p><div class=notes>{}</div>",
            escape_html(&fit.description)
        ));
    }
    if !fit.differences.is_empty() || !fit.warnings.is_empty() {
        out.push_str("<ul class=notes-list>");
        for d in &fit.differences {
            out.push_str(&format!("<li>{}</li>", escape_html(d)));
        }
        for w in &fit.warnings {
            out.push_str(&format!("<li>{}</li>", escape_html(w)));
        }
        out.push_str("</ul>");
    }
    if !fit.fitting_diagnostics.is_empty() {
        out.push_str(
            "<div class=\"card warning\"><span class=label>Fitting diagnostics</span><ul class=notes-list>",
        );
        for d in &fit.fitting_diagnostics {
            out.push_str(&format!("<li>{}</li>", escape_html(d)));
        }
        out.push_str("</ul></div>");
    }
    out.push_str("</div></details>");
    out
}

fn render_progress_page(token: &str) -> Response {
    let html = format!(
        concat!(
            "<!doctype html><html lang=en><head><meta charset=utf-8>",
            "<meta name=viewport content=\"width=device-width, initial-scale=1\">",
            "<title>Rufa · Fitting review status</title>",
            "<link rel=stylesheet href=\"/esi/push-assets/review.css\">",
            "</head><body>",
            "<header><div class=head-main><span class=label>Rufa · Read-only progress</span>",
            "<h1>Fitting review status</h1></div></header>",
            "<main id=push-app data-mode=progress data-token=\"{}\">",
            "<section id=status-box class=\"card status-banner\" hidden role=status><p id=status-text></p></section>",
            "<div id=dynamic-area><p class=meta>Loading review status…</p></div>",
            "</main><script src=\"/esi/push-assets/review.js\"></script></body></html>"
        ),
        escape_html(token),
    );
    review_protected((StatusCode::OK, Html(html)).into_response())
}

fn unavailable_page() -> Response {
    page_error(
        StatusCode::NOT_FOUND,
        "This fitting review is unavailable, expired or closed. Return to your MCP session for status.",
    )
}

fn page_error(status: StatusCode, message: &str) -> Response {
    page_error_titled(status, "Review unavailable", message)
}

fn page_error_titled(status: StatusCode, title: &str, message: &str) -> Response {
    let html = format!(
        concat!(
            "<!doctype html><html lang=en><head><meta charset=utf-8>",
            "<title>Rufa · {}</title>",
            "<link rel=stylesheet href=\"/esi/push-assets/review.css\">",
            "</head><body><main class=card><span class=label>Rufa</span>",
            "<h1>{}</h1><p>{}</p></main></body></html>"
        ),
        escape_html(title),
        escape_html(title),
        escape_html(message),
    );
    handoff_protected((status, Html(html)).into_response())
}

fn json_response(status: StatusCode, bytes: Vec<u8>) -> Response {
    let mut response = (status, bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

fn json_ok<T: serde::Serialize>(value: &T) -> Response {
    let bytes = serde_json::to_vec(value).expect("push response is serializable");
    json_response(StatusCode::OK, bytes)
}

fn json_error(status: StatusCode, code: &str, detail: &str) -> Response {
    let bytes = serde_json::to_vec(&serde_json::json!({ "code": code, "detail": detail }))
        .expect("error json");
    json_response(status, bytes)
}

fn protected_headers(
    mut response: Response,
    referrer: &'static str,
    csp: &'static str,
) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static(referrer));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(csp),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin"),
    );
    response
}

fn review_protected(response: Response) -> Response {
    protected_headers(
        response,
        "same-origin",
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; form-action 'self' https://login.eveonline.com; frame-ancestors 'none'; base-uri 'none'",
    )
}

fn handoff_protected(response: Response) -> Response {
    protected_headers(
        response,
        "no-referrer",
        "default-src 'none'; script-src 'self'; style-src 'self'; form-action 'self' https://login.eveonline.com; frame-ancestors 'none'; base-uri 'none'",
    )
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            other => out.push(other),
        }
    }
    out
}
