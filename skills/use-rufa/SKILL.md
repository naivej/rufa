---
name: use-rufa
description: Set up or troubleshoot Rufa MCP and use it to build, compare, price or repair EVE Online ship fits. Use for EFT imports, Pyfa saved fits and live tabs, pilot skills, fleet effects, and EVE fittings through ESI.
---

# Use Rufa

For setup, troubleshooting or a new integration, follow [Local setup](references/setup.md)
and report the resulting configuration, even when reusing an existing server.
For fitting work, reuse the connected server. Keep experiments in memory unless
the player asks to save, change the desktop or act on an account.

## Language

Reply in the player's language. Keep the same connection for all languages.
Preserve custom fit titles, notes and character names. Use the [fitting glossary](references/glossary.md)
for player shorthand and the catalog for official EVE terms.

- Pass EFT and skill text through as supplied. A single import can mix
  `en`, `fr`, `ja`, `ko`, `ru` and `zh`. Confirm ambiguous names by type ID.
- Set `game_data_language` separately on each supported lookup or export.
  Follow the requested output language or the known target client's language.
  Otherwise omit the field for English, even when chatting in another language.
  See [import and export examples](references/comparing.md#importing-exporting-and-round-trips).

## Choose the source

- **A fit, a file or a fitting goal.** Use [Comparing fits](references/comparing.md)
  for imports, item selection, pilots, graphs, fleets, pricing and exports.
  Standalone fitting needs no Pyfa profile or EVE login.
- **My saved fit or what I see in Pyfa.** Use [Pyfa profiles](references/pyfa-profiles.md)
  to distinguish committed data from the live selection, guard writes and recover
  uncertain outcomes. For write or live setup, see [Managed Pyfa](references/managed-pyfa.md).
- **My in-game pilot or fittings.** Use [EVE accounts](references/esi.md) for ESI
  consent, reads, linked pilot refresh and remote changes. A saved Pyfa pilot,
  a Pyfa account link and an authenticated EVE character have separate identities.

## Establish what can be compared

For unfamiliar fitting terms or shorthand, see the
[EVE fitting glossary](references/glossary.md).

Use the connected server's tool descriptions and schemas for arguments and
examples. Check `describe_environment` when the data build, settings or limits
are uncertain. Reuse known coverage in the same session.
The top-level `supported_hull` describes the Kestrel preview. For other fits,
match the **whole loadout, pilot and metric** to the relevant `local_fitting`,
`capacitor`, `graphs` or `fleet` section. Check support for import, evaluation,
export and saving independently. Catalog coverage is broader than calculation
coverage.

Identify the player's objective and constraints before ranking fits. State
assumptions that affect the choice, especially when using a preset pilot.
If coverage falls short, identify the unsupported part and label any simplified
experiment separately. Preserve the original fit and its issues.

## Analyze before keeping edits

Use `evaluate_fits` once per decision. For an EFT, send
`{"sources":[{"eft":"<EFT>"}],"pilots":["all_5"],"views":["fitting","capacitor","fitted_ammunition"]}`
with the actual text and requested pilot. Omit `views` for full fitting.
Add sources and pilots to compare every pairing.

- For a saved or live snapshot, substitute its IDs in
  `{"sources":[{"workspace":1,"revision":2}],"pilots":["captured"]}`.
  For DPS alone add `"views":[{"kind":"fitting","fields":["paper_dps"]}]`.
- For assigned skills, send each fit and pilot together in one call.
  `{"candidates":[{"fit":{"ship_type_id":602},"pilot":{"default_skill_level":5,"skill_levels":{}}},{"fit":{"ship_type_id":602},"pilot":{"default_skill_level":0,"skill_levels":{}}}],"columns":["cpu_free_tf"]}`
  returns two rows in order. Check both rows and their diagnostics.

Include known alternatives as independent `branches`. When the first reply
reveals a new question, request only the missing comparison. Match `cells`
to `fits` and `views` by ID. Check `source_revision` for stored inputs.
Account for omissions, failures and skipped
cells. Keep successful measurements. Report unsupported cells without
repeating the same inputs. Stop when the evidence answers the question.

Use `views` only with `sources`. For graphs or other single metrics use
`workspace`, `revisions` as integer IDs, `pilots` and `metrics`. For
interacting ships use `fleet`.
See [Comparing fits](references/comparing.md) for examples and limits.

## Keep a reproducible comparison

Use `derive_fit` when the player needs a reusable revision or export.
Replay the selected temporary edits on the same parent and check the result.

1. Keep related revisions in one workspace. Reuse the workspace returned by the
   first import or capture. Track each revision by workspace and revision ID,
   and saved sources by profile and saved fit ID. Resolve duplicate names and
   reordered rows by ID.
2. Branch each alternative from the same immutable control. Use the returned
   child as the base for a sequence of edits. A no-op may reuse the parent ID.
   Repair invalid fits on a child. Keep fitting limits enabled unless reproducing
   a specific violation, then limit the exception to that batch and report the
   warning. Pyfa's own restrictions still apply.
3. Compare captured contexts with `evaluate_fits` and `captured` pilots. Use
   `candidates` for supported local fits with explicit pilots. Check
   each result's effective settings and issues. A different pilot, reload choice
   or implant source can explain an apparent improvement.
4. Report the changes from the control, measured differences with units, key
   trade-offs and any failed or partial candidates. Distinguish tested results
   from suggestions. Deliver the requested export or verify the save before
   calling `release_workspace` for each workspace, including forks. A server
   restart loses in-memory handles. Keep the inputs or export needed to
   reproduce the result.

## Search jobs

Use `search_fits` when its choices and objective match the task. For other
comparisons, evaluate explicit alternatives. Keep the control and pilot with
the job. After `cancel`, poll `get` until the job completes or stops. Record
coverage, failures and the best successful candidate before `release`.
Limit any claim of optimality to the successful comparisons.
