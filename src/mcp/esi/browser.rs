//! The loopback browser entry point. Only an explicit same-origin form starts consent.

use std::sync::Arc;

use axum::{
    Router,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use rufa::Locale;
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
    axum::extract::RawQuery(query): axum::extract::RawQuery,
    headers: HeaderMap,
) -> Response {
    // A form with no action inherits any query on the URL the player opened.
    if query.is_some() {
        return unavailable(esi.locale);
    }
    let Some(start) = Uuid::parse_str(&start)
        .ok()
        .filter(|_| trusted_host(&esi, &headers))
    else {
        return unavailable(esi.locale);
    };
    if !esi.start_page_is_pending(start) {
        return unavailable(esi.locale);
    }
    let mut response = if esi.remembers_grant() {
        let locale = esi.locale;
        let startup = if esi.store().is_ok_and(|store| store.startup.is_some()) {
            locale.text("When started with these options, Rufa will check this account with EVE in the background. It will not read skills or fittings until requested.",
                "以这些选项启动时，Rufa 会在后台向 EVE 检查该账号的授权状态。只有收到请求后才会读取技能或装配。")
        } else {
            locale.text(
                "Automatic checks are off. You can opt in later with --esi-check-on-start.",
                "自动检查已关闭。以后可用 --esi-check-on-start 启用。",
            )
        };
        let body = format!(
            "<h1>{}</h1><p>{}</p><p>{}</p><p>{startup}</p><p>{}</p>{}",
            locale.text("Connect an EVE character and remember access", "连接 EVE 角色并记住授权"),
            locale.text("Rufa requests permission to read this character’s trained skills and saved fittings.",
                "Rufa 请求读取该角色已训练的技能和已保存的装配。"),
            locale.text("Continuing also allows Rufa to protect a refresh grant for this OS user so you can reconnect without opening the browser.",
                "继续即允许 Rufa 为当前操作系统用户安全保存刷新授权，以后无需打开浏览器即可重新连接。"),
            locale.text("Continue only if you want Rufa to remember this access. Close this page to decline. You can ask Rufa to forget the grant later.",
                "仅在希望 Rufa 记住该授权时继续。关闭本页可拒绝，以后也可以让 Rufa 忘记授权。"),
            continue_form(locale)
        );
        page(locale, StatusCode::OK, &body)
    } else {
        session_start_page(esi.locale, esi.allow_fitting_writes)
    };
    // `no-referrer` makes browsers submit this form with `Origin: null`.
    // Keep the origin for this loopback POST and suppress cross-origin referrals.
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    response
}

fn continue_form(locale: Locale) -> String {
    format!(
        "<form method=post><button type=submit>{}</button></form>",
        locale.text("Continue to EVE Online", "前往 EVE Online")
    )
}

fn session_start_page(locale: Locale, allow_writes: bool) -> Response {
    let heading = locale.text("Connect an EVE character to Rufa", "将 EVE 角色连接到 Rufa");
    let body = if allow_writes {
        format!(
            concat!(
                "<h1>{}</h1><p>{}</p>",
                "<form method=post action=\"?fitting_writes=false\"><button type=submit>{}</button></form>",
                "<p>{}</p>",
                "<form method=post action=\"?fitting_writes=true\"><button type=submit>{}</button></form>",
            ),
            heading,
            locale.text("Choose the access for this MCP session. You will select the character on EVE Online.",
                "请选择本次 MCP 会话的权限。你将在 EVE Online 网站选择角色。"),
            locale.text("Read skills and saved fittings", "仅读取技能和已保存的装配"),
            locale.text("Rufa can create fittings and delete individual or all saved fittings for this character. Allow it only if you trust the agent to make changes you approve. Rufa keeps the grant in this process.",
                "Rufa 可以为该角色创建装配，也能删除单个或全部已保存的装配。请仅在信任助手会按你的批准操作时授权。该授权只保留在当前进程中。"),
            locale.text("Also allow fitting changes", "同时允许创建和删除装配")
        )
    } else {
        format!(
            "<h1>{heading}</h1><p>{}</p><p>{}</p>{}",
            locale.text(
                "Rufa requests permission to read this character’s skills and saved fittings.",
                "Rufa 请求读取该角色的技能和已保存的装配。"
            ),
            locale.text(
                "Continue to EVE Online to sign in and choose a character.",
                "请前往 EVE Online 登录并选择角色。"
            ),
            continue_form(locale)
        )
    };
    page(locale, StatusCode::OK, &body)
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
    if !trusted_host(&esi, &headers)
        || !one_header(
            &headers,
            header::ORIGIN,
            &format!("http://{}", esi.authority()),
        )
    {
        return page(
            esi.locale,
            StatusCode::FORBIDDEN,
            esi.locale.text(
                "<h1>Open the sign-in link from Rufa</h1>",
                "<h1>请打开 Rufa 提供的登录链接</h1>",
            ),
        );
    }
    let Ok(Query(selection)) = selection else {
        return unavailable(esi.locale);
    };
    match Uuid::parse_str(&start).ok().and_then(|start| {
        esi.start_authorization(start, selection.fitting_writes)
            .ok()
    }) {
        Some(url) => protected(Redirect::to(url.as_str()).into_response()),
        None => unavailable(esi.locale),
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
        return unavailable(esi.locale);
    }
    let Ok(Query(Callback { state, code, error })) = request else {
        return unavailable(esi.locale);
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
        return unavailable(esi.locale);
    }
    let code = code.map(Zeroizing::new);
    let callback = match (&code, error.as_deref()) {
        (Some(code), None) => ConsentCallback::Code(code.as_str()),
        (None, Some("access_denied")) => ConsentCallback::Denied,
        (None, Some(error)) => ConsentCallback::ProviderError {
            retryable: matches!(error, "server_error" | "temporarily_unavailable"),
        },
        _ => return unavailable(esi.locale),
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
        return unavailable(esi.locale);
    }
    match outcome.as_str() {
        "connected" => page(
            esi.locale,
            StatusCode::OK,
            esi.locale.text(
                "<h1>Character connected to Rufa</h1><p>Return to your MCP session.</p>",
                "<h1>角色已连接到 Rufa</h1><p>请返回 MCP 会话。</p>",
            ),
        ),
        _ => unavailable(esi.locale),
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

fn unavailable(locale: Locale) -> Response {
    page(
        locale,
        StatusCode::BAD_REQUEST,
        locale.text("<h1>Sign-in unavailable</h1><p>Return to your MCP session for the connection status.</p>",
            "<h1>暂时无法登录</h1><p>请返回 MCP 会话查看连接状态。</p>"),
    )
}

fn page(locale: Locale, status: StatusCode, body: &str) -> Response {
    let lang = locale.text("en", "zh-CN");
    let title = locale.text("Rufa EVE sign-in", "Rufa · EVE 登录");
    protected((status, Html(format!("<!doctype html><html lang={lang}><meta charset=utf-8><title>{title}</title><main>{body}</main></html>"))).into_response())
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
