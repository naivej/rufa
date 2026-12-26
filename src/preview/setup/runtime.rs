//! Provision only the compiled Pyfa pin. Neither project nor installer configuration
//! is read from a caller's source directory.
use super::{Context, Options, Result, child, error, files, live_client};
use crate::{PYFA_BUILD, catalog::SOURCE_ZIP_SHA256};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const INPUTS: &[u8] = include_bytes!("../../../pyfa_adapter/runtime.json");
pub(super) const LAUNCHER: &[u8] = include_bytes!("../../../pyfa_adapter/launcher.py");
pub(super) fn pin() -> String {
    format!("{:x}", Sha256::digest(INPUTS))
}

#[derive(Deserialize)]
struct Inputs {
    commit: String,
    tree: String,
    catalogs: BTreeMap<String, String>,
    requirements: Vec<String>,
    wx: String,
    linux: BTreeMap<String, String>,
    sdist: String,
    build: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Python {
    pub base: PathBuf,
    pub abi: String,
    pub sha256: String,
}

pub(super) fn interpreter(root: &Path) -> PathBuf {
    root.join(if cfg!(windows) {
        "venv/Scripts/python.exe"
    } else {
        "venv/bin/python"
    })
}

// Bind the interpreter to the venv before executing anything during reuse.
// uv records home on Windows, while Unix launchers normally link to the base.
pub(super) fn verify_base(root: &Path, python: &Python) -> Result<()> {
    let path = &python.base;
    let invalid = || {
        error(
            "setup_changed",
            "The registered base Python no longer matches the private venv.",
        )
    };
    if executable(path)? != *path {
        return Err(invalid());
    }
    let data = files::read(&root.join("venv/pyvenv.cfg"), 16384)?;
    let cfg = std::str::from_utf8(&data).map_err(|_| invalid())?;
    let home = cfg
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "home")
        .map(|(_, value)| Path::new(value.trim()))
        .ok_or_else(invalid)?;
    if !home.is_absolute()
        || home.canonicalize()? != path.parent().ok_or_else(invalid)?.canonicalize()?
    {
        return Err(invalid());
    }
    #[cfg(windows)]
    if !path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("python.exe"))
    {
        return Err(invalid());
    }
    #[cfg(unix)]
    if interpreter(root).canonicalize()? != *path {
        return Err(invalid());
    }
    Ok(())
}

fn helper(base: &Path, launcher: &Path, action: &str) -> Command {
    let mut cmd = child::command(base, launcher.parent().unwrap());
    cmd.args(["-I", "-B"]);
    if action != "--check-runtime" {
        cmd.arg("-S");
    }
    cmd.arg(launcher).arg(action);
    cmd
}

pub(super) fn executable(path: &Path) -> Result<PathBuf> {
    #[cfg(unix)]
    let path = &path.canonicalize()?;
    files::check_path(path)?;
    files::regular(path)?;
    drop(live_client::hold_runtime(path)?);
    Ok(path.to_owned())
}

pub(super) fn probe(path: &Path, launcher: &Path) -> Result<Python> {
    let base = executable(path)?;
    let mut held = live_client::hold_runtime(&base)?;
    let abi = child::run(&mut helper(&base, launcher, "--probe-python"), 15)?;
    if !matches!(abi.as_str(), "cp312" | "cp313" | "cp314") {
        return Err(error(
            "incompatible_python",
            "Use release CPython 3.12–3.14.",
        ));
    }
    Ok(Python {
        base,
        abi,
        sha256: live_client::hash(&mut held)?,
    })
}

// Auto-discovery may skip an unavailable or incompatible interpreter.
// A cancellation belongs to the entire setup command, including discovery.
fn candidate<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.code == "cancelled" => Err(err),
        Err(_) => Ok(None),
    }
}

fn select(explicit: Option<&Path>, uv: Option<&Path>, launcher: &Path) -> Result<Python> {
    if let Some(path) = explicit {
        return probe(path, launcher);
    }
    if let Some(uv) = uv {
        let mut find = child::command(uv, launcher.parent().unwrap());
        find.args([
            "python",
            "find",
            "--no-config",
            "--offline",
            "--no-python-downloads",
            "--system",
            ">=3.12,<3.15",
        ]);
        if let Some(path) = candidate(child::run(&mut find, 15))?
            && Path::new(&path).is_absolute()
            && let Some(python) = candidate(probe(Path::new(&path), launcher))?
        {
            return Ok(python);
        }
    }
    for path in child::programs("python3")
        .into_iter()
        .chain(child::programs("python"))
    {
        if let Some(python) = candidate(probe(&path, launcher))? {
            return Ok(python);
        }
    }
    Err(error(
        "missing_python",
        "Install standard 64-bit CPython 3.12–3.14 or specify --python PATH. Windows Store aliases cannot be used.",
    ))
}

pub(super) fn check_native(python: &Python, launcher: &Path) -> Result<()> {
    child::run(&mut helper(&python.base, launcher, "--check-native"), 30).map(drop)
}

fn download(path: &Path) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let url = format!(
        "https://codeload.github.com/pyfa-org/Pyfa/zip/{}",
        PYFA_BUILD.pyfa_commit
    );
    let network = |e: reqwest::Error| {
        error(
            "source_download",
            format!(
                "Could not download pinned Pyfa: {e}. Supply --pyfa-source PATH to use a clean local copy."
            ),
        )
    };
    rt.block_on(async {
        let client = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(180))
            .user_agent(concat!("rufa/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(network)?;
        let mut response = client
            .get(url)
            .send()
            .await
            .map_err(network)?
            .error_for_status()
            .map_err(network)?;
        let mut out = files::create(path, false)?;
        let mut digest = Sha256::new();
        let mut size = 0;
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            size += chunk.len();
            if size > 64 * 1024 * 1024 {
                return Err(error("source_size", "Pyfa archive exceeds 64 MiB."));
            }
            digest.update(&chunk);
            out.write_all(&chunk)?;
        }
        if format!("{:x}", digest.finalize()) != SOURCE_ZIP_SHA256 {
            return Err(error("source_hash", "Pinned Pyfa ZIP digest mismatch."));
        }
        Ok(())
    })
}

struct Installer<'a> {
    uv: Option<&'a Path>,
    root: &'a Path,
}
impl Installer<'_> {
    fn venv(&self, base: &Path) -> Result<()> {
        let mut cmd = if let Some(uv) = self.uv {
            let mut cmd = child::command(uv, self.root);
            cmd.args([
                "venv",
                "--no-config",
                "--no-project",
                "--no-python-downloads",
                "--python",
            ])
            .arg(base);
            cmd
        } else {
            let mut cmd = child::command(base, self.root);
            cmd.args(["-I", "-B", "-m", "venv"]);
            cmd
        };
        child::run(cmd.arg(self.root.join("venv")), 120)?;
        Ok(())
    }

    fn install(&self, requirements: &[String], build: bool) -> Result<()> {
        let path = self
            .root
            .join(if build { "wx-source.txt" } else { "wheels.txt" });
        files::write(&path, requirements.join("\n").as_bytes())?;
        let python = interpreter(self.root);
        let mut cmd = if let Some(uv) = self.uv {
            let mut cmd = child::command(uv, self.root);
            cmd.args([
                "pip",
                "install",
                "--no-config",
                "--no-python-downloads",
                "--link-mode",
                "copy",
                "--python",
            ])
            .arg(&python);
            cmd
        } else {
            let mut cmd = child::command(&python, self.root);
            cmd.args([
                "-I",
                "-B",
                "-m",
                "pip",
                "--isolated",
                "--disable-pip-version-check",
                "install",
                "--no-input",
                "--no-compile",
            ]);
            cmd
        };
        cmd.args(["--require-hashes", "--no-deps"]);
        if build {
            cmd.args([
                "--no-build-isolation",
                "--no-index",
                "--no-binary",
                "wxpython",
            ]);
        } else {
            cmd.args([
                "--only-binary",
                ":all:",
                "--index-url",
                "https://pypi.org/simple",
            ]);
        }
        child::run(cmd.arg("-r").arg(path), if build { 5400 } else { 900 })?;
        Ok(())
    }
}

pub(super) fn provision(
    ctx: &mut Context,
    opts: &Options,
    root: &Path,
    launcher: &Path,
    game: &Path,
) -> Result<Python> {
    let inputs: Inputs = serde_json::from_slice(INPUTS)?;
    if inputs.commit != PYFA_BUILD.pyfa_commit {
        return Err(error(
            "stale_runtime",
            "Regenerate the managed runtime inputs.",
        ));
    }
    ctx.step = "python";
    let uv = child::programs("uv")
        .iter()
        .find_map(|p| executable(p).ok());
    let python = select(opts.python.as_deref(), uv.as_deref(), launcher)?;
    ctx.step = "release";
    check_native(&python, launcher)?;
    ctx.step = "source";
    let private = root.join("source");
    files::private_dir(&private, ctx)?;
    let mut extract = helper(&python.base, launcher, "--prepare-source");
    let archive = root.join("source.zip");
    if let Some(source) = &opts.source {
        files::check_path(source)?;
        extract.arg("--source").arg(source);
    } else {
        eprintln!("Downloading pinned Pyfa source.");
        download(&archive)?;
        extract.arg("--archive").arg(&archive);
    }
    eprintln!("Checking Pyfa source.");
    child::run(
        extract
            .arg("--destination")
            .arg(&private)
            .arg("--tree")
            .arg(&inputs.tree),
        240,
    )?;
    if opts.source.is_none() {
        fs::remove_file(archive)?;
    }
    if let Some(locale) = &opts.locale {
        let expected = inputs
            .catalogs
            .get(locale)
            .ok_or_else(|| error("unknown_locale", "Missing pinned catalog for this locale."))?;
        let name = format!("locale/{locale}/LC_MESSAGES/lang.mo");
        let path = game.parent().unwrap().join(&name);
        files::check_path(&path)?;
        let bytes = files::read(&path, 8 << 20)?;
        if &format!("{:x}", Sha256::digest(&bytes)) != expected {
            return Err(error(
                "catalog_hash",
                "Use the pinned Pyfa language catalog beside eve.db.",
            ));
        }
        let target = private.join(name);
        let mut create = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            create.mode(0o700);
        }
        create.recursive(true).create(target.parent().unwrap())?;
        files::write(&target, &bytes)?;
    }
    let installer = Installer {
        uv: uv.as_deref(),
        root,
    };
    ctx.step = "venv";
    installer.venv(&python.base)?;
    ctx.step = "dependencies";
    eprintln!(
        "Installing verified wheels using {}.",
        if uv.is_some() { "uv" } else { "pip" }
    );
    let mut requirements = inputs.requirements;
    if opts.wx_source {
        requirements.extend(inputs.build);
    } else if cfg!(target_os = "linux") {
        requirements.push(
            inputs
                .linux
                .get(&python.abi)
                .ok_or_else(|| error("unsupported_abi", "Missing pinned Linux wheel."))?
                .clone(),
        );
    } else {
        requirements.push(inputs.wx);
    }
    installer.install(&requirements, false)?;
    if opts.wx_source {
        ctx.step = "wx_build";
        installer.install(&[inputs.sdist], true)?;
    }
    Ok(python)
}

pub(super) fn check(root: &Path, launcher: &Path, game: &Path) -> Result<()> {
    let path = interpreter(root);
    let _held = live_client::hold_runtime(&path)?;
    let mut cmd = helper(&path, launcher, "--check-runtime");
    cmd.arg("--source")
        .arg(root.join("source"))
        .arg("--eve-db")
        .arg(game);
    child::run(&mut cmd, 120).map(drop).map_err(|mut e| {
        if cfg!(target_os = "linux") && e.code == "helper_failed" {
            e.detail.push_str(
                " Check GTK3 and libtiff, or retry explicitly with --wx-source and local build tools.",
            );
        }
        e
    })
}

#[test]
fn interpreter_discovery_stops_on_cancellation() {
    assert!(
        candidate::<()>(Err(error("missing_python", "")))
            .unwrap()
            .is_none()
    );
    let failure = candidate::<()>(Err(error("cancelled", ""))).unwrap_err();
    assert_eq!(failure.code, "cancelled");
}
