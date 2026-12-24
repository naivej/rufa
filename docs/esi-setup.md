# EVE Online account (ESI) setup

Configure ESI only when you want Rufa to read your character's trained skills, security status or in-game fittings, refresh linked Pyfa pilots, or post/delete EVE fittings.

## Register an EVE application

Register a public Rufa application with CCP enabling `esi-skills.read_skills.v1` and `esi-fittings.read_fittings.v1`. Save the public client ID and exact registered loopback callback in a local JSON file (keep any client secrets and credentials out of the file and chat):

```json
{"client_id":"<Rufa client ID>","redirect_uri":"http://127.0.0.1:<registered-port>/esi/callback"}
```

Append `--esi-registration <absolute-path-to-json>` after `--eve-db` and any [Managed Pyfa](managed-pyfa.md) flags in the [MCP stdio command](../README.md#setup). By default, read-only sessions end when Rufa exits.

## Optional modes

- **Remembered read-only slot:** Append `--esi-remember <slot>` (1–32 lowercase ASCII letters, digits or hyphens) to retain a read-only grant in the current OS user's credential store across restarts. Append `--esi-check-on-start` last only if you explicitly want a background startup refresh check; otherwise resume manually. One process can own a registration and slot at a time.
- **Consented fitting writes:** Enable `esi-fittings.write_fittings.v1` in CCP's registration and add `"allow_fitting_writes": true` to the JSON file. Omit `--esi-remember` and `--esi-check-on-start` (write-enabled registrations use session-only sign-in).

Reload the MCP connection and call `get_esi_connection` with `{"operation":"list"}` to confirm the registration is active.
