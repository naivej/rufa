---
name: use-rufa
description: Build, compare, price, repair or save EVE Online ship fits with Rufa MCP. Use for EFT imports, Pyfa saved fits and live tabs, pilot skills, fleet effects, and EVE fittings via ESI.
---

# Use Rufa

Rufa evaluates EVE Online fits using Pyfa's game data and Refine's fitting engine. Rely on the connected server's tool descriptions and schemas for exact arguments, limits and guard fields, and call `describe_environment` when hull/metric coverage or limits are uncertain.

## Access modes

Rufa filters its advertised tool list to match how the server was started:

| Mode | What works | Setup needed |
| --- | --- | --- |
| **Standalone** | EFT/DNA/XML/ESI imports, catalog, fitting/capacitor/graph/fleet evaluation, exports, caller-quoted pricing | Default standalone connection |
| **Committed Pyfa read** | `attach_profile`, browsing/capturing saved fits, characters, implants, combat profiles, preferences, price cache | None beyond standalone |
| **Managed Pyfa** | Guarded offline writes (`managed_offline`) or live desktop tabs, capture, history & replacement (`managed_live`) | Managed offline or live startup mode |
| **EVE account (ESI)** | Character skills, security status, in-game fittings, linked pilot refresh, consented fitting writes | ESI startup registration |

If the player asks to save to Pyfa, read live tabs, or connect ESI and those tools are absent from `tools/list`, explain which startup mode is needed and point them to `README.md` (plus `docs/managed-pyfa.md` or `docs/esi-setup.md`).

## Suggested workflow

- **Quick what-ifs:** `evaluate_fits` can evaluate inline EFT, pinned revisions, temporary `branches`, and multiple pilots/views in one call without creating workspace state.
- **Iterative editing & export:** Switch to `derive_fit` when you want a persistent revision to refine, export or save. Keep related revisions in one workspace and branch alternatives from a shared immutable control.
- **Coverage:** Catalog coverage is broader than calculation coverage. If a requested hull or metric is unsupported, report the gap clearly and label any simplified experiment separately.
- **Languages:** Reply in the player's language, preserve custom fit titles/notes/character names, and pass raw client EFT or skill text straight through (mixed languages work automatically). Set `game_data_language` per lookup or export when localized output is requested.
- **Workspace hygiene:** Release workspaces once a line of exploration is finished or when nearing the session workspace cap; keep handles alive while the player is still iterating.

## Guardrails

- **Stay in memory by default:** Do not save to Pyfa, change the live desktop, refresh external market quotes unnecessarily, or act on an EVE account unless the player asks.
- **Preview and confirm writes:** Obtain explicit player approval before mutating Pyfa profiles, deleting fits, clearing price caches, dumping live logs, refreshing linked pilots, or posting/deleting EVE fittings.
- **Preserve original fits:** Repair invalid or outdated fits on a child revision. Keep `enforce_rufa_limits` enabled unless intentionally reproducing a specific violation, and report the warning if disabled.
- **No blind write retries:** If a guarded write's reply is lost or uncertain, retry only the identical request with its original `operation_id` or check the receipt — never submit a fresh `operation_id` before verifying whether the first write landed.

## References

- [Fitting craft & caveats](references/fitting-craft.md) — controls, hidden trade-offs (damage mix, reload, heat, cap, application), fleets/projections/pricing gotchas, and presenting advice.
- [Pyfa profiles & ESI](references/pyfa-and-esi.md) — committed vs. live desktop state, separate Pyfa/ESI identities, and safe write/recovery patterns.
- [EVE slang & legacy names](references/glossary.md) — ambiguous pilot shorthand and renamed modules.
