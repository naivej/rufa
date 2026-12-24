# Managed Pyfa setup

See [README](../README.md#setup) for the base MCP configuration and mode differences. Live mode launches its own managed Pyfa window and cannot attach to an ordinary running Pyfa window.

## Prepare the profile and backups

Test on a disposable profile first. Finish pending work and close ordinary Pyfa for the target profile, and keep it closed during managed access — ordinary Pyfa does not honor Rufa's lease.

- Use a private local profile directory and a separate owner-only backup directory outside it (live mode also needs a separate private installation directory). Use trusted parent directories, regular single-link files and local storage supporting locks and atomic rename.
- Ensure a writable `rufa-profile.lease` exists beside `saveddata.db` (if absent, create it exclusively with one zero byte). Leave existing leases and backup locks in place.
- Allow space for up to eight pre-write and four pre-upgrade backups of up to 128 MiB each, and keep the backup directory within 256 entries.

## Offline saves

Pass your absolute profile and backup directories to the MCP `"args"` array from [README](../README.md#setup):

```json
"--offline-profile", "/absolute/path/to/pyfa-profile",
"--offline-backup", "/absolute/path/to/rufa-backups"
```

## Live desktop

1. Keep the `rufa` executable, native library (`rufa.dll` / `librufa.so` / `librufa.dylib`) and `launcher.py` from the same release together in the private installation directory with their packaged names. Use the same pinned `eve.db` for both `registration.json` and `--eve-db`.
2. Download `https://codeload.github.com/pyfa-org/Pyfa/zip/<commit>` using `PYFA_PIN.commit` from `launcher.py`, verify `source_zip_sha256` and extract it. Use the directory containing `pyfa.py` as `source`.
3. Install the source's frozen `wx-binary` dependencies in a private Python environment outside the source tree in a native GUI session. Check the interpreter, SQLAlchemy and wxPython versions and wx port against `validate_runtime` in `launcher.py`. Keep the environment's interpreter path even when it links to a base interpreter.
4. Get the profile generation:

   ```sh
   rufa inspect-profile-generation /absolute/path/to/pyfa-profile
   ```

5. Compute lowercase SHA-256 digests for `native_sha256`, `verifier_sha256`, `launcher_sha256`, and `python_sha256` (hash the actual interpreter binary):

   - **Windows (PowerShell):** `(Get-FileHash -Algorithm SHA256 <file>).Hash.ToLower()`
   - **macOS:** `shasum -a 256 <file> | awk '{print $1}'`
   - **Linux:** `sha256sum <file> | awk '{print $1}'`

6. Save `registration.json` beside the `rufa` executable (set `runtime_authority` only after certifying the private runtime):

   ```json
   {
     "version": 1,
     "source": "<Pyfa source directory>",
     "game_db": "<eve.db path>",
     "profile": "<profile directory>",
     "backup": "<backup directory>",
     "native_sha256": "<native library digest>",
     "verifier_sha256": "<Rufa executable digest>",
     "launcher_sha256": "<launcher.py digest>",
     "python": "<environment interpreter path>",
     "python_sha256": "<interpreter digest>",
     "profile_generation": "<generation>",
     "runtime_authority": "operator_certified_private_runtime"
   }
   ```

### Optional desktop settings

- **`pyfa_language`:** Omit to follow the saved UI preference. An override such as `"pyfa_language": "ja_JP"` leaves game data language and saved preferences untouched. For translated Pyfa labels, copy `app/locale/<locale>/LC_MESSAGES/lang.mo` from the Pyfa Windows archive into `<source>/locale/<locale>/LC_MESSAGES/` (the source zip omits compiled translations).
- **`pyfa_logging`:** Omit for debug off, `Error` level and log dumps disabled. An override can set `{"debug":true,"level":"Warning","allow_dump":false}`. Debug output goes to stderr. Enable `allow_dump` only with permission to trigger **Dump All Logs** (it grants no log-reading access, and local logs can contain sensitive data).

### Pass live arguments to MCP

Starting live mode can upgrade a schema 50 profile to schema 51 under lease after a protected snapshot — confirm any migration before launch.

Compute the lowercase SHA-256 of the saved `registration.json` using the command in step 5, then place both values in the MCP `"args"` array from [README](../README.md#setup):

```json
"--live-registration", "/absolute/path/to/registration.json",
"--registration-sha256", "<lowercase-sha256-of-registration.json>"
```

Whenever you edit `registration.json`, recompute `--registration-sha256` and restart the MCP server once pending work is safe.

## Verify attachment

Call `attach_profile` with the registered profile directory and confirm `access.mode` is `managed_offline` or `managed_live` with the expected capability flags.

After a schema upgrade, use the new `access.profile_generation` for the current session; before the next launch, run `inspect-profile-generation` again, update `registration.json`, and recompute `--registration-sha256`. If the coordinator disconnects while human edits are pending, the desktop can remain open holding the lease so those edits are preserved.
