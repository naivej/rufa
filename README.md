# Rufa

*In Rust We Trust*

**Ru**st **F**itting **A**ssistant aims to help agents compare EVE Online fits alongside people using desktop [Pyfa](https://github.com/pyfa-org/Pyfa).

Rufa is in development. The MCP preview supports bounded Kestrel workflows in memory and from committed Pyfa profile data, guarded typed local fit comparisons, and a qualified fleet scenario. [Refine](https://github.com/naivej/refine/tree/pyfa-parity)

Disclaimer: This project is **not** sponsored by the Minmatar Republic.

## In-memory MCP preview

Build the server with the pinned Rust toolchain.

```powershell
cargo build --release --locked
```

Configure an MCP client to start `rufa mcp --eve-db PATH` over stdio. Set `PATH` to `app/eve.db` from the Pyfa Windows release named in the pin. The server verifies the database when it starts. The preview uses official `rmcp` 3.10.0 and the production Refine evaluator. [Pyfa pin](pyfa_adapter/launcher.py)

Call `describe_environment` first for the supported equipment, metrics, settings and limits. Use `derive_fit` to import fitting text. With no `format`, Rufa detects supported EFT, EVE XML, offline ESI JSON, standard or alternate Ship DNA and named fitting links for each input. Supply `eft_cfg` explicitly for EFT Config text. Omit `workspace` to create a workspace, or supply its ID to add fits. Each input has an accepted, partial or rejected outcome. Review the issues on partial and rejected inputs. Ordinary Kestrel EFT accepts `Scourge Light Missile`, `Inferno Light Missile` and `Scourge Rocket` cargo rows in the exact form `Name xN`, with ASCII decimal quantities including zero and leading zeroes. Repeated types are summed in first-encounter order across sections, up to 4294967295 per type. Cargo rows do not occupy rack slots. Mixed cargo and module sections collapse empty slots; separate rack sections preserve them. Quantity rows for other items, non-ASCII quantities, mutations and cargo rows combined with offline or charge syntax remain outside scope. EFT inputs remain limited to 32 lines and 4,096 UTF-8 bytes.

Use `browse_catalog` for Market searches. To apply a pilot's saved abbreviations, pass the handle from `attach_profile` with `view` set to `market`, for example `{"view":"market","profile":1,"text":"qz navy"}`. If the profile's `user_jargon.yaml` contains the following entry, that query finds the Caldari Navy Mjolnir Light Missile.

```yaml
qz:
  - Mjolnir Light Missile
```

Market search expands whole terms case-insensitively before checking search length. A custom entry replaces the bundled alternatives for that term. Omit `profile` to use bundled definitions alone. A profile search returns `jargon.profile` and `jargon.file_sha256`, with a null digest if the file is absent. Rufa checks the file on every request. Restart paging if the digest changes.

Use Pyfa's block lists with ASCII keys, replacements and comments. Start plain strings with a letter. Quote numbers, YAML booleans and special characters. Keys can contain letters, digits and underscores. Use single quotes for regex backslashes and keep expressions within the Market regex subset. The limits are 65,536 bytes per file, 512 keys of up to 64 bytes, 32 replacements per key and 256 bytes per replacement. If Rufa returns `unsupported_market_jargon`, check the file format or omit `profile` for a bundled search. Live meta button choices are separate from saved jargon.

Use `browse_market_groups` with `{}` to list Pyfa's English Market roots. Supply a returned `market_group_id` to expand its available children. Use `browse_market_items` with the same ID to list items. It includes eligible variations by default. Set `include_variations` to false for direct and forced members, or pass `meta_group_ids` to select effective meta groups. Use 0 for items without a meta group. Pass `next_after_type_id` as `after_type_id` with the same filters to continue. Item type IDs can be passed to `inspect_catalog_item`.

Use `browse_ship_groups` with `{}` to find Ship Browser groups. Call `{"group_id":25,"races":[]}` for Frigates in Pyfa race and localized name order. Each hull reports its race, with null for raceless hulls. Pass keys from `available_races` to select named races. Raceless hulls are always included by race selection. If none of the requested races is offered in the group, all races are shown. With an attached `profile`, the group counts cover the displayed hulls. Set `hide_empty` to true to display only hulls with saved fits. `available_races` still describes the full group. Omit `races` for hulls in type ID order.

For the Market Charges list on an ordinary Kestrel or Caracal, call `browse_market_items` with `{"fit_charges":{"workspace":1,"revision":1}}` using the IDs from the fit revision. The list contains distinct published charges for the fitted Light Missile Launcher I (499) and Rocket Launcher I (10629), including unloaded and offline launchers. Pass `"meta_group_ids":[3,4,52]` for Pyfa's Faction button. Check `describe_environment.modules` for the supported `charge_type_ids` on listed Kestrel modules, then use a `derive_fit` charge edit on the selected slot to create the comparison revision.

Set `include_shortcuts` to true on an expanded English Market group or fitted charge list to identify Pyfa’s Alt+1 through Alt+9 choices. The `shortcuts` array gives their type IDs in display order across the whole filtered list. A short list returns fewer IDs. Normal pages stay in type ID order. Request shortcuts once, then omit the flag on continuation pages. This lookup leaves the fit unchanged.

For example, `{"market_group_id":640,"include_shortcuts":true,"limit":1}` returns Light Missile Launcher I (499) as the first item and as the **second** shortcut. On a Kestrel with three of these launchers, Alt+6 in the unfiltered Charges list selects Inferno Light Missile (211). Use the returned ID with `derive_fit` to load a supported charge.

To match a round trip from that group to Charges and back, read `market_meta_filters` with `inspect_pyfa_preferences`. When the group selection and empty-view choices are both 0, start with Faction only (`"meta_group_ids":[3,4,52]`) and leave the buttons untouched. If `marketMGSearchMode.value.selection` is 0, keep that filter on both calls. For 1, omit it in Charges and restore it on return. For 2, omit it on both calls. The settings describe the saved behavior. Supply the starting selection yourself.

Add `"include_item_columns":true` to `browse_market_items` or `inspect_catalog_item` for the Market row’s Omega indicator, EVE icon ID, base powergrid in MW and base CPU in tf. The English name is already in `name`. Pyfa leaves the powergrid or CPU cell blank for a missing or zero requirement. Rufa returns null when absent and preserves an explicit zero. Hull fitting capacity comes from the fit's own stats.

To inspect saved Attribute Editor entries, call `browse_market_items` with `{"attribute_overrides":{"profile":1},"include_item_columns":true}` using the handle from `attach_profile`. Each item's `overrides` pairs the saved value with its base and the grid's `modified` flag. Both comparison fields are null when the item lacks that attribute. Check `attribute_overrides.unresolved` for unknown IDs. Entries are read in type ID order from one committed snapshot per call, regardless of Pyfa's process-local switch. The limit counts stored types before filtering. Follow a non-null cursor even on an empty page. Pages hold up to 4096 records and keep each type together. Inspection leaves unresolved rows in place.

To see what the saved changes do, use the same profile and saved fit ID with `capture_fit`.

```json
{"profile":1,"fit_id":1,"compare_attribute_overrides":true}
```

Compare `disabled` with `enabled`. Each gives the fit's resources, DPS and volley with the same saved pilot. `overrides[].fitted_count` counts the fitted modules or loaded charges that use each value. For example, with Inferno in the first launcher, a Scourge damage change applies to the other three.

This comparison covers the four-launcher Kestrel with the saved default III pilot, Missile Launcher Operation IV or V, nullsec, no implants and Factor Reload off. It covers Light Missile Launcher I CPU and power, 1MN Afterburner I CPU, 1MN Afterburner II power and Scourge Light Missile kinetic damage. Keep the other saved attributes at their defaults. Rufa reads one committed snapshot. It leaves Pyfa's switch alone and creates no workspace revision. Ordinary capture requires an empty override list.

On Windows, use `edit_attribute_overrides` for a protected offline change. For example, preview changing Light Missile Launcher I CPU usage to 16 tf.

```json
{"operation":"preview","profile":1,"edit":{"action":"change","type_id":499,"attribute_id":50,"value":16}}
```

Use `inspect_catalog_item` with `include_attributes` for valid item and attribute IDs. Entering the base value removes that override. Use `{"action":"remove_item","type_id":499}` as the edit to remove that item's grid entries. Use `{"action":"clear"}` to remove every item's grid entries and unresolved IDs. Both actions preserve known attributes absent from the item's grid. Review `removed`, `unresolved_removed` and `rows_after`. Editing supports up to 4,096 saved rows per profile.

To confirm, repeat the edit with `operation` set to `commit`, the managed offline attachment's `profile_generation`, a unique `operation_id` and the preview's `override_revision` as `expected_override_revision`. Retry the identical request to recover its backup receipt. Check `current_rows` and inspect again before capturing a fit. A desktop's override switch and unsaved changes are outside this operation.

Use `{"operation":"export","profile":1}` with `edit_attribute_overrides` to read Pyfa CSV. Check `skipped_hidden` and `skipped_unresolved`. Export leaves those rows in the profile. Write `text` as UTF-8 bytes without newline translation. Records use Windows Pyfa's line endings and sort by item ID, then attribute ID.

To merge CSV, preview the following edit and commit it with the same text and revision guards as a grid change.

```json
{"operation":"preview","profile":1,"edit":{"action":"import","text":"499,50,21\r\n"}}
```

CSV stores explicit base values and zeros. It uses the last value for each repeated key and preserves unrelated entries. Compare `import.records`, `import.distinct_rows`, `inserted`, and `updated`. The updated count includes an existing row changed and then restored within the file. Supply up to 192 KiB of printable ASCII, tabs and line endings. The complete escaped JSON request must fit the 256 KiB stdio limit. Each nonempty line contains an item ID, attribute ID and finite value, without a header. Numeric fields may be quoted and can contain up to 131,072 characters each. Up to 4,096 records and 4,096 resulting rows are supported. Invalid input or an attribute outside the item's unambiguous grid rejects the entire import.

For a container in an ESI fitting, inspect its type ID with `include_item_columns` enabled. The optional `cargo_container_capacity_m3` field gives the capacity of one container. For example, two Large Standard Containers each hold 780 m³.

Use `browse_recent_market_items` with `{"profile":1}` to read a saved Pyfa Market history in stored order. Unknown IDs have a null catalog record. The Pyfa position arrays show which entries the pinned service would visit and retain on a fresh read, including entries skipped during its in-memory removal of unknown IDs. Positions are zero-based indices into `entries`.

Use `inspect_catalog_item` with `{"type_id":12274,"compare_prices":{"profile":1}}` to read the Item Compare prices for an English variation family from your attached Pyfa profile. The default order follows a fresh Pyfa comparison. Choose `price_ascending` or `price_descending` in `compare_prices.order`. Blank prices sort as infinity in Pyfa. Each row reports the exact ISK value or null for a blank cell. The offline cache receipt distinguishes missing and zero rows and reports the validity of each stored quote.

Add `"include_description":true` or `"include_traits":true` to an exact item lookup for Pyfa's Description text or Traits bonuses, including original line breaks and EVE markup. Both use English by default. For example, `{"type_id":602,"game_data_language":"ja","include_description":true,"include_traits":true}` requests Japanese text. Choose `en`, `fr`, `ja`, `ko`, `ru` or `zh`; use the effective `pyfa_item_name_locale` from `inspect_pyfa_preferences` when following a saved profile. A requested field is omitted if the selected language has no page. Exact name lookup still uses the English name or Pyfa's legacy alias, and the selector does not change the other returned fields.

For the Item Compare differences across a family, use `inspect_catalog_item` with `{"type_id":12274,"compare_attributes":true}`. The `attribute_comparison` rows start in Pyfa’s Meta Level and name order. Each row’s `values` line up with `columns` and contain null for a blank. To follow a column click, stable-sort the current rows by the raw value with blanks treated as zero. For example, Ballistic Control System I has a `speedMultiplier` of 0.92. The normal Inversed Modifier Percent display shows an 8% bonus. Lower raw values mean larger bonuses. Add `"compare_prices":{"profile":1}` to the same call for an attached profile and join its rows by `type_id`. The comparison needs at least two variations.

For raw Item Stats values, call `inspect_catalog_item` with `{"type_id":499,"include_attributes":true}`. Each entry in `attributes` gives the internal name, optional English display name, attribute ID, publication flag, unit ID and unit name, and raw catalog value. Use the internal name or ID to distinguish rows with the same label. For example, the Light Missile Launcher I has a base cycle of 16,000 milliseconds under `speed`. Fitted bonuses, mutations and overrides can change the effective value. Use the rack’s `charge_type_id` to inspect the loaded charge separately.

For an ID reference, `value` keeps the original number. `value_name` gives the English type or group name for `typeID` and `groupID`, or the internal attribute name for `attributeID`. An unresolved reference has no `value_name`. For example, inspect Missile Launcher Operation (3319) to see that its primary and secondary attributes are `perception` (167) and `willpower` (168).

For the pinned Pyfa Item Stats Effects page, add `"include_effects":true` to `inspect_catalog_item`. The `effects` array is sorted by name and each row contains `name`, `active_by_default` and `types` in Pyfa's display order. `active_by_default` expresses the default Active cell with `true` for Yes, `false` for No, and `null` for an unimplemented effect's blank cell. An item with an empty Effects page returns `[]`. For a fitted launcher or charge, use the selected physical rack slot's `type_id` or `charge_type_id` from `derive_fit`. An empty slot or an unloaded charge has no type to inspect.

With `include_effects`, check `assistive` and `offensive` separately. Each is true if any effect carries that flag, even when the Active cell is blank. Both can be true. Use the following call to see the Stasis Webifier II's offensive flag and the name of its resistance attribute. The Light Missile Launcher I (499) has the same active and projected tags, but neither flag.

```json
{"type_id":527,"include_effects":true,"include_attributes":true}
```

Add `"skill_info":{}` to `inspect_catalog_item` to read Pyfa's Requirements tree and the selected skill's direct Dependents. Each requirement row names its parent by zero-based row index, with null for direct requirements. Dependents are ordered by required level and English name, and are null for other item types. Pass the returned `next_offset` as `skill_info.dependent_offset` to continue. Set `dependent_limit` to 1–100 or omit it for 50.

Exact item inspection also reports the stored `meta_level`. A missing catalog value is null and sorts as zero in a fresh Compare panel. The Meta Level dogma column can display a different value.

To import one bounded Kestrel EFT Config per input, set `format` to `eft_cfg`:

```json
{"operation":"import","format":"eft_cfg","inputs":["[Patrol]\nLight Missile Launcher I,Scourge Light Missile\nCargohold=Inferno Light Missile,0\n"]}
```

Each input is equivalent to the contents of a `Kestrel.cfg` file and starts with exactly one `[Title]` header on the first line. A batch accepts up to eight inputs, each at most 4,096 UTF-8 bytes and 32 lines. Use canonical `Module` or `Module,Charge` rows without an added space. Supported charges load and modules take Pyfa default states. `Cargohold=Name,quantity` accepts ASCII decimal quantities from 0 to 4294967295. Omit the quantity for one. Duplicate and zero cargo stacks remain separate and ordered. Unknown exact inline charge names and duplicate Damage Control I produce partial outcomes. Legacy charge aliases, including Caldari Navy and Standup aliases, and headers containing an XML declaration marker are rejected. Other equipment, incompatible charges, extra headers, notes, invalid quantities and overfull racks are rejected. The `eft_cfg` source kind and byte count survive edits and forks. EFT Config revisions support EFT, XML, MultiBuy and ESI export.

To compare a saved rocket Caracal after copying it, pass the text from `export_fit` to `derive_fit`. For example, these two inputs place one Rocket Launcher I in the first high slot.

```json
{"operation":"import","inputs":["[Caracal, Test]\nRocket Launcher I, Mjolnir Rocket\n","621:10629;1:2512;37::"]}
```

EFT keeps a loaded Mjolnir Rocket, empty positions within the high-slot section and offline launchers. It combines loose rocket stacks. DNA and fitting links put the rockets in cargo. They compact the launchers and leave them active and unloaded. Offline ESI also imports unloaded launchers. It keeps the description in `revision.notes` and preserves each numeric flag 5 cargo row, including any extra stack exported with `loaded_charges: true`. Check `revision.racks` and `revision.cargo`. Compare damage with `evaluate_local_fits`, passing the workspace and revision IDs with `pilot: {"default_skill_level":5,"skill_levels":{}}` for each candidate. Check each magazine with `evaluate_fits`, `pilots: ["all_5"]` and `metrics: {"kind":"fitted_ammunition"}`. Import EFT as text. For DNA, fitting links and offline ESI files use `import_fit_files`.

After importing the rocket Caracal from EFT, Ship DNA, a fitting link or offline ESI, use `export_fit` on the revision, an edit or a fork. Choose `eft`, `multi_buy`, `xml`, `dna`, `chat_link` or `esi`. For `stats` or `efs`, also supply `pilot` as `all_0` or `all_5`. ESI and XML carry the imported description. If you load a launcher after import, its magazine is additional ammunition. For example, exporting with `{"workspace":1,"revision":2,"format":"esi","loaded_charges":true}` adds 37 rockets for one loaded Rocket Launcher I. The existing loose stacks stay in cargo. Use the workspace and revision IDs returned by `derive_fit`.

To import Ship DNA, set `format` to `dna` for the whole batch.

```json
{"operation":"import","format":"dna","inputs":["602:499;4:210;100::"]}
```

Alternate DNA starts with the hull ID after `DNA:`. A quantity after `*` sets the number of items, and an omitted quantity gives one. For example, `DNA:602:499*4:210` imports four launchers and one round of cargo ammunition. Rufa reads the alternate payload on the first content line of fitting text or a local fitting file. Use ASCII decimal IDs and quantities.

The bounded import accepts ordinary Kestrel equipment and rocket Caracals within their rack capacities, with supported charges as cargo. It also accepts a complete EVE fitting link and preserves its title. Duplicate non-launcher modules and unsupported items are rejected. Cargo appears in the revision when present; evaluation remains subject to each tool's equipment scope.

To import a single-fitting EVE XML document, set `format` to `xml` for the whole batch.

```json
{"operation":"import","format":"xml","inputs":["<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<fittings><fitting name=\"Example\"><description value=\"\"/><shipType value=\"Kestrel\"/><hardware slot=\"hi slot 0\" type=\"Light Missile Launcher I\"/></fitting></fittings>"]}
```

Each document contains one fitting in the standard EVE XML shape without namespaces. Use an XML 1.0 declaration with a double-quoted version and optional double-quoted UTF-8 encoding. Insignificant spaces are accepted. Supported modules are placed in compact rack order, use Pyfa's default online or active state and have no loaded charges. Supported ammunition in cargo remains in separate ordered stacks. Cargo flags are case-insensitive and quantities are ASCII decimal integers from 0 to 4294967295. Review warnings for ammunition outside cargo, overfull racks and duplicate Damage Control I dropped by Pyfa. Repeated other supported non-launchers are allowed within rack capacity. Unfamiliar names and historical aliases, other hulls, known out-of-scope equipment, notes, mutations, DTDs and noncanonical or multi-fit documents are rejected. Empty descriptions, including `<description/>`, are required. Absent or empty titles become empty, and Pyfa applies an additional literal `&lt;` and `&gt;` decode after XML decoding. XML source and provenance are retained. XML-origin revisions are supported for EFT, XML, MultiBuy and ESI export.

Use `import_fit_files` to open up to eight absolute local fitting file paths into a workspace. The request accepts `paths` and an optional `workspace`. An XML declaration takes precedence over the filename. For bracketed EFT Config headings, the filename before the first dot supplies the hull. A Kestrel Config file may contain multiple sections with notes. Pyfa uses the first location of each repeated header to split the file. Files support UTF-8, UTF-8 with BOM and BOM-marked UTF-16, up to 64 KiB per file and 32 fittings in the selection. Multi-fit XML supports Kestrels, Rifters and Caracals with notes, ordinary supported low, medium and high modules, and up to 128 published cargo stacks in source order. Rifter and Caracal support Hobgoblin I drone stacks. Pyfa dispatches drones from the item type, even when the XML labels the row as cargo. Review the per-file format, per-fitting outcomes and notes. Pyfa omits modules after the rack or hardpoints fill and omits duplicate Damage Control I modules. Unreadable, unrecognized and malformed XML or JSON files stop the batch before any revisions are added. Import creates workspace candidates for review.

For a multi-fit XML import, keep the workspace, file `input`, fitting `input`, `revision.id` and `issues` together. Fitting indices start at zero in each file. To match Pyfa’s import list, sort rows with revisions by English ship name from `inspect_catalog_item` using `revision.ship_type_id`, then by `revision.title`. For example, if the file lists Bare, Rocket and Fleet Caracals in that order, Pyfa shows Rocket third. To export Rocket, pass its original revision ID and the workspace to `export_fit`. The row number can change, and a workspace revision ID is separate from a saved Pyfa fit ID.

Use `backup_saved_fits` with an attached `profile` and a new absolute output `path` to write a collection as EVE XML. It appends `.xml` if the filename has no dot. A committed profile snapshot supplies fit IDs, names, notes and equipment for ordinary Kestrels, Rifters and Caracals. The tool metadata lists the supported fitted modules. The receipt identifies the output bytes and SHA-256. Existing destinations and an unsupported collection prevent publication. XML truncates notes past 400 characters according to Pyfa's rule and consolidates fitted charges and carried items into exact cargo quantities up to 4294967295 per type. It omits module states, slot gaps, active drone counts, fitting overrides, projected equipment and profile relationships. Pyfa applies default fitting restrictions on restore. For example, an override-enabled Rifter can export three launchers and restore two. Use `import_fit_files` to inspect the backup or Pyfa File Open to save the restored fits to another profile.

To import offline ESI fitting JSON, use `format: esi`:

```json
{"operation":"import","format":"esi","inputs":["{\"name\":\"Example\",\"ship_type_id\":602,\"description\":\"Spare launchers\",\"items\":[{\"flag\":27,\"quantity\":1,\"type_id\":499}]}"]}
```

A batch accepts up to eight inputs of 8,192 UTF-8 bytes each. Each requires a name, supported ship ID, description and items array. A nonempty description becomes `revision.notes`, including line breaks and trailing spaces. Known fields must appear once and item numeric fields must be unsigned integers. Numeric flags and fitted quantities accept up to 18446744073709551615. Extra JSON fields are ignored. Malformed or missing fields and unsupported types are rejected. Items are sorted stably by flag. For the supported Kestrel, numeric flag 5 is cargo, flags 87 and 158 are rejected, and other numeric flags place supported modules compactly in their actual racks, ignoring fitted quantity. Modules are unloaded and use Pyfa default states. Supported cargo remains in separate ordered stacks, up to 128, with quantities from 0 to 4294967295. Ammunition flagged as fitting, duplicate Damage Control I and rack overflow produce partial imports with source item indexes in issues. The verbatim title and source provenance survive edits and forks. Empty items are valid to import. For this Kestrel slice, ESI export requires at least one item, and ESI-origin revisions can be exported as EFT, ESI or XML.

For an ordinary Kestrel returned by `read_esi_character`, serialize one fitting in `data` to a JSON string and use it as an `inputs` entry for `derive_fit` with `operation: import` and `format: esi`. Named flags `HiSlot0` through `HiSlot7`, `MedSlot0` through `MedSlot7` and `LoSlot0` through `LoSlot7` sort stably and modules go into their actual racks. `Cargo` and numeric flag 5 retain ordered stacks of supported ammunition and ordinary Kestrel equipment. Named `Cargo` produces an `esi_named_cargo_preserved` warning because the pinned Pyfa release can omit ammunition or fit spare equipment from these rows. Mixed string and numeric flags and unsupported bays give typed issues. Use `import_fit_files` for a local JSON file with the same fitting fields and flags.
For the qualified Vexor fitting returned by `read_esi_character`, serialize one selected record and pass that JSON string to `derive_fit` using `operation: import` and `format: esi`, as above. Numeric `87` or named `DroneBay` retains the supported Hobgoblin I bay stack stowed. Numeric `5` or named `Cargo` retains supported carried ammunition and Hobgoblin I as separate ordered stacks. Named `DroneBay` and `Cargo` report `esi_named_drone_bay_preserved` and `esi_named_cargo_preserved` respectively because pinned Pyfa mishandles those named flags. The qualified fit has the supported Damage Control, afterburner and unloaded railgun. Compare it with `evaluate_local_fits` using All 0 or All 5, and use `set_drone_active_quantity` to deploy the five-drone stack. Duplicate or zero drone stacks can import but are outside the evaluator's supported shape.

On a Thanatos, import Firbolg I (23059), Firbolg II (40558) or Federation Navy Firbolg (83583) in `FighterBay` (158) and `Cargo` (5). One Drone Damage Amplifier II (4405) in `LoSlot0` through `LoSlot5` (11–16) fits online in the first low slot, as in Pyfa. The revision keeps the description in `notes` when present. For example, pass this selected fitting to `derive_fit`.

```json
{"operation":"import","format":"esi","inputs":["{\"name\":\"Example\",\"description\":\"Deck A\",\"ship_type_id\":23911,\"items\":[{\"flag\":\"FighterBay\",\"quantity\":3,\"type_id\":40558},{\"flag\":\"Cargo\",\"quantity\":2,\"type_id\":83583},{\"flag\":\"LoSlot5\",\"quantity\":1,\"type_id\":4405}]}"]}
```

Check each squadron in `revision.fighters` and the spares in `revision.cargo`. Squadrons start active with Missile Attack and Turret Attack selected. Rufa keeps the supplied sizes. When the pinned Pyfa release drops a named bay or cargo row, Rufa reports `esi_named_fighter_bay_preserved` or `esi_named_cargo_preserved`. When Pyfa replaces a numeric bay row’s count with six, Rufa reports `esi_fighter_quantity_preserved`. Pass the workspace and revision to `evaluate_local_fits` with All 5 for up to four squadrons of one to six fighters. Use `set_fighter_active` to compare a stowed child with the imported parent. The module, notes and both holds stay in place.

```json
{"operation":"import","inputs":["[Kestrel, Example]\nLight Missile Launcher I, Scourge Light Missile\n"]}
```

Review the ordered issues on a partial Kestrel EFT import. Unknown or incompatible charges leave their modules unloaded, and a full rack omits later modules. Compatible unsupported ammunition on a retained module rejects the input. When empty rows extend a rack beyond its physical capacity, the import also returns its observed Pyfa `port` and `first_load` rows under `eft_rack_observations`. Use `revision.racks` for edits and fitting calculations.

Kestrel EFT supports Small Core Defense Field Extender I (31788) and skips known equipment with a mismatched rig size or a hull restriction. An omission can leave a physical slot empty. Use `evaluate_local_fits` with All 5 to compare the resulting rigged revision. EFT export preserves the fitted rig and its slot.

Import `describe_environment.capacitor.example_eft` and add Standard Blue Pill with `{"edit":"add_booster","type_id":9950}`. Use `inspect_catalog_item` on 9950 and choose a `variation_type_ids` member. In `derive_fit`, use `{"edit":"set_booster_variation","main_type_id":9950,"type_id":10155}` for Improved. Variations keeps the active state and shared side effects. Both Synth types and AIR Overclocker III clear the selections. AIR has no Variations menu. Adding a different booster replaces the current one with an active booster and no selected effects.

Compare the revisions with `evaluate_fits`, All 5 and `metrics.kind` set to `fitted_booster_effects`. Check the selected penalties and duration alongside shield HP, active and passive shield EHP/s, capacitor capacity and stability or depletion, and loaded missile explosion velocity. The 125mm Railgun I Merlin from `describe_environment.capacitor.schedule_fits` reports turret optimal range under All 0 or All 5. Use `booster_effects` for the ship values alone. Remove the booster on a child for ordinary pricing and export.

To compare Class 5 Pulsar Effects (30868), import `describe_environment.capacitor.example_eft` or register the same Kestrel. Call `evaluate_fits` with All 5 and `metrics.kind` set to `c5_pulsar`. The result shows shield HP, armor resonances, signature radius, capacitor capacity and peak recharge with and without the effect in wormhole space. The workspace revision is unchanged.

To compare the Bombing table in Pyfa, use the same loaded Kestrel with `evaluate_fits`. Start with `{"kind":"bombing"}` in `metrics`. The ship’s pilot can be All 0 or All 5. Each damage column includes six Covert Ops levels. Compare the unrounded `count` with `display_count`, which Pyfa rounds up to one decimal. The bomber in the tooltip applies from level I. Changing the incoming damage pattern affects `tank.ehp` and leaves these four single-damage columns unchanged.

For example, compare two online Red Giant effects in wormhole space. Replace the workspace and revision IDs with the values from `derive_fit`.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"bombing","security":"wspace","environment":[{"type_id":30874,"state":"online"},{"type_id":30848,"state":"online"}]}}
```

Set the first row to `offline` to isolate the second effect. You can compare one Class 5 Pulsar by itself. These choices apply only to the request. In high security, add a projected active Target Painter II (19806) on a child revision at unset range or 10 km and compare its signature and counts with the parent. For a larger hull, register a bare Dominix with `{"operation":"register","title":"Bare","fit":{"ship_type_id":645}}` and request All 5 without effects.

The Drake EFT scope covers Multispectrum Shield Hardener II and Heavy Missile Launcher II with Scourge Fury Heavy Missile. Pyfa’s single alias lookup resolves the April 2020 name Adaptive Invulnerability Shield Hardener II. A seventh launcher in a seven-slot rack produces a hardpoint omission and leaves that slot empty. Compare the imported revision with `evaluate_local_fits` at All 0 or All 5. Use `export_fit` with `format` set to `eft` for the current equipment names.

Earlier Drake fits can retain the Missile Guidance Computer II with its range script, 10MN Afterburner II, power relay, EM shield amplifier and medium thermal shield rig. Vulture EFT can retain a Heavy Missile Launcher I with Scourge Heavy Missile after omitting obsolete warfare equipment. The ordered issues identify omissions and EFT export preserves the remaining items and their slots.

Magnate EFT retains one Warp Core Stabilizer I or II, Nanofiber Internal Structure II and the 5MN Y-T8 Compact Microwarpdrive. A duplicate stabilizer leaves its slot empty, including when the first stabilizer is offline. Edits enforce the same fitting rule in both modes. Evaluate at All 0 or All 5.

Tempest EFT retains Large Armor Repairer II and 1400mm Howitzer Artillery II with optional EMP L, including fits over powergrid. Evaluate the revision at All 0 or All 5 for resources, artillery damage and effective armor repair. To bring powergrid use within capacity, offline equipment on a child and compare it with the original.

Vexor EFT supports one each of Damage Control I, 10MN Afterburner I and Dual 150mm Railgun I with optional Antimatter Charge M. It keeps fitted charges distinct from carried rounds and merges repeated Hobgoblin I rows in the drone bay. Use `set_drone_active_quantity` to deploy up to five or stow at zero. Use `set_state` to activate the loaded railgun. Compare with `evaluate_local_fits` at All 0 or All 5. Use `export_fit` in EFT format for handoff. Reimport starts the drones stowed.

The charged Tengu EFT fit uses Electronic Efficiency Gate, Supplemental Screening or Covert Reconfiguration, Accelerated Ejection Bay, Fuel Catalyst and a Heavy Missile Launcher II loaded with Scourge Heavy Missile in high slot 0. Use `install_module` on the fitted Defensive subsystem position to compare the two configurations with `evaluate_local_fits` at All 5. The result includes raw `shield_hp`, `armor_hp` and `capacitor_gj` under `metrics.subsystem_attributes`. Export and reimport keep the loaded launcher and fitted subsystem positions.

For a Kestrel scrambler comparison, create a Kestrel and use `install_module` to fit Warp Scrambler II (448) in a medium slot. A fit can contain two such scramblers, with up to one converted using the Unstable Warp Scrambler Mutaplasmid (47730). For example, apply `{"edit":"set_module_mutation","slot":"med","slot_index":0,"mutation":{"base_type_id":448,"mutaplasmid_type_id":47730,"attribute_values":{"54":10600}}}`. Attribute 54 is the absolute optimal range in metres. Requests outside the mutaplasmid's 7200–10800 m interval use the nearest endpoint. Each clipping warning gives the requested and applied values in metres under `mutation_clamp`. Read `warnings` when editing or registering a revision, and `fitting_diagnostics` on the result for an inline candidate. Pass an empty attribute map to reset the Abyssal item or `mutation: null` to restore the original Warp Scrambler II in the same slot and state. Compare revisions with All 5 and `metrics: "warp_scramblers"` in `evaluate_local_fits`. The result lists effective optimal range and scramble strength by physical slot. Select a prior revision to undo a workspace edit.

Use `export_fit` to copy the fitted Abyssal scrambler from a created or registered Kestrel, including its edits and forks. Select the zero-based physical medium slot from `revision.racks`. Copy the returned `text` and paste it into an active Pyfa fit with an available medium slot. The three lines use Pyfa's Copy Module to Clipboard format and include the base type, mutaplasmid, and effective mutation values at Pyfa's clipboard precision.

```json
{"workspace":1,"revision":2,"format":{"mutated_module":{"slot":"med","slot_index":0}}}
```

To paste Pyfa's copy text into Rufa, create or register a bare Kestrel or one equipped only with a single Warp Scrambler II. Use the returned workspace and revision in `derive_fit`. The child gains one active Abyssal Warp Scrambler in the first free physical medium slot. Check `warnings` for skipped attributes and lines or a clipped range. CPU and capacitor use their base values, and omitted rolls use defaults. Use at most 4,096 UTF-8 bytes, 32 lines and 16 attribute pairs.

```json
{"operation":"edit","workspace":1,"base":1,"edits":{"fitted_module_text":"Warp Scrambler II\n  Unstable Warp Scrambler Mutaplasmid\n  capacitorNeed 6.0, cpu 36.0, maxRange 10600.0"}}
```

For an EVE item link, use `edits.dynamic_item` on the same Kestrel or a registered drone-only Dominix. A Light Mutated Drone (60478) adds one stowed stack. Read `dynamic_item` for the selected type, item and source. Check `changes` for the receiving slot or stack and `warnings` for duplicate, skipped or clipped values.

To apply a recorded ESI response offline, supply the IDs used for the lookup and the response. Replace the workspace and base with your receiving Kestrel.

```json
{"operation":"edit","workspace":1,"base":1,"edits":{"dynamic_item":{"source":"provided","link":"<url=showinfo:47732//12345>Abyssal Warp Scrambler</url>","type_id":47732,"item_id":12345,"response":{"source_type_id":448,"mutator_type_id":47730,"dogma_attributes":[{"attribute_id":54,"value":10600}]}}}}
```

On Windows, `{"dynamic_item":{"source":"eve","link":"<url=showinfo:60478//123>Light Mutated Drone</url>"}}` as `edits` requests a direct public lookup. Substitute the actual link. Rufa sends the first item's numeric IDs to EVE Tranquility without credentials or a Pyfa profile. A configured proxy blocks this lookup. Ordinary clipboard paste stays offline.

Use the returned workspace and revision IDs to make an edit. The following changes the charge at high-slot index 0. Slot indexes start at zero. `set_state` uses `state` in place of `charge_type_id`.

```json
{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_charge","slot":"high","slot_index":0,"charge_type_id":211}]}
```

Use `export_fit` to return text for an effective ordinary Kestrel revision, including supported partial imports, edits and forks. Choose `dna` for plain DNA, `chat_link` for an EVE fitting link with the effective title, `eft` for EFT text, `xml` for a single-fit XML export, `multi_buy` for an unoptimized shopping list, or `esi` for offline ESI JSON. The existing formats support EFT origins. EFT, XML, MultiBuy and ESI also support DNA, XML and EFT Config origins; EFT, XML and ESI support ESI origins.

EFT includes offline markers and materialized empty low, medium, high and rig slots. Its actual cargo stacks are sorted stably by Pyfa category, group and item name; duplicate stacks and zero or one quantities remain separate. Three LF characters separate cargo from the preceding section, and the text has no terminal LF. EFT and XML allow repeated supported non-Damage Control modules within rack capacity and reject duplicate Damage Control I from EFT. An exported EFT may exceed import limits. Reimport requires a nonblank title, allows 32 lines and 4,096 UTF-8 bytes, and aggregates repeated cargo types with a u32 limit. XML writes occupied low, medium and high slots in compact rack order. It aggregates fitted charge capacities, including charges on offline modules, followed by actual supported ammunition cargo into one row per type in first-encounter order, including zero quantities. Aggregation uses exact u64 quantities; an exported total can exceed the single-stack u32 limit accepted by XML import. It omits slot gaps and module states, escapes the title and rejects invalid XML characters. Use `backup_saved_fits` for the supported saved collection. EFT import rejects bracketed numeric mutation references, including non-ASCII numeric characters.

XML also exports ordinary Caracal, Rifter and Kestrel revisions from `import_fit_files`, and saved Kestrels and rocket Caracals from `capture_fit`, including edits and forks. The captured revision retains its saved notes and module order even when the Pyfa profile changes. Pyfa limits exported notes to 400 characters. XML-file imports also preserve published cargo and drone stack quantities. Pass `path` with an absolute local filename to write the XML bytes to a new file. A filename without a dot receives `.xml`. The response then contains `file` with the path, byte count and SHA-256. An existing destination produces an error. Use `import_fit_files` to inspect the file for omissions before restoring it in Pyfa.

```json
{"workspace":1,"revision":2,"format":"chat_link"}
```

For XML export use the following request.

```json
{"workspace":1,"revision":2,"format":"xml"}
```

For a saved Kestrel, call `capture_fit` and pass its workspace and revision to `export_fit` with `format` set to `eft` or `multi_buy`. Both formats also accept edits and forks of that capture. EFT preserves positions within each rack. MultiBuy counts each loaded magazine and the supported ammunition in the hold. Use `loaded_charges` and `include_cargo` to choose which ammunition to include. Saved notes appear in XML.

For an ordinary saved Kestrel, try `{"profile":1,"fit_id":1}` with `capture_fit`. Use your attached profile and saved fit IDs. Read `revision.cargo` in saved row order. Rufa preserves up to 128 loose Scourge and Inferno Light Missile stacks, including duplicates and zero quantities. Leave the special capture options off. Use `copy_saved_fit` to [duplicate the saved fit](#duplicate-a-saved-fit) with its original charges. To [save an edited copy](#saving-a-fit), change the loose missile stacks, switch the first launcher from Scourge to Inferno, or do both.

For the capacitor example with four loaded Scourge launchers, use the saved default level 3 pilot with Missile Launcher Operation IV. Pass the returned handles to `evaluate_fits`, for example `{"workspace":1,"revisions":[1],"pilots":["captured"]}`. With cargo, `metrics.resources.cargo_m3` gives used and available volume in m³. Check `metrics.fitting_issues` for `cargo_m3` on overload. Switching the first launcher to Inferno moves a quarter of the damage from kinetic to thermal. Total DPS, volley damage and loose stacks stay the same.

For a Caracal fitted only with Rocket Launcher I and optional Mjolnir Rocket, use `capture_fit` with `combat_profiles: true` for the saved fit or [capture the selected fit in Pyfa](#capturing-the-live-desktop) with `capture_live_fit`. Pass the workspace and revision to `export_fit`. You can also export an edit or fork. EFT preserves the title, empty rack slots, offline modules and separate cargo stacks. Paste that EFT into Pyfa to carry the fitting over. Pyfa merges duplicate cargo stacks and defaults online modules to active on import. MultiBuy groups the ammunition you include using `loaded_charges` and `include_cargo`. Both formats omit notes.

Use `dna` for plain Ship DNA or `chat_link` for a named fitting link. Both combine loaded and carried rockets. Use `eft` when the empty slots and offline states matter. A live capture omits Notes. For XML or offline ESI JSON, capture the saved fit. XML keeps Notes, moves the launchers into consecutive slots and combines the rockets in cargo on import.

Saved Caracals and Kestrels and their edits and forks also support offline `esi` JSON. The JSON retains the physical item order and the captured notes up to Pyfa's 400-character description limit. It includes workspace cargo. Set `loaded_charges` to true to append magazine totals after the separate cargo stacks. Reimporting either JSON restores the exported description.

For MultiBuy use the following request.

```json
{"workspace":1,"revision":2,"format":"multi_buy","loaded_charges":true,"include_cargo":true}
```

For ESI export use the following request.

```json
{"workspace":1,"revision":2,"format":"esi"}
```

By default, Kestrel ESI returns the JSON text produced by Pyfa's Fit → To Clipboard → ESI with its source clipboard flags false. It contains hull ID 602 and a name truncated to its first 47 Unicode characters followed by `...` only when longer than 50 characters. Modules have quantity 1 and compact rack flags starting at 11, 19 and 27 for low, medium and high, respectively. ESI imports keep their notes on export up to the same 400-character limit. Revisions from text imports list items from low, medium and high racks before cargo. Supported ammunition and ordinary Kestrel equipment cargo use separate ordered stacks with flag 5, including zero quantities. Module state and fitted charges are omitted, even when loaded. The JSON uses Python's ASCII escaping and spacing. Completely empty items, duplicate Damage Control I and unsupported equipment or origins are rejected. This offline export does not access an account, network or OS clipboard.
For the qualified committed archived Vexor, capture with `combat_profiles: true` and use its workspace and revision in the ESI request above. The capture, its supported drone-deployment edit and forks can export. Module rows retain stored global order with compact per-rack flags. Cargo stacks remain separate and ordered under flag 5, including carried Hobgoblin I. The drone bay total uses flag 87 regardless of deployment. Module states are omitted. Titles over 50 Unicode characters become the first 47 plus `...`, and notes over 400 become the first 397 plus `...`. Reimport restores the exported description, unloaded modules and stowed drones. Vexor ESI text imports and live captures remain outside ESI export scope.

To preview **Export fit to EVE**, call `export_fit` with `{"workspace":1,"revision":2,"format":"esi","loaded_charges":true}` using the revision you want to share. The Kestrel and saved Vexor exports append one cargo row per loaded charge type in first encounter order, after loose cargo and before the drone bay. Offline modules count too. Four loaded Light Missile Launcher I modules add 160 missiles. Seven loose missiles of the same type stay in their own stack. Omit the option or set it to false for Copy Fit. The importer treats the extra rows as cargo and applies its usual input limits.

Call `inspect_pyfa_preferences` with `{"profile":1,"include_esi_settings":true}` to read the saved Pyfa choices. Pass `esi_settings.export_charges.value` as `loaded_charges`. The export window defaults all three checkboxes on. The supported fits have no implants or boosters. `export_fit` returns the JSON without posting it. [Post a fitting with player consent](#post-a-fitting-with-player-consent)

The same read distinguishes Auto-login from whether Pyfa would start a local server. Only Tranquility supports automatic login. Pyfa’s expiration checkbox reopens checked even when `enforce_jwt_expiration.value` is false. Rufa reports both choices offline and uses its own connection settings.

MultiBuy puts the hull first and then one canonical English item per line, sorted by Pyfa category, group and item name. It combines repeated modules and ammunition, including loaded and carried quantities, and includes offline modules. Quantity one has no suffix, while zero and other quantities use ` x0` and ` xN`. The text uses LF line endings with no terminal newline. It performs no market lookup. Duplicate Damage Control I from EFT is rejected because Pyfa drops extras during import. Other admitted repeated items are allowed.

`loaded_charges` defaults to true for EFT and MultiBuy and false for ESI. `include_cargo` applies only to EFT and MultiBuy and defaults to true. Set either to false to omit that contribution.

The response identifies the workspace, revision and format and includes the export as `text`. Check the import response for dropped input. A partial import exports the effective revision. DNA and chat links omit module states and slot positions. Loaded offline modules still contribute charges to DNA, chat links, XML and MultiBuy when included. Plain DNA also omits the fit name.

Use `html_safe` for a self-contained single-fit HTML report containing the escaped title and EFT, including fitted charges and supported cargo. Use `stats` for Pyfa's plain-text fit statistics or `efs` for EFS 0.06 simulation JSON. Both return text for the caller to save. Use `pilot` with `all_0` or `all_5`. Choose `captured` to keep the pilot from a saved Kestrel or a saved or live rocket Caracal.

For a Caracal, fit up to five Rocket Launcher I with Mjolnir Rocket or no charge. Only Mjolnir Rocket can be carried as cargo. Stats and EFS count damage from active loaded launchers. EFS shows the physical slots, including gaps, and one cargo item ID per stack. Use a created fit, a supported import or an All 5 capture, including its edits and forks. For a saved fit use `capture_fit` with `combat_profiles: true`. For the selected fit in Pyfa use `capture_live_fit`. Pass the returned workspace and revision to `export_fit`.

```json
{"workspace":1,"revision":2,"format":"efs","pilot":"captured"}
```

For a Kestrel, use a bare hull, one active Light Missile Launcher I in high slot 0 or the fit in `describe_environment.capacitor.example_eft`. Load every launcher with Scourge Light Missile or unload every launcher. The afterburner and shield booster may be active or online. These shapes support created revisions, effective EFT, XML, EFT Config, ESI and DNA imports, ordinary saved-fit captures, and their edits and forks. To use a saved fit’s incoming damage pattern and target resistances, call `capture_fit` with `combat_profiles` set to `true` and export the returned revision. Stats and EFS apply the selected profiles to the ship totals. EFS lists each weapon’s paper damage. The captured Kestrel pilot must have default level 3 and Missile Launcher Operation level 4 or 5. EFS includes the saved character name and uses the Target Management and Drone Avionics skills, including their advanced versions. Other skills loaded by the Kestrel report evaluator must be level 3. To report the Microwarpdrive version, register the example with an active 5MN Microwarpdrive I (434) in medium slot 0.

```json
{"workspace":1,"revision":2,"format":"stats","pilot":"all_5"}
```

If `revision.source.capture.combat_profiles.global_incoming_damage` is true, supply Pyfa’s current global pattern to `export_fit` as `incoming_damage_weights` in EM, thermal, kinetic and explosive order. The fit’s saved weights can be stale. Stats and EFS keep the captured target’s resistances. This example uses EM damage.

```json
{"workspace":1,"revision":2,"format":"stats","pilot":"captured","incoming_damage_weights":[1,0,0,0]}
```

Omit the weights for per-fit captures and other formats. On a [managed desktop](#selecting-a-saved-fit-in-live-pyfa), read the pattern from `inspect_live_tabs`. Otherwise confirm it in Pyfa. Rust callers can keep using `Preview::export_fit` or pass the weights separately to `Preview::export_fit_with_global_pattern`.

Use `export_saved_html` with an attached Pyfa profile to export its committed collection. Full mode groups up to 32 qualified Kestrel or empty-rack Rifter fits by ship name and includes escaped EFT with supported ammunition or Hobgoblin I stacks. Minimal mode lists the title and plain Ship DNA of each fit. Pyfa’s minimal exporter drops every fit when it calls its DNA exporter without options. Without a path, the response returns the text. Pass an absolute local path to publish a new file with a byte count and SHA-256. Existing destinations are protected.

```json
{"profile":1,"mode":"full"}
```

Use `estimate_fit_price` to price an ordinary created, imported or captured Kestrel with your own ISK quotes. For a captured revision, supply `workspace`, `revision` and `quotes` to price its frozen cargo. Use ordinary capture without special options. The tool also accepts EFT, DNA, EFT Config, XML and offline ESI JSON revisions, including file imports, edits and forks. The estimate uses the effective imported fit. For example, XML can move a fitted magazine into cargo, where its ammunition contributes to the cargo subtotal.

On Windows, call `resolve_market_quotes` with an attached Pyfa profile and 1–32 distinct catalog type IDs. For example, use `{"profile":1,"type_ids":[602,499,210]}`. Use its `quotes` array for supported items in an estimate or purchase plan. The response includes the committed cache rows, each resolution, and the provider attempts. Positive retained quotes may still be available after a failed refresh. Zero provider prices and missing quotes return null. New quotes are returned in the response and the saved profile stays unchanged.

An explicit resolve call may send item IDs to Fuzzwork at `market.fuzzwork.co.uk/aggregates/`, CEve Market at `www.ceve-market.org/api/marketstat` or `www.ceve-market.org/tqapi/marketstat`, and EveTycoon at `evetycoon.com/api/v1/market/stats`. All calls use direct HTTPS and stay on the configured Pyfa server group, with no redirects. Supported hubs are Jita, Amarr, Dodixie, Rens and Hek. Pyfa's global and price network switches both have to be enabled to fetch. The resolver accepts direct mode and automatic mode when it detects no system or environment proxy, and reports unsupported proxy settings before dispatch. It checks the saved network settings and attached database again before each GET.

The default `purpose: "ordinary"` uses Pyfa's 24-hour success freshness and 30-second fetch deadline. Select `purpose: "replacement"` to resolve quotes for MultiBuy's two-hour freshness and 10-second deadline. A provider value outside the supported ISK range is reported as unrepresentable and yields a null quote for its item. For saved-only estimates, `quote_source: "pyfa_cache"` reads committed prices offline.

On Windows, preview `clear_price_cache` with `{"operation":"preview","profile":1}`. Check `rows_before`. This affects **every cached price in that profile**, including items outside the fit. Stop after preview to cancel. To confirm, use `operation: "commit"` with the same `profile`, the managed offline attachment’s `profile_generation`, the preview’s `cache_revision` as `expected_cache_revision` and a new `operation_id`. A changed cache requires a new preview. An empty cache returns `unchanged` without a backup.

Retry the identical commit to recover its protected backup receipt. Prices added since the clear survive the retry and appear in `current_rows`. Verify a Kestrel with `estimate_fit_price` and `{"profile":1,"fit_id":1,"quote_source":"pyfa_cache"}`. Clearing prices leaves the fit, provider settings and caller-supplied quotes alone.

To price a workspace revision using caller-supplied quotes, try this request.

```json
{"workspace":1,"revision":1,"quotes":[{"type_id":602,"unit_isk":1000000},{"type_id":499,"unit_isk":null}]}
```

The result reports known ship, fittings and cargo subtotals, the selected total, missing quote IDs and combined lines. An omitted quote or a null `unit_isk` marks a price unavailable. Zero is a known caller price. Set `include_cargo` to `false` to exclude cargo from the total. Offline modules count. Charges count when they are in cargo, and zero-quantity cargo needs no quote.

For a committed saved Kestrel, use `profile` from `attach_profile` and `fit_id` from `browse_saved_fits`. Saved estimates also price fitted and carried faction Ballistic Control Systems and all nine Small Synchronizers when fitted. Loaded magazines are accounted for in MultiBuy when requested. The Price estimate counts ammunition in cargo.

```json
{"profile":1,"fit_id":3,"quotes":[{"type_id":602,"unit_isk":1000000}]}
```

Saved estimates use the profile's persisted price switches and report which settings produced the total. Use `include_cargo`, `include_drones_and_fighters` or `include_implants_and_boosters` to override a switch for one estimate. Where a saved fit contains drones, fighters, applied implants or boosters, exclude the applicable group to price the hull, fittings and cargo. The response names excluded equipment groups and identifies the committed pricing inputs with a snapshot hash. To apply a profile's cargo choice to a workspace revision, use `inspect_pyfa_preferences.price_includes.cargo.value` as `include_cargo`.

To estimate from a committed fit's Pyfa cache, select it explicitly.

```json
{"profile":1,"fit_id":3,"quote_source":"pyfa_cache"}
```

The cache is read offline. Each item shows its stored value, status and last update time. Positive prices still contribute to Pyfa's displayed total after expiration or a failed refresh. A missing or zero cached price is unavailable. A failure can be valid during its retry window, so check the stored status when judging freshness. You can set `as_of_unix_seconds` to repeat the validity comparison at a specific time. The configured provider order and system describe the profile's refresh preferences. Pyfa stores no provider with a cache row.

Use `validity_override_seconds` to inspect successful cached quotes with a different freshness period. Pyfa defaults to 86,400 seconds and considers a quote valid through the stored timestamp plus the chosen period, including that instant. Set zero to expire at the stored timestamp. Failed fetches and timeouts have separate retry windows of 14,400 and 900 seconds.

Use `plan_saved_fit_purchase` to compare original and optimized MultiBuy text for a committed Kestrel with faction Ballistic Control Systems. Supply the same saved fit IDs and fixed quotes. The proposal reports the eligible alternatives and any lowest-price tie. A fitted Small Synchronizer restricts replacements to preserve faction sets. Use one Synchronizer type per fit. Missing, null and zero quotes are treated as unavailable when choosing a replacement. Loaded charges and cargo are included by default. The receipt includes the original order and the committed source of the proposal.

With a rig, compare `fitted_synchronizer_type_id` and `fitted_synchronizer_module_count` with the fitted rig and its Miscellanea cell in Pyfa. Offline modules count. Modules in cargo never count, even when the MultiBuy totals are identical. A rig with no matching modules returns zero. An unrigged fit omits the count.

After reviewing a proposal, call `plan_saved_fit_purchase` again with `materialize_revision` set to true. Keep loaded charges and cargo included. If there are replacements, the response supplies the original and optimized revisions in a fresh workspace, with hashes for the physical fitting and quotes. The physical child follows Pyfa’s ordered rebase and can retain a cargo row that the grouped purchase proposal replaces. Inspect the fitted and cargo changes, compare the revisions in `estimate_fit_price` using the same quotes, or call `export_fit` with `format` set to `multi_buy`. The parent retains the exact original rows. An unchanged result includes no workspace.

Use `quote_source: "pyfa_cache"` in place of `quotes` to plan from the attached profile's stored replacement quotes. The receipt lists the saved rows for eligible choices and their source items. It reports freshness at `as_of_unix_seconds` or the current time using Pyfa's two-hour success period for replacement selection. The plan uses available positive stored values, including retained stale values, and reads the cache offline.

Call `inspect_pyfa_preferences` with the handle returned by `attach_profile` to read saved Pyfa preferences. The `fitting` group reports global pilot and incoming damage choices, character implants for new fits, whether to factor reload time into calculations, strict skill levels and the default spool scale. Each value identifies its saved or default source. The capture and evaluation tools enforce their own supported setting scopes. `pyfa_item_name_locale` reports the language Pyfa selects for game-data names after resolving Auto and the English fallback.

For a managed desktop, use `access.startup_language` from `attach_profile` when available. Pass its `ui_locale` and `game_data_language` to `browse_ship_groups`. Use `game_data_language` for a Market search with `browse_catalog`. For example, Pyfa can show Japanese group labels and French item names when the [startup language](pyfa_adapter/README.md) is Japanese and Auto follows a saved French profile. If `catalog_loaded` is false, use the returned `en_US` for Pyfa labels even if `wx_locale` selects a translated standard menu. These fields describe startup, so later preference changes require a fresh check after restart.

Set `include_general_controls` to `true` to read Pyfa’s saved rack layout, tooltips, new-tab behavior, Omega icons, charge changes and mutated item names. Within `general_controls`, `show_rack_labels.value` is the saved choice. `rack_labels_enabled` tells you whether the General page enables that checkbox with the current Separate Racks setting.

Send `{"profile":1,"include_network_access":true}` with your attached handle to read saved Network choices offline. The `network_access` group reports Enable Network as `enabled`, EVE Servers as `eve_servers` and Pricing updates as `pricing_updates`. The EVE and pricing checkboxes can retain their checked values while the global option is off. `eve_allowed` and `pricing_allowed` give the effective permissions under the saved Network settings. Both require Enable Network and the corresponding checkbox. The three choices identify the persisted integer setting or Pyfa's default. `files.pyfaServiceNetworkSettings` gives the file hash, or null when the file is absent.

To check why a price refresh is blocked, request both groups with `{"profile":1,"include_network_access":true,"include_proxy_settings":true}`. The saved `proxy_settings.mode.value` is `direct`, `automatic` (the default) or `manual`. Manual mode blocks Rufa price requests even when `pricing_allowed` is true. Fresh cached quotes remain usable. System and environment proxy checks still apply to refreshes in the other modes.

The four `*_present` flags indicate nonempty saved text. `auth_configured` means Pyfa stored both login and password strings, including a blank password. Pyfa ignores the pair in direct mode. Automatic mode uses it only if Pyfa detects a proxy. The read returns no endpoint or credentials and performs no detection or connection test. Apply edits in Pyfa and close it to persist them before reading again.

Send `{"profile":1,"include_damage_stats_options":true}` with your attached handle to read the saved **Apply Projected Items** and **Ignore Target Resists** switches. The `damage_stats_options` group gives each value and its source. Both default to checked if their key is absent. `files.graphSettings` gives the SHA-256 of the saved file, or null if it is absent. Use these choices in the [Damage Stats time-graph example](#compare-saved-damage-stats-choices).

Send `{"profile":1,"include_application_profile_options":true}` for Application Profile’s separate **Apply Projected Effects** and **Ignore Target Resists** switches. Both default to checked. You can request both graphs’ settings together. Each option reports its value and source, and both groups share the `files.graphSettings` hash.

Use `browse_saved_characters` to find committed pilots in an attached profile. Pass the returned `next_after_id` as `after_id` to continue by character ID. Duplicate saved names have separate IDs. Call `inspect_pyfa_character` with `profile` and `character_id`, or with `{"preset":"all_0"}` or `{"preset":"all_5"}` on its own. The returned `pilot` is ready to use as `base` for `import_skill_text` and as the `pilot` for a supported `evaluate_local_fits` candidate. Request up to 64 `skill_type_ids` for their English names, effective levels and provenance. Each requested skill includes `uncapped_level` with the saved or default level before Alpha clone caps, or the fixed preset level. A null `uncapped_level` counts as zero in the effective pilot. Set `include_skill_text` to true to copy the complete character in Pyfa editor format. The result applies recognized Alpha clone limits and reports stale skill IDs.

Find skills by the Character Editor’s English search text with `browse_catalog`, for example `{"view":"skills","text":"Operation Missile","limit":64}`. Both this query and `Miss*Oper` find Missile Launcher Operation (3319). Space-separated terms can appear in any order. `*` matches any sequence, while `%` and `_` are literal. Use nonempty text. Clearing the search in Pyfa returns to the grouped tree.

Pyfa takes the first 100 matches in skill group and type ID order, keeps published skills and sorts by English name. Use `next_offset` for another page within that set and narrow a broad query to see other matches. Pass up to 64 IDs per page to `inspect_pyfa_character`, for example `{"profile":1,"character_id":3,"skill_type_ids":[3319]}` with your attached profile and saved pilot ID. For an Omega pilot, `learned: false` means Not learned while `learned: true` with `level: 0` means Level 0. A preset reports its fixed level and `learned: null`. Inspect again after a saved edit to check committed levels. Pending desktop edits are outside this search.

Use `edit_saved_character_skills` to preview a local Omega or Alpha pilot's skill edits. For example, send `{"operation":"preview","profile":1,"character_id":3,"changes":[{"type_id":3319,"level":4}]}`. Use a saved character ID and send edits in the order Pyfa should apply them. `null` selects Not learned. The preview reports the resulting effective pilot and saved rows, including prerequisite training and dependent clearing when Strict Skill Levels is enabled. A numeric edit that already matches the effective level leaves the skill as it was, including a default level of zero or an unlearned skill that evaluates to zero. Once an edit takes effect, Pyfa also saves any missing learned defaults for the selected character. An existing row whose level changes and then returns to its starting value has `resaved: true` and receives a modification stamp.

To keep one proposed change, preview it again on its own. For example, after previewing Missile Launcher Operation IV and Light Missiles III together, use the single-skill request above to keep only Missile Launcher Operation IV. Check every affected row before committing. Light Missiles can require training in Missile Launcher Operation even when you omit that choice. To discard the entire preview, skip the commit.

For Alpha, `changes` shows stored levels and `pilot` applies the clone caps. With Afterburner V stored and III effective, sending `{"operation":"preview","profile":1,"character_id":3,"changes":[{"type_id":3450,"level":3}]}` preserves V. Asking for IV saves IV on commit. The pilot still uses III until you switch to Omega. Pyfa also compares prerequisites against effective levels, so training a skill can replace a higher stored prerequisite with the required level. Check the affected rows before saving.

To compare proposed pilots on a supported saved Kestrel, use `capture_fit` by fit ID. Read `revision.source.capture.pilot_id` and use that character for the previews. Export the capture with `export_fit` using `format: eft`, then import the text with `derive_fit` using `operation: import`. Check the imported rack and cargo against the capture. Use that local revision with each preview’s `pilot` in `evaluate_local_fits`. For a comparison with the saved settings after commit, capture the fit again and use `evaluate_fits` with `pilots: ["captured"]` on both revisions.

To save on Windows, use a managed offline attachment. Set `operation` to `commit` and add the attachment's `profile_generation`, the preview's `character_revision` as `expected_character_revision`, and a unique `operation_id`. Retry a successful commit with the same inputs and operation ID to recover its receipt and backup identity. Select a custom character without an account link or owner. [Managed offline setup](#saving-a-fit)

Use `edit_saved_character_roster` to create a local pilot, save a separate training branch or rename a pilot by ID. For example, preview `{"operation":"preview","profile":1,"edit":{"kind":"copy","source":{"character_id":3},"name":"Missile Training","changes":[{"type_id":3319,"level":4}]}}`. Compare the proposed pilot with the same local revision as in the skill preview above. The choices apply in order under the saved Strict Skill Levels preference. At least one raw skill level must remain pending for a training branch. If the final levels match the original, omit `changes` to make an ordinary copy. The copy has a new character ID, independent skill rows, no implants or account associations, and zero security status. Existing fits keep their pilot IDs.

Use `edit_saved_character_roster` to import one EVEMon character sheet. Supply the file’s XML text in the request. For example, this sheet trains Missile Launcher Operation II, Light Missiles III and Drones V, with a learned zero in Shield Operation.

```json
{"operation":"preview","profile":1,"edit":{"kind":"import_evemon","xml":"<SerializableCCPCharacter><name>Kestrel &amp; Co</name><securityStatus>4.25</securityStatus><skills><skill typeID=\"3319\" level=\"2\"/><skill typeID=\"3321\" level=\"3\"/><skill typeID=\"3436\" level=\"5\"/><skill typeID=\"3416\" level=\"0\"/></skills></SerializableCCPCharacter>"}}
```

Use a `SerializableCCPCharacter` or `SerializableUriCharacter` sheet with a name and numeric security status from −10 to 5. A `<plan>` file lists training goals and cannot be imported as a character. Keep the decoded XML within 192 KiB and 1,024 skill entries, and the complete request within 256 KiB.

Review the proposed `name`, `pilot` and `evemon_import`. Include integer `typeID` and `level` attributes on every skill. The highest valid level wins for repeated IDs. If the importing Pyfa session still holds duplicate skills, reopen the character before comparing damage with Rufa. Each skipped row gives its zero-based index and reason. Learned zeros appear in `learned_zero_type_ids`. Import leaves omitted skills unlearned. Each import creates a local Omega pilot with the suffix ` (EVEMon)`, even when a pilot already has that name. Commit the same edit and use the returned `character_id` with `inspect_pyfa_character` and `include_security_status=true`. To compare a supported saved Kestrel, assign that ID with `select_saved_fit_pilot`, recapture and compare with the original revision.

Use `{"kind":"create","name":"First Pilot"}` to start with every skill unlearned. An omitted create name defaults to `New Character`. A clean copy uses Pyfa's lowercase ` copy` suffix when the name is omitted. A training branch uses the English Save As suggestion, which ends in ` * Copy`. During Save As, Pyfa displays the source as `Name *`. You can enter its committed `Name` if no other pilot displays that name. The branch and source then share a saved name and keep distinct IDs. Supplied names are trimmed and limited to 128 UTF-8 bytes. All 0 and All 5 are reserved.

For a preset copy, use `"source":{"preset":"all_0"}` or `"source":{"preset":"all_5"}`. The lowest-ID saved preset supplies historical skill rows when present. When the reserved preset is absent, the copy uses the pinned skill catalog and the preset's fixed level. An unlinked Alpha pilot with a recognized clone can be copied at its effective capped levels. Use `{"kind":"rename","character_id":3,"name":"New Name"}` to rename a local Omega pilot.

Commit the same `edit` using the managed offline attachment's `profile_generation`, the preview's `roster_revision` as `expected_roster_revision`, and a unique `operation_id`. Retry an identical commit to retrieve the original character ID and protected backup receipt. Check `saved_character_state` before reusing the ID. `verified` means that the current saved record matches the original write, `changed` means the saved contents differ, and `missing` means the ID has no saved row. Use `inspect_pyfa_character` to read the current state. A rename to the selected pilot's current name returns `unchanged`.

For a saved All 5 copy with an empty `unresolved_skill_type_ids` list, call `inspect_pyfa_character` with `include_skill_text: true` for both the copy and the `all_5` preset. If all 513 skill lines match, use the preset's canonical `pilot` in `evaluate_local_fits` on a supported fit. This preserves every effective level while satisfying the evaluator's dense-override limits. Inspect the saved ID for raw skill provenance and use `unresolved_skill_type_ids` to identify historical rows outside the pinned catalog. Other dense pilots can require support for additional skill overrides.

Read the committed pilot’s security status with `include_security_status` in `inspect_pyfa_character`.

```json
{"profile":1,"character_id":3,"include_security_status":true}
```

`security_status.stored_value` preserves the full saved value, including SQL null. `effective_value` gives the number Pyfa uses for the two-decimal English `editor_display`. The `source` is `saved`, `null_default` for a saved null displayed as zero, or `preset` for All 0 or All 5. Profile-free presets have `source_state: "preset"` and no stored value. For a saved preset, `stored_value` can differ from the fixed `effective_value`. The `pilot` field contains the effective skill levels used for fit comparisons.

Use `import_saved_implant_sets` with an attached offline profile and English Pyfa clipboard text to preview an import. Review the per-block and per-line outcomes, then commit the same text with the returned `library_revision` as `expected_library_revision` and a unique `operation_id`. A partial result identifies rejected lines and includes a receipt for the persisted sets. Retry the same operation ID and request to recover its result. Imports accept up to 64 KiB, 128 lines and 32 set headers, with names up to 4,096 UTF-8 bytes.

Use `browse_saved_implant_sets` with an attached profile to find named implant sets. Pass a saved set ID to `inspect_saved_implant_set` to retrieve its committed implant links, including disabled implants. A returned cursor continues the page by saved ID. For the supported inline Kestrel shield repair comparison, copy each resolved row’s `type_id` and `active` values into `fit.implants`. Call `export_saved_implant_sets` for the complete pinned English clipboard text, up to 64 KiB. An unresolved implant link blocks the export and identifies the affected set and link.

On Windows, use `edit_saved_implant_set` to change a set by saved ID, including when names match. A preview uses `{"operation":"preview","profile":1,"edit":{"kind":"copy","set_id":1,"name":"Crystal Branch"}}`. The copy preserves each enabled or disabled state on independent physical rows. Use `{"kind":"rename","set_id":4,"name":"Repair Branch"}` to rename it. Names are trimmed, limited to 4,096 UTF-8 bytes and must be unused with exact case matching.

Preview `{"operation":"preview","profile":1,"edit":{"kind":"add_implant","set_id":1,"type_id":20121}}` to add an enabled catalog implant. Use the set ID selected for the edit. Any resident in the slot is replaced, even when it has the same type. The displaced physical ID appears only in `before`. The new `after` row has no physical ID in preview and an assigned `implant_id` after commit. Use `{"kind":"remove_implant","set_id":4,"implant_id":29}` to remove a physical row, using the ID from the committed result or `inspect_saved_implant_set`. Use `{"kind":"delete","set_id":4}` to delete the entire set and its physical rows. Its `after` snapshot retains the selected ID and name, with `deleted: true` and an empty implant list. All edits require at most ten links with readable types and enabled states, owned exclusively by the selected set. Copying and adding also require catalog implants in distinct slots 1 through 10.

To change the saved state of one implant, use its `implant_id` from `inspect_saved_implant_set`. For example, preview `{"operation":"preview","profile":1,"edit":{"kind":"set_active","set_id":1,"implant_id":3,"active":true}}`. Both snapshots keep the same physical ID. If the state already matches, the result is `unchanged`. No commit is needed and no backup or receipt is created. To compare the proposed state before saving, use the `type_id` and `active` values from `after.implants` in the inline Kestrel comparison. Applying a saved set to an empty fit enables each added implant.

Use a registered offline attachment to commit, passing the same edit and profile, `profile_generation` from `attach_profile`, `expected_library_revision` from preview and a new `operation_id`. A successful commit returns the snapshots and a protected backup receipt. An identical retry returns the original snapshots with `historical: true`. Inspect the library to read its current state.

Use `browse_combat_profiles` to find incoming damage patterns or target profiles. Supply an attached profile to read its custom entries, or omit the profile for built-ins. Use `export_combat_profiles` with an attached profile and the same library kind to copy its saved entries in Pyfa's clipboard format.

On Windows, preview a clipboard import with `import_combat_profiles` and an attached profile.

```json
{"operation":"preview","profile":1,"kind":"damage_patterns","text":"DamageProfile = Example,10,20,30,40"}
```

For kind `targets`, submit `TargetProfile` or `TargetResists` lines. Review the line outcomes and fitting values, then send the same profile, kind and text with `operation: "commit"`, `profile_generation` from the attachment's `access.profile_generation`, a unique `operation_id` and the preview's `library_revision` as `expected_library_revision`. Commit requires an operator-managed offline profile. New rows receive IDs in the commit response. Repeated fresh names can create multiple rows. Target import resets HP to unlimited, including when updating a saved target. Copy accepted `values` with no issue into `evaluate_fits` at `metrics.profiles`, or browse again for the final values after repeated updates to one ID.

A `partial` result identifies which lines Pyfa accepts and which lines were malformed, stopped the import, or followed that stop. When the commit writes rows, the receipt includes the backup identity and the operation ID. Retry the same request and operation ID to recover it. Imports accept up to 64 KiB, 128 lines and 4,096 UTF-8 bytes per name. The selected saved library can contain up to 4,096 rows, including up to 1,024 rows matching the imported names.

On Windows, use `edit_combat_profiles` to preview an edit to a saved damage pattern or target profile, or clear a saved library. Commit requires an operator-managed offline attachment.

```json
{"operation":"preview","profile":1,"kind":"targets","edit":{"action":"create","name":"Test Target"}}
```

`create` uses Pyfa's editor defaults. For `copy`, `rename`, `update` or `delete`, pass the saved `id` from `browse_combat_profiles` in `edit`. Supply a new name for a copy or rename. Pyfa's target copy gives the destination unlimited HP. Damage amounts round to whole numbers when Pyfa selects the copied or renamed row, with half values rounded to even. An `update` replaces the numerical fields. Supply `values.incoming_damage_weights` or `values.target`, with damage amounts and resistance fractions in EM, thermal, kinetic and explosive order. Blank target speed and radius have effective value zero, and blank signature and HP are unlimited. Pass `null` or omit a target field for its blank value. Choose an unused name in the selected library. Pyfa protects the saved Uniform damage pattern from rename, update and delete, and reserves Selected Ammo for its generated pattern.

To read a saved row without making a change, send `{"operation":"inspect","profile":1,"kind":"targets","id":1}` with its saved ID. `row.values` gives the effective fitting values. Targets include `row.stored_geometry`, which distinguishes stored null from zero and shows legacy markers. Supply its four fields with `resistances` in `edit.values.target` to keep the original stored geometry. The same raw fields appear in the preview, commit result and recovered receipt.

Review `before` and `after`, then submit the same edit with `operation: "commit"`, the attached `profile_generation`, a unique `operation_id` and `expected_library_revision` from the preview's `library_revision`. A committed create or copy reports the assigned ID. Retry the same commit to recover its receipt. Preview again if the selected row, destination name or deletion eligibility changes. A saved fit's selection blocks deletion and the error identifies a referencing fit. Compare a qualified fit with the `after.values` that the evaluator accepts, or capture the fit again to read the updated selection and values from the profile.

To preview **Delete All Damage Pattern Profiles** from Pyfa's Database preferences, use the following request. Use `"kind":"targets"` for **Delete All Target Profiles**.

```json
{"operation":"preview","profile":1,"kind":"damage_patterns","edit":{"action":"clear"}}
```

This action removes **every saved entry** of the selected kind, including saved Uniform, Selected Ammo and unnamed rows. Built-in choices remain available. Review `clear.remove` and the saved entries from `browse_combat_profiles` before committing. A saved fit selecting any affected row blocks the entire clear. Change the indicated fit selection first, then preview again. An empty library returns `unchanged`. Retry the original commit to recover its receipt and check `clear.current_rows` for later additions. A retry preserves those additions.

Use `browse_builtin_implant_sets` without a profile to get all built-in choices from Pyfa's Apply Implant Set menu. Call it with `{}` for all choices or filter by exact name.

```json
{"name":"Crystal"}
```

Each entry gives the set `name`, its `grade`, and its `type_ids` in application order. Genolution has a null grade. On the registered All 5 Kestrel, choose a High-grade, Mid-grade or Low-grade Crystal set. Register the implant-free fit with `derive_fit`.

```json
{"operation":"register","title":"Crystal Kestrel","fit":{"ship_type_id":602,"modules":[
  {"type_id":499,"charge_type_id":210},{"type_id":499,"charge_type_id":210},
  {"type_id":499,"charge_type_id":210},{"type_id":499,"charge_type_id":210},
  {"type_id":439},{"type_id":399},{"type_id":1195},{"type_id":377},
  {"type_id":12274},{"type_id":2046}
]}}
```

This example uses the Crystal entry with grade `High-grade`. In one `derive_fit` request, send an `add_implant` edit for each returned type ID in order. Use the workspace and base revision from registration.

```json
{"operation":"edit","workspace":1,"base":1,"edits":[
  {"edit":"add_implant","type_id":20121},{"edit":"add_implant","type_id":20157},
  {"edit":"add_implant","type_id":20158},{"edit":"add_implant","type_id":20159},
  {"edit":"add_implant","type_id":20160},{"edit":"add_implant","type_id":20161}
]}
```

Use the returned child and its parent in `evaluate_local_fits` with All 5. A newly added implant starts active. An exact match keeps its active state, and a different implant in the same slot is replaced. Repeat Apply on the fully populated fit to reuse that revision, or select the parent to restore its implant state.

```json
{"metrics":"shield_repair","candidates":[
  {"workspace":1,"revision":1,"pilot":{"default_skill_level":5,"skill_levels":{}}},
  {"workspace":1,"revision":2,"pilot":{"default_skill_level":5,"skill_levels":{}}}
]}
```

To change the grade of one Crystal, call `inspect_catalog_item` with its fitted type ID and pick a replacement from `variation_type_ids`. For example, use `{"edit":"set_implant_variation","main_type_id":20161,"type_id":33928}` on the child above to change High-grade Omega to Low-grade. The replacement keeps the old implant’s active state and moves to the end of the list. Choosing the same type leaves it in place. A disabled Omega stays disabled across a grade change. Use `toggle_implant_states` to enable it before comparing repair.

To see what a pilot must train for a workspace fit, pass its `workspace` and `revision` to `inspect_pyfa_character`. Use the revision from `capture_fit` to inspect a committed Kestrel (including Crystal and propulsion captures), Caracal or Vexor directly, or use the revision from a supported fork or edit. For example, compare the training required by a profile-free All 0 pilot using the IDs from your capture.

```json
{"preset":"all_0","fit_requirements":{"workspace":1,"revision":1,"export":"plain"}}
```

For an open tab, call `capture_live_fit` with the attached `profile` and `profile_generation`. Use its workspace and revision in the same request. Training uses the equipment and implant source at capture time. Choose the pilot separately with a preset or with `profile` and `character_id`. The latter reads the committed pilot each time and excludes temporary skill edits in Pyfa. To compare a switch from Character to Fit implants, capture again after the Implant pane refreshes and inspect both revisions with the same pilot.

Pyfa writes the fit's implants in their original order even when the pane sorts them by slot. If an older launcher omitted this order, Fit-source Crystal captures still support the item report and clipboard exports. For `plan_text` or `plan_xml`, update the launcher and recapture.

For a saved Caracal or Vexor, first call `capture_fit` with `combat_profiles` enabled, for example `{"profile":1,"fit_id":11,"combat_profiles":true}`. Use the returned handles in the training request above. A capture that requires the assigned All 5 pilot for evaluation can still show what another pilot needs to train. Stowed and deployed drones both count. Moving the same drones to cargo removes their training requirements.

For Character → Export Skills Needed, request `plan_text` for TXT or `plan_xml` for EVEMon XML. Save `fit_requirements.export.text` as UTF-8 with LF line endings and no byte order mark. For EMP, gzip those XML bytes. The plan uses the inspected pilot's display name and Pyfa's fitted item order, including the first occurrence of repeated equipment. TXT keeps prerequisite indentation. XML includes each skill and level pair once. The structured `items` list stays in type ID order.

```json
{"profile":1,"character_id":3,"fit_requirements":{"workspace":1,"revision":1,"export":"plan_xml"}}
```

The report lists fitted types with unmet skills, the pilot's effective levels and each unmet skill's prerequisites. Pyfa skips rigs and cargo when checking training. Choose `plain`, `super_condensed` or `evemon` for clipboard-compatible training text. For a capture using Character implants, the check reads up to 64 implant rows for the inspected saved pilot. It checks the first valid implant in each slot in saved ID order, including implants with disabled or unset active states. Profile-free presets have an empty implant list. With Fit implants, the check uses the revision's fit implant list. The saved character's raw implant rows appear in the response only when you request `include_implants`. Live projected targeting, captured projected modules and mutated items return `unsupported_training_fit`.

Use `evaluate_fits` to compare revisions with `all_0`, `all_5`, or both pilot presets. Each revision and pilot pair returns a result or an issue. Use the IDs from your own responses.

```json
{"workspace":1,"revisions":[1,2],"pilots":["all_0","all_5"]}
```

Call `release_workspace` with the workspace ID when you finish. Workspaces and revisions exist in memory for the server process. The preview supports eight workspaces and 32 revisions per workspace. Each import accepts up to eight inputs. EFT inputs allow 4,096 bytes and 32 lines each; XML inputs allow 4,096 UTF-8 bytes each. Each edit accepts up to eight edits, and each comparison accepts up to eight revisions. The server allows 16 comparisons, 32 pending evaluations, two evaluation workers and 64 cached results.

The default workspace comparison covers fitting resources and issues, missing skills, paper DPS and volley for the equipment and states reported by `describe_environment`. The top-level `settings` summarize the successful comparisons. `security` or `implant_source` reads `per_revision` when that field differs, and `factor_reload` is `null` when the batch includes successful comparisons with Factor Reload both on and off. Read `variants[].settings` for each successful variant in a mixed fitting batch.

For rack Heat, import this EFT using `derive_fit`.

```text
[Kestrel, Heat]
Light Missile Launcher I, Scourge Light Missile
Light Missile Launcher I, Scourge Light Missile
Light Missile Launcher I, Scourge Light Missile
```

Use `set_state` edits with `slot: "high"` and `state: "overheated"` to heat slots 0 and 1 on one child and slots 0 and 2 on another. Use the original active revision as the base of both edits. Compare the parent and both children with `evaluate_fits`.

```json
{"workspace":1,"revisions":[1,2,3],"pilots":["all_5"],"metrics":{"kind":"rack_heat"}}
```

Each result lists the three fitted launchers in physical slot order with their state and cycle in milliseconds. Active launchers return `heat: null`. Overheated launchers return the probability of heat damage as a fraction at 10 and 60 seconds from a cold start, plus estimated burnout cycles and elapsed seconds.

On the cargo-free three-launcher Kestrel EFT, use `inspect_catalog_item` to check the clicked launcher's variation family. Pass `{"edit":"set_module_variation","slot":"high","slot_index":0,"type_id":8089}` to `derive_fit` to replace the launcher in high slot 0 with an Arbalest Compact Light Missile Launcher. Compare the parent and child with `evaluate_local_fits` under All 5 for CPU, powergrid and damage. Use `evaluate_fits` with the fitted ammunition request below to check the charge and magazine in each physical slot.

To swap between a fitted launcher and a different carried launcher on the three-light-launcher Kestrel EFT, read the carried stack quantity and physical high slot from the parent revision. When high slot 1 fits a Light Missile Launcher I and the hold has two Arbalests, submit these edits together.

```json
{"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_cargo_quantity","type_id":8089,"quantity":1},{"edit":"add_cargo","type_id":499,"quantity":1},{"edit":"set_module_variation","slot":"high","slot_index":1,"type_id":8089}]}
```

Use quantity 0 when consuming a stack's final spare. For a copy from the hold, omit the quantity edit. The fitted slot keeps its magazine and state. Existing loose stacks keep their place and a new outgoing stack appends. For swapping a fitted Arbalest with a carried Light Missile Launcher I, exchange the two type IDs in the edits. Keep the parent for restoration. Compare both revisions under All 5 using `evaluate_local_fits` for resources and damage and `evaluate_fits` for physical magazines. The exchange fit supports loose Scourge, Inferno and spares of either launcher.

Moving a fitted Light Missile Launcher I onto a single loose 1MN Afterburner I (439) stows the launcher and its ammunition. Read its fitted magazine from the parent with the request below. To reproduce the new hold order, remove and re-add the Afterburner first, then add the outgoing launcher and any fitted charges to cargo and remove the high-slot module. Submit those edits in one batch. Compare both revisions with `fitted_ammunition` for the surviving magazines and `evaluate_local_fits` for resources and damage.

Use `metrics.kind: "fitted_ammunition"` with All 5 to compare launcher magazines on an EFT revision of the three-launcher Kestrel above or on the four-launcher capacitor example from `describe_environment` with an empty hold. Start with the three light launchers active and change their states independently with `set_state`. The three-launcher fit can carry Scourge Light Missile (210), Inferno Light Missile (211), spare Light Missile Launcher I (499), Caldari Navy or Guristas Scourge Light Missile (27361, 27353), and Arbalest Compact Light Missile Launcher (8089). Add these stacks with `add_cargo` and read their quantities from the revision's `cargo`. Use `set_charge` on a physical high slot to load ordinary Scourge or Inferno, or `unload_charge` to empty a launcher.

For an EFT Kestrel with an empty hold or only ordinary Scourge, Inferno, spare Light Missile Launcher I or 1MN Afterburner I in cargo, compare one to three Light Missile Launcher I in physical high slots 0–2. Each can be active, online, offline or overheated. Use `remove_module` on the selected slots and compare the parent and child. The four-position `high_slots` array uses `null` for empty slots and `magazine: null` for an installed, unloaded launcher.

To inspect Item Stats and its Affected by page, use the following request on an All 5 Kestrel EFT with an empty hold and only one to three active Light Missile Launcher I in high slots 0–2. Compare a parent and its charge edit.

```json
{"workspace":1,"revisions":[1,2],"pilots":["all_5"],"metrics":{"kind":"fitted_ammunition","include_modifiers":true}}
```

Read `modified_attributes` on each launcher and on its magazine, when loaded. Join `attribute_id` to `inspect_catalog_item` with `include_attributes: true` for that item. Look up each `skill_type_id` with the same tool. To reproduce Pyfa’s tree labels, use the launcher’s display names where available, falling back to internal names even for the charge. Group by skill or attribute and multiply the base value by the listed multipliers to check the fitted value. For example, Missile Launcher Operation and Rapid Launch take a 16,000 ms cycle to 12,240 ms. Unloading the launcher removes its magazine while preserving that cycle.

For an ordinary State click on an active selected launcher, set the selected launchers online in one `derive_fit` edit. For example, send `{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_state","slot":"high","slot_index":0,"state":"online"},{"edit":"set_state","slot":"high","slot_index":2,"state":"online"}]}` for slots 0 and 2. Skip empty slots. Clicking outside the selection changes only the clicked launcher. On a mixed rack the clicked launcher determines the target state. Ctrl or middle click takes the selected launchers offline. Use `fitted_ammunition` to check that the rounds stayed loaded and `evaluate_local_fits` to compare damage.

```json
{"workspace":1,"revisions":[1,2],"pilots":["all_5"],"metrics":{"kind":"fitted_ammunition"}}
```

For fitted ammunition on a committed Kestrel, attach the profile, find the fit with `browse_saved_fits`, and call `capture_fit` with `combat_profiles: true`. Use Pyfa's built-in All 5, high security, fit implants, default combat profiles, Factor Reload off and global overrides off. Keep the hold empty and fit one to three active Light Missile Launcher I in any of the four high slots (0–3). Each can hold Scourge Light Missile, Inferno Light Missile or no charge. Overheating requires three Scourge launchers in slots 0–2. If the last two Ammo cells are blank, check `high_slots[3]`. A null slot is empty. A launcher with `magazine: null` is unloaded.

```json
{"workspace":1,"revisions":[1],"pilots":["captured"],"metrics":{"kind":"fitted_ammunition"}}
```

To preview a change, use `derive_fit` with the captured workspace and base revision. For example, on a Kestrel loaded with Scourge in high slot 0 and Inferno in slot 1, exchange the two charges and compare the physical magazines. Replace the example IDs with those returned by capture and edit.

```json
{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_charge","slot":"high","slot_index":0,"charge_type_id":211},{"edit":"set_charge","slot":"high","slot_index":1,"charge_type_id":210}]}
```

```json
{"workspace":1,"revisions":[1,2],"pilots":["captured"],"metrics":{"kind":"fitted_ammunition"}}
```

The edit keeps the captured pilot and leaves the Pyfa profile unchanged. You can also unload, move or remove a launcher within the same limits. After a Pyfa save, capture again in the original workspace to compare the committed revision with the preview.

For a Caracal, start with `derive_fit` and `{"operation":"create","title":"Rocket Caracal","ship_type_id":621}`. Fit up to five Rocket Launcher I (10629) in any physical high slots, including a bare hull with no launchers. Use `set_charge` to load Mjolnir Rocket (2512), or leave a launcher unloaded. The workspace can carry Mjolnir Rocket or Caldari Navy Mjolnir Rocket (27321). Compare active, online or offline launchers with the same All 5 request.

To replace a carried stack with a Cargo variation, use `inspect_catalog_item` and its `variation_type_ids`. For example, submit `{"edit":"set_cargo_quantity","type_id":210,"quantity":0}` followed by `{"edit":"add_cargo","type_id":27361,"quantity":3}` in one `derive_fit` batch to exchange three Scourge Light Missiles for the Navy variant. Repeat for selected stacks in the clicked stack’s family, in displayed Cargo row order. Skip the chosen target if already selected. An existing target gains the transferred quantity and keeps its place among the surviving stacks. Retain the parent to compare the original hold and magazines.

To compare fitted resource use and paper damage, pass the constructed revisions to `evaluate_local_fits` with `pilot: {"default_skill_level":5,"skill_levels":{}}` on each candidate. Omit `metrics` and keep Factor Reload off. Inline candidates can omit all slot indices for a compact rack or specify `slot_index` on every launcher for a sparse rack. The same comparison works on a Rifter (587) with up to three Rocket Launcher I and optional Mjolnir Rocket cargo. A compact inline Caracal with six launchers returns the fitted modules and overage diagnostics with or without loaded charges. Read `metrics.modules` to confirm the physical slot of the edit. Subtract the offline candidate’s used powergrid and CPU from the active or online candidate’s totals to recover that launcher’s fitted demand when the other slots are unchanged.

For a committed Caracal with Rocket Launcher I and ordinary Mjolnir Rocket cargo, attach the profile and use `capture_fit` with `combat_profiles: true`. Pass the captured revision and `pilots: ["captured"]` to the fitted ammunition comparison. The saved fit uses Pyfa's built-in All 5, default combat profiles, Factor Reload off and global overrides off. It can use high security with fit implants or Pyfa's new-fit defaults with null security and empty character implants. After a stock save, recapture to compare the new state with the original snapshot.

Select the Caracal in managed Pyfa. Check `access.live_caracal_ammunition_capture` in `attach_profile`. For Pyfa's new-fit defaults also check `access.live_caracal_defaults`. Call `capture_live_fit` with the returned profile and generation. Keep Pyfa’s Ammo, Base Name and State columns visible. Use `pilots: ["captured"]` and `metrics.kind: "fitted_ammunition"` with the returned revision. From a saved or live capture, use `derive_fit` with `set_charge`, `unload_charge`, `set_state` or `move_module` on the physical high rack to compare workspace children. These edits leave the Pyfa fit and the parent revision intact.

For a saved or live Caracal, call `evaluate_fits` with `pilots: ["captured"]` and omit `metrics` to compare resource use and paper damage. With new-fit defaults this comparison needs at least one Rocket Launcher I. Use `fitted_ammunition` to check an empty rack. For mixed settings, read each revision's `source.capture.settings`.

`high_slots` lists four physical positions for Kestrel and five for Caracal, starting at slot 0. An empty slot is `null`. An unloaded launcher has `magazine: null`. A loaded magazine reports `charge_type_id`, `magazine_charges`, and `magazine_shots` for a full load. Use `inspect_catalog_item` for the charge's name.

To read the same Kestrel from Pyfa, attach its profile and find the saved fit with `browse_saved_fits`. Use `capture_fit` with `combat_profiles: true`, then evaluate its returned revision with the captured pilot. The committed fit uses Pyfa's built-in All 5 pilot, high security, fit implant source, default combat profiles, Factor Reload off and global overrides off.

```json
{"workspace":1,"revisions":[1],"pilots":["captured"],"metrics":{"kind":"rack_heat"}}
```

For an ordinary saved Kestrel with Factor Reload enabled in Pyfa, capture it without `combat_profiles` and set `pilots` to `["captured"]` in `evaluate_fits`. Omit `metrics` to see fitting, paper DPS with reload time included, and the initial volley.

The capacitor preview uses `evaluate_fits` with `metrics.kind` set to `capacitor`. Call `describe_environment` for its example fit, settings and limits. The scoped fit uses All 0 or All 5, with the afterburner and shield booster each active or online. An optional trace specifies the starting capacitor in GJ and an inclusive end time in seconds, up to 600 seconds. The summary gives a stable equilibrium fraction or a depletion time. The trace returns ordered post-activation `[seconds, GJ]` event pairs through the end time. It does not interpolate or add a sample at an arbitrary end time.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"capacitor","trace":{"starting_cap_gj":200,"through_s":60}}}
```

For the other qualified capacitor schedules, register a typed fit from `describe_environment.capacitor.schedule_fits` with `derive_fit`. Use the returned revision with `metrics.kind: capacitor`. These schedules cover:

- An All 5 Kestrel with Warp Core Stabilizer I.
- An All 0 or All 5 Merlin with 125mm Railgun I and Iron Charge S. Set `metrics.factor_reload` to true or false.
- An All 5 Kestrel with Small Shield Booster I, a projected Small Energy Neutralizer I followed by a projected Small Remote Capacitor Transmitter I, both active at 0 metres.
- An All 5 Vedmak with Heavy Entropic Disintegrator I and Tetryon Exotic Plasma M. Use the fit-wide spool settings and local override described under [Vedmak Spoolup Cycles](#vedmak-spoolup-cycles). Vedmak traces end at or before 120 seconds.
- An unfitted All 5 Raven with a projected Bomb Launcher I and Void Bomb at exactly 30,000 metres.

The projected modules and order are part of the request. Other equipment, projection ranges and spool settings are outside the qualified schedules. For example, use the registered one-booster Kestrel revision for simultaneous effects:

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"capacitor","trace":{"starting_cap_gj":300,"through_s":60},"projected_modules":[{"type_id":533,"range_m":0},{"type_id":529,"range_m":0}]}}
```

Use `metrics.kind: profiles` to compare HP, resonance, effective HP and paper damage after target resistances for the qualified Kestrel scope. Supply incoming damage weights in EM, thermal, kinetic and explosive order and target resistance fractions in the same order. Omitted values inherit captured profiles when available, then use Pyfa defaults. Capture saved profiles with `capture_fit` and `combat_profiles: true`. If Pyfa uses a global incoming pattern, supply its weights explicitly.

To compare the capacitor example Kestrel against incoming ammunition, search `browse_catalog` with `view` set to `market`. Pass the selected type ID to `inspect_catalog_item` with `include_damage_weights: true`. Inferno Light Missile (211) gives `[0,83,0,0]` and EMP S (185) gives `[9,0,1,2]`. Pass the array as `metrics.profiles.incoming_damage_weights` for that comparison. Use a separate call with omitted weights for the default Uniform control. An item without any damage attributes omits `damage_weights`. Catalog amounts preserve negative values. The comparison accepts finite nonnegative weights.

Set `include_ship_geometry` to `true` inside `metrics` to read the fitted ship's maximum speed in m/s, radius and signature radius in metres alongside paper DPS, volley and layer HP. Damage Stats uses the sum of the three raw HP layers for a fitted target. Geometry covers All 0 and All 5 on the capacitor example, a bare Kestrel, or a Kestrel with one Light Missile Launcher I or one Small Shield Extender I. Use Scourge Light Missile or unload the launchers. Use captured fits with the ordinary Profiles comparison. For saved target profiles, `browse_combat_profiles` reports stored geometry and HP. Null signature or HP means unlimited. An explicit zero remains zero.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"profiles","profiles":{"incoming_damage_weights":[1,0,0,0],"target":{"resistances":[0.5,0,0,0]}}}}
```

Use `metrics.kind: graph` for the qualified Kestrel charge graphs. The six series are `shield_amount_hp`, `shield_amount_ehp`, `shield_recharge_hp_per_s`, `shield_recharge_ehp_per_s`, `capacitor_amount_gj` and `capacitor_recharge_gj_per_s`. Supply 1–201 strictly increasing percentages from 0 to 100. Set `graph.x_axis` to `amount` to return those positions in HP, EHP or GJ. The default x-axis unit is percent. Incoming damage weights affect the EHP series. See `describe_environment.graphs` for scope and limits.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"graph","graph":{"series":"capacitor_recharge_gj_per_s","samples_pct":[0,25,100]}}}
```

To recover the Cap Recharger I **Capacitor Usage** cell on the example All 5 Kestrel, set the module in `med` slot 2 offline with `derive_fit`. Compare the original and child in one `evaluate_fits` request with the default percentage axis and `samples_pct` set to `[25]`. Subtract the child's peak GJ/s from the original's peak GJ/s.

For a passive time graph, set `x_axis` to `time`. Supply `starting_pct` from 0 to 100 and 1–201 strictly increasing `samples_s` from 0 to 3,600 seconds. The same six series are available. Capacitor time graphs show passive recharge without simulation events. The result reports the starting percentage, axis units and ordered points.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"graph","graph":{"series":"shield_recharge_ehp_per_s","x_axis":"time","starting_pct":0,"samples_s":[0,150,300]}}}
```

To include capacitor simulation events, select `capacitor_amount_gj` by time and set `simulated` to true. Starting charge defaults to 100%. Supply marker times, a plot range, or both, from 0 to 3,600 seconds. The plot includes both sides of each event jump and ends at the final event. Markers at or after that event return null. This workflow uses the qualified Kestrel with reload off.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"graph","graph":{"series":"capacitor_amount_gj","x_axis":"time","simulated":true,"samples_s":[0,1.5,2,40],"plot_range_s":[0,60]}}}
```

The qualified Kestrel Mobility graph reports speed, distance, momentum, bump speed or bump distance against time. Supply 1–201 strictly increasing seconds from 0 to 3,600. Distances are in metres, speeds in metres per second, and momentum in kg*m/s. Bump targets default to 1,300,000,000 kg and inertia 0.015; the request can supply target mass for bump series and target inertia for bump distance.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"mobility_graph","mobility_graph":{"series":"speed","samples_s":[0,15,30]}}}
```

The qualified Kestrel Warp Time graph reports seconds against distance. Supply up to 201 ordered marker distances in metres, a plot range, or both. The plot uses 500 intervals and clips its bounds to the fit's maximum warp range; equal clipped endpoints give one point. Marker coordinates retain the requested metres. Calculations normalize distance through Pyfa's kilometres.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"warp_graph","warp_graph":{"distances_m":[0,150000],"plot_range_m":[0,7479893535000]}}}
```

For ECM Burst + Scanres Damps markers, use the example Kestrel with All 0 or All 5. Its afterburner and shield booster may be active or online. Fit up to two Remote Sensor Dampener II modules with Scan Resolution Dampening Script in medium slots 2 and 3. They may be active or online. The fit has no drones or incoming projections. The calculation assumes a successful ECM burst every 30 seconds. Defaults are one second of damage uptime adjustment, three cycles, 200 enemy DPS and 700 mm scan resolution.

Choose `lock_time_by_scan_resolution`, `lock_uptime_by_scan_resolution`, `damage_by_scan_resolution` or `damage_by_enemy_dps`. Supply 1–201 strictly increasing samples from 1 to 1,000 mm for scan-resolution series or 1 to 600 HP/s for enemy DPS. Results give the source signature, effective HP, weapon DPS and ordered points in the reported units.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"ecm_burst_graph","ecm_burst_graph":{"series":"lock_time_by_scan_resolution","samples":[100,700,1000]}}}
```

To use the ECM controls in this example, register the example Kestrel with one active scan-resolution dampener in medium slot 2.

```json
{"operation":"register","title":"Kestrel scan damp","fit":{"ship_type_id":602,"modules":[{"type_id":499,"charge_type_id":210},{"type_id":499,"charge_type_id":210},{"type_id":499,"charge_type_id":210},{"type_id":499,"charge_type_id":210},{"type_id":439},{"type_id":399},{"type_id":1969,"charge_type_id":29013,"slot_index":2,"state":"active"},{"type_id":377},{"type_id":12274},{"type_id":2046}]}}
```

Use the returned revision with the ECM graph. `apply_damps` defaults to true. Enemy DPS is 1–600, scan resolution is 1–1,000 mm, uptime adjustment is 0–30 seconds and the cycle limit is 1–64.

Read `source_scan_resolution_multiplier` for the fitted Damp ScanRes column. Pyfa rounds the factor to seven significant digits, leaves the cell blank at 1 and otherwise displays `100 × (factor − 1)` percent to three significant digits. On the All 5 example the factor is 0.6175 and the cell reads `-38.2%`. Set `apply_damps` to false to keep this value and use `effective_scan_resolution_multiplier` of 1 for the curve.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"ecm_burst_graph","ecm_burst_graph":{"series":"damage_by_scan_resolution","samples":[100,700,1000],"apply_damps":true,"enemy_dps":450,"uptime_adjustment_s":5,"max_cycles":7}}}
```

For an Electronic Warfare Stats range graph, use `derive_fit` to register a Kestrel with one or two matching modules in active or online states, All 0 or All 5, and no other equipment or incoming projections. Select `web` with Stasis Webifier II (527), `neutralizer` with Medium Energy Neutralizer II (12267), or `lock_range_damp` with Remote Sensor Dampener II (1969) and Targeting Range Dampening Script (29015). You can also select `ecm_strength` with Radar ECM II (2575), `tracking_disruptor_optimal` with Tracking Disruptor II (2109) and Optimal Range Disruption Script (29005), `guidance_disruptor_range` with Guidance Disruptor II (37546) and Missile Range Disruption Script (40334), or `target_painter_strength` with Target Painter II (19806). Supply 1–201 strictly increasing distances through 400,000 metres for range dampening, 500,000 metres for target painting or 300,000 metres for the other series, a target resistance fraction from 0 to 1 and the lock-range option. The result gives source lock range and ordered distance and strength pairs. Neutralization is in GJ/s, ECM in strength, and the remaining strengths in percent.

```json
{"operation":"register","title":"Web source","fit":{"ship_type_id":602,"modules":[{"type_id":527,"state":"active"},{"type_id":527,"state":"active"}]}}
```

Use the returned workspace and revision IDs for the graph.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"ewar_graph","ewar_graph":{"series":"web","ranges_m":[0,10000,30000],"target_resistance":0.25,"ignore_lock_range":false}}}
```

For the qualified Kestrel, compare lock time against target signature radius. Supply 1–201 strictly increasing finite signatures of at least 1 metre. The result gives scan resolution and ordered signature and lock-time pairs in metres and seconds. The afterburner and shield booster may each be active or online; use All 0 or All 5.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"lock_graph","lock_graph":{"signatures_m":[1,25,500]}}}
```

For the qualified All 5 Kestrel, `missile_graph` reports applied DPS and volley against the small or large target described by `describe_environment.graphs`. Supply target resistance fractions in EM, thermal, kinetic and explosive order. Capture a supported saved Kestrel with `combat_profiles: true` to inherit its physical target and resistance values independently. Explicit target or resistance values replace the corresponding captured values.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"missile_graph","missile_graph":{"target":{"radius_m":25,"signature_m":38,"speed_m_per_s":350,"angle_deg":90},"target_resistances":[0,0,0.5,0],"ranges_m":[0,25000],"ignore_lock_range":false}}}
```

For a saved target, capture a supported hisec Kestrel that uses fit implants and has no incoming projections. Include its combat profiles. Use the returned workspace and revision IDs in the next request. The `captured` pilot must be equivalent to All 5 for the missile graph.

```json
{"profile":1,"fit_id":1,"combat_profiles":true}
```

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"missile_graph","missile_graph":{"ranges_m":[0,25000],"ignore_lock_range":false}}}
```

For `application_profile`, read `application_profile_options.ignore_target_resists.value`. If checked, use `[0,0,0,0]` for `target_resistances`. Otherwise pass the supported target’s resistance fractions in EM, thermal, kinetic and explosive order. Compare `ammo` even when DPS is equal. The example Kestrel has no projected effects, so the saved `apply_projected_effects` switch leaves its result unchanged.

The Application Profile reports the best ammunition by distance for the original Kestrel with All 5. The T1, Navy and All tiers use the two documented targets and resistance patterns. Omit `series` or set it to `dps` for HP/s; set it to `volley` for HP per four-launcher volley. Marker and plot-segment values use the selected series. An EFT fit with four Light Missile Launcher II modules supports the large target, zero resistance and All tier. It reports winning ammunition for each marker, ammunition changes and separate plot segments; the crossover transition volley is per launcher. The single-segment T1 slice reports its winner in `ammo`. Use `describe_environment` for the exact scope.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"application_profile","application_profile":{"tier":"t1","series":"volley","target":{"radius_m":25,"signature_m":38,"speed_m_per_s":350,"angle_deg":90},"target_resistances":[0,0,0,0],"distances_m":[0,10000],"include_plot":true}}}
```

For the T2 crossover, import the full example Kestrel as EFT with four Light Missile Launcher II modules and Scourge Light Missile. Use that returned revision with the large target and All tier.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"application_profile","application_profile":{"tier":"all","target":{"radius_m":250,"signature_m":400,"speed_m_per_s":60,"angle_deg":90},"target_resistances":[0,0,0,0],"distances_m":[0,42150,100000],"include_plot":true}}}
```

To compare missile application as a target changes speed or signature, first import the qualified noncaptured Kestrel with no projections.

```json
{"operation":"import","format":"eft","inputs":["[Kestrel, Four missiles with active tank]\n\nBallistic Control System I\nDamage Control I\n\n1MN Afterburner I\nSmall Shield Booster I\nCap Recharger I\nSmall Shield Extender I\n\nLight Missile Launcher I, Scourge Light Missile\nLight Missile Launcher I, Scourge Light Missile\nLight Missile Launcher I, Scourge Light Missile\nLight Missile Launcher I, Scourge Light Missile\n"]}
```

Use its returned workspace and revision with All 5 and either target from `describe_environment.graphs`.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"missile_target_graph","missile_target_graph":{"target":{"radius_m":25,"signature_m":38,"speed_m_per_s":350,"angle_deg":90},"axis":"speed_m_per_s","series":"dps","samples":[0,350,700],"plot_range":[0,1000]}}}
```

`axis` also accepts `speed_percent`, `signature_m` and `signature_percent`. `series` accepts `dps`, `volley` or `damage`. Samples are markers and `plot_range` is optional. Omit `distance_m` to bypass distance cutoffs. Omit `time_s` for target-applied DPS or volley. DPS without a time excludes magazine reload time. Total damage requires a time. A signature sweep holds speed at 100% unless `target_speed_percent` is supplied. Use `missile_time_graph` to compare damage over time at a fixed distance.

The missile time graph uses the example Kestrel to show damage, volley and DPS through 2,500 seconds. Supply up to 201 marker times, a plot range, or both. The graph includes magazine reload. For a registered fit, add a web by replacing Cap Recharger I in medium slot 2 with one active Stasis Webifier II. `apply_projected` defaults to true and applies the web at `distance_m`. An omitted distance uses full web effect.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"missile_time_graph","missile_time_graph":{"series":"damage","target":{"radius_m":25,"signature_m":38,"speed_m_per_s":350,"angle_deg":90},"target_resistances":[0,0,0,0],"distance_m":10000,"ignore_lock_range":false,"apply_projected":true,"samples_s":[0,80,455],"plot_range_s":[0,480]}}}
```

For a saved Kestrel without a web, capture the same high-security fit as for `missile_graph` with `combat_profiles: true`, fit implants, Factor Reload off and no incoming projections. Keep the revision and use `all_5` or an equivalent `captured` pilot. Copy `profiles.target` and `profiles.target_resistances` from the range result into `missile_time_graph`. Both fields are required even for a saved target.

For an Ishtar drone application graph, register an All 5 Ishtar (12005) with one online Drone Damage Amplifier II (4405) in low slot 0 and a stack of five Ogre II (2446). Set `active_quantity` from zero through five and request `target_damage_graph` for either supported target in `describe_environment`. The result includes paper and applied DPS at the requested distances, plus the 75 km lock and 85 km drone control ranges. Omitting `drone_options` uses Auto and enforces both range limits, so applied DPS is zero beyond 75 km.

To reproduce saved Damage Stats choices, send `{"profile":1,"include_drone_graph_options":true}` to `inspect_pyfa_preferences` with your attached profile handle. Copy each `drone_graph_options` field’s `value` into `drone_options`. Supply all three together. Pyfa defaults to `auto` with lock range ignored and drone control range enforced. At 75,001 m this still gives damage. At 85,001 m it gives zero unless both limits are ignored.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"target_damage_graph","target_damage_graph":{"target":{"radius_m":25,"signature_m":38,"speed_m_per_s":350,"angle_deg":90},"distances_m":[1000,5000,75000,75001,85000,85001],"drone_options":{"mode":"auto","ignore_lock_range":true,"ignore_drone_control_range":false}}}}
```

Check `requested_metrics.target_damage_graph.drone_options` for the explicit choices. The returned lock and control ranges are the fitted distances even when ignored. The graph uses no incoming projections or target resistances.

For the Ishtar, set `speed_m_per_s` from 0 through 10,000 on either target. With `active_quantity: 5` and the small target above, try 2062.5 and 2063. At 5 km, Auto follows the target at the drones’ fitted speed of 2,062.5 m/s and deals 581.23 DPS. At 2,063 m/s it keeps the drones at the Ishtar and deals less than 0.000001 DPS. Choose `stick_to_target` to force pursuit or `stick_to_attacker` to use tracking and falloff from the Ishtar.

Both Ishtar graph angles accept −180° through 180° relative to the line from ship to target. The target speed is in m/s. The optional `attacker` takes a percentage of the Ishtar’s fitted maximum speed. Omitting it keeps the Ishtar moving at 120 m/s at 25°. To reproduce Pyfa’s initial stationary attacker, supply `{"speed_percent":0,"angle_deg":90}`. Other ships retain their original targets at 90° and omit both `attacker` and `drone_options`.

Try half speed against the fast large target. Check that `metrics.attacker_speed_m_per_s` is 109.375. With five drones, changing only the attacker’s angle from 90° to −90° reduces 5 km DPS from 346.78 to 320.96.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"target_damage_graph","target_damage_graph":{"target":{"radius_m":250,"signature_m":400,"speed_m_per_s":3000,"angle_deg":90},"attacker":{"speed_percent":50,"angle_deg":90},"distances_m":[5000]}}}
```

The same graph accepts a registered All 5 Stormbringer (54732) with one active Medium Vorton Projector I (54745) in high slot 0 loaded with GalvaSurge Condenser Pack M (54773). Compare both recorded targets. `weapon_range_m` is 44,550 m, the inclusive cutoff for this fit. The Vorton readout covers damage applied to the selected target.

For an All 5 Vedmak, the distance markers match Pyfa Damage Stats with the Time input blank and a full-spool fitting default. The turret uses the revision's stored [Spoolup Cycles](#vedmak-spoolup-cycles) for paper and applied DPS. Reset the selection with `cycles: null` to return to full spool. Supply the parent, two-cycle child and Reset revision IDs together to compare their markers.

```json
{"workspace":1,"revisions":[1,2,3],"pilots":["all_5"],"metrics":{"kind":"target_damage_graph","target_damage_graph":{"target":{"radius_m":25,"signature_m":38,"speed_m_per_s":350,"angle_deg":90},"distances_m":[10000,18648.4375,18649.6875]}}}
```

For Vedmak spool time markers, register the Vedmak fit from `describe_environment.capacitor.schedule_fits`. Use All 5, an active Heavy Entropic Disintegrator I with Tetryon Exotic Plasma M, and no spool override. The qualified stationary target has a 100 m radius and 400 m signature at 10,000 m. Use zero resistance and ignore lock range. The graph starts at zero spool, includes the initial volley and returns markers through 600 seconds.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"spool_time_graph","spool_time_graph":{"series":"dps","samples_s":[0,80,600],"target":{"radius_m":100,"signature_m":400,"speed_m_per_s":0,"angle_deg":0},"distance_m":10000,"target_resistances":[0,0,0,0],"ignore_lock_range":true}}}
```

### Compare saved Damage Stats choices

Use `inspect_pyfa_preferences` with your attached profile handle.

```json
{"profile":1,"include_damage_stats_options":true}
```

Use `derive_fit` to register the Kestrel with four Scourge Light Missile launchers and an active Stasis Webifier II.

```json
{"operation":"register","title":"Missile Kestrel with web","fit":{"ship_type_id":602,"modules":[{"type_id":499,"charge_type_id":210},{"type_id":499,"charge_type_id":210},{"type_id":499,"charge_type_id":210},{"type_id":499,"charge_type_id":210},{"type_id":439},{"type_id":399},{"type_id":527,"state":"active"},{"type_id":377},{"type_id":12274},{"type_id":2046}]}}
```

Call `evaluate_fits` with the returned workspace and revision ID. Use `damage_stats_options.apply_projected_items.value` for `apply_projected`. Use the small target's resistance profile `[0.6,0.1,0.5,0.9]` in EM, thermal, kinetic and explosive order when `damage_stats_options.ignore_target_resists.value` is false. Use `[0,0,0,0]` when it is true. This request applies the web and the target's resistances at 10 km.

```json
{"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"missile_time_graph","missile_time_graph":{"series":"dps","target":{"radius_m":25,"signature_m":38,"speed_m_per_s":350,"angle_deg":90},"target_resistances":[0.6,0.1,0.5,0.9],"distance_m":10000,"ignore_lock_range":true,"apply_projected":true,"samples_s":[80],"plot_range_s":[0,480]}}}
```

Repeat with zero resistances and with `apply_projected` set to false to compare the four combinations on the same revision. Read `variants[0].metrics.markers` for DPS at 80 seconds and `variants[0].metrics.plot` for the curve.

## Fleet comparisons

### Remote Reps on one fit

Use `evaluate_local_fits` with `outgoing_repairs` for the rates before range and recipient effects. This All 5 Zarmazd has one Heavy Mutadaptive Remote Armor Repairer I. Half spool selects eight cycles.

```json
{"metrics":"outgoing_repairs","spool":{"kind":"spool_scale","amount":0.5},"candidates":[{"fit":{"ship_type_id":49713,"modules":[{"type_id":49770}]},"pilot":{"default_skill_level":5,"skill_levels":{}}}]}
```

Read `metrics.remote_outgoing_per_s` for capacitor in GJ/s and shield, armor and hull in HP/s. The Zarmazd also reports `armor_spool` with the selected and effective cycles and the two tooltip rates. For a registered Zarmazd, use `set_module_spool_cycles` on high slot 0 with 0 through 15 cycles or `null` to restore the fit-wide setting. Reuse the parent revision to undo the change.

For an All 5 Basilisk (11985) with one Large Ancillary Remote Shield Booster (41482), compare the loaded (31998) and empty magazine with `factor_reload` off and on. Only the loaded booster needs reload time. See `describe_environment.local_fitting` for the other source fits.

### Directed fleet effects

Call `describe_environment` and use the qualified fits in `fleet.example_fits`. Register each fit with `derive_fit`. Omit `workspace` for the first fit and use the returned workspace ID for the others. Use the returned revision IDs in the fleet request.

Set `operation` to `register` and supply the example's `title` and full `fit`. A fleet has up to six named ships, eight links and four swaps. Use `all_0` or `all_5` for each pilot, including the Vulture. Qualified links use Basilisk shield repair and capacitor transfer to Kestrels or other Basilisks, and Vulture command boosts. Shield repair and capacitor transfer range is in metres from 0 to 300,000. A Vulture with active bursts also boosts itself.

```json
{"workspace":1,"fleet":{"ships":[{"id":"combat","revision":1,"pilot":"all_5"},{"id":"logistics","revision":2,"pilot":"all_5"}],"links":[{"kind":"shield_repair","source":"logistics","recipient":"combat","active":true,"range_m":0}],"swaps":[{"ship_id":"logistics","revision":3}]}}
```

The result gives per-ship HP, resonance, paper DPS and incoming and outgoing remote effects. The first variant uses the base scenario. Each subsequent variant applies one swap independently to that base. A failed variant reports its cause and other variants can complete. See `describe_environment.fleet` for the current fit scope and limits.

For an All 5 Zarmazd (49713), register a single active Heavy Mutadaptive Remote Armor Repairer I (49770). Set the module's `spool` to `{"kind":"spool_scale","amount":0}` for pre-spool or use amount `1` for full spool. Pair it with the fitted All 5 Kestrel example. Use one `armor_repair` link at 7,500 m. Read armor HP/s in each source ship's `remote_outgoing_per_s.armor` and the recipient's `remote_incoming_per_s.armor`.

To project the same fit twice, use a single link with `amount` set to the total number of Zarmazds. With full spool the Kestrel receives about 652.987 HP/s after diminishing returns. Each source still shows 326.667 HP/s.

```json
{"workspace":1,"fleet":{"ships":[{"id":"source","revision":1,"pilot":"all_5"},{"id":"target","revision":2,"pilot":"all_5"}],"links":[{"kind":"armor_repair","source":"source","recipient":"target","range_m":7500,"active":true,"amount":2}]}}
```

Omitting `amount` projects one ship. Set `active` to `false` to keep the count but disable assistance. Set `amount` to zero to compare removal. Rufa echoes your links and reports removals and counts capped at 20 in `projection_adjustments`, indexed from zero. These comparisons leave the revisions and Pyfa profile unchanged.

For hull repair, register a Kestrel (602) with one Small Remote Hull Repairer I (27932) in its high slot and no other equipment. Set the repairer `active` or `online`, and pair it with the fitted Kestrel example. Use `all_5` for both ships and one active `hull_repair` link at 5,000 or 12,000 m. Read HP/s from the source's `remote_outgoing_per_s.hull` and the recipient's `remote_incoming_per_s.hull`. Omit the link to compare the unlinked fleet.

```json
{"workspace":1,"fleet":{"ships":[{"id":"source","revision":1,"pilot":"all_5"},{"id":"recipient","revision":2,"pilot":"all_5"}],"links":[{"kind":"hull_repair","source":"source","recipient":"recipient","active":true,"range_m":5000}]}}
```

Pair the fitted All 5 Basilisk example with an All 5 Moros (19724) carrying Siege Module I (20280). Set Siege online or active. Add an optional active Capital Armor Repairer I (20701). Use `shield_repair` and `capacitor_transfer` at 5,000 m. The Zarmazd and Moros comparisons report Pyfa's displayed incoming repair in HP/s before recipient HP capacity and repair impedance. Range, spool, diminishing returns and assistance blocks still apply. The Moros incoming capacitor rate in GJ/s includes its exact fitted capacitor impedance. Its `siege` result reports repair, assistance and capacitor impedance, along with effective local armor repair. Set either link's `active` to false to control its contribution.

For a Vulture link, use `{"kind":"command_boost","source":"booster","recipient":"combat","active":true}` and include the named ships in the same fleet request.

For the fitted Kestrel, add `{"kind":"generic_command_boost","recipient":"combat","strength":5,"mindlink":true,"active":true}` to compare Pyfa's Shield Harmonizing preset. Select the recipient without a source ship. Set `strength` from 0 through 5 and supply `active`. The optional `mindlink` defaults to false. A fitted Vulture's Shield Command Mindlink (21888) can be absent, disabled or enabled. When the preset overlaps its Harmonizing burst, the strongest applies. The Vulture's Shield Extension remains independent.

For a capacitor transfer from a Basilisk to a qualified Kestrel or another Basilisk, use `{"kind":"capacitor_transfer","source":"donor","recipient":"receiver","active":true,"range_m":10000}`. Read `remote_incoming_capacitor_gj_per_s` on the receiver. Each repair or transfer link applies one effect. To match a Pyfa fit projection when both Basilisk modules are active, supply both links with the same active state and range.

For a directed web comparison, register a typed Kestrel with only Stasis Webifier II (type 527) and use the fitted Kestrel example as recipient. Add `{"kind":"stasis_web","source":"tackle","recipient":"combat","active":true,"range_m":10000}`. Read `max_speed_m_per_s` on each ship in the base and swap variants. You can compare stacked webs from separate sources, keep a reserve ship unlinked, or swap an active web for an online web.

To compare remote shield repair at different ranges, use the active Basilisk example with `evaluate_fits`. Register the fit and use its revision ID. Select `all_0` or `all_5`, an explicit lock-range option, and 1–201 strictly increasing distances from 0 to 300,000 metres. The result gives the source lock range and ordered distance and average shield HP/s pairs. See `describe_environment.fleet` for the scope.

```json
{"workspace":1,"remote_repair_graph":{"revision":2,"pilot":"all_5","ranges_m":[0,30000,80000],"ignore_lock_range":false}}
```

For ordinary shield repair over time, register the Basilisk example and select its revision, an All 0 or All 5 pilot, and `rps` or `total`. The repair module may be active or online. Supply up to 201 strictly increasing marker times, a plot range, or both, from 0 through 2,500 seconds. Omit `distance_m` for full application or supply a distance from 0 to 300,000 metres with the lock-range option. The result gives markers and an optional step plot in HP/s or HP.

```json
{"workspace":1,"remote_repair_time_graph":{"revision":2,"pilot":"all_5","series":"total","distance_m":null,"ignore_lock_range":false,"samples_s":[0,8,40],"plot_range_s":[0,80]}}
```

For ancillary shield repair over time, register `describe_environment.fleet.ancillary_repair_fit`. Its Large Ancillary Remote Shield Booster uses Navy Cap Booster 200. Use All 0 or All 5, an active or online repairer and the same time limits. `ancillary_reload` defaults to true and can be set to false.

```json
{"workspace":1,"remote_repair_time_graph":{"revision":1,"pilot":"all_5","series":"total","distance_m":null,"ignore_lock_range":false,"ancillary_reload":true,"samples_s":[0,48,64],"plot_range_s":[0,120]}}
```

## Local fit comparisons

To paste directly into a registered fit's bay, use `derive_fit` with `operation: "edit"` and `edits: {"bay_text":"Hobgoblin I x2\nWarrior II x1"}` for a drone-only Dominix (645). A qualified Thanatos (23911) accepts Firbolg I, Firbolg II and Federation Navy Firbolg. Each recognized line appends a separate stowed row. Unknown item lines are reported as omissions. Drone rows preserve zero, and positive Firbolg quantities above six become six. Zero-quantity fighter rows reject the paste. Use at most 64 lines and 4,096 UTF-8 bytes.

Compare fitted Dominix drones with `evaluate_local_fits` under All 5. Use a bare hull with Hobgoblin I or II (2454, 2456) or Warrior I or II (2486, 2488). Match each `metrics.bay_survival` row to its input by zero-based `stack_index`. Pyfa may sort the rows differently. Max Range shows `optimal_m` plus `falloff_m`. Miscellanea shows `normalized_tracking`. These are per-drone values even for stowed and partially deployed stacks.

To apply Pyfa’s Variations menu, put the clicked stack first in `stack_indices`. Use the zero-based positions in `revision.drones` at the start of this edit. For example, register a Dominix with three partially deployed Hobgoblin I, two Warrior II and two stowed Hobgoblin I in that order. To change both Hobgoblin stacks to Tech II, call `derive_fit` with your workspace and revision.

```json
{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_drone_variation","stack_indices":[0,1,2],"type_id":2456}]}
```

The Warrior stack moves to position 0. Pyfa appends the stowed Hobgoblins at 1 and the partially deployed stack at 2. Each replacement preserves the quantity and active count, even if another stack could hold the drones. Check `replacements` for each old `stack_index` and new `result_index`. `other_family_indices` and `already_selected_indices` explain skipped positions. If every selected stack is skipped, the edit returns the original revision. Use the new positions for later edits.

To compare a mutated drone, start from the original Dominix above. This edit applies the Exigent Light Drone Firepower Mutaplasmid to the first Hobgoblin I stack and sets its damage multiplier to 1.8.

```json
{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_drone_mutation","stack_index":0,"mutation":{"base_type_id":2454,"mutaplasmid_type_id":60461,"attribute_values":{"64":1.8}}}]}
```

The three drones move to position 2 with two still deployed. Read `result_index` and the eight absolute values in `revision.drones[2].mutation`. To change a roll in place, use the same base and mutaplasmid and send only the attributes to change. An empty map keeps the current values. To revert, set `mutation` to `null` at that position. The base stack moves to the end. To copy one drone from the edited revision, use this call.

```json
{"workspace":1,"revision":2,"format":{"mutated_drone":{"stack_index":2}}}
```

Paste the resulting `text` into a Dominix with `derive_fit` and `edits.bay_text`. To copy the whole stack, add `"include_quantity":true` inside `mutated_drone`. Each paste adds a separate stowed stack. Deploy it with `set_drone_active_quantity` and compare the two revisions in `evaluate_local_fits` using All 5. Merging two Light Mutated Drone stacks keeps the target’s base, mutaplasmid and values.

For **Random stats**, select the mutated stack on revision 2. To compare several rolls, repeat this call with the same base revision.

```json
{"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"randomize_drone_mutation","stack_index":2}]}
```

Each change gives the eight `attribute_ranges`, the random fractions in `draws` and the values Pyfa keeps when you close the Item Stats window. Pass those `draws` in the same edit to replay a roll. Compare `fitting` and `bay_survival` because equal DPS can hide different HP, tracking or speed. To discard a roll, use its parent revision. For **Reset defaults**, use `{"edit":"reset_drone_mutation","stack_index":2}` to restore base values and keep the mutaplasmid.

```json
{"metrics":"bay_survival","candidates":[{"fit":{"ship_type_id":645,"modules":[],"drones":[{"type_id":2488,"quantity":3,"active_quantity":0},{"type_id":2454,"quantity":5,"active_quantity":0},{"type_id":2454,"quantity":2,"active_quantity":1}]},"pilot":{"default_skill_level":5,"skill_levels":{}}}]}
```

The Dominix accepts up to 64 stacks and 256 total drones. The Thanatos accepts up to four Firbolg squadrons. If the Dominix paste introduces or increases a drone bay overage, the default edit policy rejects the batch and reports the required and available volume. Set `enforce_rufa_limits` to `false` to publish the child with the same warning.

Use `evaluate_local_fits` to compare up to eight typed fits or eligible workspace revisions with explicit pilots. Supply a changed fit or pilot as another candidate. The results are in input order. Each result reports the pilot and either metrics or a typed issue. Referenced outcomes also echo their workspace and revision in `source`. Review each issue; other candidates can still complete.

Select `metrics: "activation"` with All 5 for a Bifrost (37480) with one Micro Jump Field Generator (37479) in medium slot 0, or an Orca (28606) with one Large Industrial Core I (58945) in high slot 0. Set `system_security` to `hisec` or `nullsec` per candidate. Omission uses the local hisec default shown in `settings.security`. Each result reports its effective security, fitted state, cycle, fuel, speed, signature, mass, warp scramble status, hull compatibility and security activation restriction. Register either single-module fit and use `set_state` for offline, online or active. A typed fit that omits state uses active for either module. Register a bare Bifrost or Orca and use `install_module` to fit its module. Installation starts the generator online and the core active. A supplied Kestrel with either module retains its state for comparison. Installation on the Kestrel is refused in both fitting-limit modes.

```json
{"candidates":[{"fit":{"ship_type_id":602},"pilot":{"default_skill_level":5,"skill_levels":{}}}]}
```

For a created or imported revision, supply its returned workspace and revision IDs with the pilot:

```json
{"candidates":[{"workspace":1,"revision":2,"pilot":{"default_skill_level":5,"skill_levels":{}}}]}
```

Use `evaluate_fits` for captured saved or live revisions and their Pyfa contexts, including forks of those revisions.

An otherwise empty Rifter can fit Small Shield Extender I (377), Large Shield Extender I (3839), or one of each. Install them in medium slots or import an existing XML file, then compare the fit with All 5. Bringing an offline extender online rejects the edit batch when it introduces or increases a powergrid overage. Set `enforce_rufa_limits` to `false` for that batch to publish the revision with the same warning. An existing online overage can be compared, moved, repaired by offlining the extender, or removed.

The tool uses hisec, fit implants, spool scale 1, equal incoming damage weights and strict skill levels. The optional batch setting `factor_reload` defaults to `false`. Set it to `true` for the scoped Thanatos workflow to include fighter rearm in paper DPS. The response reports the effective settings. `describe_environment.local_fitting` reports the limits, settings, and default fitting result groups. Resource values are `[used, available]`. The fitting groups are resources, resolved modules, missing skills, fitting issues, paper DPS and paper volley. Resources include CPU, powergrid, calibration, cargo, drone and fighter capacity, hardpoints and slot counts.

Set `metrics` to `shield_repair` to add `effective_shield_repair_hp_per_s` for a qualified All 5 Kestrel with one Small Shield Booster I. The result measures the booster's local repair cycle at the fit's shield resistances under uniform incoming damage. Use an implant-free fit as the baseline and supply Crystal variants inline. An omitted implant `active` defaults to `true`. The example compares a baseline, High-grade Crystal Alpha with Omega enabled, and the same pair with Omega disabled.

```json
{"metrics":"shield_repair","candidates":[
  {"fit":{"ship_type_id":602,"modules":[{"type_id":399}]},"pilot":{"default_skill_level":5,"skill_levels":{}}},
  {"fit":{"ship_type_id":602,"modules":[{"type_id":399}],"implants":[{"type_id":20121},{"type_id":20161}]},"pilot":{"default_skill_level":5,"skill_levels":{}}},
  {"fit":{"ship_type_id":602,"modules":[{"type_id":399}],"implants":[{"type_id":20121},{"type_id":20161,"active":false}]},"pilot":{"default_skill_level":5,"skill_levels":{}}}
]}
```

For a Pacifier (44993), compare one active Small Shield Booster I (399) in medium slot zero. The first candidate inherits the pilot’s 4.25 security status. The second uses an explicit zero.

```json
{"metrics":"shield_repair","candidates":[
  {"fit":{"ship_type_id":44993,"modules":[{"type_id":399}]},"pilot":{"default_skill_level":5,"skill_levels":{}},"pilot_security":{"character":4.25}},
  {"fit":{"ship_type_id":44993,"modules":[{"type_id":399}]},"pilot":{"default_skill_level":5,"skill_levels":{}},"pilot_security":{"character":4.25,"override":0}}
]}
```

Compare each variant’s `pilot_security.checked`, `pilot_security.effective` and `metrics.effective_shield_repair_hp_per_s`. With All 5 skills, pass the unrounded `security_status.effective_value` from `inspect_pyfa_character` as `character`. Omitting `pilot_security` uses the built-in All 5 pilot’s status of 5.

To keep a choice on a registered Pacifier, use `derive_fit` with the edit `{"edit":"set_pilot_security","value":2}`. Use a number from −10 to 5 or `null` to restore inheritance. When comparing revisions, omit `override` to keep that revision’s choice. A candidate’s explicit `override` supersedes the revision for one comparison, and `null` uses the character’s status. The parent keeps its original selection.

To compare a committed Pacifier, attach its profile and use the saved fit ID. Keep the same booster, high security, Fit as the implant source with no fit implants, Uniform damage and no target. Use Strict Skill Levels with reload and global overrides off. Choose Pyfa’s All 5 pilot or an unlinked local pilot with a saved security status and all skills and the default level at 5.

Run `capture_fit`, `derive_fit` and `evaluate_fits` in order, substituting the returned IDs.

```json
{"profile":1,"fit_id":1,"combat_profiles":true}
```

```json
{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_pilot_security","value":2}]}
```

```json
{"workspace":1,"revisions":[1,2],"pilots":["captured"],"metrics":{"kind":"shield_repair"}}
```

Each revision and successful variant shows the captured character status, fit override, effective value and checked menu entry in `pilot_security`. To see the effect of a saved character change, capture again with the same `workspace` and compare all three revisions. These edits stay in the workspace.

For an inline or registered All 5 Golem (28710), fit Bastion Module I (33400), Cruise Missile Launcher II (19739) with Scourge Fury Cruise Missile (24533), and X-Large Shield Booster II (10842). You can add one Damage Control I (2046). Use unheated modules and keep the rest of the fit empty. Register or supply variants with Bastion online and active. Use `metrics: "shield_repair"` for effective burst shield repair against uniform incoming damage. Set `factor_reload: true` to include the missile reload in paper DPS. Volley stays the same when reload factoring changes.

For an inline All 5 Cyclone (16231), use `metrics: "shield_repair"` with one X-Large Ancillary Shield Booster (32780) loaded with Navy Cap Booster 400 (32006) in medium slot 0 through 4. The three shield recovery readouts each have a raw rate in HP/s and an effective rate in EHP/s.

| Shield recovery | Raw HP/s | Effective EHP/s |
| --- | --- | --- |
| Reinforced booster repair | `shield_repair_hp_per_s` | `effective_shield_repair_hp_per_s` |
| Sustained booster repair | `sustained_shield_repair_hp_per_s` | `effective_sustained_shield_repair_hp_per_s` |
| Peak passive recharge | `shield_recharge_hp_per_s` | `shield_recharge_ehp_per_s` |

Omit per-candidate `incoming_damage_weights` for uniform damage. Supply finite nonnegative weights in EM, thermal, kinetic and explosive order with at least one positive value. The response echoes explicit weights. Use `factor_reload: true` to include time spent reloading in sustained repair. A booster set to `online` or `offline` contributes zero active repair. The fit still has passive recharge. This request compares the pure EM rates with reload included.

```json
{"metrics":"shield_repair","factor_reload":true,"candidates":[{"fit":{"ship_type_id":16231,"modules":[{"type_id":32780,"charge_type_id":32006,"slot_index":0,"state":"active"}]},"pilot":{"default_skill_level":5,"skill_levels":{}},"incoming_damage_weights":[100,0,0,0]}]}
```

Set `metrics` to `mining` for an inline or registered All 5 Procurer (17480) with reload off. Fit an active Strip Miner I (17482), an online Mining Laser Upgrade I (22542), and five Mining Drone I (10246) across one or two stacks. You can also use one active Modulated Strip Miner II (17912), with no drones or other modules. Leave it unloaded or load a Simple Asteroid Mining Crystal Type A, B or C I (60276, 60279 or 60280). Use rack position zero.

The result reports module and drone ore yield and asteroid drain in m³/s, plus the miner's cycle in milliseconds, residue chance and residue volume multiplier. Pyfa includes the entire quantity of an individual drone stack once any of its drones are active. Registration and evaluation preserve the authored active quantity.

```json
{"metrics":"mining","candidates":[{"fit":{"ship_type_id":17480,"modules":[{"type_id":17912,"state":"active","charge_type_id":60279}]},"pilot":{"default_skill_level":5,"skill_levels":{}}}]}
```

For an inline or registered All 5 Tholos (85087) with one Small Breacher Pod Launcher (85084), use the default fitting metrics and leave reload off. Load SCARAB Breacher Pod S (85088) or leave the launcher unloaded. Use launcher state active, online or offline. Each candidate can supply an integer `target_hp` from 0 to 100,000. Omit it for the unbounded Pyfa default.

```json
{"candidates":[{"fit":{"ship_type_id":85087,"modules":[{"type_id":85084,"charge_type_id":85088}]},"pilot":{"default_skill_level":5,"skill_levels":{}},"target_hp":500}]}
```

At 500 HP the active fit returns 3.75 in `metrics.paper_dps.pure`. `metrics.breacher.launcher_paper_dps` reports the launcher's target-independent 250 DPS and `metrics.breacher.target_hp` echoes the target selection.


### Compare Firbolg variations

On a typed Thanatos (23911) with All 5, compare up to four ordered squadrons of one to six fighters each. Use Firbolg I (23059), Firbolg II (40558) or Federation Navy Firbolg (83583). You can fit one online Drone Damage Amplifier II.

In `derive_fit`, use `{"edit":"set_fighter_variation","stack_indices":[0],"type_id":40558}` to change the first squadron to Firbolg II. Select multiple positions or set `all_similar` to `true` with one clicked position for Pyfa's Alt or Ctrl action. Each changed squadron moves to the end in descending order of its original position. Follow `replacements` from `stack_index` to `result_index`. A squadron already of the chosen type keeps its place relative to other unchanged rows. If none change, the edit keeps the same revision.

The change preserves quantity, deployment and ability selections. Use `set_fighter_ability` or supply `active_effect_ids` to select Missile Attack (6431), Turret Attack (6465) and Microwarpdrive (6441). Omit the selection for both attacks or supply an empty list to disable all abilities. Compare the parent and child in `evaluate_local_fits` with `factor_reload` off and on. Use the same revisions for Damage Stats by range or a `fighter_attack` link to a Kestrel.

An inline fit or ESI revision with a qualified Firbolg squadron can include up to 128 ordered cargo stacks of any of the three Firbolg types. Duplicate and zero-quantity stacks retain their positions. The default fitting result reports the hold separately from the fighter bay in `metrics.resources.cargo_m3` and `metrics.resources.fighter_bay_m3`. An overfull hold reports `cargo_m3` in `metrics.fitting_issues`.

When qualified fighter rows are present, `evaluate_local_fits` automatically includes `metrics.fighter_squadrons` with ordered rows containing `stack_index`, `type_id`, `quantity`, `active`, stored `active_effect_ids`, `effective_active_effect_ids`, `max_velocity_m_per_s` and `signature_radius_m`. A stowed squadron retains its ability selection for its next launch. Its selected Microwarpdrive has no effective mobility change while stowed.

The guarded evaluator accepts maintained bare hull, selected local module, cargo, mode and ordinary light-drone families. It checks each hull, equipment, role and state combination and rejects inputs outside that scope. A fit can have at most 64 modules. Its family cases and reported groups are qualified against the pinned Pyfa tuple; this does not expose or qualify the broader offline catalog corpus. The local and workspace tools share the comparison, worker and cache limits above. The broader Pyfa workflow remains under development.

### Alpha and Omega propulsion

Register the propulsion Kestrel with `derive_fit`. It has an active 1MN Afterburner I (439) in medium slot 0 and an online Improved Cloaking Device II (11577) in high slot 0.

```json
{"operation":"register","title":"Clone propulsion","fit":{"ship_type_id":602,"modules":[{"type_id":439},{"type_id":11577,"state":"online"}]}}
```

Call `evaluate_local_fits` with `metrics: "propulsion"` and two candidates for the same workspace and revision. Pass the complete current `pilot` from `inspect_pyfa_character` and the proposed `pilot` from the clone switch preview, one per candidate. You can also supply the fit inline. Compare `metrics.propulsion.max_speed_m_per_s`, the fitted afterburner's `cycle_ms` and `metrics.missing_skills`.

To compare the actual committed fits, attach the Pyfa profile and call `capture_fit` with `{"profile":1,"fit_id":1,"propulsion":true}`. Save each fit in Pyfa with its selected named Alpha or Omega pilot. Put the afterburner in medium slot 0 and the online cloak in high slot 0, with high security, default combat profiles, Strict Skill Levels enabled, Factor Reload off and global character and damage pattern overrides off. The fit and the character can each have a High-grade Crystal Alpha (20121), a Rogue Navigation NN-603 (13237), or both. The capture shows their saved row IDs and active states, and lists the implants used by the selected source in `revision.propulsion_context.applicable_implants`. An empty selected list supplies no implants. `revision.racks` shows the installed modules and their states. Read the pilot ID, saved name and effective pilot in `revision.source.capture`. The propulsion context includes Pyfa's display name, raw clone ID and the saved training values before caps.

To check training on this capture, call `inspect_pyfa_character` with the saved pilot ID and the captured revision, for example `{"profile":1,"character_id":3,"fit_requirements":{"workspace":1,"revision":1,"export":"super_condensed"}}`. For a different pilot, change `character_id` and keep the revision. When `propulsion_context.source` is `fit`, both checks use `propulsion_context.fit_implants`, including disabled rows. When it is `character`, each check uses the inspected pilot’s own implants.

Pass the first capture's `workspace` to subsequent captures. Compare those revisions with `evaluate_fits` using `{"workspace":1,"revisions":[1,2],"pilots":["captured"],"metrics":{"kind":"propulsion"}}`. Read the same speed, afterburner cycle and missing skills for each captured revision. To compare a committed clone or implant change, capture the saved fit again into the same workspace. Earlier revisions keep their original pilot and implant selection. You can fork a capture to retain it in a separate workspace.

The propulsion comparison covers direct unmet skill requirements for the ship, modules and selected implants. Capture rejects a pilot whose unmet requirements also have untrained prerequisites.

### Vedmak Spoolup Cycles

Register the Vedmak (47270) from `describe_environment.capacitor.schedule_fits`. It has one active Heavy Entropic Disintegrator I (47273) loaded with Tetryon Exotic Plasma M (47886) in high slot 0. Select a fixed cycle count on a child with `derive_fit`.

```json
{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_module_spool_cycles","slot":"high","slot_index":0,"cycles":2}]}
```

Use a whole number from 0 through 31, including counts between the entries displayed by the stock menu. The revision's high slot 0 reports `spool` when a selection is stored. Use `cycles: null` to restore the fit-wide setting. Choosing a cycle equal to the effective default still records an override. A spool-only batch with no stored changes returns the base revision and equal before and after slot values. Each changed child keeps its parent available for comparison.

Use `evaluate_local_fits` with the returned revision IDs, explicit All 5 pilots and default fitting metrics. The example compares the inherited default and the two-cycle override with fit-wide spool at zero.

```json
{"spool":{"kind":"spool_scale","amount":0},"candidates":[{"workspace":1,"revision":1,"pilot":{"default_skill_level":5,"skill_levels":{}}},{"workspace":1,"revision":2,"pilot":{"default_skill_level":5,"skill_levels":{}}}]}
```

Compare `paper_dps.total` and `paper_volley_hp.total` in each variant's metrics. The batch uses full spool when `spool` is omitted. Supply unforced `spool_scale` 0, 0.5 or 1, or `cycles` 2. The stored module selection takes precedence. Keep reload off. Pass the same spool object under `metrics.spool` in `evaluate_fits` with `metrics.kind` set to `capacitor` to compare capacitor traces.

## Saved-fit handoff

Call `attach_profile` with the absolute `save_directory`. Its response includes the profile handle for committed reads and an `access` object. `managed_offline` gives the registered generation and backup policy for offline saves. `managed_live` gives the registered generation and launcher capability flags for live requests. `committed_only` includes an issue explaining why the profile is limited to committed reads.

The saved-fit handoff is in development. Use a compatible profile with the default settings. Attach its absolute local save directory through `attach_profile`.

Use `browse_saved_fits` with the returned `profile`. Omit `mode` to page by fit ID or filter by hull, words in the fit or hull name, or stored modules. Request `{"profile":1,"mode":"recent"}` for Pyfa's first 50 Recent Fits in saved modification and timestamp order.

To inspect a recipient's saved boosts, call `browse_saved_fits` with `{"profile":1,"mode":"command_sources","fit_id":1}`. Replace both IDs with your attachment and saved recipient. The result keeps disabled Command Fits and Generic Links in the same committed snapshot. Empty lists mean no links. A missing booster has `missing_fit: true`. Titles over 4096 UTF-8 bytes have `name_oversize: true`. More than 100 rows of either kind or a link type over 4096 UTF-8 bytes returns `resource_limit` without a partial list.

To read the equipment as well, call `browse_saved_fits` with `{"profile":1,"mode":"command_sources","fit_id":1,"include_layouts":true}`. The same snapshot supplies the fitted Kestrel followed by its linked Vultures, including disabled sources. Use the Kestrel and two-burst Vulture layouts in `describe_environment`, with or without the Vulture’s Shield Command Mindlink. Use the built-in All 5 pilot, high security, fit implants, Uniform damage and no target. Use nonblank titles of at most 128 UTF-8 bytes. This view accepts up to five Vultures and eight total links. If a layout or link is unsupported, omit `include_layouts` to inspect the saved associations.

For each layout pass its `title` and `fit` to `derive_fit` with `operation: "register"`. Reuse the workspace from the first call. Keep a map from the saved `fit_id` to each fleet participant ID and registered revision. Pass the returned `pilot` with each participant to `evaluate_fits`. These are typed comparison inputs with no save base. They describe saved equipment and local pilot selections, independent of any unsaved desktop or global overrides.

For a fleet comparison with separately supplied layouts or registered results, map booster fit IDs to participants and keep each `command_boost` link's `active` flag. For the supported Kestrel, a `shield_harmonizing` link with strength 0 through 5 maps to `generic_command_boost` with the saved strength, mindlink and active flags. Other link types remain visible for inspection only.

For Pyfa's title search, this call finds saved titles containing `Kestrel` and returns Japanese hull names.

```json
{"profile":1,"mode":"title_pattern","text":"Kestrel","game_data_language":"ja"}
```

Use `*` as a wildcard in the title pattern. The search takes up to 100 matches in fit ID order and sorts them by English ship group, selected hull name and full saved title. Use the effective `pyfa_item_name_locale` from `inspect_pyfa_preferences` or select `en`, `fr`, `ja`, `ko`, `ru` or `zh`. Omitting `game_data_language` uses English. The title view reports invalid hull IDs and exposes `pyfa_published` for normal Ship Browser visibility. Both views identify the effective date field in `modified_source` and flag titles and notes over 4,096 UTF-8 bytes.

For Pyfa's Add Fit chooser, this call finds fits with `Patrol` in their title that match `INS`, the English short name for Imperial Navy Slicer.

```json
{"profile":1,"mode":"add_fits","text":"Patrol INS","game_data_language":"en"}
```

Each token can match the title, full hull name or short hull name, ignoring case. Continue with `next_after_id` until it is null, even if a page has no choices. The limit includes IDs of fits with unresolved types reported in `invalid_hull_fit_ids`. Known unpublished and non-ship types can appear. Always omit excluded fit IDs. When the query is blank, also omit staged fits. A nonblank search can show staged fits again.

Add removes rows from the current choices and stages their distinct fit IDs in displayed row order. Remove puts rows back even when they miss the current query. After changes, stable-sort each list by `ship_name` and `name` in Unicode order, preserving insertion order for ties. Titles flagged `name_oversize` are omitted, so the full title may be needed to reproduce their search match or order.

```json
{"save_directory":"C:/path/to/disposable-profile"}
```

The response reports `source_state` as `persisted` and `saved_data_schema` as `51`. `pyfa_target` identifies the evaluator tuple. `profile_version_status` is `unverified`. Use the returned profile handle and the saved fit ID with `capture_fit`. Omit `workspace` to create a workspace, or supply an existing workspace ID.

```json
{"profile":1,"fit_id":1}
```

The returned revision has `saved` provenance with the fit and pilot revisions and the saved pilot and settings hashes. Use its workspace and revision IDs with `derive_fit` to change the first high-slot launcher charge from type `210` to `211`. Then compare the two revisions with the captured pilot. Use the IDs returned by your server.

`revision.notes` gives the committed fit notes from the same snapshot, including an empty string for a saved empty note. A saved NULL omits the field. Within the existing 4 MiB saved revision limit, notes over 64 KiB of UTF-8 or with invalid text produce `revision.notes_issue` alongside the captured fitting and pilot.

```json
{"workspace":1,"revisions":[1,2],"pilots":["captured"]}
```

The captured fitting calculation supports the Kestrel loadout and this charge variant with default compatible settings. The qualified level-3 pilot has Missile Launcher Operation (type `3319`) at level 4 or 5. With all four launchers loaded with Scourge and Factor Reload off, fitting also supports a default-zero local pilot with nonzero Missile Launcher Operation, Light Missiles or Drones, using either Strict Skill Levels setting. After `edit_saved_character_skills` commits a change, capture the fit again in the same workspace and compare both revisions with the example above. Each revision retains the pilot and settings recorded at capture. Other captured calculation and save workflows may have narrower pilot requirements.

If Pyfa deleted the assigned pilot, use ordinary `capture_fit` on this four-Scourge Kestrel with an empty hold, default settings and Strict Skill Levels on. Check `revision.source.capture.pilot_fallback`. Its `stored_character_id` is null for a cleared assignment or gives the missing ID. The effective `pilot_id` and `pilot_name` identify Pyfa’s All 0. Rufa leaves the saved assignment untouched and requires an existing All 0 pilot. If the profile has exactly one All 5 pilot, Pyfa startup assigns it to the affected fits. Capture again in the same workspace and compare both revisions using `pilots: ["captured"]`. The new capture has the saved All 5 ID and no `pilot_fallback`. These preset captures are read-only.

For the qualified saved Crystal Kestrel with a custom All 5 pilot and character implants, capture with `{"profile":1,"fit_id":1,"crystal_implants":true}`. Use high security, default combat profiles and Factor Reload off. `revision.implants` contains the fit-local rows. `revision.implant_context` contains the selected source and captured character rows. Compare the captured pilot's shield repair with `{"workspace":1,"revisions":[1,2],"pilots":["captured"],"metrics":{"kind":"shield_repair"}}`. An `add_implant` edit creates a child using the fit-local rows, even when that implant was already fitted. Reuse the parent to restore the captured character-source comparison. This workflow changes workspace revisions only.

To apply a saved set directly to the committed Kestrel, select Fit implants in Pyfa and capture it with the same request. Use the four active Light Missile Launcher I loaded with Scourge Light Missiles, active modules 439 and 399 and online modules 1195 and 377 in medium slots 0–3, online modules 12274 and 2046 in low slots 0–1, and empty rigs. The fit-local and character lists may be empty. Find the set ID with `browse_saved_implant_sets`, then call `derive_fit` with the returned workspace and revision IDs.

```json
{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"apply_saved_implant_set","profile":1,"set_id":1}]}
```

Use the captured pilot with `evaluate_fits` and `metrics.kind` set to `shield_repair` for the parent and child. An exact fitted type keeps its active state. A new type enters active and replaces a different type in the same slot. Repeat an unchanged application to get the base revision back. The saved fit and implant set are read from the profile and the edit applies to the workspace.

To work with implant or booster pane text, resolve each English name with `inspect_catalog_item` and use its category and group to identify the intended pane. For supported items, apply `add_implant` or `add_booster` edits to a workspace revision. Report unresolved or other-pane lines and keep the parent for comparison or restoration. To compose text for selected or all additions, look up their names and slots, sort by slot, and join names with line feeds without a trailing newline. Include disabled rows when they are selected. This composition covers the qualified Crystal Kestrel and Standard Blue Pill Kestrel or Merlin. It does not define the result of pasting two different new items into the same slot.


## Diagnose saved fits and desktop logging

To check a saved collection, read all `browse_saved_fits` pages. Keep the fit ID and any issue from each `capture_fit`. A valid hull outside capture scope and a missing hull can both return `unsupported_ship`. Use `inspect_catalog_item` with the type ID to check whether the item exists. Evaluate successful captures with `pilots: ["captured"]`, then release their workspaces. These reads leave invalid rows intact. Pyfa’s own Development Tools → Test fits can delete unresolved hulls or repair modules while loading.

When `attach_profile` reports `access.live_logging`, use `manage_live_logging` to check the running desktop.

```json
{"profile":1,"profile_generation":"<attached generation>","action":"inspect"}
```

Read `debug` and `development_tools_visible` before looking for **Help → Open Dev Tools**. `log_path` is the location shown in Preferences. `open_log_path` identifies the dated file when open. In normal mode, `buffering` changes to `streaming` at the first Error or Critical record. An error at startup can already have released the buffer. In debug mode, `direct` writes all levels to the file. `console_only` means Pyfa fell back to the console.

Only request `action: "dump_logs"` when the user wants a local dump and `dump_allowed` is true. Each request adds a Critical record and can write sensitive buffered data. Check the file before repeating a request with an uncertain outcome. The tool returns logging state without the log text. [Operator setup and console output](pyfa_adapter/README.md)

## Capturing the live desktop

Live capture supports the bounded scope below. On Windows, start a registered managed desktop as described in the [adapter setup](pyfa_adapter/README.md). Call `attach_profile` and check for `access.mode=managed_live`. The `access` fields `effective_fit_capture` and `temporary_skill_capture` describe the launcher's capabilities. Call `capture_live_fit` with the returned profile handle and `access.profile_generation`. Omit `workspace` to create one or supply an existing workspace ID.

```json
{"profile":1,"profile_generation":"<generation>"}
```

The workflow captures the active stored Kestrel in the fixture shape, with the Ammo, Base Name and State columns shown. Its first launcher supports Scourge Light Missile type `210` and Inferno Light Missile type `211`. The supported settings are nullsec, character implants with no implants, local pilot and damage profile, uniform incoming damage, fitting restrictions, strict skills, default spool and reload off. The custom pilot has default skill level 3 and Missile Launcher Operation type `3319` at level 4 or 5. The supported temporary edit raises that skill from saved level 4 to active level 5. Other temporary skill edits and unsupported or unfinished state are rejected with a cause.

The response identifies the open fit and reports `effective_revision`, `settings_revision`, and whether the pilot has temporary skill edits. When present, `pilot_skill_edits` gives the active and saved levels. Settings include per-field origins. An older adapter that does not report settings identifies the guarded values as `qualified_defaults`. Use the returned workspace and revision IDs to evaluate fitting, reload-off DPS and volley with the captured pilot and omitted metrics.

```json
{"workspace":1,"revisions":[1],"pilots":["captured"]}
```

The captured revision remains in memory in its workspace. A replacement-capable adapter can also report a `save_base` for an eligible live capture. Pyfa commits the charge edit and undo as desktop commands before posting `FitChanged`. Capture itself adds no writes.

When attachment reports `access.live_kestrel_heat_capture`, show the Heat column and select the All 5 Kestrel fitted only with three Light Missile Launcher I, each loaded with Scourge Light Missile, in high slots 0 through 2. All three can be active or overheated. Use high security, fit implants, default combat profiles, Factor Reload off and global fitting overrides off. Use Pyfa's overload and Undo, then call `capture_live_fit` again in the same workspace as the view refreshes. The stock commands commit their changes. Each read-only revision preserves the selected state for a Heat comparison.

```json
{"workspace":1,"revisions":[1,2],"pilots":["captured"],"metrics":{"kind":"rack_heat"}}
```

When attachment reports `access.live_crystal_implant_capture`, select the Implant pane of the qualified high-security Crystal Kestrel with the saved custom All 5 pilot. Keep six active High-grade Crystal implants on the fit and the same character implants with Omega disabled. The fit has four active Light Missile Launcher I loaded with Scourge Light Missile, active modules 439 and 399 and online modules 1195 and 377 in medium slots 0–3, online modules 12274 and 2046 in low slots 0–1, and empty rigs. Use default combat profiles, Factor Reload off and global fitting overrides off. Capture with `capture_live_fit`, change the source or Undo in Pyfa, wait for the Implant pane to refresh, and capture again in the same workspace. Both implant lists and the selected source are preserved in each read-only revision. Compare with `pilots: ["captured"]` and `metrics.kind: "shield_repair"`. Retry `desktop_busy` after the pane refreshes. These live revisions support training plans through `inspect_pyfa_character`. Edits, fit export and saves remain unavailable.

When attachment reports `access.live_vexor_drone_capture`, select the archived Vexor with one offline Damage Control I, 10MN Afterburner I and Dual 150mm Railgun I in the first position of each rack. Keep Antimatter Charge M loaded in the railgun, a separate cargo stack of 200 rounds, and one stack of five Hobgoblin I. Use the built-in All 5 pilot with high security, fit implants, default combat profiles, reload off and global fitting overrides off. Capture the stowed drones, deploy all five in Pyfa and capture again with the first result's workspace. Pass both revision IDs to `evaluate_fits` with `pilots: ["captured"]` and omit metrics. Each calculation uses the effective `source.capture.settings` from its revision. The returned revisions support read-only fitting comparison.

## Selecting a saved fit in live Pyfa

When attachment reports `access.live_fit_selection`, call `inspect_live_tabs` for the current notebook and its `selection_token`. Pass the token, profile, generation and saved fit ID to `select_live_fit`. Pyfa selects the existing page or opens a new one alongside the existing pages, including any blank tab.

When `access.live_damage_patterns` is true, call `inspect_live_tabs` with the attached profile and generation.

```json
{"profile":1,"profile_generation":"<attached generation>","include_damage_patterns":true}
```

To match the selected fit, check `damage_patterns.active.fit_id` and copy `damage_patterns.active.incoming_damage_weights`. A blank tab returns `active: null`. With `use_global_damage_pattern` on, Pyfa uses `damage_patterns.service` when switching fits. That selection can be empty even when the active fit uses Uniform. Choosing **Selected Ammo** can change the active pattern while the service keeps EM. Read both again after switching fits.

When `access.live_tab_notes` is true, add `include_notes: true` to read the active Notes editor, its committed value and whether Pyfa has scheduled a save. When `access.live_tab_notes_label` is also true, request both fields together.

```json
{"profile":1,"profile_generation":"<attached generation>","include_notes":true,"include_notes_label":true}
```

Use `notes_label.character_count` for the number of Unicode code points in the current draft. The live General setting `mode` can be `none`, `active` or `all`. The latter two show a count for nonempty Notes. While Pyfa waits to save, the current suffix `extra_text` can read `" (28)"` while `displayed_extra_text` on the tab still reads `" (12)"`. Check `notes.differs_from_committed` and `notes.save_scheduled` before changing tabs. A blank page has no `notes_label`. If the launcher lacks label support, request just the Notes editor. The tab details share a 16 KiB private reply limit. Request Notes and damage patterns separately if the combined reply is too large.

Select the filled four-Scourge Kestrel or the bare Herald with a saved default-level-3 pilot. When `access.live_kestrel_copy_selection` is true, a Kestrel without projections can also have Inferno in its first launcher, an explicit Uniform damage pattern or both. Pass `receipt.saved_fit_id` from `save_fit` to open the copy. Check the active ID and use `capture_live_fit` to compare its loaded charges with the source.

With `access.live_kestrel_missile_cargo`, the local Kestrel can carry up to 128 stacks of Scourge and Inferno Light Missiles. After selection, check `revision.cargo` in `capture_live_fit` for each stack in hold order, including duplicates and zero quantities. Pyfa can sort the Cargo pane by name. Use `evaluate_fits` with `pilots: ["captured"]` and omit metrics to check cargo volume and damage. This live capture is read-only. To save a named copy, use `capture_fit` on a registered offline profile.

Finish pending editors and disable global pilot and damage-pattern overrides before switching. The action checks the stored slots and module states and requires committed UTF-8 notes of up to 64 KiB with LF line breaks. Selecting the already active supported fit acknowledges its visible page without dispatch.

Retry with the same token and fit ID if the reply is lost. The launcher keeps the most recent consumed outcome in memory. A replay returns the notebook observed during that action. Call `inspect_live_tabs` to see the current selection or recover from an unconfirmed presentation. On reopen, Pyfa selects the last fitted tab it restores from the saved notebook order.

### Check the selected fit's Undo history

When `attach_profile` reports `access.live_fit_history`, call `inspect_live_history` with the attached profile and generation for the next Undo and Redo names. When `access.live_history_commands` is true, add `include_commands` to see the full list, oldest first.

```json
{"profile":1,"profile_generation":"<attached generation>","include_commands":true}
```

Use `current_index` as the zero-based position of the current command. A null index means that all stored commands are ahead of the cursor. Two replacements can both read “Replace first launcher charge”. Match the `replacement_operation_id` to your save receipt. A desktop edit can have the same name. Only the adjacent `undo_target` and `redo_target` supply tokens for `step_live_history`. If the list exceeds the desktop reply limit, omit `include_commands` to read the summary.

## Forking and searching fits

Fork a supported revision into an independent workspace with `derive_fit`:

```json
{"operation":"fork","workspace":1,"base":1}
```

Use the returned workspace and revision to edit or compare the fork. Revisions stay in memory until `release_workspace` or server exit. A fork has its own workspace and lifetime.

For a supported Kestrel with a Light Missile Launcher I in high slot 0, `start_search` compares charges 210 and 211 in that order. Choose `thermal_dps`, `kinetic_dps` or `total_dps` and a budget of 1 or 2:

```json
{"workspace":1,"base":1,"pilot":"all_5","objective":"thermal_dps","budget":2}
```

Poll `get_job` with the returned `job`, request cancellation with `cancel_job`, and release a finished job with `release_job`. Jobs and their results are memory-only and expire when the server exits. Check coverage and candidate issues before using the winner.

## Saving a fit

The Windows save workflow creates a bare or imported rocket Caracal or a named copy from a captured Kestrel with an edited hold or first launcher charge or from a qualified committed Caracal or Vexor. The operator registers one trusted offline profile or one managed live desktop at server startup. [Pyfa adapter setup](pyfa_adapter/README.md)

For a new bare Caracal, attach to the registered offline profile and find hull 621 in `browse_ship_groups` group 26. Create an untouched workspace revision with the intended nonblank title:

```json
{"operation":"create","title":"Caracal fit","ship_type_id":621}
```

To save a rocket Caracal from EFT, Ship DNA, a fitting link or offline ESI, select the imported revision, a fork or an edit. Check the import issues, title, description, launchers and cargo first. A partial import saves only the retained equipment. The new fit supports up to five Rocket Launcher I in their physical high slots and Mjolnir Rocket in magazines or cargo. It keeps separate cargo stacks and the ESI description.

Call `inspect_pyfa_preferences` with `include_new_fit_defaults: true`. Use the returned `pilot_id`, `pilot_revision` and `settings_revision`, the profile and its `access.profile_generation`, and the workspace and revision returned above in `save_fit`. Replace the example values with those results:

```json
{"mode":"create_new","profile":1,"profile_generation":"<generation>","workspace":1,"revision":1,"pilot_id":1,"expected_pilot_revision":"<pilot revision>","expected_settings_revision":"<settings revision>","operation_id":"new-caracal-1","open_after_save":true}
```

The supported defaults are built-in All 5, null security, empty character implants, Uniform incoming damage and no target. The title comes from the selected revision. The receipt identifies the saved fit and protected preimage in `new_fit`; it has no copied source. Retry the identical request with the same operation ID or use `recover_save_receipt` after an uncertain response. Use `browse_saved_fits` and `capture_fit` with `combat_profiles: true` to inspect the result, then open its saved ID in Pyfa's Ship Browser. An offline open request remains pending because Rufa cannot confirm a manual opening. A later stock fit switch can change saved notes, in which case receipt recovery reports `saved_revision_changed` while retaining the original receipt.

To make a named copy, call `capture_fit` with the committed Caracal's `fit_id` and `combat_profiles: true`. Keep all 17 positions. Use built-in All 5, Uniform damage and no target. Use high security with fit implants or Pyfa's new-fit defaults with null security and empty character implants. You can change Mjolnir Rocket loading, launcher states or high-slot order with `derive_fit`. Keep the installed launchers and ordered cargo.

Call `save_fit` in create mode with the profile, generation, workspace, revision, source fit ID, saved fit and pilot revisions, a name and an operation ID. On managed Pyfa, check `access.live_caracal_copy` and, for new-fit defaults, `access.live_caracal_defaults`. Automatic opening requires local fitting options and non-null notes that Pyfa can display unchanged. Use LF for line breaks.

The receipt identifies the source in `copied_from` and the copy in `saved_fit_id`. Call `recover_save_receipt` with the same operation ID after releasing the workspace. Use `apply_to_desktop: true` to complete presentation. Compare the opened copy with a saved capture by ID. Check the magazine in each slot even when total DPS matches.

For the archived Vexor, use a registered offline profile and `capture_fit` with `combat_profiles: true`. The save scope covers the built-in All 5 pilot, 16 physical rows with the three offline modules and loaded railgun, 200 rounds of Antimatter Charge M in cargo and one stack of five Hobgoblin I. Use `set_drone_active_quantity` on stack 0 with 0 to stow or 5 to deploy. Compare the child with the original in `evaluate_fits` using the captured pilot. Pass the changed child to `save_fit` in create mode with the source fit and pilot revisions. The receipt includes `copied_from` and the protected preimage.

For the scoped character-source Crystal Kestrel, attach to a registered offline profile and call `capture_fit` with `crystal_implants: true`. Compare the captured revision with an optional `derive_fit` child adding High-grade Crystal Omega using `evaluate_fits` with the captured pilot and `shield_repair` metric. Save the parent or qualified child with `save_fit` in create mode, supplying the captured source fit and pilot revisions, profile generation, name and a unique operation ID. The receipt records the copied source, implant source and protected preimage. Retry the identical request or use `recover_save_receipt` after an uncertain response. Opening remains pending offline; use Pyfa's Ship Browser to open the saved fit. This workflow does not support managed Crystal writes or replacing the source.

To present that Vexor, start managed Pyfa on the same profile and check `access.live_vexor_copy_presentation` from `attach_profile`. Finish pending edits and use local pilot and damage choices. Call `recover_save_receipt` with the original operation ID, the managed profile and generation, and `apply_to_desktop: true`. Pyfa selects the verified copy when `open_after_save` was true. Otherwise it refreshes the Vexor browser and preserves the selected tab. A changed copy requires verification before presentation.

Call `attach_profile` for the registered profile, then capture the source with `capture_fit`. Change its first launcher charge from type 210 to 211 or edit the loose missiles offline with `derive_fit`. Use the returned workspace and revision, the captured `saved_fit_revision` and `pilot_revision`, and `access.profile_generation` from attachment. Supply a unique `operation_id` and the name for the new fit. The source fit remains intact. A named Kestrel copy gets new creation dates for the fit and its modules and uses Uniform incoming damage.

The four-launcher Kestrel may also carry loose Scourge and Inferno Light Missiles. Use the registered offline profile, all 13 saved positions and the local default level 3 pilot with Missile Launcher Operation IV. Use `add_cargo` to increase the first matching stack or append a missing type. Use `set_cargo_quantity` to change the first matching stack or remove it with zero. Other stacks keep their quantities and relative order. Each save can include up to 256 cargo changes since capture, including changes carried through forks. The hold can start or finish empty.

For example, starting with Scourge stacks of three and four plus an Inferno stack of zero, call `derive_fit` with `{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"add_cargo","type_id":210,"quantity":2}]}`. Use the returned child with `save_fit` in `create` mode. Recapture the receipt’s `saved_fit_id` to check for five, four and zero rounds and the original loaded charges. To switch the first launcher as well, include `{"edit":"set_charge","slot":"high","slot_index":0,"charge_type_id":211}` in the same edit list. Use the same operation ID and the same ordered changes if you need to repeat the save.

```json
{"profile":1,"profile_generation":"<generation>","workspace":1,"revision":2,"source_fit_id":1,"expected_source_revision":"<captured saved_fit_revision>","expected_pilot_revision":"<captured pilot_revision>","operation_id":"save-example-1","name":"Kestrel variant","open_after_save":true}
```

Call `save_fit` with these fields. Read `persistence`, `desktop_visibility` and `open_action` separately. A committed offline save with an open request has a pending open action. If a response is uncertain, retry the identical request with the same operation ID or recover its receipt. A changed request with the same ID is a conflict.

```json
{"profile":1,"profile_generation":"<generation>","operation_id":"save-example-1","apply_to_desktop":true}
```

Call `recover_save_receipt` with these fields to verify the stored revision and reapply its durable open choice to the registered desktop. Recovery does not need a workspace or repeat the write. Omit `apply_to_desktop` for read-only recovery, including while the desktop is busy. If presentation is pending, the response retains the committed receipt and explains what remains.

For a copy with loose Scourge or Inferno missiles, finish any pending edits and check `access.live_kestrel_cargo_presentation` on the managed attachment to the same profile. With `open_after_save` set to true, use local pilot and damage settings, reload off, strict skills and default spool. Pyfa uses **Open fit in new tab** for an ordinary selection. With that preference off, opening can replace the selected tab. Hold no modifier keys. If the copy’s Notes are null or cannot round-trip through Pyfa, check them with `capture_fit` and open the copy manually from the Ship Browser.

After `open_action` returns `opened`, check `inspect_live_tabs.active_fit_id` against `receipt.saved_fit_id`. Compare `capture_live_fit` with `capture_fit` for the first launcher and the ordered `revision.cargo` stacks. If the active hold differs, preserve any edits before restarting Pyfa. A receipt without an open request refreshes the Ship Browser and keeps the current tab selected.

A profile’s first File Exit can create the default `pyfaEOSSettings` file. Opening an upgraded profile can also add missing pilot skills. Either change can cause `saved_revision_changed` even when the fit’s damage is unchanged. Recapture the saved ID and check the current fit, pilot and settings before making another edit.

### Duplicate a saved fit

On the registered offline profile, use `copy_saved_fit` to duplicate the qualified independent Kestrel. Get the generation from `attach_profile` and the saved fit and pilot revisions from `capture_fit`. Supply those values with the original `fit_id` and a unique `operation_id`.

```json
{"profile":1,"profile_generation":"<generation>","fit_id":1,"expected_source_revision":"<saved_fit_revision>","expected_pilot_revision":"<pilot_revision>","operation_id":"copy-example-1"}
```

Each operation creates an independent fit named after the source with ` copy` appended, while allowing duplicate names. It preserves the saved notes, modules, fitted charges, empty slots and local pilot. The copy uses Pyfa's Uniform damage default. The supported fit has 13 module rows and a local pilot with default skill level 3 and Missile Launcher Operation at level 4. The receipt identifies the source, new saved fit and protected preimage. Retry identical inputs with the same operation ID or use `recover_save_receipt` to check a lost reply.

To organize a Kestrel carrying Scourge or Inferno Light Missiles, use `rename_saved_fit`, `edit_saved_fit_notes` and `copy_saved_fit`. Recapture after each change and pass the fresh revisions to the next action. Rename and notes leave the cargo rows in place. Duplication assigns new row IDs and preserves the separate stacks, including zero quantities. Call `capture_fit` with the new `saved_fit_id` to check the name, notes, fitted charges and ordered hold. The copy receipt can refresh the managed Ship Browser. Use [live selection](#selecting-a-saved-fit-in-live-pyfa) or the Ship Browser to open it.

Copy accepts source names up to 128 UTF-8 bytes and preserves the full suffix, so the copied name can reach 133 bytes. To duplicate a longer copy, first use `rename_saved_fit` to shorten its name to 128 bytes or fewer. Rename and delete accept existing names through 133 bytes.

### Edit notes on a saved fit

Close the managed desktop and use `edit_saved_fit_notes` on the registered offline profile. Select an independent saved Kestrel and supply the generation and revisions from `attach_profile` and `capture_fit`.

```json
{"profile":1,"profile_generation":"<generation>","fit_id":1,"expected_source_revision":"<saved_fit_revision>","expected_pilot_revision":"<pilot_revision>","operation_id":"notes-example-1","notes":"Keep Scourge in the first launcher.\nCheck the shield booster."}
```

Use text up to 64 KiB in UTF-8, `""` for empty text, or `null` for a SQL NULL note. A changed note advances the saved revision and returns the protected backup and durable receipt. An identical value returns `unchanged`. Retry identical requests with the same operation ID or call `recover_save_receipt` after a lost reply. Read the current notes with `capture_fit`.

### Select combat profiles for a saved fit

Close the managed desktop and attach the registered offline profile. Capture the qualified independent Kestrel with `combat_profiles: true`. Use `browse_combat_profiles` with the attachment ID for saved rows or omit it for built-ins. Pick each row by its library and ID. To compare before saving, merge the chosen rows' `values` objects into `metrics.profiles` and call `evaluate_fits` with `metrics.kind: "profiles"` and `pilots: ["captured"]` for the captured revision. An omitted side uses the captured selection. For a preview of clearing the target, use `"target": {}`.

Send the profile generation, saved fit revision and pilot revision to `select_saved_fit_combat_profiles`. Include each choice you want to change. Copy `expected_values` from the compared saved entry. Rufa checks these values within the save transaction.

```json
{"profile":1,"profile_generation":"<generation>","fit_id":1,"expected_source_revision":"<saved_fit_revision>","expected_pilot_revision":"<pilot_revision>","operation_id":"combat-selection-1","incoming_damage_pattern":{"source":"persisted","id":7,"expected_values":{"incoming_damage_weights":[0,0,100,0]}},"target":{"source":"clear"}}
```

Use `{"source":"built_in","id":-1}` in `incoming_damage_pattern` to select Uniform. Omit either field to keep that side. A changed selection returns the protected backup and durable receipt. Retry identical requests with the same operation ID or recover the receipt with `recover_save_receipt`. An exact match returns `unchanged` without a write, backup or receipt. Recapture with `combat_profiles: true` to check both saved selections. This write covers the capacitor example Kestrel with four active launchers loaded with Scourge Light Missiles, an active afterburner and an active shield booster. Use a saved custom local character whose effective skills are all level 5, with nullsec, character implants and no installed implants. Turn off Use global damage pattern and Factor Reload before comparing and saving.

### Change the EVE character linked to a saved pilot

Ask the player which Tranquility character they added in Pyfa. Note its EVE character ID. Close Pyfa and attach the registered offline profile. Choose a local pilot with `browse_saved_characters`. Check the links with `inspect_pyfa_character`.

```json
{"profile":1,"character_id":3,"include_esi_links":true}
```

`esi_links` lists stored associations across Pyfa installations. An empty list means there is no stored link. Use the player's EVE ID, distinct from the local pilot ID and `saved_account_id`. Preview the link with `edit_saved_character_roster`.

```json
{"operation":"preview","profile":1,"edit":{"kind":"link_esi","character_id":3,"eve_character_id":123}}
```

To switch from 123 to 124, set `eve_character_id` to 124 and include `"replace_eve_character_id":123` in the edit. To remove that link, preview `{"kind":"unlink_esi","character_id":3,"eve_character_id":124}`. If several installations have the same EVE character ID, use Pyfa to choose the account.

Check `esi_link_change.before` and `.after`. Commit the same edit with a new operation ID, the attachment's generation and the preview's roster revision.

```json
{"operation":"commit","profile":1,"edit":{"kind":"link_esi","character_id":3,"eve_character_id":123},"profile_generation":"<generation>","expected_roster_revision":"<roster_revision>","operation_id":"link-pilot-3"}
```

Recheck `esi_links` and confirm the selection in Pyfa's Character Editor. Only the association for the selected account's installation changes. Training and security status stay as saved until a [separate refresh](#refresh-a-linked-pilot). The link cannot confirm sign-in or give Rufa access to that account.

### Refresh a linked pilot

Close Pyfa. Start Rufa with the managed offline profile, backup directory and [EVE registration](#eve-account-connection-on-windows). Attach the profile. Ask the player to sign in through Rufa and match the connected EVE ID to the intended pilot's `esi_links`. For a linked pilot with default level zero and known skills, call `refresh_saved_character`.

```json
{"operation":"preview","profile":1,"character_id":3,"eve_character_id":123,"connection":"<handle>"}
```

Review `refresh.account`, `changes`, the resulting `pilot` and `refresh.security_status` with the player. Get Skills uses trained levels and clears omitted skills, including all training for an empty list. It skips Strict Skill Levels. If `refresh.security_issue` is present, the preview keeps the previous security status. Skip commit to discard this change.

To save the latest preview within five minutes on the same connection, use the attachment's generation, a new operation ID and the preview's `character_revision`.

```json
{"operation":"commit","profile":1,"character_id":3,"eve_character_id":123,"connection":"<handle>","profile_generation":"<generation>","expected_character_revision":"<character_revision>","operation_id":"refresh-pilot-3"}
```

Check the committed skills with `inspect_pyfa_character` and `include_security_status` set to true. Capture dependent fits again to see the new pilot. To recover a lost reply, repeat the commit with the same operation ID. An unchanged pilot needs no write. This operation leaves the saved link, Pyfa credentials and EVE account unchanged.

### Change a saved pilot’s security status

Close Pyfa and attach the registered offline profile. Choose an unlinked local Omega or Alpha pilot by ID with `browse_saved_characters`. Preview the change with `edit_saved_character_roster`.

```json
{"operation":"preview","profile":1,"edit":{"kind":"set_security_status","character_id":3,"value":4.25}}
```

Supply the Character Editor value from −10 through 5. Compare `security_change.before` and `after` using `stored_value`. The two-decimal `editor_display` can hide a difference. A saved null displays as zero and remains distinct from a stored zero. An exact match returns `unchanged` without a backup or receipt.

`inheriting_fit_ids` lists up to 64 saved fits assigned to this pilot that have no pilot security override. If `more_inheriting_fit_ids` is true, the change also applies to unlisted inheriting fits. The preview checks the complete set for changes at commit. Fit rows, overrides and pilot training stay intact. Turn off Use global character in Pyfa to use the saved assignments.

To save, repeat the edit with `operation` set to `commit`. Include the attachment’s `profile_generation`, the preview’s `roster_revision` as `expected_roster_revision` and a unique `operation_id`. Retry that exact request to recover the original backup receipt and original fit list. On retry, `saved_character_state` verifies the character only. Preview again to refresh the list. Read the current value with `inspect_pyfa_character` and `include_security_status: true`.

### Preview an Alpha or Omega clone switch

Attach the registered offline profile and use `browse_saved_characters` to choose a local pilot by ID. Preview the switch with `edit_saved_character_roster`.

```json
{"operation":"preview","profile":1,"edit":{"kind":"set_clone","character_id":3,"clone":"alpha"}}
```

The result includes the saved ID and name, the effective `pilot` for the proposal, and the raw `clone_change.before_alpha_clone_id` and `clone_change.after_alpha_clone_id`. [Compare the current and proposed pilots on the registered propulsion Kestrel](#alpha-and-omega-propulsion) before committing.

```json
{"operation":"commit","profile":1,"edit":{"kind":"set_clone","character_id":3,"clone":"alpha"},"profile_generation":"<generation>","expected_roster_revision":"<roster_revision>","operation_id":"pilot-3-alpha"}
```

Use `inspect_pyfa_character` to verify the saved clone and its training. The switch keeps the character ID, saved name, training rows, implants and fit assignments. To switch back, preview `"clone":"omega"`, then commit with that preview's revision and a new operation ID. Omega uses the saved null clone ID, so explicitly setting Omega on a legacy zero clone ID normalizes it to null. Selecting an already saved raw ID returns `unchanged`.

### Edit a saved pilot's implants

Close Pyfa and attach the registered offline profile. Use `browse_saved_characters` to choose a custom local pilot by ID. Inspect its physical rows with `inspect_pyfa_character` and `include_implants: true`. Preview an add with `edit_saved_character_roster`.

```json
{"operation":"preview","profile":1,"edit":{"kind":"add_implant","character_id":3,"type_id":13237}}
```

The supported types are Rogue Navigation NN-603 (`13237`) and High-grade Crystal Alpha (`20121`). An add saves an enabled implant. An occupied supported slot is replaced with a new physical row, including when the same type is already installed. `implant_change` gives the slot and the `before` and `after` rows. `after.implant_id` is null in the add preview and carries the saved ID after commit.

```json
{"operation":"commit","profile":1,"edit":{"kind":"add_implant","character_id":3,"type_id":13237},"profile_generation":"<generation>","expected_roster_revision":"<roster_revision>","operation_id":"pilot-3-navigation-add"}
```

For removal, use `{"kind":"remove_implant","character_id":3,"implant_id":6}` in the preview and commit, substituting the physical ID from inspection. The preview identifies the row to remove as `implant_change.before`. Commit uses the fresh preview's `roster_revision` and a new operation ID. Retry the exact commit after a lost reply for the protected backup receipt and original row IDs. `saved_character_state` reports whether that saved change still holds.

For the qualified [saved Kestrel propulsion comparison](#alpha-and-omega-propulsion), capture the fit with `propulsion: true` before and after the edit. Pass the first capture's `workspace` when recapturing. Evaluate both revisions with `pilots: ["captured"]` and `metrics: {"kind":"propulsion"}`. `revision.propulsion_context` identifies the saved pilot and fit implant rows, and the source selected for that fit.

### Select the pilot assigned to a saved fit

Close Pyfa and attach the registered offline profile. Use the independent capacitor example Kestrel with four loaded Scourge launchers, all ordered fitting slots, nullsec settings, character implants, Uniform incoming damage and no target. Turn off Use global character, Use global damage pattern and Factor Reload. Both the current and chosen pilots must be local custom Omega characters without implants or account associations. Their default skill level is zero, with nonzero levels limited to Missile Launcher Operation, Light Missiles and Drones.

Use `browse_saved_characters` to choose the destination ID. Equal names and equal effective training can refer to different saved characters. Call `inspect_pyfa_character` with that ID to get the revision of its committed record and training.

```json
{"profile":1,"character_id":6,"include_selection_revision":true}
```

To compare damage before assigning, capture the Kestrel, export its revision as EFT with `export_fit`, then import it into a workspace with `derive_fit` using `operation: import`. Pass the imported revision to `evaluate_local_fits` with the current and destination `pilot` values from `inspect_pyfa_character`.

For `select_saved_fit_pilot`, take `profile_generation` from `attach_profile`. Capture fit 1 with `capture_fit` and take `saved_fit_revision` and `pilot_revision` from `revision.source.capture`. Send the destination's `selection_revision` as `expected_selection_revision`.

```json
{"profile":1,"profile_generation":"<generation>","fit_id":1,"expected_source_revision":"<saved_fit_revision>","expected_pilot_revision":"<pilot_revision>","character_id":6,"expected_selection_revision":"<selection_revision>","operation_id":"pilot-selection-1"}
```

A changed assignment updates the fit's pilot reference and modification time and returns a protected backup and a durable receipt with `selected_pilot`. Retry identical inputs with the same operation ID, or use `recover_save_receipt` after a lost reply. Check `saved_revision_status` before relying on the receipt's saved state. Reselecting the current ID returns `unchanged`. Recapture the fit to verify `revision.source.capture.pilot_id`. Pass the new revision and, optionally, the original revision from the same workspace to `evaluate_fits` with `pilots: ["captured"]` to compare paper damage. To switch back, repeat the selection with fresh revisions, the original pilot ID and a new operation ID.

### Retire a saved pilot

Select the old pilot by ID using `browse_saved_characters`. In a managed offline profile, preview its deletion with `edit_saved_character_roster`.

```json
{"operation":"preview","profile":1,"edit":{"kind":"delete","character_id":3}}
```

Review `character_id`, the saved `name`, `pilot` training and the `deletion` details. `deletion.fit_ids` returns the first 64 referencing saved fit IDs in ascending order, and `more_fit_ids` indicates additional references. For supported fits, [select a replacement pilot](#select-the-pilot-assigned-to-a-saved-fit) with `select_saved_fit_pilot` and recapture each fit to verify the assignment. Preview again after those changes. Commit once the dependency list is empty, using the new preview's `roster_revision` as `expected_roster_revision`, the attachment's `profile_generation` and a unique `operation_id`.

Deletion removes the local pilot, its skill rows and up to 64 independently owned character implants. It supports local Omega and Alpha pilots and protects built-in presets and pilots with an account owner or link. A missing physical implant row or a physical implant shared with a fit or saved set blocks deletion. A successful commit returns `saved_character_state: "deleted"` and the protected pre-write backup receipt. After a lost reply, retry the exact commit to retrieve the receipt and check the current state. If the ID was reused, the original receipt returns `changed`.

To inspect the pre-delete roster, verify `backup_sha256` against the `backup_id` file in the registered backup directory and open a copy as `saveddata.db` in a separate compatible profile. For whole-profile recovery, close Pyfa and hold the managed profile lease, preserve the displaced database and journal files, then attach again after restoring the backup.

### Delete and restore a saved fit

On the registered offline profile, call `capture_fit` for the saved ID you want to remove. Pass the same selection and revision fields as [Duplicate a saved fit](#duplicate-a-saved-fit) to `delete_saved_fit`. Give the deletion its own operation ID.

```json
{"profile":1,"profile_generation":"<generation>","fit_id":2,"expected_source_revision":"<saved_fit_revision>","expected_pilot_revision":"<pilot_revision>","operation_id":"delete-variant"}
```

The independent Kestrel uses the same 13 positions and local pilot as duplication. The hold can be empty or contain up to 128 Scourge and Inferno Light Missile stacks. Rufa verifies a protected backup before deleting the fit, its modules and every cargo row. The receipt records the deleted ID, name and revision. After a lost response, use `recover_save_receipt` to check that the fit is still absent.

To restore this Kestrel, use `recover_deleted_fit` with the **deletion** operation ID as `original_operation_id`. Keep the same profile generation and supply a fresh operation ID.

```json
{"profile":1,"profile_generation":"<generation>","original_operation_id":"delete-variant","operation_id":"restore-variant","open_after_save":true}
```

Recovery restores the original row IDs, launcher charges and ordered stacks, including duplicates and zero quantities. Later changes to other fits stay in place. A reused row ID, a changed pilot or settings, or a changed backup blocks recovery. Retry identical inputs with the same operation ID. An empty-hold Kestrel can also use a qualified create or replacement receipt with an attested preimage.

For a Kestrel with loose missiles, attach to managed Pyfa on this profile and check `access.live_restored_kestrel_presentation`. Call `recover_save_receipt` with the **restore** operation ID and `apply_to_desktop: true`. An open request uses the [same tab and Notes rules as a saved copy](#saving-a-fit). Otherwise Pyfa refreshes the browser and keeps the selected tab. Check the active ID with `inspect_live_tabs` and compare `capture_live_fit` with `capture_fit`.

For a saved Caracal, use `capture_fit` with `combat_profiles: true`. Select the exact ID even when a copy shares its name. Use built-in All 5, Uniform incoming damage and no target. Rufa accepts high security with fit implants and the [new-fit defaults](#saving-a-fit). Keep all 17 positions. Use an empty hull or fit only Rocket Launcher I with optional Mjolnir Rockets. The hold can contain up to 128 Mjolnir Rocket stacks.

Use the same deletion fields as for the Kestrel. A creation or copy receipt cannot restore a deleted fit. Check the original ID, launcher states, loaded rockets, separate stacks and notes with a new capture.

The registered offline profile also supports deleting the authentic archived All 5 Vexor with its qualified 16 physical module rows, loaded rail, cargo and one five-Hobgoblin group. Capture it with `combat_profiles: true`, then supply the captured source and pilot revisions with the same fields shown for copying. Rufa checks the saved graph, pilot, settings and relationships before deletion.

```json
{"profile":1,"profile_generation":"<generation>","fit_id":1,"expected_source_revision":"<saved_fit_revision>","expected_pilot_revision":"<pilot_revision>","operation_id":"vexor-delete-1"}
```

For a Caracal or Vexor, pass the deletion operation ID to `recover_deleted_fit`. Set `open_after_save` to `true` to request selection when you return to Pyfa.

```json
{"profile":1,"profile_generation":"<generation>","original_operation_id":"vexor-delete-1","operation_id":"vexor-restore-1","open_after_save":true}
```

The fit is restored offline. To apply the recorded choice, start managed Pyfa on the same profile. Check `access.live_restored_caracal_presentation` or `access.live_restored_vexor_presentation` in `attach_profile`. Finish pending edits and use local pilot and damage choices. Pass the **restore** operation ID to `recover_save_receipt` with `apply_to_desktop: true`. With `open_after_save: false`, this refreshes the Ship Browser and keeps the selected tab.

After an open, match `active_fit_id` in `inspect_live_tabs` to the receipt’s `saved_fit_id` and compare `capture_live_fit` with `capture_fit`. For a Vexor, check the deployed drone count to distinguish the original from its copy. If opening could rewrite Notes or the desktop lacks support, check the saved Notes with `capture_fit` before opening the fit manually from the Ship Browser.

### Live replacement

For live replacement within the bounded Kestrel scope, check `access.replace_active_fit` in the attachment, capture the active fit and inspect its `save_base`. An eligible base supplies `saved_fit_revision` and `pilot_revision`. Derive a candidate that changes only the first launcher's charge between types 210 and 211. The supported pilot is clean, with default skill level 3 and Missile Launcher Operation at level 4. The fit must be independent of projected and command relationships.

Call `save_fit` with `mode: replace`, the candidate workspace and revision, the captured fit ID, the two revisions from `save_base` and the original `effective_revision`. Supply the registered generation and a unique operation ID. The replacement keeps the fit ID and name and adds a Pyfa Undo entry. Check persistence and desktop visibility separately. A conflict leaves the candidate available. Retry identical inputs with the same operation ID or recover the receipt if the outcome is uncertain.

```json
{"mode":"replace","profile":1,"profile_generation":"<generation>","workspace":1,"revision":2,"source_fit_id":1,"expected_source_revision":"<save_base saved_fit_revision>","expected_pilot_revision":"<save_base pilot_revision>","expected_effective_revision":"<capture effective_revision>","operation_id":"replace-example-1","open_after_save":false}
```

To recover a deleted Kestrel, close the managed desktop and [restore it offline](#delete-and-restore-a-saved-fit). The server registers one managed profile or desktop at a time.

## EVE account connection on Windows

To read skills and saved fittings for an EVE character, register a Rufa application with CCP. Give Rufa a JSON file containing its public client ID and the exact registered loopback callback. Replace both placeholders with the registered values.

```json
{"client_id":"<Rufa client ID>","redirect_uri":"http://127.0.0.1:<registered-port>/esi/callback"}
```

The registration file has no client secret. Start the server with `--esi-registration PATH` after any existing deployment flags, using the registration file as `PATH`.

```powershell
rufa mcp --eve-db PATH --esi-registration PATH
```

Call `begin_esi_connection` and present its `sign_in_url` to the player. On the computer running Rufa, the player opens that page, chooses the access to grant and signs in on EVE Online. The player enters EVE account credentials on CCP's site. Use `get_esi_connection` with the returned `attempt` to check progress. The attempt expires after five minutes. Use `cancel_esi_connection` to cancel an unfinished attempt.

To find a connected character without an attempt handle, call `get_esi_connection` with `{"operation":"list"}`. The `connections` list shows each active handle in this session with its character ID, name, server and granted scopes. Match by ID. Two sign-ins for the same character have separate handles. Listing makes no EVE request. A read can require a new sign-in.

After consent, use the returned `connection` with `read_esi_character` and choose `skills`, `fittings` or `security_status`. The default scopes are `esi-skills.read_skills.v1` and `esi-fittings.read_fittings.v1`. Skills include trained and active levels. Use trained levels for fit skill requirements. The opt-in `security_status` resource returns the connected character's unrounded remote value in `data.security_status`. It does not update the saved Pyfa character. With the default configuration, tokens stay in memory for that Rufa process. `release_esi_connection` removes the local connection and its tokens. The player can revoke consent through EVE Online.

A character with no saved fittings returns an empty list. To compare an existing fitting, select the character that owns it during sign-in. Use `derive_fit` for a supported Kestrel, Caracal, Vexor or Thanatos. [Offline ESI import](#in-memory-mcp-preview)

### Remember a read-only EVE account on Windows

The player chooses a local slot for one character. Use 1–32 lowercase ASCII letters, digits or hyphens. Each launch selects one slot. Omit both options to keep the ordinary session-only behavior.

```powershell
rufa mcp --eve-db PATH --esi-registration PATH --esi-remember pilot
rufa mcp --eve-db PATH --esi-registration PATH --esi-remember pilot --esi-check-on-start
```

The first command enables manual resume. Use `begin_esi_connection` for an empty slot. When `remember_grant` is true, tell the player that continuing saves read-only access for this Windows user. Only continue with the player's consent. A registration with fitting changes enabled cannot be used for either command.

The second command also checks the selected account in the background at launch. Use it only if the player opts in to that check. Removing `--esi-check-on-start` stops the checks on future starts and keeps manual resume available. The check contacts EVE for a fresh authorization. It never opens a browser, reads skills or fittings, attaches a profile or creates a session handle.

Call `get_esi_connection` with `{"operation":"list"}`. Use an existing handle from `connections` first. The optional `startup_check` field is present only on launches that requested the check.

| Result | What to do without a handle |
| --- | --- |
| `checking` | Wait and list again. Other tools remain available. |
| `ready` | Call `resume_esi_connection` with `{}`. It uses the fresh result once. |
| `unchecked` | The result expired or was consumed. Resume explicitly to check again. |
| `temporarily_unavailable` | Retry resume later. |
| `sign_in_required` | Ask the player to sign in again. |

Use the new handle for reads. Releasing the handle closes the session and leaves manual resume available. With player approval, `forget_esi_connection` with `{}` stops a pending check, disconnects this slot and removes local access. Revoking consent through EVE Online is a separate choice. Pyfa and Rufa development accounts stay separate.

### Post a fitting with player consent

The example registration above gives read access only. To allow changes, enable `esi-fittings.write_fittings.v1` for the Rufa application and add `"allow_fitting_writes": true` to its JSON file. Restart the server. The player can still choose **Read skills and saved fittings**. Choose **Also allow fitting changes** to grant write access for this session. EVE's permission also covers deleting fittings.

Use `get_esi_connection` to check the character ID, handle and granted scopes. Call `manage_esi_fittings` with an ESI-exportable revision. Set `loaded_charges` to include or omit loaded ammunition.

```json
{"action":"preview_post","connection":"<handle>","character_id":123,"workspace":1,"revision":1,"loaded_charges":true}
```

Review the character, name, description and items with the player. The preview uses EVE location names such as `HiSlot0` and `Cargo`. Only after approval, send the returned confirmation on the same connection within five minutes.

```json
{"action":"post","connection":"<handle>","character_id":123,"confirmation":"<preview handle>"}
```

Check `status: "created"` and the returned `fitting_id`. To recover a missed reply, repeat the same confirmation while it is valid. If the outcome is unknown or the confirmation has expired, check the character’s saved fittings in EVE before preparing another request.

### Delete saved EVE fittings

Use the same write-enabled connection and `manage_esi_fittings`. Select the character and fitting by ID. Names can repeat. Preview one fitting or all the character’s saved fittings.

```json
{"action":"preview_delete","connection":"<handle>","character_id":123,"fitting_id":17}
```

```json
{"action":"preview_delete_all","connection":"<handle>","character_id":123}
```

Review every returned fitting with the player. Use `cancel_preview` with the connection, character ID and confirmation to discard a pending preview. After approval, confirm the exact selection within five minutes. For a single fitting, repeat its ID.

```json
{"action":"delete","connection":"<handle>","character_id":123,"fitting_id":17,"confirmation":"<single preview handle>"}
```

For the whole list, use `delete_all` with the confirmation from `preview_delete_all`. Omit `fitting_id`. Rufa can preview up to 256 fittings at once. It checks the selection again before deletion. EVE can return cached lists, so check for recent changes in the game first.

EVE processes each deletion separately. Rufa stops on the first problem. Check `deleted` for confirmed IDs. If the status is `delete_stopped`, check `issue`, `refused`, `unconfirmed` and `unattempted`. For example, if EVE confirms 31 and stops responding on 17, Rufa reports 31 deleted, 17 unconfirmed and the rest unattempted. Repeat the original confirmation on the same active connection to recover a missed reply within five minutes of preview creation. After expiry or an uncertain result, check the character in EVE before preparing another change.

### Compare projected targeting modules

Import `describe_environment.capacitor.example_eft` with `derive_fit` or register the same charged Kestrel. Use the returned workspace and revision IDs to add up to three projected dampeners or painters. This example adds a range-scripted Remote Sensor Dampener II at 10 km to revision 1.

```json
{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"add_projected_module","type_id":1969,"charge_type_id":29015,"range_m":10000}]}
```

Change scripts, state or range, or remove a row by `module_index`. Evaluate the resulting candidate-owned revisions with `revision_incoming_targeting` and All 5. Keep the original revision for comparison and export. The supported distance is unset or 10,000 m. These projections cannot be saved to a profile.

```json
{"workspace":1,"revisions":[1,2],"pilots":["all_5"],"metrics":{"kind":"revision_incoming_targeting"}}
```

To try another projected module, use `inspect_catalog_item` on the current type. Choose a dampener or painter from `variation_type_ids`. This example changes the range-scripted dampener to Remote Sensor Dampener I.

```json
{"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_projected_module_variation","module_indices":[0],"type_id":1968}]}
```

Select positions from `revision.projected_modules`, with the clicked row first. Pyfa changes selected rows in that family and appends replacements from highest original index to lowest. A replacement keeps its script and state and clears its distance. Use `changes[].replacements` to follow the old and new module indices. Check `other_family_indices` and `already_selected_indices` for unchanged rows. If nothing changes, the same revision is returned.

For Pyfa's Alt or Ctrl action, supply one index and `"all_similar":true`. This includes modules with the same effects in the same family. A Target Painter II selection skips a Republic Fleet Target Painter in this mode. To change both, select their two indices explicitly.

### Compare Spoolup Cycles on a projected repairer

Use a fresh copy of the same charged Kestrel. To compare a Heavy Mutadaptive Remote Armor Repairer I without a source ship, call `derive_fit` with the returned workspace and base.

```json
{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"add_projected_module","type_id":49770,"range_m":7500}]}
```

In a second call, select the repairer by `module_index` in `revision.projected_modules`.

```json
{"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_projected_module_spool_cycles","module_index":0,"cycles":4}]}
```

Call `evaluate_fits` with both revisions. The 50% default gives eight cycles. The child stays at four. Compare `effective_cycles`, `remote_incoming_per_s.armor` and `effective_armor_repair_hp_per_s`.

```json
{"workspace":1,"revisions":[2,3],"pilots":["all_5"],"metrics":{"kind":"revision_incoming_repair","spool_scale":0.5}}
```

Choose 0 to 15 cycles or set `cycles` to `null` to follow `spool_scale` again. Use 0, 0.5 or 1 (default). Keep up to three repairers together on a separate branch from targeting modules. Set an active or offline state and a whole distance in meters, or use `null` to clear the distance. At 10,500 m the repairer still works. At 10,501 m it contributes zero. Keep the unprojected EFT parent for export. You cannot save a projected revision. For a fitted Zarmazd with ship bonuses, use the fleet comparison.

### Compare projected drones on the same Kestrel

For a single comparison, use `evaluate_fits` with `{"kind":"incoming_ecm","active_drones":5,"range_m":7500}` in `metrics`. To compare several distances in one call, start from the charged `describe_environment.capacitor.example_eft` import or its registered equivalent with no projected modules. Derive two children with `derive_fit`, substituting the returned IDs.

```json
{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_projected_drones","type_id":23707,"active_drones":5,"range_m":7500}]}
```

```json
{"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_projected_drones","type_id":23707,"active_drones":5,"range_m":7500.01}]}
```

Each edit replaces the one stack of one to five active ECM drones. Choose Hornet EC-300 (23707), Vespa EC-600 (23705) or Wasp EC-900 (23473). Omit `range_m` for an unset distance. Use `{"edit":"set_projected_drone_variation","type_id":23705}` to change type and keep the count. A type change clears the distance. Check `revision.projected_drones` and call `evaluate_fits` with the parent and both children.

```json
{"workspace":1,"revisions":[1,2,3],"pilots":["all_5"],"metrics":{"kind":"revision_incoming_ecm"}}
```

The first and last revisions both give zero jam chance. The parent reports zero drones and zero meters. The last child still has five drones. Only the middle revision gives about 32.56%. Use `{"edit":"remove_projected_drones"}` to clear the stack.

### Add projected Scarab squadrons

Start with the same Kestrel or a child with ECM drones. This example adds a full Scarab I squadron, reduces it to two fighters and sets its distance to 5 km.

```json
{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"add_projected_fighter","type_id":40345},{"edit":"set_projected_fighter_quantity","stack_index":0,"quantity":2},{"edit":"set_projected_fighter_range","stack_indices":[0],"range_m":5000}]}
```

Use `revision_incoming_ecm` and All 5 as above. Two Scarab Is in one squadron give about 36.36% jam chance against the clean Kestrel. Two separate squadrons with one fighter each give about 33.06%.

- Add up to eight squadrons of Scarab I (40345), Scarab II (40569) or Caldari Navy Scarab (83592). Each starts active with three fighters and ECM selected. A quantity over three gives a warning and uses three. Zero removes the squadron.
- Read zero-based positions in `revision.projected_fighters`. Use `{"edit":"toggle_projected_fighter_ability","stack_indices":[0],"effect_id":6437}` to switch ECM. The first selected row determines the new setting for all selected rows. Microwarpdrive (6441) does not jam the recipient. Use `set_projected_fighter_active` to stop or restart a squadron without changing its selections.
- Use `{"edit":"set_projected_fighter_variation","stack_indices":[0],"type_id":40569}` to change type. Changed rows move to the end with their quantities and ability choices. Check `replacements` for new positions and set their distances again.

Use the original Kestrel or remove all projected fighters and drones before local edits or export. The projections stay in the workspace. `inspect_pyfa_character.fit_requirements` checks the Kestrel and its own equipment.

## License

Rufa is licensed under the GNU Affero General Public License, version 3 or later (`AGPL-3.0-or-later`), matching Refine core. Refine’s copyright notice is retained in the license file. The managed Pyfa runtime is separately licensed under `GPL-3.0-or-later`. [Rufa license](LICENSE) · [Refine license](https://github.com/naivej/refine/blob/72e3b045e59ddd118e45d129b568caf491e87e72/LICENSE) · [Pinned Pyfa license](https://github.com/pyfa-org/Pyfa/blob/3cc02d7950dae3059b32614212d889277d332d65/LICENSE)

Provide the matching Corresponding Source alongside each executable download at no extra charge. Include the build and installation materials for that executable and retain the applicable third-party license texts and notices. [AGPLv3 sections 1 and 6](https://www.gnu.org/licenses/agpl-3.0.html)
