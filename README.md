*In Rust We Trust*

**Ru**st **F**itting **A**ssistant is a rust equivalent of [pyfa](https://github.com/pyfa-org/pyfa) designed for AI agent.

Disclaimer: This project is **not** sponsored by the Minmatar Republic.

Related projects

- [DarkFenX/refine: EVE online fitting engine implemented in Rust](https://github.com/DarkFenX/refine)
- [apettey/eve-fit-mcp: MCP server wrapping Pyfa's fitting engine for iterative EVE Online fit optimisation](https://github.com/apettey/eve-fit-mcp)
- [theonlysinjin/pyfa-mcp: An MCP that uses the same under-the-hood library as Pyfa](https://github.com/theonlysinjin/pyfa-mcp)

## Development

Run these commands from the directory that contains `Cargo.toml` with a Rust toolchain that supports edition 2024.

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo run -- --help
```

### Native calculation checks

The first evaluator covers the Kestrel hull, seven supported module types and standard and faction light missiles. It returns fitting resources, resolved module states, fitting issues, missing skills, paper DPS, and volley. The evaluator checks the Pyfa v2.70.0 database digest and metadata when it loads the catalog.

From the development repository, set the path to the pinned Windows release database and run the integration tests in PowerShell.

```powershell
$env:RUFA_EVE_DB = 'C:/path/to/pyfa-v2.70.0-win/app/eve.db'
cargo test --manifest-path rufa/Cargo.toml --locked --release -- --ignored
```

The tests find the development fixtures next to the `rufa/` checkout. Set `RUFA_FIXTURES` to use a separate fixture directory. For an individual differential check, pass the manifest for the input and expected files and select one or more case IDs present in both files. The runner checks the oracle source pin, file names, SHA-256 digests and row counts before it compares the results.

```powershell
$pin = 'fixtures/expected/pyfa-v2.70.0'
cargo run --manifest-path rufa/Cargo.toml --release -- differential --eve-db $env:RUFA_EVE_DB --manifest "$pin/manifest.json" --inputs fixtures/inputs/scenarios.jsonl --expected "$pin/scenarios.jsonl" --case kestrel-all-5 --case kestrel-all-0
```
