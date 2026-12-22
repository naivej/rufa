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

## Quick start

- Install the skill by running `npx skills add naivej/rufa`.
- Ask your agent to `/use-rufa to set up Rufa for this MCP client and verify the connection`. Your agent downloads Rufa and the matching Pyfa game database, configures your MCP client and checks that Rufa responds.
- You can also ask your agent to set up saving to Pyfa, a live Pyfa desktop or an EVE account connection.

## Game language

Talk to your agent in any language. To match the names in your EVE client, set
`--lang` before `mcp`, for example `rufa --lang fr mcp --eve-db PATH`. Supported
values are `en` (default), `fr`, `ja`, `ko`, `ru` and `zh`. Existing `zh-CN`
configurations still work. Check `rufa --help` for support on your build.
The v0.1.0 release predates this option.

The setting selects game terms, skill text and EFT and MultiBuy names. You can
mix English and localized names when importing. For one catalog lookup, use
`game_data_language`. MCP instructions, help and diagnostics stay in English.

## License

Rufa is licensed under the GNU Affero General Public License, version 3 or later (`AGPL-3.0-or-later`), matching Refine core. Refine’s copyright notice is retained in the license file. The managed Pyfa runtime is separately licensed under `GPL-3.0-or-later`. [Rufa license](LICENSE) · [Refine license](https://github.com/naivej/refine/blob/489604fedc820e5739456716ce0def318a1eb8c9/LICENSE) · [Pinned Pyfa license](https://github.com/pyfa-org/Pyfa/blob/3cc02d7950dae3059b32614212d889277d332d65/LICENSE)

Each platform archive includes `LICENSE` and `THIRD_PARTY_NOTICES.txt`. The matching Corresponding Source is available separately on the same [GitHub release](https://github.com/naivej/rufa/releases) as `rufa-*-source.tar.gz`, including dependencies and offline build instructions. [AGPLv3 sections 1 and 6](https://www.gnu.org/licenses/agpl-3.0.html)
