# Working with Pyfa profiles

## Committed and managed attachment

Call `attach_profile` with the absolute save directory containing `saveddata.db`.
Check `access.mode` and any access issue. Report which work is possible and
what blocks the requested access. Use [managed setup](managed-pyfa.md) only
when the requested action needs it.

- `committed_only` reads persisted state. The evaluator pin does not establish
  the profile's originating Pyfa version.
- `managed_offline` adds guarded writes on the registered local profile with
  Pyfa closed.
- `managed_live` adds the capabilities negotiated with the registered desktop.
  Check the specific capability for each action, including presentation.

Use `browse_saved_fits` to resolve the saved ID, then `capture_fit` to take a
committed snapshot. Keep provenance, effective pilot, settings and hashes.
A fallback pilot can change at Pyfa startup. Recapture to verify the assignment.

Retain disabled, missing and unsupported rows for diagnosis. For
`unsupported_ship`, check the hull in the catalog and the qualified capture
scope separately. A known hull can still be outside capture scope.

## Live desktop workflow

1. Check the negotiated capability for each action. Tab inventory can work
   even when capture is unavailable. Use `inspect_live_tabs` to check the active
   saved ID, global pilot and damage choices and pending Notes. The draft,
   scheduled save and displayed label can differ. Let the player finish
   pending edits before switching.
2. To switch, use local pilot and damage choices. Take a fresh `selection_token`
   from `inspect_live_tabs` to `select_live_fit` with the intended saved ID.
   Retry a lost reply with the same token and ID. Reinspect tabs afterward.
   A replay describes the earlier selection. Active damage weights can differ
   from the service pattern used on a switch.
3. For capture, check `access.effective_fit_capture` and the capability for
   the particular fit and state. Show the relevant pane and columns, including
   Ammo, Base Name and State for launcher edits and Heat for overload.
   Wait for refresh and retry `capture_live_fit` if the view is unsettled.
   Capture is read-only. Compare it with `capture_fit` in
   the same workspace via `evaluate_fits` with `captured` pilots. Check temporary
   skill edits, deployment and effective settings before explaining differences.

For Undo or Redo, match `inspect_live_history` entries by
`replacement_operation_id` because labels repeat. Only an adjacent target
supplies a usable token. Pair it with a fresh live capture for
`step_live_history` and verify the new state by recapturing.

Inspect `manage_live_logging` state first. Dump only on user request with dump
permission enabled. A dump can persist sensitive data and each repeat adds
another Critical record.

## Protected write protocol and guards

1. Confirm the managed profile and generation. Capture the target or preview
   the change. Show the affected records and obtain approval for the intended
   effects, including deletion or switching the desktop when applicable.
2. To discard a preview, skip commit. To commit, repeat the reviewed text,
   selection or ordered edits exactly with fresh guards and a unique
   `operation_id`. A changed proposal needs a fresh preview and a new ID.
3. For an uncertain outcome retry only the identical request with its original
   ID. A recovered receipt can describe historical state. Inspect the outcome
   before recovery. `unchanged` can mean no write, backup or receipt.
4. Report both the committed subset and any malformed, skipped, stopped or
   unprocessed rows from implant or combat imports. After every write, reread
   the affected records and recapture affected fits by saved ID before the next
   edit. This includes renames, Notes, cargo and assignments.

| Producer | Returned value → consumer |
| --- | --- |
| `attach_profile` | `profile` and `access.profile_generation` → managed and live calls as `profile` and `profile_generation` |
| `edit_attribute_overrides` preview | `override_revision` → `expected_override_revision` on commit |
| `clear_price_cache` preview | `cache_revision` → `expected_cache_revision` on commit |
| `edit_saved_character_skills` or `refresh_saved_character` preview | `character_revision` → `expected_character_revision` on commit |
| `edit_saved_character_roster` preview | `roster_revision` → `expected_roster_revision` on commit |
| `import_saved_implant_sets`, `edit_saved_implant_set`, `import_combat_profiles` or `edit_combat_profiles` preview | `library_revision` → `expected_library_revision` on commit |
| `capture_fit` | `saved_fit_revision` → `expected_source_revision` for copies, changes and deletion |
| `capture_fit` or new-fit defaults | `pilot_revision` → `expected_pilot_revision` for saves and fit changes |
| `inspect_pyfa_preferences` new-fit defaults | `settings_revision` → `expected_settings_revision` for `save_fit` with `create_new` |
| `inspect_pyfa_character` | `selection_revision` → `expected_selection_revision` for `select_saved_fit_pilot` |
| `browse_combat_profiles` | `values` → `expected_values` for `select_saved_fit_combat_profiles` |
| `capture_live_fit` | `effective_revision` → `expected_effective_revision` for replacement or `step_live_history` |
| `inspect_live_history` | adjacent Undo or Redo token → `target` for `step_live_history` |
| `inspect_live_tabs` | `selection_token` → `select_live_fit` |
| Caller | `operation_id` → guarded write and its receipt recovery |
| `delete_saved_fit` receipt | deletion `operation_id` → `original_operation_id` for `recover_deleted_fit` with a fresh `operation_id` |

For example, call `clear_price_cache` with `{"operation":"preview","profile":1}`
using the attached profile ID. Show `rows_before` and explain that this removes
cached prices for the whole profile. A retry returns the original receipt and
`current_rows` includes any prices added after the commit.

## Saving and recovering fits

Choose the source before gathering guards. Check retained equipment, import
issues and the requested open behavior with the user.

- **New fit.** For `save_fit` with `create_new`, use the selected revision's
  title and the pilot ID and guards from `inspect_pyfa_preferences` new-fit
  defaults. There is no copied source.
- **Named copy.** For `save_fit` with `create`, derive the candidate from
  `capture_fit`. Keep the source ID and capture guards. Verify `copied_from`
  and use `saved_fit_id` to inspect the new copy.
- **Pyfa duplicate.** Use `copy_saved_fit` on the guarded saved source for
  Pyfa's own duplication behavior.
- **Live replacement.** Require `access.replace_active_fit` and an eligible
  Kestrel `save_base` from `capture_live_fit`. Keep its saved fit and pilot
  revisions and the original `effective_revision` while deriving the candidate.
  Use `save_fit` with `replace` and verify the Undo entry against the operation
  ID. A conflict leaves the candidate available for comparison.

Read `persistence`, `desktop_visibility` and `open_action` separately. A committed
offline save can leave an open pending. Preserve the receipt and explain what
remains. Use `recover_save_receipt` with the operation ID even after workspace
release or restart. Omit `apply_to_desktop` for read-only verification. On
`saved_revision_changed` inspect the current fit, pilot and settings again.

Set `apply_to_desktop` to true only to apply the recorded choice on the matching
managed desktop after checking presentation support. A browser refresh keeps
the selected tab when no open was requested. After `opened`, call
`inspect_live_tabs` and match `active_fit_id` to `receipt.saved_fit_id`. Compare
`capture_live_fit` and `capture_fit` for physical slots, loaded charges, ordered
cargo and deployment. If automatic opening could change Notes, verify saved
Notes before a manual open in the Ship Browser.

### Delete and restore a saved fit

On the registered offline profile, capture the exact ID, confirm deletion and
call `delete_saved_fit` with its source and pilot guards. Protect the backup and
deletion receipt. Verify absence with `recover_save_receipt` after a lost reply.

For selective restoration use `recover_deleted_fit` offline with the same
generation, the deletion operation ID as `original_operation_id` and a fresh
`operation_id` for the restore. Confirm the intended open choice before restoring.
A reused row ID, altered backup or changed pilot or settings can block recovery.
Check the original IDs, charges, Notes, deployment and ordered stacks, including
duplicates and zeros. Other fits retain subsequent changes.

To present the restored fit, attach to the same profile in managed live mode.
Check the restore presentation capability and use the **restore** operation ID
with `recover_save_receipt` and `apply_to_desktop`. Verify the recorded choice
as for a saved copy.

## Saved pilot maintenance

Resolve the local ID with `browse_saved_characters` and inspect it with
`inspect_pyfa_character`. Capture dependent fits before changing the pilot.
Preview training with `edit_saved_character_skills` and roster changes with
`edit_saved_character_roster`. Check inherited security changes, clone caps and
physical implant rows. Linking a saved account changes only the association.
[Authenticate and refresh](esi.md#importing-fittings-and-refreshing-linked-pilots)
separately.

[Compare preview pilots locally](comparing.md#pilots-implants-and-combat-profiles).
For `select_saved_fit_pilot` combine the current fit and pilot guards with the
destination's selection revision. After commit verify IDs and training, then
compare old and new captures in the original workspace with `captured` pilots.

Before retiring a pilot, preview deletion, reassign referencing fits and verify
each assignment. Repeat the preview until no references remain, including any
beyond the first list. Commit that final preview, verify deletion and retain
the protected pre-delete backup.
