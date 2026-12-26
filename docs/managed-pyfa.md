# Managed Pyfa setup

By default, Rufa can already **read** your Pyfa profile (`~/.pyfa`) with no extra flags — see [README](../README.md#setup). You only need this guide if you want Rufa to **save changes back into Pyfa** or **work alongside an open Pyfa window**.

## Choose a mode

| Mode | What it lets you do | Setup effort | While using Rufa |
| --- | --- | --- | --- |
| **Offline saves** | Save, copy, rename, or delete fits and update pilot skills directly in Pyfa, with automatic backups | **Easy** — two folder paths | Keep ordinary Pyfa closed |
| **Live desktop** | Co-pilot Pyfa together: your agent sees open tabs, temporary skill tweaks and Undo/Redo history, and updates appear live in the window | **Advanced** — needs Pyfa's Python source and a private Python environment | Rufa launches its own Pyfa window (keep ordinary Pyfa closed) |

Start with **Offline saves** unless you specifically want live tab visibility and co-piloting inside the Pyfa window.

In `describe_environment`, `detected_pyfa_profile.read_only` is false when the detected directory matches the offline or live profile registered at startup. Check `attach_profile` for the current `access.mode` and capabilities. If the database has been replaced, the attachment can fall back to `committed_only`.

## Before you start (both modes)

Test on a copy of your Pyfa profile first, and keep ordinary Pyfa closed while Rufa has write access — ordinary Pyfa does not check Rufa's lock file.

1. Pick your local Pyfa profile folder (the folder containing `saveddata.db`, e.g. `~/.pyfa` or a copy) and create a separate, private owner-only backup folder outside it on the same local drive (allow ~1 GiB for automatic backups).
2. Create a 1-byte lock file named `rufa-profile.lease` next to `saveddata.db` if it is not already there (leave any existing lease or backup files alone):
   - **Windows (PowerShell):** `[IO.File]::WriteAllBytes("C:\path\to\pyfa-profile\rufa-profile.lease", [byte[]]@(0))`
   - **macOS / Linux:** `printf '\0' > /path/to/pyfa-profile/rufa-profile.lease`

## Offline saves

Add your profile and backup folders to `"args"` in the MCP config from [README](../README.md#setup):

```json
"args": [
  "mcp",
  "--offline-profile", "/absolute/path/to/pyfa-profile",
  "--offline-backup", "/absolute/path/to/rufa-backups"
]
```

Restart your MCP client and ask your agent to inspect or save a fit — Rufa backs up `saveddata.db` automatically before every change.

## Live desktop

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

### Optional desktop settings

You can add these optional keys to `registration.json`:

- **`pyfa_language`:** Override Pyfa's UI language (e.g. `"ja_JP"`) without changing game data language or saved preferences. For translated labels, copy `app/locale/<locale>/LC_MESSAGES/lang.mo` from the Pyfa Windows archive into `<source>/locale/<locale>/LC_MESSAGES/`.
- **`pyfa_logging`:** Override Pyfa's logging settings (e.g. `{"debug":true,"level":"Warning","allow_dump":false}`). Leave `allow_dump` false unless you want your agent to be able to trigger Pyfa's **Dump All Logs** action (logs can contain sensitive local data).
