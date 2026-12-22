"""Check desktop guardrails and the compiled native library without a display."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import hashlib
from itertools import product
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


def notebook_app(fit_ids, selected):
    pages = [SimpleNamespace(getActiveFit=lambda fit_id=fit_id: fit_id, IsShownOnScreen=lambda: True)
             if fit_id is not None else SimpleNamespace(IsShownOnScreen=lambda: True) for fit_id in fit_ids]
    notebook = SimpleNamespace(GetPageCount=lambda: len(pages), GetPage=pages.__getitem__,
                               GetSelection=lambda: selected,
                               GetSelectedPage=lambda: pages[selected] if selected is not None else None)
    frame = SimpleNamespace(IsShownOnScreen=lambda: True, fitMultiSwitch=notebook,
                            getActiveFit=lambda: fit_ids[selected] if selected is not None else None)
    return SimpleNamespace(GetTopWindow=lambda: frame)


class LauncherTests(unittest.TestCase):
    def test_tab_inspection_rejects_inconsistent_selection_and_invalidates_changed_notebooks(self):
        selection = launcher.LiveFitSelection()
        previous = None
        for size in (0, 1, 2, 5, 31, 32):
            ids = ([None, 1, 2, 1] * 8)[:size]
            for index in (None, *range(size)):
                app = notebook_app(ids, index)
                response = selection.inspect(app)
                tabs = response["tabs"]
                self.assertEqual(tabs, dict(tab_fit_ids=ids, selected_index=index,
                                            active_fit_id=ids[index] if index is not None else None))
                self.assertEqual(response, selection.inspect(app))
                if previous:
                    self.assertNotEqual(response["selection_token"], previous)
                previous = response["selection_token"]
                app.GetTopWindow().getActiveFit = lambda: 999
                with self.assertRaises(launcher.CaptureIssue) as busy:
                    selection.inspect(app)
                self.assertEqual(busy.exception.issue["code"], "desktop_busy")
                self.assertTrue(busy.exception.issue["retryable"])
        with self.assertRaises(launcher.CaptureIssue) as limit:
            selection.inspect(notebook_app(list(range(33)), 32))
        self.assertEqual(limit.exception.issue["code"], "resource_limit")

    def test_command_targets_follow_the_live_cursor_and_change_only_after_a_successful_step(self):
        class Command:
            def __init__(self, can_undo, name):
                self.name = name

            def GetName(self):
                return self.name

        app = notebook_app([None, 17], 1)
        processor = Mock()
        processor.GetMaxCommands.return_value = 100
        modules = {
            "eos": SimpleNamespace(), "eos.db": SimpleNamespace(),
            "gui": SimpleNamespace(globalEvents=None),
            "gui.fitCommands.calc.module.changeCharges": SimpleNamespace(CalcChangeModuleChargesCommand=None),
            "service.fit": SimpleNamespace(Fit=SimpleNamespace(processors={17: processor})),
        }
        receipt = dict(saved_fit_id=17, operation_id="replacement", undo_revisions=["before", "after"],
                       replacement=dict(position=6, before_type_id=210, after_type_id=211))
        with patch.dict(sys.modules, modules):
            target = launcher.replacement_undo(SimpleNamespace(Command=Command), app, None, None, receipt)
            tokens = set()
            for count in (1, 2, 5, 100):
                for position in {0, count // 2, count - 1}:
                    commands = [Command(True, "Duplicate") for _ in range(count)]
                    commands[position] = target
                    processor.GetCommands.return_value = commands
                    for cursor in {None, 0, position, position - 1 if position else None, count - 1}:
                        current = commands[cursor] if cursor is not None else None
                        following = 0 if cursor is None else cursor + 1
                        processor.GetCurrentCommand.return_value = current
                        processor.CanUndo.return_value = current is not None
                        processor.CanRedo.return_value = following < count
                        view = launcher.inspect_live_history(app, True, include_commands=True)
                        self.assertEqual((view["current_index"], view["command_count"]), (cursor, count))
                        self.assertEqual([i for i, cmd in enumerate(view["commands"]) if "replacement_operation_id" in cmd],
                                         [position])
                        for direction, index in (("undo", cursor), ("redo", following)):
                            field = f"{direction}_target"
                            self.assertEqual(field in view, index == position)
                            if field in view:
                                token = view[field]["token"]
                                self.assertEqual(token, launcher.history_target(target, direction, cursor, count))
                                self.assertNotIn(token, tokens)
                                tokens.add(token)
                            self.assertNotIn(field, launcher.inspect_live_history(app))
            for command, changes in ((target.Undo, (211, 210, "after")), (target.Do, (210, 211, "before"))):
                for success in (False, True, False, True):
                    before = launcher.history_target(target, "undo", 0, 1)
                    with patch.object(target, "apply", return_value=success) as apply:
                        self.assertIs(command(), success)
                        apply.assert_called_once_with(*changes)
                    self.assertEqual(before != launcher.history_target(target, "undo", 0, 1), success)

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
                editor = SimpleNamespace(IsShown=Mock())
                wx.GetTopLevelWindows = lambda: [frame, editor]

                def pending(new, dirty, deleted, skills, timer, dialog, transaction):
                    session.new, session.dirty, session.deleted = [([1] if x else []) for x in (new, dirty, deleted)]
                    session.identity_map = {1: SimpleNamespace(dirtySkills=skills)}
                    notes.changeTimer.IsRunning.return_value = timer
                    editor.IsShown.return_value = dialog
                    db.rollback()
                    if transaction:
                        db.execute("BEGIN IMMEDIATE")

                for flags in product((True, False), repeat=7):
                    for late in (False, True):
                        with self.subTest(flags=flags, late=late):
                            frame.Close.reset_mock()
                            wx.CallLater.reset_mock()
                            pending(*((False,) * len(flags) if late else flags))
                            result, done = {}, Event()
                            launcher.shutdown_when_quiescent(wx, app, None, result, done)
                            self.assertTrue(done.is_set())
                            if any(flags) and not late:
                                self.assertEqual(result["error"]["code"], "desktop_busy")
                                wx.CallLater.assert_not_called()
                            else:
                                self.assertEqual(result["shutdown"], "requested")
                                _, close_if_idle, window = wx.CallLater.call_args.args
                                pending(*flags)
                                close_if_idle(window)
                            self.assertEqual(frame.Close.call_count, int(not any(flags)))
                            self.assertEqual(db.in_transaction, flags[-1])

    def test_close_stops_every_running_gauge_timer_before_destroying_the_panes(self):
        class PyGauge:
            def __init__(self, running):
                self._timer = Mock() if running is not None else None
                if self._timer is not None:
                    self._timer.IsRunning.return_value = running

            def GetChildren(self):
                return []

        frame, wx = Mock(), Mock()
        with patch.dict(sys.modules, {"gui": Mock(), "gui.pyfa_gauge": SimpleNamespace(PyGauge=PyGauge)}):
            launcher.stop_gauge_animations_on_close(wx, frame)
        event_name, close = frame.Bind.call_args.args
        self.assertIs(event_name, wx.EVT_CLOSE)
        for states in product((True, False, None), repeat=4):
            gauges = list(map(PyGauge, states))
            panel = SimpleNamespace(GetChildren=lambda: gauges[1:])
            frame.GetChildren.return_value = [gauges[0], panel]
            event = Mock()
            close(event)
            event.Skip.assert_called_once_with()
            for gauge, running in zip(gauges, states, strict=True):
                if gauge._timer is not None:
                    self.assertEqual(gauge._timer.Stop.call_count, int(running))

    def test_native_library_and_gui_must_match_the_python_process(self):
        targets = {
            "win32": ("AMD64", "msw", "rufa.dll", "rufa.exe"),
            "linux": ("x86_64", "gtk3", "librufa.so", "rufa"),
            "darwin": ("arm64", "osx-cocoa", "librufa.dylib", "rufa"),
        }
        for system, (_, _, library, binary) in targets.items():
            self.assertEqual(launcher.install_names(system), (library, binary))
        with self.assertRaises(RuntimeError):
            launcher.install_names("other")

        # Cross every supported and mismatched native target, including
        # architecture aliases and independently mismatched Python/GUI pins.
        for system, machine, port, python, orm in product(
            (*targets, "other"), ("amd64", "AMD64", "x86_64", "arm64", "i386"),
            ("msw", "gtk3", "osx-cocoa", "gtk2", ""), ((3, 12, 12), (3, 12, 11)),
            ("2.0.51", "2.0.50"),
        ):
            expected = targets.get(system)
            wx = f"4.3.1 {port} (phoenix) wxWidgets 3.3.3" if port else "4.3.1"
            args = (system, machine, python, wx, orm)
            with self.subTest(args=args):
                if (expected and (machine.lower(), port) == (expected[0].lower(), expected[1])
                        and python == (3, 12, 12) and orm == "2.0.51"):
                    launcher.validate_runtime(*args)
                else:
                    with self.assertRaises(RuntimeError):
                        launcher.validate_runtime(*args)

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
