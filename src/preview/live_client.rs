//! One directly spawned cooperating desktop. The parent owns the inherited
//! anonymous pipe endpoints; no profile path is accepted from a tool call.
use super::{
    Issue, OfflineSaveCommand,
    profile_storage::{
        managed_backup::{LIBRARY, VERIFIER},
        managed_save::{confirm_live_generation, verify_live_install},
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
#[cfg(windows)]
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    thread,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
};

const MAX_LINE: usize = 16_384;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    version: u32,
    source: PathBuf,
    game_db: PathBuf,
    profile: PathBuf,
    backup: PathBuf,
    native_sha256: String,
    verifier_sha256: String,
    launcher_sha256: String,
    python: PathBuf,
    python_sha256: String,
    profile_generation: String,
    runtime_authority: String,
    #[serde(default)]
    pyfa_logging: LoggingOptions,
    #[serde(default, deserialize_with = "language_option")]
    pyfa_language: Option<String>,
}

fn language_option<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    // An omitted override leaves Pyfa's own saved locale in control.
    String::deserialize(input).map(Some)
}

pub(super) fn valid_locale(locale: &str) -> bool {
    matches!(
        locale.as_bytes(),
        [b'a'..=b'z', b'a'..=b'z', b'_', b'A'..=b'Z', b'A'..=b'Z']
    )
}

/// Language choices observed when the managed desktop started.
#[derive(Clone, Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StartupLanguage {
    /// Registered Pyfa --language, or null for the saved UI language.
    #[serde(deserialize_with = "Option::deserialize")]
    ui_override: Option<String>,
    /// Locale initialized by wx, even if its Pyfa translation catalog is absent.
    wx_locale: String,
    catalog_loaded: bool,
    /// Pass to browse_catalog with view=ship_groups. Without a catalog Pyfa displays its English labels.
    ui_locale: super::ShipBrowserUiLocale,
    /// Pass to browse_catalog for item and ship names.
    game_data_language: super::GameDataLanguage,
}

impl StartupLanguage {
    fn read(hello: &Value, language: Option<&str>) -> Result<Option<Self>, Issue> {
        let invalid = || {
            problem(
                "desktop_unavailable",
                "The launcher did not confirm the registered Pyfa startup language.",
                false,
            )
        };
        let Some(data) = hello.get("startup_language") else {
            // Earlier launchers did not report languages or support overrides.
            return if language.is_none() {
                Ok(None)
            } else {
                Err(invalid())
            };
        };
        let observed: Self = serde_json::from_value(data.clone()).map_err(|_| invalid())?;
        if observed.ui_override.as_deref() != language
            || observed.wx_locale.is_empty()
            || observed.wx_locale.len() > 64
            || !observed
                .wx_locale
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'@'))
            || (!observed.catalog_loaded
                && !matches!(observed.ui_locale, super::ShipBrowserUiLocale::English))
        {
            return Err(invalid());
        }
        Ok(Some(observed))
    }
}

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct LoggingOptions {
    pub debug: bool,
    pub level: String,
    pub allow_dump: bool,
}

impl Default for LoggingOptions {
    fn default() -> Self {
        Self {
            debug: false,
            level: "error".into(),
            allow_dump: false,
        }
    }
}

impl LoggingOptions {
    fn normalize(&mut self) -> Result<(), Issue> {
        if !(1..=32).contains(&self.level.len())
            || !self.level.bytes().all(|b| b.is_ascii_alphabetic())
        {
            return Err(problem(
                "unmanaged_install",
                "Use a Pyfa logging level of 1 to 32 ASCII letters.",
                false,
            ));
        }
        self.level.make_ascii_lowercase();
        if !matches!(
            self.level.as_str(),
            "critical" | "error" | "warning" | "info" | "debug"
        ) {
            // The pinned Pyfa command line falls back to Error for an unknown name.
            self.level = "error".into();
        }
        Ok(())
    }
}

fn problem(code: &'static str, detail: impl Into<String>, retryable: bool) -> Issue {
    Issue::new(code, "live", detail, retryable)
}

#[cfg(windows)]
fn hold_windows(path: &Path, directory: bool) -> Result<File, Issue> {
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

    let flags = FILE_FLAG_OPEN_REPARSE_POINT
        | if directory {
            FILE_FLAG_BACKUP_SEMANTICS
        } else {
            0
        };
    let file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(flags)
        .open(path)
        .map_err(|e| problem("unmanaged_install", e.to_string(), false))?;
    let meta = file
        .metadata()
        .map_err(|e| problem("unmanaged_install", e.to_string(), false))?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file remains open and info points to writable storage.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(problem(
            "unmanaged_install",
            std::io::Error::last_os_error().to_string(),
            false,
        ));
    }
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || meta.is_dir() != directory
        || (!directory && info.nNumberOfLinks != 1)
    {
        return Err(problem(
            "unmanaged_install",
            "Expected a regular single-link installation object.",
            false,
        ));
    }
    Ok(file)
}

#[cfg(unix)]
fn install_error(error: std::io::Error) -> Issue {
    problem("unmanaged_install", error.to_string(), false)
}

#[cfg(windows)]
fn hold(path: &Path, parent: Option<&File>) -> Result<File, Issue> {
    hold_windows(path, parent.is_none())
}

#[cfg(unix)]
fn hold(path: &Path, parent: Option<&File>) -> Result<File, Issue> {
    use crate::unix_files;
    let file = match parent {
        Some(dir) => unix_files::open(dir, path, libc::O_RDONLY),
        None => unix_files::directory(path),
    }
    .map_err(install_error)?;
    file.try_lock_shared()
        .map_err(|e| problem("unmanaged_install", e.to_string(), false))?;
    Ok(file)
}

#[cfg(unix)]
fn check_runtime(path: &Path, file: &File) -> Result<(), Issue> {
    use std::os::unix::fs::MetadataExt;
    let held = file.metadata().map_err(install_error)?;
    let named = path.metadata().map_err(install_error)?;
    if !held.is_file()
        || held.nlink() != 1
        || held.mode() & 0o022 != 0
        || (held.uid() != 0 && !crate::unix_files::owner(&held))
        || (held.dev(), held.ino()) != (named.dev(), named.ino())
    {
        return Err(problem(
            "unmanaged_install",
            "Expected a protected single-link Python executable.",
            false,
        ));
    }
    Ok(())
}

pub(super) fn hold_runtime(python: &Path) -> Result<File, Issue> {
    #[cfg(windows)]
    return hold_windows(python, false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A virtual environment links to the pinned base interpreter. Execute
        // the registered path so Python can still locate its pyvenv.cfg.
        let path = python.canonicalize().map_err(install_error)?;
        if !path.is_file() {
            return Err(problem(
                "unmanaged_install",
                "Expected a Python executable.",
                false,
            ));
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(install_error)?;
        check_runtime(python, &file)?;
        Ok(file)
    }
}

pub(super) fn hash(file: &mut File) -> Result<String, Issue> {
    let mut digest = Sha256::new();
    std::io::copy(file, &mut digest)
        .map_err(|e| problem("unmanaged_install", e.to_string(), false))?;
    Ok(format!("{:x}", digest.finalize()))
}

/// Managed bootstrap inputs supplied by the trusted process owner, never MCP.
pub struct LiveClient {
    _child: Child,
    requests: SyncSender<Outgoing>,
    replies: Receiver<Result<Vec<u8>, String>>,
    _held: Vec<File>,
    generation: String,
    profile: PathBuf,
    game_db: PathBuf,
    next_id: u64,
    established: bool,
    capture_enabled: bool,
    caracal_ammunition_capture: bool,
    kestrel_heat_capture: bool,
    crystal_implant_capture: bool,
    crystal_fit_order: bool,
    projected_targeting_capture: bool,
    vexor_drone_capture: bool,
    vexor_copy_presentation: bool,
    caracal_copy: bool,
    caracal_defaults: bool,
    temporary_skill_capture: bool,
    replace_enabled: bool,
    live_tab_inventory: bool,
    fit_selection_enabled: bool,
    kestrel_copy_selection: bool,
    kestrel_missile_cargo: bool,
    kestrel_cargo_presentation: bool,
    restored_kestrel_presentation: bool,
    restored_caracal_presentation: bool,
    restored_vexor_presentation: bool,
    live_tab_notes: bool,
    live_tab_notes_label: bool,
    live_damage_patterns: bool,
    live_fit_history: bool,
    history_commands: bool,
    pub(super) logging: Option<LoggingOptions>,
    pub(super) language: Option<StartupLanguage>,
    history_step_enabled: bool,
}

#[derive(Clone, Copy)]
pub(super) enum DesktopObservation {
    Tabs,
    TabNotes,
    TabNotesLabel,
    History,
    HistoryCommands,
}

impl DesktopObservation {
    pub(super) fn field(self) -> &'static str {
        match self {
            Self::Tabs => "tabs",
            Self::TabNotes | Self::TabNotesLabel => "notes",
            Self::History | Self::HistoryCommands => "history",
        }
    }

    fn method(self) -> &'static str {
        match self {
            Self::Tabs => "inspect_live_tabs",
            Self::TabNotes => "inspect_tab_notes",
            Self::TabNotesLabel => "inspect_tab_notes_label",
            Self::History => "inspect_live_history",
            Self::HistoryCommands => "inspect_history_commands",
        }
    }
}

struct Outgoing {
    bytes: Vec<u8>,
    cancellation: CancellationToken,
}

fn writer(
    mut stdin: ChildStdin,
    failures: SyncSender<Result<Vec<u8>, String>>,
) -> SyncSender<Outgoing> {
    let (sender, receiver) = mpsc::sync_channel::<Outgoing>(1);
    thread::spawn(move || pump_requests(&mut stdin, receiver, failures));
    sender
}

fn pump_requests<W: Write>(
    output: &mut W,
    receiver: Receiver<Outgoing>,
    failures: SyncSender<Result<Vec<u8>, String>>,
) {
    while let Ok(request) = receiver.recv() {
        if request.cancellation.is_cancelled() {
            continue;
        }
        if let Err(error) = output
            .write_all(&request.bytes)
            .and_then(|()| output.flush())
        {
            let _ = failures.try_send(Err(format!("Desktop request pipe failed: {error}")));
            break;
        }
    }
}

struct CheckedInstall {
    config: Registration,
    profile: PathBuf,
    game_db: PathBuf,
    held: Vec<File>,
}

pub(super) fn verify_registration(registration: &Path, expected_hash: &str) -> Result<(), Issue> {
    checked_install(registration, expected_hash).map(drop)
}

fn checked_install(registration: &Path, expected_hash: &str) -> Result<CheckedInstall, Issue> {
    if !registration.is_absolute()
        || registration.file_name().and_then(|s| s.to_str()) != Some("registration.json")
    {
        return Err(problem(
            "unmanaged_install",
            "Use an absolute registered installation.",
            false,
        ));
    }
    let root = registration
        .parent()
        .ok_or_else(|| problem("unmanaged_install", "Missing installation root.", false))?;
    let dir = hold(root, None)?;
    let mut reg = hold(registration, Some(&dir))?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut reg)
        .take(16_385)
        .read_to_end(&mut bytes)
        .map_err(|e| problem("unmanaged_install", e.to_string(), false))?;
    if bytes.len() > 16_384 || format!("{:x}", Sha256::digest(&bytes)) != expected_hash {
        return Err(problem(
            "unmanaged_install",
            "Registration hash differs from trusted configuration.",
            false,
        ));
    }
    let mut config: Registration = serde_json::from_slice(&bytes)
        .map_err(|_| problem("unmanaged_install", "Invalid registration.", false))?;
    config.pyfa_logging.normalize()?;
    if config
        .pyfa_language
        .as_deref()
        .is_some_and(|value| !valid_locale(value))
    {
        return Err(problem(
            "unmanaged_install",
            "Use a Pyfa interface locale in xx_YY form, such as ja_JP.",
            false,
        ));
    }
    if config.version != 1
        || config.runtime_authority != "operator_certified_private_runtime"
        || !config.source.is_absolute()
        || !config.game_db.is_absolute()
        || !config.profile.is_absolute()
        || !config.backup.is_absolute()
        || !config.python.is_absolute()
    {
        return Err(problem(
            "unmanaged_install",
            "Registration contains unsupported paths or version.",
            false,
        ));
    }
    let mut held = vec![dir, reg];
    let installed = [
        (root.join(LIBRARY), &config.native_sha256),
        (root.join(VERIFIER), &config.verifier_sha256),
        (root.join("launcher.py"), &config.launcher_sha256),
    ];
    for (path, expected) in &installed {
        let mut file = hold(path, Some(&held[0]))?;
        if &hash(&mut file)? != *expected {
            return Err(problem(
                "unmanaged_install",
                "An installation file has changed.",
                false,
            ));
        }
        held.push(file);
    }
    let mut python = hold_runtime(&config.python)?;
    if hash(&mut python)? != config.python_sha256 {
        return Err(problem(
            "unmanaged_install",
            "The registered Python executable has changed.",
            false,
        ));
    }
    verify_live_install(root)?;
    let profile = config
        .profile
        .canonicalize()
        .map_err(|e| problem("profile_unavailable", e.to_string(), true))?;
    let game_db = config
        .game_db
        .canonicalize()
        .map_err(|e| problem("profile_unavailable", e.to_string(), true))?;
    #[cfg(unix)]
    {
        // flock is advisory. Recheck the names after hashing, immediately
        // before dispatch, and repeat verification in the launcher.
        let names = [root, registration]
            .into_iter()
            .chain(installed.iter().map(|(path, _)| path.as_path()));
        for (path, file) in names.zip(&held) {
            crate::unix_files::verify(path, file).map_err(install_error)?;
        }
        check_runtime(&config.python, &python)?;
    }
    held.push(python);
    Ok(CheckedInstall {
        config,
        profile,
        game_db,
        held,
    })
}

impl LiveClient {
    /// Verify the protected installation and start exactly its registered Pyfa.
    pub fn launch(registration: &Path, expected_hash: &str) -> Result<Self, Issue> {
        let CheckedInstall {
            config,
            profile,
            game_db,
            held,
        } = checked_install(registration, expected_hash)?;
        let root = registration.parent().expect("checked installation root");
        let child = Command::new(&config.python)
            .arg("-I")
            .arg("-B")
            .arg(root.join("launcher.py"))
            .arg("--registration")
            .arg(registration)
            .arg("--registration-sha256")
            .arg(expected_hash)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| problem("desktop_unavailable", e.to_string(), true))?;
        let mut client =
            Self::from_pipes(child, held, config.profile_generation, profile, game_db)?;
        client.handshake(config.pyfa_language.as_deref(), config.pyfa_logging)?;
        Ok(client)
    }

    fn from_pipes(
        mut child: Child,
        held: Vec<File>,
        generation: String,
        profile: PathBuf,
        game_db: PathBuf,
    ) -> Result<Self, Issue> {
        let (stdin, stdout) = match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => (stdin, stdout),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(problem(
                    "desktop_unavailable",
                    "Desktop pipes are unavailable.",
                    true,
                ));
            }
        };
        let (sender, replies) = mpsc::sync_channel(2);
        let requests = writer(stdin, sender.clone());
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = Vec::new();
                let result = reader
                    .by_ref()
                    .take((MAX_LINE + 1) as u64)
                    .read_until(b'\n', &mut line);
                match result {
                    Ok(0) => {
                        let _ = sender.send(Err("Desktop pipe closed.".into()));
                        break;
                    }
                    Ok(_) if line.len() <= MAX_LINE && line.last() == Some(&b'\n') => {
                        if sender.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    _ => {
                        let _ = sender.send(Err("Invalid desktop response frame.".into()));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            _child: child,
            requests,
            replies,
            _held: held,
            generation,
            profile,
            game_db,
            next_id: 0,
            established: false,
            capture_enabled: false,
            caracal_ammunition_capture: false,
            kestrel_heat_capture: false,
            crystal_implant_capture: false,
            crystal_fit_order: false,
            projected_targeting_capture: false,
            vexor_drone_capture: false,
            vexor_copy_presentation: false,
            caracal_copy: false,
            caracal_defaults: false,
            temporary_skill_capture: false,
            replace_enabled: false,
            live_tab_inventory: false,
            fit_selection_enabled: false,
            kestrel_copy_selection: false,
            kestrel_missile_cargo: false,
            kestrel_cargo_presentation: false,
            restored_kestrel_presentation: false,
            restored_caracal_presentation: false,
            restored_vexor_presentation: false,
            live_tab_notes: false,
            live_tab_notes_label: false,
            live_damage_patterns: false,
            live_fit_history: false,
            history_commands: false,
            logging: None,
            language: None,
            history_step_enabled: false,
        })
    }

    fn handshake(&mut self, language: Option<&str>, logging: LoggingOptions) -> Result<(), Issue> {
        let hello = self.exchange(
            json!({"method":"hello"}),
            Duration::from_secs(60),
            &CancellationToken::new(),
        )?;
        // Only the wx main loop can answer hello. From here on, even a
        // rejected handshake must let Pyfa decide whether it is safe to close.
        self.established = true;
        let capabilities = hello.get("capabilities").and_then(Value::as_array);
        let supports = |method| {
            capabilities.is_some_and(|items| items.iter().any(|item| item.as_str() == Some(method)))
        };
        if hello.get("protocol") != Some(&json!(1)) || !supports("save") {
            return Err(problem(
                "desktop_unavailable",
                "The desktop does not support the registered live protocol.",
                false,
            ));
        }
        self.language = StartupLanguage::read(&hello, language)?;
        if supports("inspect_logging") {
            if logging.allow_dump != supports("dump_logs") {
                return Err(problem(
                    "desktop_unavailable",
                    "The launcher and registration disagree about Dump All Logs permission.",
                    false,
                ));
            }
            self.logging = Some(logging);
        }
        self.capture_enabled = supports("capture_active_fit");
        self.temporary_skill_capture = supports("capture_temporary_skills");
        self.caracal_ammunition_capture = self.capture_enabled
            && self.temporary_skill_capture
            && supports("capture_caracal_ammunition");
        self.kestrel_heat_capture = self.capture_enabled
            && self.temporary_skill_capture
            && supports("capture_kestrel_heat");
        self.crystal_implant_capture = self.capture_enabled
            && self.temporary_skill_capture
            && supports("capture_crystal_implants");
        self.crystal_fit_order =
            self.crystal_implant_capture && supports("capture_crystal_fit_order");
        self.projected_targeting_capture = self.capture_enabled
            && self.temporary_skill_capture
            && supports("capture_projected_targeting");
        self.vexor_drone_capture = self.capture_enabled
            && self.temporary_skill_capture
            && supports("capture_vexor_drones");
        self.vexor_copy_presentation = supports("open_saved") && supports("present_vexor_copy");
        self.caracal_copy = supports("save_caracal_copy");
        self.caracal_defaults = self.caracal_copy
            && self.caracal_ammunition_capture
            && supports("open_saved")
            && supports("caracal_defaults");
        self.replace_enabled = supports("replace_active_fit");
        self.live_tab_inventory = supports("inspect_live_tabs");
        self.fit_selection_enabled = self.live_tab_inventory
            && supports("inspect_tab_selection")
            && supports("select_live_fit");
        self.kestrel_copy_selection = self.fit_selection_enabled && supports("select_kestrel_copy");
        self.kestrel_missile_cargo = self.kestrel_copy_selection
            && self.capture_enabled
            && self.temporary_skill_capture
            && supports("kestrel_missile_cargo");
        self.kestrel_cargo_presentation = self.kestrel_missile_cargo
            && supports("open_saved")
            && supports("present_kestrel_cargo_copy");
        self.restored_caracal_presentation = self.caracal_defaults
            && self.live_tab_inventory
            && supports("present_restored_caracal");
        self.restored_vexor_presentation = self.vexor_copy_presentation
            && self.vexor_drone_capture
            && self.live_tab_inventory
            && supports("present_restored_vexor");
        self.restored_kestrel_presentation =
            self.kestrel_cargo_presentation && supports("present_restored_kestrel_cargo");
        self.live_tab_notes = self.fit_selection_enabled && supports("inspect_tab_notes");
        self.live_tab_notes_label = self.live_tab_notes && supports("inspect_tab_notes_label");
        self.live_damage_patterns = self.fit_selection_enabled && supports("tab_damage_patterns");
        self.live_fit_history = supports("inspect_live_history");
        self.history_commands = self.live_fit_history && supports("inspect_history_commands");
        self.history_step_enabled =
            supports("step_replacement_history") && supports("inspect_history_targets");
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let status = self.exchange(
                json!({"method":"status"}),
                deadline.saturating_duration_since(Instant::now()),
                &CancellationToken::new(),
            )?;
            if status.get("ready") == Some(&json!(true))
                && status.get("save_enabled") == Some(&json!(true))
            {
                break;
            }
            if Instant::now() >= deadline {
                return Err(problem(
                    "desktop_unavailable",
                    "The desktop did not become ready.",
                    true,
                ));
            }
            thread::sleep(Duration::from_millis(50));
        }
        self.generation = confirm_live_generation(&self.profile, &self.generation)?;
        Ok(())
    }

    pub fn generation(&self) -> &str {
        &self.generation
    }
    pub fn profile(&self) -> &Path {
        &self.profile
    }
    pub fn game_db(&self) -> &Path {
        &self.game_db
    }

    pub(super) fn caracal_defaults(&self) -> bool {
        self.caracal_defaults
    }

    pub(super) fn caracal_copy(&self) -> bool {
        self.caracal_copy
    }

    pub(super) fn caracal_ammunition_capture(&self) -> bool {
        self.caracal_ammunition_capture
    }

    pub(super) fn kestrel_heat_capture(&self) -> bool {
        self.kestrel_heat_capture
    }

    pub(super) fn crystal_implant_capture(&self) -> bool {
        self.crystal_implant_capture
    }

    pub(super) fn projected_targeting_capture(&self) -> bool {
        self.projected_targeting_capture
    }

    pub(super) fn vexor_drone_capture(&self) -> bool {
        self.vexor_drone_capture
    }

    pub(super) fn vexor_copy_presentation(&self) -> bool {
        self.vexor_copy_presentation
    }

    pub(super) fn capture_enabled(&self) -> bool {
        self.capture_enabled
    }

    pub(super) fn temporary_skill_capture(&self) -> bool {
        self.temporary_skill_capture
    }
    pub(super) fn replace_enabled(&self) -> bool {
        self.replace_enabled
    }

    pub(super) fn live_tab_inventory(&self) -> bool {
        self.live_tab_inventory
    }
    pub(super) fn fit_selection_enabled(&self) -> bool {
        self.fit_selection_enabled
    }

    pub(super) fn kestrel_copy_selection(&self) -> bool {
        self.kestrel_copy_selection
    }

    pub(super) fn kestrel_missile_cargo(&self) -> bool {
        self.kestrel_missile_cargo
    }

    pub(super) fn kestrel_cargo_presentation(&self) -> bool {
        self.kestrel_cargo_presentation
    }

    pub(super) fn restored_caracal_presentation(&self) -> bool {
        self.restored_caracal_presentation
    }

    pub(super) fn restored_vexor_presentation(&self) -> bool {
        self.restored_vexor_presentation
    }

    pub(super) fn restored_kestrel_presentation(&self) -> bool {
        self.restored_kestrel_presentation
    }

    pub(super) fn live_damage_patterns(&self) -> bool {
        self.live_damage_patterns
    }

    pub(super) fn live_tab_notes(&self) -> bool {
        self.live_tab_notes
    }

    pub(super) fn live_tab_notes_label(&self) -> bool {
        self.live_tab_notes_label
    }

    pub(super) fn live_fit_history(&self) -> bool {
        self.live_fit_history
    }

    pub(super) fn history_commands(&self) -> bool {
        self.history_commands
    }

    pub(super) fn history_step_enabled(&self) -> bool {
        self.history_step_enabled
    }

    pub(super) fn step_history(
        &mut self,
        command: &super::HistoryStep,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<Value, Issue> {
        if !self.history_step_enabled {
            return Err(problem(
                "desktop_unavailable",
                "The registered launcher cannot step a Rufa replacement command.",
                false,
            ));
        }
        self.exchange(
            json!({"method": "step_replacement_history", "command": command}),
            timeout,
            cancellation,
        )
    }

    pub(super) fn inspect(
        &mut self,
        observation: DesktopObservation,
        include_damage_patterns: bool,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<Value, Issue> {
        let (available, name) = match observation {
            DesktopObservation::Tabs => (self.live_tab_inventory, "tab"),
            DesktopObservation::TabNotes => (self.live_tab_notes, "Notes"),
            DesktopObservation::TabNotesLabel => (self.live_tab_notes_label, "Notes label"),
            DesktopObservation::History => (self.live_fit_history, "history"),
            DesktopObservation::HistoryCommands => (self.history_commands, "command list"),
        };
        if !available {
            return Err(problem(
                "desktop_unavailable",
                format!("The registered launcher does not support live {name} inspection."),
                false,
            ));
        }
        let method = match observation {
            DesktopObservation::Tabs if self.fit_selection_enabled => "inspect_tab_selection",
            DesktopObservation::History if self.history_step_enabled => "inspect_history_targets",
            _ => observation.method(),
        };
        let mut request = json!({"method": method});
        if include_damage_patterns {
            if !self.live_damage_patterns {
                return Err(problem(
                    "desktop_unavailable",
                    "The registered launcher does not support live damage pattern inspection.",
                    false,
                ));
            }
            request["include_damage_patterns"] = Value::Bool(true);
        }
        self.exchange(request, timeout, cancellation)
    }

    pub(super) fn manage_logging(
        &mut self,
        dump: bool,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<Value, Issue> {
        let method = if dump { "dump_logs" } else { "inspect_logging" };
        self.exchange(json!({"method": method}), timeout, cancellation)
    }

    pub(super) fn select_fit(
        &mut self,
        fit_id: i64,
        token: &str,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<Value, Issue> {
        let mut request = json!({"method": "select_live_fit", "command": {
            "fit_id": fit_id, "operation_id": format!("live-selection-{token}")
        }});
        if self.kestrel_missile_cargo {
            request["include_kestrel_cargo"] = json!(true);
        }
        self.exchange(request, timeout, cancellation)
    }

    pub(super) fn replace(
        &mut self,
        command: &OfflineSaveCommand,
        expected: &str,
        base: &super::ReplacementBase,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<Value, Issue> {
        if !self.replace_enabled {
            return Err(problem(
                "desktop_unavailable",
                "The registered desktop does not support replacement.",
                false,
            ));
        }
        if command.profile_generation != self.generation {
            return Err(problem(
                "profile_changed",
                "The request targets another profile generation.",
                false,
            ));
        }
        self.exchange(json!({"method":"replace","command":command,"expected_effective_revision":expected,"captured":base}),timeout,cancellation)
    }

    pub(super) fn capture_active_fit(
        &mut self,
        projected_targeting: bool,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<Value, Issue> {
        if !self.capture_enabled {
            return Err(problem(
                "desktop_unavailable",
                "The registered launcher does not support effective fit capture.",
                false,
            ));
        }
        let mut request = json!({"method":"capture_active_fit"});
        if projected_targeting {
            if !self.projected_targeting_capture {
                return Err(problem(
                    "desktop_unavailable",
                    "The registered launcher does not support live projected targeting capture.",
                    false,
                ));
            }
            request["include_projected_targeting"] = json!(true);
            return self.exchange(request, timeout, cancellation);
        }
        if self.caracal_defaults {
            request["include_caracal_defaults"] = json!(true);
        }
        if self.vexor_drone_capture {
            request["include_vexor_drones"] = json!(true);
        }
        if self.kestrel_missile_cargo {
            request["include_kestrel_cargo"] = json!(true);
        }
        if self.kestrel_heat_capture {
            request["include_kestrel_heat"] = json!(true);
        }
        if self.crystal_implant_capture {
            request["include_crystal_implants"] = json!(true);
            if self.crystal_fit_order {
                request["include_crystal_fit_order"] = json!(true);
            }
        }
        self.exchange(request, timeout, cancellation)
    }

    /// A timeout after dispatch is outcome-unknown; retry the same command.
    pub fn save(
        &mut self,
        command: &OfflineSaveCommand,
        captured_source: &str,
        captured_pilot: &str,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<Value, Issue> {
        self.save_scoped(
            command,
            captured_source,
            captured_pilot,
            false,
            timeout,
            cancellation,
        )
    }

    pub(super) fn save_scoped(
        &mut self,
        command: &OfflineSaveCommand,
        captured_source: &str,
        captured_pilot: &str,
        caracal_defaults: bool,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<Value, Issue> {
        if command.profile_generation != self.generation {
            return Err(problem(
                "profile_changed",
                "The request targets another profile generation.",
                false,
            ));
        }
        let mut request = json!({"method":"save", "command":command, "open":command.open_after_save,
                             "captured_source_revision":captured_source, "captured_pilot_revision":captured_pilot});
        if caracal_defaults {
            request["caracal_defaults"] = json!(true);
        }
        self.exchange(request, timeout, cancellation)
    }

    pub(super) fn present(
        &mut self,
        receipt: &super::OfflineSaveReceipt,
        scope: super::profile_storage::managed_save::ReceiptScope,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<Value, Issue> {
        let mut request = json!({"method":"open_saved", "operation_id":receipt.operation_id});
        if scope.presents_kestrel_cargo() {
            request["kestrel_cargo_receipt"] = json!(receipt);
        } else if scope.restored_cruiser() {
            request["restored_fit_receipt"] = json!(receipt);
        }
        self.exchange(request, timeout, cancellation)
    }

    fn exchange(
        &mut self,
        mut request: Value,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<Value, Issue> {
        let deadline = Instant::now() + timeout;
        let read_only = match request.get("method").and_then(Value::as_str) {
            Some("inspect_logging") => Some((
                "Logging inspection was cancelled.",
                "The desktop did not finish logging inspection before the deadline.",
            )),
            Some("capture_active_fit") => Some((
                "Capture was cancelled.",
                "The desktop did not finish capture before the deadline.",
            )),
            Some("inspect_live_tabs" | "inspect_tab_selection") => Some((
                "Tab inspection was cancelled.",
                "The desktop did not finish tab inspection before the deadline.",
            )),
            Some("inspect_tab_notes" | "inspect_tab_notes_label") => Some((
                "Notes inspection was cancelled.",
                "The desktop did not finish Notes inspection before the deadline.",
            )),
            Some(
                "inspect_live_history" | "inspect_history_targets" | "inspect_history_commands",
            ) => Some((
                "History inspection was cancelled.",
                "The desktop did not finish history inspection before the deadline.",
            )),
            _ => None,
        };
        let reply_error = if read_only.is_some() {
            "desktop_unavailable"
        } else {
            "outcome_unknown"
        };
        let operation = request
            .get("command")
            .and_then(|value| value.get("operation_id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| problem("resource_limit", "Request IDs exhausted.", false))?;
        let id = self.next_id.to_string();
        request["version"] = json!(1);
        request["id"] = json!(id);
        let mut bytes = serde_json::to_vec(&request)
            .map_err(|e| problem("invalid_input", e.to_string(), false))?;
        bytes.push(b'\n');
        if bytes.len() > 4096 {
            return Err(problem(
                "resource_limit",
                "Live request exceeds 4096 bytes.",
                false,
            ));
        }
        if cancellation.is_cancelled() {
            return Err(problem("cancelled", "Cancelled before dispatch.", true));
        }
        if Instant::now() >= deadline {
            return Err(problem(
                "cancelled",
                "The dispatch deadline expired before sending.",
                true,
            ));
        }
        let queued_cancellation = cancellation.child_token();
        self.requests
            .try_send(Outgoing {
                bytes,
                cancellation: queued_cancellation.clone(),
            })
            .map_err(|e| match e {
                TrySendError::Full(_) => problem(
                    "desktop_busy",
                    "The desktop request queue is full; retry.",
                    true,
                ),
                TrySendError::Disconnected(_) => problem(
                    "desktop_unavailable",
                    "The desktop request pipe closed.",
                    true,
                ),
            })?;
        loop {
            let cancelled = cancellation.is_cancelled();
            if cancelled || Instant::now() >= deadline {
                // The writer rechecks this token immediately before writing.
                // Once an OS write has started, delivery is still unknown.
                queued_cancellation.cancel();
                if let Some(operation) = &operation {
                    let mut cancel = serde_json::to_vec(&json!({"version":1, "id":"cancel", "method":"cancel", "operation_id":operation})).unwrap_or_default();
                    cancel.push(b'\n');
                    let _ = self.requests.try_send(Outgoing {
                        bytes: cancel,
                        cancellation: CancellationToken::new(),
                    });
                }
                if let Some((cancelled_detail, timeout_detail)) = read_only {
                    return Err(problem(
                        if cancelled {
                            "cancelled"
                        } else {
                            "desktop_busy"
                        },
                        if cancelled {
                            cancelled_detail
                        } else {
                            timeout_detail
                        },
                        true,
                    ));
                }
                return Err(problem(
                    "outcome_unknown",
                    if cancelled {
                        "Cancelled after enqueue; retry the same operation to resolve its receipt."
                    } else {
                        "Desktop reply timed out after enqueue; retry the same operation to resolve its receipt."
                    },
                    true,
                ));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let line = match self
                .replies
                .recv_timeout(remaining.min(Duration::from_millis(50)))
            {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(problem(reply_error, "Desktop response pipe closed.", true));
                }
            }
            .map_err(|e| problem(reply_error, e, true))?;
            // A receive can complete just after the deadline or cancellation.
            // Route that race through the same token/control path as a timeout.
            if cancellation.is_cancelled() || Instant::now() >= deadline {
                continue;
            }
            let reply: Value = serde_json::from_slice(&line)
                .map_err(|_| problem(reply_error, "Invalid desktop reply.", true))?;
            if reply.get("version") != Some(&json!(1)) {
                return Err(problem(reply_error, "Incompatible desktop reply.", true));
            }
            if reply.get("id").and_then(Value::as_str) == Some(id.as_str()) {
                return Ok(reply);
            }
        }
    }
}

impl Drop for LiveClient {
    fn drop(&mut self) {
        if !self.established {
            let _ = self._child.kill();
            let _ = self._child.wait();
            return;
        }
        let close = self.exchange(
            json!({"method":"shutdown"}),
            Duration::from_secs(12),
            &CancellationToken::new(),
        );
        if close
            .as_ref()
            .ok()
            .and_then(|reply| reply.get("shutdown"))
            .and_then(Value::as_str)
            != Some("requested")
        {
            eprintln!(
                "The Pyfa desktop remains open and retains its profile lease; close it when its edits are safe."
            );
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match self._child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        eprintln!("The Pyfa desktop exited with {status} after shutdown.");
                    }
                    return;
                }
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
                _ => {
                    eprintln!(
                        "The Pyfa desktop did not finish closing and retains its profile lease."
                    );
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires RUFA_FIXTURE_PYTHON and a release executable and cdylib"]
    fn installed_native_adapter_keeps_the_desktop_lease_and_sqlite_reservation() {
        use crate::preview::profile_storage::managed_backup::provision_test_root;

        let python = std::env::var_os("RUFA_FIXTURE_PYTHON").expect("fixture Python");
        let product = Path::new(env!("CARGO_MANIFEST_DIR"));
        for mode in ["delete", "wal"] {
            let root = std::env::temp_dir().join(format!("rufa-adapter-{}", uuid::Uuid::new_v4()));
            provision_test_root(&root).unwrap();
            for child in ["profile", "backup", "install"] {
                provision_test_root(&root.join(child)).unwrap();
            }
            let output = Command::new(&python)
                .current_dir(product)
                .args(["-I", "-B", "tools/test_launcher.py"])
                .env("RUFA_ADAPTER_TEST_ROOT", &root)
                .env("RUFA_ADAPTER_TEST_JOURNAL", mode)
                .output()
                .unwrap();
            std::fs::remove_dir_all(root).unwrap();
            assert!(output.status.success(), "{mode}: {output:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_the_registered_interpreter_may_be_a_virtualenv_link() {
        use std::fs;
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

        let dir = std::env::temp_dir().join(format!("rufa-install-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let python = dir.join("base-python");
        let link = dir.join("python");
        fs::write(&python, "python").unwrap();
        fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).unwrap();
        symlink(&python, &link).unwrap();
        let interpreter = hold_runtime(&link).unwrap();
        let root = hold(&dir, None).unwrap();
        assert!(hold(&link, Some(&root)).is_err());
        assert!(hold(&python, Some(&root)).is_err());
        fs::set_permissions(&python, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(hold_runtime(&link).is_err());
        fs::set_permissions(&python, fs::Permissions::from_mode(0o700)).unwrap();
        let held = hold(&python, Some(&root)).unwrap();
        fs::rename(&python, dir.join("old")).unwrap();
        fs::write(&python, "other").unwrap();
        assert!(check_runtime(&link, &interpreter).is_err());
        assert!(crate::unix_files::verify(&python, &held).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn startup_override_needs_confirmation_and_missing_catalog_cannot_claim_translation() {
        assert!(valid_locale("xx_YY"));
        for invalid in [
            "ja",
            "JA_JP",
            "ja_jp",
            "ja-JP",
            "ja_JP --debug",
            "ja_JP\n",
            "éé_JP",
            "",
        ] {
            assert!(!valid_locale(invalid));
        }
        assert!(StartupLanguage::read(&json!({}), None).unwrap().is_none());
        assert!(StartupLanguage::read(&json!({}), Some("ja_JP")).is_err());
        for ui in [
            "en_US", "es_ES", "fr_FR", "it_IT", "ja_JP", "ko_KR", "ru_RU", "tr_TR", "zh_CN",
        ] {
            assert!(valid_locale(ui));
            for data in ["en", "fr", "ja", "ko", "ru", "zh", "es"] {
                for loaded in [false, true] {
                    for override_ in [None, Some(ui)] {
                        for effective in [ui, "en_US"] {
                            let hello = json!({"startup_language": {
                                "ui_override":override_, "wx_locale":ui, "catalog_loaded":loaded,
                                "ui_locale":effective, "game_data_language":data
                            }});
                            let accepted = data != "es" && (loaded || effective == "en_US");
                            let observed = StartupLanguage::read(&hello, override_);
                            assert_eq!(observed.is_ok(), accepted, "{hello}");
                            if accepted {
                                assert_eq!(
                                    json!(observed.unwrap().unwrap()),
                                    hello["startup_language"]
                                );
                            }
                            let other = if override_.is_some() { None } else { Some(ui) };
                            assert!(StartupLanguage::read(&hello, other).is_err(), "{hello}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn logging_registration_requires_explicit_permission_and_cannot_inject_startup_flags() {
        for input in [
            r#"{"allow_dump":1}"#,
            r#"{"debug":"true"}"#,
            r#"{"allow_dump":true,"dump_path":"example.log"}"#,
        ] {
            assert!(serde_json::from_str::<LoggingOptions>(input).is_err());
        }
        let mut options: LoggingOptions = serde_json::from_str("{}").unwrap();
        assert!(!options.debug && !options.allow_dump);
        for name in ["critical", "error", "warning", "info", "debug", "verbose"] {
            for mask in 0..1 << name.len() {
                options.level = name
                    .chars()
                    .enumerate()
                    .map(|(i, c)| {
                        if mask & (1 << i) == 0 {
                            c
                        } else {
                            c.to_ascii_uppercase()
                        }
                    })
                    .collect();
                options.normalize().unwrap();
                assert_eq!(
                    options.level,
                    if name == "verbose" { "error" } else { name }
                );
                assert!(!options.debug && !options.allow_dump);
            }
            for offset in 0..=name.len() {
                for suffix in ["--debug", " ", "\n", "=", "0", "\0", "\u{00e9}"] {
                    options.level = name.into();
                    options.level.insert_str(offset, suffix);
                    assert!(options.normalize().is_err());
                }
            }
        }
        for n in 0..=40 {
            options.level = "a".repeat(n);
            assert_eq!(options.normalize().is_ok(), (1..=32).contains(&n));
        }
    }

    #[test]
    #[ignore = "requires RUFA_FIXTURE_PYTHON for the delayed writer regression"]
    fn timed_out_queued_request_is_not_written_later() {
        let mut client = test_desktop("import time; time.sleep(30)", Path::new("."));
        for (method, issue) in [
            ("save", "outcome_unknown"),
            ("replace_active_fit", "outcome_unknown"),
            ("select_live_fit", "outcome_unknown"),
            ("step_replacement_history", "outcome_unknown"),
            ("inspect_logging", "desktop_busy"),
            ("inspect_tab_notes_label", "desktop_busy"),
            ("capture_active_fit", "desktop_busy"),
        ] {
            // Hold the one-slot queue until the caller receives its timeout.
            // Then let the production writer drain the expired request.
            let (requests, queued) = mpsc::sync_channel(1);
            let (failures, _replies) = mpsc::sync_channel(2);
            let original = std::mem::replace(&mut client.requests, requests);
            let error = client
                .exchange(
                    json!({"method":method, "command":{"operation_id":"queued"}}),
                    Duration::from_millis(20),
                    &CancellationToken::new(),
                )
                .unwrap_err();
            assert_eq!(error.code, issue, "{method}");
            let blocked = std::mem::replace(&mut client.requests, original);
            drop(blocked);
            let mut written = Vec::new();
            pump_requests(&mut written, queued, failures);
            assert!(written.is_empty(), "a timed-out {method} was written");
        }
    }

    fn test_desktop(script: &str, profile: &Path) -> LiveClient {
        let python = std::env::var_os("RUFA_FIXTURE_PYTHON").expect("fixture Python");
        let child = Command::new(python)
            .args(["-I", "-u", "-c", script])
            .arg(profile)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        LiveClient::from_pipes(
            child,
            Vec::new(),
            "stale".into(),
            profile.to_owned(),
            PathBuf::new(),
        )
        .unwrap()
    }

    #[test]
    #[ignore = "requires RUFA_FIXTURE_PYTHON for the pending desktop regression"]
    fn rejected_generation_cannot_force_close_a_desktop_with_pending_edits() {
        for (hello, language, code) in [
            (
                json!({"protocol":1,"capabilities":["save"]}),
                None,
                "profile_changed",
            ),
            (
                json!({"protocol":1,"capabilities":["save"]}),
                Some("ja_JP"),
                "desktop_unavailable",
            ),
            (
                json!({"protocol":2,"capabilities":["save"]}),
                None,
                "desktop_unavailable",
            ),
            (
                json!({"protocol":1,"capabilities":["inspect_live_tabs"]}),
                None,
                "desktop_unavailable",
            ),
            (
                json!({"protocol":1,"capabilities":["save","inspect_logging","dump_logs"]}),
                None,
                "desktop_unavailable",
            ),
        ] {
            check_preserved(hello, language, code);
        }
    }

    fn check_preserved(hello: Value, language: Option<&str>, code: &str) {
        let root = std::env::temp_dir().join(format!("rufa-pending-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        rusqlite::Connection::open(root.join("saveddata.db"))
            .unwrap()
            .pragma_update(None, "user_version", 51)
            .unwrap();
        let script = r#"import json,sys,pathlib
replies = {"hello": json.loads((pathlib.Path(sys.argv[1]) / "hello").read_bytes()),
           "status": {"ready": True, "save_enabled": True},
           "shutdown": {"error": {"code": "desktop_busy", "message": "The desktop has pending edits."}}}
seen = []
for line in sys.stdin.buffer:
    request = json.loads(line)
    method = request["method"]
    seen.append(method)
    print(json.dumps({"version": 1, "id": request["id"], **replies[method]}), flush=True)
if seen in (["hello", "status", "shutdown"], ["hello", "shutdown"]):
    (pathlib.Path(sys.argv[1]) / "pending").mkdir()
"#;
        std::fs::write(root.join("hello"), hello.to_string()).unwrap();
        let mut client = test_desktop(script, &root);
        let issue = client
            .handshake(language, LoggingOptions::default())
            .unwrap_err();
        assert_eq!(issue.code, code, "{hello}");
        drop(client);
        let deadline = Instant::now() + Duration::from_secs(3);
        let pending = root.join("pending");
        while !pending.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let preserved = pending.is_dir();
        std::fs::remove_dir_all(root).unwrap();
        assert!(
            preserved,
            "Pyfa was terminated before it could preserve its pending edits"
        );
    }

    #[test]
    #[ignore = "requires RUFA_FIXTURE_PYTHON for the bounded pipe delay regression"]
    fn late_reply_does_not_satisfy_the_next_request() {
        // Release delayed replies only after the next inspection arrives. No
        // wall-clock assumption about how long the desktop takes to run a command.
        let script = r#"import json,sys
late = []
for line in sys.stdin.buffer:
    request = json.loads(line)
    reply = {'version':1, 'id':request['id'], 'echo':request['id']}
    if request['method'] != 'inspect_live_tabs':
        late.append(reply)
        continue
    for item in reversed(late):
        print(json.dumps(item), flush=True)
    late.clear()
    print(json.dumps(reply),flush=True)
"#;
        let mut client = test_desktop(script, Path::new("."));
        client.live_tab_inventory = true;
        client.live_fit_history = true;
        for start in [0, 8, 98, 998, u64::MAX - 4] {
            client.next_id = start;
            let error = client
                .exchange(
                    json!({"method":"status"}),
                    Duration::from_millis(20),
                    &CancellationToken::new(),
                )
                .unwrap_err();
            assert_eq!(error.code, "outcome_unknown");
            let inspect = |client: &mut LiveClient| {
                client
                    .inspect(
                        DesktopObservation::Tabs,
                        false,
                        Duration::from_secs(3),
                        &CancellationToken::new(),
                    )
                    .unwrap()
            };
            assert_eq!(inspect(&mut client)["echo"], (start + 2).to_string());
            let cancellation = CancellationToken::new();
            let cancel = cancellation.clone();
            let canceller = thread::spawn(move || {
                thread::sleep(Duration::from_millis(20));
                cancel.cancel();
            });
            let error = client
                .inspect(
                    DesktopObservation::History,
                    false,
                    Duration::from_secs(3),
                    &cancellation,
                )
                .unwrap_err();
            canceller.join().unwrap();
            assert_eq!(error.code, "cancelled");
            assert_eq!(inspect(&mut client)["echo"], (start + 4).to_string());
        }
        let issue = client
            .exchange(
                json!({"method":"status"}),
                Duration::from_secs(1),
                &CancellationToken::new(),
            )
            .unwrap_err();
        assert_eq!(issue.code, "resource_limit");
    }

    #[test]
    #[ignore = "requires RUFA_FIXTURE_PYTHON for the wedged pipe regression"]
    fn wedged_writer_is_bounded_and_cancellation_after_enqueue_is_unknown() {
        let mut client = test_desktop("import time; time.sleep(30)", Path::new("."));
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        for method in ["status", "save", "inspect_live_history", "inspect_logging"] {
            for size in [0, 1, 99, 1024, 3900, 4096, 8096] {
                let issue = client
                    .exchange(
                        json!({"method":method, "padding":"x".repeat(size)}),
                        Duration::from_secs(1),
                        &cancelled,
                    )
                    .unwrap_err();
                assert_eq!(
                    issue.code,
                    if size >= 4096 {
                        "resource_limit"
                    } else {
                        "cancelled"
                    }
                );
            }
        }
        let token = CancellationToken::new();
        let cancel = token.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            cancel.cancel();
        });
        let started = Instant::now();
        let issue = client
            .exchange(
                json!({"method":"status", "padding":"x".repeat(3900)}),
                Duration::from_secs(2),
                &token,
            )
            .unwrap_err();
        assert_eq!(issue.code, "outcome_unknown");
        assert!(started.elapsed() < Duration::from_secs(1));
        let mut saw_full = false;
        for i in 0..128 {
            let started = Instant::now();
            let issue = client
                .exchange(
                    json!({"method":"status", "padding":"x".repeat(3900 - 97 * (i % 8))}),
                    Duration::from_millis(50),
                    &CancellationToken::new(),
                )
                .unwrap_err();
            assert!(started.elapsed() < Duration::from_secs(1));
            assert!(matches!(issue.code, "outcome_unknown" | "desktop_busy"));
            if issue.code == "desktop_busy" {
                saw_full = true;
                break;
            }
        }
        assert!(saw_full, "the bounded request queue never filled");
    }
}
