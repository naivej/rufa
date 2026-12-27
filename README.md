# Rufa

*In Rust We Trust*

**Ru**st **F**itting **A**ssistant connects your AI agent to EVE Online ship fitting (via MCP). It uses [Pyfa](https://github.com/pyfa-org/Pyfa)'s game data and [Refine](https://github.com/DarkFenX/refine) for accurate fitting math.

**Disclaimer:** Using Pyfa does not make a pilot a theorycrafting expert; likewise, Rufa gives AI agents fitting tools but does not guarantee good fits.

## What it does

Connect Rufa to your AI agent, then ask it to tweak fits, compare variants, and check stats. Rufa also lets you:

- **Work straight from Pyfa — even live.** Read your saved Pyfa fits without copy-pasting EFT back and forth. Optionally let Rufa save directly to your Pyfa save file (with automatic backups), or work through a live Pyfa window together.
- **Run full Pyfa math without opening Pyfa.** Works fast on its own — no Python or Pyfa window required — while still handling range and time graphs, fleet boosts and projections, abyssal (mutated) modules, and custom attribute overrides.
- **Try ideas without messing up your fits.** Compare variants side by side without changing your saved fits or open tabs, and inspect or repair outdated fits without losing the originals.
- **Check prices and build MultiBuy lists.** Look up market prices using your Pyfa settings (or reuse cached prices offline), swap in cheaper faction equivalents, and export ready-to-paste MultiBuy lists.
- **Connect your EVE character with guardrails.** Read your skills and in-game fittings, update linked Pyfa pilots, and review fits in your browser before sending them to EVE.
- **Use your preferred language.** Understands and exports English, French, Japanese, Korean, Russian, Simplified Chinese, or a mix of them.

## Setup

1. **Download and unpack Rufa** from the [latest release](https://github.com/naivej/rufa/releases/latest).
   - Move your `.tar.xz` download into an empty folder, open a terminal there, and run `tar -xf` followed by the filename (for example, `tar -xf rufa_win64.tar.xz` on Windows).
   - On Windows, if `tar --version` doesn't list `liblzma`, use 7-Zip to unpack the `.xz` and then the `.tar` inside it. With Python 3.12 or newer, `python -m tarfile --filter data -e rufa_win64.tar.xz` also extracts both layers.
   - Make sure you have the matching [Pyfa](https://github.com/pyfa-org/Pyfa/releases) version installed (open `launcher.py` in a text editor and check the `"release"` version near the top).
   - Copy `rufa` (`rufa.exe` on Windows) into your Pyfa folder so it finds Pyfa's game data automatically. Keep the unpacked folder if you plan to set up a live Pyfa window later.
2. **Add Rufa to your AI app's MCP settings:**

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

   *(Kept `rufa` outside your Pyfa folder? Add `"--eve-db", "/path/to/eve.db"` inside `"args"` so it can find Pyfa's game database.)*

You're ready to go — your agent can now read your Pyfa fits and ask to sign in to your EVE Online account whenever you want.

### Optional guides

- **Save fits back to Pyfa or co-pilot a live Pyfa window:** [Managed Pyfa setup](docs/managed-pyfa.md)
- **Customize EVE Online sign-in** (offline mode, multiple accounts, privacy options, or your own EVE app): [EVE account setup](docs/esi-setup.md)

## License

Rufa is licensed under the GNU Affero General Public License, version 3 or later (`AGPL-3.0-or-later`), matching Refine core. Refine’s copyright notice is retained in the license file. The managed Pyfa runtime is separately licensed under `GPL-3.0-or-later`. [Rufa license](LICENSE) · [Refine license](https://github.com/naivej/refine/blob/489604fedc820e5739456716ce0def318a1eb8c9/LICENSE) · [Pinned Pyfa license](https://github.com/pyfa-org/Pyfa/blob/3cc02d7950dae3059b32614212d889277d332d65/LICENSE)

Each platform archive includes `LICENSE` and `THIRD_PARTY_NOTICES.txt`. The matching Corresponding Source is available separately on the same [GitHub release](https://github.com/naivej/rufa/releases) as `rufa-*-source.tar.xz`, including dependencies and offline build instructions. [AGPLv3 sections 1 and 6](https://www.gnu.org/licenses/agpl-3.0.html)
