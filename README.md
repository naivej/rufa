# Rufa

*In Rust We Trust*

**Ru**st **F**itting **A**ssistant is a Model Context Protocol (MCP) server that lets an AI agent build and compare EVE Online ship fits with you. Rufa uses [Pyfa](https://github.com/pyfa-org/Pyfa)'s game data and [Refine](https://github.com/DarkFenX/refine) for fitting calculations.

**Disclaimer**: Using pyfa does not make a pilot a theorycrafting expert; likewise, rufa provides agents with tools but does not guarantee good fits.

## What it does

Connect Rufa to your AI agent, ask it to tweak fits and check stats. Rufa also lets you:

- **Work straight from your Pyfa, even live.** Read and write your existing `saveddata.db` directly instead of copy-pasting EFT back and forth, with automatic backups and deleted-fit recovery. You can also co-pilot a live Pyfa window where your agent sees your open tabs, temporary skill tweaks and Undo/Redo history.
- **Run Pyfa's deeper math without Pyfa installed.** Standalone Rufa is a native Rust binary that needs only `eve.db` (no Python or GUI), yet still evaluates range and time graphs, multi-ship fleet projections, mutated rolls and even Attribute Editor overrides, verified against a pinned Pyfa release.
- **Experiment without touching your fits.** Every edit branches an immutable in-memory revision instead of mutating an open tab, so your agent can compare variants side by side and diagnose outdated or invalid fits without losing them.
- **Check prices and optimize MultiBuy.** Pull live quotes using your Pyfa market hub and providers (or reuse cached prices offline), swap in cheaper faction equivalents and export ready-to-paste MultiBuy lists.
- **Talk straight to EVE with guardrails.** Pull your character's skills and in-game fittings over ESI, refresh linked Pyfa pilots, and post or delete EVE fittings after you approve a preview.
- **Talk to your agent in any language.** Rufa accepts and exports English (`en`), French (`fr`), Japanese (`ja`), Korean (`ko`), Russian (`ru`), Simplified Chinese (`zh`), or a mix of them.

## Setup

1. **Download Rufa:** Download and extract your platform archive from the [latest release](https://github.com/naivej/rufa/releases/latest).
2. **Get the matching `eve.db`:** Check `PYFA_PIN.release` in the extracted `launcher.py`, then download that version from [Pyfa releases](https://github.com/pyfa-org/Pyfa/releases) and extract `eve.db`.
3. **Connect your MCP client:** Register `rufa` as a local `stdio` server with absolute paths (flags after `--eve-db` are optional; see ordering rules below):

   ```json
   {
     "mcpServers": {
       "rufa": {
         "command": "/absolute/path/to/rufa",
         "args": [
           "mcp",
           "--eve-db", "/absolute/path/to/eve.db",
           "--live-registration", "/absolute/path/to/registration.json",
           "--registration-sha256", "<lowercase-sha256-of-registration.json>",
           "--esi-registration", "/absolute/path/to/esi-registration.json",
           "--esi-remember", "default",
           "--esi-push-on-demand",
           "--esi-review-minutes", "30",
           "--esi-push-minutes", "20",
           "--esi-check-on-start"
         ]
       }
     }
   }
   ```

   - `--eve-db`: Required path to the pinned Pyfa `eve.db`. Standalone fitting and read-only committed Pyfa profile reads need only this flag.
   - [Optional] Manage Pyfa saved data in one of two ways:
     - `--live-registration` & `--registration-sha256`: [Live desktop](docs/managed-pyfa.md#live-desktop) launches a cooperating Pyfa window so Rufa sees open tabs, temporary skill edits and Undo/Redo history, and applies live updates through Pyfa instead of writing directly to SQLite.
     - `--offline-profile` & `--offline-backup`: [Offline mode](docs/managed-pyfa.md#offline-saves) writes directly to `saveddata.db` with automatic backups while Pyfa is closed, enabling offline-only edits such as renames, notes, deletions, deleted-fit recovery and pilot/library maintenance.
   - [Optional] `--esi-registration`: [EVE account (ESI)](docs/esi-setup.md) app registration JSON for reading character skills/fittings or consented fitting writes.
   - [Optional] `--esi-remember`, `--esi-push-on-demand`, `--esi-review-minutes N`, `--esi-push-minutes N`: May appear once each in any order after `--esi-registration`.
     - `--esi-remember`: Local slot label (`1–32` lowercase letters, digits or hyphens; does not need to match a pilot name) to keep a read-only ESI grant in your OS credential store across restarts.
     - `--esi-push-on-demand`: Browser-approved one-time fitting push on Tranquility (compatible with `--esi-remember`; cannot combine with `allow_fitting_writes`). Keeps the remembered connection read-only and requests `esi-fittings.write_fittings.v1` only for each approved batch.
     - `--esi-review-minutes N` / `--esi-push-minutes N`: Optional positive whole-number minute limits for review and push execution (each defaults to 5 minutes; requires `--esi-push-on-demand`).
   - [Optional] `--esi-check-on-start`: Must appear last; background refresh check on startup for the remembered slot (requires `--esi-remember`).

## License

Rufa is licensed under the GNU Affero General Public License, version 3 or later (`AGPL-3.0-or-later`), matching Refine core. Refine’s copyright notice is retained in the license file. The managed Pyfa runtime is separately licensed under `GPL-3.0-or-later`. [Rufa license](LICENSE) · [Refine license](https://github.com/naivej/refine/blob/489604fedc820e5739456716ce0def318a1eb8c9/LICENSE) · [Pinned Pyfa license](https://github.com/pyfa-org/Pyfa/blob/3cc02d7950dae3059b32614212d889277d332d65/LICENSE)

Each platform archive includes `LICENSE` and `THIRD_PARTY_NOTICES.txt`. The matching Corresponding Source is available separately on the same [GitHub release](https://github.com/naivej/rufa/releases) as `rufa-*-source.tar.xz`, including dependencies and offline build instructions. [AGPLv3 sections 1 and 6](https://www.gnu.org/licenses/agpl-3.0.html)
