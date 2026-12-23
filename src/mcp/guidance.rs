//! Instructions and copyable examples published with the fitting tools.

pub(super) const DERIVE_FIT: &str = r#"Create, import, register or branch immutable fits. Reuse the returned workspace and revision IDs in place of the examples. Omit workspace on import, create or register to start a new one. An edit applies 1–8 steps in order and publishes one child or fails. Positions are zero-based and refer to the state after the preceding step. Copy a revision into its own workspace with {"operation":"fork","workspace":1,"base":2}. Release unused workspaces. Each session holds 8 workspaces with up to 32 revisions each.

Imports
For EFT use {"operation":"import","inputs":["[Kestrel, Test]\n\nScourge Light Missile x100\n"]}. Supply up to 8 inputs. EFT and Config text allow 4 KiB and 32 lines per fit. Mix exact English, French, Japanese, Korean, Russian and Chinese names. Resolve ambiguous names to IDs and use English. Auto detects EFT, DNA, fitting links, XML and offline ESI. Select eft_cfg explicitly for Config text. Check each result in order for omissions, warnings and fitting_diagnostics. Imported overages remain inspectable.
For Vexor EFT use {"operation":"import","inputs":["[Vexor, Test]\n\nDamage Control I /offline\n\n10MN Afterburner I /offline\n\nDual 150mm Railgun I, Antimatter Charge M /offline\n\nHobgoblin I x3\nHobgoblin I x2\n\nAntimatter Charge M x200\n"]}. The merged bay stack starts stowed. Deploy up to five with set_drone_active_quantity. A Caracal can load Mjolnir Rocket (2512) into Rocket Launcher I (10629) in high slots 0–4. EFT preserves loaded ammunition. DNA and fitting links put known charges in cargo. Use import_fit_files for Config sections or XML and Config notes.
For ESI use {"operation":"import","format":"esi","inputs":["{\"name\":\"Example\",\"ship_type_id\":602,\"description\":\"Spare launchers\",\"items\":[{\"flag\":\"HiSlot0\",\"quantity\":1,\"type_id\":499},{\"flag\":\"Cargo\",\"quantity\":7,\"type_id\":499}]}"]}. Serialize one fit per input. Launchers arrive unloaded. Notes and loose cargo survive. Check esi_named_cargo_preserved and esi_fighter_quantity_preserved for rows that differ from Pyfa.
To preserve an observed active Helios with its bandwidth diagnostic, use {"operation":"import","format":"eft_cfg","ship_type_id":11172,"inputs":["[Observed]\nWarp Core Stabilizer I\nDrones_Active=Hobgoblin I,1\n"]}.

Racks
Create with {"operation":"create","title":"Example","ship_type_id":587}. Install modules unloaded with install_module, then load a Rifter launcher with {"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_charge","slot":"high","slot_index":2,"charge_type_id":2512}]}. The Rifter has three highs and two launcher hardpoints. To online an offline extender use {"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_state","slot":"med","slot_index":0,"state":"online"}]}. Edits that introduce or worsen an audited limit fail by default. To inspect an overage set enforce_rufa_limits=false on one edit batch and read warnings. Pyfa restrictions still apply. Repair a child and compare it with its parent.
Use describe_environment.local_fitting for supported registrations, states, pilots and slots. Explicitly select sparse positions. Kestrel launcher heat uses set_state with overheated. For a variation, check inspect_catalog_item.variation_type_ids and edit physical slots in the clicked family. For a Tengu, install the replacement in its existing subsystem position. Select a bare Confessor stance with {"edit":"set_tactical_mode","mode_type_id":34321}.
For Vedmak Spoolup Cycles, register {"operation":"register","title":"Vedmak spool","fit":{"ship_type_id":47270,"modules":[{"type_id":47273,"charge_type_id":47886,"slot_index":0,"state":"active"}]}}. Set cycles with {"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_module_spool_cycles","slot":"high","slot_index":0,"cycles":2}]}. Use 0–31 on the Vedmak or 0–15 on the Zarmazd. Null clears the local override. An explicit value equal to the fit default still overrides it.
For Rupture armor use {"edit":"set_reactive_armor_pattern","slot":"low","slot_index":0,"pattern":"do_not_adapt"}. Use fit_pattern to inherit the fit's weights. Select Astrahus security with set_system_security. Set Pacifier pilot security with {"edit":"set_pilot_security","value":2} or null to inherit.

Cargo and bays
Use add_cargo for a quantity increment and set_cargo_quantity for an absolute count. Zero removes the row. To replace cargo variations, remove and add matching rows in displayed order. Replacement quantities merge into the target type. For a rack swap use {"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_cargo_quantity","type_id":8089,"quantity":1},{"edit":"add_cargo","type_id":499,"quantity":1},{"edit":"set_module_variation","slot":"high","slot_index":1,"type_id":8089}]}. Check cargo, charges and physical positions on the child. Paste cargo with {"operation":"edit","workspace":1,"base":1,"edits":{"cargo_text":"Scourge Light Missile x2\nInferno Light Missile x0"}} or bay rows with {"workspace":1,"base":1,"operation":"edit","edits":{"bay_text":"Hobgoblin I x2\nWarrior II x1"}}. Cargo merges repeats. Bay lines append separate stowed rows.
Drone-only Dominix (645) supports 64 stacks and 256 drones of types 2454, 2456, 2486 or 2488. Use add_drone for a stowed stack, set_drone_quantity to resize, clone_drone_stack to copy deployment, split_drone_stack below the stack size or merge_drone_stacks for matching types. remove_drone_stacks takes stowed units first. A merge uses the target mutation roll.
For Helios deployment, use the qualified travel fit. Apply {"edit":"set_drone_active_quantity","stack_index":0,"active_quantity":1}. Zero stows the drone. Check bandwidth and the affected stack before increasing deployment.
For the Thanatos fit in describe_environment.local_fitting, register {"operation":"register","title":"Firbolgs","fit":{"ship_type_id":23911,"modules":[],"fighters":[{"type_id":23059,"quantity":3,"active":false}]}}. Launch with {"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_fighter_active","stack_index":0,"active":true}]}. Disable missiles with {"operation":"edit","workspace":1,"base":2,"edits":[{"edit":"set_fighter_ability","stack_index":0,"effect_id":6431,"active":false}]}. Stowing preserves ability selections. Use set_fighter_quantity to resize to 1–6 or remove at zero. To register an empty fighter bay omit fighters. Add to an empty revision with {"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"add_fighter","type_id":23059}]}. A new squadron stays stowed when all three light slots are occupied. For Firbolg variations check replacements and result indices before further edits.

Mutations
For a Hobgoblin I use {"edit":"set_drone_mutation","stack_index":0,"mutation":{"base_type_id":2454,"mutaplasmid_type_id":60461,"attribute_values":{"64":1.8}}}. Specify absolute values. Check mutation_clamp and use result_index after conversion or reversion. Use randomize_drone_mutation and reuse returned draws to replay. Reset with reset_drone_mutation. For a Kestrel with Warp Scrambler II use {"edit":"set_module_mutation","slot":"med","slot_index":0,"mutation":{"base_type_id":448,"mutaplasmid_type_id":47730,"attribute_values":{"54":10600}}}. Empty attribute_values resets the roll. Null mutation reverts it.
For one linked item use edits.dynamic_item. Replay offline with {"dynamic_item":{"source":"provided","link":"<url=showinfo:47732//12345>Abyssal Warp Scrambler</url>","type_id":47732,"item_id":12345,"response":{"source_type_id":448,"mutator_type_id":47730,"dogma_attributes":[{"attribute_id":54,"value":10600}]}}} as edits. With source eve, the first linked item's numeric IDs go directly to public EVE Tranquility without sign-in, a proxy or a Pyfa profile. Links allow 4096 UTF-8 bytes and 32 lines. Provide 1–512 attributes. Check skipped, repeated and clipped values. Ordinary paste stays offline.

Projections and pilot equipment
Import describe_environment.capacitor.example_eft or register the same charged Kestrel. Add ECM drones with {"edit":"set_projected_drones","type_id":23707,"active_drones":5,"range_m":7500}, a Scarab squadron with {"edit":"add_projected_fighter","type_id":40345} or a projected module with {"edit":"add_projected_module","type_id":1969}. Read back projected_drones, projected_fighters and projected_modules before editing indices. Use the revision_incoming metrics in evaluate_fits. For projected armor repair select 0–15 cycles or null.
For a Crystal Kestrel use {"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"add_implant","type_id":20161}]} or apply_saved_implant_set. Adding a fitted implant selects fit-local implants. Reuse the parent for the captured character source. On a qualified Kestrel or Merlin use {"edit":"add_booster","type_id":9950} and check the effective booster and side effects. Use inspect_catalog_item for variation families."#;

pub(super) const EVALUATE_FITS: &str = r#"Compare workspace revisions with {"workspace":1,"revisions":[1,2],"pilots":["all_0","all_5"]}. Send 1–8 revisions and 1–3 pilots. Omit metrics for fitting. Use captured for saved or live state. Inspect each variant's outcome, issue and settings. The summary gives settings shared by successful fitting comparisons. Mixed fields use per_revision or null for factor_reload. Check revision.source.capture.settings. Recapture after editing the saved character or desktop fit. Use evaluate_local_fits for explicit local pilots or a large shortlist.

Captured and fitted state
For a saved Crystal Kestrel captured with crystal_implants=true or a Pacifier captured with combat_profiles=true use {"workspace":1,"revisions":[1,2],"pilots":["captured"],"metrics":{"kind":"shield_repair"}}. Check the selected implant source or effective pilot security. A saved Kestrel with Factor Reload on requires fitting and the captured pilot. Use metrics {"kind":"propulsion"} after a propulsion capture. For a Vexor, capture both deployment states in one workspace and compare with the captured pilot.
For Kestrel Heat use {"workspace":1,"revisions":[1,2,3],"pilots":["all_5"],"metrics":{"kind":"rack_heat"}} with three Scourge-loaded launchers in high slots 0–2. For Kestrel or Caracal magazines use {"workspace":1,"revisions":[1,2],"pilots":["all_5"],"metrics":{"kind":"fitted_ammunition"}}. Compare effective types, charge counts and cargo after each swap. Request include_modifiers for the active launcher-only All 5 Kestrel with an empty hold. Use combat_profiles=true and captured for saved ammunition. Compare booster_effects on the example Kestrel or Merlin. Use fitted_booster_effects to include durations, states, slots and side effects.

Capacitor, damage and projections
Start with describe_environment.capacitor.example_eft or its schedule_fits. Use metrics {"kind":"capacitor","trace":{"starting_cap_gj":200,"through_s":60}} for post-activation [seconds,GJ] points through the inclusive end. Omit trace for a summary. The Vedmak trace spans up to 120 seconds. Stored module cycles override the requested spool. Use profiles to compare HP, EHP and damage before and after resistance. Damage arrays use EM, thermal, kinetic and explosive order. Compare a bombing table with {"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"bombing"}} or a wormhole effect with {"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"c5_pulsar"}}.
For the charged Kestrel compare incoming ECM with {"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":{"kind":"incoming_ecm","active_drones":5,"range_m":5000}}. Use revision_incoming_ecm for drones or squadrons stored on the revision, revision_incoming_targeting for projected modules and {"kind":"revision_incoming_repair","spool_scale":0.5} for armor repair. An explicit row cycle count overrides spool_scale.

Graphs
Put the graph options beside kind in metrics. See describe_environment.graphs for qualified fits, pilots and sample limits. Range uses metres and time uses seconds. Use metrics {"kind":"graph","series":"shield_recharge_ehp_per_s","samples_pct":[0,25,50,100]} for a recharge curve. For simulated capacitor_amount_gj use x_axis time and simulated true, with samples_s or plot_range_s in 0–3600. A null marker is outside the simulated events.
For Vedmak damage at stored Spoolup Cycles use {"workspace":1,"revisions":[1,2,3],"pilots":["all_5"],"metrics":{"kind":"target_damage_graph","target":{"radius_m":25,"signature_m":38,"speed_m_per_s":350,"angle_deg":90},"distances_m":[10000,18648.4375,18649.6875]}}. For a Kestrel missile target sweep use metrics {"kind":"missile_target_graph","target":{"radius_m":25,"signature_m":38,"speed_m_per_s":350,"angle_deg":90},"axis":"speed_m_per_s","series":"dps","samples":[0,350,700],"plot_range":[0,1000]}. For missile_time_graph provide target and target_resistances explicitly. application_profile compares dps or volley. For Firbolg damage use a typed All 5 Thanatos with {"kind":"fighter_range_graph","ranges_m":[100000,375000,375001],"target_speed_percent":85,"factor_reload":true}. The default target is a bare All 5 Kestrel. Select a supported target_revision in the same workspace to override it.

Fleet
Send a fleet in place of revisions and pilots. For two projected Zarmazds and an independent swap try {"workspace":1,"fleet":{"ships":[{"id":"source","revision":1,"pilot":"all_5"},{"id":"target","revision":2,"pilot":"all_5"}],"links":[{"kind":"armor_repair","source":"source","recipient":"target","range_m":7500,"active":true,"amount":2}],"swaps":[{"ship_id":"source","revision":3}]}}. Read the base variant first, then each single swap from that base. Use unique ship IDs, at most 6 ships, 8 links and 4 swaps. Check projection_adjustments for zero or capped amounts. See describe_environment.fleet for stasis_web, hull_repair, command boosts and attack scenarios. remote_incoming_per_s gives Pyfa's displayed repair rate before recipient capacity and repair impedance. Incoming transfer to a Moros includes exact fitted capacitor impedance.
For Basilisk Remote Repairs use {"workspace":1,"remote_repair_graph":{"revision":2,"pilot":"all_5","ranges_m":[0,30000,80000],"ignore_lock_range":false}} or {"workspace":1,"remote_repair_time_graph":{"revision":2,"pilot":"all_5","series":"total","distance_m":null,"ignore_lock_range":false,"samples_s":[0,8,40],"plot_range_s":[0,80]}}."#;

pub(super) const EVALUATE_LOCAL_FITS: &str = r#"Compare 1–128 inline fits or revision references with explicit pilots. Keep each complete request below 256 KiB. Split large fits across calls. For saved or live state use evaluate_fits. Check describe_environment.local_fitting for supported equipment and positions.
Set pilot once for the batch or on each candidate. A candidate's pilot replaces the entire batch pilot. Read each variant's pilot when present and otherwise use the result's pilot. For two Rifter revisions use {"pilot":{"default_skill_level":5,"skill_levels":{}},"candidates":[{"workspace":1,"revision":1},{"workspace":1,"revision":2}]}. For a shortlist use {"columns":["paper_dps","powergrid_free_mw","cpu_free_tf"],"candidates":[{"fit":{"ship_type_id":602},"pilot":{"default_skill_level":5,"skill_levels":{}}}]}. Read metrics.values in column order. Null means unavailable. Omit columns for full metrics. Match results by index, review fitting_issues, missing_skills and fitting_diagnostics, and retry only failed inputs. Examples of issue codes include unknown_type_id for missing item IDs and expected_ship for a non-ship hull.

Fitting and travel
Omit metrics for fitting. Use explicit slot_index for sparse racks. Compare physical positions and charge IDs in modules, cargo_m3 as [used,capacity], paper_dps and paper_volley_hp. The Helios reports travel and active drone bandwidth. For a Tholos set target_hp from 0 to 100000 per candidate or omit it for an unbounded target. Compare pure damage. For Vedmak Spoolup Cycles use {"spool":{"kind":"spool_scale","amount":0},"candidates":[{"workspace":1,"revision":1,"pilot":{"default_skill_level":5,"skill_levels":{}}},{"workspace":1,"revision":2,"pilot":{"default_skill_level":5,"skill_levels":{}}}]}. Stored module cycles override the fit-wide spool.
Use propulsion for a Kestrel with an active afterburner and online cloak. Pass complete pilots from inspect_pyfa_character to compare speed and afterburner cycles. Use tactical_mode for a bare All 5 Confessor, warp_scramblers for the qualified Kestrel and mining for a Procurer.

Tanks and bays
Use shield_repair for a Crystal Kestrel, Bastion Golem, Cyclone or Pacifier. Compare Pacifier security with {"metrics":"shield_repair","candidates":[{"fit":{"ship_type_id":44993,"modules":[{"type_id":399}]},"pilot":{"default_skill_level":5,"skill_levels":{}},"pilot_security":{"character":4.25}},{"fit":{"ship_type_id":44993,"modules":[{"type_id":399}]},"pilot":{"default_skill_level":5,"skill_levels":{}},"pilot_security":{"character":4.25,"override":0}}]}. For the Cyclone compare reinforced, sustained and peak passive repair. Set factor_reload=true where supported to include reload in sustained repair or DPS.
Use nonnegative incoming_damage_weights in EM, thermal, kinetic and explosive order. Include a positive weight or omit the field for uniform damage. For a kinetic Rupture use {"candidates":[{"fit":{"ship_type_id":629,"modules":[{"type_id":4403},{"type_id":3530}]},"pilot":{"default_skill_level":5,"skill_levels":{}},"incoming_damage_weights":[0,0,100,0]}]}. For per-unit drone survival use {"metrics":"bay_survival","candidates":[{"fit":{"ship_type_id":645,"modules":[],"drones":[{"type_id":2454,"quantity":3,"active_quantity":1},{"type_id":2488,"quantity":2,"active_quantity":0}]},"pilot":{"default_skill_level":5,"skill_levels":{}},"incoming_damage_weights":[100,0,0,0]}]}. Match rows by stack_index. Use fitting for deployed damage, squadron abilities and separate fighter bay and cargo volumes.

Activation and repairs
Try {"metrics":"activation","candidates":[{"fit":{"ship_type_id":37480,"modules":[{"type_id":37479,"state":"active"}]},"system_security":"nullsec","pilot":{"default_skill_level":5,"skill_levels":{}}}]}. The Bifrost generator and Orca core report effective security, fitted state, activation restrictions and fuel. Omit system_security for default hisec on activation. For Astrahus targeting omit it to inherit the revision setting, or pass null for unset, which uses nullsec. For outgoing repairs use {"metrics":"outgoing_repairs","spool":{"kind":"spool_scale","amount":0.5},"candidates":[{"fit":{"ship_type_id":49713,"modules":[{"type_id":49770}]},"pilot":{"default_skill_level":5,"skill_levels":{}}}]}. Read remote_outgoing_per_s in HP/s or GJ/s. For Zarmazd compare armor_spool.effective_cycles with minimum and maximum repair rates."#;

#[cfg(test)]
mod tests {
    use super::super::{DeriveFit, EvaluateLocalFits, EvaluateRequest, Server};
    use serde_json::{Value, json};

    /// A typo in an example is an invalid request when an agent copies it.
    /// Decode the actual discovery text, including nested examples in context.
    #[test]
    fn fitting_examples_match_live_request_types() {
        let router = Server::shared_tool_router();
        let mut operations = std::collections::BTreeSet::new();
        for name in ["derive_fit", "evaluate_fits", "evaluate_local_fits"] {
            let mut text = router.get(name).unwrap().description.as_deref().unwrap();
            let mut count = 0;
            while let Some(start) = text.find('{') {
                let mut stream =
                    serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
                let example = stream.next().unwrap().expect("complete JSON example");
                text = &text[start + stream.byte_offset()..];
                let checked = match name {
                    "derive_fit" => {
                        let args = if let Some(operation) = example["operation"].as_str() {
                            operations.insert(operation.to_owned());
                            example
                        } else {
                            let edits = if example.get("edit").is_some() {
                                json!([example])
                            } else {
                                example
                            };
                            json!({"operation":"edit","workspace":1,"base":1,"edits":edits})
                        };
                        serde_json::from_value::<DeriveFit>(args).map(|_| ())
                    }
                    "evaluate_fits" => {
                        let args = if example.get("kind").is_some() {
                            json!({"workspace":1,"revisions":[1],"pilots":["all_5"],"metrics":example})
                        } else {
                            example
                        };
                        serde_json::from_value::<EvaluateRequest>(args).map(|_| ())
                    }
                    _ => serde_json::from_value::<EvaluateLocalFits>(example).map(|_| ()),
                };
                count += 1;
                checked.unwrap_or_else(|e| panic!("{name} example {count}: {e}"));
            }
            assert!(count > 0, "{name} needs a runnable example");
        }
        for operation in ["create", "register", "import", "edit", "fork"] {
            assert!(
                operations.contains(operation),
                "Missing {operation} example"
            );
        }
    }
}
