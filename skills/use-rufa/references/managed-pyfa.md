# Managed Pyfa

Use managed access only for the chosen profile when the player needs writes
or live state. [Committed reads](pyfa-profiles.md#committed-and-managed-attachment)
work with the standalone command. Live mode starts a dedicated desktop.
It cannot take over an ordinary running Pyfa window.

## Prepare the profile and backups

Test a new managed setup on a disposable profile first. Check the release's
qualification for the host before using real data. Have the player finish
pending work and close ordinary Pyfa for this profile. Keep it closed during
managed access because it does not honor Rufa's lease.

Use a private local profile and a separate owner-only backup directory outside
it. Live mode also needs a separate private installation. Use trusted parent
directories, regular single-link files and local storage supporting locks and
atomic rename. If ownership, permissions or storage block setup, report the
problem before changing any existing directory or moving player data.

Ensure a writable `rufa-profile.lease` beside `saveddata.db`. If absent,
create it exclusively with one zero byte. Leave existing leases and backup
locks in place. Allow space for up to eight pre-write and four pre-upgrade
backups of up to 128 MiB each. Keep the backup directory within 256 entries.
Preserve backups and receipts needed for recovery.

## Offline saves

Append these arguments to the [stdio command](setup.md#connect-the-client)
using absolute paths, then [verify attachment](#verify-attachment).

```text
--offline-profile <profile-directory> --offline-backup <backup-directory>
```

## Live desktop

1. Place the verified executable, native library and `launcher.py` from
   [one Rufa release](setup.md#get-the-server) together in the private
   installation. Preserve the packaged names. Use the same pinned `eve.db`
   for the registration and MCP command.
2. Get `https://codeload.github.com/pyfa-org/Pyfa/zip/<commit>` with
   `PYFA_PIN.commit` from that launcher. Verify `source_zip_sha256` before
   extraction. Use the directory containing `pyfa.py` as the source.
3. Install the source's frozen `wx-binary` dependencies in a private environment
   outside the source tree. Use a native GUI session. Check the interpreter,
   SQLAlchemy and wxPython versions and wx port against the launcher's
   `validate_runtime`. Keep the environment's interpreter path even when
   it links to a base interpreter. Secure the runtime, dependencies, source
   and parent directories before the operator certifies them.
4. Run the protected executable with `inspect-profile-generation <profile-directory>`.
   Create `registration.json` beside it using the returned generation, absolute
   paths and lowercase SHA-256 digests of the installed files. Hash the actual
   interpreter binary. Set `runtime_authority` only after certification.

```json
{
  "version": 1,
  "source": "<Pyfa source directory>",
  "game_db": "<eve.db path>",
  "profile": "<profile directory>",
  "backup": "<backup directory>",
  "native_sha256": "<native library digest>",
  "verifier_sha256": "<Rufa executable digest>",
  "launcher_sha256": "<launcher.py digest>",
  "python": "<environment interpreter path>",
  "python_sha256": "<interpreter digest>",
  "profile_generation": "<generation>",
  "runtime_authority": "operator_certified_private_runtime"
}
```

### Optional desktop settings

Omit `pyfa_language` to follow the saved UI preference. An override such as
`"pyfa_language": "ja_JP"` leaves the game data language and saved preferences
alone. For translated Pyfa labels, place the matching verified data archive's
`app/locale/<locale>/LC_MESSAGES/lang.mo` under the source's corresponding
`locale/<locale>/LC_MESSAGES/`. The source alone lacks compiled translations.

Omit `pyfa_logging` for debug off, Error level and log dumps disabled.
A requested override can use `{"debug":true,"level":"Warning","allow_dump":false}`
as its value. Debug output goes to the host's stderr. Host logs and local
files can contain sensitive data. Enable `allow_dump` only with permission
to trigger **Dump All Logs**. It grants no log-reading access.

### Start the registered desktop

Starting live mode can upgrade a schema 50 profile to schema 51 under lease
after a protected snapshot. Confirm any migration with the player before
launch. Compute the lowercase SHA-256 of the final registration and append
these options to the protected executable's [stdio command](setup.md#connect-the-client).

```text
--live-registration <absolute-path-to-registration.json> --registration-sha256 <digest>
```

Recompute the digest after any registration change and restart the managed
desktop when pending work is safe.

## Verify attachment

Call `attach_profile` for the registered directory. Check `access.mode` against
`managed_offline` or `managed_live` and inspect the requested capability before
[using the profile](pyfa-profiles.md). Include the actual mode and any issue
in the [setup report](setup.md#verify-and-report).

After an upgrade use the new `access.profile_generation` for this session.
Before the next launch, inspect the generation again, update the registration
and recompute its hash. If the coordinator disconnects with pending human
edits, the desktop can stay open holding the lease. Preserve those edits.
