"""Exercise remembered ESI grants in disposable native stores, without player credentials."""

import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile

TEST = "mcp::esi::tests::development_vault::child_process"
PROMPT_TEST = "mcp::esi::vault::platform::native::a_delete_prompt_is_rejected_without_interaction"


def test_binary(development):
    cmd = ["cargo", "test", "--locked", "--offline", "--bin", "rufa", "--no-run", "--message-format=json"]
    if development:
        cmd.extend(["--features", "esi-development-vault"])
    build = subprocess.run(cmd, stdout=subprocess.PIPE, text=True)
    programs = []
    for line in build.stdout.splitlines():
        event = json.loads(line)
        if event["reason"] == "compiler-message":
            print(event["message"]["rendered"], file=sys.stderr)
        if event["reason"] == "compiler-artifact" and event.get("executable") and event["profile"]["test"]:
            programs.append(event["executable"])
    build.check_returncode()
    binary, = programs
    return binary


def child(binary, root, phase, env):
    isolated = env | {"RUFA_E2E_SYNTHETIC_VAULT_DIRECTORY": str(root),
                      "RUFA_E2E_SYNTHETIC_VAULT_PHASE": phase}
    check = subprocess.run([binary, "--exact", TEST], env=isolated, check=True, timeout=20,
                           stdout=subprocess.PIPE, text=True)
    if "1 passed" not in check.stdout:
        raise RuntimeError(f"The account isolation check did not run for {phase}")


def exercise(root, release, development):
    env = os.environ | {"RUFA_TEST_SECRET_STORE": "isolated", "RUFA_TEST_STORE_DIRECTORY": str(root)}
    if sys.platform == "linux":
        if (root != Path(env["HOME"]) or root != Path(env["XDG_RUNTIME_DIR"])
                or not (root / "rufa-synthetic-only").is_file()):
            raise RuntimeError("Use a private D-Bus session and a disposable home")
        # Occupy the service name on this private bus before starting the
        # actual daemon. No authentication data is sent to the test service.
        check = subprocess.run([release, "--ignored", "--exact", PROMPT_TEST], env=env, check=True,
                               timeout=15, stdout=subprocess.PIPE, text=True)
        if "1 passed" not in check.stdout:
            raise RuntimeError("The non-interactive Secret Service deletion test did not run")
        # dbus-run-session owns the bus. Its exit closes the keyring daemon.
        subprocess.run(["gnome-keyring-daemon", "--unlock", "--components=secrets"],
                       input=secrets.token_bytes(32).hex().encode("ascii"), check=True,
                       stdout=subprocess.DEVNULL)
    if sys.platform == "darwin":
        env["RUFA_TEST_KEYCHAIN"] = str(root / "rufa-test.keychain-db")
        env["RUFA_TEST_ALTERNATE_KEYCHAIN"] = str(root / "alternate.keychain-db")
    subprocess.run([release, "--include-ignored", "--test-threads=1", "--skip", PROMPT_TEST,
                    "mcp::esi::tests::startup::", "mcp::esi::tests::development_vault::",
                    "mcp::esi::vault::platform::native::"], env=env, check=True, timeout=180)
    for binary, phase in [(release, "write"), (development, "development"), (release, "verify")]:
        child(binary, root, "isolation-" + phase, env)
    if sys.platform == "linux":
        with socket.socket(socket.AF_UNIX) as stalled:
            address = str(root / "unresponsive")
            stalled.bind(address)
            stalled.listen(1)
            child(release, root, "stalled", env | {"DBUS_SESSION_BUS_ADDRESS": "unix:path=" + address})
    elif sys.platform == "darwin":
        child(release, root, "isolation-write", env)
        subprocess.run(["security", "lock-keychain", env["RUFA_TEST_KEYCHAIN"]], check=True)
        child(release, root, "locked", env)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--linux-child", nargs=3, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.linux_child:
        root, release, development = args.linux_child
        exercise(Path(root), release, development)
        return
    if not Path(os.environ["RUFA_EVE_DB"]).is_file():
        raise RuntimeError("Set RUFA_EVE_DB to the pinned Pyfa database")
    release, development = test_binary(False), test_binary(True)
    with tempfile.TemporaryDirectory(prefix="rufa-test-") as temp:
        root = Path(temp)
        (root / "rufa-synthetic-only").touch(exist_ok=False)
        if sys.platform == "linux":
            env = os.environ | {"HOME": temp, "XDG_RUNTIME_DIR": temp}
            for name in ("DBUS_SESSION_BUS_ADDRESS", "GNOME_KEYRING_CONTROL", "XDG_DATA_HOME",
                         "XDG_CONFIG_HOME", "XDG_CACHE_HOME"):
                env.pop(name, None)
            subprocess.run(["dbus-run-session", "--", sys.executable, "-B", __file__,
                            "--linux-child", temp, release, development], env=env, check=True)
        elif sys.platform == "darwin":
            # Select disposable keychains explicitly, leaving the default alone.
            with ExitStack() as cleanup:
                for name in ("rufa-test.keychain-db", "alternate.keychain-db"):
                    keychain = str(root / name)
                    password = secrets.token_hex(32)
                    subprocess.run(["security", "create-keychain", "-p", password, keychain], check=True)
                    cleanup.callback(subprocess.run, ["security", "delete-keychain", keychain], check=True)
                    subprocess.run(["security", "unlock-keychain", "-p", password, keychain], check=True)
                exercise(root, release, development)
        else:
            exercise(root, release, development)


if __name__ == "__main__":
    main()
