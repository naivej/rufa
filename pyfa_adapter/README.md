# Build the managed Pyfa adapter

Build the executable and the native library separately in the Rufa source directory.

```powershell
cargo +nightly-2026-11-16 build --release --locked --features mcp-preview
cargo +nightly-2026-11-16 rustc --release --locked --features mcp-preview --lib --crate-type cdylib
```

Use the resulting `target/release/rufa.exe` and `target/release/rufa.dll` with
this checkout's `launcher.py`. Follow the [Windows setup in use-rufa](../skills/use-rufa/managed-pyfa.md)
for the private runtime, profile, logging and registration.
