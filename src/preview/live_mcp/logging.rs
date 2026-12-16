//! Inspect the running Pyfa logger and request its explicit, local Dump All Logs action.
use super::super::live_client::LoggingOptions;
use super::{
    CAPTURE_TIMEOUT, CancellationToken, Deserialize, DesktopIssue, Instant, Issue, JsonSchema,
    LiveDesktop, Preview, Serialize, run_desktop_request,
};

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveLoggingAction {
    Inspect,
    DumpLogs,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManageLiveLogging {
    pub profile: u64,
    pub profile_generation: String,
    pub action: LiveLoggingAction,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum FileMode {
    /// Normal mode before the first Error or Critical record.
    Buffering,
    /// Normal mode after the buffer has been released.
    Streaming,
    /// Debug mode writes all levels to the rotating file.
    Direct,
    /// Pyfa fell back to console logging.
    ConsoleOnly,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct LoggingState {
    debug: bool,
    /// Effective startup level after Pyfa's Error fallback.
    level: String,
    development_tools_visible: bool,
    /// Location displayed on the Logging page, before date rotation.
    log_path: String,
    /// Dated file currently open, or null before a file is open.
    #[serde(deserialize_with = "Option::deserialize")]
    open_log_path: Option<String>,
    certificate_path: String,
    file_mode: FileMode,
    #[serde(deserialize_with = "Option::deserialize")]
    console_level: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    buffer_capacity: Option<usize>,
    #[serde(deserialize_with = "Option::deserialize")]
    trigger_level: Option<String>,
    dump_allowed: bool,
    dump_requested: bool,
}

impl LoggingState {
    fn matches(&self, config: &LoggingOptions, dump: bool) -> bool {
        let no_buffer = self.buffer_capacity.is_none() && self.trigger_level.is_none();
        let available = !matches!(self.file_mode, FileMode::ConsoleOnly);
        self.debug == config.debug
            && self.level == config.level
            && self.dump_allowed == (config.allow_dump && available)
            && self.dump_requested == dump
            && (!dump
                || (self.dump_allowed
                    && self.open_log_path.is_some()
                    && matches!(self.file_mode, FileMode::Direct | FileMode::Streaming)))
            && !self.log_path.is_empty()
            && !self.certificate_path.is_empty()
            && self
                .open_log_path
                .as_ref()
                .is_none_or(|path| !path.is_empty())
            && match self.file_mode {
                FileMode::Buffering | FileMode::Streaming => {
                    !self.debug
                        && self.console_level.is_none()
                        && self.buffer_capacity == Some(1000)
                        && self.trigger_level.as_deref() == Some("error")
                }
                FileMode::Direct => {
                    self.debug && no_buffer && self.console_level.as_ref() == Some(&self.level)
                }
                FileMode::ConsoleOnly => {
                    no_buffer
                        && self.console_level.as_deref() == Some("all")
                        && self.open_log_path.is_none()
                }
            }
    }
}

#[derive(Deserialize)]
struct LoggingReply {
    logging: Option<LoggingState>,
    error: Option<DesktopIssue>,
}

#[derive(Serialize, JsonSchema)]
pub struct LiveLogging {
    profile: u64,
    profile_generation: String,
    source_state: &'static str,
    #[serde(flatten)]
    state: LoggingState,
    #[serde(skip_serializing_if = "Option::is_none")]
    dump_detail: Option<&'static str>,
}

fn uncertain(dump: bool, cause: &str) -> Issue {
    if dump {
        Issue::new(
            "outcome_unknown",
            "logging",
            format!(
                "{cause} Pyfa may have received Dump All Logs. Check the local log before requesting another dump."
            ),
            false,
        )
    } else {
        Issue::new("desktop_error", "logging", cause.to_owned(), true)
    }
}

impl LiveDesktop {
    pub fn live_logging(&self) -> bool {
        self.logging.is_some()
    }

    pub async fn manage_logging(
        &self,
        preview: &Preview,
        request: ManageLiveLogging,
        cancellation: &CancellationToken,
    ) -> Result<LiveLogging, Issue> {
        let attachment = preview.profiles()?.get(request.profile)?;
        let desktop = self.clone();
        let dump = matches!(request.action, LiveLoggingAction::DumpLogs);
        let deadline = Instant::now() + CAPTURE_TIMEOUT;
        run_desktop_request(
            deadline,
            cancellation,
            || uncertain(dump, "The logging request timed out."),
            |_| uncertain(dump, "The logging worker stopped."),
            move |cancellation| {
                desktop.check(&attachment, &request.profile_generation)?;
                let config = desktop.logging.as_ref().ok_or_else(|| {
                    Issue::new("desktop_unavailable", "logging",
                        "The registered launcher does not support live logging.", false)
                })?;
                if dump && !config.allow_dump {
                    return Err(Issue::new("log_dump_disabled", "action",
                        "The operator has not enabled Dump All Logs. No dump was requested.", false));
                }
                let mut client = desktop.client.try_lock().map_err(|_| {
                    Issue::new("desktop_busy", "logging", "A desktop request is active. Retry when it finishes.", true)
                })?;
                let result = client.manage_logging(dump, deadline.saturating_duration_since(Instant::now()), &cancellation)
                    .map_err(|issue| match issue.code {
                        "outcome_unknown" => uncertain(dump, "The desktop did not confirm the logging request."),
                        _ => issue,
                    })?;
                if let Err(error) = desktop.check(&attachment, &request.profile_generation) {
                    return Err(if dump { uncertain(true, "The registered profile changed during the request.") } else { error });
                }
                let invalid = || uncertain(dump, "The desktop returned an invalid logging result.");
                let reply: LoggingReply = serde_json::from_value(result).map_err(|_| invalid())?;
                let state = match (reply.logging, reply.error) {
                    (Some(state), None) if state.matches(config, dump) => state,
                    (None, Some(error)) => return Err(error.into_issue("desktop_error")),
                    _ => return Err(invalid()),
                };
                Ok(LiveLogging {
                    profile: request.profile,
                    profile_generation: desktop.generation.clone(),
                    source_state: "effective",
                    state,
                    dump_detail: dump.then_some("Pyfa handled Dump All Logs and the log file opened or grew. Rufa did not read its contents. Check the local file before repeating the action."),
                })
            },
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_logging_reply_cannot_grant_itself_dump_permission_or_swap_handlers() {
        let mut options = LoggingOptions::default();
        let mut state: LoggingState = serde_json::from_value(serde_json::json!({
            "debug": false, "level": "error", "development_tools_visible": false,
            "log_path": "pyfa.log", "open_log_path": null, "certificate_path": "cert",
            "file_mode": "buffering", "console_level": null, "buffer_capacity": 1000,
            "trigger_level": "error", "dump_allowed": false, "dump_requested": false
        }))
        .unwrap();
        assert!(state.matches(&options, false));
        state.dump_allowed = true;
        assert!(!state.matches(&options, false));
        options.allow_dump = true;
        assert!(state.matches(&options, false));
        assert!(!state.matches(&options, true));
        state.file_mode = FileMode::Direct;
        assert!(!state.matches(&options, false));
    }
}
