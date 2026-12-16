//! Bounded anonymous GETs for fixed market and public ESI endpoints.

use std::{sync::OnceLock, time::Duration};

use reqwest::{Client, Url, redirect::Policy};
use schemars::JsonSchema;
use serde::Serialize;

const MAX_RESPONSE_BYTES: usize = 256 * 1024;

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

#[derive(Default)]
pub(super) struct DirectTransport {
    client: OnceLock<Result<Client, ()>>,
}

impl DirectTransport {
    #[cfg(test)]
    pub(super) fn loopback() -> Self {
        let client = Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .retry(reqwest::retry::never())
            .build()
            .unwrap();
        Self {
            client: OnceLock::from(Ok(client)),
        }
    }

    pub(super) async fn fetch(
        &self,
        url: Url,
        timeout: Duration,
    ) -> Result<Response, RequestFailure> {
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
        let mut response = client
            .get(url)
            .timeout(timeout)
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

pub(super) fn has_windows_proxy() -> Result<bool, ()> {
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
