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
use reqwest::{Client, Response, StatusCode, redirect::Policy};
use rufa::preview::Issue;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

pub(crate) const SCOPES: [&str; 2] = ["esi-skills.read_skills.v1", "esi-fittings.read_fittings.v1"];
const FITTING_SCOPES: [&str; 3] = [SCOPES[0], SCOPES[1], "esi-fittings.write_fittings.v1"];

pub(super) fn scopes(fitting_writes: bool) -> &'static [&'static str] {
    if fitting_writes {
        &FITTING_SCOPES
    } else {
        &SCOPES
    }
}

const DISCOVERY: &str = "https://login.eveonline.com/.well-known/oauth-authorization-server";
const TOKEN: &str = "https://login.eveonline.com/v2/oauth/token";
const JWKS: &str = "https://login.eveonline.com/oauth/jwks";
const ESI: &str = "https://esi.evetech.net";
const MAX_JSON: usize = 2 * 1024 * 1024;
const MAX_AUTH: usize = 256 * 1024;
const CACHE_FOR: Duration = Duration::from_secs(300);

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
    pub fitting_writes: bool,
    pub identity: Character,
    pub access_token: Zeroizing<String>,
    pub refresh_token: Option<Zeroizing<String>>,
    pub expires_at: Instant,
}

type ProviderFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Issue>> + Send + 'a>>;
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
    ) -> ProviderFuture<'a, u64>;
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
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .user_agent("Rufa/0.1.0 EVE fitting tool")
            .build()
            .map_err(|_| upstream())?;
        Ok(Self {
            client,
            client_id,
            redirect_uri,
            jwks: Mutex::new(None),
            #[cfg(test)]
            esi_fixture_port: None,
        })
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
            && at.elapsed() < CACHE_FOR
            && previous.is_none_or(|old| !Arc::ptr_eq(old, keys))
        {
            return Ok(Arc::clone(keys));
        }
        let response = self
            .client
            .get(DISCOVERY)
            .send()
            .await
            .map_err(|_| upstream())?;
        if !response.status().is_success() {
            return Err(upstream());
        }
        let discovery: Discovery = self.json(response, MAX_AUTH).await?;
        if discovery.token_endpoint != TOKEN || discovery.jwks_uri != JWKS {
            return Err(upstream());
        }
        let response = self.client.get(JWKS).send().await.map_err(|_| upstream())?;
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
    ) -> Result<(Character, u64, bool), Issue> {
        if token.is_empty() || token.len() > 16384 {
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
        // The consent and refresh paths also require an exact match with the selected grant.
        let fitting_writes = scopes.contains(&FITTING_SCOPES[2]);
        let required = self::scopes(fitting_writes);
        if scopes.len() != required.len() || required.iter().any(|scope| !scopes.contains(scope)) {
            return Err(invalid_token());
        }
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
            fitting_writes,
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
        let request = self
            .client
            .post(TOKEN)
            .form(params)
            .build()
            .map_err(|_| upstream())?;
        if let Some(before_dispatch) = before_dispatch {
            before_dispatch()?;
        }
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
                .is_some_and(|s| s.is_empty() || s.len() > 16384)
        {
            return Err(invalid_token());
        }
        let result = self.validate_with_keys(&access_token, &keys);
        let (identity, exp, fitting_writes) = match result {
            Ok(value) => value,
            Err(_) => {
                let refreshed = self.fetch_keys(Some(&keys)).await?;
                self.validate_with_keys(&access_token, &refreshed)?
            }
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| invalid_token())?
            .as_secs();
        let seconds = exp
            .checked_sub(now)
            .filter(|v| *v > 0)
            .ok_or_else(invalid_token)?
            .min(tokens.expires_in);
        let expires_at = Instant::now()
            .checked_add(Duration::from_secs(seconds))
            .ok_or_else(invalid_token)?;
        Ok(Grant {
            identity,
            fitting_writes,
            access_token,
            refresh_token,
            expires_at,
        })
    }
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
    ) -> ProviderFuture<'a, u64> {
        Box::pin(async move {
            let request = self
                .client
                .post(fittings_url(character_id))
                .bearer_auth(access_token)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.to_owned());
            #[cfg(test)]
            let request = self.route_fixture(request)?;
            // The shared client disables redirects and retries. A lost reply is not proof of failure.
            let response = request
                .send()
                .await
                .map_err(|_| super::fittings::unconfirmed())?;
            match response.status() {
                StatusCode::CREATED => {
                    #[derive(Deserialize)]
                    struct Created {
                        fitting_id: i64,
                    }
                    let result: Created = self
                        .json(response, 4096)
                        .await
                        .map_err(|_| super::fittings::unconfirmed())?;
                    u64::try_from(result.fitting_id)
                        .ok()
                        .filter(|id| *id > 0)
                        .ok_or_else(super::fittings::unconfirmed)
                }
                StatusCode::UNAUTHORIZED => Err(issue(
                    "esi_access_denied",
                    "connection",
                    "EVE rejected the access token. No fitting was created. Sign in again and review a new preview.",
                    false,
                )),
                StatusCode::FORBIDDEN => Err(issue(
                    "permission_denied",
                    "connection",
                    "EVE denied fitting changes for this character. No fitting was created. Check the character and write permission.",
                    false,
                )),
                StatusCode::TOO_MANY_REQUESTS => Err(issue(
                    "esi_rate_limited",
                    "provider",
                    "EVE refused the fitting because the request limit was reached. Wait before creating a new preview.",
                    false,
                )),
                StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => Err(issue(
                    "esi_fitting_rejected",
                    "revision",
                    "EVE rejected the fitting. No fitting was created. Check the items and available fitting slots before preparing a new request.",
                    false,
                )),
                _ => Err(super::fittings::unconfirmed()),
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
                Duration::from_secs(25),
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
            if refresh_token.is_empty() || refresh_token.len() > 16384 {
                return Err(issue(
                    "esi_reauth_required",
                    "connection",
                    "The EVE authorization is unavailable. Connect again.",
                    false,
                ));
            }
            tokio::time::timeout(
                Duration::from_secs(25),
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
            if character_id == 0 || access_token.is_empty() || access_token.len() > 16384 {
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
        self.client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        self.esi_fixture_port = Some(port);
        self
    }

    fn route_fixture(
        &self,
        builder: reqwest::RequestBuilder,
    ) -> Result<reqwest::RequestBuilder, Issue> {
        let Some(port) = self.esi_fixture_port else {
            return Ok(builder);
        };
        let (client, request) = builder.build_split();
        let mut request = request.map_err(|_| upstream())?;
        let url = request.url_mut();
        assert_eq!(url.scheme(), "https");
        assert_eq!(url.host_str(), Some("esi.evetech.net"));
        assert_eq!(url.port(), None);
        url.set_scheme("http").unwrap();
        url.set_host(Some("127.0.0.1")).unwrap();
        url.set_port(Some(port)).unwrap();
        Ok(reqwest::RequestBuilder::from_parts(client, request))
    }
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
        let (character, _, writes) = provider.validate_with_keys(&valid, &keys).unwrap();
        assert!(!writes);
        let mut writable = claims.clone();
        writable["scp"] = json!(FITTING_SCOPES.join(" "));
        assert!(
            provider
                .validate_with_keys(&token(&key, "fixture-key", &writable), &keys)
                .unwrap()
                .2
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
    fn failed_discovery_before_refresh_is_retryable_without_dispatching_the_token_post() {
        // Resolve the SSO host to a local listener that never completes TLS.
        // Only a synthetic refresh value is supplied and no remote host is contacted.
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut provider = EveProvider::new(
            "fixture-client".into(),
            "http://127.0.0.1:34567/esi/callback".into(),
        )
        .unwrap();
        provider.client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(Policy::none())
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
}
