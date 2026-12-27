# Managed Pyfa setup

By default, Rufa can already read your Pyfa fits without extra setup (see [Setup](../README.md#setup)). Follow this guide if you want Rufa to **save changes back to Pyfa** — either **directly to your Pyfa save file** while Pyfa is closed, or **through a live Pyfa window** you use together.

## Choose a mode

| Mode | How it works | What it adds | What you need |
| --- | --- | --- | --- |
| **Offline saves** *(start here)* | Edits your Pyfa save file (`saveddata.db`) **directly** (Pyfa stays closed) | Save, copy, rename, or delete fits and update pilot skills, with automatic backups | Just Rufa and Pyfa (no Python or internet) |
| **Live desktop** | Works **through Pyfa** — Rufa opens a Pyfa window you use together | Everything in Offline saves, plus co-piloting: your agent sees open tabs, temporary skill tweaks, and undo history, and changes appear live | Full unpacked Rufa folder + Python 3.12–3.14 |

## Before you start

- **Close your regular Pyfa app** before running setup and whenever Rufa has write access. Regular Pyfa doesn't check whether Rufa is editing your fits, so running both at once can cause conflicts.
- **Safe to try:** Setup never opens Pyfa, edits your fits, signs in to EVE, or changes your AI app's settings — Rufa stays read-only until you paste the printed entry into your AI app. Want to test first? Point setup at a copy of your Pyfa profile folder with `--profile`.

## Offline saves

No Pyfa window runs in this mode — Rufa updates `saveddata.db` directly and backs it up before every change.

Open a terminal and run:

```sh
rufa setup-offline
```

Paste the printed `rufa` entry into your AI app's MCP settings and restart it.

- **Never opened Pyfa before?** Launch and close it once so it creates your profile first.
- **Profile from an older Pyfa version?** Use **Live desktop** below so Rufa can back it up and upgrade it safely on first launch.

## Live desktop

Rufa launches its own Pyfa window and makes changes through Pyfa itself, so you and your agent share the same live session.

Before running setup:

- **Keep the unpacked files together** in one folder: `rufa`, `launcher.py`, and its companion library (`rufa.dll` on Windows, `librufa.so` on Linux, or `librufa.dylib` on macOS) from the **same** download. A lone `rufa` file copied into Pyfa isn't enough.
- **Use standard 64-bit Python** (3.12, 3.13, or 3.14 — avoid preview, free-threaded, or Windows Store builds; Rufa won't install Python for you).
- **Platform note:** Fully tested on 64-bit Windows. Linux (x86_64) and Apple Silicon macOS support is included, with full testing still in progress.

Open a terminal in that unpacked Rufa folder and run:

```sh
rufa setup-live
```

On the first run, Rufa downloads the matching Pyfa files and Python packages into a private folder, then prints a complete MCP entry. Paste that entire entry into your AI app and restart it.

### Optional live setup flags

- **`--python PATH`** — Point to a specific Python executable.
- **`--pyfa-source PATH`** — Use a clean local copy unpacked from the matching Pyfa source ZIP instead of downloading it (first setup still downloads Python packages).
- **`--locale <code>`** — Change Pyfa's window language (for example, `ja_JP`; supports `en_US`, `es_ES`, `fr_FR`, `it_IT`, `ja_JP`, `ko_KR`, `ru_RU`, `tr_TR`, `zh_CN` when the matching `locale/<code>/LC_MESSAGES/lang.mo` file sits beside `eve.db`).
- **`--wx-source`** *(Linux only)* — Build Pyfa's GUI library (wxPython) locally if the prebuilt Linux package reports a missing system library (such as `libtiff`); requires a C/C++ compiler and GTK3 development packages.

## Custom folders and defaults

When you don't pass folder flags, setup looks next to the `rufa` program itself (not whichever folder your terminal is currently in):

- **Pyfa game data (`eve.db`):** Looks beside `rufa`, in `app/eve.db`, or in macOS `Resources/eve.db`. Add `--eve-db PATH` if `rufa` isn't inside your Pyfa folder.
- **Your Pyfa fits (`saveddata.db`):** Looks in `saveddata/`, `app/saveddata/`, or your default Pyfa folder (`~/.pyfa` on macOS/Linux, `%USERPROFILE%\.pyfa` on Windows). Add `--profile PATH` to pick another folder (such as a test copy).
- **Backups and live files (`--backup` / `--install`):** Stored privately in `backups` and `live` inside:

| System | Default folder |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Rufa` |
| Linux | `$XDG_DATA_HOME/rufa` (or `$HOME/.local/share/rufa`) |
| macOS | `$HOME/Library/Application Support/Rufa` |

Good to know:

- Use full (absolute) paths for flags, and keep your backup and live folders outside your Pyfa folder.
- Keep backups on the **same local drive** as your profile (needs about 1 GiB of free space; use `--backup PATH` if your profile lives on another drive). Use a local NTFS drive on Windows, and keep these folders private to your user account on macOS/Linux.
- Setup creates a tiny lock file (`rufa-profile.lease`) next to `saveddata.db` — leave it in place. If setup says the profile is busy, close your AI app and Pyfa window, then try again.
- Once connected with the printed config, Rufa always opens that chosen profile for saving. Any other profile stays read-only, and replacing `saveddata.db` by hand also falls back to read-only for safety.
- Run `rufa setup-offline --help` or `rufa setup-live --help` to see all options (add `--json` for machine-readable output).

## Updating and troubleshooting

### Refreshing a live setup

Close your AI app and Rufa's Pyfa window, then run a refresh after any of these changes:

- **Updating Rufa** — run the command from the **new** unpacked Rufa folder.
- **Updating Python** — after a minor patch update (for example, `3.12.11` → `3.12.12`).
- **Upgrading an older Pyfa profile** — right after Live desktop upgrades it on first launch.

```sh
rufa setup-live --refresh
```

Add `--install PATH` if you used a custom install folder (`--refresh` only accepts `--install` and `--json`). Replace the **entire** `rufa` entry in your AI app with the new printed entry and restart. Refresh works offline and reuses your existing Pyfa download and Python packages.

If you want to change your profile, backup folder, language, or Python version (such as `3.12` → `3.13`), if a new Rufa release updates its Pyfa version, or if you replaced `saveddata.db` or edited files inside the live folder, run `rufa setup-live` with a fresh `--install PATH` instead.

### If setup fails or you need the config again

- **Your data stays safe:** Failed runs print no config and leave your fits, backups, and any working previous setup untouched.
- **Reprinting a config:** Run the exact same `setup-offline` or `setup-live` command again to verify everything and reprint the entry without re-downloading.
- **Cleaning up leftover folders:** On failure, Rufa prints `Retained <path>` lines for any folders it created. You can delete those failed folders (or start fresh with a new `--install PATH`), but never delete `saveddata.db`, `rufa-profile.lease`, `backups`, `active.json`, or folders under `releases/` or `runtimes/` that your AI app still uses.

## Manual setup (advanced)

<details>
<summary>Show manual setup steps (only needed if you prefer not to run <code>rufa setup-offline</code> or <code>rufa setup-live</code>)</summary>

### Shared steps

1. Pick your local Pyfa profile folder (containing `saveddata.db`) and create a separate private backup folder following the [folder rules above](#custom-folders-and-defaults).
2. Create a 1-byte lock file named `rufa-profile.lease` next to `saveddata.db` if one doesn't already exist (leave any existing lease or backups alone):
   - **Windows (PowerShell):** `$s = [IO.File]::Open("C:\path\to\pyfa-profile\rufa-profile.lease", [IO.FileMode]::CreateNew); try { $s.WriteByte(0) } finally { $s.Dispose() }`
   - **macOS / Linux:** `(umask 077 && set -C && printf '\0' > /path/to/pyfa-profile/rufa-profile.lease)`

### Manual offline setup

Add your profile and backup folders to `"args"` in your [MCP settings](../README.md#setup), then restart your AI app:

```json
"args": [
  "mcp",
  "--offline-profile", "/absolute/path/to/pyfa-profile",
  "--offline-backup", "/absolute/path/to/rufa-backups"
]
```

### Manual live desktop setup

1. **Keep the release files together** in one private folder (`rufa`, the companion library, and `launcher.py` from the same release). Use the same matching `eve.db` for both `registration.json` and `--eve-db`.
2. **Download Pyfa source:** Download `https://codeload.github.com/pyfa-org/Pyfa/zip/<commit>` using `PYFA_PIN.commit` from `launcher.py`, verify its SHA-256 against `source_zip_sha256`, and unpack it. The folder containing `pyfa.py` is your `source` path.
3. **Prepare a Python environment:** Create a private Python environment outside the Pyfa source folder and install Pyfa's `wx-binary` dependencies matching the Python, SQLAlchemy, and wxPython versions checked by `validate_runtime` in `launcher.py`.
4. **Read your profile generation ID:**

   ```sh
   rufa inspect-profile-generation /absolute/path/to/pyfa-profile
   ```

5. **Compute lowercase SHA-256 hashes** for the companion library (`native_sha256`), `rufa` binary (`verifier_sha256`), `launcher.py` (`launcher_sha256`), and your Python executable (`python_sha256`):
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

7. **Update your MCP settings:** Compute the lowercase SHA-256 of `registration.json` (step 5) and add both flags to `"args"` in [Setup](../README.md#setup):

   ```json
   "args": [
     "mcp",
     "--live-registration", "/absolute/path/to/registration.json",
     "--registration-sha256", "<lowercase-sha256-of-registration.json>"
   ]
   ```

   Whenever you edit `registration.json` (for example after a Pyfa profile upgrade changes `profile_generation`), recompute `--registration-sha256` and restart your AI app.

#### Optional desktop settings

Optional keys you can add to `registration.json`:

- **`pyfa_language`:** Override Pyfa's window language (e.g. `"ja_JP"`) without changing game data language or saved preferences. Copy `app/locale/<locale>/LC_MESSAGES/lang.mo` from the Pyfa Windows archive into `<source>/locale/<locale>/LC_MESSAGES/`.
- **`pyfa_logging`:** Override Pyfa's logging settings (e.g. `{"debug":true,"level":"Warning","allow_dump":false}`). Leave `allow_dump` false unless you want your agent to be able to trigger Pyfa's **Dump All Logs** action (logs can contain sensitive local data).

</details>
