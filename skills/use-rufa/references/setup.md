# Set up Rufa locally

## Game data and fitting text

Use the existing connection for conversation in any language. For a single
lookup, pass `game_data_language` where supported. To import or export localized
EFT, MultiBuy or skill text, match the game client using `--lang` before `mcp`.
Use `en` (default), `fr`, `ja`, `ko`, `ru` or `zh`. For example,
`rufa --lang ja mcp --eve-db PATH` selects Japanese item and skill names.
Tool instructions and diagnostics remain in English. Pyfa's UI locale is separate.
Check `rufa --help` for support before changing an existing entry. The v0.1.0
release predates this option.

## Check the existing connection

Inspect the current client's Rufa tools and relevant MCP entry. If connected,
[verify it](#verify-and-report) first. Reuse a working setup that meets the
request, even under another name. For a failed connection, check the existing
paths, version, database pin and startup error before replacing anything.

For a new setup, use local stdio and the narrowest private scope that meets
the request. Prefer a session entry for a one-off trial or a private workspace
entry for ongoing use. Choose paths, configuration syntax and reload steps
according to the local host and MCP client. If only shared or global settings
are available, explain the scope and get agreement before widening access.

Keep the files in a private, user-writable local directory outside tracked
or synced content. Preserve other entries, working versions and user files.
Keep existing permissions, system packages, PATH, shell startup and background
services unchanged. Standalone fitting needs only Rufa and `eve.db`. Leave Pyfa
profiles, open desktops and EVE accounts untouched during basic setup.

## Get the server

1. Resolve the [latest Rufa release](https://github.com/naivej/rufa/releases/latest)
   or the requested tag once. Select the binary archive for the **server host**
   and `SHA256SUMS` from that same release. Check the release notes for support
   for any requested integrations.
2. Match the archive's SHA-256 to its exact entry before extracting into a fresh
   directory. Stop on a missing digest or mismatch. Check `--version` against
   the tag without its leading `v`. Keep the launcher and native library from
   that release together if live access is requested.
3. If there is no suitable release asset, report what is missing. For a requested
   source build, verify the release's source archive the same way and follow
   `BUILD.md`. For a checkout of [Rufa](https://github.com/naivej/rufa), use
   the pinned toolchain and `cargo build --release --locked --bin rufa`.
   Live mode also needs `cargo rustc --release --locked --features mcp-preview --lib --crate-type cdylib`.

## Get the matching game database

Read the JSON assigned to `PYFA_PIN` as text in the verified archive's
`launcher.py` or the matching source's `pyfa_adapter/launcher.py`. For an older
archive without the launcher, use that exact tag's file at
`https://raw.githubusercontent.com/naivej/rufa/<tag>/pyfa_adapter/launcher.py`.

Reuse an available `eve.db` only if its SHA-256 matches `db_sha256`. Otherwise
use the following data archive on every host. Substitute the pin's `release`
including the leading `v` in both places.

```text
https://github.com/pyfa-org/Pyfa/releases/download/<release>/pyfa-<release>-win.zip
```

Verify `windows_zip_sha256` before extracting just `app/eve.db` for standalone
use. Verify `db_sha256` again on the extracted file. Stop on any mismatch.
Keep a mismatched local database intact.

## Connect the client

Register the absolute path of the executable as the command, normally under
the server name `rufa`. Pass these three arguments separately, in order.

```text
mcp --eve-db <absolute-path-to-eve.db>
```

[Committed profile reads](pyfa-profiles.md#committed-and-managed-attachment)
need no startup flags. Market quotes and public item lookups can contact
external services even without account flags. Skip them during verification.

Only for requested integrations, append options in this order.

1. For Pyfa writes or live access, select one [managed Pyfa mode](managed-pyfa.md).
2. For ESI access, add [EVE registration](esi.md#register-an-eve-application).

Reload only the affected connection when possible. Preserve pending work
before restarting a server.

## Verify and report

Call `describe_environment` with `{}` **through the intended MCP client**.
Check for `local_fitting`. Match `implementation.rufa_version` to the binary
and `implementation.pyfa.pyfa_release` and `implementation.pyfa.eve_db_sha256`
to the pin. Verify requested integrations separately through their read-only
status or attachment checks.

Tell the player how Rufa is set up, including on reuse or partial failure.

- Give the client, server name, stdio transport, scope and configuration
  location. Say what changed or was reused and whether it persists.
- Give the executable path, startup arguments, Rufa version and database
  path and build. Identify enabled integrations and their verified access.
  Omit secrets, tokens and sign-in links. Mark unknown details as unknown.
- Say which checks passed, what remains and how to disable or undo this setup.
  If a new client session is required, report verification as pending and give
  the exact check to run on reconnect. A successful direct launch alone
  establishes only that the binary starts.
