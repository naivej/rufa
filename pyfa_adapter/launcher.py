"""Start pinned source Pyfa with a registered native live-save adapter.

The trusted coordinator supplies the registration path, expected hash, and
private inherited pipes. The Rust-owned profile lease is held until exit.
"""

import argparse
import ctypes
import hashlib
import json
import msvcrt
import os
import queue
from pathlib import Path
import runpy
import sqlite3
import subprocess
import sys
import threading
import time
import types

MAX_LINE = 4096
LEASE = "rufa-profile.lease"
SOURCE_HASH = "d04f30e0b009c96cfa7157dc8d398b37f68aed79c8a0b88d66b5f95cce66662b"
GAME_HASH = "995cf52041ace2dadac2d21f14fe2e474ac607678def95ab4e6e38cb55fd5245"


class FileTime(ctypes.Structure):
    _fields_ = [("low", ctypes.c_uint32), ("high", ctypes.c_uint32)]


class LockedInstallFile:
    """Hold an installed file or directory against write and replacement."""
    class Info(ctypes.Structure):
        _fields_ = [("attributes", ctypes.c_uint32), ("creation", FileTime),
                    ("access", FileTime), ("write", FileTime),
                    ("volume", ctypes.c_uint32), ("size_high", ctypes.c_uint32),
                    ("size_low", ctypes.c_uint32), ("links", ctypes.c_uint32),
                    ("index_high", ctypes.c_uint32), ("index_low", ctypes.c_uint32)]

    def __init__(self, path, directory):
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel.CreateFileW.argtypes = [ctypes.c_wchar_p, ctypes.c_uint32, ctypes.c_uint32,
                                      ctypes.c_void_p, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_void_p]
        kernel.CreateFileW.restype = ctypes.c_void_p
        kernel.GetFileInformationByHandle.argtypes = [ctypes.c_void_p, ctypes.POINTER(self.Info)]
        kernel.CloseHandle.argtypes = [ctypes.c_void_p]
        flags = 0x00200000 | (0x02000000 if directory else 0)
        handle = kernel.CreateFileW(str(path), 0x80000000, 1, None, 3, flags, None)
        if handle == ctypes.c_void_p(-1).value:
            raise ctypes.WinError(ctypes.get_last_error())
        self.handle, self.kernel = handle, kernel
        info = self.Info()
        if not kernel.GetFileInformationByHandle(handle, ctypes.byref(info)):
            raise ctypes.WinError(ctypes.get_last_error())
        if info.attributes & 0x400 or bool(info.attributes & 0x10) != directory or (not directory and info.links != 1):
            raise ValueError("Installation must use regular, single-link files and directories")

    def close(self):
        if self.handle:
            self.kernel.CloseHandle(self.handle)
            self.handle = None


def lease_profile(profile):
    """Acquire the byte-range lock also used by the Rust whole-file lock."""
    lease = (profile / LEASE).open("a+b")
    while True:
        lease.seek(0)
        try:
            msvcrt.locking(lease.fileno(), msvcrt.LK_NBLCK, 1)
            return lease
        except OSError as error:
            if error.errno not in (13, 36):
                lease.close()
                raise
            time.sleep(0.05)


def verify_pin(source, game):
    files = list(source.rglob("*.py")) + list((source / "service/jargon").glob("*.yaml")) + [source / "version.yml"]
    digest = hashlib.sha256()
    for path in sorted(files, key=lambda item: item.as_posix()):
        digest.update(path.relative_to(source).as_posix().encode("utf-8") + b"\0")
        digest.update(hashlib.sha256(path.read_bytes().replace(b"\r\n", b"\n")).digest())
    with game.open("rb") as stream:
        game_hash = hashlib.file_digest(stream, "sha256").hexdigest()
    return digest.hexdigest() == SOURCE_HASH and game_hash == GAME_HASH


def descendants(window):
    for child in window.GetChildren():
        yield child
        yield from descendants(child)


def session_has_pending_work(session):
    """A flush clears ORM sets but leaves SQLite's transaction open."""
    if (session.new or session.dirty or session.deleted
            or any(getattr(value, "dirtySkills", None) for value in session.identity_map.values())):
        return True
    driver = session.connection().connection.driver_connection
    return driver.in_transaction


def notes_have_pending_edit(frame, profile):
    """Reject the pinned Pyfa notes control's delayed, unflushed edit."""
    for view in descendants(frame):
        if type(view).__name__ != "NotesView":
            continue
        if view.changeTimer.IsRunning():
            return True
        fit_id = view.lastFitId
        if fit_id is not None:
            with sqlite3.connect((profile / "saveddata.db").as_uri() + "?mode=ro", uri=True) as db:
                row = db.execute("SELECT notes FROM fits WHERE ID=?", (fit_id,)).fetchone()
            if row is None or view.editNotes.GetValue() != (row[0] or ""):
                return True
    return False


def other_editors_open(frame, wx):
    if any(window is not frame and window.IsShown() for window in wx.GetTopLevelWindows()):
        return True
    return any(type(view).__name__ == "FitItem" and view.tcFitName.IsShown()
               for view in descendants(frame))


def selection_would_rewrite_null_notes(frame, profile):
    """Pyfa fitChanged saves the previous notes control as an empty string."""
    for view in descendants(frame):
        if type(view).__name__ != "NotesView" or view.lastFitId is None:
            continue
        with sqlite3.connect((profile / "saveddata.db").as_uri() + "?mode=ro", uri=True) as db:
            row = db.execute("SELECT notes FROM fits WHERE ID=?", (view.lastFitId,)).fetchone()
        if row is None or row[0] is None:
            return True
    return False


def serve(reader, writer, wx, app, profile, verifier, library):
    """Serve one bounded request at a time and dispatch on the wx lane."""
    def respond(request):
        frame = app.GetTopWindow()
        if request["method"] == "status":
            return {"ready": bool(frame and frame.IsShownOnScreen()),
                    "save_enabled": True, "protocol": 1}
        return {"error": {"code": "unsupported_method",
                          "message": "This launcher does not enable profile writes."}}

    incoming = queue.Queue(maxsize=2)
    def read_frames():
        while True:
            line = reader.readline(MAX_LINE + 1)
            incoming.put(line)
            if not line or len(line) > MAX_LINE or not line.endswith(b"\n"):
                return
    threading.Thread(target=read_frames, daemon=True).start()
    pending = []
    handshake = False
    while True:
        line = pending.pop(0) if pending else incoming.get()
        if not line:
            return
        if len(line) > MAX_LINE or not line.endswith(b"\n"):
            return  # Framing is no longer trustworthy.
        try:
            request = json.loads(line)
            if not isinstance(request, dict):
                raise ValueError("Invalid v1 request")
            fields = {"version", "id", "method"}
            if request.get("method") in ("open_saved", "cancel"):
                fields.add("operation_id")
            elif request.get("method") == "save":
                fields.update(("command", "open", "captured_source_revision", "captured_pilot_revision"))
            if (set(request) != fields or type(request["version"]) is not int or request["version"] != 1
                    or not isinstance(request["id"], str) or not 1 <= len(request["id"]) <= 128
                    or not isinstance(request["method"], str) or len(request["method"]) > 128):
                raise ValueError("Invalid v1 request")
            if request["method"] in ("open_saved", "cancel"):
                operation = request["operation_id"]
                if (not isinstance(operation, str) or not 1 <= len(operation) <= 96
                        or not all(c.isascii() and (c.isalnum() or c in "-_") for c in operation)):
                    raise ValueError("Invalid operation ID")
            if request["method"] == "save" and (not isinstance(request["command"], dict) or type(request["open"]) is not bool):
                raise ValueError("Invalid save")
            if request["method"] == "save":
                operation = request["command"].get("operation_id")
                if (not isinstance(operation, str) or not 1 <= len(operation) <= 96
                        or not all(c.isascii() and (c.isalnum() or c in "-_") for c in operation)):
                    raise ValueError("Invalid operation ID")
            if request["method"] == "save" and any(not isinstance(request[key], str) or len(request[key]) != 64 for key in ("captured_source_revision", "captured_pilot_revision")):
                raise ValueError("Invalid capture revision")
            if not handshake and request["method"] != "hello":
                raise ValueError("Handshake required")
        except (ValueError, UnicodeError, TypeError):
            return
        if request["method"] == "cancel":
            # A cancellation can arrive after the request completed or after
            # the sender suppressed its not-yet-written request.
            continue
        done = threading.Event()
        cancelled = threading.Event()
        result = {}
        registered = False
        if request["method"] == "save":
            begun = native_call(library, library.rufa_live_v1_begin, operation.encode())
            if begun["status"] != "ok":
                result["error"] = {"code":begun["code"], "field":begun["field"], "detail":begun["detail"], "retryable":begun["retryable"]}
                done.set()
            else:
                registered = True

        def dispatch():
            try:
                if request["method"] == "open_saved":
                    open_saved(request["operation_id"], profile, verifier, wx, app, result, done, select=None)
                    return
                if request["method"] == "hello":
                    result.update(protocol=1, capabilities=["status", "save", "open_saved", "shutdown"])
                elif request["method"] == "shutdown":
                    shutdown_when_quiescent(wx, app, profile, result, done)
                    return
                elif request["method"] == "save":
                    save_live(request, profile, verifier, library, wx, app, result, done, cancelled)
                    return
                else:
                    result.update(respond(request))
            except Exception:
                result.update(error={"code": "desktop_error", "message": "Desktop status failed."})
            done.set()

        if not done.is_set():
            wx.CallAfter(dispatch)
        disconnected = False
        while not done.wait(0.05):
            try:
                next_frame = incoming.get_nowait()
            except queue.Empty:
                continue
            if not next_frame:
                disconnected = True
                if registered:
                    cancelled.set()
                    native_call(library, library.rufa_live_v1_cancel, operation.encode())
                continue
            try:
                control = json.loads(next_frame)
            except (ValueError, UnicodeError):
                disconnected = True
                continue
            if (registered and isinstance(control, dict) and set(control) == {"version", "id", "method", "operation_id"}
                    and control.get("version") == 1 and control.get("method") == "cancel"
                    and control.get("operation_id") == operation):
                cancelled.set()
                native_call(library, library.rufa_live_v1_cancel, operation.encode())
            elif len(pending) < 1:
                pending.append(next_frame)
            else:
                disconnected = True
        if registered:
            native_call(library, library.rufa_live_v1_end, operation.encode())
        if disconnected:
            return
        if request["method"] == "hello":
            handshake = True
        reply = {"version": 1, "id": request["id"], **result}
        try:
            writer.write(json.dumps(reply, separators=(",", ":")).encode("utf-8") + b"\n")
            writer.flush()
        except (OSError, ValueError):
            return
        if request["method"] == "shutdown" and result.get("shutdown") == "requested":
            return True


def native_call(library, function, *args):
    bounded = [part for value in args for part in (value, len(value))]
    pointer = function(*bounded)
    if not pointer:
        raise RuntimeError("Native adapter returned no response")
    try:
        return json.loads(ctypes.string_at(pointer))
    finally:
        library.rufa_live_v1_free(pointer)


def shutdown_when_quiescent(wx, app, profile, result, done):
    """Scratch experiment: wait for Pyfa gauge animations, without stopping them."""
    import eos.db
    deadline = time.monotonic() + 10
    def poll():
        frame = app.GetTopWindow()
        with eos.db.sd_lock:
            if (session_has_pending_work(eos.db.saveddata_session) or notes_have_pending_edit(frame, profile)
                    or other_editors_open(frame, wx)):
                result.update(error={"code":"desktop_busy", "message":"The desktop has pending edits."})
                done.set()
                return
            active = any(type(view).__name__ == "PyGauge" and getattr(view, "_timer", None)
                         and view._timer.IsRunning() for view in descendants(frame))
            if active:
                if time.monotonic() >= deadline:
                    result.update(error={"code":"desktop_busy", "message":"Gauge animations did not finish."})
                    done.set()
                else:
                    wx.CallLater(50, poll)
                return
            result.update(shutdown="requested", gauge_animations_finished=True)
            done.set()
            wx.CallLater(250, close_if_idle, frame)

    def close_if_idle(frame):
        with eos.db.sd_lock:
            if (not session_has_pending_work(eos.db.saveddata_session)
                    and not notes_have_pending_edit(frame, profile)
                    and not other_editors_open(frame, wx)):
                frame.Close()
    poll()


def save_live(request, profile, verifier, library, wx, app, result, done, cancelled=None):
    import eos.db
    command = request["command"]
    try:
        if command.get("open_after_save", False) is not request["open"]:
            result["error"] = {"code":"invalid_input", "field":"open_after_save", "detail":"The presentation choice differs from the durable command.", "retryable":False}
            done.set()
            return
        with eos.db.sd_lock:
            encoded = json.dumps(command, separators=(",", ":")).encode()
            resolved = native_call(library, library.rufa_live_v1_resolve, encoded)
            if resolved["status"] != "ok":
                result.update(error={"code":resolved["code"], "field":resolved["field"], "detail":resolved["detail"], "retryable":resolved["retryable"]})
                done.set()
                return
            receipt = resolved["result"]
            frame = app.GetTopWindow()
            pending = session_has_pending_work(eos.db.saveddata_session)
            notes_pending = frame is None or notes_have_pending_edit(frame, profile) or other_editors_open(frame, wx)
            if pending or notes_pending:
                error = ({"code":"desktop_busy", "field":"profile", "detail":"The Pyfa session has pending work.", "retryable":True} if pending
                         else {"code":"desktop_pending_edit", "field":"profile", "detail":"The desktop has a pending edit.", "retryable":True})
                if receipt is None:
                    result["error"] = error
                else:
                    result.update(persistence="committed", receipt=receipt,
                                  visibility="pending", opened=False, presentation_error=error)
                done.set()
                return
            if receipt is None:
                if cancelled is not None and cancelled.is_set():
                    result["error"] = {"code":"cancelled", "field":"save", "detail":"Cancelled before the write.", "retryable":True}
                    done.set()
                    return
                write = {
                    "command": command,
                    "captured_source_revision": request["captured_source_revision"],
                    "captured_pilot_revision": request["captured_pilot_revision"],
                }
                answer = native_call(library, library.rufa_live_v1_create,
                                     json.dumps(write, separators=(",", ":")).encode())
                if answer["status"] != "ok":
                    result.update(error={"code":answer["code"], "field":answer["field"], "detail":answer["detail"], "retryable":answer["retryable"]})
                    done.set()
                    return
                receipt = answer["result"]
        result.update(persistence="committed", receipt=receipt, visibility="pending", opened=False)
        if cancelled is not None and cancelled.is_set():
            result["presentation_error"] = {"code":"cancelled", "field":"presentation", "detail":"The save committed; desktop presentation was cancelled.", "retryable":True}
            done.set()
            return
        result["visibility"] = "pending"
        # The durable result must survive any presentation failure.
        presentation, presented = {}, threading.Event()
        open_saved(command["operation_id"], profile, verifier, wx, app, presentation, presented, select=request["open"])
        def finish():
            if not presented.is_set():
                wx.CallLater(50, finish)
                return
            if presentation.get("visibility") == "applied":
                result.update(visibility="applied", opened=request["open"])
            else:
                result["presentation_error"] = presentation.get("error")
            done.set()
        wx.CallLater(50, finish)
    except Exception:
        if "receipt" in result:
            result["presentation_error"] = {"code":"desktop_error", "message":"Presentation failed after commit."}
        else:
            result["error"] = {"code":"outcome_unknown", "field":"save", "detail":"Retry the same command to resolve its receipt.", "retryable":True}
        done.set()


def open_saved(operation, profile, verifier, wx, app, result, done, select=None):
    """Observe an offline receipt and the opened view; never mutate profile rows."""
    def fail(code, message):
        result.update(error={"code": code, "message": message})
        done.set()

    if verifier is None:
        fail("verification_unavailable", "A trusted Rufa verifier is required.")
        return

    def verify():
        process = subprocess.run([str(verifier), "verify-offline-save", "--profile", str(profile),
                                  "--operation-id", operation], capture_output=True, timeout=10)
        if process.returncode or len(process.stdout) > 4096:
            raise ValueError("Receipt or saved revision could not be verified")
        receipt = json.loads(process.stdout)
        if receipt.get("operation_id") != operation or type(receipt.get("saved_fit_id")) is not int:
            raise ValueError("Verifier returned a different receipt")
        return receipt

    try:
        import eos.db
        with eos.db.sd_lock:
            session = eos.db.saveddata_session
            if session_has_pending_work(session):
                fail("desktop_busy", "The Pyfa session has pending edits.")
                return
            if notes_have_pending_edit(app.GetTopWindow(), profile) or other_editors_open(app.GetTopWindow(), wx):
                fail("desktop_pending_edit", "Pyfa has a pending notes edit.")
                return
            receipt = verify()
            if select is None:
                select = receipt.get("open_after_save", False)
            fit_id = receipt["saved_fit_id"]
            frame = app.GetTopWindow()
            if frame is None or not frame.IsShownOnScreen():
                fail("desktop_unavailable", "The Pyfa window is not visible.")
                return
            from gui.builtinShipBrowser.events import FitSelected, Stage3Selected
            # Dispatch both handlers in this callback. Check again between handlers;
            # a queued selection could otherwise commit an edit made after a guard.
            prior_active = frame.getActiveFit()
            already_visible = (prior_active == fit_id and
                               any(type(v).__name__ == "FittingView" and v.IsShownOnScreen() and v.activeFitID == fit_id
                                   for v in descendants(frame)) and
                               any(type(v).__name__ == "FitItem" and v.IsShownOnScreen() and v.fitID == fit_id
                                   for v in descendants(frame.shipBrowser)))
            if not select:
                frame.shipBrowser.GetEventHandler().ProcessEvent(Stage3Selected(shipID=602))
            elif not already_visible:
                if selection_would_rewrite_null_notes(frame, profile):
                    fail("desktop_pending_edit", "Opening would rewrite the current fit's empty notes.")
                    return
                frame.shipBrowser.GetEventHandler().ProcessEvent(Stage3Selected(shipID=602))
                if session_has_pending_work(session):
                    fail("desktop_busy", "The Pyfa session has pending edits.")
                    return
                frame.GetEventHandler().ProcessEvent(FitSelected(fitID=fit_id))
            deadline = time.monotonic() + 15

            def observe():
                with eos.db.sd_lock:
                    observe_locked()

            def observe_locked():
                try:
                    if session_has_pending_work(session):
                        fail("desktop_busy", "The Pyfa session has pending edits.")
                        return
                    if notes_have_pending_edit(frame, profile) or other_editors_open(frame, wx):
                        fail("desktop_pending_edit", "The desktop has a pending edit.")
                        return
                    views = [view for view in descendants(frame)
                             if type(view).__name__ == "FittingView" and view.IsShownOnScreen()
                             and view.activeFitID == fit_id]
                    browser = [view for view in descendants(frame.shipBrowser)
                               if type(view).__name__ == "FitItem" and view.IsShownOnScreen()
                               and view.fitID == fit_id]
                    if not browser or (select and (not views or frame.getActiveFit() != fit_id)):
                        if time.monotonic() >= deadline:
                            fail("presentation_pending", "The saved fit is not yet visible and active.")
                        else:
                            wx.CallLater(100, observe)
                        return
                    with sqlite3.connect((profile / "saveddata.db").as_uri() + "?mode=ro", uri=True) as db:
                        fit = db.execute("SELECT name,characterID,systemSecurity,implantLocation,ignoreRestrictions FROM fits WHERE ID=?", (fit_id,)).fetchone()
                        modules = db.execute("SELECT position,itemID,chargeID,state FROM modules WHERE fitID=? AND itemID IS NOT NULL ORDER BY position", (fit_id,)).fetchall()
                        all_modules = db.execute("SELECT position,itemID,chargeID,state,dummySlot FROM modules WHERE fitID=? ORDER BY position,ID", (fit_id,)).fetchall()
                    if not select:
                        if fit is None or browser[0].fitName != fit[0] or len(all_modules) != 13 or frame.getActiveFit() != prior_active:
                            fail("desktop_mismatch", "The browser differs from persisted rows.")
                            return
                        if verify() != receipt or session_has_pending_work(session) or notes_have_pending_edit(frame, profile) or other_editors_open(frame, wx):
                            fail("presentation_pending", "The persisted revision or desktop changed during refresh.")
                            return
                        result.update(receipt=receipt, visibility="applied", opened=False)
                        done.set()
                        return
                    from service.fit import Fit
                    if session_has_pending_work(session):
                        fail("desktop_busy", "The Pyfa session has pending edits.")
                        return
                    if notes_have_pending_edit(frame, profile) or other_editors_open(frame, wx):
                        fail("desktop_pending_edit", "The desktop has a pending edit.")
                        return
                    opened = Fit.getInstance().getFit(fit_id)
                    current = (opened.name, opened.characterID, opened.systemSecurity, opened.implantLocation, opened.ignoreRestrictions)
                    visible = sorted((mod.position, mod.item.ID, mod.charge.ID if mod.charge else None, int(mod.state))
                                     for mod in views[0].mods if mod is not None and not getattr(mod, "isEmpty", True))
                    loaded_modules = sorted((mod.position, mod.itemID, mod.chargeID, int(mod.state), mod.dummySlot)
                                            for mod in opened.modules)
                    if (current != fit or visible != modules or loaded_modules != all_modules
                            or len(all_modules) != 13 or browser[0].fitName != opened.name):
                        fail("desktop_mismatch", "The visible fit differs from persisted rows.")
                        return
                    if verify() != receipt:
                        fail("revision_changed", "The saved revision changed during presentation.")
                        return
                    if session_has_pending_work(session):
                        fail("desktop_busy", "The Pyfa session has pending edits.")
                        return
                    if notes_have_pending_edit(frame, profile) or other_editors_open(frame, wx):
                        fail("desktop_pending_edit", "The desktop has a pending edit.")
                        return
                    result.update(receipt=receipt, visibility="applied", opened=True)
                    done.set()
                except Exception:
                    fail("verification_failed", "Could not verify the persisted revision and desktop view.")

            wx.CallLater(100, observe)
    except Exception:
        fail("verification_failed", "Could not verify the persisted revision and desktop view.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--registration", required=True, type=Path)
    parser.add_argument("--registration-sha256", required=True)
    args = parser.parse_args()
    registration = args.registration.absolute()
    if registration.name != "registration.json":
        parser.error("Use the registered installation file")
    install = registration.parent
    native, verifier, installed_launcher = install / "rufa.dll", install / "rufa.exe", install / "launcher.py"
    install_handles = (LockedInstallFile(install, True), LockedInstallFile(registration, False),
                       LockedInstallFile(native, False), LockedInstallFile(verifier, False),
                       LockedInstallFile(installed_launcher, False), LockedInstallFile(Path(sys.executable), False))
    with registration.open("rb") as stream:
        encoded = stream.read(16385)
    if len(encoded) > 16384 or hashlib.sha256(encoded).hexdigest() != args.registration_sha256:
        parser.error("Registration does not match the coordinator's pinned hash")
    config = json.loads(encoded)
    if (not isinstance(config, dict) or set(config) != {"version", "source", "game_db", "profile", "backup", "native_sha256", "verifier_sha256", "launcher_sha256", "python", "python_sha256", "profile_generation", "runtime_authority"}
            or config["version"] != 1 or config["runtime_authority"] != "operator_certified_private_runtime"):
        parser.error("Invalid live registration")
    source = Path(config["source"]).resolve(strict=True)
    game_db = Path(config["game_db"]).resolve(strict=True)
    profile = Path(config["profile"]).resolve(strict=True)
    backup = Path(config["backup"]).resolve(strict=True)
    if Path(__file__).absolute() != installed_launcher or Path(sys.executable).resolve(strict=True) != Path(config["python"]).resolve(strict=True):
        parser.error("Launcher or Python differs from the registration")
    if not (source / "pyfa.py").is_file() or not game_db.is_file() or not profile.is_dir():
        parser.error("Source, game database, or profile is invalid")
    if not verifier.is_file() or not verify_pin(source, game_db):
        parser.error("Receipt observation requires the pinned Pyfa source and game database")
    with native.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != config["native_sha256"]:
            parser.error("Native DLL does not match the registration")
    with verifier.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != config["verifier_sha256"]:
            parser.error("Verifier does not match the registration")
    for path, expected in ((installed_launcher, config["launcher_sha256"]), (Path(sys.executable), config["python_sha256"])):
        with path.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != expected:
                parser.error("Launcher or Python does not match the registration")
    checked = subprocess.run([str(verifier), "verify-live-install", str(install)],
                             stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=10)
    if checked.returncode:
        parser.error("The native verifier rejected the installation owner or ACL")
    # Duplicate the inherited control handles before Pyfa can write to stdout or
    # read stdin. A caller must supply pipes, not a terminal or a regular file.
    import stat
    if not stat.S_ISFIFO(os.fstat(0).st_mode) or not stat.S_ISFIFO(os.fstat(1).st_mode):
        parser.error("Connect private inherited pipes to stdin and stdout")
    reader = os.fdopen(os.dup(0), "rb", buffering=0)
    writer = os.fdopen(os.dup(1), "wb", buffering=0)
    null = os.open(os.devnull, os.O_RDONLY)
    os.dup2(null, 0)
    os.close(null)
    os.dup2(2, 1)
    library = ctypes.CDLL(str(native))
    library.rufa_live_v1_acquire.argtypes = [ctypes.c_char_p, ctypes.c_size_t] * 3
    library.rufa_live_v1_acquire.restype = ctypes.c_void_p
    library.rufa_live_v1_create.argtypes = [ctypes.c_char_p, ctypes.c_size_t]
    library.rufa_live_v1_create.restype = ctypes.c_void_p
    library.rufa_live_v1_resolve.argtypes = [ctypes.c_char_p, ctypes.c_size_t]
    library.rufa_live_v1_resolve.restype = ctypes.c_void_p
    for function in (library.rufa_live_v1_begin, library.rufa_live_v1_cancel, library.rufa_live_v1_end):
        function.argtypes = [ctypes.c_char_p, ctypes.c_size_t]
        function.restype = ctypes.c_void_p
    library.rufa_live_v1_free.argtypes = [ctypes.c_void_p]
    deadline = time.monotonic() + 30
    expected_generation = config["profile_generation"].encode("ascii")
    while True:
        acquired = native_call(library, library.rufa_live_v1_acquire, str(profile).encode(),
                               str(backup).encode(), expected_generation)
        if acquired["status"] == "ok":
            if acquired["result"]["profile_generation"] != config["profile_generation"]:
                raise RuntimeError("The attached profile generation changed")
            break
        if acquired.get("code") != "profile_busy" or time.monotonic() >= deadline:
            raise RuntimeError("Cannot acquire the native profile lease: " + acquired["detail"])
        time.sleep(0.05)
    # No Pyfa imports or migration can run before the lease is held.
    import wx
    import sqlalchemy
    if sys.version_info[:3] != (3, 12, 12) or wx.version() != "4.3.1 msw (phoenix) wxWidgets 3.3.3" or sqlalchemy.__version__ != "2.0.51":
        raise RuntimeError("The Python, wxPython or SQLAlchemy runtime differs from the registered tuple")
    sys.path.insert(0, str(source))
    sys.modules["configforced"] = types.SimpleNamespace(pyfaPath=str(source), gameDB=str(game_db))
    import db_update
    db_update.DB_PATH = str(game_db)
    entry = source / "pyfa.py"
    sys.argv = [str(entry), "--savepath", str(profile)]
    original_loop = wx.App.MainLoop

    def main_loop(app):
        def run_lane():
            shutdown_requested = False
            try:
                shutdown_requested = serve(reader, writer, wx, app, profile, verifier, library)
            finally:
                reader.close()
                writer.close()
                if not shutdown_requested:
                    # The parent may have exited after a commit. Let a clean
                    # desktop release the lease without discarding human work.
                    wx.CallAfter(shutdown_when_quiescent, wx, app, profile, {}, threading.Event())

        threading.Thread(target=run_lane, daemon=True).start()
        return original_loop(app)

    wx.App.MainLoop = main_loop
    runpy.run_path(str(entry), run_name="__main__")
    for handle in reversed(install_handles):
        handle.close()


if __name__ == "__main__":
    main()
