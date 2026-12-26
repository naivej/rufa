//! Publish by switching a private setup record. MCP always uses immutable
//! release paths and the digest supplied directly by the operator.
use super::super::profile_storage::managed_backup::{LIBRARY, VERIFIER};
use super::{
    Context, Entry, Options, Paths, Result, error, files, live_client, managed_save, runtime,
    storage,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const REG: &str = "registration.json";
const LAUNCHER: &str = "launcher.py";
const MARKER: &[u8] = b"Rufa managed setup v1\n";
const MANIFEST: &str = "manifest.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Active {
    version: u8,
    release: String,
    runtime: String,
    registration: String,
    pin: String,
    manifest: String,
    python: runtime::Python,
    identity: String,
    generation: String,
    paths: Paths,
    source_input: Option<PathBuf>,
    wx_source: bool,
}

fn changed() -> super::Error {
    error(
        "setup_changed",
        "The installation or runtime differs from setup. Use a fresh --install.",
    )
}
fn id_path(base: &Path, kind: &str, id: &str) -> Result<PathBuf> {
    if Uuid::parse_str(id).is_err() || id.len() != 36 {
        return Err(changed());
    }
    let dir = base.join(kind).join(id);
    files::check_path(&dir)?;
    super::ManagedBackup::validate_root(&dir)?;
    Ok(dir)
}

fn lock(base: &Path, ctx: &mut Context) -> Result<File> {
    files::private_dir(base, ctx)?;
    let marker = base.join("setup.lock");
    if !files::present(&marker) {
        if fs::read_dir(base)?.next().is_some() {
            return Err(error(
                "occupied_install",
                "Choose an empty --install or a Rufa-managed setup.",
            ));
        }
        let mut file = files::create(&marker, false)?;
        file.write_all(MARKER)?;
        file.sync_all()?;
        ctx.created.push(marker.clone());
    }
    if files::read_private(&marker, 128)? != MARKER {
        return Err(changed());
    }
    let file = OpenOptions::new().read(true).write(true).open(marker)?;
    file.try_lock()
        .map_err(|_| error("setup_busy", "Another setup is using this installation."))?;
    Ok(file)
}

fn stage(ctx: &mut Context, base: &Path, exe: &Path) -> Result<(String, PathBuf)> {
    ctx.step = "release";
    let id = Uuid::new_v4().to_string();
    let dir = base.join("releases").join(&id);
    files::private_dir(&dir, ctx)?;
    for name in [LAUNCHER, LIBRARY, VERIFIER] {
        let path = exe.with_file_name(name);
        files::check_path(&path)?;
        let mut input = live_client::hold_runtime(&path).map_err(|_| {
            error(
                "missing_release",
                format!(
                    "Extract {VERIFIER}, {LIBRARY} and {LAUNCHER} together from one trusted release. Check {}.",
                    path.display()
                ),
            )
        })?;
        let target = dir.join(name);
        let mut file = files::create(&target, name == VERIFIER)?;
        std::io::copy(&mut input, &mut file)?;
        file.sync_all()?;
        drop(file);
        if name == LAUNCHER
            && hash(&files::read(&target, runtime::LAUNCHER_LEN)?) != runtime::LAUNCHER_SHA256
        {
            return Err(error(
                "launcher_mismatch",
                "Use launcher.py from the same release as the executable.",
            ));
        }
    }
    Ok((id, dir))
}

fn inventory(root: &Path, python: &runtime::Python, publishing: bool) -> Result<Vec<u8>> {
    runtime::verify_base(root, python)?;
    let mut map = BTreeMap::new();
    let mut queue = vec![root.join("source"), root.join("venv")];
    let mut source_files = 0;
    let mut directories = Vec::new();
    while let Some(dir) = queue.pop() {
        if files::is_link(&fs::symlink_metadata(&dir)?) {
            return Err(changed());
        }
        files::owned_directory(&dir, publishing)?;
        if publishing {
            directories.push(dir.clone());
        }
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let relative = path.strip_prefix(root).unwrap();
            let name = relative.to_str().ok_or_else(changed)?.to_owned();
            if map.len() >= 100_000 || name.len() > 2048 {
                return Err(changed());
            }
            let data = fs::symlink_metadata(&path)?;
            let value = if files::is_link(&data) {
                if !cfg!(unix) || !relative.starts_with("venv") || !data.is_symlink() {
                    return Err(changed());
                }
                let target = path.canonicalize()?;
                if !target.starts_with(root.join("venv").canonicalize()?)
                    && !(relative.starts_with("venv/bin") && target == python.base)
                {
                    return Err(changed());
                }
                format!(
                    "link:{}",
                    fs::read_link(&path)?.to_str().ok_or_else(changed)?
                )
            } else if data.is_dir() {
                queue.push(path);
                "directory".to_owned()
            } else if data.is_file() {
                if relative.starts_with("source") {
                    source_files += 1;
                }
                files::runtime_hash(&path, publishing)?
            } else {
                return Err(changed());
            };
            map.insert(name, value);
        }
    }
    if !(crate::catalog::SOURCE_ZIP_FILES..=crate::catalog::SOURCE_ZIP_FILES + 1)
        .contains(&source_files)
    {
        return Err(changed());
    }
    for dir in directories.iter().rev() {
        files::sync_dir(dir)?;
    }
    Ok(serde_json::to_vec(&(&python.base, &python.abi, map))?)
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn checked_previous(state: &Active, dir: &Path, root: &Path) -> Result<Value> {
    if state.version != 1 || state.pin != runtime::RUNTIME_SHA256 || fs::read_dir(dir)?.count() != 4
    {
        return Err(changed());
    }
    managed_save::verify_live_install(dir)?;
    let bytes = files::read_private(&dir.join(REG), 16384)?;
    if hash(&bytes) != state.registration {
        return Err(changed());
    }
    let config: Value = serde_json::from_slice(&bytes)?;
    for (key, path) in [
        ("source", root.join("source")),
        ("python", runtime::interpreter(root)),
        ("profile", state.paths.profile.clone()),
        ("backup", state.paths.backup.clone()),
        ("game_db", state.paths.game.clone()),
    ] {
        if config[key] != json!(path) {
            return Err(changed());
        }
    }
    if config["profile_generation"] != state.generation {
        return Err(changed());
    }
    for (key, name) in [
        ("native_sha256", LIBRARY),
        ("verifier_sha256", VERIFIER),
        ("launcher_sha256", LAUNCHER),
    ] {
        if config[key] != files::digest(&dir.join(name))? {
            return Err(changed());
        }
    }
    Ok(config)
}

fn finish(
    ctx: &mut Context,
    base: &Path,
    mut state: Active,
    dir: &Path,
    root: &Path,
    previous: Value,
) -> Result<Entry> {
    ctx.step = "runtime";
    runtime::check(root, &dir.join(LAUNCHER), &state.paths.game)?;
    let python = runtime::interpreter(root);
    let mut held = live_client::hold_runtime(&python)?;
    let mut registration = json!({
        "version":1,"runtime_authority":"operator_certified_private_runtime",
        "profile":state.paths.profile,"backup":state.paths.backup,"game_db":state.paths.game,
        "source":root.join("source"),"python":python,"profile_generation":state.generation,
        "native_sha256":files::digest(&dir.join(LIBRARY))?,
        "verifier_sha256":files::digest(&dir.join(VERIFIER))?,
        "launcher_sha256":files::digest(&dir.join(LAUNCHER))?,
        "python_sha256":live_client::hash(&mut held)?
    });
    for key in ["pyfa_language", "pyfa_logging"] {
        if let Some(value) = previous.get(key) {
            registration[key] = value.clone();
        }
    }
    let bytes = serde_json::to_vec_pretty(&registration)?;
    if bytes.len() > 16384 {
        return Err(error("registration_size", "Registration exceeds 16 KiB."));
    }
    let _lease = state.paths.finalize(ctx, Some(base), &state.generation)?;
    ctx.step = "publish";
    let path = dir.join(REG);
    files::atomic(&path, &bytes)?;
    state.registration = hash(&bytes);
    if fs::read_dir(dir)?.count() != 4 {
        return Err(changed());
    }
    live_client::verify_registration(&path, &state.registration)?;
    files::atomic(&base.join("active.json"), &serde_json::to_vec(&state)?)?;
    Ok(Entry {
        paths: state.paths,
        command: dir.join(VERIFIER),
        registration: Some((path, state.registration)),
    })
}

fn reuse(
    ctx: &mut Context,
    opts: &Options,
    base: &Path,
    exe: &Path,
    mut state: Active,
) -> Result<Entry> {
    let dir = id_path(base, "releases", &state.release)?;
    let root = id_path(base, "runtimes", &state.runtime)?;
    let previous = checked_previous(&state, &dir, &root)?;
    let paths = &state.paths;
    if opts.profile.as_ref().is_some_and(|v| v != &paths.profile)
        || opts.backup.as_ref().is_some_and(|v| v != &paths.backup)
        || opts.game.as_ref().is_some_and(|v| v != &paths.game)
        || opts.source.is_some() && opts.source != state.source_input
        || opts
            .python
            .as_deref()
            .map(runtime::executable)
            .transpose()?
            .is_some_and(|v| v != state.python.base)
        || opts
            .locale
            .as_ref()
            .is_some_and(|v| previous["pyfa_language"] != *v)
        || opts.wx_source && !state.wx_source
    {
        return Err(error(
            "different_install",
            "Use a fresh --install to change the managed configuration.",
        ));
    }
    let generation = paths.preflight(ctx, true, Some(base))?;
    if managed_save::registration_identity(&paths.profile.canonicalize()?, &state.generation)?
        != state.identity
        || (generation != state.generation && generation != state.identity)
    {
        return Err(error(
            "profile_changed",
            "Database identity or schema changed.",
        ));
    }
    ctx.step = "manifest";
    let manifest = files::read_private(&root.join(MANIFEST), 32 << 20)?;
    if state.manifest != hash(&manifest) || inventory(&root, &state.python, false)? != manifest {
        return Err(changed());
    }
    ctx.step = "runtime";
    if !opts.refresh {
        if generation != state.generation
            || files::digest(&state.python.base)? != state.python.sha256
            || files::digest(exe)? != previous["verifier_sha256"]
        {
            return Err(error(
                "refresh_required",
                "Run setup-live --refresh from the current release.",
            ));
        }
        let path = dir.join(REG);
        live_client::verify_registration(&path, &state.registration)?;
        runtime::check(&root, &dir.join(LAUNCHER), &paths.game)?;
        let _lease = paths.finalize(ctx, Some(base), &generation)?;
        return Ok(Entry {
            paths: state.paths,
            command: dir.join(VERIFIER),
            registration: Some((path, state.registration)),
        });
    }
    let (id, new_dir) = stage(ctx, base, exe)?;
    let launcher = new_dir.join(LAUNCHER);
    let python = runtime::probe(&state.python.base, &launcher)?;
    if python.base != state.python.base || python.abi != state.python.abi {
        return Err(changed());
    }
    runtime::check_native(&python, &launcher)?;
    state.generation = generation;
    state.python = python;
    state.release = id;
    finish(ctx, base, state, &new_dir, &root, previous)
}

pub(super) fn prepare(ctx: &mut Context, opts: &Options, exe: &Path) -> Result<Entry> {
    let base = opts.install.clone().map_or_else(|| storage("live"), Ok)?;
    files::check_path(&base)?;
    if let Some(source) = &opts.source {
        files::check_path(source)?;
        files::separate(&base, source)?;
    }
    let active = base.join("active.json");
    ctx.step = "install";
    ctx.warnings.push("Keep this installation private. After a system Python update, run setup-live --refresh and replace the MCP entry.".to_owned());
    if files::present(&active) || opts.refresh {
        if !files::present(&active) {
            return Err(error(
                "missing_install",
                "No previous setup state. Use setup-live without --refresh for a new installation.",
            ));
        }
        let _lock = lock(&base, ctx)?;
        let state = serde_json::from_slice(&files::read_private(&active, 64 << 10)?)?;
        return reuse(ctx, opts, &base, exe, state);
    }
    let paths = Paths::discover(opts, exe.parent().unwrap())?;
    if let Some(source) = &opts.source {
        files::separate(&paths.backup, source)?;
        files::separate(&paths.profile, source)?;
    }
    let generation = paths.preflight(ctx, true, Some(&base))?;
    let identity =
        managed_save::registration_identity(&paths.profile.canonicalize()?, &generation)?;
    ctx.step = "install";
    let _lock = lock(&base, ctx)?;
    if files::present(&active) {
        return Err(error("setup_busy", "Installation changed. Retry setup."));
    }
    let (release, dir) = stage(ctx, &base, exe)?;
    let runtime = Uuid::new_v4().to_string();
    let root = base.join("runtimes").join(&runtime);
    files::private_dir(&root, ctx)?;
    let python = runtime::provision(ctx, opts, &root, &dir.join(LAUNCHER), &paths.game)?;
    ctx.step = "manifest";
    let manifest = inventory(&root, &python, true)?;
    files::write(&root.join(MANIFEST), &manifest)?;
    files::sync_dir(&root)?;
    let state = Active {
        version: 1,
        release,
        runtime,
        registration: String::new(),
        pin: runtime::RUNTIME_SHA256.to_owned(),
        manifest: hash(&manifest),
        python,
        paths,
        generation,
        identity,
        source_input: opts.source.clone(),
        wx_source: opts.wx_source,
    };
    let previous = opts
        .locale
        .as_ref()
        .map_or(Value::Null, |locale| json!({"pyfa_language":locale}));
    finish(ctx, &base, state, &dir, &root, previous)
}
