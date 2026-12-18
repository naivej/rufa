# Managed Pyfa

Choose one mode for the requested profile. Offline saves use the standalone server.
Live access starts a dedicated Pyfa desktop with the matching native library
and `launcher.py` from the [host package](setup.md#get-the-server). Windows
MSW and Linux GTK3 have passed the disposable desktop save and history
pilots. The Apple Silicon Cocoa build awaits native verification. Keep any
unverified combination on a disposable profile.

## Prepare the profile and backups

Verify a new installation with a disposable profile first. Close ordinary
Pyfa for the selected profile and keep it closed during managed use. It
doesn't acquire Rufa's lease. Ensure a writable `rufa-profile.lease` file
exists in the directory containing `saveddata.db`. Leave the file in place.

Create a separate owner-only backup directory outside the profile. For live
access, create a second such directory for the installation. Keep all three
paths local, with private, trusted parent directories. Do not use a network
share, a synced folder or a directory another user can replace.

### Windows

Use NTFS. Run these commands for each new private directory with its
absolute path in `$root`.

```powershell
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
New-Item -ItemType Directory -Path $root -ErrorAction Stop
icacls.exe $root /inheritance:r /grant:r "*${sid}:(OI)(CI)F"
```

### Linux and macOS

Use local storage with advisory locks and exclusive atomic rename. On Linux,
choose a supported local filesystem such as ext4, XFS or Btrfs. In WSL, use
the Linux filesystem. Keep profile, backup and installation directories at
`0700` under the server account, with no extended ACL on macOS. Use regular,
single-link files owned by this user. Keep `saveddata.db` private and writable
only by this account. Stop and resolve shared ownership, aliases or broad
permissions before continuing.

For a new, private setup, set `profile`, `backup` and, for live use, `install`
to absolute paths. Use the existing disposable profile directory. Create the
lease only if absent. Never replace an existing lease or backup lock.

```sh
umask 077
mkdir -m 700 "$backup"
(set -C; printf '\0' > "$profile/rufa-profile.lease")
# Live access only
mkdir -m 700 "$install"
```

### Backup capacity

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

Copy the executable, native library and `launcher.py` into the protected
installation as regular files. Use `rufa.exe` and `rufa.dll` on Windows,
`rufa` and `librufa.so` on Linux, or `rufa` and `librufa.dylib` on macOS.
On Unix use `0700` for the executable and `0600` for the library, launcher
and registration. Use the same [game database](setup.md#get-the-matching-game-database)
for the registration and MCP command. Download the exact Pyfa source from
`https://codeload.github.com/pyfa-org/Pyfa/zip/<commit>` using `PYFA_PIN.commit`
from the launcher. Verify `source_zip_sha256` before extracting it.

Install the source's frozen `wx-binary` dependencies in a private environment
outside the source tree. With uv, set `UV_PROJECT_ENVIRONMENT` for this command
to the new environment's absolute path and use the extracted source root for
`$pyfaSource`.

```powershell
uv sync --project "$pyfaSource" --frozen --python 3.12.12 --no-default-groups --group wx-binary --no-install-project
```

On Unix export `UV_PROJECT_ENVIRONMENT` in the shell before running the
same command. Use the environment's absolute `bin/python` path, retaining
the virtual environment link to the protected base interpreter. On Windows
use `Scripts/python.exe`. The operator must secure the whole runtime, its
parent directories, source and dependencies before certifying them.

Use a native 64-bit GUI session on the host. The launcher checks Python
3.12.12, SQLAlchemy 2.0.51 and wxPython 4.3.1 with wxWidgets 3.3.3. The
required wx ports are `msw`, `gtk3` and `osx-cocoa`, respectively. On Linux
the pinned wx wheel targets Ubuntu 22.04. Check that GTK3 and the wheel's
shared libraries load on the actual host. Check the environment with
`python -I -B -c "import platform, sys, wx, sqlalchemy; print(platform.machine(), sys.version, wx.version(), sqlalchemy.__version__)"`
using its interpreter.

Create `registration.json` in the protected installation. Adapt the Windows
example to the installed host's absolute paths. Obtain the generation by
running the protected executable with `inspect-profile-generation PROFILE_DIR`.
Use lowercase SHA-256 hashes of the installed files. Use `Get-FileHash -Algorithm SHA256`
on Windows, `sha256sum` on Linux or `shasum -a 256` on macOS. For a linked
interpreter hash the executable it points to. Set `runtime_authority` only
after the operator has secured the runtime.

```json
{
  "version": 1,
  "source": "C:/private/pyfa-source",
  "game_db": "C:/private/pyfa/app/eve.db",
  "profile": "C:/private/pyfa-profile",
  "backup": "C:/private/rufa-backups",
  "native_sha256": "<native library SHA-256>",
  "verifier_sha256": "<executable SHA-256>",
  "launcher_sha256": "<installed launcher.py SHA-256>",
  "python": "C:/private/python/python.exe",
  "python_sha256": "<interpreter SHA-256>",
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
client to run the protected executable with that hash. Recompute the hash
after any registration change.

```powershell
C:/private/rufa-install/rufa.exe mcp --eve-db C:/private/pyfa/app/eve.db --live-registration C:/private/rufa-install/registration.json --registration-sha256 <registration-sha256>
```

On Unix, use the same options with absolute Unix paths.

```sh
"$install/rufa" mcp --eve-db "$game_db" --live-registration "$install/registration.json" --registration-sha256 "$registration_sha256"
```

## Verify attachment

After [connecting](setup.md#connect-and-verify), call `attach_profile` for the
registered directory. Verify `access.mode` is `managed_offline` or `managed_live`
as requested before [saving a fit](pyfa-profiles.md#saving-and-recovering-fits).
The live launcher acquires the lease and verifies a protected snapshot before
Pyfa upgrades a schema 50 profile to schema 51. The upgrade retires the
schema 50 registration. Use the new `access.profile_generation` for this
session. Before the next launch, run `inspect-profile-generation` again,
update `profile_generation` in the registration and recompute its SHA-256.
If the coordinator disconnects with human work pending, the desktop stays
open and retains its lease.

For live capture, show the Ammo, Base Name and State columns and select a supported fit. Call `attach_profile` for the registered profile and inspect `access.effective_fit_capture`. Use the returned profile handle and `access.profile_generation` in `capture_live_fit`. The capture reads effective desktop state and creates an immutable workspace revision. It adds no profile writes. Pyfa commits the charge and undo commands before posting `FitChanged`. For a rocket Caracal, check `access.live_caracal_ammunition_capture` for live capture and `access.live_caracal_copy` for named copies of saved fits. With Pyfa's new-fit defaults also require `access.live_caracal_defaults`. Use a matching server, launcher and native library. For the archived All 5 Vexor, check `access.live_vexor_drone_capture` and use its captured pilot and fitting metrics to compare Hobgoblin I deployment. [Live capture workflow](pyfa-profiles.md#live-desktop-workflow)

For the three-launcher All 5 Kestrel, also show the Heat column and check `access.live_kestrel_heat_capture`. Compare the read-only revision with `evaluate_fits`, `pilots: ["captured"]` and `metrics: {"kind":"rack_heat"}`. Pyfa's overload command and Undo commit their states before refreshing the visible rows. Recapture the selected fit to compare the new state with the earlier revision.
