# Managed Pyfa on Windows

Choose one mode for the requested profile. Offline saves use the standalone server.
Live access starts a dedicated Pyfa desktop and also requires the matching
`rufa.dll` and `launcher.py` from the [Windows package](setup.md#get-the-server).

## Prepare the profile and backups

Verify a new installation with a disposable profile first. Close ordinary
Pyfa for the selected profile and keep it closed during managed use. It
doesn't acquire Rufa's lease. Ensure a writable `rufa-profile.lease` file
exists in the directory containing `saveddata.db`. Leave the file in place.

Create a separate owner-only NTFS backup directory outside the profile.
For live access, create a second such directory for the installation. Run
these commands for each new directory with its absolute path in `$root`
under an operator-controlled parent.

```powershell
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
New-Item -ItemType Directory -Path $root -ErrorAction Stop
icacls.exe $root /inheritance:r /grant:r "*${sid}:(OI)(CI)F"
```

Rufa backs up the profile before each managed write. The backup root holds
up to eight pre-write copies and four pre-upgrade copies of up to 128 MiB
each. Keep the root within 256 entries and archive copies before reaching
the limits.

## Offline saves

Append the following arguments to the [stdio command](setup.md#connect-and-verify)
using absolute paths, then [verify attachment](#verify-attachment).

```text
--offline-profile PROFILE_DIR --offline-backup BACKUP_DIR
```

## Live desktop

Copy `rufa.exe`, `rufa.dll` and `launcher.py` into the protected installation
as regular files. Use the same [game database](setup.md#get-the-matching-game-database)
for the registration and MCP command. Download the exact Pyfa source from
`https://codeload.github.com/pyfa-org/Pyfa/zip/<commit>` using `PYFA_PIN.commit`
from the launcher. Verify `source_zip_sha256` before extracting it.

Install the source's frozen `wx-binary` dependencies in a private environment
outside the source tree. With uv, set `UV_PROJECT_ENVIRONMENT` for this command
to the new environment's absolute path and use the extracted source root for
`$pyfaSource`.

```powershell
uv sync --project $pyfaSource --frozen --python 3.12.12 --no-default-groups --group wx-binary
```

The launcher checks Python 3.12.12, wxPython 4.3.1 with wxWidgets 3.3.3 and
SQLAlchemy 2.0.51. The operator must secure the runtime and its dependencies
before certifying them.

Create `registration.json` in the protected installation with absolute paths and the actual lowercase SHA-256 hashes. Obtain the profile generation from `rufa.exe inspect-profile-generation <absolute-profile-directory>`. Compute each file hash from the installed file with `Get-FileHash -Algorithm SHA256`. The `python` path identifies the private Python executable. Set `runtime_authority` only when the operator has secured that runtime and its dependencies.

```json
{
  "version": 1,
  "source": "C:/private/pyfa-source",
  "game_db": "C:/private/pyfa/app/eve.db",
  "profile": "C:/private/pyfa-profile",
  "backup": "C:/private/rufa-backups",
  "native_sha256": "<installed rufa.dll SHA-256>",
  "verifier_sha256": "<installed rufa.exe SHA-256>",
  "launcher_sha256": "<installed launcher.py SHA-256>",
  "python": "C:/private/python/python.exe",
  "python_sha256": "<private python.exe SHA-256>",
  "profile_generation": "<generation from inspect-profile-generation>",
  "runtime_authority": "operator_certified_private_runtime"
}
```

To override the saved Pyfa interface language, add `"pyfa_language": "ja_JP"` to the registration before computing its hash. Use two lowercase letters, an underscore and two uppercase letters. Omit the field to follow the saved UI preference. Restart the registered desktop after changing the registration.

For translated Pyfa labels, install the matching Windows release's `app/locale/<locale>/LC_MESSAGES/lang.mo` files under `<source>/locale/<locale>/LC_MESSAGES/` in the trusted runtime. The source archive alone lacks compiled catalogs. Without one, wx may translate a standard menu while Pyfa's own labels stay English. An unknown locale such as `xx_YY` falls back to `en_US`. The override leaves saved preferences and game-data selection unchanged.

To set Pyfa logging at startup, add an optional `pyfa_logging` object to the registration before computing its hash. Omitting it keeps debug off, the level at Error and agent log dumps disabled. Each member is optional.

```json
{"pyfa_logging":{"debug":true,"level":"Warning","allow_dump":false}}
```

The Debug Logging checkbox in Pyfa reflects startup state. Change the registration and restart to change that state. The level accepts 1–32 ASCII letters. Pyfa recognizes Debug, Info, Warning, Error and Critical without regard to case. Other names fall back to Error. In debug mode this level filters console output. The launcher routes Pyfa stdout to the MCP host's stderr. Host logs and local log files can contain sensitive details. Control access to both. Enable `allow_dump` only when the agent may invoke **Dump All Logs** on this desktop. It does not grant log content access through Rufa.

Compute the lowercase SHA-256 of the final `registration.json`. Configure the
client to run the protected `rufa.exe` with that hash. Recompute the hash
after any registration change.

```powershell
C:/private/rufa-install/rufa.exe mcp --eve-db C:/private/pyfa/app/eve.db --live-registration C:/private/rufa-install/registration.json --registration-sha256 <registration-sha256>
```

## Verify attachment

After [connecting](setup.md#connect-and-verify), call `attach_profile` for the
registered directory. Verify `access.mode` is `managed_offline` or `managed_live`
as requested before [saving a fit](pyfa-profiles.md#saving-and-recovering-fits).
The live launcher acquires the lease and verifies a protected snapshot before
Pyfa upgrades a schema 50 profile to schema 51. If the coordinator disconnects
with human work pending, the desktop stays open and retains its lease.

For live capture, show the Ammo, Base Name and State columns and select a supported fit. Call `attach_profile` for the registered profile and inspect `access.effective_fit_capture`. Use the returned profile handle and `access.profile_generation` in `capture_live_fit`. The capture reads effective desktop state and creates an immutable workspace revision. It adds no profile writes. Pyfa commits the charge and undo commands before posting `FitChanged`. For a rocket Caracal, check `access.live_caracal_ammunition_capture` for live capture and `access.live_caracal_copy` for named copies of saved fits. With Pyfa's new-fit defaults also require `access.live_caracal_defaults`. Use a matching server, launcher and native library. For the archived All 5 Vexor, check `access.live_vexor_drone_capture` and use its captured pilot and fitting metrics to compare Hobgoblin I deployment. [Live capture workflow](pyfa-profiles.md#live-desktop-workflow)

For the three-launcher All 5 Kestrel, also show the Heat column and check `access.live_kestrel_heat_capture`. Compare the read-only revision with `evaluate_fits`, `pilots: ["captured"]` and `metrics: {"kind":"rack_heat"}`. Pyfa's overload command and Undo commit their states before refreshing the visible rows. Recapture the selected fit to compare the new state with the earlier revision.
