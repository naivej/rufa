# Set up Rufa

Check the MCP client's existing Rufa entry and available tools first. Reuse a
working installation. For a new one, use a persistent, user-owned directory on
the machine that runs the MCP server. Standalone fitting needs only the executable
and `eve.db`. Enable additional access only for features the player requests.

## Get the server

Resolve the [latest Rufa release](https://github.com/naivej/rufa/releases/latest)
once, or use the requested release tag. Download the matching archive and
`SHA256SUMS` from `https://github.com/naivej/rufa/releases/download/<tag>/`.
Choose the server host's OS and architecture.

| Host | Archive | Command | Live library |
| --- | --- | --- | --- |
| Windows x64 | `rufa_win64.zip` | `rufa.exe` | `rufa.dll` |
| Linux x64 | `rufa_linux64.tar.gz` | `rufa` | `librufa.so` |
| macOS Apple Silicon | `rufa_mac_arm64.tar.gz` | `rufa` | `librufa.dylib` |

The portable features in this checkout have been exercised on Windows x64
and on Ubuntu x64 under WSL 2 with GTK on a virtual display. Native Apple
Silicon verification is pending. Check the chosen release's notes, files
and MCP discovery before configuring features. Older builds may expose
only standalone fitting on Unix.

Verify the archive's SHA-256 against its exact entry before extracting it.
Preserve execute permission on Unix. Run the extracted executable with
`--version` and check that it reports `rufa <version>` matching the tag without
its leading `v`. If the release or asset is missing, report the missing tag or
platform and offer a source build.

### Build from source if requested

The same release's `rufa-*-source.tar.gz` includes `BUILD.md` and offline
dependencies. Verify it against `SHA256SUMS` before extraction. For a Git
build, use [naivej/rufa](https://github.com/naivej/rufa), Rustup and a C
toolchain (MSVC and the Windows SDK on Windows). Run `cargo build --release --locked`
in the checkout. Rustup selects the pinned toolchain. Use the executable in
`target/release`. For the live desktop also build the native library with
`cargo rustc --release --locked --features mcp-preview --lib --crate-type cdylib`.

## Get the matching game database

Read the JSON object assigned to `PYFA_PIN` in the release's `launcher.py`
as text. For a source build use the checkout's `pyfa_adapter/launcher.py`.
For an older archive without the launcher, obtain its pin from
`https://raw.githubusercontent.com/naivej/rufa/<tag>/pyfa_adapter/launcher.py`.
Never mix live components across releases.

Reuse a local `eve.db` if its SHA-256 matches `db_sha256`. Otherwise use
the pin's `release` including the leading `v` for both occurrences of
`<pyfa-tag>` below. All platforms use the Windows ZIP.

```text
https://github.com/pyfa-org/Pyfa/releases/download/<pyfa-tag>/pyfa-<pyfa-tag>-win.zip
```

Verify the ZIP against `windows_zip_sha256`, extract only `app/eve.db` for
standalone use and check it against `db_sha256`. Stop on a digest mismatch.
Rufa rejects a different database at startup.

## Connect and verify

Configure a local stdio server named `rufa` in the player's MCP client. Use
the client's configuration format and absolute paths. Preserve other entries.
Keep `--eve-db` immediately after `mcp`.

```json
{
  "command": "C:/path/to/rufa.exe",
  "args": ["mcp", "--eve-db", "C:/path/to/app/eve.db"]
}
```

On Unix, substitute the absolute paths to `rufa` and `eve.db`. For optional
integrations append arguments in this order before starting the server.

1. For [managed Pyfa](managed-pyfa.md), choose offline saves or the live desktop.
2. For an [EVE account](esi.md#register-an-eve-application), append ESI options.

Committed reads, online prices and public item lookups need no extra startup
options. Use the player's absolute directory containing `saveddata.db` when
[attaching a profile](pyfa-profiles.md#committed-and-managed-attachment).
On Unix keep committed settings in a real `settings` directory with regular,
single-link files. Check network preferences before requesting quotes.
Online quotes use direct connections. With a configured proxy Rufa reports
`unsupported_market_proxy`. Keep the user's settings and use cached or
caller-supplied prices.

Reload the client connection and call `describe_environment` with `{}`.
Verify a successful result with `local_fitting`, then check the requested
profile or account access separately. If the client needs a new session,
tell the player what was configured and how to resume verification. Report
the connection as verified only after the call succeeds through the client.
