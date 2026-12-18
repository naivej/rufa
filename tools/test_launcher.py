"""Check desktop guardrails and the compiled native library without a display."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import hashlib
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from threading import Event, Lock, RLock
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

PRODUCT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(PRODUCT / "pyfa_adapter"))
import launcher


class LauncherTests(unittest.TestCase):
    def test_human_history_and_mcp_share_one_reply_lane_but_cancel_can_pass(self):
        adapter = launcher.UnixAdapter.__new__(launcher.UnixAdapter)
        adapter.commands, adapter.control = Mock(), Mock()
        adapter.command_lock, adapter.control_lock = Lock(), Lock()
        waiting, release, another_send = Event(), Event(), Event()

        def receive(_limit):
            if waiting.is_set():
                return b'"history"'
            waiting.set()
            if not release.wait(5):
                raise TimeoutError("begin reply was never released")
            return b'"begin"'

        adapter.commands.recv_bytes.side_effect = receive
        adapter.commands.send_bytes.side_effect = lambda _: another_send.set() if waiting.is_set() else None
        adapter.control.recv_bytes.return_value = b'"cancel"'
        with ThreadPoolExecutor(max_workers=3) as pool:
            begin = pool.submit(adapter.proxy("rufa_live_v1_begin"), b"save")
            try:
                self.assertTrue(waiting.wait(2))
                history = pool.submit(adapter.proxy("rufa_live_v1_inspect_replace"), b"undo")
                cancel = pool.submit(adapter.proxy("rufa_live_v1_cancel"), b"save")
                self.assertEqual(cancel.result(timeout=2), "cancel")
                self.assertFalse(another_send.wait(0.1), "history interleaved with an unanswered begin")
            finally:
                release.set()
            self.assertEqual(begin.result(timeout=2), "begin")
            self.assertEqual(history.result(timeout=2), "history")
            self.assertTrue(another_send.is_set())

    def test_shutdown_preserves_flushed_work_and_edits_started_during_close_delay(self):
        class NotesView:
            lastFitId = None
            changeTimer = Mock()

            def GetChildren(self):
                return []

        notes = NotesView()
        notes.changeTimer.IsRunning.return_value = False
        frame = SimpleNamespace(GetChildren=lambda: [notes], Close=Mock())
        app = SimpleNamespace(GetTopWindow=lambda: frame)
        wx = SimpleNamespace(GetTopLevelWindows=lambda: [frame], CallLater=Mock())
        with closing(sqlite3.connect(":memory:")) as db:
            connection = SimpleNamespace(connection=SimpleNamespace(driver_connection=db))
            session = SimpleNamespace(new=[], dirty=[], deleted=[], identity_map={}, connection=lambda: connection)
            saved = SimpleNamespace(sd_lock=RLock(), saveddata_session=session)
            with patch.dict(sys.modules, {"eos": SimpleNamespace(db=saved), "eos.db": saved}):
                db.execute("BEGIN IMMEDIATE")
                result, done = {}, Event()
                launcher.shutdown_when_quiescent(wx, app, None, result, done)
                self.assertTrue(done.is_set())
                self.assertEqual(result["error"]["code"], "desktop_busy")
                self.assertTrue(db.in_transaction)
                wx.CallLater.assert_not_called()
                db.rollback()
                for editing in (True, False):
                    notes.changeTimer.IsRunning.return_value = False
                    result, done = {}, Event()
                    launcher.shutdown_when_quiescent(wx, app, None, result, done)
                    self.assertTrue(done.is_set())
                    self.assertEqual(result["shutdown"], "requested")
                    _, close_if_idle, window = wx.CallLater.call_args.args
                    notes.changeTimer.IsRunning.return_value = editing
                    close_if_idle(window)
                    self.assertEqual(frame.Close.call_count, int(not editing))

    def test_native_library_and_gui_must_match_the_python_process(self):
        for system, machine, port, library, binary in [
            ("win32", "AMD64", "msw", "rufa.dll", "rufa.exe"),
            ("linux", "x86_64", "gtk3", "librufa.so", "rufa"),
            ("darwin", "arm64", "osx-cocoa", "librufa.dylib", "rufa"),
        ]:
            with self.subTest(system=system):
                self.assertEqual(launcher.install_names(system), (library, binary))
                validate = launcher.validate_runtime
                args = [system, machine, (3, 12, 12), f"4.3.1 {port} (phoenix) wxWidgets 3.3.3", "2.0.51"]
                validate(*args)
                for index, bad in enumerate(["other", "i386", (3, 12, 11), "4.3.1", "2.0.50"]):
                    with self.assertRaises(RuntimeError):
                        validate(*args[:index], bad, *args[index + 1:])
                with self.assertRaises(RuntimeError):
                    validate(system, machine, args[2], args[3].replace(port, "gtk2"), args[4])

    @unittest.skipUnless("RUFA_ADAPTER_TEST_ROOT" in os.environ, "run through the Rust native fixture")
    def test_native_worker_and_desktop_keep_their_own_sqlite_locks(self):
        # The Rust harness provisions fresh private roots, including NTFS DACLs.
        root = Path(os.environ["RUFA_ADAPTER_TEST_ROOT"])
        self.assertTrue(root.name.startswith("rufa-adapter-"))
        profile, backup, install = (root / name for name in ("profile", "backup", "install"))
        for folder in [profile, backup, install]:
            self.assertEqual(list(folder.iterdir()), [])
        lib, exe = launcher.install_names(sys.platform)
        release = Path(os.environ.get("RUFA_NATIVE_BUILD", PRODUCT / "target/release"))
        for source in (release / lib, release / exe, PRODUCT / "pyfa_adapter/launcher.py"):
            installed = install / source.name
            shutil.copyfile(source, installed)
            if os.name == "posix":
                installed.chmod(0o700 if source.name == exe else 0o600)
        (install / "registration.json").touch(mode=0o600)
        subprocess.run([install / exe, "verify-live-install", install], check=True, timeout=10)
        lease = profile / "rufa-profile.lease"
        lease.touch(mode=0o600)
        path = profile / "saveddata.db"
        mode = os.environ["RUFA_ADAPTER_TEST_JOURNAL"]
        self.assertIn(mode, ("delete", "wal"))
        with closing(sqlite3.connect(path)) as db:
            self.assertEqual(db.execute("PRAGMA journal_mode=" + mode).fetchone(), (mode,))
            db.executescript("PRAGMA user_version=51; CREATE TABLE example(value);")
        generation = subprocess.check_output(
            [install / exe, "inspect-profile-generation", profile], text=True, timeout=10).strip()
        with (install / lib).open("rb") as stream:
            config = {"native_sha256": hashlib.file_digest(stream, "sha256").hexdigest(),
                      "profile_generation": generation}
        acquire = launcher.UnixAdapter if os.name == "posix" else launcher.acquire_native
        library = acquire(install / lib, profile, backup, config)
        for method, key in (("begin", "registered"), ("cancel", "matched"), ("end", "cleared")):
            reply = launcher.native_call(library, getattr(library, "rufa_live_v1_" + method), b"fixture")
            self.assertIs(reply["result"][key], True)
        # An absent fit still opens and closes a native reader. A distinct
        # writer must remain excluded while Python owns the reservation.
        with closing(sqlite3.connect(path)) as db:
            db.execute("BEGIN IMMEDIATE")
            answer = launcher.native_call(library, library.rufa_live_v1_replacement_revision, b"1")
            self.assertEqual(answer["status"], "error")
            subprocess.run([sys.executable, "-I", "-B", "-c", """
import sqlite3, sys
try:
    sqlite3.connect(sys.argv[1], timeout=0).execute("BEGIN IMMEDIATE")
except sqlite3.OperationalError as error:
    if error.sqlite_errorcode != sqlite3.SQLITE_BUSY:
        raise
else:
    raise AssertionError("The adapter released the desktop's writer lock")
""", path], check=True, timeout=10)
        if os.name == "posix":
            import fcntl
            library.worker.kill()
            library.worker.join(10)
            self.assertFalse(library.worker.is_alive())
            with lease.open("r+b") as other, self.assertRaises(BlockingIOError):
                fcntl.flock(other, fcntl.LOCK_EX | fcntl.LOCK_NB)

    @unittest.skipUnless(os.name == "posix", "Unix installation checks")
    def test_private_files_refuse_aliases_special_files_and_replacement(self):
        lock = launcher.LockedInstallFile
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            path = root / "launcher.py"
            alias = root / "alias"
            path.touch(mode=0o600)
            alias.symlink_to(path)
            with self.assertRaises((ValueError, OSError)):
                lock(alias, False)
            alias.unlink()
            os.link(path, alias)
            with self.assertRaises(ValueError):
                lock(path, False)
            alias.unlink()
            os.mkfifo(alias, 0o600)
            with self.assertRaises(ValueError):
                lock(alias, False)
            path.chmod(0o644)
            with self.assertRaises(ValueError):
                lock(path, False)
            path.chmod(0o600)
            held = lock(path, False)
            try:
                path.rename(root / "previous")
                path.touch(mode=0o600)
                with self.assertRaises(ValueError):
                    held.verify()
            finally:
                held.close()


if __name__ == "__main__":
    unittest.main()
