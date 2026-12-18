# EVE Online accounts

## Register an EVE application

For ESI access, have the player register a Rufa application with CCP
with `esi-skills.read_skills.v1` and `esi-fittings.read_fittings.v1`. Use the
public client ID and exact registered loopback callback in a local JSON file.
Keep client secrets and credentials out of the file and chat.

```json
{"client_id":"<Rufa client ID>","redirect_uri":"http://127.0.0.1:<registered-port>/esi/callback"}
```

Append `--esi-registration PATH` after the database and any Pyfa options in
the [MCP configuration](setup.md#connect-and-verify). Use the absolute JSON
path. By default the read-only session ends when Rufa exits.

- For [remembered read-only access](#remembered-read-only-slots), append
  `--esi-remember SLOT` with 1–32 lowercase ASCII letters, digits or hyphens.
  Append `--esi-check-on-start` last only for an explicitly requested background
  check. Otherwise resume manually.
- For [fitting changes](#consented-fitting-post-and-delete), also enable
  `esi-fittings.write_fittings.v1` in CCP's registration and add
  `"allow_fitting_writes": true` to the JSON. Omit both remember and startup
  check options. Have the player choose fitting changes at sign-in.

Restart Rufa after configuration changes and verify access below.

## Sign-in and session reuse

On a server with ESI registration, list active connections through
`get_esi_connection` first. Match server, EVE character ID and granted scopes.
Several handles can belong to one character. Reuse an authorized `connection`.
A Pyfa account link supplies no Rufa authorization.

If the selected slot has a remembered grant, try [manual resume](#remembered-read-only-slots).
For fresh access, call `begin_esi_connection`. Check `remember_grant` before
presenting `sign_in_url`. The player opens the link on the computer running
Rufa and enters credentials only on CCP's site. Poll `get_esi_connection` with
the returned `attempt`. Use `cancel_esi_connection` for an abandoned attempt.
Verify the resulting connection and character before `read_esi_character`.

## Remembered read-only slots

A slot retains read-only access for one character under the current OS
user. When `remember_grant` is true, explain that persistence and get the
player's consent before continuing. A background startup check contacts EVE
and requires separate opt-in. It creates no session handle. Write-enabled
registrations require a separate session without a remembered slot.

Windows uses DPAPI. Linux needs an unlocked default Secret Service collection
on the same user's session bus. The Apple Silicon implementation uses the
default Keychain and awaits verification on a Mac. Unix keeps only empty
slot lock files in the account's private `.rufa-esi` directory. Leave them
in place. One process can own a given registration and slot at a time.

Rufa uses the same Unix store from first access until exit. If the default
changes, restore the original store before resuming or forgetting a grant.
Unlock it in the desktop's password manager. Rufa declines store prompts.
If the store stays locked or unavailable, restart
without `--esi-remember` and `--esi-check-on-start` for a session-only
connection. This works on headless Linux. The browser still needs to reach
the registered loopback address. Never export the refresh grant to a file.

If the connection list has no matching handle, act on `startup_check` for the
selected slot. An empty slot needs a fresh sign-in.

| `startup_check` | Action |
| --- | --- |
| Absent | For a remembered grant, call `resume_esi_connection` manually. |
| `checking` | Wait and list again with `get_esi_connection`. |
| `ready` | Call `resume_esi_connection` to consume the fresh authorization once. |
| `unchecked` | The result expired or was consumed. Resume explicitly to check again. |
| `temporarily_unavailable` | Retry resume later. |
| `sign_in_required` | Ask the player to sign in again. |

Use `release_esi_connection` to close the session while retaining manual
resume. With player approval, `forget_esi_connection` stops the pending check,
disconnects the slot and removes its local grant. The player can revoke CCP
consent separately through EVE Online.

## Importing fittings and refreshing linked pilots

For a fit comparison, select the owning character and fitting ID from
`read_esi_character`. Serialize one fitting record unchanged, preserving flags
and quantities. Import it with `derive_fit` as offline ESI JSON. Check named
bays, cargo and omission warnings before comparing the retained revision.
For skill requirements use trained levels. Reading security status leaves the
saved Pyfa pilot unchanged.

To refresh a linked pilot, [attach the managed offline profile](pyfa-profiles.md#committed-and-managed-attachment).
Match the connected EVE character ID from `get_esi_connection` to `esi_links`
from `inspect_pyfa_character`. Keep the local pilot and saved account IDs
separate. Capture dependent fits before previewing `refresh_saved_character`.

Review the proposed pilot and changes with the player. Trained levels replace
saved training. Omitted skills clear, so an empty list clears all training.
A security issue leaves the old security status in place. After approval,
commit only the latest preview on the same connection within five minutes
using the [profile guards](pyfa-profiles.md#protected-write-protocol-and-guards).
If it expires, preview again. Verify saved skills and security status by ID and
recapture the affected fits.

## Consented fitting post and delete

Verify the character ID and `esi-fittings.write_fittings.v1` grant with
`get_esi_connection`. The scope permits both actions. Use `manage_esi_fittings`
to preview the exact change and obtain separate player approval for each request.
Discard unwanted previews with `cancel_preview`. After approval, send the
returned confirmation on the same connection for the same character within
five minutes of preview creation.

- **Post.** Preview the selected exportable revision with the intended loaded
  charge choice. Show the character, name, description, item locations and
  quantities. After confirmation verify `created` and record `fitting_id`.
- **Delete.** Preview the exact fitting ID or the whole selected character's
  list. Names can repeat and EVE lists can be cached. Check recent changes in
  game and review every selected record with the player. For a single deletion
  repeat the same fitting ID. For a full list use the matching delete-all
  confirmation. Each deletion is independent and processing stops at the first
  problem. Report the issue and distinguish `deleted`, `refused`, `unconfirmed`
  and `unattempted` IDs.

For a lost reply reuse only the original confirmation while valid. After
expiry or an uncertain result, check `read_esi_character` and verify the
character's fittings in game before proposing another change.
