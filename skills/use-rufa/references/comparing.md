# Comparing fits

## Choose a useful control

Start with the player's original fit and record the pilot, engagement and
constraints that define success. Compare one change at a time or label a
combined refit. For example, when choosing ammunition for a small moving
target, hold its signature, speed, angle, resistances and range fixed. Compare
applied damage there and check whether the ranking changes over the expected
range. State whether reload, heat or spool changes the recommendation.

Check missing skills, fitting diagnostics and resource margins before ranking.
Separate a fit the player can fly now from one that needs training, implants
or a different budget. Show the deciding trade-off and the exact changes
needed to reproduce it. If a requested metric is unavailable, say so.

## Try alternatives together

For a four-launcher Kestrel, compare its original load with Inferno in
the first launcher. Substitute the actual EFT and pilot.

```json
{
  "sources": [{"id":"control", "eft":"<EFT>"}],
  "branches": [{"id":"thermal", "base":"control", "edits":[
    {"edit":"set_charge", "slot":"high", "slot_index":0, "charge_type_id":211}
  ]}],
  "pilots": ["all_5"],
  "views": [{"kind":"fitting","fields":["resources","paper_dps"]}, "fitted_ammunition"]
}
```

Check the loaded charges and damage components. Equal totals can hide
a change of damage type. Each branch starts from a source. Give a second
alternative its own complete list of edits. Omit `compare` for every fit
or select the IDs still needed, such as `["thermal"]`. Temporary comparisons
leave existing workspaces unchanged. Check `describe_environment.limits`
before expanding a large comparison.

## Assigned pilots and typed fits

For independent local comparisons, send up to 128 candidates per
`evaluate_fits` call. Keep the complete JSON request below 256 KiB
and split large fits into smaller batches. Match each result to its input by
the zero-based `index`. Keep successful rows when a neighbor fails and retry
only the corrected candidates. When the client supports concurrent requests,
start with two independent batches in flight and respect the limits in
`describe_environment`.

Send a shared `pilot` once at the top of `evaluate_fits`. Set a
candidate’s own `pilot` to replace the whole pilot for that row, including
its skills. Every row needs one of these two sources. In the result, use the
row’s pilot when present and the batch pilot otherwise.

Read each call’s `structuredContent`. Check failures in individual variants
even when the call succeeds.

For a shortlist, add `"columns":["paper_dps","powergrid_free_mw","cpu_free_tf"]`
to `evaluate_fits` with fitting, shield repair or propulsion metrics.
Read `metrics.values` in the returned `columns` order. Damage is the total,
free resources are capacity minus used, and a negative margin means a shortage.
Treat `null` as unavailable. Check `missing_skills`, `fitting_issues` and
per-row diagnostics before ranking. Omit `columns` to inspect a finalist in full.

## Catalog, market and attribute overrides

Keep filters fixed across pages. Follow a non-null cursor even through empty
filtered pages. Narrow searches that hit Pyfa's initial candidate cap before
treating the results as exhaustive. Profile jargon and preferences are separate
snapshots. Restart `browse_catalog` paging if `jargon.file_sha256` changes,
including to or from null. For reproducibility keep that digest and the
relevant file hashes from `inspect_pyfa_preferences`.

Use `browse_catalog` with one selector. Supply `name` or `type_id` for
one exact item. Supply `text` for a substring, adding `view=market` for
Pyfa jargon or `view=ships` for hull wildcards. Browse roots with
`view=market_groups` or `view=ship_groups`. For items, use `view=items`
and either `market_group_id` or `fit_charges` with workspace and revision.
For recent items use `view=recent` with `profile`. Search and item limits
are 1–100. Count returned rows programmatically and check the cursor.
Market shortcuts follow display order across the filtered list. Use the returned
type ID, since ordinary pages follow type ID order. Check the fit's qualified
equipment and charge choices in `describe_environment` before `derive_fit`.

To reproduce a Market view, supply the starting selection and apply the saved
filter behavior from `inspect_pyfa_preferences` when switching between groups
and Charges. For live Pyfa prefer the negotiated startup language. Track UI
locale separately from the game data language.

Inspect the grid and unresolved rows with `read_attribute_overrides` and
`profile`. Add `view=export` for CSV. Match
item and attribute IDs against `browse_catalog`. Compare enabled and
disabled results for the same saved fit with `capture_fit`. This comparison
leaves the desktop switch alone and creates no revision. Ordinary capture
requires an empty override list. For a requested change, use
`edit_attribute_overrides` under the [protected write protocol](pyfa-profiles.md#protected-write-protocol-and-guards)
and inspect the saved rows again.

## Importing, exporting and round-trips

Pass the original fit to `derive_fit` and the original skill list and base pilot
to `import_skill_text`. Both accept exact names in any mix of English (`en`),
French (`fr`), Japanese (`ja`), Korean (`ko`), Russian (`ru`) and Simplified
Chinese (`zh`). Omit language fields on imports. Use `browse_catalog`
to resolve an exact name or check candidate type IDs. If the intended item is
unclear, ask the player. Retry with its canonical English name. Preserve levels,
quantities and EFT syntax. Avoid translating game terms yourself.

For a search, set `game_data_language` to the language of the search term.
For output, choose the player's requested language or the target client's
known game language. Each call defaults to English. For example, to give a
French-speaking player Japanese EFT and an English shopping list, call
`export_fit` twice with the actual workspace and revision IDs.

```jsonl
{"workspace":1,"revision":2,"format":"eft","game_data_language":"ja"}
{"workspace":1,"revision":2,"format":"multi_buy"}
```

For a localized skill list, pass `{"preset":"all_5","include_skill_text":true,"game_data_language":"fr"}`
to `read_pyfa_characters`, substituting the requested preset or saved pilot.
An absent or ambiguous translation can produce an English name. XML keeps
canonical English names. DNA and ESI use type IDs.

Use `derive_fit` for fitting text. Identify EFT Config explicitly.
Use `import_fit_files` for files, including multi-fit XML and Config sections.
Use ordinary single-link files. Rufa reserves `saveddata.db` and its journal
filenames to protect SQLite locks.
Keep file index, fitting index, outcome, revision ID and ordered issues together.
Sort a separate display list and use the original revision ID for `export_fit`.

Account for accepted, partial and rejected inputs. A partial revision exports
or saves only retained equipment. Explain each omission before handoff.
To verify a round-trip, reimport and compare physical slots including gaps,
states, loaded versus carried charges, stack grouping, title and notes.

- For mutations, keep source, effective values, clipping warnings, stack identity
  and draws. Replay draws against the same parent. Clipboard data and supplied
  ESI payloads stay offline. Public lookup makes a network request to ESI.
- For ESI JSON, translate the saved charge preference from `inspect_pyfa_preferences`
  explicitly. Export stays offline. [Posting to EVE](esi.md#consented-fitting-post-and-delete)
  requires a separate preview and approval.
- For Stats or EFS with global damage enabled, check the current pattern with
  `inspect_live_tabs`. Saved fit weights can be stale. Keep the captured target
  resistances when exporting.
- For collections, use `export_fit_collection` with `format=xml` and a new
  absolute path. Check omissions and test reimport. XML loses state.
  For display use `format=html` with `mode=full` or `minimal`.
  Omit the HTML path to receive text.

## Comparing fit variants

Resolve variation families before editing. Address zero-based physical slots
and batch dependent moves between rack and hold. Each edit sees the previous
edit's state, so free a constrained resource before consuming it. A rejected
batch publishes no child. Check resources and damage alongside heat, magazines
and charge distribution. Equal DPS can hide a swapped load.

For resource demand, compare otherwise identical online and offline variants.
Join fitted modifiers to catalog attributes and skills by ID. For capacitor
events, start with a qualified schedule from `describe_environment` and keep
effect order. Distinguish the event trace from passive recharge and simulated
graph samples. A stored module spool override takes precedence over fit-wide spool.

Drone and fighter edits can reorder stacks. Follow replacement mappings and
reread indices before the next edit. Compare deployment, ability choices,
movement and bay survival independently of DPS, especially after mutations.

## Graphs, fleets and projections

Start from qualified fits and targets. Record axes, units, marker ranges and
graph settings. Compare exact markers separately from sampled curves. A missile
range graph can inherit a captured target and resistances. Pass both resolved
values explicitly to the time graph.

### Saved graph controls

Translate Damage Stats, Application Profile and drone switches independently
from `inspect_pyfa_preferences` into `evaluate_fits`. Omitted drone controls can
differ from Pyfa defaults. For Damage Stats, carry Apply Projected Items into
`apply_projected`. Use zero resistance fractions when Ignore Target Resists is
checked and the target's fractions otherwise. Hold the target and markers fixed
when testing each switch.

### Directed fleet effects

Read the source alone with `evaluate_fits` and `outgoing_repairs`.
Register every fleet member in one workspace with `derive_fit`. Give each
participant a unique ID and direct each link from source to recipient. For
`browse_saved_fits` layouts, map saved IDs to participant IDs, preserve disabled
links and register the returned fits as typed inputs. They have no save base.

Read the base first in `evaluate_fits`. Each swap varies the base independently.
Compare outgoing rates, applied incoming effects and time or range curves
separately. Check spool, reload, range, impedance and diminishing returns
before attributing a difference to the hull.

### Projected modules and drones

Keep an unprojected parent for saving, local edits and export. Branch targeting
and direct repairs separately. Evaluate stored targeting effects with
`revision_incoming_targeting`. Projected revisions cannot be saved.

- **Repair spool.** Use `derive_fit` with `add_projected_module` to place a
  repairer at a fixed range. On that child use `set_projected_module_spool_cycles`
  with the repairer's index in `revision.projected_modules`. Compare both revisions via `evaluate_fits` and
  `revision_incoming_repair` at the same spool scale. Check effective cycles,
  incoming armor and effective repair. For source-ship bonuses use a fitted
  Zarmazd fleet link.
- **ECM.** Use temporary `incoming_ecm` on the parent for one scenario. For a
  sweep, branch from the same charged Kestrel with `set_projected_drones` at
  different counts or distances. Recheck range after changing drone type.
  Compare the parent and children with `revision_incoming_ecm`. For projected
  fighters preserve squadron grouping because it changes jam probability.

## Prices and purchase plans

Fix quote inputs and inclusion choices across `estimate_fit_price` calls.
Separate caller quotes, committed Pyfa cache reads and explicit online requests
through `resolve_market_quotes`. Check network permission and proxy settings
before refreshing. If a proxy is configured or cannot be checked, keep proxy
settings intact and report which prices the cache can supply.
Use the [protected write protocol](pyfa-profiles.md#protected-write-protocol-and-guards)
for `clear_price_cache`.

A caller's zero is a known price for ordinary estimates. Cache and provider
zeros are unavailable. Stale positive prices can still contribute. Report
freshness, missing IDs and exclusions. Estimates count ammunition in cargo.
MultiBuy can also include loaded magazines.

Review replacement order and ties from `plan_saved_fit_purchase` before
materializing. Replacement selection excludes zero quotes. If a workspace
is returned, inspect the actual fitted rows and cargo on parent and child.
The child can retain cargo replaced in the grouped proposal. Reprice with
the same quotes and compare MultiBuy output from `export_fit`.

## Pilots, implants and combat profiles

Use `read_pyfa_characters` with `profile` to list saved IDs. Add `character_id`
to inspect the selected pilot.
Use complete pilots from inspection, previews or `import_skill_text`. Preserve
learned zero versus unlearned and uncapped versus effective levels. Substitute
a preset only after verifying equivalence.

To test a prospective pilot on a supported saved Kestrel, use `capture_fit`,
`export_fit` to EFT and `derive_fit` to reimport locally. Verify equipment,
then compare current and proposed pilots with `evaluate_fits` before
[assigning a saved pilot](pyfa-profiles.md#saved-pilot-maintenance).

Use unrounded `security_status.effective_value`. An omitted comparison override
keeps the revision's choice, zero sets it explicitly and null inherits the
character value.

Use `read_implant_sets` with `view=builtin` for presets or `profile` for
saved IDs. Add `set_id` to read links and enabled states. Keep duplicate
names separate. For a saved library clipboard export use `profile` and
`view=export` on `read_implant_sets` or `read_combat_profiles`. Combat
reads require `kind` and accept `id` for one saved pattern or target.
Applying a set can enable new implants. Compare parent and child and check
whether the fit or character supplies implants. Recapture after a source switch.
For training, pass the workspace and revision from `capture_fit` or
`capture_live_fit` to `read_pyfa_characters`. Select the pilot separately.
Training uses captured equipment and implant source. A committed pilot excludes
temporary desktop skill edits.

Keep damage weights and resistance fractions in EM, thermal, kinetic, explosive
order. Label raw damage separately. Compare `read_combat_profiles` values
against a control before `select_saved_fit_combat_profiles`. Recapture to verify
the selection. Reassign referencing fits before clearing or deleting library rows.
