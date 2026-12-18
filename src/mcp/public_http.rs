//! Common transport policy and bounded anonymous market and public ESI requests.

use std::{sync::OnceLock, time::Duration};

#[cfg(target_os = "macos")]
use core_foundation::{
    base::{CFType, TCFType},
    dictionary::{CFDictionary, CFDictionaryRef},
    number::CFNumber,
    string::CFString,
};
use reqwest::{Client, Url, redirect::Policy};
use schemars::JsonSchema;
use serde::Serialize;

pub(super) fn client_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
}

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
        let client = client_builder().build().unwrap();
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
                client_builder()
                    .https_only(true)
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

pub(super) fn has_system_proxy() -> Result<bool, ()> {
    if std::env::vars_os().any(|(key, value)| {
        !value.is_empty()
            && ["http_proxy", "https_proxy", "all_proxy"]
                .iter()
                .any(|name| key.as_encoded_bytes().eq_ignore_ascii_case(name.as_bytes()))
    }) {
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    return Ok(false); // Pyfa uses urllib's environment proxy discovery here.
    #[cfg(not(target_os = "linux"))]
    platform_proxy()
}

#[cfg(target_os = "macos")]
fn platform_proxy() -> Result<bool, ()> {
    #[link(name = "CFNetwork", kind = "framework")]
    unsafe extern "C" {
        fn CFNetworkCopySystemProxySettings() -> CFDictionaryRef;
    }

    // SAFETY: Copy returns a retained dictionary of string keys and CF values.
    // Inspect only enable flags. A missing or unreadable dictionary fails closed.
    let raw = unsafe { CFNetworkCopySystemProxySettings() };
    if raw.is_null() {
        return Err(());
    }
    let config = unsafe { CFDictionary::<CFString, CFType>::wrap_under_create_rule(raw) };
    proxy_enabled(&config)
}

#[cfg(target_os = "macos")]
fn proxy_enabled(config: &CFDictionary<CFString, CFType>) -> Result<bool, ()> {
    for key in [
        "HTTPEnable",
        "HTTPSEnable",
        "SOCKSEnable",
        "ProxyAutoConfigEnable",
        "ProxyAutoDiscoveryEnable",
    ] {
        if let Some(value) = config.find(CFString::new(key))
            && value
                .downcast::<CFNumber>()
                .and_then(|n| n.to_i32())
                .ok_or(())?
                != 0
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(windows)]
fn platform_proxy() -> Result<bool, ()> {
    use std::ptr;

    use windows_sys::{
        Win32::{
            Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
            System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW},
        },
        w,
    };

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

#[cfg(target_os = "macos")]
#[test]
fn macos_proxy_flags_block_direct_requests_and_malformed_values_fail_closed() {
    let flag = |key, value| {
        proxy_enabled(&CFDictionary::from_CFType_pairs(&[(
            CFString::new(key),
            value,
        )]))
    };
    for name in [
        "HTTPEnable",
        "HTTPSEnable",
        "SOCKSEnable",
        "ProxyAutoConfigEnable",
        "ProxyAutoDiscoveryEnable",
    ] {
        assert_eq!(
            flag(name, CFNumber::from(1).as_CFType()),
            Ok(true),
            "{name}"
        );
        assert_eq!(
            flag(name, CFNumber::from(0).as_CFType()),
            Ok(false),
            "{name}"
        );
        assert_eq!(
            flag(name, CFString::new("invalid").as_CFType()),
            Err(()),
            "{name}"
        );
    }
    assert_eq!(
        flag("HTTPPort", CFNumber::from(8080).as_CFType()),
        Ok(false)
    );
    assert_eq!(
        proxy_enabled(&CFDictionary::from_CFType_pairs(&[])),
        Ok(false)
    );
}
