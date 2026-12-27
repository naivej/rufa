# EVE Online account (ESI) setup

EVE Online sign-in works out of the box with the [default setup](../README.md#setup) — you don't need to register your own EVE developer app. Just ask your AI agent to connect your character or send a fit to EVE Online, and Rufa gives you a local link to sign in through EVE's official login page.

## How it works by default

No network requests happen at startup; EVE access only wakes up when you ask:

- **Saved read-only login:** On your first sign-in, Rufa opens a confirmation page in your browser and remembers read-only access (your trained skills, security status, and in-game fittings) in your system's built-in secure storage (Windows, macOS Keychain, or Linux Secret Service).
- **Review before sending fits to EVE:** When you send fits to EVE Online, Rufa opens a local review page where you can inspect or copy each fit in EFT format and pick which ones to send. Approving a batch opens a one-time EVE sign-in that is discarded right after the upload — your agent can't post or delete in-game fittings on its own.
- **Using more than one AI app:** Multiple AI apps can share the same setup. Just avoid signing in or reviewing fits in two apps at the exact same moment, and disconnect a saved character in one app before reusing it in another.

## Optional modes

To customize EVE sign-in, add any of these options to `"args"` in your [MCP settings](../README.md#setup):

- **`--no-esi`** — Turn off EVE account features completely (stay offline).
- **`--esi-session-only`** — Don't save your login; ask to sign in again after each restart.
- **`--no-esi-push`** — Allow reading your character, but block sending and deleting in-game fittings (even if enabled in a custom app below).
- **`--esi-remember <name>`** — Save a separate login under a custom name instead of `default` (handy for alts; use 1–32 lowercase letters, numbers, or hyphens).
- **`--esi-review-minutes N` / `--esi-push-minutes N`** — Change how many minutes (default `5`) you have to review a batch and finish uploading after you approve it.
- **`--esi-check-on-start`** — Check right at startup whether your saved login is ready (must be the last item in `"args"`).

## Register an EVE application

Most players never need this. It's only for using your own CCP developer app, choosing a custom local callback port, or enabling session-only fitting deletion.

1. Create a public application on the [EVE Online Developers Portal](https://developers.eveonline.com/applications) with `esi-skills.read_skills.v1`, `esi-fittings.read_fittings.v1`, and (if you want to send fits) `esi-fittings.write_fittings.v1`.
2. Save your client ID and exact local callback URL in a local JSON file (never put client secrets or passwords in this file or in chat):

   ```json
   {"client_id":"<your client ID>","redirect_uri":"http://127.0.0.1:<registered-port>/esi/callback"}
   ```

3. Add `"--esi-registration", "/absolute/path/to/registration.json"` to `"args"` in your MCP settings. Custom apps start in session-only read mode; add any of these if you want more:
   - **`--esi-remember <name>`** (and optionally `--esi-check-on-start` last) to save your read-only login across restarts.
   - **`--esi-push-on-demand`** (and optionally `--esi-review-minutes` / `--esi-push-minutes`) to enable browser-approved fitting uploads.
   - **Posting and deleting fits (legacy mode):** Add `"allow_fitting_writes": true` to the JSON file (and omit `--esi-remember`, `--esi-push-on-demand`, and `--esi-check-on-start`) to allow session-only posting and deleting of fits.

Restart your AI app and ask it to check your EVE connection to confirm it's active.
