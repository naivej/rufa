# Changelog

## Unreleased

### Features

- Label up to 128 type IDs in one `browse_catalog` call with `type_ids`. Add descriptions, traits, damage weights or Market columns for the whole list. Unknown IDs keep their positions with an explanation.
- Compare DPS and volley damage against up to 200 extra resistance layers in one `profiles` request. Read each channel and total in input order while keeping the primary target and tank results.
- Compare missile damage across target resistance layers in a single range, speed or signature graph. Each layer retains its own adaptive plot. Read the consecutive marker counts in `by_resistance`.
- Request individual damage types in fitting columns, such as `paper_dps_kinetic` or `paper_volley_hp_em`, alongside totals and fitting margins.
- Compare loadouts for one or more pilots in a single `evaluate_fits` call. Provide a base fit and rows of module, charge or implant IDs. With `candidates.pilots`, read the result or error for row `i` and pilot `j` at `variants[row_to_variant[i] + j]`. Equivalent rows share results, with up to 128 comparisons per call.
- Sample up to 201 distances between two fleet members in one `evaluate_fits` request. Read the baseline and each swap alongside the recipient’s shield repair, capacitor transfer, neutralizer or web curve. For fighter attacks, pair each distance with a target speed to compare DPS and volley damage across the carrier’s lock limit.

### Improvements

- Keep pip's download cache out of new managed Pyfa installations. Offline refresh reuses the installed packages.
- Reuse complete measurements for repeated revisions and pilots in the same comparison, including large resistance sweeps. Keep the original row order and error positions.
- Read evaluation arguments directly from the MCP request and encode successful tools once. Multi-view analyses reuse the bytes checked against the 2 MiB limit.
- Start fitting sooner by reading type attributes in storage order, sharing them with the catalog and preparing the fitting engine while the catalog indexes names and skills.
- Stop saved-fit module searches when the page is full on indexed profiles. Read titles and notes only for matching fits.
- Search just the ships or skills in the selected view. Reuse recent raw matches when switching languages or paging through results.
- Look up translated item and skill names without unpacking every language on the first unfamiliar name or typo.
- Reduce peak startup memory by keeping the most recently used database blocks within 768 KiB per reader, down from 2 MiB.
- Keep descriptions and traits in all six languages in under 8 MiB on the pinned catalog. Inspecting one field reads at most one compressed block.
- Compile Pyfa’s built-in combat profiles into sorted tables shared by browsing and saved-fit selection. Pack optional data and the MCP schemas into the executable and check the launcher against its build-time digest.
- Load tool definitions on the first discovery request and send their bundled JSON directly. Sessions that skip discovery avoid loading the schemas.
- Describe numeric fields with standard JSON Schema types and constraints, reducing the default tool list by 37 KB.
- Show only the revision sources and fields available to each capture, file import and purchase workflow. This trims another 33 KB from default discovery.
- Reduce the download and installed size of both native binaries by leaving out unused SQLite full-text, spatial and page inspection modules.
- Download a smaller `.tar.xz` archive on Windows, Linux and macOS. Extract it with `tar -xf` followed by the filename in the download folder.
- Reduce the offline source download by grouping similar files across vendored crates before compression.
- Reopen a frequently used shortlist without recalculating it after a long scan. Reused fits can claim up to a quarter of the fitting cache. Fleets, reports and graphs retain their separate budget.
- Expand each distinct table row once. Identical active Kestrel launchers share fitting columns across permutations of the same ammunition. Standard light missiles share one result when only totals are needed. Full results preserve each magazine position.
- Open the first local fit faster with Refine data prepared during the release build. Rufa still verifies your entire `eve.db` and leaves no cache files behind. Ordinary builds and the Pyfa library skip the extra serialization dependencies.
- Prepare local and fleet data in parallel. Comparing ships across tech levels now uses one local source and one pool of reusable fits.
- Carry over a pilot’s shared skills when comparing bare hulls and recheck the requirements of each ship.
- Keep unchanged equipment in place when adding, removing or reordering modules on the same ship. Automatic positions and duplicate-slot errors still follow input order.
- Reuse ships and pilots when comparing fighter squadrons or small drone bays. Reload simulations stay separate from ordinary fits.
- Share spare evaluation slots across overlapping searches. A batch can start another row as soon as a slot opens, even if its first row is still running. Results stay in input order.
- Reuse fitted fleet members when only the distances of repair, capacitor transfer, neutralizer or web links change.

### Fixes

- Stowing the Helios travel drone clears its bandwidth diagnostic even when the evaluator is unavailable. A later launch replaces any earlier failure. Each overridden launch still reports its own warning.
- Keep space for canceled evaluations that are still finishing so a burst of new comparisons can start without spurious queue errors.
- Require exactly one item selector in catalog discovery. Clients can detect mixed selectors and misspelled options before sending a request.
- Bound new catalog scans during bursts of distinct requests. Cached and matching requests still succeed while excess searches receive a retryable error.
- Keep saved-fit pages readable when a damaged title or note occurs on the following page. The cursor checks only whether a later ID exists.
- Advertise pilot skill levels from 0 through 5 in evaluation and skill import. A rejected candidate still reports the value it received.

## 0.1.4

### Features

- Prepare offline saves with `rufa setup-offline` or a shared Pyfa desktop with `rufa setup-live`. Refresh an existing setup offline with `rufa setup-live --refresh`.
- Accept standard CPython 3.12 through 3.14 while keeping Pyfa's SQLAlchemy and wxPython pins. Managed servers now default to the registered profile even when another profile is auto-detected.

- Add zero-config setup: drop `rufa` into your Pyfa folder and run `rufa mcp` with no flags to auto-detect `eve.db`, read-only Pyfa profiles, and built-in EVE Online (ESI) sign-in (with `--no-esi`, `--esi-session-only`, `--no-esi-push`, and `--esi-registration` overrides).
- Add browser-approved, one-time Tranquility fitting push batches using an isolated write-only EVE authorization per review while keeping remembered connections read-only.
- Display reviewed fittings in copyable EFT format inside 1-click expandable tabs with a Copy EFT button and live send progress.

### Improvements

- Bind the local ESI callback listener and OS credential slot lazily so multiple MCP clients can run side by side without port or slot conflicts.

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
