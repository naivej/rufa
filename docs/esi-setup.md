# EVE Online account (ESI) setup

You do **not** need to register your own CCP developer application to connect EVE Online to Rufa. With the default `rufa mcp` setup (see [README](../README.md#setup)), just ask your agent to connect your character or send a fit to Tranquility — Rufa gives you a local link to sign in through EVE Online's official login page.

## Default mode (zero setup)

When you run `rufa mcp`, EVE access is ready out of the box with no background network requests at startup:

- **Remembered read-only login (`default`):** On your first sign-in, Rufa opens a local confirmation page (`http://127.0.0.1:34567/...`) and saves read-only access (your character's trained skills, security status and in-game fittings) in your system's secure credential store (Windows Credential Protection, macOS Keychain, or Linux Secret Service).
- **One-time browser-approved fitting push:** Sending fits to Tranquility opens a local review page showing each fit in copyable EFT format. You choose which fits to send and approve a separate one-time write sign-in on EVE Online; the write permission is used once and immediately discarded. Direct agent posting and fitting deletion stay off.
- **Multiple MCP clients supported:** Idle clients can share the same configuration. A sign-in or review holds the callback port until the sign-in finishes or the last review result expires. Results stay available for five minutes. Release a remembered connection before resuming its slot in another client.

## Optional modes

Add any of these flags to `"args"` in the MCP config from [README](../README.md#setup):

- **`--no-esi`:** Disable EVE account tools completely for offline-only sessions.
- **`--esi-session-only`:** Keep sign-ins in memory only — sign in again after restarting instead of saving access to your OS credential store.
- **`--no-esi-push`:** Keep read-only character access and disable both posting and deletion, including legacy writes enabled in a custom registration.
- **`--esi-remember <slot>`:** Use a separate named login slot (e.g. for an alt; `1–32` lowercase letters, digits or hyphens) instead of `default`.
- **`--esi-review-minutes N` / `--esi-push-minutes N`:** Change the time limits (in minutes, each defaulting to `5`) for reviewing a batch and finishing the upload after you approve it.
- **`--esi-check-on-start`:** Must appear last; automatically check whether your remembered login is ready when Rufa starts.

## Register an EVE application

Only needed if you prefer your own CCP developer app, a different local callback port, or legacy session-only fitting deletion.

1. Register a public application on the [EVE Online Developers Portal](https://developers.eveonline.com/applications) with `esi-skills.read_skills.v1`, `esi-fittings.read_fittings.v1`, and (for fitting pushes) `esi-fittings.write_fittings.v1`.
2. Save your client ID and exact local callback URL in a local JSON file (never put client secrets or passwords in the file or chat):

   ```json
   {"client_id":"<Rufa client ID>","redirect_uri":"http://127.0.0.1:<registered-port>/esi/callback"}
   ```

3. Pass `"--esi-registration", "/absolute/path/to/registration.json"` in your MCP `"args"`. With a custom registration, Rufa starts in session-only read mode unless you also add:
   - **`--esi-remember <slot>`** (plus optional `--esi-check-on-start` last) to save read-only sign-ins across restarts.
   - **`--esi-push-on-demand`** (plus optional `--esi-review-minutes N` / `--esi-push-minutes N`) to enable one-time browser-approved Tranquility fitting pushes.
   - **Legacy fitting writes:** Add `"allow_fitting_writes": true` to the JSON file (and omit `--esi-remember`, `--esi-push-on-demand`, and `--esi-check-on-start`) to allow session-only fitting posting and deletion.

Restart your MCP client and ask your agent to check your EVE connection to confirm it is active.
