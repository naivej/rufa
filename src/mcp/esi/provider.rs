//! Bounded EVE SSO and ESI provider. No token or response is logged.
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use jsonwebtoken::{
    Algorithm, DecodingKey, Validation, decode, decode_header,
    jwk::{AlgorithmParameters, JwkSet, KeyAlgorithm, KeyOperations, PublicKeyUse},
};
use reqwest::{Client, Response, StatusCode};
use rufa::preview::Issue;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

pub(crate) const SCOPES: [&str; 2] = ["esi-skills.read_skills.v1", "esi-fittings.read_fittings.v1"];
pub(crate) const WRITE_SCOPE: &str = "esi-fittings.write_fittings.v1";
const FITTING_SCOPES: [&str; 3] = [SCOPES[0], SCOPES[1], WRITE_SCOPE];
const WRITE_ONLY_SCOPES: [&str; 1] = [WRITE_SCOPE];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScopeSet {
    Read,
    ReadAndWrite,
    WriteOnly,
}

impl ScopeSet {
    pub(super) fn names(self) -> &'static [&'static str] {
        match self {
            Self::Read => &SCOPES,
            Self::ReadAndWrite => &FITTING_SCOPES,
            Self::WriteOnly => &WRITE_ONLY_SCOPES,
        }
    }

    pub(super) fn from_legacy_flag(fitting_writes: bool) -> Self {
        if fitting_writes {
            Self::ReadAndWrite
        } else {
            Self::Read
        }
    }

    pub(super) fn allows_legacy_writes(self) -> bool {
        matches!(self, Self::ReadAndWrite)
    }
}

#[cfg(test)]
pub(super) fn scopes(fitting_writes: bool) -> &'static [&'static str] {
    ScopeSet::from_legacy_flag(fitting_writes).names()
}

const DISCOVERY: &str = "https://login.eveonline.com/.well-known/oauth-authorization-server";
const TOKEN: &str = "https://login.eveonline.com/v2/oauth/token";
const JWKS: &str = "https://login.eveonline.com/oauth/jwks";
const ESI: &str = "https://esi.evetech.net";
const MAX_JSON: usize = 2 * 1024 * 1024;
const MAX_AUTH: usize = 256 * 1024;
pub(super) const MAX_TOKEN_BYTES: usize = 16 * 1024;
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HTTP_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const GRANT_TIMEOUT: Duration = Duration::from_secs(25);
const JWKS_CACHE_LIFETIME: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub(crate) struct Character {
    pub id: u64,
    pub name: String,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReadResource {
    Skills,
    Fittings,
    SecurityStatus,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub(crate) struct Skill {
    pub skill_id: u32,
    pub active_skill_level: u8,
    pub trained_skill_level: u8,
    pub skillpoints_in_skill: u64,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub(crate) struct Skills {
    pub skills: Vec<Skill>,
    pub total_sp: u64,
    #[serde(default)]
    pub unallocated_sp: Option<u64>,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub(crate) struct FittingItem {
    pub flag: String,
    pub quantity: i64,
    pub type_id: u32,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub(crate) struct Fitting {
    pub fitting_id: u64,
    pub name: String,
    pub description: String,
    pub ship_type_id: u32,
    pub items: Vec<FittingItem>,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub(crate) struct SecurityStatus {
    pub security_status: f64,
}
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "resource", content = "data", rename_all = "snake_case")]
pub(crate) enum ReadResult {
    Skills(Skills),
    Fittings(Vec<Fitting>),
    SecurityStatus(SecurityStatus),
}

pub(crate) struct Grant {
    pub scope: ScopeSet,
    pub identity: Character,
    pub access_token: Zeroizing<String>,
    pub refresh_token: Option<Zeroizing<String>>,
    pub expires_at: Instant,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PostFittingErrorKind {
    RateLimited,
    Rejected,
    OutcomeUnknown,
}

#[derive(Clone, Debug)]
pub(crate) struct PostFittingError {
    pub kind: PostFittingErrorKind,
    pub issue: Issue,
    /// Present only for HTTP 429 responses carrying one valid integer Retry-After header.
    pub retry_after_seconds: Option<u64>,
    pub received_at: Instant,
}

impl PostFittingError {
    pub(crate) fn rejected(issue: Issue) -> Self {
        Self {
            kind: PostFittingErrorKind::Rejected,
            issue,
            retry_after_seconds: None,
            received_at: Instant::now(),
        }
    }

    pub(crate) fn unknown(issue: Issue) -> Self {
        Self {
            kind: PostFittingErrorKind::OutcomeUnknown,
            issue,
            retry_after_seconds: None,
            received_at: Instant::now(),
        }
    }

    pub(crate) fn rate_limited(
        issue: Issue,
        retry_after_seconds: Option<u64>,
        received_at: Instant,
    ) -> Self {
        Self {
            kind: PostFittingErrorKind::RateLimited,
            issue,
            retry_after_seconds,
            received_at,
        }
    }
}

type ProviderFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Issue>> + Send + 'a>>;
type PostFittingFuture<'a> =
    Pin<Box<dyn Future<Output = Result<u64, PostFittingError>> + Send + 'a>>;
pub(super) type BeforeRefresh<'a> = dyn FnMut() -> Result<(), Issue> + Send + 'a;

pub(crate) trait EsiProvider: Send + Sync {
    fn exchange<'a>(&'a self, code: &'a str, verifier: &'a str) -> ProviderFuture<'a, Grant>;
    /// Calls `before_dispatch` before sending the token request. Dropping the future
    /// after that point may leave the previous refresh token consumed.
    fn refresh<'a>(
        &'a self,
        refresh_token: &'a str,
        before_dispatch: &'a mut BeforeRefresh<'a>,
    ) -> ProviderFuture<'a, Grant>;
    fn read<'a>(
        &'a self,
        character_id: u64,
        access_token: &'a str,
        resource: ReadResource,
    ) -> ProviderFuture<'a, ReadResult>;
    fn post_fitting<'a>(
        &'a self,
        character_id: u64,
        access_token: &'a str,
        body: &'a str,
    ) -> PostFittingFuture<'a>;
    fn delete_fitting<'a>(
        &'a self,
        character_id: u64,
        access_token: &'a str,
        fitting_id: u64,
    ) -> ProviderFuture<'a, ()>;
}

pub(crate) struct EveProvider {
    client: Client,
    client_id: String,
    redirect_uri: String,
    jwks: Mutex<Option<(Instant, Arc<JwkSet>)>>,
    #[cfg(test)]
    esi_fixture_port: Option<u16>,
    #[cfg(test)]
    sso_fixture_port: Option<u16>,
    #[cfg(test)]
    grant_timeout: Duration,
}

#[derive(Deserialize)]
struct Discovery {
    token_endpoint: String,
    jwks_uri: String,
}
#[derive(Deserialize)]
struct Tokens {
    access_token: Secret,
    refresh_token: Option<Secret>,
    expires_in: u64,
    token_type: String,
}
struct Secret(Zeroizing<String>);
impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|value| Self(Zeroizing::new(value)))
    }
}
#[derive(Deserialize)]
struct Claims {
    sub: String,
    name: String,
    aud: Vec<String>,
    exp: u64,
    scp: ScopeClaim,
    azp: Option<String>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum ScopeClaim {
    Array(Vec<String>),
    Text(String),
}

fn issue(code: &'static str, field: &str, detail: &'static str, retryable: bool) -> Issue {
    Issue::new(code, field, detail, retryable)
}
fn invalid_token() -> Issue {
    issue(
        "invalid_token",
        "connection",
        "EVE returned a token that failed identity, scope or signature validation.",
        false,
    )
}
fn upstream() -> Issue {
    issue(
        "provider_unavailable",
        "provider",
        "The EVE service request failed or returned an invalid response.",
        true,
    )
}

impl EveProvider {
    pub(crate) fn new(client_id: String, redirect_uri: String) -> Result<Self, Issue> {
        // Registration and callback ownership are provisioned by the operator.
        let redirect = reqwest::Url::parse(&redirect_uri).map_err(|_| {
            issue(
                "invalid_configuration",
                "redirect_uri",
                "Configure a valid registered redirect URI.",
                false,
            )
        })?;
        let local_callback = redirect.scheme() == "http"
            && redirect.host_str() == Some("127.0.0.1")
            && redirect.path() == "/esi/callback"
            && redirect.port_or_known_default().is_some_and(|port| {
                port != 0 && redirect_uri == format!("http://127.0.0.1:{port}/esi/callback")
            });
        if client_id.is_empty()
            || client_id.len() > 128
            || !client_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || !(redirect.scheme() == "https" || local_callback)
            || redirect.host_str().is_none()
            || !redirect.username().is_empty()
            || redirect.password().is_some()
            || redirect.fragment().is_some()
            || redirect.query().is_some()
            || redirect_uri.len() > 2048
        {
            return Err(issue(
                "invalid_configuration",
                "provider",
                "Configure the registered client and canonical callback.",
                false,
            ));
        }
        let client = crate::mcp::public_http::client_builder()
            .https_only(true)
            .connect_timeout(HTTP_CONNECT_TIMEOUT)
            .timeout(HTTP_REQUEST_TIMEOUT)
            .user_agent(concat!(
                "Rufa/",
                env!("CARGO_PKG_VERSION"),
                " (+https://github.com/naivej/rufa)"
            ))
            .build()
            .map_err(|_| upstream())?;
        Ok(Self {
            client,
            client_id,
            redirect_uri,
            jwks: Mutex::new(None),
            #[cfg(test)]
            esi_fixture_port: None,
            #[cfg(test)]
            sso_fixture_port: None,
            #[cfg(test)]
            grant_timeout: GRANT_TIMEOUT,
        })
    }

    fn grant_timeout(&self) -> Duration {
        #[cfg(test)]
        {
            self.grant_timeout
        }
        #[cfg(not(test))]
        {
            GRANT_TIMEOUT
        }
    }

    async fn json<T: DeserializeOwned>(
        &self,
        response: Response,
        limit: usize,
    ) -> Result<T, Issue> {
        let mut response = response;
        if response.content_length().is_some_and(|n| n > limit as u64) {
            return Err(issue(
                "provider_response_too_large",
                "provider",
                "The EVE service response exceeded the supported size limit.",
                false,
            ));
        }
        let mut bytes = Zeroizing::new(Vec::new());
        while let Some(chunk) = response.chunk().await.map_err(|_| upstream())? {
            if chunk.len() > limit.saturating_sub(bytes.len()) {
                return Err(issue(
                    "provider_response_too_large",
                    "provider",
                    "The EVE service response exceeded the supported size limit.",
                    false,
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| upstream())
    }

    async fn fetch_keys(&self, previous: Option<&Arc<JwkSet>>) -> Result<Arc<JwkSet>, Issue> {
        // Share discovery and JWKS fetches across concurrent grants. A failed
        // verification refreshes once unless another request already did so.
        let mut cached = self.jwks.lock().await;
        if let Some((at, keys)) = cached.as_ref()
            && at.elapsed() < JWKS_CACHE_LIFETIME
            && previous.is_none_or(|old| !Arc::ptr_eq(old, keys))
        {
            return Ok(Arc::clone(keys));
        }
        let request = self.client.get(DISCOVERY);
        #[cfg(test)]
        let request = self.route_sso_fixture(request)?;
        let response = request.send().await.map_err(|_| upstream())?;
        if !response.status().is_success() {
            return Err(upstream());
        }
        let discovery: Discovery = self.json(response, MAX_AUTH).await?;
        if discovery.token_endpoint != TOKEN || discovery.jwks_uri != JWKS {
            return Err(upstream());
        }
        let request = self.client.get(JWKS);
        #[cfg(test)]
        let request = self.route_sso_fixture(request)?;
        let response = request.send().await.map_err(|_| upstream())?;
        if !response.status().is_success() {
            return Err(upstream());
        }
        let keys: JwkSet = self.json(response, MAX_AUTH).await?;
        if keys.keys.is_empty() || keys.keys.len() > 64 {
            return Err(upstream());
        }
        let keys = Arc::new(keys);
        *cached = Some((Instant::now(), Arc::clone(&keys)));
        Ok(keys)
    }

    fn validate_with_keys(
        &self,
        token: &str,
        keys: &JwkSet,
    ) -> Result<(Character, u64, ScopeSet), Issue> {
        if token.is_empty() || token.len() > MAX_TOKEN_BYTES {
            return Err(invalid_token());
        }
        let header = decode_header(token).map_err(|_| invalid_token())?;
        if header.alg != Algorithm::RS256 {
            return Err(invalid_token());
        }
        let kid = header
            .kid
            .filter(|id| !id.is_empty() && id.len() <= 256)
            .ok_or_else(invalid_token)?;
        let mut matching = keys
            .keys
            .iter()
            .filter(|k| k.common.key_id.as_deref() == Some(&kid));
        let key = matching.next().ok_or_else(invalid_token)?;
        if matching.next().is_some()
            || !matches!(key.algorithm, AlgorithmParameters::RSA(_))
            || key
                .common
                .key_algorithm
                .is_some_and(|a| a != KeyAlgorithm::RS256)
            || key
                .common
                .public_key_use
                .as_ref()
                .is_some_and(|u| *u != PublicKeyUse::Signature)
            || key
                .common
                .key_operations
                .as_ref()
                .is_some_and(|ops| !ops.contains(&KeyOperations::Verify))
        {
            return Err(invalid_token());
        }
        let decoding = DecodingKey::from_jwk(key).map_err(|_| invalid_token())?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.leeway = 0;
        validation.validate_nbf = true;
        validation.set_required_spec_claims(&["exp", "iss", "sub", "aud"]);
        validation.set_issuer(&[
            "login.eveonline.com",
            "https://login.eveonline.com",
            "https://login.eveonline.com/",
        ]);
        validation.set_audience(&[self.client_id.as_str()]);
        let claims: Claims = decode(token, &decoding, &validation)
            .map_err(|_| invalid_token())?
            .claims;
        if !claims.aud.iter().any(|a| a == &self.client_id)
            || !claims.aud.iter().any(|a| a == "EVE Online")
            || claims.name.trim().is_empty()
            || claims.name.len() > 256
            || claims
                .azp
                .as_ref()
                .is_some_and(|azp| azp != &self.client_id)
        {
            return Err(invalid_token());
        }
        let scopes: Vec<&str> = match &claims.scp {
            ScopeClaim::Array(values) => values.iter().map(String::as_str).collect(),
            ScopeClaim::Text(value) => value.split_whitespace().collect(),
        };
        // Callers also require an exact match with the scope set requested for the attempt.
        let scope = match scopes.as_slice() {
            [only] if *only == WRITE_SCOPE => ScopeSet::WriteOnly,
            _ => {
                let candidate = if scopes.contains(&WRITE_SCOPE) {
                    ScopeSet::ReadAndWrite
                } else {
                    ScopeSet::Read
                };
                let required = candidate.names();
                if scopes.len() != required.len()
                    || required.iter().any(|scope| !scopes.contains(scope))
                {
                    return Err(invalid_token());
                }
                candidate
            }
        };
        let id = claims
            .sub
            .strip_prefix("CHARACTER:EVE:")
            .filter(|id| {
                !id.is_empty() && id.len() <= 20 && id.bytes().all(|byte| byte.is_ascii_digit())
            })
            .and_then(|id| id.parse::<u64>().ok())
            .filter(|id| *id > 0)
            .ok_or_else(invalid_token)?;
        Ok((
            Character {
                id,
                name: claims.name,
            },
            claims.exp,
            scope,
        ))
    }

    async fn grant(
        &self,
        params: &[(&str, &str)],
        before_dispatch: Option<&mut BeforeRefresh<'_>>,
    ) -> Result<Grant, Issue> {
        let is_refresh = before_dispatch.is_some();
        let keys = self.fetch_keys(None).await.map_err(|error| {
            if is_refresh {
                issue(
                    "esi_refresh_unavailable",
                    "connection",
                    "EVE verification keys are unavailable. The refresh request was not sent and can be retried.",
                    true,
                )
            } else {
                error
            }
        })?;
        let builder = self.client.post(TOKEN).form(params);
        #[cfg(test)]
        let builder = self.route_sso_fixture(builder)?;
        let request = builder.build().map_err(|_| upstream())?;
        if let Some(before_dispatch) = before_dispatch {
            before_dispatch()?;
        }
        let requested = Instant::now();
        let response = self.client.execute(request).await.map_err(|_| upstream())?;
        if !response.status().is_success() {
            if is_refresh && response.status() == StatusCode::BAD_REQUEST {
                #[derive(Deserialize)]
                struct ErrorResponse {
                    error: String,
                }
                if self
                    .json::<ErrorResponse>(response, MAX_AUTH)
                    .await
                    .ok()
                    .is_some_and(|e| e.error == "invalid_grant")
                {
                    return Err(issue(
                        "esi_reauth_required",
                        "connection",
                        "The EVE authorization has expired or been revoked. Connect again.",
                        false,
                    ));
                }
            }
            return Err(upstream());
        }
        let tokens: Tokens = self.json(response, MAX_AUTH).await?;
        let access_token = tokens.access_token.0;
        let refresh_token = tokens.refresh_token.map(|secret| secret.0);
        if !tokens.token_type.eq_ignore_ascii_case("bearer")
            || tokens.expires_in == 0
            || refresh_token
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > MAX_TOKEN_BYTES)
        {
            return Err(invalid_token());
        }
        let result = self.validate_with_keys(&access_token, &keys);
        let (identity, exp, scope) = match result {
            Ok(value) => value,
            Err(_) => {
                let refreshed = self.fetch_keys(Some(&keys)).await?;
                self.validate_with_keys(&access_token, &refreshed)?
            }
        };
        let expires_at = grant_deadline(
            requested,
            tokens.expires_in,
            exp,
            Instant::now(),
            SystemTime::now(),
        )?;
        Ok(Grant {
            identity,
            scope,
            access_token,
            refresh_token,
            expires_at,
        })
    }
}

fn grant_deadline(
    requested: Instant,
    expires_in: u64,
    exp: u64,
    now: Instant,
    wall: SystemTime,
) -> Result<Instant, Issue> {
    // Keep subsecond precision. A slow response or key refresh must not extend either limit.
    let since_epoch = wall
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid_token())?;
    let jwt = Duration::from_secs(exp)
        .checked_sub(since_epoch)
        .ok_or_else(invalid_token)?;
    let relative = Duration::from_secs(expires_in).saturating_sub(now.duration_since(requested));
    now.checked_add(jwt.min(relative))
        .filter(|at| *at > now)
        .ok_or_else(invalid_token)
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let mut values = headers.get_all(reqwest::header::RETRY_AFTER).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let bytes = value.as_bytes();
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse::<u64>().ok()
}

fn fittings_url(character_id: u64) -> String {
    format!("{ESI}/v2/characters/{character_id}/fittings/?datasource=tranquility")
}

impl EsiProvider for EveProvider {
    fn delete_fitting<'a>(
        &'a self,
        character_id: u64,
        access_token: &'a str,
        fitting_id: u64,
    ) -> ProviderFuture<'a, ()> {
        Box::pin(async move {
            let path = format!(
                "{ESI}/v1/characters/{character_id}/fittings/{fitting_id}/?datasource=tranquility"
            );
            let request = self.client.delete(path).bearer_auth(access_token);
            #[cfg(test)]
            let request = self.route_fixture(request)?;
            let response = request
                .send()
                .await
                .map_err(|_| super::fittings::delete_unknown())?;
            match response.status() {
                StatusCode::NO_CONTENT => Ok(()),
                StatusCode::UNAUTHORIZED => Err(issue(
                    "esi_access_denied",
                    "connection",
                    "EVE rejected the access token. Sign in again before reviewing the remaining fittings.",
                    false,
                )),
                StatusCode::FORBIDDEN => Err(issue(
                    "permission_denied",
                    "connection",
                    "EVE refused deletion. Check the character and the granted fitting permission.",
                    false,
                )),
                StatusCode::NOT_FOUND => Err(issue(
                    "esi_fitting_not_found",
                    "fitting_id",
                    "EVE could not find that fitting for this character. Check the saved fittings again.",
                    false,
                )),
                StatusCode::TOO_MANY_REQUESTS => Err(issue(
                    "esi_rate_limited",
                    "provider",
                    "EVE refused deletion because the request limit was reached. Wait before reviewing the remaining fittings.",
                    false,
                )),
                StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => Err(issue(
                    "esi_fitting_rejected",
                    "fitting_id",
                    "EVE rejected this deletion request. Check the selected fitting and character.",
                    false,
                )),
                _ => Err(super::fittings::delete_unknown()),
            }
        })
    }

    fn post_fitting<'a>(
        &'a self,
        character_id: u64,
        access_token: &'a str,
        body: &'a str,
    ) -> PostFittingFuture<'a> {
        Box::pin(async move {
            let request = self
                .client
                .post(fittings_url(character_id))
                .bearer_auth(access_token)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.to_owned());
            #[cfg(test)]
            let request = self
                .route_fixture(request)
                .map_err(PostFittingError::unknown)?;
            // The shared client disables redirects and retries. A lost reply is not proof of failure.
            let response = request
                .send()
                .await
                .map_err(|_| PostFittingError::unknown(super::fittings::unconfirmed()))?;
            let received_at = Instant::now();
            match response.status() {
                StatusCode::CREATED => {
                    #[derive(Deserialize)]
                    struct Created {
                        fitting_id: i64,
                    }
                    let result: Created = self
                        .json(response, 4096)
                        .await
                        .map_err(|_| PostFittingError::unknown(super::fittings::unconfirmed()))?;
                    u64::try_from(result.fitting_id)
                        .ok()
                        .filter(|id| *id > 0)
                        .ok_or_else(|| PostFittingError::unknown(super::fittings::unconfirmed()))
                }
                StatusCode::UNAUTHORIZED => Err(PostFittingError::rejected(issue(
                    "esi_access_denied",
                    "connection",
                    "EVE rejected the access token. No fitting was created. Sign in again and review a new preview.",
                    false,
                ))),
                StatusCode::FORBIDDEN => Err(PostFittingError::rejected(issue(
                    "permission_denied",
                    "connection",
                    "EVE denied fitting changes for this character. No fitting was created. Check the character and write permission.",
                    false,
                ))),
                StatusCode::TOO_MANY_REQUESTS => {
                    let retry_after_seconds = parse_retry_after(response.headers());
                    let detail = match retry_after_seconds {
                        Some(0) => {
                            "EVE refused the fitting because the request limit was reached. No fitting was created. Wait briefly before preparing a new review."
                        }
                        Some(_) => {
                            "EVE refused the fitting because the request limit was reached. No fitting was created. Wait for the reported Retry-After delay before preparing a new review."
                        }
                        None => {
                            "EVE refused the fitting because the request limit was reached and the Retry-After delay is unknown. No fitting was created. Wait before preparing a new review."
                        }
                    };
                    Err(PostFittingError::rate_limited(
                        issue("esi_rate_limited", "provider", detail, false),
                        retry_after_seconds,
                        received_at,
                    ))
                }
                StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
                    Err(PostFittingError::rejected(issue(
                        "esi_fitting_rejected",
                        "revision",
                        "EVE rejected the fitting. No fitting was created. Check the items and available fitting slots before preparing a new request.",
                        false,
                    )))
                }
                _ => Err(PostFittingError::unknown(super::fittings::unconfirmed())),
            }
        })
    }

    fn exchange<'a>(&'a self, code: &'a str, verifier: &'a str) -> ProviderFuture<'a, Grant> {
        Box::pin(async move {
            if code.is_empty() || code.len() > 4096 || !(43..=128).contains(&verifier.len()) {
                return Err(issue(
                    "invalid_input",
                    "authorization",
                    "The authorization response is invalid.",
                    false,
                ));
            }
            tokio::time::timeout(
                self.grant_timeout(),
                self.grant(
                    &[
                        ("grant_type", "authorization_code"),
                        ("client_id", &self.client_id),
                        ("redirect_uri", &self.redirect_uri),
                        ("code", code),
                        ("code_verifier", verifier),
                    ],
                    None,
                ),
            )
            .await
            .map_err(|_| upstream())?
        })
    }
    fn refresh<'a>(
        &'a self,
        refresh_token: &'a str,
        before_dispatch: &'a mut BeforeRefresh<'a>,
    ) -> ProviderFuture<'a, Grant> {
        Box::pin(async move {
            if refresh_token.is_empty() || refresh_token.len() > MAX_TOKEN_BYTES {
                return Err(issue(
                    "esi_reauth_required",
                    "connection",
                    "The EVE authorization is unavailable. Connect again.",
                    false,
                ));
            }
            tokio::time::timeout(
                self.grant_timeout(),
                self.grant(
                    &[
                        ("grant_type", "refresh_token"),
                        ("client_id", &self.client_id),
                        ("refresh_token", refresh_token),
                    ],
                    Some(before_dispatch),
                ),
            )
            .await
            .map_err(|_| upstream())?
        })
    }
    fn read<'a>(
        &'a self,
        character_id: u64,
        access_token: &'a str,
        resource: ReadResource,
    ) -> ProviderFuture<'a, ReadResult> {
        Box::pin(async move {
            if character_id == 0 || access_token.is_empty() || access_token.len() > MAX_TOKEN_BYTES
            {
                return Err(issue(
                    "invalid_input",
                    "connection",
                    "The connection or character is invalid.",
                    false,
                ));
            }
            let path = match resource {
                ReadResource::Skills => {
                    format!("{ESI}/v4/characters/{character_id}/skills/?datasource=tranquility")
                }
                ReadResource::Fittings => fittings_url(character_id),
                ReadResource::SecurityStatus => {
                    format!("{ESI}/v5/characters/{character_id}/?datasource=tranquility")
                }
            };
            let request = self.client.get(path).bearer_auth(access_token);
            #[cfg(test)]
            let request = self.route_fixture(request)?;
            let response = request.send().await.map_err(|_| upstream())?;
            match response.status() {
                StatusCode::UNAUTHORIZED => {
                    return Err(issue(
                        "esi_access_denied",
                        "connection",
                        "The EVE access token was rejected. Refresh the connection before retrying.",
                        true,
                    ));
                }
                StatusCode::FORBIDDEN => {
                    return Err(issue(
                        "permission_denied",
                        "connection",
                        "The connection cannot read this character's requested resource.",
                        false,
                    ));
                }
                status if !status.is_success() => return Err(upstream()),
                _ => {}
            }
            // These resources each need one complete response. Get Skills can
            // otherwise erase omitted training or overwrite security with a fragment.
            let pages = response.headers().get_all("x-pages");
            if response.status() != StatusCode::OK
                || response
                    .headers()
                    .contains_key(reqwest::header::CONTENT_RANGE)
                || pages.iter().count() > 1
                || pages.iter().any(|n| n.as_bytes() != b"1")
            {
                return Err(match resource {
                    ReadResource::Skills => issue(
                        "esi_incomplete_skills",
                        "provider",
                        "EVE did not return one complete list of trained skills. No skills were applied. Retry when the full list is available.",
                        true,
                    ),
                    ReadResource::Fittings => issue(
                        "esi_incomplete_fittings",
                        "provider",
                        "EVE did not return one complete list of saved fittings. Check the character in EVE before trying again.",
                        false,
                    ),
                    ReadResource::SecurityStatus => upstream(),
                });
            }
            match resource {
                ReadResource::Skills => {
                    Ok(ReadResult::Skills(self.json(response, MAX_JSON).await?))
                }
                ReadResource::Fittings => {
                    Ok(ReadResult::Fittings(self.json(response, MAX_JSON).await?))
                }
                ReadResource::SecurityStatus => Ok(ReadResult::SecurityStatus(
                    self.json(response, MAX_JSON).await?,
                )),
            }
        })
    }
}

#[cfg(test)]
impl EveProvider {
    pub(super) fn with_esi_fixture(mut self, port: u16) -> Self {
        self.client = crate::mcp::public_http::client_builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        self.esi_fixture_port = Some(port);
        self
    }

    fn with_sso_fixture(mut self, port: u16, grant_timeout: Duration) -> Self {
        self.client = crate::mcp::public_http::client_builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        self.sso_fixture_port = Some(port);
        self.grant_timeout = grant_timeout;
        self
    }

    fn route_fixture(
        &self,
        builder: reqwest::RequestBuilder,
    ) -> Result<reqwest::RequestBuilder, Issue> {
        let Some(port) = self.esi_fixture_port else {
            return Ok(builder);
        };
        rewrite_host(builder, "esi.evetech.net", port)
    }

    fn route_sso_fixture(
        &self,
        builder: reqwest::RequestBuilder,
    ) -> Result<reqwest::RequestBuilder, Issue> {
        let Some(port) = self.sso_fixture_port else {
            return Ok(builder);
        };
        rewrite_host(builder, "login.eveonline.com", port)
    }
}

#[cfg(test)]
fn rewrite_host(
    builder: reqwest::RequestBuilder,
    expected_host: &str,
    port: u16,
) -> Result<reqwest::RequestBuilder, Issue> {
    let (client, request) = builder.build_split();
    let mut request = request.map_err(|_| upstream())?;
    let url = request.url_mut();
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some(expected_host));
    assert_eq!(url.port(), None);
    url.set_scheme("http").unwrap();
    url.set_host(Some("127.0.0.1")).unwrap();
    url.set_port(Some(port)).unwrap();
    Ok(reqwest::RequestBuilder::from_parts(client, request))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use jsonwebtoken::{EncodingKey, Header, encode, jwk::Jwk};
    use serde_json::{Value, json};

    // Public test-only RSA key from jsonwebtoken's upstream test fixtures.
    const TEST_KEY: &str = "MIIEpAIBAAKCAQEAyRE6rHuNR0QbHO3H3Kt2pOKGVhQqGZXInOduQNxXzuKlvQTLUTv4l4sggh5/CYYi/cvI+SXVT9kPWSKXxJXBXd/4LkvcPuUakBoAkfh+eiFVMh2VrUyWyj3MFl0HTVF9KwRXLAcwkREiS3npThHRyIxuy0ZMeZfxVL5arMhw1SRELB8HoGfG/AtH89BIE9jDBHZ9dLelK9a184zAf8LwoPLxvJb3Il5nncqPcSfKDDodMFBIMc4lQzDKL5gvmiXLXB1AGLm8KBjfE8s3L5xqi+yUod+j8MtvIj812dkS4QMiRVN/by2h3ZY8LYVGrqZXZTcgn2ujn8uKjXLZVD5TdQIDAQABAoIBAHREk0I0O9DvECKdWUpAmF3mY7oY9PNQiu44Yaf+AoSuyRpRUGTMIgc3u3eivOE8ALX0BmYUO5JtuRNZDpvt4SAwqCnVUinIf6C+eH/wSurCpapSM0BAHp4aOA7igptyOMgMPYBHNA1e9A7jE0dCxKWMl3DSWNyjQTk4zeRGEAEfbNjHrq6YCtjHSZSLmWiG80hnfnYos9hOr5JnLnyS7ZmFE/5P3XVrxLc/tQ5zum0R4cbrgzHiQP5RgfxGJaEi7XcgherCCOgurJSSbYH29Gz8u5fFbS+Yg8s+OiCss3cs1rSgJ9/eHZuzGEdUZVARH6hVMjSuwvqVTFaE8AgtleECgYEA+uLMn4kNqHlJS2A5uAnCkj90ZxEtNm3E8hAxUrhssktY5XSOAPBlxyf5RuRGIImGtUVIr4HuJSa5TX48n3Vdt9MYCprO/iYl6moNRSPt5qowIIOJmIjY2mqPDfDt/zw+fcDD3lmCJrFlzcnh0uea1CohxEbQnL3cypeLt+WbU6kCgYEAzSp19m1ajieFkqgoB0YTpt/OroDx38vvI5unInJlEeOjQ+oIAQdN2wpxBvTrRorMU6P07mFUbt1j+Co6CbNiw+X8HcCaqYLR5clbJOOWNR36PuzOpQLkfK8woupBxzW9B8gZmY8rB1mbJ+/WTPrEJy6YGmIEBkWylQ2VpW8O4O0CgYEApdbvvfFBlwD9YxbrcGz7MeNCFbMz+MucqQntIKoKJ91ImPxvtc0y6e/Rhnv0oyNlaUOwJVu0yNgNG117w0g4t/+Q38mvVC5xV7/cn7x9UMFk6MkqVir3dYGEqIl/OP1grY2Tq9HtB5iyG9L8NIamQOLMyUqqMUILxdthHyFmiGkCgYEAn9+PjpjGMPHxL0gj8Q8VbzsFtou6b1deIRRA2CHmSltltR1gYVTMwXxQeUhPMmgkMqUXzs4/WijgpthY44hK1TaZEKIuoxrS70nJ4WQLf5a9k1065fDsFZD6yGjdGxvwEmlGMZgTwqV7t1I4X0Ilqhav5hcs5apYL7gnPYPeRz0CgYALHCj/Ji8XSsDoF/MhVhnGdIs2P99NNdmo3R2Pv0CuZbDKMU559LJHUvrKS8WkuWRDuKrz1W/EQKApFjDGpdqToZqriUFQzwy7mR3ayIiogzNtHcvbDHx8oFnGY0OFksX/ye0/XGpy2SFxYRwGU98HPYeBvAQQrVjdkzfy7BmXQQ==";

    fn token(key: &EncodingKey, kid: &str, claims: &Value) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(kid.into());
        encode(&header, claims, key).unwrap()
    }

    #[test]
    fn grant_deadline_never_rounds_up_or_restarts_after_verification() {
        let now = Instant::now();
        let wall = UNIX_EPOCH + Duration::from_millis(10_999);
        let started = now - Duration::from_millis(500);
        assert_eq!(
            grant_deadline(started, 5, 11, now, wall).unwrap(),
            now + Duration::from_millis(1)
        );
        assert_eq!(
            grant_deadline(started, 1, 20, now, wall).unwrap(),
            now + Duration::from_millis(500)
        );
        assert!(grant_deadline(started, 5, 10, now, wall).is_err());
    }

    #[test]
    fn rejects_invalid_eve_claims_key_and_signature() {
        let key = EncodingKey::from_rsa_der(&STANDARD.decode(TEST_KEY).unwrap());
        let mut jwk = Jwk::from_encoding_key(&key, Algorithm::RS256).unwrap();
        jwk.common.key_id = Some("fixture-key".into());
        let keys = JwkSet { keys: vec![jwk] };
        let provider = EveProvider::new(
            "fixture-client".into(),
            "http://127.0.0.1:34567/esi/callback".into(),
        )
        .unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let claims = json!({"sub": "CHARACTER:EVE:12345", "name": "Synthetic pilot", "iss": "login.eveonline.com", "aud": ["fixture-client", "EVE Online"], "azp": "fixture-client", "exp": now + 3600, "scp": SCOPES});
        let valid = token(&key, "fixture-key", &claims);
        let (character, _, scope) = provider.validate_with_keys(&valid, &keys).unwrap();
        assert_eq!(scope, ScopeSet::Read);
        let mut writable = claims.clone();
        writable["scp"] = json!(FITTING_SCOPES.join(" "));
        assert_eq!(
            provider
                .validate_with_keys(&token(&key, "fixture-key", &writable), &keys)
                .unwrap()
                .2,
            ScopeSet::ReadAndWrite
        );
        let mut write_only = claims.clone();
        write_only["scp"] = json!([WRITE_SCOPE]);
        assert_eq!(
            provider
                .validate_with_keys(&token(&key, "fixture-key", &write_only), &keys)
                .unwrap()
                .2,
            ScopeSet::WriteOnly
        );
        let mut write_only_text = claims.clone();
        write_only_text["scp"] = json!(WRITE_SCOPE);
        assert_eq!(
            provider
                .validate_with_keys(&token(&key, "fixture-key", &write_only_text), &keys)
                .unwrap()
                .2,
            ScopeSet::WriteOnly
        );
        assert_eq!(character.id, 12345);
        assert_eq!(character.name, "Synthetic pilot");
        let mut already_valid = claims.clone();
        already_valid["nbf"] = json!(now - 1);
        assert!(
            provider
                .validate_with_keys(&token(&key, "fixture-key", &already_valid), &keys)
                .is_ok()
        );
        let mut variants = Vec::new();
        for (field, value) in [
            ("aud", json!(["fixture-client"])),
            ("aud", json!(["EVE Online"])),
            ("iss", json!("untrusted.invalid")),
            ("exp", json!(now - 1)),
            ("nbf", json!(now + 3600)),
            ("scp", json!([SCOPES[0]])),
            ("scp", json!([SCOPES[0], FITTING_SCOPES[2]])),
            ("scp", json!([WRITE_SCOPE, WRITE_SCOPE])),
            ("scp", json!([WRITE_SCOPE, "extra.scope"])),
            ("scp", json!([SCOPES[1], SCOPES[1], FITTING_SCOPES[2]])),
            ("scp", json!([SCOPES[0], SCOPES[1], "extra.scope"])),
            ("sub", json!("CHARACTER:EVE:0")),
            ("azp", json!("wrong-client")),
        ] {
            let mut altered = claims.clone();
            altered[field] = value;
            variants.push(token(&key, "fixture-key", &altered));
        }
        variants.push(token(&key, "unknown-key", &claims));
        let mut bad_signature = valid.into_bytes();
        let position = bad_signature.len() - 10;
        bad_signature[position] = if bad_signature[position] == b'A' {
            b'B'
        } else {
            b'A'
        };
        variants.push(String::from_utf8(bad_signature).unwrap());
        for invalid in variants {
            assert_eq!(
                provider
                    .validate_with_keys(&invalid, &keys)
                    .unwrap_err()
                    .code,
                "invalid_token"
            );
        }
        let mut duplicate = keys.clone();
        duplicate.keys.push(duplicate.keys[0].clone());
        assert!(
            provider
                .validate_with_keys(&token(&key, "fixture-key", &claims), &duplicate)
                .is_err()
        );
    }

    #[test]
    fn typed_esi_data_keeps_trained_levels_and_named_flags() {
        let skills: Skills = serde_json::from_value(json!({"skills":[{"skill_id":3300,"active_skill_level":3,"trained_skill_level":4,"skillpoints_in_skill":90510}],"total_sp":90510})).unwrap();
        assert_eq!(skills.skills[0].trained_skill_level, 4);
        let fits: Vec<Fitting> = serde_json::from_value(json!([{"fitting_id":1,"name":"Test","description":"","ship_type_id":602,"items":[{"flag":"HiSlot0","quantity":1,"type_id":499}]}])).unwrap();
        assert_eq!(fits[0].items[0].flag, "HiSlot0");
    }

    #[test]
    fn retry_after_accepts_only_one_valid_integer_delay_in_seconds() {
        use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};
        let header = |raw: &str| {
            let mut map = HeaderMap::new();
            map.insert(RETRY_AFTER, HeaderValue::from_str(raw).unwrap());
            parse_retry_after(&map)
        };
        assert_eq!(parse_retry_after(&HeaderMap::new()), None);
        assert_eq!(header("0"), Some(0));
        assert_eq!(header("60"), Some(60));
        assert_eq!(header("18446744073709551615"), Some(u64::MAX));
        assert_eq!(header("18446744073709551616"), None);
        assert_eq!(header("-5"), None);
        assert_eq!(header("+5"), None);
        assert_eq!(header("5.0"), None);
        assert_eq!(header(" 60"), None);
        assert_eq!(header("60 "), None);
        assert_eq!(header("Wed, 21 Oct 2015 07:28:00 GMT"), None);
        assert_eq!(header(""), None);
        let mut repeated = HeaderMap::new();
        repeated.append(RETRY_AFTER, HeaderValue::from_static("60"));
        repeated.append(RETRY_AFTER, HeaderValue::from_static("60"));
        assert_eq!(parse_retry_after(&repeated), None);
    }

    #[test]
    fn failed_discovery_before_refresh_is_retryable_without_dispatching_the_token_post() {
        // Resolve the SSO host to a local listener that never completes TLS.
        // Only a synthetic refresh value is supplied and no remote host is contacted.
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut provider = EveProvider::new(
            "fixture-client".into(),
            "http://127.0.0.1:34567/esi/callback".into(),
        )
        .unwrap();
        provider.client = crate::mcp::public_http::client_builder()
            .https_only(true)
            .resolve("login.eveonline.com", listener.local_addr().unwrap())
            .timeout(Duration::from_millis(300))
            .build()
            .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut dispatched = false;
        let error = match runtime.block_on(provider.refresh("synthetic-refresh", &mut || {
            dispatched = true;
            Ok(())
        })) {
            Ok(_) => panic!("TLS discovery unexpectedly succeeded"),
            Err(error) => error,
        };
        assert_eq!(error.code, "esi_refresh_unavailable");
        assert!(error.retryable);
        assert!(!dispatched);
    }

    #[test]
    fn post_fitting_maps_429_retry_after_and_treats_503_with_delay_as_unknown() {
        use axum::{Router, http::HeaderValue, response::IntoResponse, routing::post};
        use std::collections::VecDeque;

        let queue = Arc::new(std::sync::Mutex::new(VecDeque::<(
            axum::http::StatusCode,
            Vec<(&'static str, &'static str)>,
            &'static str,
        )>::from([
            (
                axum::http::StatusCode::CREATED,
                vec![],
                r#"{"fitting_id":42}"#,
            ),
            (
                axum::http::StatusCode::CREATED,
                vec![],
                r#"{"fitting_id":0}"#,
            ),
            (axum::http::StatusCode::CREATED, vec![], "not-json"),
            (axum::http::StatusCode::BAD_REQUEST, vec![], "{}"),
            (axum::http::StatusCode::UNAUTHORIZED, vec![], "{}"),
            (axum::http::StatusCode::FORBIDDEN, vec![], "{}"),
            (axum::http::StatusCode::UNPROCESSABLE_ENTITY, vec![], "{}"),
            (
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                vec![("retry-after", "60")],
                "{}",
            ),
            (
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                vec![("retry-after", "0")],
                "{}",
            ),
            (axum::http::StatusCode::TOO_MANY_REQUESTS, vec![], "{}"),
            (
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                vec![("retry-after", "soon")],
                "{}",
            ),
            (
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                vec![("retry-after", "30"), ("retry-after", "60")],
                "{}",
            ),
            (
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                vec![("retry-after", "18446744073709551616")],
                "{}",
            ),
            (
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                vec![("retry-after", "60")],
                "{}",
            ),
        ])));
        let q = queue.clone();
        let router = Router::new().route(
            "/v2/characters/{id}/fittings/",
            post(move || {
                let q = q.clone();
                async move {
                    let (status, headers, body) = q.lock().unwrap().pop_front().unwrap();
                    let mut resp = (status, body).into_response();
                    for (name, val) in headers {
                        resp.headers_mut().append(
                            axum::http::HeaderName::from_static(name),
                            HeaderValue::from_static(val),
                        );
                    }
                    resp
                }
            }),
        );

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = tokio::spawn(crate::mcp::esi::http::serve(listener, router));
            let provider = EveProvider::new(
                "fixture-client".into(),
                "http://127.0.0.1:34567/esi/callback".into(),
            )
            .unwrap()
            .with_esi_fixture(port);

            let send = || provider.post_fitting(123, "write-token", r#"{"name":"K"}"#);
            assert_eq!(send().await.unwrap(), 42);
            for _ in 0..2 {
                let err = send().await.unwrap_err();
                assert_eq!(err.kind, PostFittingErrorKind::OutcomeUnknown);
                assert!(err.retry_after_seconds.is_none());
            }
            for expected_code in [
                "esi_fitting_rejected",
                "esi_access_denied",
                "permission_denied",
                "esi_fitting_rejected",
            ] {
                let err = send().await.unwrap_err();
                assert_eq!(err.kind, PostFittingErrorKind::Rejected);
                assert_eq!(err.issue.code, expected_code);
            }
            for expected_delay in [Some(60), Some(0), None, None, None, None] {
                let err = send().await.unwrap_err();
                assert_eq!(err.kind, PostFittingErrorKind::RateLimited);
                assert_eq!(err.issue.code, "esi_rate_limited");
                assert_eq!(err.retry_after_seconds, expected_delay);
            }
            // A 503 with Retry-After remains outcome_unknown, never rate-limited.
            let err_503 = send().await.unwrap_err();
            assert_eq!(err_503.kind, PostFittingErrorKind::OutcomeUnknown);
            assert!(err_503.retry_after_seconds.is_none());
            assert!(queue.lock().unwrap().is_empty());
            server.abort();
        });
    }

    #[test]
    fn exchange_and_refresh_share_grant_timeout_including_cold_discovery() {
        use axum::{
            Router,
            routing::{get, post},
        };
        use std::sync::atomic::{AtomicU64, Ordering};

        let key = EncodingKey::from_rsa_der(&STANDARD.decode(TEST_KEY).unwrap());
        let mut jwk = Jwk::from_encoding_key(&key, Algorithm::RS256).unwrap();
        jwk.common.key_id = Some("fixture-key".into());
        let jwks_json = serde_json::to_string(&JwkSet { keys: vec![jwk] }).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let claims = json!({
            "sub": "CHARACTER:EVE:12345",
            "name": "Synthetic pilot",
            "iss": "login.eveonline.com",
            "aud": ["fixture-client", "EVE Online"],
            "azp": "fixture-client",
            "exp": now + 3600,
            "scp": SCOPES
        });
        let signed = token(&key, "fixture-key", &claims);
        let token_body = serde_json::to_string(&json!({
            "access_token": signed,
            "refresh_token": "rotated-refresh",
            "expires_in": 1200,
            "token_type": "Bearer"
        }))
        .unwrap();

        let discovery_ms = Arc::new(AtomicU64::new(0));
        let jwks_ms = Arc::new(AtomicU64::new(0));
        let token_ms = Arc::new(AtomicU64::new(0));

        let d1 = discovery_ms.clone();
        let d2 = jwks_ms.clone();
        let d3 = token_ms.clone();
        let router = Router::new()
            .route(
                "/.well-known/oauth-authorization-server",
                get(move || {
                    let d = d1.clone();
                    async move {
                        tokio::time::sleep(Duration::from_millis(d.load(Ordering::SeqCst))).await;
                        serde_json::to_string(&json!({
                            "token_endpoint": TOKEN,
                            "jwks_uri": JWKS
                        }))
                        .unwrap()
                    }
                }),
            )
            .route(
                "/oauth/jwks",
                get(move || {
                    let d = d2.clone();
                    let body = jwks_json.clone();
                    async move {
                        tokio::time::sleep(Duration::from_millis(d.load(Ordering::SeqCst))).await;
                        body
                    }
                }),
            )
            .route(
                "/v2/oauth/token",
                post(move || {
                    let d = d3.clone();
                    let body = token_body.clone();
                    async move {
                        tokio::time::sleep(Duration::from_millis(d.load(Ordering::SeqCst))).await;
                        body
                    }
                }),
            );

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = tokio::spawn(crate::mcp::esi::http::serve(listener, router));
            let make_provider = |timeout| {
                EveProvider::new(
                    "fixture-client".into(),
                    "http://127.0.0.1:34567/esi/callback".into(),
                )
                .unwrap()
                .with_sso_fixture(port, timeout)
            };

            // Each leg is below the 240 ms shared budget, but cold discovery + JWKS + token
            // together exceed it for both exchange and refresh.
            discovery_ms.store(100, Ordering::SeqCst);
            jwks_ms.store(100, Ordering::SeqCst);
            token_ms.store(100, Ordering::SeqCst);
            let verifier = "v".repeat(43);
            let cold_exchange = make_provider(Duration::from_millis(240));
            let err = cold_exchange
                .exchange("code", &verifier)
                .await
                .err()
                .expect("cold exchange should exceed shared grant timeout");
            assert_eq!(err.code, "provider_unavailable");

            let cold_refresh = make_provider(Duration::from_millis(240));
            let mut dispatched = false;
            let err = cold_refresh
                .refresh("refresh-token", &mut || {
                    dispatched = true;
                    Ok(())
                })
                .await
                .err()
                .expect("cold refresh should exceed shared grant timeout");
            assert_eq!(err.code, "provider_unavailable");
            assert!(dispatched);

            // Discovery alone exceeding the budget stops refresh before dispatching token POST.
            discovery_ms.store(320, Ordering::SeqCst);
            jwks_ms.store(0, Ordering::SeqCst);
            token_ms.store(0, Ordering::SeqCst);
            let slow_discovery = make_provider(Duration::from_millis(120));
            let mut dispatched_slow = false;
            let err = slow_discovery
                .refresh("refresh-token", &mut || {
                    dispatched_slow = true;
                    Ok(())
                })
                .await
                .err()
                .expect("slow discovery should fail within shared grant timeout");
            assert_eq!(err.code, "provider_unavailable");
            assert!(!dispatched_slow);

            // When all legs fit inside the shared budget, both exchange and refresh succeed.
            discovery_ms.store(10, Ordering::SeqCst);
            jwks_ms.store(10, Ordering::SeqCst);
            token_ms.store(10, Ordering::SeqCst);
            let ok_provider = make_provider(Duration::from_secs(2));
            let exchanged = ok_provider.exchange("code", &verifier).await.unwrap();
            assert_eq!(exchanged.identity.id, 12345);
            assert_eq!(exchanged.scope, ScopeSet::Read);
            let mut dispatched_ok = false;
            let refreshed = ok_provider
                .refresh("refresh-token", &mut || {
                    dispatched_ok = true;
                    Ok(())
                })
                .await
                .unwrap();
            assert!(dispatched_ok);
            assert_eq!(refreshed.identity.id, 12345);
            assert_eq!(refreshed.scope, ScopeSet::Read);

            server.abort();
        });
    }
}
