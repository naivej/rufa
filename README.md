# Rufa

*In Rust We Trust*

**Ru**st **F**itting **A**ssistant is a Model Context Protocol (MCP) server that lets an AI agent build and compare EVE Online ship fits with you. Rufa uses [Pyfa](https://github.com/pyfa-org/Pyfa)'s game data and [Refine](https://github.com/naivej/refine/tree/pyfa-parity) for fitting calculations. You can work entirely in memory or bring in your saved Pyfa fits.

Disclaimer: This project is **not** sponsored by the Minmatar Republic.

## What it does

Connect Rufa to an MCP client such as Codex or Claude. You can ask your agent to compare two missile loads on a Kestrel, show how damage changes with range, or find out which skills a pilot needs to fly the fit.

- **Build and repair fits.** Browse ships, modules and charges. Import EFT, EFT Config, EVE XML, Ship DNA, fitting links or ESI JSON. Review invalid fits and see what the importer left out.
- **Compare variants.** Check fitting resources, damage, tank, capacitor, heat and ammunition. Try different pilots, implants and damage profiles.
- **Explore combat.** Plot performance over time or distance and model fleet effects such as remote repairs, boosts and electronic warfare.
- **Plan purchases and share fits.** Estimate prices, prepare MultiBuy lists and export fits for Pyfa or EVE.

Rufa is in development. Kestrel workflows have the widest coverage. Other hulls support specific configurations, and the catalog includes items the simulator can't evaluate yet. Ask your agent which configurations it can compare.

## Set up

### 1. Get the server

Download an archive from [GitHub Releases](https://github.com/naivej/rufa/releases).
Use `rufa_win64.zip` on Windows x64, `rufa_linux64.tar.gz` on Linux x64
or `rufa_mac_arm64.tar.gz` on Apple Silicon.
Check the archive against `SHA256SUMS` and extract it. Each archive includes the
agent skill and notices. The Windows archive also includes the optional managed adapter.
The matching `rufa-*-source.tar.gz` contains `BUILD.md` and the dependencies for an offline build.

#### Build from Git

Install [Rustup](https://rustup.rs/) and a C toolchain for the bundled SQLite (on Windows, the MSVC build tools and Windows SDK). Run this command from the Rufa source directory.

```powershell
cargo build --release --locked
```

Rustup selects the pinned `nightly-2026-11-16` toolchain. Cargo needs network access or cached dependencies. The build produces `target/release/rufa` (`target/release/rufa.exe` on Windows). For standalone fitting you need only that executable and the game database.

### 2. Get the game database

Rufa reads the game database that ships with Pyfa. Download the Windows release of the pinned Pyfa version, currently [Pyfa v2.71.0](https://github.com/pyfa-org/Pyfa/releases/download/v2.71.0/pyfa-v2.71.0-win.zip), and extract `app/eve.db`. You don't need to install Pyfa itself. Rufa checks the file when it starts and refuses a database from a different release. The pin is recorded in [`pyfa_adapter/launcher.py`](pyfa_adapter/launcher.py).

### 3. Connect your MCP client

Configure your client to launch Rufa over stdio. Replace the example paths with your own and keep `--eve-db` immediately after `mcp`. The surrounding configuration depends on your client.

```json
{
  "command": "C:/path/to/rufa.exe",
  "args": ["mcp", "--eve-db", "C:/path/to/app/eve.db"]
}
```

### 4. Give your agent the skill

Copy the entire [`skills/use-rufa`](skills/use-rufa/SKILL.md) folder into your agent's skills directory. It covers comparisons, Pyfa profiles and EVE account workflows.

To read saved fits and pilots, give your agent the absolute path to your Pyfa save directory, the folder containing `saveddata.db`. By default Rufa reads committed data only. Some saved Windows settings may be unavailable on other platforms.

## Optional Windows features

Windows also supports online price requests and public dynamic item lookups. Saving to Pyfa, working with a live desktop and connecting to EVE require additional setup.

### Save fits to Pyfa or work with a running Pyfa

Try a disposable profile first. Rufa backs up the profile before each managed write. Choose one mode and add its options to your MCP client in the order shown.

**Offline saves.** Close Pyfa. Use absolute paths for the profile and a separate protected backup directory outside it. Create a writable `rufa-profile.lease` file in the profile directory and leave it in place.

```powershell
rufa mcp --eve-db PATH --offline-profile PROFILE_DIR --offline-backup BACKUP_DIR
```

**Live desktop.** Follow the [managed Pyfa desktop setup](pyfa_adapter/README.md) to install the pinned runtime and adapter and hash the completed registration file. Use the same game database path as the registration. Rufa launches its own Pyfa instance so your agent can see the active fit and temporary edits. Keep ordinary Pyfa closed for that profile.

```powershell
rufa mcp --eve-db PATH --live-registration REGISTRATION_PATH --registration-sha256 HASH
```

### Connect an EVE account

To read a character's skills, security status and saved fittings, register a Rufa application with CCP. Enable `esi-skills.read_skills.v1` and `esi-fittings.read_fittings.v1`. Save the public client ID and the exact registered loopback callback in a JSON file. Replace both placeholders and leave out any client secret.

```json
{"client_id":"<Rufa client ID>","redirect_uri":"http://127.0.0.1:<registered-port>/esi/callback"}
```

Append `--esi-registration PATH` with the path to that file after the database and any Pyfa options. Open the sign-in link on the computer running Rufa and sign in on CCP's site. By default, access lasts until Rufa exits.

### Remember a read-only account

Append `--esi-remember SLOT` to keep read-only access for one character under your Windows user account. Use 1–32 lowercase ASCII letters, digits or hyphens for the slot name. To also check access in the background at launch, put `--esi-check-on-start` last. Leave it off for manual resume.

### Allow fitting changes

Enable `esi-fittings.write_fittings.v1` for your application, add `"allow_fitting_writes": true` to the registration file and restart Rufa without the remember or startup check options. Choose fitting changes at sign-in. You can then review and approve individual posts or deletions. You can revoke access through EVE Online.

## License

Rufa is licensed under the GNU Affero General Public License, version 3 or later (`AGPL-3.0-or-later`), matching Refine core. Refine’s copyright notice is retained in the license file. The managed Pyfa runtime is separately licensed under `GPL-3.0-or-later`. [Rufa license](LICENSE) · [Refine license](https://github.com/naivej/refine/blob/789dd1ce5e889468453f4ab3631f1152ef70a7fe/LICENSE) · [Pinned Pyfa license](https://github.com/pyfa-org/Pyfa/blob/3cc02d7950dae3059b32614212d889277d332d65/LICENSE)

Provide the matching Corresponding Source alongside each executable download at no extra charge. Include the build and installation materials for that executable and retain the applicable third-party license texts and notices. [AGPLv3 sections 1 and 6](https://www.gnu.org/licenses/agpl-3.0.html)
