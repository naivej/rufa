# Managed Pyfa desktop setup

Use a disposable profile to verify a new Windows installation. See [Saving a fit](../skills/use-rufa/pyfa-profiles.md#saving-and-recovering-fits) for supported writes and [Delete and restore a saved fit](../skills/use-rufa/pyfa-profiles.md#delete-and-restore-a-saved-fit) for presenting an offline restore.

The managed desktop uses the archived exact Pyfa source and the matching release `app/eve.db`. Its private runtime must contain Python 3.12.12, wxPython 4.3.1 with wxWidgets 3.3.3, and SQLAlchemy 2.0.51. The launcher verifies the pinned source and game database, executable hashes and runtime versions. The operator is responsible for the integrity and privacy of the full Python runtime and its dependencies.

Build the executable and the native library separately in the Rufa source directory.

```powershell
cargo +nightly-2026-11-16 build --release --locked --features mcp-preview
cargo +nightly-2026-11-16 rustc --release --locked --features mcp-preview --lib --crate-type cdylib
```

The native library can be named `rufa.dll`. Provision an existing `rufa-profile.lease` file in the profile directory. Keep that file in place while the profile is in use. Use separate owner-only protected NTFS directories outside the profile for the backup root and the installation root. Put `rufa.exe`, `rufa.dll`, `launcher.py` and `registration.json` in the installation root. These must be regular files in the protected installation. Do not run ordinary Pyfa concurrently with the registered profile. Ordinary Pyfa does not acquire the Rufa lease.

Create each new directory under an operator-controlled parent. Use its absolute path as `$root` in these commands.

```powershell
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
New-Item -ItemType Directory -Path $root -ErrorAction Stop
icacls.exe $root /inheritance:r /grant:r "*${sid}:(OI)(CI)F"
```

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

Compute the hash of the completed `registration.json`. Configure the MCP client to start the installed executable over stdio with that trusted hash. Rufa starts the registered Python launcher with private inherited control pipes.

```powershell
C:/private/rufa-install/rufa.exe mcp --eve-db C:/private/pyfa/app/eve.db --live-registration C:/private/rufa-install/registration.json --registration-sha256 <registration-sha256>
```

For live capture, show the Ammo, Base Name and State columns and select a supported fit. Call `attach_profile` for the registered profile and inspect `access.effective_fit_capture`. Use the returned profile handle and `access.profile_generation` in `capture_live_fit`. The capture reads effective desktop state and creates an immutable workspace revision. It adds no profile writes. Pyfa commits the charge and undo commands before posting `FitChanged`. For a rocket Caracal, check `access.live_caracal_ammunition_capture` for live capture and `access.live_caracal_copy` for named copies of saved fits. With Pyfa's new-fit defaults also require `access.live_caracal_defaults`. Use a matching server, launcher and native library. For the archived All 5 Vexor, check `access.live_vexor_drone_capture` and use its captured pilot and fitting metrics to compare Hobgoblin I deployment. [Live capture workflow](../skills/use-rufa/pyfa-profiles.md#live-desktop-workflow)

For the three-launcher All 5 Kestrel, also show the Heat column and check `access.live_kestrel_heat_capture`. Compare the read-only revision with `evaluate_fits`, `pilots: ["captured"]` and `metrics: {"kind":"rack_heat"}`. Pyfa's overload command and Undo commit their states before refreshing the visible rows. Recapture the selected fit to compare the new state with the earlier revision.

For an offline server, close all Pyfa processes using the profile. Start the server with the operator-selected profile and protected backup root instead.

```powershell
C:/private/rufa-install/rufa.exe mcp --eve-db C:/private/pyfa/app/eve.db --offline-profile C:/private/pyfa-profile --offline-backup C:/private/rufa-backups
```

The same MCP `save_fit` tool uses the startup registration. Each save creates a verified pre-write backup. For receipt recovery, omit `apply_to_desktop` to read the receipt without waiting for a busy desktop. Set it to true to apply the recorded open choice on the registered desktop. For a restored fit, use the restore operation ID and check the corresponding attachment flag `live_restored_kestrel_presentation`, `live_restored_caracal_presentation` or `live_restored_vexor_presentation`. After a coordinator disconnect, a clean managed desktop closes gracefully. If human work is pending, the desktop stays open and retains the lease so that work is not discarded.

The launcher acquires the profile lease before Pyfa starts. For schema 50, it verifies a protected snapshot before Pyfa upgrades to schema 51. The backup root has separate limits of eight pre-write copies and four pre-upgrade copies. Each copy can be up to 128 MiB. Keep the root within 256 entries and maintain the archive copies before reaching those limits.
