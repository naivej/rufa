# Rufa

*In Rust We Trust*

**Ru**st **F**itting **A**ssistant aims to help agents compare EVE Online fits alongside people using desktop [Pyfa](https://github.com/pyfa-org/Pyfa).

Rufa is in development. The in-memory MCP preview supports a bounded Kestrel workflow. Shared-profile workflows are planned. [Refine](https://github.com/naivej/refine/tree/pyfa-parity)

Disclaimer: This project is **not** sponsored by the Minmatar Republic.

## In-memory MCP preview

Build the server with the pinned Rust toolchain.

```powershell
cargo build --release --locked --features mcp-preview
```

Configure an MCP client to start `rufa mcp --eve-db PATH` over stdio. Set `PATH` to the Pyfa v2.70.0 Windows release `app/eve.db`. The server verifies the database when it starts. The preview uses official `rmcp` 3.10.0 and the production Refine evaluator.

Call `describe_environment` first for the supported equipment, metrics, settings and limits. Use `derive_fit` to import raw EFT text. Omit `workspace` to create a workspace, or supply its ID to add fits. Each input has an accepted, partial or rejected outcome. Review the issues on partial and rejected inputs.

```json
{"operation":"import","inputs":["[Kestrel, Example]\nLight Missile Launcher I, Scourge Light Missile\n"]}
```

Use the returned workspace and revision IDs to make an edit. The following changes the charge at high-slot index 0. Slot indexes start at zero. `set_state` uses `state` in place of `charge_type_id`.

```json
{"operation":"edit","workspace":1,"base":1,"edits":[{"edit":"set_charge","slot":"high","slot_index":0,"charge_type_id":211}]}
```

Use `evaluate_fits` to compare revisions with `all_0`, `all_5`, or both pilot presets. Each revision and pilot pair returns a result or an issue. Use the IDs from your own responses.

```json
{"workspace":1,"revisions":[1,2],"pilots":["all_0","all_5"]}
```

Call `release_workspace` with the workspace ID when you finish. Workspaces and revisions exist in memory for the server process. The preview supports eight workspaces and 32 revisions per workspace. Each import accepts up to eight EFT inputs of 4,096 bytes and 32 lines each. Each edit accepts up to eight edits, and each comparison accepts up to eight revisions. The server allows 16 comparisons, 32 pending evaluations, two evaluation workers and 64 cached results.

The current pilot scope is the Kestrel equipment and unheated states reported by `describe_environment`, with All 0 or All 5 skills and the fixed settings it reports. It covers fitting resources and issues, missing skills, paper DPS and volley. The broader Pyfa workflow remains under development.
