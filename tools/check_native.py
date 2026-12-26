"""Build and exercise the native release offline with the pinned eve.db and disposable profiles."""

import argparse
from contextlib import closing
from hashlib import sha256
import os
from pathlib import Path
import pickle
import platform
import shutil
import sqlite3
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from pyfa_adapter.launcher import PLATFORMS, install_names

TARGETS = {
    "win32": "x86_64-pc-windows-msvc",
    "linux": "x86_64-unknown-linux-gnu",
    "darwin": "aarch64-apple-darwin",
}

# Neither the pinned game database nor Pyfa's profiles use SQLite full-text
# search, spatial indexes or the page inspection table. Use the same module
# set in both distribution artifacts and in their offline native tests.
SQLITE_FLAGS = ("-USQLITE_ENABLE_FTS3 -USQLITE_ENABLE_FTS3_PARENTHESIS "
                "-USQLITE_ENABLE_FTS5 -USQLITE_ENABLE_RTREE -USQLITE_ENABLE_DBSTAT_VTAB")


def cargo(action, *args, env=None):
    command = ["cargo", action, "--locked", "--offline", *args]
    print(" ".join(command), flush=True)
    subprocess.run(command, check=True, env=env)


def check_linkage(path):
    if sys.platform == "win32":
        return  # Loading each native artifact exercises the Windows runtime.
    command = ["ldd"] if sys.platform == "linux" else ["otool", "-L"]
    links = subprocess.check_output([*command, path], text=True)
    print(links, flush=True)
    if any(name in links for name in ("not found", "libssl.", "libcrypto.", "libzstd.", "libdbus-", "libsecret-")):
        raise RuntimeError(f"Unexpected native runtime dependency for {path.name}")


def check_profiles():
    """Produce the same disposable handoff used by the full Pyfa recovery replay."""
    fixtures = Path("tests/fixtures")
    with tempfile.TemporaryDirectory(prefix="rufa-save-") as temp:
        work = Path(temp)
        seed = work / "seed"
        settings = seed / "settings"
        settings.mkdir(parents=True)
        (seed / "rufa-fixture-owner").write_text("rufa-native-test", encoding="ascii")
        eos = {"useStaticAdaptiveArmorHardener": False, "strictSkillLevels": True,
               "globalDefaultSpoolupPercentage": 1.0}
        (settings / "pyfaEOSSettings").write_bytes(pickle.dumps(eos, protocol=5))
        with closing(sqlite3.connect(seed / "saveddata.db")) as db:
            for name in ("pyfa-schema-51.sql", "kestrel-save.sql"):
                db.executescript((fixtures / name).read_text(encoding="utf-8"))
            if db.execute("PRAGMA foreign_key_check").fetchall():
                raise RuntimeError("Invalid disposable Pyfa profile")
        # Only the first test exports. It renumbers the source to 42 and
        # creates the sibling copy that the selective restore must preserve.
        env = os.environ | {"RUFA_PYFA_DISPOSABLE_PROFILE": str(seed)}
        env.pop("RUFA_M6_DISPOSABLE_EXPORT", None)
        create = "managed_save_rejects_conflicts_and_retries_the_same_receipt"
        cargo("test", "--lib", create, "--", "--ignored",
              env=env | {"RUFA_M6_DISPOSABLE_EXPORT": temp})
        recovery = work / "delete/profile"
        if not (recovery / "rufa-fixture-owner").is_file():
            raise RuntimeError("Missing disposable recovery profile")
        cargo("test", "--lib", "--", "--ignored", "preview::profile_storage::",
              "preview::profiles::tests::", "preview::fit_files::tests::",
              "--skip", create, "--test-threads=1",
              env=env | {"RUFA_RECOVERY_TEST_SEED": str(recovery)})


def local_source_key(root):
    """Refine's version alone can stay the same across different pinned commits."""
    digest = sha256()
    inputs = [root / name for name in ("Cargo.toml", "Cargo.lock", "build.rs", "pyfa_adapter/launcher.py")]
    inputs.extend(sorted(p for p in (root / "src").rglob("*") if p.is_file()))
    for path in inputs:
        digest.update(path.relative_to(root).as_posix().encode() + b"\0")
        digest.update(sha256(path.read_bytes()).digest())
    return digest.hexdigest()


def build():
    # Optimize across crate boundaries for the two distribution artifacts.
    # Leave normal development, test and Cargo release builds parallel.
    release = ("--release", "--config", "profile.release.package.rufa.codegen-units=1",
               "--config", 'profile.release.lto="fat"')
    # Generate from this checkout and target in a fresh private directory.
    # Only this bin build sees the cfg. Tests and normal Cargo builds continue
    # to derive their own schemas, and the package needs no extra files.
    with tempfile.TemporaryDirectory(prefix="rufa-tools-") as work:
        env = os.environ | {"RUFA_TOOL_OUTPUT": work}
        cargo("test", "--bin", "rufa", "mcp::tool_catalog::round_trip_tool_definitions",
              "--", "--exact", env=env)
        # The verified database is available in the native release workflow.
        # A source-only build can still prepare this selection on first use.
        local = ("--features", "prepared-local") if env.get("RUFA_EVE_DB") else ()
        if local:
            env["RUFA_LOCAL_INPUTS"] = local_source_key(Path.cwd())
            cargo("test", *local, "--lib", "refine_data::prepared::tests::round_trip_local_source",
                  "--", "--exact", "--ignored", env=env)
            env["RUFA_LOCAL_SOURCE"] = str(Path(work) / "local.zst")
        cargo("rustc", *release, *local, "--bin", "rufa", "--", "--cfg", "rufa_bundled_tools", env=env)
        if "RUFA_LOCAL_SOURCE" in env:
            if env["RUFA_LOCAL_INPUTS"] != local_source_key(Path.cwd()):
                raise RuntimeError("Local source inputs changed during the build")
            binary = install_names(sys.platform)[1]
            executable = Path(env.get("CARGO_TARGET_DIR", "target")) / "release" / binary
            if executable.read_bytes().count(Path(env["RUFA_LOCAL_SOURCE"]).read_bytes()) != 1:
                raise RuntimeError("The executable must embed exactly one local source")
    cargo("rustc", *release, "--features", "mcp-preview", "--lib", "--crate-type", "cdylib")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-only", action="store_true", help="Build the two package binaries without running the native suite")
    args = parser.parse_args()
    for key in ("ZSTD_SYS_USE_PKG_CONFIG", "RUFA_LOCAL_SOURCE", "RUFA_LOCAL_INPUTS"):
        os.environ.pop(key, None)
    os.environ["LIBSQLITE3_FLAGS"] = (os.environ.get("LIBSQLITE3_FLAGS", "") + " " + SQLITE_FLAGS).strip()
    target = TARGETS[sys.platform]
    machine, *_ = PLATFORMS[sys.platform]
    library, binary = install_names(sys.platform)
    version = subprocess.check_output(["rustc", "-vV"], text=True)
    if f"host: {target}" not in version.splitlines() or platform.machine().lower() != machine:
        raise RuntimeError(f"Run natively on {target} with matching Python")
    if args.build_only:
        build()
        return
    db = Path(os.environ["RUFA_EVE_DB"]).resolve(strict=True)
    release = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve() / "release"
    os.environ.update(RUFA_EVE_DB=str(db), RUFA_FIXTURE_PYTHON=sys.executable, RUFA_NATIVE_BUILD=str(release))
    build()
    for name in (binary, library):
        check_linkage(release / name)
    subprocess.run([sys.executable, "-B", "tools/test_package.py"], check=True)
    cargo("test")
    cargo("test", "--test", "packaged_sqlite", "--", "--ignored")
    cargo("test", "--lib", "preview::live_client::tests::", "--", "--ignored", "--test-threads=1")
    check_profiles()
    cargo("test", "--bin", "rufa", "native_provider_fallback", "--", "--ignored")
    # The full stock Get Skills replay has a separate Pyfa fixture. Vault
    # and startup tests below must run only inside isolated secret stores.
    cargo("test", "--bin", "rufa", "mcp::esi::tests::", "--", "--ignored",
          "--skip", "skill_refresh::controlled_refresh", "--skip", "startup::",
          "--skip", "development_vault::", "--skip", "interactive_push_browser_fixture")
    subprocess.run([sys.executable, "-B", "tools/test_vault.py"], check=True)
    with tempfile.TemporaryDirectory(prefix="rufa-standalone-") as temp:
        root = Path(temp)
        shutil.copy2(release / binary, root)
        shutil.copyfile(db, root / "eve.db")
        standalone = os.environ | {"RUFA_STDIO_BINARY": str(root / binary), "RUFA_EVE_DB": str(root / "eve.db")}
        cargo("test", "--test", "mcp_stdio", "--", "--ignored", "--exact",
              "stdio_discovery_and_inline_requests_close_cleanly",
              "stdio_local_fittings_match_the_unbundled_evaluator",
              "stdio_serves_bundled_use_rufa_skill_over_sep_2640",
              "stdio_localized_game_data_and_english_tools",
              "stdio_negotiates_and_returns_structured_results_and_tool_errors",
              "stdio_session_registration_exposes_only_the_consented_esi_routes", env=standalone)
        if set(root.iterdir()) != {root / binary, root / "eve.db"}:
            raise RuntimeError("Standalone operation left unexpected files")


if __name__ == "__main__":
    main()
