# EVE Online account (ESI) setup

Configure ESI only when you want Rufa to read your character's trained skills, security status or in-game fittings, refresh linked Pyfa pilots, or post/delete EVE fittings.

## Register an EVE application

Register a public Rufa application on the [EVE Online Developers Portal](https://developers.eveonline.com/applications) with API access enabling `esi-skills.read_skills.v1` and `esi-fittings.read_fittings.v1`. Save the public client ID and exact registered loopback callback in a local JSON file (keep any client secrets and credentials out of the file and chat):

```json
{"client_id":"<Rufa client ID>","redirect_uri":"http://127.0.0.1:<registered-port>/esi/callback"}
```

Append `--esi-registration <absolute-path-to-json>` after `--eve-db` and any [Managed Pyfa](managed-pyfa.md) flags in the [MCP stdio command](../README.md#setup). By default, read-only sessions end when Rufa exits.

## Optional modes

- **Remembered read-only slot:** Append `--esi-remember <slot>` (1–32 lowercase ASCII letters, digits or hyphens) to retain a read-only grant in the current OS user's credential store across restarts. Append `--esi-check-on-start` last only if you explicitly want a background startup refresh check; otherwise resume manually. One process can own a registration and slot at a time.
- **One-time browser-approved fitting push:** Enable `esi-fittings.write_fittings.v1` alongside the two read scopes in CCP's registration, leave `allow_fitting_writes` omitted or `false`, and pass `--esi-push-on-demand` after `--esi-registration` (compatible with `--esi-remember` and `--esi-check-on-start`, which must remain last). Optionally pass `--esi-review-minutes N` and `--esi-push-minutes N` (positive whole numbers of minutes, each defaulting to 5) to adjust review and approved-batch push deadlines independently. The remembered connection stays strictly read-only; each batch requests a fresh write-only grant in a separate browser tab and discards any refresh token immediately. Direct posting and deletion stay disabled.
- **Consented fitting writes (legacy session-only mode):** Enable `esi-fittings.write_fittings.v1` in CCP's registration and add `"allow_fitting_writes": true` to the JSON file. Omit `--esi-remember`, `--esi-push-on-demand` and `--esi-check-on-start`.

Reload the MCP connection and call `get_esi_connection` with `{"operation":"list"}` to confirm the registration is active. In `--esi-push-on-demand` mode, the reply also includes `push_on_demand: true` and `active_reviews`.
