# Managed Pyfa setup

By default, Rufa can already **read** your Pyfa profile (`~/.pyfa`) with no extra flags — see [README](../README.md#setup). You only need this guide if you want Rufa to **save changes back into Pyfa** or **work alongside an open Pyfa window**.

## Choose a mode

| Mode | What it lets you do | Setup | While using Rufa |
| --- | --- | --- | --- |
| **Offline saves** | Save, copy, rename, or delete fits and update pilot skills directly in Pyfa, with automatic backups | Run `rufa setup-offline` (no Python or internet needed) | Keep ordinary Pyfa closed |
| **Live desktop** | Co-pilot Pyfa together: your agent sees open tabs, temporary skill tweaks and Undo/Redo history, and updates appear live in the window | Run `rufa setup-live` (needs 64-bit Python 3.12–3.14) | Rufa opens its own Pyfa window (keep ordinary Pyfa closed) |

Start with **Offline saves** unless you specifically want live tab visibility and co-piloting inside the Pyfa window.

## Before you start

- **Keep ordinary Pyfa closed** during setup and whenever Rufa has write access — ordinary Pyfa does not check Rufa's lock file, so running both at once can conflict. Try a copy of your profile folder first.
- **Setup is safe to run:** Neither command opens Pyfa, modifies your saved fits, signs in to EVE, or edits your MCP client configuration. Plain `rufa mcp` stays read-only; write access only starts when you paste and use the printed server entry.

## Offline saves

Offline setup needs only the `rufa` binary, the matching `eve.db`, and an existing up-to-date Pyfa profile (no Python or internet needed). If you have never opened Pyfa before, open and close it once so it creates `saveddata.db`. If your profile is from an older Pyfa version (schema 50), use **Live desktop** below so Rufa can back it up and upgrade it safely on first launch.

Run this in a terminal:

```sh
rufa setup-offline
```

Paste the printed `rufa` server entry into your MCP client and restart it. Rufa automatically backs up `saveddata.db` before every change.

## Live desktop

Live setup prepares a private Pyfa runtime so Rufa can open and co-pilot its own Pyfa window. Before running it:

- **Keep the release files together:** Put `rufa`, the native library (`rufa.dll` / `librufa.so` / `librufa.dylib`), and `launcher.py` from the **same** Rufa release archive in one folder (a single `rufa` binary copied into Pyfa is not enough for live setup).
- **Install Python 3.12, 3.13, or 3.14 (64-bit):** Use a standard 64-bit release of Python (not a preview, free-threaded, or Windows Store build). Rufa never downloads or installs Python for you.
- **Platform status:** Automated live setup has been tested on Windows (x64) with Python 3.12–3.14. Linux (x86_64) and Apple Silicon macOS support is included, with full platform testing still pending.

Run this in a terminal:

```sh
rufa setup-live
```

On first run, Rufa downloads the matching Pyfa source and verified Python packages into a private folder (using `uv` if installed, otherwise Python's built-in `venv` and `pip`) and prints a complete MCP server entry pointing to its private copy. Paste the full printed entry into your MCP client and restart it — Rufa will open its own Pyfa window when the server starts.

### Optional live setup flags

- **`--python PATH`:** Use a specific Python executable (absolute path).
- **`--pyfa-source PATH`:** Use a clean local folder extracted from the pinned Pyfa source ZIP instead of downloading Pyfa's source (first setup still downloads Python packages over the internet).
- **`--locale <locale>`:** Override Pyfa's UI language (e.g. `--locale ja_JP`; supported: `en_US`, `es_ES`, `fr_FR`, `it_IT`, `ja_JP`, `ko_KR`, `ru_RU`, `tr_TR`, `zh_CN`). Requires the matching `locale/<locale>/LC_MESSAGES/lang.mo` file beside `eve.db`.
- **`--wx-source` (Linux only):** Linux uses a prebuilt Ubuntu 22.04 GTK3 package by default. If setup reports a missing system library (such as `libtiff`), install a C/C++ compiler and GTK3 build headers, then retry with `--wx-source` to build wxPython locally.

## Folders and custom paths

When you omit path flags, setup looks **relative to the `rufa` executable** (not your current terminal directory):

- **Game data (`eve.db`):** Looks beside `rufa`, in `app/eve.db`, or in macOS `Resources/eve.db`. Pass `--eve-db PATH` if `rufa` is outside your Pyfa folder.
- **Pyfa profile (`saveddata.db`):** Looks in `saveddata/`, `app/saveddata/`, and then your default Pyfa folder (`~/.pyfa` on macOS/Linux, `%USERPROFILE%\.pyfa` on Windows). Pass `--profile PATH` to pick another profile folder (such as a test copy).
- **Private storage (`--backup` / `--install`):** By default, Rufa stores automatic backups in `backups` and live desktop files in `live` under:

| System | Default folder |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Rufa` |
| Linux | `$XDG_DATA_HOME/rufa` (or `$HOME/.local/share/rufa`) |
| macOS | `$HOME/Library/Application Support/Rufa` |

Use absolute paths for all flags, and keep backup and live folders private and outside your Pyfa folder. Backups must stay on the **same local drive** as your profile (pass `--backup PATH` if your profile is on another drive) and need about 1 GiB of free space. On macOS/Linux, keep your profile and private folders owner-only; on Windows, use a local NTFS drive.

Setup creates missing private folders and a 1-byte lock file (`rufa-profile.lease`) next to `saveddata.db`, leaving existing backups and permissions alone. Leave `rufa-profile.lease` in place — if setup says the profile is busy, close your MCP client and Pyfa window, then try again.

Once you connect using a printed managed entry, your agent automatically opens that registered profile for saving instead of falling back to `~/.pyfa` — even in live mode, where Rufa runs from its private folder. Opening any other profile folder stays read-only, and replacing `saveddata.db` also falls back to read-only for safety.

Add `--json` to either setup command for structured status, warnings, or error details (copy only the `mcpServers` entry into your MCP client). Run `rufa setup-offline --help` or `rufa setup-live --help` to see all options.

## Updating and troubleshooting

### Refreshing a live setup

Run a refresh after any of these changes:

- **Updating Rufa** — run the command from the **new** extracted release folder.
- **Updating Python** — after a patch update on the same Python minor (e.g. `3.12.11` → `3.12.12`).
- **Upgrading an older profile** — after live desktop startup upgrades an older Pyfa profile (schema 50 → 51) for the first time.

Close your MCP client and managed Pyfa window, then run (add `--install PATH` if you used a custom install folder; `--refresh` accepts only `--install` and `--json`):

```sh
rufa setup-live --refresh
```

Replace the **entire** `rufa` server entry in your MCP client with the new printed entry and restart the client. Refresh works offline — it verifies your existing files and publishes a fresh copy inside your `live` folder while reusing the downloaded Pyfa source and Python environment.

If you want to change your profile, backup folder, language, or Python minor version (e.g. `3.12` → `3.13`), if a new Rufa release updates its pinned Pyfa version, or if you replaced `saveddata.db` or manually edited files inside the managed folder, run `rufa setup-live` with a fresh `--install PATH` instead (or use **Manual setup** below).

### If setup fails or is interrupted

- **Your existing setup stays intact:** Failed runs print no server entry and leave `saveddata.db`, existing backups, and any previous working live setup untouched.
- **Reprinting an entry:** Running the exact same `setup-offline` or `setup-live` command again checks your setup and reprints its server entry without re-downloading anything.
- **Cleaning up leftover files:** When a run fails, Rufa prints `Retained <path>` lines listing any folders it created. After checking those paths, you can delete failed leftover folders — or start clean with a new `--install PATH`. Do not delete `active.json`, any folder under `releases/` or `runtimes/` still used by an MCP client, `saveddata.db`, `rufa-profile.lease`, or `backups`.

## Manual setup

To configure everything by hand instead of running `setup-offline` or `setup-live`:

1. Pick your local Pyfa profile folder (the folder containing `saveddata.db`, e.g. `~/.pyfa` or a copy) and create a separate, private owner-only backup folder outside it on the same local drive (allow ~1 GiB for automatic backups).
2. Create a 1-byte lock file named `rufa-profile.lease` next to `saveddata.db` if it is not already there (leave any existing lease or backup files alone):
   - **Windows (PowerShell):** `$s = [IO.File]::Open("C:\path\to\pyfa-profile\rufa-profile.lease", [IO.FileMode]::CreateNew); try { $s.WriteByte(0) } finally { $s.Dispose() }`
   - **macOS / Linux:** `(umask 077 && set -C && printf '\0' > /path/to/pyfa-profile/rufa-profile.lease)`

### Manual offline setup

Add your profile and backup folders to `"args"` in the MCP config from [README](../README.md#setup):

```json
"args": [
  "mcp",
  "--offline-profile", "/absolute/path/to/pyfa-profile",
  "--offline-backup", "/absolute/path/to/rufa-backups"
]
```

Restart your MCP client and ask your agent to inspect or save a fit — Rufa backs up `saveddata.db` automatically before every change.

### Manual live desktop setup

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
