*In Rust We Trust*

**Ru**st **F**itting **A**ssistant is a rust equivalent of [pyfa](https://github.com/pyfa-org/pyfa) designed for AI agent.

Disclaimer: This project is **not** sponsored by the Minmatar Republic.

Related projects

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
