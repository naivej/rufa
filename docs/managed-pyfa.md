# Managed Pyfa setup

For read-only access, use [plain Rufa](../README.md#setup). To save fits or
share a Pyfa window, **close ordinary Pyfa** and keep it closed throughout
managed use. Ordinary Pyfa ignores the profile lease. Try a disposable copy
of your profile first.

## Offline saves

Run this command from a terminal.

```sh
rufa setup-offline
```

Paste the printed `rufa` server entry into your MCP client and restart it.
Offline setup needs the Rufa binary, the matching `eve.db` and an existing
schema 51 profile. Setup works without Python or network access.
Rufa backs up the profile before each managed write.

## Live desktop

Keep the executable, native library and `launcher.py` together from one
trusted release archive. A single binary copied into Pyfa needs the other
two files for live setup. Check the archive before extracting it. Setup
checks the launcher and required native symbols. Different builds can
export the same symbols.

Install standard 64-bit release CPython 3.12, 3.13 or 3.14 with the usual GIL.
The setup workflow has been replayed on Windows x64 for all three minors.
Native Linux and macOS setup qualification is pending. Run the command
below, paste the complete server entry and restart the MCP client. Rufa
starts a shared Pyfa window when the server starts.

```sh
rufa setup-live
```

First setup downloads pinned Pyfa source and packages. It uses an installed
Python, creates a private virtual environment and installs hash-checked
requirements with uv if available, otherwise venv and pip. A failed installer
reports the error. Setup never installs Python or operating system packages.
Keep the private installation under your own control.

- Use `--python PATH` to select the interpreter. Windows Store aliases cannot
  serve as the interpreter. Use `--pyfa-source PATH` for a clean, exact
  extraction of the pinned source ZIP. Package installation may still need
  the network.
- For an interface language override, use `--locale ja_JP` or another
  available language. Setup checks the compiled catalog in `locale` beside
  `eve.db` against the matching Pyfa Windows archive.
- Linux uses the pinned GTK3 wheel built for Ubuntu 22.04. If a shared library
  such as libtiff is missing, check the diagnostic. With a compiler, GTK3
  development headers and wx build prerequisites installed, explicitly retry
  with `--wx-source` to build the pinned wxPython source locally.

## Paths and access

Use absolute paths for overrides. Setup looks for `eve.db` beside the
executable, in `app` or in the macOS Resources directory. Use `--eve-db PATH`
for a separate Pyfa installation. Setup looks for `saveddata.db` in
`saveddata`, `app/saveddata` and then `~/.pyfa`. Use `--profile PATH` to
supply another profile directory. A schema 50 profile requires live mode.
Only the leased desktop startup can migrate it after a verified backup.

The default `--backup` and `--install` directories are `backups` and `live`
under the following locations.

| System | Private storage |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Rufa` |
| Linux | `$XDG_DATA_HOME/rufa` or `$HOME/.local/share/rufa` |
| macOS | `$HOME/Library/Application Support/Rufa` |

Use separate private local directories outside Pyfa. Keep backups on the
profile's volume and allow about 1 GiB for them. Setup creates missing private
roots and the one-byte `rufa-profile.lease`, preserving existing permissions
and backups. On Unix use owner-only profile and lease permissions. On Windows
use private NTFS storage. If a lease is busy, stop the managed client and
desktop before retrying. Leave the lease in place.

The managed registration becomes the default for `attach_profile({})` even
after moving the executable. Check `describe_environment.detected_pyfa_profile`
for the selected path and `attach_profile` for `access.mode`. An explicit
`save_directory` selects another profile read-only. A changed database may
also lose managed access. Setup leaves the MCP client configuration untouched.
Use `--json` for status, warnings or structured failure details. Copy only
the server entry into your client.

## Refresh and recovery

After updating Rufa or a system Python patch, stop the managed client and
desktop. From the current extracted release run the following command, adding
`--install PATH` if you chose a custom base.

```sh
rufa setup-live --refresh
```

Replace the complete MCP entry and restart the client. Refresh verifies the
old registration, installed files and database identity, then publishes a
separate release using the existing source and environment offline. Keep
previous releases while any client references them. A changed Python minor,
Pyfa pin, replaced database, modified environment or manually edited
registration requires a fresh private `--install` or the manual procedure.

Repeat an identical setup to reprint its entry. Failed staging leaves the
previous published configuration in place. Inspect the listed paths before
removing unreferenced staging files. Preserve active releases, shared
runtimes, profiles, leases and backups.

## Manual setup

1. Pick your local Pyfa profile folder (the folder containing `saveddata.db`, e.g. `~/.pyfa` or a copy) and create a separate, private owner-only backup folder outside it on the same local drive (allow ~1 GiB for automatic backups).
2. Create a 1-byte lock file named `rufa-profile.lease` next to `saveddata.db` if it is not already there (leave any existing lease or backup files alone):
   - In PowerShell set `$path` to the lease path and run `$stream = [IO.File]::Open($path, [IO.FileMode]::CreateNew)`, then `try { $stream.WriteByte(0) } finally { $stream.Dispose() }`.
   - On macOS or Linux run `(umask 077 && set -C && printf '\0' > /path/to/pyfa-profile/rufa-profile.lease)`.

### Offline saves

Add your profile and backup folders to `"args"` in the MCP config from [README](../README.md#setup):

```json
"args": [
  "mcp",
  "--offline-profile", "/absolute/path/to/pyfa-profile",
  "--offline-backup", "/absolute/path/to/rufa-backups"
]
```

Restart your MCP client and ask your agent to inspect or save a fit — Rufa backs up `saveddata.db` automatically before every change.

### Live desktop

Live mode launches a managed Pyfa window from Pyfa's Python source so Rufa can see your open tabs and live edits.

1. **Keep the release files together:** Put the `rufa` binary, native library (`rufa.dll` / `librufa.so` / `librufa.dylib`), and `launcher.py` from the same release in one private folder. Use the same pinned `eve.db` for both `registration.json` and `--eve-db`.
2. **Download Pyfa source:** Download `https://codeload.github.com/pyfa-org/Pyfa/zip/<commit>` using `PYFA_PIN.commit` from `launcher.py`, check its SHA-256 against `source_zip_sha256`, and extract it. The folder containing `pyfa.py` is your `source` path.
3. **Prepare a Python environment:** Create a private Python environment outside the Pyfa source folder and install Pyfa's `wx-binary` dependencies matching the Python, SQLAlchemy, and wxPython versions checked by `validate_runtime` in `launcher.py`.
4. **Read your profile generation ID:**

   ```sh
   rufa inspect-profile-generation /absolute/path/to/pyfa-profile
   ```

5. **Compute lowercase SHA-256 hashes** for the native library (`native_sha256`), `rufa` binary (`verifier_sha256`), `launcher.py` (`launcher_sha256`), and your Python executable (`python_sha256`):
   - **Windows (PowerShell):** `(Get-FileHash -Algorithm SHA256 <file>).Hash.ToLower()`
   - **macOS:** `shasum -a 256 <file> | awk '{print $1}'`
   - **Linux:** `sha256sum <file> | awk '{print $1}'`
6. **Save `registration.json`** next to `rufa`:

   ```json
   {
     "version": 1,
     "source": "<Pyfa source folder>",
     "game_db": "<eve.db path>",
     "profile": "<profile folder>",
     "backup": "<backup folder>",
     "native_sha256": "<native library SHA-256>",
     "verifier_sha256": "<rufa binary SHA-256>",
     "launcher_sha256": "<launcher.py SHA-256>",
     "python": "<Python executable path>",
     "python_sha256": "<Python executable SHA-256>",
     "profile_generation": "<output from step 4>",
     "runtime_authority": "operator_certified_private_runtime"
   }
   ```

7. **Add live arguments to your MCP config:** Compute the lowercase SHA-256 of `registration.json` (step 5) and add both flags to `"args"` in [README](../README.md#setup):

   ```json
   "args": [
     "mcp",
     "--live-registration", "/absolute/path/to/registration.json",
     "--registration-sha256", "<lowercase-sha256-of-registration.json>"
   ]
   ```

   Whenever you edit `registration.json` (for example after a Pyfa database upgrade updates `profile_generation`), recompute `--registration-sha256` and restart your MCP client.

#### Optional desktop settings

You can add these optional keys to `registration.json`:

- **`pyfa_language`:** Override Pyfa's UI language (e.g. `"ja_JP"`) without changing game data language or saved preferences. For translated labels, copy `app/locale/<locale>/LC_MESSAGES/lang.mo` from the Pyfa Windows archive into `<source>/locale/<locale>/LC_MESSAGES/`.
- **`pyfa_logging`:** Override Pyfa's logging settings (e.g. `{"debug":true,"level":"Warning","allow_dump":false}`). Leave `allow_dump` false unless you want your agent to be able to trigger Pyfa's **Dump All Logs** action (logs can contain sensitive local data).
