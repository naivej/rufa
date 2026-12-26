"""Start pinned source Pyfa with a registered native live-save adapter.

The trusted coordinator supplies the registration path, expected hash, and
private inherited pipes. The Rust-owned profile lease is held until exit.
"""

import argparse
from contextlib import closing, nullcontext
import ctypes
import hashlib
import json
import os
import platform
import stat
import queue
import re
from pathlib import Path
import runpy
import secrets
import sqlite3
import subprocess
import sys
import threading
import time
import types

MAX_REQUEST_LINE = 4_096
MAX_REPLY_LINE = 16_384  # Match the Rust client's bounded reply reader.
# Keep this block valid JSON. Cargo and the development tools read the same
# pin that the installed launcher uses before importing Pyfa.
PYFA_PIN = {
    "release": "v2.71.0",
    "commit": "3cc02d7950dae3059b32614212d889277d332d65",
    "client_build": 3798390,
    "dump_time": 1796740075,
    "db_schema": 4,
    "db_bytes": 103518208,
    "db_sha256": "e3423404553e706cb8d63c2a10310cea4cb262953e4ef25bccd497f970f1c52f",
    "source_zip_sha256": "86bc35e811ecfbe89342e5c0a9b825009a784243e6ddc1b0310f34303cc7245e",
    "source_zip_files": 5584,
    "oracle_source_sha256": "549680a6f77403b668a3be570f659abcbf87f749ac8bafa27965592ab8cd62f3",
    "desktop_source_sha256": "dd762620fdc2a95860423f10e00845fc743a5008af1dce69385cd9f09ab57bce",
    "windows_zip_sha256": "d9a40fce796246e1b78111d581c7523af5f0aee789066c81b6167245649f345e",
    "windows_exe_sha256": "2d474eb7239fcd6fcff3f17c8102cd73d5eec4ea189a279d01d311ab07d89eee",
    "static_sha256": {
        "typedogma.0.json": "2340e3b8eed58b75f4600b0d21a46ce8137b5e4cd533161e37bc1d4a6b78177e",
        "typedogma.1.json": "11d15eaa82135f4e816e8af134cb865b850f1835f04b86fe1fc2b5007d1ddc22",
        "typedogma.2.json": "1f499e9fc642be11b8cb7c018f64bab2197050d685f16a5a14d662ba51251914",
        "dogmaeffects.0.json": "a9e02235bf9d7e8ccb548163cf6c9cceb559c29dfedbeceab9b21bc5d28a68f7",
        "dogmaattributes.0.json": "3aee3e3f02936132da7f6bef539f1cc6acc3c51a20343a132504ec4f3430e6b2"
    }
}


class FileTime(ctypes.Structure):
    _fields_ = [("low", ctypes.c_uint32), ("high", ctypes.c_uint32)]


class WindowsInstallFile:
    """Hold an installed file or directory against write and replacement."""
    class Info(ctypes.Structure):
        _fields_ = [("attributes", ctypes.c_uint32), ("creation", FileTime),
                    ("access", FileTime), ("write", FileTime),
                    ("volume", ctypes.c_uint32), ("size_high", ctypes.c_uint32),
                    ("size_low", ctypes.c_uint32), ("links", ctypes.c_uint32),
                    ("index_high", ctypes.c_uint32), ("index_low", ctypes.c_uint32)]

    def __init__(self, path, directory, *, runtime=False):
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


    def verify(self):
        # CreateFileW denies deletion and writes for the lifetime of this handle.
        pass


class UnixInstallFile:
    """Hold a shared lock and check the name again before using it."""

    def __init__(self, path, directory, *, runtime=False):
        import fcntl
        self.path = path
        self.directory = directory
        self.runtime = runtime
        # Only a virtual environment's interpreter may link to a base executable.
        target = path.resolve(strict=True) if runtime else path
        self.check(target.lstat())
        flags = os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_NONBLOCK
        self.fd = os.open(target, flags | (os.O_DIRECTORY if directory else 0))
        try:
            fcntl.flock(self.fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
            self.verify()
        except Exception:
            self.close()
            raise

    def check(self, info):
        expected = (stat.S_ISDIR(info.st_mode) if self.directory else
                    stat.S_ISREG(info.st_mode) and info.st_nlink == 1)
        if self.runtime:
            valid = info.st_uid in (0, os.geteuid()) and not info.st_mode & 0o022
        else:
            valid = info.st_uid == os.geteuid() and not info.st_mode & 0o077
        if not expected or not valid:
            raise ValueError("Expected a protected, single-link installation object")

    def verify(self):
        held = os.fstat(self.fd)
        self.check(held)
        named = self.path.stat() if self.runtime else self.path.lstat()
        if not os.path.samestat(held, named):
            raise ValueError("Installation changed during verification")

    def close(self):
        os.close(self.fd)


LockedInstallFile = WindowsInstallFile if sys.platform == "win32" else UnixInstallFile

# Python platform, native architecture, wxPython port, library and verifier.
PLATFORMS = {
    "win32": ("amd64", "msw", "rufa.dll", "rufa.exe"),
    "linux": ("x86_64", "gtk3", "librufa.so", "rufa"),
    "darwin": ("arm64", "osx-cocoa", "librufa.dylib", "rufa"),
}


def install_names(system):
    if system not in PLATFORMS:
        raise RuntimeError("Unsupported desktop platform")
    return PLATFORMS[system][2:]


def validate_python(system, machine, python, *, implementation=None, release=None,
                    debug=None, free_threaded=None, width=None):
    import sysconfig
    expected = PLATFORMS.get(system)
    implementation = sys.implementation.name if implementation is None else implementation
    release = sys.version_info.releaselevel if release is None else release
    debug = sysconfig.get_config_var("Py_DEBUG") if debug is None else debug
    free_threaded = sysconfig.get_config_var("Py_GIL_DISABLED") if free_threaded is None else free_threaded
    width = ctypes.sizeof(ctypes.c_void_p) * 8 if width is None else width
    if (not expected or machine.lower() != expected[0] or width != 64 or implementation != "cpython"
            or release != "final" or debug or free_threaded or len(python) != 3
            or not (3, 12, 0) <= python < (3, 15, 0)):
        raise RuntimeError("Use standard release 64-bit CPython 3.12-3.14 for this desktop platform")


def validate_runtime(system, machine, python, wx_version, sqlalchemy):
    validate_python(system, machine, python)
    expected = PLATFORMS.get(system)
    if (sqlalchemy != "2.0.51"
            or wx_version != f"4.3.1 {expected[1]} (phoenix) wxWidgets 3.3.3"):
        raise RuntimeError("The platform, Python, wxPython or SQLAlchemy runtime differs from the registered tuple")


def verify_pin(source, game):
    files = list(source.rglob("*.py")) + list((source / "service/jargon").glob("*.yaml")) + [source / "version.yml"]
    digest = hashlib.sha256()
    for path in sorted(files, key=lambda item: item.as_posix()):
        digest.update(path.relative_to(source).as_posix().encode("utf-8") + b"\0")
        digest.update(hashlib.sha256(path.read_bytes().replace(b"\r\n", b"\n")).digest())
    with game.open("rb") as stream:
        game_hash = hashlib.file_digest(stream, "sha256").hexdigest()
    return digest.hexdigest() == PYFA_PIN["desktop_source_sha256"] and game_hash == PYFA_PIN["db_sha256"]


def descendants(window):
    for child in window.GetChildren():
        yield child
        yield from descendants(child)


def session_has_pending_work(session, *, check_dirty_skills=True):
    """A flush clears ORM sets but leaves SQLite's transaction open."""
    if (session.new or session.dirty or session.deleted
            or (check_dirty_skills and any(getattr(value, "dirtySkills", None) for value in session.identity_map.values()))):
        return True
    driver = session.connection().connection.driver_connection
    return driver.in_transaction


def notes_have_pending_edit(frame, profile, *, database=None):
    """Reject the pinned Pyfa notes control's delayed, unflushed edit."""
    for view in descendants(frame):
        if type(view).__name__ != "NotesView":
            continue
        if view.changeTimer.IsRunning():
            return True
        fit_id = view.lastFitId
        if fit_id is not None:
            connection = (nullcontext(database) if database is not None
                          else closing(sqlite3.connect((profile / "saveddata.db").as_uri() + "?mode=ro", uri=True)))
            with connection as db:
                if database is None:
                    db.execute("BEGIN")
                try:
                    # A pending-edit check sends no text. A saved note may
                    # match the editor even if it is too large for selection.
                    saved = stored_notes(db, fit_id)
                except (LookupError, OverflowError, ValueError):
                    return True
            if view.editNotes.GetValue() != (saved or ""):
                return True
    return False


def other_editors_open(frame, wx):
    if any(window is not frame and window.IsShown() for window in wx.GetTopLevelWindows()):
        return True
    return any(type(view).__name__ == "FitItem" and view.tcFitName.IsShown()
               for view in descendants(frame))


def selection_would_rewrite_null_notes(frame, profile, target_fit_id=None, *, database=None):
    """Pyfa fitChanged saves the previous notes control as an empty string."""
    fit_ids = {view.lastFitId for view in descendants(frame) if type(view).__name__ == "NotesView"}
    fit_ids.add(target_fit_id)
    connection = (nullcontext(database) if database is not None
                  else closing(sqlite3.connect((profile / "saveddata.db").as_uri() + "?mode=ro", uri=True)))
    with connection as db:
        for fit_id in fit_ids - {None}:
            row = db.execute("SELECT notes IS NULL FROM fits WHERE ID=?", (fit_id,)).fetchone()
            if row is None or row[0]:
                return True
    return False


class CaptureIssue(Exception):
    def __init__(self, code, field, detail, retryable=False):
        self.issue = dict(code=code, field=field, detail=detail, retryable=retryable)


def all_five_capture_has_pending_work(session, pilot):
    """Verify the persisted no-op skill assignments made by Pyfa's built-in All 5."""
    from eos.saveddata.character import Skill
    from sqlalchemy import inspect

    if (session.new or session.deleted
            or any(getattr(value, "dirtySkills", None) for value in session.identity_map.values())):
        return True
    driver = session.connection().connection.driver_connection
    if driver.in_transaction:
        return True
    if not session.dirty:
        return False
    if (pilot is None or pilot.savedName != "All 5" or pilot.defaultLevel != 5
            or len(pilot.skills) > 1000 or len(session.dirty) > 1000):
        return True

    skills = {id(skill) for skill in pilot.skills}
    dirty_ids = []
    for skill in session.dirty:
        if type(skill) is not Skill or id(skill) not in skills:
            return True
        mapped = inspect(skill)
        identity = (pilot.ID, skill.itemID)
        if (not mapped.persistent or mapped.identity != identity or mapped.dict.get("characterID") != pilot.ID
                or skill.activeLevel != 5 or mapped.dict.get("_Skill__level") != 5
                or any(attr.history.has_changes() for attr in mapped.attrs)):
            return True
        dirty_ids.append(skill.itemID)
    with closing(driver.execute(
        "SELECT itemID, _Skill__level FROM characterSkills WHERE characterID=? ORDER BY itemID LIMIT 1001",
        (pilot.ID,),
    )) as cursor:
        persisted = dict(cursor)
    return len(persisted) > 1000 or any(persisted.get(item_id) != 5 for item_id in dirty_ids)


def save_session_has_pending_work(session, frame, all_five_hull=None):
    if all_five_hull is None:
        return session_has_pending_work(session)
    pilot = None
    if frame is not None:
        view = frame.fitMultiSwitch.GetSelectedPage()
        fit_id = frame.getActiveFit()
        for module in getattr(view, "mods", None) or ():
            owner = getattr(module, "owner", None)
            if owner is not None and getattr(owner, "ID", None) == fit_id:
                if owner.shipID == all_five_hull:
                    pilot = owner._Fit__character
                break
    with session.no_autoflush:
        return all_five_capture_has_pending_work(session, pilot)


def capture_skill_levels(pilot):
    """Copy effective levels and the saved values masked by temporary edits."""
    levels = {}
    edits = []
    unlearned = []
    dirty_skills = set()
    for skill in pilot.skills:
        levels[skill.itemID] = skill.activeLevel or 0
        if skill.activeLevel is None:
            unlearned.append(skill.itemID)
        if skill.isDirty:
            dirty_skills.add(skill)
            edits.append(dict(skill_id=skill.itemID, active_level=skill.activeLevel,
                              saved_level=skill._Skill__level))
    if dirty_skills != pilot.dirtySkills:
        raise CaptureIssue("desktop_busy", "fit.pilot", "Pyfa is still applying temporary skill edits. Retry capture.", True)
    if edits and edits != [dict(skill_id=3319, active_level=5, saved_level=4)]:
        raise CaptureIssue("unsupported_pilot", "fit.pilot", "Temporary capture supports raising Missile Launcher Operation from 4 to 5. Save or revert other temporary skill edits.", True)
    return dict(default_skill_level=pilot.defaultLevel, skill_levels=levels), edits, sorted(unlearned)


def local_capture_options(options):
    import eos.config

    return (not options["useGlobalForceReload"] and not options["useGlobalCharacter"]
            and not options["useGlobalDamagePattern"] and eos.config.settings["strictSkillLevels"]
            and eos.config.settings["globalDefaultSpoolupPercentage"] == 1.0
            and not eos.config.settings["useStaticAdaptiveArmorHardener"])


def capture_crystal_implants(frame, fit, pilot, stale_view):
    """Copy both implant lists only when the stock Implant pane has painted the effective list."""
    from eos.const import ImplantLocation
    from gui.builtinAdditionPanes.implantView import ImplantView
    from gui.builtinViewColumns.baseIcon import BaseIcon
    from gui.builtinViewColumns.baseName import BaseName
    from gui.builtinViewColumns.state import State

    if len(fit.implants) > 6 or len(pilot.implants) > 6:
        raise CaptureIssue("resource_limit", "fit.implants", "Crystal capture supports up to six implants per source.")
    if len(fit.implants) != 6 or len(pilot.implants) != 6 or any(
            type(row.ID) is not int or row.ID <= 0 or type(row.itemID) is not int
            or type(row.active) is not bool or row.character != characters or row.owner != owners
            for rows, characters, owners in ((fit.implants, [], [fit]), (pilot.implants, [pilot], []))
            for row in rows):
        raise CaptureIssue("unsupported_live_fit", "fit.implants", "Use the six saved High-grade Crystal rows on both the fit and the pilot.")
    additions = frame.additionsPane
    pane = additions.implant
    display = pane.implantDisplay
    state, icon, name = (display.getColIndex(column) for column in (State, BaseIcon, BaseName))
    if (not isinstance(pane, ImplantView) or additions.notebook.GetSelectedPage() is not pane
            or not display.IsShownOnScreen() or any(
                column is None or display.GetColumnWidth(column) <= 0 for column in (state, icon, name))):
        raise CaptureIssue("unsupported_live_view", "fit.implants", "Select Pyfa's Implant pane with its State, Base Icon and Base Name columns.")
    use_fit = fit.implantLocation == ImplantLocation.FIT
    local = sorted(fit.implants, key=lambda row: row.slot)
    character = sorted(pilot.implants, key=lambda row: row.slot)
    effective = local if use_fit else character
    if (display.lastFitId != fit.ID or getattr(pane, "source", None) != fit.implantLocation
            or pane.rbFit.GetValue() != use_fit or pane.rbChar.GetValue() == use_fit
            or not pane.rbFit.IsEnabled() or not pane.rbChar.IsEnabled()
            or display.GetItemCount() != len(effective) or len(display.implants or ()) != len(effective)
            or any(visible is not row or display.GetItemData(index) != index
                   or display.GetItemText(index, name) != display.activeColumns[name].getText(row)
                   or any(display.GetItem(index, column).GetImage() != display.activeColumns[column].getImageId(row)
                          for column in (state, icon))
                   for index, (visible, row) in enumerate(zip(display.implants or (), effective)))):
        raise stale_view()
    return dict(fit=[dict(type_id=row.itemID, active=row.active) for row in local],
                character=[dict(type_id=row.itemID, active=row.active) for row in character])


def capture_targeting_projection(frame, fit, stale_view):
    """Copy the selected fit's painter only after the stock Projected pane agrees."""
    import wx
    from eos.const import FittingModuleState
    from gui.builtinAdditionPanes.projectedView import DummyEntry, ProjectedView
    from gui.builtinViewColumns.ammo import Ammo
    from gui.builtinViewColumns.baseName import BaseName
    from gui.builtinViewColumns.projectionRange import ProjectionRangeColumn
    from gui.builtinViewColumns.state import State

    additions = frame.additionsPane
    pane = additions.projectedPage
    state, name, ammo, distance = (pane.getColIndex(column)
                                   for column in (State, BaseName, Ammo, ProjectionRangeColumn))
    if (not isinstance(pane, ProjectedView) or additions.notebook.GetSelectedPage() is not pane
            or not pane.IsShownOnScreen() or any(
                column is None or pane.GetColumnWidth(column) <= 0 for column in (state, name, ammo, distance))):
        raise CaptureIssue("unsupported_live_view", "fit.projected_modules",
                           "Select Pyfa's Projected pane with its State, Base Name, Ammo and Projection Range columns.")
    rows = fit.projectedModules
    if len(rows) > 1:
        raise CaptureIssue("unsupported_live_fit", "fit.projected_modules", "Use at most one projected Target Painter II.")
    visible = getattr(pane, "modules", ())
    if (pane.lastFitId != fit.ID or getattr(pane, "originalModules", None) is not rows
            or pane.GetItemCount() != max(len(rows), 1) or len(visible) != len(rows)
            or any(getattr(pane, collection, None) != [] for collection in ("fits", "drones", "fighters"))
            or pane.GetItemData(0) != 0):
        raise stale_view()
    if not rows:
        row = DummyEntry(wx.GetTranslation("Drag an item or fit, or use right-click menu for wormhole effects"))
    else:
        row = rows[0]
        if (row.owner is not fit or not row.projected or type(row.ID) is not int or row.ID <= 0
                or row.itemID != 19806 or row.chargeID is not None or row.baseItemID is not None
                or row.mutaplasmidID is not None or row.spoolType is not None or row.spoolAmount is not None
                or row.forceReload is not None
                or row.state not in (FittingModuleState.ACTIVE, FittingModuleState.OFFLINE)
                or row.projectionRange not in (None, 10000)):
            raise CaptureIssue("unsupported_live_fit", "fit.projected_modules",
                               "Use an uncharged active or disabled Target Painter II with its range unset or 10,000 m.")
        if visible[0] is not row:
            raise stale_view()
    if pane.get(0) is not (row if rows else None):
        raise stale_view()
    for column in (state, name, ammo, distance):
        item = pane.GetItem(0, column)
        renderer = pane.activeColumns[column]
        if item.GetText() != renderer.getText(row) or item.GetImage() != renderer.getImageId(row):
            raise stale_view()
    if not rows:
        return []
    return [dict(type_id=row.itemID, charge_type_id=None,
                 state="active" if row.state == FittingModuleState.ACTIVE else "offline",
                 range_m=None if row.projectionRange is None else 10000)]


MAX_CARGO_STACKS = 128
KESTREL_MISSILES = (210, 211)


def valid_missile_stack(item_id, amount):
    return (type(item_id) is int and item_id in KESTREL_MISSILES
            and type(amount) is int and 0 <= amount <= 4_294_967_295)


def capture_active_fit(app, wx, profile, *, allow_caracal=False, allow_vexor=False, allow_kestrel_heat=False,
                       allow_kestrel_cargo=False, allow_caracal_defaults=False,
                       allow_crystal_implants=False, projected_targeting=False, include_crystal_fit_order=False):
    """Copy the completed visible fit and its calculation inputs on the wx lane."""
    import eos.config
    import eos.db
    from eos.const import FittingModuleState, FittingSlot, FitSystemSecurity, ImplantLocation
    from eos.saveddata.module import Module, Rack
    from gui.builtinViewColumns.ammo import Ammo
    from gui.builtinViewColumns.baseName import BaseName
    from gui.builtinViewColumns.state import State
    from gui.builtinViews.fittingView import FittingView
    from service.character import UpdateAPIThread
    from service.fit import Fit

    def pending_work(all_five=False, pilot=None):
        if any(isinstance(thread, UpdateAPIThread) for thread in threading.enumerate()):
            raise CaptureIssue("desktop_busy", "fit.pilot", "Pyfa is still synchronizing skills. Retry when it finishes.", True)
        pending = (all_five_capture_has_pending_work(session, pilot) if all_five
                   else session_has_pending_work(session, check_dirty_skills=False))
        if pending:
            raise CaptureIssue("desktop_busy", "profile", "Pyfa has pending session work.", True)

    def refreshing():
        return CaptureIssue("desktop_busy", "fit", "The selected fitting view is still updating. Retry capture.", True)

    frame = app.GetTopWindow()
    if frame is None or not frame.IsShownOnScreen():
        raise CaptureIssue("desktop_unavailable", "profile", "The Pyfa window is unavailable.", True)
    session = eos.db.saveddata_session
    with eos.db.sd_lock, session.no_autoflush:
        if other_editors_open(frame, wx) or notes_have_pending_edit(frame, profile):
            raise CaptureIssue("desktop_pending_edit", "profile", "Finish or dismiss the open Pyfa editor before capture.", True)
        switch = frame.fitMultiSwitch
        view = switch.GetSelectedPage()
        fit_id = frame.getActiveFit()
        if not isinstance(view, FittingView) or fit_id is None:
            pending_work()
            raise CaptureIssue("no_active_fit", "fit", "Select a saved fit in Pyfa.", True)
        if not view.IsShownOnScreen() or view.mods is None or view.GetItemCount() != len(view.mods):
            pending_work()
            raise refreshing()
        if len(view.mods) > 24 or switch.GetPageCount() > 32:
            pending_work()
            raise CaptureIssue("resource_limit", "fit", "Capture is limited to 24 fitting rows and 32 tabs.")
        displayed = [(row, mod) for row, mod in enumerate(view.mods)
                     if isinstance(mod, Module) and not isinstance(mod, Rack)]
        fit = next((mod.owner for _, mod in displayed if not mod.isEmpty), None)
        if allow_caracal and fit is None and displayed:
            owner = displayed[0][1].owner
            if owner is not None and owner.shipID == 621:
                fit = owner
        caracal = allow_caracal and not projected_targeting and fit is not None and fit.ID == fit_id and fit.shipID == 621
        vexor = allow_vexor and not projected_targeting and fit is not None and fit.ID == fit_id and fit.shipID == 626
        # Fit.character can create and commit a built-in pilot if the relationship is absent.
        pilot = fit._Fit__character if fit is not None else None
        crystal = (allow_crystal_implants and not projected_targeting and fit is not None and fit.ID == fit_id and fit.shipID == 602
                   and pilot is not None and bool(fit.implants or pilot.implants))
        kestrel_heat = (allow_kestrel_heat and not (crystal or projected_targeting) and fit is not None and fit.ID == fit_id and fit.shipID == 602
                        and pilot is not None and pilot.savedName == "All 5")
        read_only = caracal or vexor or kestrel_heat or crystal or projected_targeting
        pending_work(read_only, pilot)
        if fit is None:
            detail = ("Select a qualified Kestrel, Caracal or Vexor." if allow_vexor
                      else "Select the qualified Kestrel or rocket-only Caracal.")
            raise CaptureIssue("unsupported_live_fit", "fit", detail)
        if fit.ID != fit_id or not fit.calculated:
            raise refreshing()
        if projected_targeting and fit.shipID != 602:
            raise CaptureIssue("unsupported_live_fit", "fit", "Select the qualified capacitor Kestrel for projected targeting capture.")
        slot_count = 17 if caracal else 16 if vexor else 13
        if (not read_only and fit.shipID != 602) or len(fit.modules) != slot_count:
            detail = ("Capture covers the qualified 13-slot Kestrel, rocket-only Caracal or archived Vexor." if allow_vexor
                      else "Capture covers the 13-slot Kestrel loadout or a Caracal with five high slots and only local Rocket Launcher I.")
            raise CaptureIssue("unsupported_live_fit", "fit.modules", detail)
        damage_pattern = fit.damagePattern
        security = fit.getSystemSecurity()
        implant_source = fit.implantLocation
        explicit_damage_pattern = (fit._Fit__builtinDamagePatternID is not None
                                   or fit._Fit__userDamagePattern is not None)
        default_caracal = caracal and allow_caracal_defaults and fit.systemSecurity is None
        use_high_security = read_only and not default_caracal
        qualified_security = FitSystemSecurity.HISEC if use_high_security else FitSystemSecurity.NULLSEC
        qualified_implants = ((ImplantLocation.CHARACTER, ImplantLocation.FIT) if crystal
                              else (ImplantLocation.FIT,) if use_high_security else (ImplantLocation.CHARACTER,))
        if (fit.mode or fit.booster or fit.ignoreRestrictions or fit.pilotSecurity is not None
                or implant_source not in qualified_implants or security != qualified_security
                or damage_pattern.ID != -1 or fit.targetProfile is not None
                or fit._Fit__userDamagePattern is not None
                or fit._Fit__builtinDamagePatternID not in (None, -1)):
            sources = " or ".join(source.name.lower() for source in qualified_implants)
            raise CaptureIssue("unsupported_fit_settings", "fit.settings",
                               f"Effective settings are {FitSystemSecurity(security).name.lower()} with {ImplantLocation(implant_source).name.lower()} implants. "
                               f"Capture requires {qualified_security.name.lower()}, {sources} implants, default profiles and fitting restrictions.")
        options = Fit.getInstance().serviceFittingOptions
        if fit.factorReload or not local_capture_options(options):
            raise CaptureIssue("unsupported_fit_settings", "fit.settings", "Capture requires local pilot and damage choices, reload off, strict skills and default spool.")
        kestrel_cargo = allow_kestrel_cargo and not read_only and bool(fit.cargo)
        if ((fit.cargo and not (caracal or vexor or kestrel_cargo)) or (fit.drones and not vexor) or (fit.implants and not crystal)
                or (fit.projectedModules and not projected_targeting)
                or any((fit.fighters, fit.boosters, fit.commandLinks,
                 fit.projectedFitDict, fit.commandFitDict,
                 fit.projectedDrones, fit.projectedFighters))
                or session.connection().exec_driver_sql("SELECT EXISTS(SELECT 1 FROM overrides)").scalar()):
            raise CaptureIssue("unsupported_profile_input", "fit", "Capture covers local modules and charges without extra equipment, projections, boosts or game data overrides.")
        cargo = None
        if caracal or vexor or kestrel_cargo:
            if len(fit.cargo) > MAX_CARGO_STACKS:
                raise CaptureIssue("resource_limit", "fit.cargo", "Capture supports up to 128 cargo stacks.")
            if kestrel_cargo and any(not valid_missile_stack(stack.itemID, stack.amount) for stack in fit.cargo):
                raise CaptureIssue("unsupported_profile_input", "fit.cargo",
                                   "Kestrel capture supports loose Scourge and Inferno Light Missiles with nonnegative integer quantities.")
            if not kestrel_cargo and any(not isinstance(stack.amount, int) or not 0 <= stack.amount <= 4_294_967_295 for stack in fit.cargo):
                raise CaptureIssue("unsupported_profile_input", "fit.cargo", "Capture requires bounded integer cargo quantities.")
            if caracal and any(stack.itemID != 2512 for stack in fit.cargo):
                raise CaptureIssue("unsupported_profile_input", "fit.cargo", "Caracal ammunition capture supports optional Mjolnir Rocket cargo.")
            cargo = [dict(type_id=stack.itemID, quantity=stack.amount) for stack in fit.cargo]
        drones = None
        if vexor:
            if (len(fit.drones) != 1
                    or any(drone.projected or drone.mutaplasmidID is not None or drone.baseItemID is not None
                           or drone.projectionRange is not None or drone.amount != 5 or drone.amountActive not in (0, 5)
                           for drone in fit.drones)):
                raise CaptureIssue("unsupported_fit_shape", "fit.drones", "Use one unmodified local stack of five Hobgoblin I, all stowed or deployed.")
            drones = [dict(type_id=drone.itemID, quantity=drone.amount, active_quantity=drone.amountActive)
                      for drone in fit.drones]

        ammo_column = view.getColIndex(Ammo)
        name_column = view.getColIndex(BaseName)
        state_column = view.getColIndex(State)
        if None in (ammo_column, name_column, state_column):
            raise CaptureIssue("unsupported_live_view", "fit", "Enable the Ammo, Base Name and State columns in the Pyfa fitting view.")
        if sorted(mod.position for _, mod in displayed) != list(range(slot_count)):
            raise refreshing()
        rows_by_position = {mod.position: (row, mod) for row, mod in displayed}
        modules = []
        next_slot_index = {}
        for pos, mod in enumerate(fit.modules):
            row, visible = rows_by_position[pos]
            if mod is not visible or mod.position != pos:
                raise refreshing()
            if not read_only and pos >= 10:
                if not mod.isEmpty or mod.slot != FittingSlot.RIG:
                    raise CaptureIssue("unsupported_live_fit", "fit.modules", "Capture requires the three empty rig slots.")
                continue
            if (not read_only and mod.isEmpty
                    or not mod.isEmpty and (mod.projected or mod.mutaplasmidID is not None or mod.baseItemID is not None
                                            or mod.spoolType is not None or mod.spoolAmount is not None
                                            or mod.forceReload is not None or mod.projectionRange is not None)):
                raise CaptureIssue("unsupported_module_shape", "fit.modules", "Capture requires ordinary local modules with default firing settings.")
            if (view.GetItemText(row, ammo_column) != view.activeColumns[ammo_column].getText(mod)
                    or view.GetItemText(row, name_column) != view.activeColumns[name_column].getText(mod)
                    or view.GetItem(row, state_column).GetImage() != view.activeColumns[state_column].getImageId(mod)):
                raise refreshing()
            slot_index = next_slot_index.get(mod.slot, 0)
            next_slot_index[mod.slot] = slot_index + 1
            if mod.isEmpty:
                continue
            if caracal and (mod.slot != FittingSlot.HIGH or mod.itemID != 10629
                            or mod.chargeID not in (None, 2512)
                            or mod.state not in (FittingModuleState.OFFLINE, FittingModuleState.ONLINE,
                                                 FittingModuleState.ACTIVE)):
                raise CaptureIssue("unsupported_live_fit", "fit.modules", "Caracal ammunition capture supports Rocket Launcher I with optional Mjolnir Rocket in any high slot, active, online or offline.")
            if kestrel_heat and (mod.slot != FittingSlot.HIGH or slot_index >= 3 or mod.itemID != 499
                                 or mod.chargeID != 210 or mod.state not in (
                                     FittingModuleState.ACTIVE, FittingModuleState.OVERHEATED)):
                raise CaptureIssue("unsupported_live_fit", "fit.modules", "Kestrel Heat requires three active or overheated Light Missile Launcher I loaded with Scourge Light Missile in high slots 0 through 2.")
            modules.append(dict(type_id=mod.item.ID, charge_type_id=mod.charge.ID if mod.charge else None,
                                state=int(mod.state), slot_index=slot_index))
        if caracal and next_slot_index != {FittingSlot.HIGH: 5, FittingSlot.MED: 5,
                                          FittingSlot.LOW: 4, FittingSlot.RIG: 3}:
            raise CaptureIssue("unsupported_live_fit", "fit.modules", "Caracal capture requires the standard physical racks.")
        if vexor and next_slot_index != {FittingSlot.HIGH: 4, FittingSlot.MED: 4,
                                        FittingSlot.LOW: 5, FittingSlot.RIG: 3}:
            raise CaptureIssue("unsupported_live_fit", "fit.modules", "Vexor capture requires the standard physical racks.")
        kestrel_racks = {FittingSlot.HIGH: 4, FittingSlot.MED: 4, FittingSlot.LOW: 2, FittingSlot.RIG: 3}
        if crystal and next_slot_index != kestrel_racks:
            raise CaptureIssue("unsupported_live_fit", "fit.modules", "Crystal capture requires the standard physical racks.")
        if projected_targeting and next_slot_index != kestrel_racks:
            raise CaptureIssue("unsupported_live_fit", "fit.modules",
                               "Projected targeting capture requires the standard physical Kestrel racks.")
        if kestrel_heat:
            from gui.builtinViewColumns.heat import Heat

            if len(modules) != 3 or next_slot_index != kestrel_racks:
                raise CaptureIssue("unsupported_live_fit", "fit.modules", "Kestrel Heat requires the standard physical racks and all three qualified launchers.")
            column = view.getColIndex(Heat)
            if column is None or view.GetColumnWidth(column) <= 0:
                raise CaptureIssue("unsupported_live_view", "fit", "Enable the Heat column in the Pyfa fitting view.")
            # Heat.getText calls the fit service. It can initialize and commit an unopened fit.
            if not getattr(fit, "inited", False) or view.getActiveFit() != fit_id or any(
                    view.GetItemText(row, column) != view.activeColumns[column].getText(module)
                    for row, module in displayed):
                raise refreshing()

        if fit.characterID is None:
            raise CaptureIssue("unsupported_pilot", "fit.pilot", "Select Pyfa's built-in All 5 for a read-only capture or the qualified custom pilot for the four-launcher Kestrel.")
        if frame.charSelection.getActiveCharacter() != fit.characterID:
            raise refreshing()
        if (pilot is None or fit.characterID != pilot.ID or pilot.alphaCloneID is not None
                or (pilot.implants and not crystal)
                or (pilot.savedName != "All 5" if read_only and not crystal else pilot.savedName in ("All 0", "All 5"))):
            if crystal:
                raise CaptureIssue("unsupported_pilot", "fit.pilot", "Crystal capture requires a custom saved All 5 pilot without clone limits.")
            raise CaptureIssue("unsupported_pilot", "fit.pilot", "Capture requires the built-in All 5 pilot for a read-only capture or the qualified custom pilot for the four-launcher Kestrel, without implants or clone limits.")
        if len(pilot.skills) > 1000 or any(len(name.encode("utf-8")) > 512 for name in (fit.name, pilot.name)):
            raise CaptureIssue("resource_limit", "fit", "The live pilot or name exceeds the capture limit.")
        captured_pilot, pilot_skill_edits, unlearned_skills = capture_skill_levels(pilot)
        if read_only and (pilot.defaultLevel != 5 or pilot_skill_edits or unlearned_skills
                          or any(level != 5 for level in captured_pilot["skill_levels"].values())):
            raise CaptureIssue("unsupported_pilot", "fit.pilot", "Read-only capture requires effective All 5 levels.")
        if frame.charSelection.charChoice.GetStringSelection() != pilot.name:
            raise refreshing()
        implants = capture_crystal_implants(frame, fit, pilot, refreshing) if crystal else None
        if implants is not None and include_crystal_fit_order:
            # Character.checkRequirements walks the original list. The pane sorts a copy.
            implants["fit_order"] = [row.itemID for row in fit.implants]
        projections = capture_targeting_projection(frame, fit, refreshing) if projected_targeting else None
        settings = dict(security=FitSystemSecurity(security).name.lower(),
                        default_security=fit.systemSecurity is None,
                        implant_source=ImplantLocation(implant_source).name.lower(),
                        default_damage_pattern=not explicit_damage_pattern,
                        factor_reload=fit.factorReload,
                        strict_skill_levels=eos.config.settings["strictSkillLevels"],
                        spool_scale=eos.config.settings["globalDefaultSpoolupPercentage"],
                        incoming_damage_weights=[damage_pattern.emAmount, damage_pattern.thermalAmount,
                                                 damage_pattern.kineticAmount, damage_pattern.explosiveAmount])
        open_fit_ids = [page.activeFitID for page in map(switch.GetPage, range(switch.GetPageCount()))
                        if isinstance(page, FittingView) and page.activeFitID is not None]
        pending_work(read_only, pilot)
        capture = dict(fit_id=fit_id, ship_type_id=fit.shipID, title=fit.name, modules=modules,
                       pilot_id=pilot.ID, pilot_name=pilot.savedName, open_fit_ids=open_fit_ids,
                       pilot=captured_pilot, details=dict(skill_edits=pilot_skill_edits,
                                                          unlearned_skill_ids=unlearned_skills, settings=settings))
        if cargo is not None:
            capture["cargo"] = cargo
        if vexor:
            capture["drones"] = drones
        if kestrel_heat:
            capture["kestrel_heat"] = True
        if implants is not None:
            capture["crystal_implants"] = implants
        if projections is not None:
            capture["targeting_projections"] = projections
        return capture


def visible_fit_frame(app):
    frame = app.GetTopWindow()
    if frame is None or not frame.IsShownOnScreen():
        raise CaptureIssue("desktop_unavailable", "profile", "The Pyfa window is unavailable.", True)
    return frame


def inspect_live_tabs(app):
    """Observe only the actual wx fit notebook. Do not load or calculate fits."""
    frame = visible_fit_frame(app)
    notebook = frame.fitMultiSwitch
    count = notebook.GetPageCount()
    if count > 32:
        raise CaptureIssue("resource_limit", "tabs", "Inspect up to 32 open Pyfa tabs.")
    pages = [notebook.GetPage(index) for index in range(count)]
    selected_index = notebook.GetSelection()
    selected_page = notebook.GetSelectedPage()
    if selected_index is None:
        consistent = selected_page is None
    else:
        consistent = (0 <= selected_index < len(pages) and selected_page is pages[selected_index]
                      and selected_page.IsShownOnScreen())
    tab_fit_ids = [getattr(page, "getActiveFit", lambda: None)() for page in pages]
    active_fit_id = frame.getActiveFit()
    indexed_fit_id = tab_fit_ids[selected_index] if consistent and selected_index is not None else None
    if not consistent or active_fit_id != indexed_fit_id:
        raise CaptureIssue("desktop_busy", "tabs", "The selected Pyfa tab is updating. Retry inspection.", True)
    return dict(tab_fit_ids=tab_fit_ids, selected_index=selected_index, active_fit_id=active_fit_id)


def inspect_damage_patterns(tabs):
    """Read the running service and already loaded fit on the same wx callback."""
    import math
    import eos.db
    from eos.saveddata.fit import Fit as SavedFit
    from service.fit import Fit

    def pattern(value):
        weights = [getattr(value, axis + "Amount") for axis in ("em", "thermal", "kinetic", "explosive")]
        if any(type(w) not in (float, int) or not math.isfinite(w) or w < 0 for w in weights):
            raise CaptureIssue("invalid_damage_pattern", "damage_patterns",
                               "Pyfa's incoming damage weights must be finite and nonnegative.")
        name = value.rawName
        if name is not None and not isinstance(name, str):
            raise CaptureIssue("invalid_damage_pattern", "damage_patterns", "Pyfa's damage pattern name must be text.")
        if name is not None and (len(name) > 4096 or len(name.encode("utf-8")) > 4096):
            raise CaptureIssue("resource_limit", "damage_patterns", "A damage pattern name exceeds 4096 UTF-8 bytes.")
        return dict(id=value.ID, raw_name=name, incoming_damage_weights=weights)

    fit_id = tabs["active_fit_id"]
    session = eos.db.saveddata_session
    with eos.db.sd_lock, session.no_autoflush:
        service = Fit.getInstance()
        active = None
        if fit_id is not None:
            # getFit can initialize a fit or remove an invalid one. Never activate
            # a tab or call switchFit, which can persist the service selection.
            fit = session.identity_map.get(session.identity_key(SavedFit, fit_id))
            if fit is None or fit.ID != fit_id or not fit.calculated:
                raise CaptureIssue("desktop_busy", "damage_patterns",
                                   "The active fit is updating. Retry inspection.", True)
            active = dict(fit_id=fit_id, **pattern(fit.damagePattern))
        return dict(use_global_damage_pattern=service.serviceFittingOptions["useGlobalDamagePattern"],
                    service=None if service.pattern is None else pattern(service.pattern), active=active)


def bounded_fit_text(db, rowid, column, encoding, storage_limit, utf8_limit):
    """Read a verified TEXT column in the caller's snapshot, including embedded NULs."""
    # The storage length can be twice the wire length for UTF-16 ASCII.
    # Inspect it before allocating a Python string, even on SQLite builds
    # without octet_length. The public bound is always in UTF-8 bytes.
    with db.blobopen("fits", column, rowid, readonly=True) as data:
        if len(data) > storage_limit:
            raise OverflowError
        text = data.read().decode(encoding)
    if utf8_limit is not None and len(text.encode("utf-8")) > utf8_limit:
        raise OverflowError
    return text


def stored_notes(db, fit_id, utf8_limit=None):
    row = db.execute("SELECT fits.rowid, typeof(notes), encoding FROM fits CROSS JOIN pragma_encoding "
                     "WHERE ID=?", (fit_id,)).fetchone()
    if row is None:
        raise LookupError
    rowid, kind, encoding = row
    if kind == "null":
        return None
    if kind != "text":
        raise ValueError
    storage_limit = 2 * (SELECTION_NOTE_BYTES if utf8_limit is None else utf8_limit)
    return bounded_fit_text(db, rowid, "notes", encoding, storage_limit, utf8_limit)


def notes_reply_limit():
    return CaptureIssue("resource_limit", "notes", "The Notes observation exceeds the 16 KiB managed reply limit.")


def inspect_notes_label(app, notes):
    from gui.utils.numberFormatter import formatAmount
    from service.fit import Fit

    pane = app.GetTopWindow().additionsPane
    notebook = pane.notebook
    index = notebook.GetPageIndex(pane.notes)
    tabs = notebook.tabs_container.tabs
    if (index is None or not 0 <= index < len(tabs) or notebook.GetPage(index) is not pane.notes
            or pane.notes.lastFitId != notes["fit_id"]):
        raise CaptureIssue("desktop_busy", "notes", "The Notes tab is changing. Retry inspection.", True)
    mode = Fit.getInstance().serviceFittingOptions["additionsLabels"]
    if type(mode) not in (bool, int) or mode not in (0, 1, 2):
        raise CaptureIssue("unsupported_profile_settings", "notes", "Unrecognized Additions tab label setting.")

    # Calling NotesView.getTabExtraText can initialize a fit through Fit.getFit.
    # Use its formatter on the text already observed, without refreshing the tab.
    count = len(notes["text"])
    extra = " ({})".format(formatAmount(count, 2, 0, 3)) if count and mode else ""
    return dict(mode=("none", "active", "all")[mode], character_count=count,
                extra_text=extra, displayed_extra_text=tabs[index].extraText)


def inspect_tab_notes(app, profile, tabs):
    fit_id = tabs["active_fit_id"]
    if fit_id is None:
        return dict(state="no_active_fit")
    frame = app.GetTopWindow()
    view = getattr(getattr(frame, "additionsPane", None), "notes", None)
    if view is None or view.lastFitId != fit_id:
        raise CaptureIssue("desktop_busy", "notes", "The Notes editor is updating for the active fit. Retry inspection.", True)
    editor = view.editNotes
    if editor.GetLastPosition() > MAX_REPLY_LINE:
        raise notes_reply_limit()
    displayed = editor.GetValue()
    if len(displayed.encode("utf-8")) > MAX_REPLY_LINE:
        raise notes_reply_limit()
    try:
        with closing(sqlite3.connect((profile / "saveddata.db").as_uri() + "?mode=ro", uri=True, timeout=.1)) as database:
            database.execute("BEGIN")
            committed = stored_notes(database, fit_id, MAX_REPLY_LINE)
    except LookupError as error:
        raise CaptureIssue("desktop_busy", "notes", "The active fit's committed Notes row is unavailable.", True) from error
    except OverflowError as error:
        raise notes_reply_limit() from error
    except UnicodeError as error:
        raise CaptureIssue("invalid_fit_notes", "notes", "The active fit's committed Notes cannot be decoded.") from error
    except ValueError as error:
        raise CaptureIssue("invalid_fit_notes", "notes", "The active fit's committed Notes are not stored as text.") from error
    except sqlite3.OperationalError as error:
        if (getattr(error, "sqlite_errorcode", 0) & 0xff) in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED):
            raise CaptureIssue("desktop_busy", "notes", "The committed Notes row is busy. Retry inspection.", True) from error
        raise
    return dict(state="active", fit_id=fit_id, visible=editor.IsShownOnScreen(),
                text=displayed, committed_text=committed, save_scheduled=view.changeTimer.IsRunning(),
                differs_from_committed=displayed != (committed or ""))


# Stored Pyfa rows are in low, medium, high and rig order. Include the dummy
# slots because Pyfa's first fill writes any missing or excess positions.
SELECTION_KESTREL = (
    (12274, None, 0, None), (2046, None, 0, None),
    (439, None, 1, None), (399, None, 1, None), (1195, None, 0, None), (377, None, 0, None),
    *((499, 210, 1, None),) * 4,
    *((None, None, 0, 4),) * 3,
)
SELECTION_KESTREL_INFERNO = (*SELECTION_KESTREL[:6], (499, 211, 1, None), *SELECTION_KESTREL[7:])
SELECTION_HERALD = tuple((None, None, 0, slot) for slot in (1,) * 5 + (2,) * 5 + (3,) * 2 + (4,) * 2)
SELECTION_LAYOUT = ("Use a filled bare Herald or the filled 13-slot Kestrel with four active Light Missile Launcher I, "
                    "Scourge and empty rigs. A Kestrel without projections may use Inferno in the first "
                    "launcher, an explicit Uniform damage pattern or both.")
SELECTION_NOTE_BYTES = 65_536
SELECTION_NAME_BYTES = 4096


def selection_note_round_trips(database, fit_id):
    try:
        note = stored_notes(database, fit_id, SELECTION_NOTE_BYTES)
    except (LookupError, OverflowError, ValueError):
        return False
    # Pinned wx replaces CR and CRLF with LF and truncates at an embedded NUL.
    return note is not None and "\r" not in note and "\0" not in note


def selection_local_layout(database, fit_id, hull, *, local_kestrel=False, allow_kestrel_cargo=False):
    fit = database.execute(
        """
        SELECT f.characterID FROM fits f JOIN characters c ON c.ID = f.characterID
        WHERE f.ID = ? AND f.shipID = ? AND f.modeID IS NULL AND NOT f.booster
          AND f.ignoreRestrictions IS NOT TRUE AND f.implantLocation = 1
          AND f.damagePatternID IS NULL
          AND (f.builtinDamagePatternID IS NULL OR (? AND f.builtinDamagePatternID = -1))
          AND f.targetResistsID IS NULL AND f.builtinTargetResistsID IS NULL
          AND c.defaultLevel = 3 AND c.alphaCloneID IS NULL
          AND NOT EXISTS (SELECT 1 FROM charImplants WHERE charID = c.ID)
        """, (fit_id, hull, local_kestrel)).fetchone()
    if fit is None or any(database.execute(f"SELECT 1 FROM {table} WHERE fitID=? LIMIT 1", (fit_id,)).fetchone()
                          for table in ("drones", "fighters", "boosters", "fitImplants", "commandLinks")):
        return False
    allow_hold = local_kestrel and allow_kestrel_cargo
    # Keep malformed TEXT and BLOB cells out of the UI thread's result set.
    cargo = database.execute(
        """SELECT CASE WHEN typeof(itemID)='integer' THEN itemID END,
                  CASE WHEN typeof(amount)='integer' THEN amount END
           FROM cargo WHERE fitID=? LIMIT ?""",
        (fit_id, MAX_CARGO_STACKS + 1 if allow_hold else 1)).fetchall()
    if cargo and (not allow_hold or len(cargo) > MAX_CARGO_STACKS
                  or any(not valid_missile_stack(*row) for row in cargo)):
        raise CaptureIssue("unsupported_selection_fit", "fit_id",
                           "Select a fit without cargo or a local Kestrel with up to 128 Scourge or Inferno Light Missile "
                           "stacks. Use whole quantities from 0 to 4294967295 and a desktop with Kestrel cargo support.")
    if database.execute("SELECT 1 FROM commandFits WHERE boostedID=? LIMIT 1", (fit_id,)).fetchone():
        return False
    expected = SELECTION_KESTREL if hull == 602 else SELECTION_HERALD
    rows = database.execute(
        """
        SELECT position, itemID, chargeID, state, dummySlot,
               projected OR baseItemID IS NOT NULL OR mutaplasmidID IS NOT NULL
               OR spoolType IS NOT NULL OR spoolAmount IS NOT NULL OR projectionRange IS NOT NULL
               OR EXISTS (SELECT 1 FROM mutators WHERE moduleID=modules.ID)
        FROM modules WHERE fitID=? LIMIT ?
        """, (fit_id, len(expected) + 1)).fetchall()
    rows.sort(key=lambda row: row[0] if type(row[0]) is int else -1)
    if local_kestrel and len(rows) == len(expected) and rows[6][2] == 211:
        expected = SELECTION_KESTREL_INFERNO
    return rows == [(position, *module, 0) for position, module in enumerate(expected)]


def selection_layout_is_qualified(database, fit_id, hull, *, allow_kestrel_cargo=False):
    if database.execute("SELECT 1 FROM overrides LIMIT 1").fetchone():
        return False
    projected = database.execute(
        "SELECT sourceID, amount, active, projectionRange FROM projectedFits WHERE victimID=? LIMIT 2",
        (fit_id,)).fetchall()
    if not selection_local_layout(database, fit_id, hull, local_kestrel=hull == 602 and not projected,
                                  allow_kestrel_cargo=allow_kestrel_cargo):
        return False
    if not projected:
        return True
    # The saved Kestrel can keep the same inactive bare Herald projection
    # used by the stock Open Fit in New Tab menu. No recursive projection.
    if hull != 602 or len(projected) != 1 or projected[0][1:] != (1, 0, None):
        return False
    source_id = projected[0][0]
    return (selection_local_layout(database, source_id, 97793)
            and database.execute("SELECT 1 FROM projectedFits WHERE victimID=? LIMIT 1", (source_id,)).fetchone() is None)


class LiveFitSelection:
    """One current intent and one completed outcome on the owning wx lane."""

    def __init__(self):
        self.armed = None
        self.receipt = None

    def inspect(self, app):
        tabs = inspect_live_tabs(app)
        if self.armed is None or self.armed[1] != tabs:
            self.armed = (secrets.token_hex(16), tabs)
        return dict(tabs=tabs, selection_token=self.armed[0])

    def select(self, command, app, wx, profile, cancelled, allow_kestrel_cargo=False):
        import eos.db
        from gui.builtinShipBrowser.events import FitSelected
        from service.fit import Fit

        token = command["operation_id"].removeprefix("live-selection-")
        fit_id = command["fit_id"]
        with eos.db.sd_lock:
            if self.receipt is not None and token == self.receipt[0]:
                if fit_id != self.receipt[1]["fit_id"]:
                    raise CaptureIssue("selection_token_conflict", "selection_token",
                                       "This token already selected a different fit.")
                return self.receipt[1] | {"replayed": True}
            if self.armed is None or token != self.armed[0]:
                raise CaptureIssue("stale_tab_selection", "selection_token",
                                   "Read inspect_live_tabs again before selecting a fit.", True)
            tabs = inspect_live_tabs(app)
            if tabs != self.armed[1]:
                self.armed = None
                raise CaptureIssue("stale_tab_selection", "selection_token",
                                   "The notebook changed. Read inspect_live_tabs again.", True)
            already_selected = tabs["active_fit_id"] == fit_id
            opening = fit_id not in tabs["tab_fit_ids"]
            if opening and len(tabs["tab_fit_ids"]) == 32:
                raise CaptureIssue("resource_limit", "tabs", "Close a tab before opening another saved fit.")
            if cancelled.is_set():
                raise CaptureIssue("cancelled", "selection_token", "Cancelled before fit selection.", True)
            connection = (profile / "saveddata.db").as_uri() + "?mode=ro"
            read_deadline = time.monotonic() + .2
            try:
                with closing(sqlite3.connect(connection, uri=True, timeout=.1)) as db:
                    db.set_progress_handler(lambda: cancelled.is_set() or time.monotonic() >= read_deadline, 1000)
                    db.execute("BEGIN")
                    row = db.execute("SELECT shipID FROM fits WHERE ID=?", (fit_id,)).fetchone()
                    if row is None:
                        raise CaptureIssue("fit_not_found", "fit_id", "No committed fit has this ID.")
                    if row[0] not in (602, 97793):
                        raise CaptureIssue("unsupported_selection_fit", "fit_id", SELECTION_LAYOUT)
                    if not already_selected:
                        frame = check_edit_controls(app, wx, profile, action="fit selection", database=db)
                        options = Fit.getInstance().serviceFittingOptions
                        if options["useGlobalCharacter"] or options["useGlobalDamagePattern"]:
                            raise CaptureIssue("unsupported_selection_settings", "profile",
                                               "Disable global pilot and damage pattern before selecting a fit.")
                        if selection_would_rewrite_null_notes(frame, profile, fit_id, database=db):
                            raise CaptureIssue("desktop_pending_edit", "fit.notes",
                                               "Pyfa would rewrite NULL notes while selecting this fit.", True)
                        if not selection_note_round_trips(db, fit_id):
                            raise CaptureIssue("unsupported_selection_fit", "fit.notes",
                                               "Selection requires at most 64 KiB of UTF-8 notes with LF line breaks.")
                    if not selection_layout_is_qualified(db, fit_id, row[0], allow_kestrel_cargo=allow_kestrel_cargo):
                        raise CaptureIssue("unsupported_selection_fit", "fit_id", SELECTION_LAYOUT)
            except sqlite3.OperationalError as error:
                code = getattr(error, "sqlite_errorcode", 0) & 0xff
                if code == sqlite3.SQLITE_INTERRUPT:
                    if cancelled.is_set():
                        raise CaptureIssue("cancelled", "selection_token", "Cancelled before fit selection.", True) from error
                    raise CaptureIssue("desktop_busy", "profile", "The saved fit check exceeded its read deadline.",
                                       True) from error
                if code in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED):
                    raise CaptureIssue("desktop_busy", "profile", "The committed Pyfa fit is busy. Retry selection.",
                                       True) from error
                raise
            if cancelled.is_set():
                raise CaptureIssue("cancelled", "selection_token", "Cancelled before fit selection.", True)

            result = dict(fit_id=fit_id, replayed=False, outcome="presentation_unconfirmed", tabs=None)
            self.armed = None
            self.receipt = (token, result)
            if already_selected:
                result.update(outcome="already_selected", tabs=tabs)
                return result
            try:
                frame.GetEventHandler().ProcessEvent(FitSelected(fitID=fit_id, startup=2))
                observed = inspect_live_tabs(app)
                if observed["active_fit_id"] == fit_id:
                    remaining = observed["tab_fit_ids"]
                    if opening:
                        index = observed["selected_index"]
                        remaining = remaining[:index] + remaining[index + 1:]
                    if remaining == tabs["tab_fit_ids"]:
                        result.update(outcome="opened" if opening else "selected", tabs=observed)
            except Exception:
                # A handler can fail after changing the notebook. Keep the
                # consumed token so its retry never dispatches a second event.
                pass
            return result


def live_history(app):
    """Read the same fit command processor as the Pyfa menu without creating one."""
    from service.fit import Fit

    frame = visible_fit_frame(app)
    notebook = frame.fitMultiSwitch
    index, page = notebook.GetSelection(), notebook.GetSelectedPage()
    if (index is None and page is not None) or (index is not None and (
            not 0 <= index < notebook.GetPageCount() or page is None
            or page is not notebook.GetPage(index) or not page.IsShownOnScreen())):
        raise CaptureIssue("desktop_busy", "history", "The selected Pyfa tab is updating. Retry inspection.", True)
    fit_id = frame.getActiveFit()
    processor = Fit.processors.get(fit_id) if fit_id is not None else None
    if processor is None:
        return fit_id, processor, (), None, None, None

    if not 0 <= processor.GetMaxCommands() <= 100:
        raise CaptureIssue("resource_limit", "history", "Inspect at most 100 active fit commands.")
    commands = processor.GetCommands()
    count = len(commands)
    if count > 100:
        raise CaptureIssue("resource_limit", "history", "Inspect at most 100 active fit commands.")
    current = processor.GetCurrentCommand()
    current_index = next((index for index, command in enumerate(commands) if command == current), None)
    can_undo, can_redo = processor.CanUndo(), processor.CanRedo()
    redo_index = 0 if current_index is None else current_index + 1
    if ((current is not None and current_index is None) or (can_undo and current_index is None)
            or (can_redo and redo_index >= count)):
        raise CaptureIssue("desktop_busy", "history", "The active command history is updating. Retry inspection.", True)

    undo = current if can_undo else None
    redo = commands[redo_index] if can_redo else None
    return fit_id, processor, commands, current_index, undo, redo


def history_target(command, direction, index, count):
    target = getattr(command, "rufa_history_target", None)
    return target(direction, index, count) if target is not None else None


def inspect_live_history(app, steps_enabled=False, *, include_commands=False):
    fit_id, _, commands, index, undo, redo = live_history(app)

    def label(command, field):
        name = command.GetName()
        if len(name) > 512 or len(name.encode("utf-8")) > 512:
            raise CaptureIssue("resource_limit", field, "Inspect command names up to 512 UTF-8 bytes.")
        return name

    history = dict(active_fit_id=fit_id, can_undo=undo is not None, can_redo=redo is not None,
                   command_count=len(commands), current_index=index,
                   undo_label=label(undo, "history.undo_label") if undo is not None else None,
                   redo_label=label(redo, "history.redo_label") if redo is not None else None)
    if include_commands:
        entries = []
        for command in commands:
            if command == undo:
                name = history["undo_label"]
            elif command == redo:
                name = history["redo_label"]
            else:
                name = label(command, "history.commands")
            command_type = type(command).__name__
            if not command_type or len(command_type.encode("utf-8")) > 128:
                raise CaptureIssue("resource_limit", "history.commands", "Inspect command types of 1 to 128 UTF-8 bytes.")
            entry = dict(name=name, command_type=command_type)
            operation = getattr(command, "rufa_operation_id", None)
            if operation is not None:
                entry["replacement_operation_id"] = operation
            entries.append(entry)
        history["commands"] = entries
    if steps_enabled:
        for direction, command in (("undo", undo), ("redo", redo)):
            target = history_target(command, direction, index, len(commands))
            if target is not None:
                history[f"{direction}_target"] = dict(token=target, replacement_operation_id=command.rufa_operation_id)
    return history


def language_option(registration):
    if "pyfa_language" not in registration:
        return None
    language = registration["pyfa_language"]
    if not isinstance(language, str) or not re.fullmatch(r"[a-z]{2}_[A-Z]{2}", language):
        raise ValueError("Use a Pyfa interface locale in xx_YY form, such as ja_JP.")
    return language


def startup_language(app, wx, override):
    """Snapshot the catalogs Pyfa actually loaded before the first event loop."""
    import config
    import eos.config

    if override is not None and config.language != override:
        raise RuntimeError("Pyfa did not accept the registered interface language")
    loaded = app.locale.IsLoaded(config.CATALOG)
    return {"ui_override": override, "wx_locale": app.locale.GetCanonicalName(),
            "catalog_loaded": loaded,
            "ui_locale": wx.Translations.Get().GetBestAvailableTranslation(config.CATALOG) if loaded else "en_US",
            "game_data_language": eos.config.lang.removeprefix("_") or "en"}


def logging_options(registration):
    options = registration.get("pyfa_logging", {})
    if not isinstance(options, dict) or options.keys() - {"debug", "level", "allow_dump"}:
        raise ValueError("Invalid Pyfa logging options")
    debug = options.get("debug", False)
    level = options.get("level", "error")
    allow_dump = options.get("allow_dump", False)
    if (type(debug) is not bool or type(allow_dump) is not bool or not isinstance(level, str)
            or not level.isascii() or not level.isalpha() or len(level) > 32):
        raise ValueError("Invalid Pyfa logging options")
    return debug, level, allow_dump


def open_log_size(handler):
    """Observe the installed file handle only. Never open a path supplied by a caller."""
    if handler.stream is None:
        return None
    stat = os.fstat(handler.stream.fileno())
    return stat.st_dev, stat.st_ino, stat.st_size


def live_logging(app, allow_dump, dump):
    """Read the installed handlers. Only the explicit action calls Pyfa's log button."""
    import config
    import logbook
    import requests

    frame = visible_fit_frame(app)
    menu = frame.GetMenuBar()
    tools_visible = menu.FindItemById(menu.devToolsId) is not None
    handlers = config.logging_setup.objects
    levels = {value: name for name, value in config.LOGLEVEL_MAP.items()}
    levels[logbook.NOTSET] = "all"
    console = next((h for h in handlers if type(h) is logbook.StreamHandler), None)
    buffer = next((h for h in handlers if isinstance(h, logbook.FingersCrossedHandler)), None)
    file = buffer._handler if buffer is not None else next(
        (h for h in handlers if isinstance(h, logbook.TimedRotatingFileHandler)), None)
    if file is not None and not isinstance(file, logbook.TimedRotatingFileHandler):
        raise CaptureIssue("desktop_unavailable", "logging", "Pyfa's log handler is not supported.")
    status = dict(debug=config.debug, level=levels[config.loggingLevel],
                  development_tools_visible=tools_visible, log_path=config.logPath,
                  certificate_path=requests.certs.where(), dump_allowed=allow_dump and file is not None,
                  console_level=levels[console.level] if console is not None else None,
                  buffer_capacity=buffer.buffer_size if buffer is not None else None,
                  trigger_level=levels[buffer._level] if buffer is not None else None)
    if dump:
        if not allow_dump:
            raise CaptureIssue("log_dump_disabled", "action", "The operator has not enabled Dump All Logs.")
        if file is None:
            raise CaptureIssue("desktop_unavailable", "logging", "Pyfa only has a console handler. No dump was requested.")
        from gui.builtinPreferenceViews.pyfaLoggingPreferences import OnDumpLogs
        try:
            before = open_log_size(file)
        except (OSError, ValueError) as error:
            raise CaptureIssue("desktop_unavailable", "logging",
                               "Pyfa's log file handle is unavailable. No dump was requested.") from error
        try:
            OnDumpLogs(None)
            after = open_log_size(file)
        except Exception as error:
            raise CaptureIssue("outcome_unknown", "logging",
                               "Pyfa could not confirm Dump All Logs. Check the local log before retrying.") from error
        # Logbook can catch an I/O error without raising it to the button handler.
        if (after is None or not after[2] or (buffer is not None and not buffer.triggered)
                or (before is not None and before[:2] == after[:2] and before[2] >= after[2])):
            raise CaptureIssue("log_dump_unconfirmed", "logging",
                               "Pyfa handled Dump All Logs but the file did not open, grow or release the buffer as expected. "
                               "Some records may remain queued. Check the log location and permissions before another request.")
    status["file_mode"] = (("streaming" if buffer.triggered else "buffering") if buffer is not None
                           else "direct" if file is not None else "console_only")
    status["open_log_path"] = file.stream.name if file is not None and file.stream is not None else None
    status["dump_requested"] = dump
    return status


def serve(reader, writer, wx, app, profile, verifier, library, *, language, vexor_presentation=False, allow_log_dump=False):
    """Serve one bounded request at a time and dispatch on the wx lane."""
    history_steps = all(hasattr(library, f"rufa_live_v1_{name}") for name in ("resolve_history_step", "write_history_step"))
    caracal_copy = hasattr(library, "rufa_live_v1_supports_caracal_copy")
    caracal_defaults = caracal_copy and hasattr(library, "rufa_live_v1_supports_caracal_defaults")
    fit_selection = LiveFitSelection()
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
            line = reader.readline(MAX_REQUEST_LINE + 1)
            incoming.put(line)
            if not line or len(line) > MAX_REQUEST_LINE or not line.endswith(b"\n"):
                return
    threading.Thread(target=read_frames, daemon=True).start()
    pending = []
    handshake = False
    while True:
        line = pending.pop(0) if pending else incoming.get()
        if not line:
            return
        if len(line) > MAX_REQUEST_LINE or not line.endswith(b"\n"):
            return  # Framing is no longer trustworthy.
        try:
            request = json.loads(line)
            if not isinstance(request, dict):
                raise ValueError("Invalid v1 request")
            fields = {"version", "id", "method"}
            if request.get("method") in ("open_saved", "cancel"):
                fields.add("operation_id")
                if request["method"] == "open_saved" and "kestrel_cargo_receipt" in request:
                    if not isinstance(request["kestrel_cargo_receipt"], dict):
                        raise ValueError("Invalid Kestrel cargo receipt")
                    fields.add("kestrel_cargo_receipt")
                elif request["method"] == "open_saved" and "restored_fit_receipt" in request:
                    if not isinstance(request["restored_fit_receipt"], dict):
                        raise ValueError("Invalid restoration receipt")
                    fields.add("restored_fit_receipt")
            elif request.get("method") == "save":
                fields.update(("command", "open", "captured_source_revision", "captured_pilot_revision"))
                if "caracal_defaults" in request:
                    if not caracal_defaults or request["caracal_defaults"] is not True:
                        raise ValueError("Invalid default Caracal copy request")
                    fields.add("caracal_defaults")
            elif request.get("method") == "replace":
                fields.update(("command", "expected_effective_revision", "captured"))
            elif request.get("method") in ("step_replacement_history", "select_live_fit"):
                fields.add("command")
            elif request.get("method") == "capture_active_fit":
                for capability in ("include_caracal_defaults", "include_vexor_drones", "include_kestrel_heat", "include_crystal_implants",
                                   "include_crystal_fit_order", "include_projected_targeting"):
                    if capability in request:
                        if request[capability] is not True:
                            raise ValueError("Invalid read-only capture request")
                        fields.add(capability)
            if (request.get("method") in ("inspect_tab_selection", "inspect_tab_notes", "inspect_tab_notes_label")
                    and "include_damage_patterns" in request):
                if request["include_damage_patterns"] is not True:
                    raise ValueError("Invalid damage pattern request")
                fields.add("include_damage_patterns")
            if request.get("method") in ("select_live_fit", "capture_active_fit") and "include_kestrel_cargo" in request:
                if request["include_kestrel_cargo"] is not True:
                    raise ValueError("Invalid Kestrel cargo request")
                fields.add("include_kestrel_cargo")
            if (set(request) != fields or type(request["version"]) is not int or request["version"] != 1
                    or not isinstance(request["id"], str) or not 1 <= len(request["id"]) <= 128
                    or not isinstance(request["method"], str) or len(request["method"]) > 128):
                raise ValueError("Invalid v1 request")
            if request["method"] in ("open_saved", "cancel"):
                operation = request["operation_id"]
                if (not isinstance(operation, str) or not 1 <= len(operation) <= 96
                        or not all(c.isascii() and (c.isalnum() or c in "-_") for c in operation)):
                    raise ValueError("Invalid operation ID")
            writes = ("save", "replace", "step_replacement_history", "select_live_fit")
            if request["method"] in writes and not isinstance(request["command"],dict):
                raise ValueError("Invalid command")
            if request["method"] == "save" and type(request["open"]) is not bool:
                raise ValueError("Invalid save")
            if request["method"] in writes:
                operation = request["command"].get("operation_id")
                if (not isinstance(operation, str) or not 1 <= len(operation) <= 96
                        or not all(c.isascii() and (c.isalnum() or c in "-_") for c in operation)):
                    raise ValueError("Invalid operation ID")
            if request["method"] == "step_replacement_history":
                command = request["command"]
                if (set(command) != {"profile_generation", "fit_id", "direction", "target", "expected_effective_revision", "operation_id"}
                        or command["direction"] not in ("undo", "redo")
                        or type(command["fit_id"]) is not int or not 0 < command["fit_id"] < 2**63
                        or any(not isinstance(command[key], str) or len(command[key]) != 64
                               for key in ("profile_generation", "target", "expected_effective_revision"))):
                    raise ValueError("Invalid history step")
            if request["method"] == "select_live_fit":
                command = request["command"]
                token = operation.removeprefix("live-selection-")
                if (set(command) != {"fit_id", "operation_id"} or type(command["fit_id"]) is not int
                        or not 0 < command["fit_id"] < 2**63
                        or operation == token or len(token) != 32 or any(c not in "0123456789abcdef" for c in token)):
                    raise ValueError("Invalid saved fit selection")
            if request["method"] == "replace":
                captured = request["captured"]
                keys = {"source_revision","pilot_revision","effective_revision"}
                if (not isinstance(captured,dict) or set(captured) != keys
                        or any(not isinstance(v,str) or len(v) != 64 for v in (*captured.values(),request["expected_effective_revision"]))):
                    raise ValueError("Invalid replacement base")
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
        if request["method"] in writes:
            begun = native_call(library, library.rufa_live_v1_begin, operation.encode())
            if begun["status"] != "ok":
                result["error"] = {"code":begun["code"], "field":begun["field"], "detail":begun["detail"], "retryable":begun["retryable"]}
                done.set()
            else:
                registered = True

        def dispatch():
            try:
                if request["method"] == "open_saved":
                    pending_replace = getattr(app, "rufa_replacement", None)
                    if pending_replace is not None and pending_replace["request"]["command"]["operation_id"] == request["operation_id"]:
                        recover_pending_replace(pending_replace, profile, verifier, library, wx, app, result, done)
                        return
                    open_saved(request["operation_id"], profile, verifier, library, wx, app, result, done,
                               allow_vexor=vexor_presentation, kestrel_receipt=request.get("kestrel_cargo_receipt"),
                               restored_receipt=request.get("restored_fit_receipt"))
                    return
                if request["method"] == "hello":
                    result.update(protocol=1, startup_language=language, capabilities=["status", "save", "open_saved", "shutdown",
                                                           "capture_active_fit", "capture_temporary_skills", "capture_caracal_ammunition",
                                                           "capture_vexor_drones", "capture_kestrel_heat", "capture_crystal_implants",
                                                           "capture_crystal_fit_order", "capture_projected_targeting",
                                                           "replace_active_fit", "inspect_live_tabs", "inspect_live_history",
                                                           "inspect_tab_selection", "select_live_fit", "select_kestrel_copy",
                                                           "kestrel_missile_cargo", "present_kestrel_cargo_copy",
                                                           "present_restored_kestrel_cargo",
                                                           "inspect_tab_notes", "tab_damage_patterns",
                                                           "inspect_tab_notes_label", "inspect_history_commands",
                                                           "inspect_logging"])
                    if allow_log_dump:
                        result["capabilities"].append("dump_logs")
                    if history_steps:
                        result["capabilities"].extend(("inspect_history_targets", "step_replacement_history"))
                    if caracal_copy:
                        result["capabilities"].append("save_caracal_copy")
                    if caracal_defaults:
                        result["capabilities"].extend(("caracal_defaults", "present_restored_caracal"))
                    if vexor_presentation:
                        result["capabilities"].extend(("present_vexor_copy", "present_restored_vexor"))
                elif request["method"] == "inspect_live_tabs":
                    result["tabs"] = inspect_live_tabs(app)
                elif request["method"] in ("inspect_tab_selection", "inspect_tab_notes", "inspect_tab_notes_label"):
                    observation = fit_selection.inspect(app)
                    if request.get("include_damage_patterns"):
                        observation["damage_patterns"] = inspect_damage_patterns(observation["tabs"])
                    if request["method"] != "inspect_tab_selection":
                        observation["notes"] = inspect_tab_notes(app, profile, observation["tabs"])
                        if request["method"] == "inspect_tab_notes_label" and observation["notes"]["state"] == "active":
                            observation["notes_label"] = inspect_notes_label(app, observation["notes"])
                    result.update(observation)
                elif request["method"] == "select_live_fit":
                    result["selection"] = fit_selection.select(
                        request["command"], app, wx, profile, cancelled,
                        request.get("include_kestrel_cargo", False))
                elif request["method"] in ("inspect_logging", "dump_logs"):
                    result["logging"] = live_logging(app, allow_log_dump, request["method"] == "dump_logs")
                elif request["method"] == "inspect_live_history":
                    result["history"] = inspect_live_history(app)
                elif request["method"] == "inspect_history_commands":
                    result["history"] = inspect_live_history(app, history_steps, include_commands=True)
                elif request["method"] == "inspect_history_targets" and history_steps:
                    result["history"] = inspect_live_history(app, True)
                elif request["method"] == "step_replacement_history":
                    if not history_steps:
                        raise CaptureIssue("desktop_unavailable", "history", "The native adapter cannot step Rufa replacement commands.")
                    result["stepped"] = step_replacement_history(request["command"], app, wx, profile, library, cancelled)
                elif request["method"] == "capture_active_fit":
                    import eos.db
                    with eos.db.sd_lock:
                        # Send newer read-only capture fields only to clients that request them.
                        result["capture"] = capture_active_fit(
                            app, wx, profile, allow_caracal=True, allow_vexor=request.get("include_vexor_drones", False),
                            allow_caracal_defaults=caracal_defaults and request.get("include_caracal_defaults", False),
                            allow_kestrel_heat=request.get("include_kestrel_heat", False),
                            allow_kestrel_cargo=request.get("include_kestrel_cargo", False),
                            allow_crystal_implants=request.get("include_crystal_implants", False),
                            include_crystal_fit_order=request.get("include_crystal_fit_order", False),
                            projected_targeting=request.get("include_projected_targeting", False),
                        )
                        if (result["capture"]["ship_type_id"] not in (621, 626) and "cargo" not in result["capture"]
                                and not result["capture"].get("kestrel_heat") and "crystal_implants" not in result["capture"]
                                and "targeting_projections" not in result["capture"]):
                            result["save_base"] = inspect_replace(library, result["capture"], True)
                elif request["method"] == "replace":
                    replace_live(request,profile,verifier,library,wx,app,result,done,cancelled)
                    return
                elif request["method"] == "shutdown":
                    shutdown_when_quiescent(wx, app, profile, result, done)
                    return
                elif request["method"] == "save":
                    save_live(request, profile, verifier, library, wx, app, result, done, cancelled)
                    return
                else:
                    result.update(respond(request))
            except CaptureIssue as error:
                result["error"] = error.issue
            except Exception:
                result.update(error={"code": "desktop_error", "message": "Pyfa could not complete the desktop request."})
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
            encoded = json.dumps(reply, separators=(",", ":")).encode("utf-8") + b"\n"
            if len(encoded) > MAX_REPLY_LINE:
                if request.get("include_damage_patterns"):
                    error = {"code": "resource_limit", "field": "damage_patterns", "retryable": False,
                             "detail": "Tab details exceed 16 KiB. Request fewer details or shorten the pattern names."}
                elif request["method"] in ("inspect_tab_notes", "inspect_tab_notes_label"):
                    error = notes_reply_limit().issue
                elif request["method"] == "dump_logs":
                    error = {"code": "outcome_unknown", "field": "logging", "retryable": False,
                             "detail": "The dump reply exceeded 16 KiB. Check the local log before requesting another dump."}
                elif request["method"] == "inspect_logging":
                    error = {"code": "resource_limit", "field": "logging",
                             "detail": "Pyfa's logging paths exceed the 16 KiB desktop reply limit."}
                elif request["method"] == "inspect_history_commands":
                    error = {"code": "resource_limit", "field": "history.commands",
                             "detail": "Command history exceeds the 16 KiB desktop reply limit. Omit include_commands for the summary."}
                else:
                    error = {"code": "resource_limit", "field": "fit", "detail": "The desktop response exceeds its frame limit."}
                reply = {"version": 1, "id": request["id"], "error": error}
                encoded = json.dumps(reply, separators=(",", ":")).encode("utf-8") + b"\n"
            writer.write(encoded)
            writer.flush()
        except (OSError, ValueError):
            return
        if request["method"] == "shutdown" and result.get("shutdown") == "requested":
            return True


def native_call(library, function, *args):
    if isinstance(library, UnixAdapter):
        return function(*args)
    return json.loads(native_bytes(library, function, *args))


def native_bytes(library, function, *args):
    bounded = [part for value in args for part in (value, len(value))]
    pointer = function(*bounded)
    if not pointer:
        raise RuntimeError("Native adapter returned no response")
    try:
        return ctypes.string_at(pointer)
    finally:
        library.rufa_live_v1_free(pointer)


def shutdown_when_quiescent(wx, app, profile, result, done):
    """Schedule an automatic close once the desktop has no pending work."""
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


def stop_gauge_animations_on_close(wx, frame):
    """Stop the pinned Pyfa gauge timers before its frame tears down the panes."""
    from gui.pyfa_gauge import PyGauge

    def stop_gauge_animations(event):
        for widget in descendants(frame):
            if isinstance(widget, PyGauge):
                timer = widget._timer
                if timer is not None and timer.IsRunning():
                    timer.Stop()
        event.Skip()

    frame.Bind(wx.EVT_CLOSE, stop_gauge_animations)


def replacement_call(library, name, value):
    answer = native_call(library, getattr(library, "rufa_live_v1_" + name),
                         json.dumps(value, separators=(",", ":")).encode())
    if answer["status"] != "ok":
        failure = CaptureIssue(answer["code"], answer["field"], answer["detail"], answer["retryable"])
        if "conflict" in answer:
            failure.issue["conflict"] = answer["conflict"]
        raise failure
    return answer["result"]


def inspect_replace(library, capture, include_saved_base, *, undo_history=False):
    return replacement_call(library, "inspect_replace",
                            {"capture": capture, "include_saved_base": include_saved_base, "undo_history": undo_history})


def check_edit_controls(app, wx, profile, *, action="replacement", database=None):
    import eos.db
    from service.character import UpdateAPIThread
    frame = app.GetTopWindow()
    if frame is None or not frame.IsShownOnScreen():
        raise CaptureIssue("desktop_unavailable", "profile", "The desktop is unavailable.", True)
    if any(isinstance(t, UpdateAPIThread) for t in threading.enumerate()) or session_has_pending_work(eos.db.saveddata_session):
        raise CaptureIssue("desktop_busy", "profile", f"Finish pending profile or skill work before {action}.", True)
    if notes_have_pending_edit(frame, profile, database=database) or other_editors_open(frame, wx):
        raise CaptureIssue("desktop_pending_edit","profile","Finish the active Pyfa editor first.",True)
    return frame


def check_replacement_refresh(frame, profile, fit_id):
    if selection_would_rewrite_null_notes(frame, profile, fit_id):
        raise CaptureIssue("desktop_pending_edit", "fit.notes",
                           "Pyfa would rewrite NULL notes during this fit refresh.", True)


def refresh_replacement_charge(session, service, fit, module, expected):
    """Reload mapped columns and Pyfa's separately cached charge without writing."""
    import eos.db
    with session.no_autoflush:
        session.refresh(module, attribute_names=["chargeID", "modified"])
        session.refresh(fit, attribute_names=["modified"])
        if module.chargeID != expected:
            raise CaptureIssue("saved_revision_changed", "saved_revision", "The persisted launcher charge changed.")
        module.charge = eos.db.getItem(expected)
        service.recalc(fit)
        service.fill(fit)
        if (session.new or session.deleted or any(session.is_modified(obj) for obj in session.dirty)
                or session.connection().connection.driver_connection.in_transaction):
            raise CaptureIssue("desktop_mismatch", "presentation", "Pyfa requested an unexpected profile write.", True)
        session.flush()


def restore_replacement_cache(session, service, fit, module, expected):
    # Rollback expires SQLAlchemy attributes but leaves Pyfa's private
    # charge and calculation caches holding the failed command's item.
    session.rollback()
    try:
        refresh_replacement_charge(session, service, fit, module, expected)
    except Exception:
        session.rollback()
        raise


def step_replacement_history(command, app, wx, profile, library, cancelled):
    import eos.db

    receipt = replacement_call(library, "resolve_history_step", command)
    if receipt is not None:
        return dict(receipt=receipt, replayed=True, cursor_moved=None, desktop_visibility="not_observed")

    with eos.db.sd_lock, eos.db.saveddata_session.no_autoflush:
        frame = check_edit_controls(app, wx, profile)
        fit_id, processor, commands, index, undo, redo = live_history(app)
        direction = command["direction"]
        target = undo if direction == "undo" else redo
        if (fit_id != command["fit_id"] or target is None
                or history_target(target, direction, index, len(commands)) != command["target"]):
            raise CaptureIssue("stale_history_target", "step.target",
                               "Inspect the selected fit for a current Rufa replacement target.")
        check_replacement_refresh(frame, profile, fit_id)
        visible = capture_active_fit(app, wx, profile)
        observation = inspect_replace(library, visible, False)
        if observation["effective_revision"] != command["expected_effective_revision"]:
            raise CaptureIssue("effective_conflict", "step.expected_effective_revision",
                               "Capture the active fit again before stepping its command.")
        if cancelled.is_set():
            raise CaptureIssue("cancelled", "step.operation_id", "The history step was cancelled before commit.", True)
        context = {"write": dict(command=command, original_replacement=target.rufa_operation_id,
                                 observed_effective_revision=observation["effective_revision"])}
        target.rufa_agent_step = context
        try:
            moved = bool(processor.Undo() if direction == "undo" else processor.Redo())
        finally:
            target.rufa_agent_step = None
        if "error" in context:
            raise context["error"]
        if "receipt" not in context:
            raise CaptureIssue("stale_history_target", "step.target", "Pyfa declined that command. Inspect the current history.")
        replayed = context.get("replayed", False)
        result = dict(receipt=context["receipt"], replayed=replayed,
                      cursor_moved=None if replayed else moved, desktop_visibility="pending")
        if replayed:
            result["desktop_visibility"] = "not_observed"
        elif "presentation_issue" in context or not moved:
            result["desktop_visibility"] = "not_observed"
            result["presentation_issue"] = context.get("presentation_issue") or dict(
                code="desktop_mismatch", field="history", retryable=False,
                detail="The step committed, but Pyfa did not confirm the command cursor. Inspect the selected history and capture the current fit.")
        return result


def replacement_undo(wx, app, profile, library, receipt):
    import eos.db
    from gui import globalEvents as GE
    from gui.fitCommands.calc.module.changeCharges import CalcChangeModuleChargesCommand
    from service.fit import Fit
    fit_id = receipt["saved_fit_id"]
    change = receipt["replacement"]

    class ReplaceCharge(wx.Command):
        def __init__(self):
            super().__init__(True, "Replace first launcher charge")
            self.rufa_operation_id = receipt["operation_id"]
            self.rufa_agent_step = None
            self._history_nonce = os.urandom(32).hex()
            self._history_steps = 0

        def rufa_history_target(self, direction, index, count):
            value = f"{self._history_nonce}:{self._history_steps}:{direction}:{index}:{count}"
            return hashlib.sha256(value.encode("ascii")).hexdigest()

        def apply_agent(self, context):
            write = context["write"]
            try:
                result = replacement_call(library, "write_history_step", write)
            except CaptureIssue as error:
                if error.issue["code"] != "outcome_unknown":
                    context["error"] = error
                    return False
                try:
                    durable = replacement_call(library, "resolve_history_step", write["command"])
                except Exception:
                    durable = None
                if durable is None:
                    context["error"] = error
                    return False
                result = dict(receipt=durable, newly_committed=True)
            except Exception:
                context["error"] = CaptureIssue("outcome_unknown", "step.operation_id",
                                                "Recover the durable history step before retrying.", True)
                return False

            durable = context["receipt"] = result["receipt"]
            if not result["newly_committed"]:
                context["replayed"] = True
                return False
            try:
                if replacement_call(library, "replacement_revision", fit_id) != durable["saved_revision"]:
                    raise CaptureIssue("saved_revision_changed", "presentation", "The saved fit changed after the history step committed.")
                session, service = eos.db.saveddata_session, Fit.getInstance()
                fit = service.getFit(fit_id, basic=True)
                module = fit.modules[change["position"]]
                expected = durable["history_step"]["charge"]["after_type_id"]
                try:
                    refresh_replacement_charge(session, service, fit, module, expected)
                except Exception:
                    restore_replacement_cache(session, service, fit, module, expected)
                wx.PostEvent(app.GetTopWindow(), GE.FitChanged(fitIDs=(fit_id,)))
            except Exception as error:
                saved_changed = isinstance(error, CaptureIssue) and error.issue["code"] == "saved_revision_changed"
                context["presentation_issue"] = dict(
                    code="saved_revision_changed" if saved_changed else "presentation_pending",
                    field="presentation", retryable=False,
                    detail=("The saved fit changed after commit. Capture the current fit to inspect the newer state."
                            if saved_changed else "The step committed, but Pyfa could not refresh the fit. Reselect it and capture the current view."))
            return True

        def step(self, old, new, expected_revision):
            if self.rufa_agent_step is None:
                applied = self.apply(old, new, expected_revision)
            else:
                applied = self.apply_agent(self.rufa_agent_step)
            if applied:
                self._history_steps += 1
            return applied

        def apply(self, old, new, expected_revision):
            session = eos.db.saveddata_session
            with eos.db.sd_lock, session.no_autoflush:
                reserved = attempted = committed = False
                try:
                    frame = check_edit_controls(app,wx,profile)
                    visible = capture_active_fit(app,wx,profile)
                    if visible["fit_id"] != fit_id:
                        return False
                    check_replacement_refresh(frame, profile, fit_id)
                    service = Fit.getInstance()
                    fit = service.getFit(fit_id, basic=True)
                    module = fit.modules[change["position"]]
                    if module.itemID != 499 or module.chargeID != old or module.charge.ID != old:
                        return False
                    # Recheck dependencies and both sources under SQLite's
                    # writer reservation before the ordinary Pyfa command.
                    session.connection().exec_driver_sql("BEGIN IMMEDIATE")
                    reserved = True
                    observation = inspect_replace(library,visible,True,undo_history=True)
                    if observation.get("undo_history_revision") != expected_revision:
                        session.commit()
                        return False
                    attempted = True
                    command = CalcChangeModuleChargesCommand(fit_id,False,{change["position"]:new})
                    if not command.Do():
                        raise ValueError("Pyfa declined the charge change.")
                    if command.needsGuiRecalc:
                        service.recalc(fit)
                    service.fill(fit)
                    eos.db.commit()
                    committed = True
                    wx.PostEvent(frame, GE.FitChanged(fitIDs=(fit_id,)))
                    return True
                except Exception:
                    if attempted and not committed:
                        try:
                            restore_replacement_cache(session,service,fit,module,old)
                        except Exception:
                            pass  # A retry still validates the rendered, ORM and persisted state.
                    elif reserved and not committed:
                        session.rollback()
                    return committed

        def Undo(self):
            return self.step(change["after_type_id"],change["before_type_id"],receipt["undo_revisions"][1])

        def Do(self):
            return self.step(change["before_type_id"],change["after_type_id"],receipt["undo_revisions"][0])

    return ReplaceCharge()


def finish_replacement(receipt, pending, profile, verifier, library, wx, app, result, done):
    """Complete only an original in-process enrollment. Retries observe the current state."""
    import eos.db
    from gui import globalEvents as GE
    from gui.builtinShipBrowser.events import FitSelected, Stage3Selected
    from service.fit import Fit
    result.update(persistence="committed", receipt=receipt, visibility="pending", opened=False,
                  saved_revision_verified=False)
    fit_id = receipt["saved_fit_id"]
    select = receipt.get("open_after_save", False)

    def verify_saved():
        result["saved_revision_verified"] = False
        current = replacement_call(library, "replacement_revision", fit_id)
        if current != receipt["saved_revision"]:
            if pending is not None:
                app.rufa_replacement = None
            raise CaptureIssue("saved_revision_changed", "saved_revision", "The saved fit changed after the replacement.")
        result["saved_revision_verified"] = True

    def fail(issue):
        result["presentation_error"] = issue
        done.set()
    try:
        with eos.db.sd_lock:
            verify_saved()
            frame = check_edit_controls(app,wx,profile)
            if frame.getActiveFit() != fit_id:
                if not select or pending is not None:
                    raise CaptureIssue("presentation_pending","fit","Select the replaced fit to verify its rendered launcher.",True)
                check_replacement_refresh(frame, profile, fit_id)
                frame.shipBrowser.GetEventHandler().ProcessEvent(Stage3Selected(shipID=602))
                check_edit_controls(app, wx, profile)
                check_replacement_refresh(frame, profile, fit_id)
                frame.GetEventHandler().ProcessEvent(FitSelected(fitID=fit_id))
            if pending is not None:
                check_replacement_refresh(frame, profile, fit_id)
                session, service = eos.db.saveddata_session, Fit.getInstance()
                fit = service.getFit(fit_id,basic=True)
                if fit is not pending["fit"]:
                    raise CaptureIssue("desktop_mismatch","fit","The original loaded fit object changed.",True)
                delta = receipt["replacement"]
                module = fit.modules[delta["position"]]
                if (module is not pending["module"] or module.itemID != 499 or module.charge is None or
                        module.charge.ID not in (delta["before_type_id"],delta["after_type_id"])):
                    raise CaptureIssue("desktop_mismatch","fit.modules","The loaded launcher changed before acknowledgement.",True)
                try:
                    refresh_replacement_charge(session, service, fit, module, delta["after_type_id"])
                except Exception:
                    restore_replacement_cache(session, service, fit, module, delta["after_type_id"])
                    raise
                history = service.getCommandProcessor(fit_id)
                if not any(getattr(c,"rufa_operation_id",None) == receipt["operation_id"] for c in history.Commands):
                    history.Store(replacement_undo(wx,app,profile,library,receipt))
                app.rufa_replacement = None
                wx.PostEvent(frame, GE.FitChanged(fitIDs=(fit_id,)))
        # Let FitChanged handlers refresh their actual cells before making any
        # visibility claim. The native inspection uses a fresh SQLite reader.
        deadline = time.monotonic() + 12
        def observe():
            try:
                with eos.db.sd_lock:
                    frame = check_edit_controls(app,wx,profile)
                    visible = capture_active_fit(app,wx,profile)
                    if visible["fit_id"] != fit_id:
                        raise CaptureIssue("presentation_pending","fit","The desktop selection changed.",True)
                    checked = inspect_replace(library,visible,True)["save_base"]
                    if checked.get("saved_fit_revision") != receipt["saved_revision"]:
                        verify_saved()
                        raise CaptureIssue("desktop_mismatch","presentation","The rendered fit, pilot or settings differ from the saved replacement.",True)
                    browser = [item for item in descendants(frame.shipBrowser) if type(item).__name__ == "FitItem" and item.fitID == fit_id and item.IsShownOnScreen()]
                    if not browser or browser[0].fitName != visible["title"]:
                        if not getattr(observe,"requested_browser",False):
                            observe.requested_browser = True
                            frame.shipBrowser.GetEventHandler().ProcessEvent(Stage3Selected(shipID=602))
                        raise CaptureIssue("desktop_busy","presentation","The ship browser is still refreshing.",True)
                    result.update(visibility="applied", opened=select)
                    done.set()
            except CaptureIssue as error:
                if error.issue["code"] in ("desktop_busy", "no_active_fit") and time.monotonic() < deadline:
                    wx.CallLater(65,observe)
                else:
                    try:
                        verify_saved()
                        fail(error.issue)
                    except CaptureIssue as saved_error:
                        fail(saved_error.issue)
            except Exception:
                fail(dict(code="presentation_pending",message="Could not verify the replaced fit's desktop view."))
        wx.CallLater(65,observe)
    except CaptureIssue as error:
        fail(error.issue)
    except Exception:
        fail(dict(code="presentation_pending",message="The replacement committed and its desktop refresh is pending."))


def recover_pending_replace(pending, profile, verifier, library, wx, app, result, done):
    try:
        receipt = replacement_call(library,"resolve_replace",pending["request"])
        if receipt is None:
            app.rufa_replacement = None
            raise CaptureIssue("unknown_operation","operation_id","No replacement receipt was committed.")
        finish_replacement(receipt,pending,profile,verifier,library,wx,app,result,done)
    except CaptureIssue as error:
        result["error"] = error.issue
        done.set()


def reconcile_pending_replacement(app, library, pending):
    previous = pending["request"]
    operation = previous["command"]["operation_id"]
    receipt = replacement_call(library, "resolve_replace", previous)
    if receipt is None:
        app.rufa_replacement = None
        return
    try:
        current = replacement_call(library, "replacement_revision", receipt["saved_fit_id"])
    except CaptureIssue as error:
        code = error.issue["code"]
        if not error.issue["retryable"] and (
                code in ("fit_not_found", "dependency_conflict") or code.startswith("unsupported_")):
            app.rufa_replacement = None
            return
        raise
    if current != receipt["saved_revision"]:
        app.rufa_replacement = None
        return
    raise CaptureIssue("desktop_busy", "operation_id",
                       f"Recover replacement {operation} in Pyfa before starting another replacement.", True)


def replace_live(message, profile, verifier, library, wx, app, result, done, cancelled):
    import eos.db
    from service.fit import Fit
    command = message["command"]
    request = dict(command=command,expected_effective_revision=message["expected_effective_revision"])
    try:
        with eos.db.sd_lock:
            pending = getattr(app,"rufa_replacement",None)
            receipt = replacement_call(library,"resolve_replace",request)
            matching = pending is not None and pending["request"] == request
            if receipt is None:
                if pending is not None and not matching:
                    reconcile_pending_replacement(app, library, pending)
                frame = check_edit_controls(app,wx,profile)
                current = capture_active_fit(app,wx,profile)
                if current["fit_id"] != command["source_fit_id"]:
                    observed = inspect_replace(library, current, True)
                    saved = observed.get("save_base") or {}
                    def first_charge(modules):
                        return next((mod.get("charge_type_id") for mod in modules
                                     if mod["type_id"] == 499 and mod.get("slot_index") == 0), None)
                    conflict = CaptureIssue("source_conflict", "source_fit_id",
                                            "The active tab identifies a different saved fit. Select the original fit or capture the active tab.")
                    conflict.issue["conflict"] = dict(
                        fit_id=command["source_fit_id"], active_fit_id=current["fit_id"],
                        expected_source_revision=command["expected_source_revision"],
                        current_source_revision=saved.get("saved_fit_revision"),
                        expected_pilot_revision=command["expected_pilot_revision"],
                        current_pilot_revision=saved.get("pilot_revision"),
                        expected_effective_revision=request["expected_effective_revision"],
                        current_effective_revision=observed["effective_revision"],
                        current_first_launcher_charge_type_id=first_charge(current["modules"]),
                        requested_first_launcher_charge_type_id=first_charge(command["candidate"]["modules"]))
                    raise conflict
                check_replacement_refresh(frame, profile, current["fit_id"])
                observation = inspect_replace(library,current,False)
                fit = Fit.getInstance().getFit(frame.getActiveFit(),basic=True)
                module = next(m for m in fit.modules if not m.isEmpty and m.itemID == 499)
                if cancelled.is_set():
                    raise CaptureIssue("cancelled","save","Cancelled before the write.",True)
                pending = dict(request=request,fit=fit,module=module)
                app.rufa_replacement = pending
                encoded = dict(request=request,captured=message["captured"],
                               observed_effective_revision=observation["effective_revision"])
                try:
                    write = replacement_call(library,"replace",encoded)
                except CaptureIssue as error:
                    if error.issue["code"] != "outcome_unknown":
                        app.rufa_replacement = None
                    raise
                receipt = write["receipt"]
                if not write["newly_committed"]:
                    app.rufa_replacement = pending = None
            else:
                pending = pending if matching else None
        finish_replacement(receipt,pending,profile,verifier,library,wx,app,result,done)
    except CaptureIssue as error:
        result["error"] = error.issue
        done.set()
    except Exception:
        result["error"] = dict(code="outcome_unknown",field="save",detail="Recover this replacement operation ID.",retryable=True)
        done.set()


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
            caracal = command["candidate"]["ship_type_id"] == 621
            if caracal and not hasattr(library, "rufa_live_v1_supports_caracal_copy"):
                raise CaptureIssue("desktop_unavailable", "profile", "The native adapter does not support Caracal copies.")
            pending = save_session_has_pending_work(eos.db.saveddata_session, frame, 621 if caracal else None)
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
                if caracal and request.get("caracal_defaults"):
                    write["caracal_defaults"] = True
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
        open_saved(command["operation_id"], profile, verifier, library, wx, app, presentation, presented, select=request["open"])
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


def presented_fit(db, fit_id, ship_id, select):
    """Bound the displayed fields again in the post-refresh snapshot."""
    row = db.execute("SELECT fits.rowid, encoding FROM fits CROSS JOIN pragma_encoding "
                     "WHERE ID=? AND shipID=? AND typeof(name)='text'", (fit_id, ship_id)).fetchone()
    if row is None:
        return None
    try:
        name = bounded_fit_text(db, row[0], "name", row[1], 2 * SELECTION_NAME_BYTES, SELECTION_NAME_BYTES)
        if not select:
            return (name,)
        notes = stored_notes(db, fit_id, SELECTION_NOTE_BYTES)
    except (LookupError, OverflowError, ValueError):
        return None
    settings = db.execute("SELECT characterID,systemSecurity,implantLocation,ignoreRestrictions "
                          "FROM fits WHERE ID=?", (fit_id,)).fetchone()
    return (name, *settings, notes)


def open_saved(operation, profile, verifier, library, wx, app, result, done, select=None, *,
               allow_vexor=False, kestrel_receipt=None, restored_receipt=None):
    """Observe an offline receipt and the opened view; never mutate profile rows."""
    caracal = vexor = False
    kestrel_cargo = kestrel_receipt is not None
    expected = kestrel_receipt if kestrel_cargo else restored_receipt
    restored = restored_receipt is not None or (kestrel_cargo and kestrel_receipt.get("recovered_from") is not None)
    attempted = None

    def report_error(issue):
        if (caracal or vexor or kestrel_cargo) and attempted is not None:
            target = "restored fit" if restored else "copy"
            detail = ("Pyfa may have refreshed the ship browser. Inspect the browser before retrying."
                      if attempted == "browser" else
                      f"Pyfa may have selected the {target}. Inspect live tabs before retrying.")
            issue = issue | {"detail": f"{issue['detail']} {detail}"}
        result["error"] = issue
        done.set()

    def fail(code, message):
        report_error({"code": code, "detail": message})

    if verifier is None:
        fail("verification_unavailable", "A trusted Rufa verifier is required.")
        return

    def verify():
        process = subprocess.run([str(verifier), "verify-offline-save", "--profile", str(profile),
                                  "--operation-id", operation], capture_output=True, timeout=10)
        if (allow_vexor or expected is not None) and process.returncode and process.stderr.startswith(b"saved_revision_changed:"):
            raise CaptureIssue("saved_revision_changed", "saved_revision",
                               "The saved fit changed during desktop presentation.")
        if process.returncode or len(process.stdout) > 4096:
            raise ValueError("Receipt or saved revision could not be verified")
        receipt = json.loads(process.stdout)
        if receipt.get("operation_id") != operation or type(receipt.get("saved_fit_id")) is not int:
            raise ValueError("Verifier returned a different receipt")
        if expected is not None and (receipt != expected or (receipt.get("copied_from") is None) != restored
                                     or (receipt.get("recovered_from") is not None) != restored):
            raise CaptureIssue("saved_revision_changed", "saved_revision",
                               "The verified receipt changed before presentation completed.")
        return receipt

    try:
        import eos.db
        from service.character import UpdateAPIThread
        from service.fit import Fit

        with eos.db.sd_lock:
            receipt = verify()
            if receipt.get("crystal_implant_source") is not None:
                fail("desktop_presentation_unsupported", "Open the saved Crystal Kestrel from Pyfa's Ship Browser.")
                return
            if receipt.get("replacement") is not None:
                finish_replacement(receipt, None, profile, verifier, library, wx, app, result, done)
                return
            fit_id = receipt["saved_fit_id"]
            with closing(sqlite3.connect((profile / "saveddata.db").as_uri() + "?mode=ro", uri=True)) as db:
                row = db.execute("SELECT shipID, EXISTS(SELECT 1 FROM cargo WHERE fitID=fits.ID) "
                                 "FROM fits WHERE ID=?", (fit_id,)).fetchone()
            if row is None or row[0] not in (602, 621, 626):
                fail("desktop_mismatch", "The verified fit hull is outside the managed presentation scope.")
                return
            ship_id, has_cargo = row
            if kestrel_cargo != bool(ship_id == 602 and has_cargo):
                fail("desktop_presentation_unsupported",
                     "Present this Kestrel with a matching cargo receipt or open it in Pyfa's Ship Browser.")
                return
            caracal = ship_id == 621
            vexor = ship_id == 626
            if restored_receipt is not None and not (caracal or vexor):
                fail("desktop_mismatch", "The verified restoration has a different hull.")
                return
            if (caracal or vexor) and restored_receipt is None and receipt.get("copied_from") is None:
                fail("desktop_presentation_unsupported", "Present a named copy or provide the verified restore receipt.")
                return
            if caracal and (not hasattr(library, "rufa_live_v1_supports_caracal_copy")
                            or (restored and not hasattr(library, "rufa_live_v1_supports_caracal_defaults"))):
                fail("desktop_presentation_unsupported", "The managed installation does not support this Caracal.")
                return
            if vexor and not allow_vexor:
                fail("desktop_presentation_unsupported", "Present this verified Vexor on a supporting desktop.")
                return
            module_count = {602: 13, 621: 17, 626: 16}[ship_id]
            frame = app.GetTopWindow()
            session = eos.db.saveddata_session
            if select is None:
                select = receipt.get("open_after_save", False)
            if frame is None or not frame.IsShownOnScreen():
                fail("desktop_unavailable", "The Pyfa window is not visible.")
                return

            def check_controls():
                guarded = caracal or vexor or kestrel_cargo
                if ((guarded and any(isinstance(thread, UpdateAPIThread) for thread in threading.enumerate()))
                        or save_session_has_pending_work(session, frame, ship_id if caracal or vexor else None)):
                    raise CaptureIssue("desktop_busy", "profile", "The Pyfa session has pending work.", True)
                if notes_have_pending_edit(frame, profile) or other_editors_open(frame, wx):
                    raise CaptureIssue("desktop_pending_edit", "profile", "The desktop has a pending edit.", guarded)
                if (vexor or ((caracal or kestrel_cargo) and select)) and not local_capture_options(Fit.getInstance().serviceFittingOptions):
                    raise CaptureIssue("unsupported_fit_settings", "profile",
                                       "Use local pilot and damage choices, reload off, strict skills and default spool.")

            check_controls()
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
                attempted = "browser"
                frame.shipBrowser.GetEventHandler().ProcessEvent(Stage3Selected(shipID=ship_id))
            elif not already_visible:
                if selection_would_rewrite_null_notes(frame, profile, fit_id if vexor or kestrel_cargo else None):
                    fail("desktop_pending_edit", "Opening would rewrite the current fit's empty notes.")
                    return
                if caracal or vexor or kestrel_cargo:
                    with closing(sqlite3.connect((profile / "saveddata.db").as_uri() + "?mode=ro", uri=True)) as db:
                        if not selection_note_round_trips(db, fit_id):
                            fail("unsupported_fit_settings", "Opening this saved fit can change its notes. Check them with capture_fit and open the fit from Pyfa's Ship Browser.")
                            return
                if caracal or kestrel_cargo or restored:
                    tabs = inspect_live_tabs(app)["tab_fit_ids"]
                    if len(tabs) == 32 and fit_id not in tabs:
                        fail("resource_limit", "Close a tab before presenting this saved fit.")
                        return
                attempted = "browser"
                frame.shipBrowser.GetEventHandler().ProcessEvent(Stage3Selected(shipID=ship_id))
                check_controls()
                attempted = "selection"
                frame.GetEventHandler().ProcessEvent(FitSelected(fitID=fit_id))
            deadline = time.monotonic() + 15

            def observe():
                with eos.db.sd_lock:
                    observe_locked()

            def observe_locked():
                try:
                    check_controls()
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
                    with closing(sqlite3.connect((profile / "saveddata.db").as_uri() + "?mode=ro", uri=True)) as db:
                        db.execute("BEGIN")
                        fit = presented_fit(db, fit_id, ship_id, select)
                        all_modules = db.execute("SELECT position,itemID,chargeID,state,dummySlot FROM modules WHERE fitID=? ORDER BY position,ID LIMIT ?",
                                                 (fit_id, module_count + 1)).fetchall()
                        modules = [module[:4] for module in all_modules if module[1] is not None]
                        cargo = (db.execute("SELECT itemID,amount FROM cargo WHERE fitID=? ORDER BY ID LIMIT ?",
                                            (fit_id, 2 if vexor else MAX_CARGO_STACKS + 1)).fetchall()
                                 if caracal or vexor or (kestrel_cargo and select) else None)
                        drones = (db.execute("SELECT itemID,amount,amountActive FROM drones WHERE fitID=? ORDER BY groupID LIMIT 2",
                                             (fit_id,)).fetchall() if vexor else None)
                    if not select:
                        if fit is None or browser[0].fitName != fit[0] or len(all_modules) != module_count or frame.getActiveFit() != prior_active:
                            fail("desktop_mismatch", "The browser differs from persisted rows.")
                            return
                        if verify() != receipt:
                            fail("revision_changed" if vexor else "presentation_pending",
                                 "The persisted revision changed during browser refresh.")
                            return
                        check_controls()
                        result.update(receipt=receipt, visibility="applied", opened=False)
                        done.set()
                        return
                    check_controls()
                    opened = Fit.getInstance().getFit(fit_id)
                    current = (opened.name, opened.characterID, opened.systemSecurity, opened.implantLocation, opened.ignoreRestrictions)
                    visible = sorted((mod.position, mod.item.ID, mod.charge.ID if mod.charge else None, int(mod.state))
                                     for mod in views[0].mods if mod is not None and not getattr(mod, "isEmpty", True))
                    loaded_modules = sorted((mod.position, mod.itemID, mod.chargeID, int(mod.state), mod.dummySlot)
                                            for mod in opened.modules)
                    if (fit is None or current != fit[:5] or visible != modules or loaded_modules != all_modules
                            or len(all_modules) != module_count or browser[0].fitName != opened.name
                            or (cargo is not None and opened.notes != fit[5])):
                        fail("desktop_mismatch", "The visible fit differs from persisted rows.")
                        return
                    if cargo is not None and (len(opened.cargo) != len(cargo)
                                              or [(stack.itemID, stack.amount) for stack in opened.cargo] != cargo):
                        fail("desktop_mismatch", "The active hold differs from saved cargo. Compare capture_live_fit "
                             "with capture_fit. Preserve any edits and restart Pyfa on this profile before retrying.")
                        return
                    if caracal or vexor or kestrel_cargo:
                        pilot = opened._Fit__character
                        if (not opened.calculated or opened.factorReload or pilot is None
                                or frame.charSelection.getActiveCharacter() != opened.characterID
                                or frame.charSelection.charChoice.GetStringSelection() != pilot.name):
                            fail("desktop_mismatch", "The calculated fit or selected pilot differs from the verified saved fit.")
                            return
                        if vexor and (pilot.savedName != "All 5" or pilot.defaultLevel != 5
                                      or [(stack.itemID, stack.amount, stack.amountActive) for stack in opened.drones] != drones):
                            fail("desktop_mismatch", "The pilot or drone deployment differs from the verified Vexor.")
                            return
                    if verify() != receipt:
                        fail("revision_changed", "The saved revision changed during presentation.")
                        return
                    check_controls()
                    result.update(receipt=receipt, visibility="applied", opened=True)
                    done.set()
                except CaptureIssue as error:
                    report_error(error.issue)
                except Exception:
                    fail("verification_failed", "Could not verify the persisted revision and desktop view.")

            wx.CallLater(100, observe)
    except CaptureIssue as error:
        report_error(error.issue)
    except Exception:
        fail("verification_failed", "Could not verify the persisted revision and desktop view.")


OPTIONAL_CALLS = {"rufa_live_v1_resolve_history_step", "rufa_live_v1_write_history_step"}
NATIVE_CALLS = OPTIONAL_CALLS | {"rufa_live_v1_" + name for name in (
    "create", "resolve", "inspect_replace", "resolve_replace", "replace", "replacement_revision",
    "begin", "cancel", "end",
)}
NATIVE_CAPABILITIES = {"rufa_live_v1_supports_caracal_copy", "rufa_live_v1_supports_caracal_defaults"}


def acquire_native(native, profile, backup, config):
    library = ctypes.CDLL(str(native))
    library.rufa_live_v1_acquire.argtypes = [ctypes.c_char_p, ctypes.c_size_t] * 3
    library.rufa_live_v1_acquire.restype = ctypes.c_void_p
    for name in NATIVE_CALLS:
        function = getattr(library, name, None)
        if function is None and name in OPTIONAL_CALLS:
            continue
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
    return library


def native_lane(pipe, library, *, cancellation=False):
    # No unpickling. Only the registered ABI has access to the provisioned
    # profile. Keep cancellation independent of a blocked database operation.
    with pipe:
        while True:
            try:
                message = pipe.recv_bytes(262_144 + 64)
            except EOFError:
                return
            name, payload = message.split(b"\0", 1)
            name = name.decode("ascii")
            if name not in NATIVE_CALLS or (name == "rufa_live_v1_cancel") != cancellation:
                raise ValueError("Invalid native request")
            pipe.send_bytes(native_bytes(library, getattr(library, name), payload))


def native_worker(commands, control, native, profile, backup, config):
    from multiprocessing.reduction import send_handle
    held = LockedInstallFile(native, False)
    try:
        with native.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != config["native_sha256"]:
                raise ValueError("Native library changed before loading")
        held.verify()
        library = acquire_native(native, profile, backup, config)
        library.rufa_live_v1_lease_fd.argtypes = []
        library.rufa_live_v1_lease_fd.restype = ctypes.c_int
        send_handle(commands, library.rufa_live_v1_lease_fd(), 0)
        names = sorted(name for name in NATIVE_CALLS | NATIVE_CAPABILITIES if hasattr(library, name))
        commands.send_bytes(json.dumps(names).encode())
        threading.Thread(target=native_lane, args=(control, library),
                         kwargs={"cancellation": True}, daemon=True).start()
        native_lane(commands, library)
    finally:
        held.close()


class UnixAdapter:
    """Keep bundled SQLite in another process, even for read-only observations.

    Pyfa can hold BEGIN IMMEDIATE during a human Undo. Closing *any* descriptor
    for that database here would release its process-wide POSIX locks.
    """

    def __init__(self, native, profile, backup, config):
        import atexit
        from multiprocessing import get_context
        from multiprocessing.reduction import recv_handle
        context = get_context("spawn")
        self.commands, commands = context.Pipe()
        self.control, control = context.Pipe()
        self.command_lock = threading.Lock()
        self.control_lock = threading.Lock()
        self.worker = context.Process(target=native_worker,
                                      args=(commands, control, native, profile, backup, config))
        self.worker.start()
        commands.close()
        control.close()
        atexit.register(self.close)
        if not self.commands.poll(45):
            raise RuntimeError("Native adapter startup timed out")
        # A duplicate of the same flock keeps the lease until *both* exit.
        # Losing the worker must not expose a desktop with pending human work.
        self.lease = recv_handle(self.commands)
        os.set_inheritable(self.lease, False)
        for name in json.loads(self.commands.recv_bytes(2048)):
            if name not in NATIVE_CALLS | NATIVE_CAPABILITIES:
                raise ValueError("Invalid native capability")
            setattr(self, name, self.proxy(name))

    def proxy(self, name):
        # The wx Undo path and the MCP thread can both enter this bridge.
        # A reply belongs to the caller that wrote the preceding request.
        if name == "rufa_live_v1_cancel":
            pipe, lock = self.control, self.control_lock
        else:
            pipe, lock = self.commands, self.command_lock

        def invoke(payload):
            with lock:
                pipe.send_bytes(name.encode("ascii") + b"\0" + payload)
                return json.loads(pipe.recv_bytes(MAX_REPLY_LINE))

        invoke.__name__ = name
        return invoke

    def close(self):
        self.commands.close()
        self.control.close()
        self.worker.join(5)
        if self.worker.is_alive():
            self.worker.terminate()
            self.worker.join(5)
        if hasattr(self, "lease"):
            os.close(self.lease)
            del self.lease


def setup_helper():
    """Isolated setup modes never import Pyfa or acquire a profile."""
    parser = argparse.ArgumentParser(allow_abbrev=False)
    actions = parser.add_mutually_exclusive_group(required=True)
    for flag in ("--probe-python", "--check-native", "--prepare-source", "--check-runtime"):
        actions.add_argument(flag, action="store_true")
    parser.add_argument("--source", type=Path)
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--destination", type=Path)
    parser.add_argument("--eve-db", type=Path)
    parser.add_argument("--tree")
    args = parser.parse_args()
    validate_python(sys.platform, platform.machine(), sys.version_info[:3])
    if args.probe_python:
        print(f"cp3{sys.version_info.minor}")
    elif args.check_native:
        native = Path(__file__).with_name(install_names(sys.platform)[0])
        library = ctypes.CDLL(str(native))
        symbols = (NATIVE_CALLS - OPTIONAL_CALLS) | {"rufa_live_v1_acquire", "rufa_live_v1_free"}
        if os.name == "posix":
            symbols.add("rufa_live_v1_lease_fd")
        for symbol in symbols:
            getattr(library, symbol)
    elif args.prepare_source:
        prepare_source(args)
    else:
        if not verify_pin(args.source, args.eve_db):
            raise ValueError("Expected pinned Pyfa source and eve.db")
        import sqlalchemy
        import wx
        root = Path(sys.prefix).resolve()
        if sys.prefix == sys.base_prefix or any(not Path(module.__file__).resolve().is_relative_to(root)
                                                for module in (sqlalchemy, wx)):
            raise ValueError("Expected private venv imports")
        validate_runtime(sys.platform, platform.machine(), sys.version_info[:3], wx.version(), sqlalchemy.__version__)


def prepare_source(args):
    import zipfile
    from contextlib import ExitStack
    from pathlib import PureWindowsPath
    if bool(args.archive) == bool(args.source):
        raise ValueError("Supply one source input")
    mib = 1024 * 1024
    prefix = f"Pyfa-{PYFA_PIN['commit']}/"
    count = total = 0
    files = {}
    seen = set()
    with ExitStack() as stack:
        if args.archive:
            stream = stack.enter_context(args.archive.open("rb"))
            if (os.fstat(stream.fileno()).st_size > 64 * mib
                    or hashlib.file_digest(stream, "sha256").hexdigest() != PYFA_PIN["source_zip_sha256"]):
                raise ValueError("Unexpected Pyfa archive digest or size")
            archive = stack.enter_context(zipfile.ZipFile(stream))
            entries = archive.infolist()
        else:
            entries = args.source.rglob("*")
        for entry in entries:
            count += 1
            if count > 6000:
                raise ValueError("Too many source entries")
            if args.archive:
                if not entry.filename.startswith(prefix) or entry.orig_filename != entry.filename:
                    raise ValueError("Unexpected archive root")
                name = entry.filename[len(prefix):]
                if not name:
                    continue
                directory = entry.is_dir()
                kind = stat.S_IFMT(entry.external_attr >> 16)
                if kind and kind != (stat.S_IFDIR if directory else stat.S_IFREG):
                    raise ValueError("Unsupported archive entry")
            else:
                info = entry.lstat()
                directory = stat.S_ISDIR(info.st_mode)
                if ((not directory and (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1))
                        or getattr(info, "st_file_attributes", 0) & 0x400):
                    raise ValueError("Use a clean extracted source with no aliases")
                name = entry.relative_to(args.source).as_posix()
            name = name.removesuffix("/")
            if (not name or name.casefold() in seen or ":" in name or chr(92) in name
                    or any(part in ("", ".", "..") or part.endswith((".", " "))
                           or re.fullmatch(r"(?:aux|nul|prn|con|com[1-9]|lpt[1-9])(?:[.].*)?", part, re.I)
                           for part in name.split("/")) or PureWindowsPath(name).drive):
                raise ValueError("Unsafe or duplicate source path")
            seen.add(name.casefold())
            target = args.destination / name
            # Python on Windows gives 0700 a *new* DACL. Inherit the private
            # root's owner-only rule instead. The Unix helper sets umask 077.
            if directory:
                target.mkdir(parents=True, exist_ok=True)
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            size = 0
            digest = hashlib.sha256()
            with (archive.open(entry) if args.archive else entry.open("rb")) as source, target.open("xb") as output:
                while chunk := source.read(1024 * 128):
                    size += len(chunk)
                    total += len(chunk)
                    if size > 64 * mib or total > 320 * mib:
                        raise ValueError("Pyfa source exceeds extraction limits")
                    digest.update(chunk)
                    output.write(chunk)
            files[name] = digest.digest()
    tree = hashlib.sha256()
    for name in sorted(files):
        tree.update(name.encode() + b"\0" + files[name])
    if len(files) != PYFA_PIN["source_zip_files"] or tree.hexdigest() != args.tree:
        raise ValueError("Use the exact clean Pyfa source including pyproject.toml and uv.lock")


def main():
    if sys.argv[1:2] and sys.argv[1] in ("--probe-python", "--check-native", "--prepare-source", "--check-runtime"):
        if os.name == "posix":
            os.umask(0o077)
        return setup_helper()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--registration", required=True, type=Path)
    parser.add_argument("--registration-sha256", required=True)
    args = parser.parse_args()
    registration = args.registration.absolute()
    if registration.name != "registration.json":
        parser.error("Use the registered installation file")
    install = registration.parent
    library_name, executable_name = install_names(sys.platform)
    native, verifier, installed_launcher = install / library_name, install / executable_name, install / "launcher.py"
    install_handles = (LockedInstallFile(install, True), LockedInstallFile(registration, False),
                       LockedInstallFile(native, False), LockedInstallFile(verifier, False),
                       LockedInstallFile(installed_launcher, False), LockedInstallFile(Path(sys.executable), False, runtime=True))
    with registration.open("rb") as stream:
        encoded = stream.read(16385)
    if len(encoded) > 16384 or hashlib.sha256(encoded).hexdigest() != args.registration_sha256:
        parser.error("Registration does not match the coordinator's pinned hash")
    config = json.loads(encoded)
    required = {"version", "source", "game_db", "profile", "backup", "native_sha256", "verifier_sha256",
                "launcher_sha256", "python", "python_sha256", "profile_generation", "runtime_authority"}
    if (not isinstance(config, dict) or set(config) - {"pyfa_logging", "pyfa_language"} != required
            or config["version"] != 1 or config["runtime_authority"] != "operator_certified_private_runtime"):
        parser.error("Invalid live registration")
    try:
        debug, level, allow_log_dump = logging_options(config)
        override = language_option(config)
    except ValueError as error:
        parser.error(str(error))
    if any(not Path(config[key]).is_absolute() for key in ("source", "game_db", "profile", "backup", "python")):
        parser.error("Registration requires absolute paths")
    source = Path(config["source"]).resolve(strict=True)
    game_db = Path(config["game_db"]).resolve(strict=True)
    # Preserve the registered names until Rust checks for aliases.
    profile, backup = Path(config["profile"]), Path(config["backup"])
    if os.name == "posix" and Path(sys.executable) != Path(config["python"]):
        parser.error("The Python environment differs from the registration")
    if Path(__file__).absolute() != installed_launcher or Path(sys.executable).resolve(strict=True) != Path(config["python"]).resolve(strict=True):
        parser.error("Launcher or Python differs from the registration")
    if not (source / "pyfa.py").is_file() or not game_db.is_file() or not profile.is_dir():
        parser.error("Source, game database, or profile is invalid")
    if not verifier.is_file() or not verify_pin(source, game_db):
        parser.error("Receipt observation requires the pinned Pyfa source and game database")
    with native.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != config["native_sha256"]:
            parser.error("Native library does not match the registration")
    with verifier.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != config["verifier_sha256"]:
            parser.error("Verifier does not match the registration")
    for path, expected in ((installed_launcher, config["launcher_sha256"]), (Path(sys.executable), config["python_sha256"])):
        with path.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != expected:
                parser.error("Launcher or Python does not match the registration")
    for handle in install_handles:
        handle.verify()
    checked = subprocess.run([str(verifier), "verify-live-install", str(install)],
                             capture_output=True, timeout=10)
    if checked.returncode:
        parser.error("The native verifier rejected the installation owner or ACL")
    vexor_presentation = checked.stdout.strip() == b"present_vexor_copy"
    # Duplicate the inherited control handles before Pyfa can write to stdout or
    # read stdin. A caller must supply pipes, not a terminal or a regular file.
    if not stat.S_ISFIFO(os.fstat(0).st_mode) or not stat.S_ISFIFO(os.fstat(1).st_mode):
        parser.error("Connect private inherited pipes to stdin and stdout")
    reader = os.fdopen(os.dup(0), "rb", buffering=0)
    writer = os.fdopen(os.dup(1), "wb", buffering=0)
    null = os.open(os.devnull, os.O_RDONLY)
    os.dup2(null, 0)
    os.close(null)
    os.dup2(2, 1)
    for handle in install_handles:
        handle.verify()
    if os.name == "posix":
        library = UnixAdapter(native, profile, backup, config)
    else:
        library = acquire_native(native, profile, backup, config)
    # No Pyfa imports or migration can run before the lease is held.
    import wx
    import sqlalchemy
    validate_runtime(sys.platform, platform.machine(), sys.version_info[:3], wx.version(), sqlalchemy.__version__)
    sys.path.insert(0, str(source))
    sys.modules["configforced"] = types.SimpleNamespace(pyfaPath=str(source), gameDB=str(game_db))
    import db_update
    db_update.DB_PATH = str(game_db)
    entry = source / "pyfa.py"
    sys.argv = [str(entry), "--savepath", str(profile)]
    if override is not None:
        sys.argv.append("--language=" + override)
    if debug:
        sys.argv.append("--debug")
    if "pyfa_logging" in config:
        sys.argv.append("--logginglevel=" + level)
    original_loop = wx.App.MainLoop

    def main_loop(app):
        language = startup_language(app, wx, override)
        frame = app.GetTopWindow()
        if frame is not None:
            stop_gauge_animations_on_close(wx, frame)

        def run_lane():
            shutdown_requested = False
            try:
                shutdown_requested = serve(reader, writer, wx, app, profile, verifier, library,
                                           language=language, vexor_presentation=vexor_presentation,
                                           allow_log_dump=allow_log_dump)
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
