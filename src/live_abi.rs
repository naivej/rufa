//! Version 1 live bridge. The cooperating Pyfa launcher serializes its
//! saved-data session. On Unix it hosts this library in a separate process
//! so closing bundled SQLite handles cannot unlock Pyfa's transactions.
//! Inputs are UTF-8 pointer/length pairs valid until the call returns. Results
//! are owned UTF-8 JSON strings, limited to 16 KiB, released exactly once with
//! `rufa_live_v1_free`. The lease remains owned until process exit.

use crate::preview::{
    HistoryStep, Issue, LiveHistoryStepWrite, LiveReplacement, ManagedLiveProfile,
    OfflineSaveCommand, ReplacementBase,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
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

type Failure = Issue;

fn output(result: Result<Value, Failure>) -> *mut c_char {
    let value = match result {
        Ok(value) => json!({"status":"ok", "result":value}),
        Err(issue) => {
            let mut error = json!(issue);
            error["status"] = json!("error");
            error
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
        Err(Issue::new(
            "native_panic",
            "adapter",
            "The native adapter failed.",
            false,
        ))
    }))
}

fn invalid(detail: &str) -> Failure {
    Issue::new("invalid_input", "adapter", detail, false)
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
            return Err(Issue::new(
                "profile_busy",
                "profile",
                "A live profile is already attached.",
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
        )?;
        // Acknowledge the registration validated under the lease. For an
        // upgrade, Pyfa has not yet reached the writable schema.
        acquired.generation()?;
        *live = Some(acquired);
        Ok(json!({"lease_held":true, "profile_generation":expected_generation}))
    })
}

/// Borrow the worker's lifetime lease to send a duplicate to the desktop
/// before Pyfa starts. The worker never closes or replaces this descriptor.
#[cfg(unix)]
#[unsafe(no_mangle)]
pub extern "C" fn rufa_live_v1_lease_fd() -> std::os::fd::RawFd {
    LIVE.lock()
        .ok()
        .and_then(|live| live.as_ref().map(ManagedLiveProfile::lease_fd))
        .unwrap_or(-1)
}

unsafe fn command<T: DeserializeOwned>(p: *const u8, n: usize) -> Result<T, Failure> {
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
            return Err(Issue::new(
                "profile_busy",
                "profile",
                "Another save is active.",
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
        use_profile(|profile| profile.resolve(&command))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_inspect_replace(p: *const u8, n: usize) -> *mut c_char {
    invoke(|| {
        let bytes = unsafe { input(p, n, MAX_INPUT) }?;
        use_profile(|profile| crate::preview::inspect_live_replacement(profile, bytes))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_replacement_revision(p: *const u8, n: usize) -> *mut c_char {
    invoke(|| {
        let id: u64 = unsafe { command(p, n) }?;
        use_profile(|live| live.current_replacement_revision(id))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_resolve_replace(p: *const u8, n: usize) -> *mut c_char {
    invoke(|| {
        let request = unsafe { command(p, n) }?;
        use_profile(|profile| profile.resolve_replacement(&request))
    })
}

fn use_profile<T: Serialize>(
    run: impl FnOnce(&ManagedLiveProfile) -> Result<T, Issue>,
) -> Result<Value, Failure> {
    let live = LIVE
        .lock()
        .map_err(|_| invalid("Live bridge unavailable."))?;
    let profile = live
        .as_ref()
        .ok_or_else(|| invalid("No profile lease is held."))?;
    serde_json::to_value(run(profile)?).map_err(|_| invalid("Cannot encode receipt."))
}

fn active_cancellation(id: &str) -> Result<CancellationToken, Failure> {
    let slot = IN_FLIGHT
        .lock()
        .map_err(|_| invalid("Cancellation state unavailable."))?;
    let (active, token) = slot
        .as_ref()
        .ok_or_else(|| invalid("No registered live operation."))?;
    if active != id {
        return Err(invalid("A different live operation is registered."));
    }
    Ok(token.clone())
}

/// The existing create ABI also supports committed Caracal copies.
#[unsafe(no_mangle)]
pub extern "C" fn rufa_live_v1_supports_caracal_copy() -> u32 {
    1
}

/// The copy writer also preserves a Caracal's unset security and character implants.
#[unsafe(no_mangle)]
pub extern "C" fn rufa_live_v1_supports_caracal_defaults() -> u32 {
    1
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveWrite {
    command: OfflineSaveCommand,
    captured_source_revision: String,
    captured_pilot_revision: String,
    #[serde(default)]
    caracal_defaults: bool,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_create(p: *const u8, n: usize) -> *mut c_char {
    invoke(|| {
        let request: LiveWrite = unsafe { command(p, n) }?;
        let cancellation = active_cancellation(&request.command.operation_id)?;
        use_profile(|profile| {
            profile.create_captured_scoped(
                &request.command,
                &request.captured_source_revision,
                &request.captured_pilot_revision,
                request.caracal_defaults,
                &cancellation,
            )
        })
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveReplaceWrite {
    request: LiveReplacement,
    captured: ReplacementBase,
    observed_effective_revision: String,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_replace(p: *const u8, n: usize) -> *mut c_char {
    invoke(|| {
        let write: LiveReplaceWrite = unsafe { command(p, n) }?;
        let cancellation = active_cancellation(&write.request.command.operation_id)?;
        use_profile(|profile| {
            profile.replace_captured(
                &write.request,
                &write.captured,
                &write.observed_effective_revision,
                &cancellation,
            )
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_resolve_history_step(p: *const u8, n: usize) -> *mut c_char {
    invoke(|| {
        let step: HistoryStep = unsafe { command(p, n) }?;
        use_profile(|profile| profile.resolve_history_step(&step))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_write_history_step(p: *const u8, n: usize) -> *mut c_char {
    invoke(|| {
        let write: LiveHistoryStepWrite = unsafe { command(p, n) }?;
        let cancellation = active_cancellation(&write.command.operation_id)?;
        use_profile(|profile| profile.write_history_step(&write, &cancellation))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rufa_live_v1_free(value: *mut c_char) {
    if !value.is_null() {
        drop(unsafe { CString::from_raw(value) });
    }
}
