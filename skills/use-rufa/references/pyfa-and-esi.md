# Pyfa profiles and EVE accounts (ESI)

## Committed vs. live Pyfa state

- **`capture_fit` (committed)** reads persisted SQLite state from `saveddata.db`. It works in standalone mode with no startup flags (`committed_only`). Call `describe_environment` to check `detected_pyfa_profile` or omit `save_directory` in `attach_profile` to attach the auto-detected Pyfa profile (`~/.pyfa` or portable `saveddata/`).
- **`capture_live_fit` (live)** reads the active tab on a cooperating managed Pyfa desktop (`managed_live`), including temporary skill tweaks and unsaved UI selections.
- Before switching tabs or applying desktop changes, check `inspect_live_tabs` so you do not interrupt pending player edits (such as an active Notes draft).
- When live and saved numbers diverge, capturing both into the same workspace and evaluating with `captured` pilots isolates whether temporary skill edits, drone deployment, or global pilot/damage overrides caused the difference.
- Keep ordinary Pyfa closed for the target profile during `managed_offline` or `managed_live` access — stock Pyfa does not honor Rufa's profile lease.

## Safe writes and recovery

- Managed writes use three protections: **optimistic revision guards** (check the tool schema for the required `expected_*` fields), **explicit preview before commit**, and a caller-supplied **`operation_id`**.
- Show the player the previewed effects (and any partial/skipped rows on imports) before committing. If the proposal changes, preview again with a fresh `operation_id`.
- **Uncertain outcomes:** Use `recover_save_receipt` (works even after workspace release or server restart) or retry the exact original request with its `operation_id` to confirm whether a lost-reply write landed.
- Check `persistence`, `desktop_visibility` and `open_action` separately on save receipts: an offline save can commit cleanly while leaving desktop opening pending.
- When chaining further edits on a modified fit or checking derived stats after a pilot/profile change, recapture by saved ID so your guards and stats stay current.
- Before deleting a saved pilot or combat profile, check for referencing fits and reassign them first.

## EVE Online accounts (ESI)

- **Three separate identities:** A saved Pyfa pilot, a Pyfa account link (`esi_links`), and an authenticated Rufa ESI session (`connection`) are distinct. A Pyfa link supplies no authorization to Rufa.
- **Session reuse & sign-in:** Check `get_esi_connection` first to reuse an active handle matching the character and scopes. For fresh sign-in, present `sign_in_url` for the player to open on the machine running Rufa and sign in on CCP's site; never ask for credentials or callback data.
- **Remembered slots:** When `remember_grant` is true, explain that continuing stores read-only access for the current OS user and get consent before proceeding.
- **Refreshing linked pilots:** Preview `refresh_saved_character` first. Trained levels replace saved training and omitted skills clear (an empty list clears all training); a failed security lookup leaves the previous security status intact.
- **Posting and deleting EVE fittings:**
  - **One-time push mode (default, or `--esi-push-on-demand` with custom registrations):** `manage_esi_fittings` exposes only `preview_post`, `post_status` and `cancel_preview` on `Tranquility` (for Thunderdome, offer `export_fit` with `format: "eft"`). Direct posting and deletion are disabled. Pass explicit `loaded_charges` (and optional `include_notes`, default `false`) for one fit or an ordered `fits` list; present `review_url` to the player so they review expandable EFT tabs (with Copy EFT), authorize write-only access in a separate tab, and confirm in the original review tab. Never ask for or repeat note text, tokens or approval secrets. If a `preview_post` reply is lost, call `get_esi_connection` with `{"operation":"list"}` and check `active_reviews` plus `post_status` before presenting a recovered link. Use `post_status` and `cancel_preview` with `review_id` and `character_id` even after disconnect. Verify created fitting IDs with `read_esi_character` and respect `retry_after_seconds` / `retry_remaining_seconds` on HTTP 429 without retrying. For `outcome_unknown`, ask the player to check personal fittings in EVE. A cached list cannot prove a fitting is missing. The player can acknowledge the result in the original verified tab or, if it is gone, after authorizing the next review. Acknowledgement sends nothing. Create still requires a separate click.
  - **Legacy session-only write mode (`allow_fitting_writes: true`):** Preview each action with `manage_esi_fittings` and obtain separate player approval before confirming. EVE fitting lists can be cached and deletions are not atomic (stopping at the first failure) — report partial outcomes clearly and verify in-game state via `read_esi_character` after any uncertain result before proposing another change.
