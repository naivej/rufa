//! Version 1 in-process live bridge. The host must be the cooperating Pyfa
//! launcher and must serialize its saved-data session while it invokes create.
//! Inputs are UTF-8 pointer/length pairs valid until the call returns. Results
//! are owned UTF-8 JSON strings, limited to 16 KiB, released exactly once with
//! `rufa_live_v1_free`. The lease remains owned until process exit.

use crate::preview::{Issue, ManagedLiveProfile, OfflineSaveCommand};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    ffi::{CString, c_char},
    path::PathBuf,
    sync::Mutex,
};
use tokio_util::sync::CancellationToken;

static LIVE: Mutex<Option<ManagedLiveProfile>> = Mutex::new(None);
static IN_FLIGHT: Mutex<Option<(String, CancellationToken)>> = Mutex::new(None);
const MAX_INPUT: usize = 262_144;

type Failure = (String, String, String, bool);

fn output(result: Result<Value, Failure>) -> *mut c_char {
    let value = match result {
        Ok(value) => json!({"status":"ok", "result":value}),
        Err((code, field, detail, retryable)) => {
            json!({"status":"error", "code":code, "field":field, "detail":detail, "retryable":retryable})
        }
    };
    let mut text = value.to_string();
    if text.len() > 16_384 {
        text =
            "{\"status\":\"error\",\"code\":\"resource_limit\",\"field\":\"adapter\",\"detail\":\"Response too large.\",\"retryable\":false}"
                .into();
    }
    CString::new(text).expect("JSON escapes NUL").into_raw()
}

fn invoke(f: impl FnOnce() -> Result<Value, Failure> + std::panic::UnwindSafe) -> *mut c_char {
    output(std::panic::catch_unwind(f).unwrap_or_else(|_| {
        Err((
            "native_panic".into(),
            "adapter".into(),
            "The native adapter failed.".into(),
            false,
        ))
    }))
}

fn issue(e: Issue) -> Failure {
    (e.code.to_string(), e.field, e.detail, e.retryable)
}
fn invalid(detail: &str) -> Failure {
    (
        "invalid_input".into(),
        "adapter".into(),
        detail.into(),
        false,
    )
}

unsafe fn input<'a>(p: *const u8, n: usize, limit: usize) -> Result<&'a [u8], Failure> {
    if p.is_null() || n > limit {
        return Err(invalid("Missing or oversized input."));
    }
    Ok(unsafe { std::slice::from_raw_parts(p, n) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_acquire(
    profile: *const u8,
    profile_len: usize,
    backup: *const u8,
    backup_len: usize,
    generation: *const u8,
    generation_len: usize,
) -> *mut c_char {
    invoke(|| {
        let path = |p, n| {
            std::str::from_utf8(unsafe { input(p, n, 32768) }?)
                .map(PathBuf::from)
                .map_err(|_| invalid("Paths must be UTF-8."))
        };
        let mut live = LIVE
            .lock()
            .map_err(|_| invalid("Live bridge unavailable."))?;
        if live.is_some() {
            return Err((
                "profile_busy".into(),
                "profile".into(),
                "A live profile is already attached.".into(),
                true,
            ));
        }
        let expected_generation =
            std::str::from_utf8(unsafe { input(generation, generation_len, 64) }?)
                .map_err(|_| invalid("Generation must be UTF-8."))?;
        let acquired = ManagedLiveProfile::acquire(
            &path(profile, profile_len)?,
            &path(backup, backup_len)?,
            expected_generation,
        )
        .map_err(issue)?;
        let generation = acquired.generation().map_err(issue)?;
        *live = Some(acquired);
        Ok(json!({"lease_held":true, "profile_generation":generation}))
    })
}

unsafe fn command(p: *const u8, n: usize) -> Result<OfflineSaveCommand, Failure> {
    serde_json::from_slice(unsafe { input(p, n, MAX_INPUT) }?)
        .map_err(|_| invalid("Invalid save command."))
}

unsafe fn operation(p: *const u8, n: usize) -> Result<String, Failure> {
    let value = std::str::from_utf8(unsafe { input(p, n, 96) }?)
        .map_err(|_| invalid("Invalid operation ID."))?;
    if value.is_empty()
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(invalid("Invalid operation ID."));
    }
    Ok(value.to_owned())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_begin(p: *const u8, n: usize) -> *mut c_char {
    invoke(|| {
        let id = unsafe { operation(p, n) }?;
        let mut slot = IN_FLIGHT
            .lock()
            .map_err(|_| invalid("Cancellation state unavailable."))?;
        if slot.is_some() {
            return Err((
                "profile_busy".into(),
                "profile".into(),
                "Another save is active.".into(),
                true,
            ));
        }
        *slot = Some((id, CancellationToken::new()));
        Ok(json!({"registered":true}))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_cancel(p: *const u8, n: usize) -> *mut c_char {
    invoke(|| {
        let id = unsafe { operation(p, n) }?;
        let slot = IN_FLIGHT
            .lock()
            .map_err(|_| invalid("Cancellation state unavailable."))?;
        let matched = if let Some((active, token)) = slot.as_ref() {
            if active == &id {
                token.cancel();
                true
            } else {
                false
            }
        } else {
            false
        };
        Ok(json!({"matched":matched}))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_end(p: *const u8, n: usize) -> *mut c_char {
    invoke(|| {
        let id = unsafe { operation(p, n) }?;
        let mut slot = IN_FLIGHT
            .lock()
            .map_err(|_| invalid("Cancellation state unavailable."))?;
        if slot.as_ref().is_some_and(|(active, _)| active == &id) {
            *slot = None;
        }
        Ok(json!({"cleared":true}))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_resolve(p: *const u8, n: usize) -> *mut c_char {
    invoke(|| {
        let command = unsafe { command(p, n) }?;
        let live = LIVE
            .lock()
            .map_err(|_| invalid("Live bridge unavailable."))?;
        let profile = live
            .as_ref()
            .ok_or_else(|| invalid("No profile lease is held."))?;
        serde_json::to_value(profile.resolve(&command).map_err(issue)?)
            .map_err(|_| invalid("Cannot encode receipt."))
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveWrite {
    command: OfflineSaveCommand,
    captured_source_revision: String,
    captured_pilot_revision: String,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_create(p: *const u8, n: usize) -> *mut c_char {
    invoke(|| {
        let request: LiveWrite = serde_json::from_slice(unsafe { input(p, n, MAX_INPUT) }?)
            .map_err(|_| invalid("Invalid live save request."))?;
        let cancellation = {
            let slot = IN_FLIGHT
                .lock()
                .map_err(|_| invalid("Cancellation state unavailable."))?;
            let (active, token) = slot
                .as_ref()
                .ok_or_else(|| invalid("No registered live operation."))?;
            if active != &request.command.operation_id {
                return Err(invalid("A different live operation is registered."));
            }
            token.clone()
        };
        let live = LIVE
            .lock()
            .map_err(|_| invalid("Live bridge unavailable."))?;
        let profile = live
            .as_ref()
            .ok_or_else(|| invalid("No profile lease is held."))?;
        serde_json::to_value(
            profile
                .create_captured(
                    &request.command,
                    &request.captured_source_revision,
                    &request.captured_pilot_revision,
                    &cancellation,
                )
                .map_err(issue)?,
        )
        .map_err(|_| invalid("Cannot encode receipt."))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_free(value: *mut c_char) {
    if !value.is_null() {
        drop(unsafe { CString::from_raw(value) });
    }
}
