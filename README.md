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
- **Talk straight to EVE with guardrails.** Read your character’s skills and in-game fittings, refresh linked Pyfa pilots, and approve fitting creation in the browser. Deletion requires a custom registration with legacy writes enabled.
- **Talk to your agent in any language.** Rufa accepts and exports English (`en`), French (`fr`), Japanese (`ja`), Korean (`ko`), Russian (`ru`), Simplified Chinese (`zh`), or a mix of them.

## Setup

1. **Download Rufa** from the [latest release](https://github.com/naivej/rufa/releases/latest). Put your platform’s `.tar.xz` file in an empty folder and open a terminal there. Run `tar -xf` followed by the filename, for example `tar -xf rufa_win64.tar.xz` on Windows. For standalone use, copy `rufa` into your matching [Pyfa](https://github.com/pyfa-org/Pyfa/releases) folder. For live setup, keep `rufa`, its native library and `launcher.py` together. Check `PYFA_PIN.release` in `launcher.py` for the matching release. Rufa automatically finds `eve.db` (beside `rufa` or in `app/eve.db`) and your read-only Pyfa profile (`~/.pyfa`), and includes built-in EVE Online (ESI) sign-in.
2. **Connect your MCP client:**

   ```json
   {
     "mcpServers": {
       "rufa": {
         "command": "/absolute/path/to/Pyfa/rufa",
         "args": ["mcp"]
       }
     }
   }
   ```

- If you keep `rufa` outside your Pyfa folder, add `"--eve-db", "/path/to/eve.db"` to `"args"`.
- For optional EVE (ESI) flags or a custom CCP app, see [EVE account setup](docs/esi-setup.md).
- To let Rufa **save changes back to Pyfa**, close ordinary Pyfa, run one command, and paste the printed entry into your MCP client:
    - **Offline saves:** Run `rufa setup-offline` (no Python or internet needed).
    - **Live desktop:** Keep all files from the extracted Rufa release together and run `rufa setup-live` (needs 64-bit Python 3.12–3.14).
    - See [Managed Pyfa setup](docs/managed-pyfa.md) for prerequisites, custom folders, updating later, or manual setup.

## License

Rufa is licensed under the GNU Affero General Public License, version 3 or later (`AGPL-3.0-or-later`), matching Refine core. Refine’s copyright notice is retained in the license file. The managed Pyfa runtime is separately licensed under `GPL-3.0-or-later`. [Rufa license](LICENSE) · [Refine license](https://github.com/naivej/refine/blob/489604fedc820e5739456716ce0def318a1eb8c9/LICENSE) · [Pinned Pyfa license](https://github.com/pyfa-org/Pyfa/blob/3cc02d7950dae3059b32614212d889277d332d65/LICENSE)

Each platform archive includes `LICENSE` and `THIRD_PARTY_NOTICES.txt`. The matching Corresponding Source is available separately on the same [GitHub release](https://github.com/naivej/rufa/releases) as `rufa-*-source.tar.xz`, including dependencies and offline build instructions. [AGPLv3 sections 1 and 6](https://www.gnu.org/licenses/agpl-3.0.html)
