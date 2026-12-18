---
name: use-rufa
description: Install, configure or troubleshoot the Rufa MCP server. Use it to build and compare EVE Online fits, work with saved or live Pyfa profiles, or connect to EVE through ESI.
---

# Use Rufa

For first-time setup, connection failures or a new Windows integration, follow
[Set up Rufa](setup.md). If Rufa is already connected, start with
`describe_environment` and reuse the working server.

Match the pinned game data and the requested fit to a qualified workflow.
Use its settings, metrics, examples and current
resource limits to plan calls. Check tool metadata for inputs and availability.
Catalog coverage extends beyond what the evaluator supports.

## Choose the workflow

- [Comparisons](comparing.md) — Read when selecting items, importing or exporting
  fits, comparing edits, plotting graphs, modeling fleets or projections, pricing
  purchases, or varying pilots, implants or combat profiles.
- [Pyfa profiles](pyfa-profiles.md) — Read before attaching to saved data,
  interacting with the live desktop, writing to a profile, recovering a receipt
  or maintaining saved pilots.
- [EVE accounts](esi.md) — Read for sign-in, remembered access, reading EVE
  fittings, refreshing a linked pilot or posting and deleting remote fittings.

## Workspaces and revisions

Omit `workspace` on the first `derive_fit` import or registration, `capture_fit`
or `capture_live_fit` to allocate a workspace. Pass the returned `workspace`
on subsequent calls to collect related revisions for comparison.

Revisions are immutable. Give `derive_fit` a parent revision as `base` and use
the returned ID for the next edit. A no-op can return the same ID. Branch each
alternative from the same control. Fork when work needs an independent lifetime,
then use both IDs returned for the fork.

Preserve invalid originals and repair a child. Relax an audited Rufa fitting
limit only for the intended edit batch and report the resulting warning.
Pyfa restrictions still apply. Check the child's issues before recommending it.

Keep workspaces until comparisons, exports and saves finish. Call
`release_workspace` for each, including forks. Server exit invalidates all
workspace and job handles.

## Keep identities separate

- Address an in-memory revision by workspace and revision ID.
- Address a saved fit by attached profile handle and saved fit ID. Keep physical
  row IDs with their records even when the UI sorts or groups them.
- Track Pyfa local pilot ID, saved account ID and EVE character ID separately.
  Match the linked character explicitly before crossing between Pyfa and EVE.

Resolve names and display positions to IDs before acting. Names can repeat,
and an edit can reorder rows.

## Compare outcomes

Use `evaluate_fits` for workspace revisions with shared comparison settings.
Choose `captured` to preserve each snapshot's effective pilot. Use
`evaluate_local_fits` for inline or eligible referenced fits with explicit pilots.

Inspect every variant's outcome and issue. Keep successful siblings and identify
which comparisons failed and why. In mixed batches read each successful
variant's settings before ranking it. Batch summaries can hide differences
in security, implant source or reload behavior.

## Paging and snapshots

Keep the same filters while passing the returned cursor or offset. Follow a
non-null cursor even through empty filtered pages. Narrow a search that hits
Pyfa's initial candidate cap before treating the results as exhaustive.

Profile jargon and saved preferences come from independent snapshots.
Restart `browse_catalog` paging if `jargon.file_sha256` changes, including a
change to or from null. Record that digest and the relevant file hashes from
`inspect_pyfa_preferences` with the comparison inputs.

## Search jobs

1. Keep the base revision, pilot and objective with the `job` returned by
   `start_search`. Poll `get_job` for progress and candidate issues.
2. To stop early, call `cancel_job` and keep polling until the job reaches a
   terminal state. A cancellation request can race with completion.
3. Record the result, failures and actual coverage before `release_job`.
   Describe a partial winner as the best of the candidates evaluated successfully.
