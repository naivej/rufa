# Changelog

## 0.1.4

### Features

- Add `--esi-push-on-demand` for one-time, browser-approved Tranquility fitting creation batches while keeping remembered ESI connections strictly read-only (`esi-skills.read_skills.v1` and `esi-fittings.read_fittings.v1`).
- Request an isolated write-only grant (`esi-fittings.write_fittings.v1`) per review, discard any refresh token immediately, and bind approval to the initiating review tab using an in-memory secret digest, single-use `BroadcastChannel` receipt, rotated tab secret, and single-use action tokens.
- Restrict `manage_esi_fittings` in push mode to `preview_post`, `post_status` and `cancel_preview` (direct `post` and all delete actions rejected locally; Thunderdome rejected in favor of EFT export). Add `push_on_demand` and `active_reviews` to `get_esi_connection({"operation":"list"})` in push mode for lost-reply recovery.
- Add independent startup options `--esi-review-minutes N` and `--esi-push-minutes N` (positive whole numbers of minutes, defaulting to 5 minutes each) with checked arithmetic, separate fixed 5-minute sign-in cap and 5-minute post-settlement result retention, 4 MiB per-review / 16 MiB process memory budgets, duplicate payload detection, HTTP 429 `Retry-After` countdowns, and persistent in-game check acknowledgement after `outcome_unknown`.

### Improvements

- Separate Get Skills preview lifetime (`SKILL_REFRESH_PREVIEW_LIFETIME`) from browser sign-in (`ATTEMPT_LIFETIME`) and name provider HTTP connect (5 s), request (15 s), grant (25 s) and JWKS cache (300 s) limits explicitly.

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
