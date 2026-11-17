# Rufa

*In Rust We Trust*

**Ru**st **F**itting **A**ssistant is the frontend for agents working alongside people in desktop Pyfa. Refine is the calculation backend. Pyfa defines the expected fitting results and desktop behavior. [Pyfa](https://github.com/pyfa-org/Pyfa) · [Maintained Refine fork](https://github.com/naivej/refine/tree/pyfa-parity)

Disclaimer: This project is **not** sponsored by the Minmatar Republic.

## Development

Run these commands from the directory that contains `Cargo.toml`. Rustup selects the dated nightly in `rust-toolchain.toml`.

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo run -- --help
```

### Refine parity checks

The `refine-engine` feature builds the pinned fork and its parity tests. The differential command uses the native comparison evaluator while calculation parity is being qualified. The MCP server and profile workflows follow backend qualification.

From the development repository, run the parity replay with the pinned Pyfa source and Python environment.

```powershell
./tools/refine_parity/run.ps1 -EveDb 'C:/path/to/pyfa-v2.70.0-win/app/eve.db'
```

### Native calculation checks

The comparison evaluator covers the Kestrel hull, seven supported module types and standard and faction light missiles. It returns fitting resources, resolved module states, fitting issues, missing skills, paper DPS and volley. The catalog loader verifies the Pyfa v2.70.0 database digest and metadata.

From the development repository, set the path to the pinned Windows release database and run the integration tests in PowerShell.

```powershell
$env:RUFA_EVE_DB = 'C:/path/to/pyfa-v2.70.0-win/app/eve.db'
Push-Location rufa
cargo test --locked --release --test differential -- --include-ignored
Pop-Location
```

The tests find the development fixtures next to the `rufa/` checkout. Set `RUFA_FIXTURES` to use a separate fixture directory. For an individual differential check, pass the manifest for the input and expected files and select one or more case IDs present in both files. The runner checks the oracle source pin, file names, SHA-256 digests and row counts before it compares the results.

```powershell
Push-Location rufa
$pin = '../fixtures/expected/pyfa-v2.70.0'
cargo run --locked --release -- differential --eve-db $env:RUFA_EVE_DB --manifest "$pin/manifest.json" --inputs ../fixtures/inputs/scenarios.jsonl --expected "$pin/scenarios.jsonl" --case kestrel-all-5 --case kestrel-all-0
Pop-Location
```
