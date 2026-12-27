# Changelog

## 0.1.4

### Send fits to EVE Online

- **Browser-approved fitting push to Tranquility:** Ask your agent to send one or more fits to EVE Online. Rufa opens a local review page where each fit appears in 1-click expandable tabs with copyable EFT, a **Copy EFT** button and live send progress.
- **Read-only by default, one-time write approval:** Your remembered EVE connection stays strictly read-only. Each approved batch requests a separate, one-time write-only EVE sign-in that is discarded as soon as the batch finishes; direct agent posting and fitting deletion remain off unless enabled with a custom registration.
- **Built-in EVE sign-in, multi-client safe:** EVE Online (ESI) sign-in works out of the box with no CCP developer app required (override with `--no-esi`, `--esi-session-only`, `--no-esi-push` or `--esi-registration`). The local callback port and OS credential slot are acquired on demand so multiple MCP clients can run side by side without startup conflicts.

### Easier setup

- **Setup guides in every download.** Open `README.md` in the extracted folder for instructions that match your release. The linked Pyfa and EVE account guides are included in `docs/`.
- **Zero-config standalone mode:** Drop `rufa` into your Pyfa folder and run `rufa mcp` with no flags. Rufa automatically locates `eve.db` (beside `rufa`, in `app/eve.db` or macOS `Resources/eve.db`), attaches your Pyfa profile (`saveddata/` or `~/.pyfa`) in read-only mode and enables built-in EVE sign-in.
- **One-command managed Pyfa setup:** To let Rufa save changes back to Pyfa or co-pilot a live Pyfa window, run one command and paste the printed MCP config:
  - `rufa setup-offline` sets up direct profile writes with automatic backups (no Python or internet needed).
  - `rufa setup-live` provisions a private managed Pyfa desktop using standard 64-bit Python 3.12–3.14 while keeping Pyfa's pinned SQLAlchemy and wxPython (keep the extracted release files together).
  - `rufa setup-live --refresh` updates an existing live setup offline after updating Rufa, patching Python or upgrading a profile schema, reusing the installed environment.
- **Registered profile default:** Managed servers now open their registered profile by default even when another Pyfa profile is auto-detected.

### More capable agent comparisons

- **Richer batch and sweep comparisons (`evaluate_fits`):** Compare loadouts across multiple pilots, target resistance profiles (including missile range, speed and signature graphs), individual damage types or fleet link distances (shield repair, capacitor transfer, neutralizer, web and moving fighter targets) in a single call.
- **Batch item lookup (`browse_catalog`):** Resolve and inspect up to 128 type IDs in one call with `type_ids`.

### Packaging, optimization and fixes

- **Smaller `.tar.xz` downloads:** Windows, Linux and macOS releases now ship as compact `.tar.xz` archives (with smaller binaries and source bundles). Extract with `tar -xf <filename>` (for example, `tar -xf rufa_win64.tar.xz` on Windows).
- **Performance and footprint:** Faster startup and first-fit evaluation (pre-prepared release fitting data and lower peak memory), ~70 KB smaller default MCP tool definitions, faster catalog and saved-fit searches, and broader caching and reuse across batch, fleet and graph comparisons.
- **Fixes:** Resolved edge cases in drone deployment diagnostics, canceled evaluation queue capacity, catalog selector validation and burst limits, pilot skill level bounds (0–5) and saved-fit pagination past damaged titles or notes.

## 0.1.3.1

### Improvements

- Bundle the `use-rufa` skill inside the MCP server via the MCP Skills extension (`io.modelcontextprotocol/skills`, SEP-2640) with static SHA-256 manifests and directory reads.
- Move MCP installation and integration setup out of `use-rufa` into `README.md`, `docs/managed-pyfa.md` and `docs/esi-setup.md`.
- Trim `use-rufa` to remove duplicated MCP schemas/examples and separate safety guardrails from suggested workflows.

## 0.1.3

### Improvements

- Simplified the MCP catalog from 55 tools to 26 in basic sessions.
- Expanded `evaluate_fits` to compare fits, pilots and temporary edits across multiple measurements in one call.

## 0.1.2

### Features

- Compare up to 128 candidates in one `evaluate_local_fits` call. Set `pilot` once for the batch and supply a complete replacement on any candidate that needs a different pilot.
- Select numeric `columns` for fitting, shield repair or propulsion. Each result keeps its fitting issues and missing skills. Omit `columns` for full metrics.

### Breaking changes

- Read successful MCP results from `structuredContent`. The server sends an empty `content` list on success. Tools still report failures in text and return structured details for execution errors.
- Use `search_fits` with `operation` set to `start`, `get`, `cancel` or `release`. This replaces `start_search`, `get_job`, `cancel_job` and `release_job`.
- Put graph and combat profile options directly beside `kind` in `evaluate_fits.metrics`. For example, use `{"kind":"lock_graph","signatures_m":[25,40]}`. The request echo and error paths follow this shape.

### Improvements

- Reduce startup time and memory use by reading verified game database blocks on demand.
- Build catalog indexes on first use, expand translated names by language and prepare advanced hull data only when requested.
- Reuse a fitted ship across compatible module, ammunition, implant and pilot changes. Recheck fitting rules after each change.
- Use up to four evaluation workers based on available CPUs. Keep results in input order even when a later fit finishes first.
- Reuse compatible calculations across pilots, fit comparisons and graph samples.
- Reuse fitted ships across fighter attacks and range graphs. For fleet swaps, follow outgoing effects to recalculate affected ships and reuse unchanged results.
- Shorten tool descriptions and show only the diagnostic fields that apply to each workflow.
- Speed up searches for saved fits with specific modules on profiles without a module index.

### Fixes

- Publish object schemas for tool results and advertise the same batch limits that calls enforce.
- Measure saved fit titles and notes in UTF-8 bytes across browser views and desktop refreshes. This keeps valid titles visible on UTF-16 profiles and consistently rejects text over the limit.

### Packaging

- Ship smaller native binaries with prebuilt tool definitions and full link-time optimization.
- Compress the offline source download as `.tar.xz`. Platform downloads keep their existing filenames.
- Move the Chinese Kestrel example to the test fixtures and omit it from binary downloads.

## 0.1.1

### Features

- Import EFT and skill text with any mix of English, French, Japanese, Korean, Russian and Simplified Chinese. Use `game_data_language` per lookup or export, including MultiBuy. English is the default. MCP and skill instructions stay in English.

### Improvements

- Update Refine to precompute skill modifiers and use its fitted item counts for racks with empty slots.

## 0.1.0

First release
