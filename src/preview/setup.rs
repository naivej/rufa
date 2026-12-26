//! Operator-only setup. Never launch a desktop, open a writer or edit an MCP client.
use super::{
    Issue, live_client,
    profile_storage::{managed_backup::ManagedBackup, managed_save},
};
use serde_json::json;
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

mod child;
mod files;
mod live;
mod runtime;

const COMMON: &str = "[--profile PATH] [--backup PATH] [--eve-db PATH] [--json]";
const LEASE: &str = "rufa-profile.lease";

pub fn game_candidates(dir: &Path) -> [PathBuf; 4] {
    [
        dir.join("eve.db"),
        dir.join("app").join("eve.db"),
        dir.parent().unwrap_or(dir).join("Resources").join("eve.db"),
        dir.join("Contents").join("Resources").join("eve.db"),
    ]
}

pub fn profile_candidates(exe: Option<&Path>, home: Option<&Path>) -> Vec<(PathBuf, &'static str)> {
    let mut candidates = Vec::new();
    if let Some(dir) = exe.filter(|p| p.is_absolute()) {
        candidates.extend([
            (dir.join("saveddata"), "portable"),
            (dir.join("app").join("saveddata"), "portable"),
        ]);
    }
    if let Some(dir) = home.filter(|p| p.is_absolute()) {
        candidates.push((dir.join(".pyfa"), "default"));
    }
    candidates
}

#[derive(Debug)]
struct Error {
    code: &'static str,
    detail: String,
}
type Result<T> = std::result::Result<T, Error>;

fn error(code: &'static str, message: impl Into<String>) -> Error {
    Error {
        code,
        detail: message.into(),
    }
}

impl From<Issue> for Error {
    fn from(issue: Issue) -> Self {
        error(issue.code, issue.detail)
    }
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        error("setup_io", e.to_string())
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        error("invalid_setup_state", e.to_string())
    }
}

#[derive(Default)]
struct Options {
    profile: Option<PathBuf>,
    backup: Option<PathBuf>,
    game: Option<PathBuf>,
    install: Option<PathBuf>,
    python: Option<PathBuf>,
    source: Option<PathBuf>,
    locale: Option<String>,
    wx_source: bool,
    refresh: bool,
}

fn parse(live: bool, args: &[OsString]) -> Result<Options> {
    let mut options = Options::default();
    let mut seen = std::collections::HashSet::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let flag = arg
            .to_str()
            .ok_or_else(|| error("usage", "Use UTF-8 arguments."))?;
        if !seen.insert(flag) {
            return Err(error("usage", format!("Duplicate option {flag}")));
        }
        let mut value = || {
            it.next()
                .and_then(|v| v.to_str())
                .filter(|v| !v.starts_with("--") && !v.is_empty())
                .ok_or_else(|| error("usage", format!("Supply a value for {flag}.")))
        };
        let slot = match flag {
            "--json" => continue,
            "--refresh" if live => {
                options.refresh = true;
                continue;
            }
            "--wx-source" if live && cfg!(target_os = "linux") => {
                options.wx_source = true;
                continue;
            }
            "--locale" if live => {
                let locale = value()?;
                if !live_client::valid_locale(locale) {
                    return Err(error("usage", "Use --locale xx_YY, for example ja_JP."));
                }
                options.locale = Some(locale.to_owned());
                continue;
            }
            "--profile" => &mut options.profile,
            "--backup" => &mut options.backup,
            "--eve-db" => &mut options.game,
            "--install" if live => &mut options.install,
            "--python" if live => &mut options.python,
            "--pyfa-source" if live => &mut options.source,
            _ => {
                return Err(error(
                    "usage",
                    format!("Unknown or unsupported option {flag}."),
                ));
            }
        };
        let path = PathBuf::from(value()?);
        if !path.is_absolute() {
            return Err(error("usage", format!("Use an absolute path for {flag}.")));
        }
        *slot = Some(path);
    }
    if options.refresh
        && seen
            .iter()
            .any(|v| !matches!(*v, "--install" | "--refresh" | "--json"))
    {
        return Err(error(
            "usage",
            "--refresh accepts only --install and --json.",
        ));
    }
    Ok(options)
}

fn variable(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}
fn home() -> Option<PathBuf> {
    variable(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
}

fn storage(name: &str) -> Result<PathBuf> {
    #[cfg(windows)]
    let root = variable("LOCALAPPDATA").map(|p| p.join("Rufa"));
    #[cfg(target_os = "macos")]
    let root = home().map(|p| p.join("Library/Application Support/Rufa"));
    #[cfg(target_os = "linux")]
    let root = variable("XDG_DATA_HOME")
        .or_else(|| home().map(|p| p.join(".local/share")))
        .map(|p| p.join("rufa"));
    root.filter(|p| p.is_absolute())
        .map(|p| p.join(name))
        .ok_or_else(|| {
            error(
                "missing_storage",
                "Supply an absolute --backup or --install directory.",
            )
        })
}

#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Paths {
    profile: PathBuf,
    backup: PathBuf,
    game: PathBuf,
}

impl Paths {
    fn discover(opts: &Options, dir: &Path) -> Result<Self> {
        let profile = match &opts.profile {
            Some(p) => p.clone(),
            None => profile_candidates(Some(dir), home().as_deref())
                .into_iter()
                .map(|(p, _)| p)
                .find(|p| files::present(&p.join("saveddata.db")))
                .ok_or_else(|| {
                    error(
                        "profile_not_detected",
                        "Supply --profile PATH containing saveddata.db.",
                    )
                })?,
        };
        let game = match &opts.game {
            Some(p) => p.clone(),
            None => game_candidates(dir)
                .into_iter()
                .find(|p| files::present(p))
                .ok_or_else(|| {
                    error("game_not_detected", "Supply --eve-db PATH for pinned Pyfa.")
                })?,
        };
        let backup = opts.backup.clone().map_or_else(|| storage("backups"), Ok)?;
        Ok(Self {
            profile,
            backup,
            game,
        })
    }

    fn validate(&self, live: bool, install: Option<&Path>) -> Result<String> {
        for path in [&self.profile, &self.backup, &self.game] {
            files::check_path(path)?;
        }
        files::check_path(&self.profile.join("saveddata.db"))?;
        files::separate(&self.profile, &self.backup)?;
        let stock = self
            .game
            .parent()
            .ok_or_else(|| error("invalid_game_data", "Use an eve.db file."))?;
        let stock = if stock.file_name().is_some_and(|s| s == "app") {
            stock.parent().unwrap_or(stock)
        } else {
            stock
        };
        files::separate(stock, &self.backup)?;
        if let Some(base) = install {
            files::separate(stock, base)?;
            files::separate(&self.profile, base)?;
            files::separate(&self.backup, base)?;
        }
        #[cfg(unix)]
        crate::unix_files::directory(&self.profile)?;
        files::same_volume(&self.profile, &self.backup)?;
        let generation = managed_save::inspect_profile_generation(&self.profile)?;
        if !live && generation != managed_save::inspect_profile_identity(&self.profile)? {
            return Err(error(
                "unsupported_profile_schema",
                "Offline saves require schema 51. Use managed live startup to upgrade schema 50.",
            ));
        }
        Ok(generation)
    }

    fn preflight(&self, ctx: &mut Context, live: bool, install: Option<&Path>) -> Result<String> {
        ctx.step = "profile";
        let generation = self.validate(live, install)?;
        if files::present(&self.profile.join(LEASE)) {
            let file = self.lease()?;
            file.unlock()?;
            ctx.lease = Some(same_file::Handle::from_file(file)?);
        }
        ctx.step = "game_data";
        crate::catalog::with_verified(&self.game, |_| Ok(())).map_err(|e| {
            error(
                "invalid_game_data",
                format!("{e}. Supply a matching --eve-db."),
            )
        })?;
        ctx.step = "backup";
        files::private_dir(&self.backup, ctx)?;
        Ok(generation)
    }

    fn lease(&self) -> Result<fs::File> {
        files::check_path(&self.profile.join(LEASE))?;
        let file = managed_save::acquire_lease(&self.profile)?;
        files::single_link(&file)?;
        if file.metadata()?.len() != 1 || !files::lease_zero(&file)? {
            return Err(error(
                "invalid_lease",
                "Expected an existing single NUL byte in rufa-profile.lease. The file was left intact.",
            ));
        }
        Ok(file)
    }
    fn finalize(
        &self,
        ctx: &mut Context,
        install: Option<&Path>,
        generation: &str,
    ) -> Result<fs::File> {
        ctx.step = "lease";
        if generation != self.validate(install.is_some(), install)? {
            return Err(error("profile_changed", "Profile changed during setup."));
        }
        ManagedBackup::validate_root(&self.backup)?;
        let path = self.profile.join(LEASE);
        if ctx.lease.is_none() {
            match files::create(&path, false) {
                Ok(mut file) => {
                    ctx.created.push(path);
                    file.write_all(&[0])?;
                    file.sync_all()?;
                    files::sync_dir(&self.profile)?;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        let held = self.lease()?;
        let current = same_file::Handle::from_file(held.try_clone()?)?;
        if ctx
            .lease
            .as_ref()
            .is_some_and(|previous| previous != &current)
        {
            return Err(error(
                "lease_changed",
                "Profile lease changed during setup.",
            ));
        }
        if generation != self.validate(install.is_some(), install)? {
            return Err(error(
                "profile_changed",
                "Profile changed while acquiring lease.",
            ));
        }
        Ok(held)
    }
}

struct Context {
    lease: Option<same_file::Handle>,
    step: &'static str,
    created: Vec<PathBuf>,
    warnings: Vec<String>,
}
struct Entry {
    paths: Paths,
    command: PathBuf,
    registration: Option<(PathBuf, String)>,
}

fn prepare(ctx: &mut Context, live: bool, options: &Options) -> Result<Entry> {
    let exe = env::current_exe()?;
    let dir = exe
        .parent()
        .ok_or_else(|| error("missing_release", "Cannot locate Rufa directory."))?;
    if live {
        return live::prepare(ctx, options, &exe);
    }
    let paths = Paths::discover(options, dir)?;
    let generation = paths.preflight(ctx, false, None)?;
    let _held = paths.finalize(ctx, None, &generation)?;
    Ok(Entry {
        paths,
        command: exe,
        registration: None,
    })
}

fn help(live: bool) {
    if live {
        println!(
            "rufa setup-live {COMMON} [--install PATH] [--python PATH] [--pyfa-source PATH] [--locale xx_YY] [--wx-source]\nrufa setup-live --refresh [--install PATH] [--json]\nUse one trusted extracted release and CPython 3.12–3.14. Downloads verified Pyfa and packages. --wx-source is Linux only. Refresh reuses the existing private runtime offline."
        );
    } else {
        println!(
            "rufa setup-offline {COMMON}\nPrepare a schema 51 profile and private backup directory without network access."
        );
    }
    println!(
        "Close ordinary Pyfa. Use absolute paths. Paste the printed server entry into the MCP client and restart it. --json adds structured status and diagnostics."
    );
}

pub fn run(command: &str, args: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<_> = args.collect();
    let live = command == "setup-live";
    if matches!(args.as_slice(),[a] if a=="-h"||a=="--help") {
        help(live);
        return ExitCode::SUCCESS;
    }
    let machine = args.iter().any(|v| v == "--json");
    let mut ctx = Context {
        lease: None,
        step: "arguments",
        created: Vec::new(),
        warnings: Vec::new(),
    };
    let result = parse(live, &args).and_then(|opts| {
        eprintln!("Keep ordinary Pyfa closed during setup and managed use.");
        ctx.step = "discovery";
        prepare(&mut ctx, live, &opts)
    });
    match result {
        Ok(Entry {
            paths,
            command,
            registration,
        }) => {
            let mut args = vec![json!("mcp"), json!("--eve-db"), json!(paths.game)];
            match registration {
                Some((path, digest)) => args.extend([
                    json!("--live-registration"),
                    json!(path),
                    json!("--registration-sha256"),
                    json!(digest),
                ]),
                None => args.extend([
                    json!("--offline-profile"),
                    json!(paths.profile),
                    json!("--offline-backup"),
                    json!(paths.backup),
                ]),
            }
            let mut output = if machine {
                json!({
                    "version": 1, "ok": true,
                    "mode": if live { "managed_live" } else { "managed_offline" },
                    "profile": paths.profile, "backup": paths.backup, "warnings": ctx.warnings,
                })
            } else {
                json!({})
            };
            output["mcpServers"] = json!({"rufa": {"command": command, "args": args}});
            for warning in ctx.warnings {
                eprintln!("{warning}");
            }
            eprintln!("Paste the rufa server entry into your MCP client and restart it.");
            if writeln!(io::stdout().lock(), "{output}").is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            let next = match ctx.step {
                "arguments" => "Check --help and supply absolute paths.",
                "profile" | "lease" => {
                    "Close Pyfa and verify --profile and its lease before retrying."
                }
                "backup" => "Use a private --backup on the profile's local drive.",
                "game_data" => "Supply the pinned --eve-db file.",
                _ => {
                    "Check the reported input and retry. Use a fresh --install for changed or untrusted installations."
                }
            };
            if machine {
                println!(
                    "{}",
                    json!({"version":1,"ok":false,"step":ctx.step,"code":e.code,"message":e.detail,"created":ctx.created,"next_action":next})
                );
            } else {
                eprintln!("{} ({}): {} {next}", ctx.step, e.code, e.detail);
                for path in ctx.created {
                    eprintln!("Retained {}", path.display());
                }
            }
            ExitCode::from(if e.code == "usage" { 2 } else { 1 })
        }
    }
}
