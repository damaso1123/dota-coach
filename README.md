<p align="center"><img src="assets/icon.png" width="128" alt="Dota 2 Coach icon"></p>

# Dota 2 Coach

An in-game helper for Dota 2, built from public data: a **draft helper** (what to pick and ban, with the reasons) and an
**in-game panel** (timers, pace check, what players of your hero buy). One small exe, written in Rust.

> Status: still being tested on real matches. Built and tested against simulated Dota messages. See "What is verified" below.

## What it shows

**At hero selection**
- Both teams' picks and the bans, read from Dota.
- Suggested picks, ranked by expected win rate: the hero's overall win rate adjusted by how it does against the enemy heroes already picked. Every row says *why*, with the number of games behind each claim.
- Suggested bans: strong and common heroes, plus heroes that beat the ones you already have.
- "Team check" notes: no disabler, no initiator, all-melee, no carry.
- You can fill or correct the draft by hand in Settings.

**In the game**
- Game clock, K/D/A, GPM and XPM compared with all players of your hero (after 10:00), last hits per minute.
- Timers: bounty, power and wisdom runes, Tormentor. Roshan comes from Dota itself, so it follows the current patch.
- What players of your hero buy in each phase of the game, with the items you already own ticked.

## What it does NOT show, and why

- **Team net-worth difference, enemy items, enemy cooldowns.** Dota's Game State Integration only gives a normal player their *own* hero's data. Enemy gold is not in it, and this app will not invent a number. (Only official tournament feeds have it.)
- **Win-rate "synergy" between your own heroes.** OpenDota publishes hero-vs-hero numbers, not hero-with-hero, so the app does not claim any.
- **Opponents' profiles during the draft.** Valve hides them until the draft ends.

## Where the numbers come from

All statistics are from [OpenDota](https://www.opendota.com)'s public API: win rates per rank bracket, hero-vs-hero matchups,
item purchases, GPM/XPM percentiles. Nothing is scraped from other sites.

- A GitHub Action rebuilds the data file once a day (`data.yml`). The app downloads it, checks its SHA-256 and validates it. If that is not available it builds the file itself from OpenDota (about 7 minutes, rate-limited).
- **Small samples are pulled toward 50%.** A hero with 3 games at 100% is not shown as 100%. Hero-vs-hero rows are pulled toward that hero's own win rate. OpenDota's matchup samples are small (often tens to hundreds of games), so read those reasons with their game counts.
- Item bars show **what players buy**, not proof that it wins.
- Timer values live in one table, `core/src/rules.rs`, with the patch they were checked against (7.42).

## Install

1. Download `dota-coach-windows-x64.exe` from **Releases** and run it. (Windows SmartScreen may warn about an unknown publisher because the exe is not code-signed yet: *More info → Run anyway*. Verify the `.sha256` file if you like.)
2. It installs the Dota config file for you. In Steam → Dota 2 → Properties → Launch options add `-gamestateintegration`, then restart Dota.
3. Set Dota to **Borderless Window** (Settings → Video → Display Mode) so the overlay can show above it.
4. Play. Data only flows inside a match or a hero demo, not in the main menu.

The overlay is a see-through window over the whole screen with the panel pinned in the corner. It shows by itself while Dota is sending match data and disappears when the match ends (turn that off in Settings, Advanced). It never takes the keyboard from Dota and has no taskbar button. In game, **Ctrl+Alt+H** hides or shows the panel and **Ctrl+Alt+PageUp / PageDown** (or the arrow keys) scrolls it; the panel ignores the mouse so it never blocks the game, which means the mouse wheel goes to Dota.

Dota only sends data with the `-gamestateintegration` launch option. Settings, Setup has a checklist and an **Add it for me** button that writes it into Steam's own settings file (Steam must be closed; a backup copy is kept next to the file).

There is no black console window. **Closing the Settings window closes the whole coach**, overlay included (you can turn that off in Settings, Data and updates, and use the Quit button instead). Double-click the exe again to reopen Settings. New versions install by themselves when you are not in a match, and the app restarts on its own. The overlay window is click-through, so it never steals your mouse. Your role (1 to 5) in Settings, Setup makes the pick suggestions fit your position. In game it also shows a **respawn countdown** and a **buyback tracker** (ready, cooldown, or gold still short). Too visible? Press **Ctrl + Alt + H** in game to slide the panel away (press again to bring it back), or use Settings > Setup > Overlay in game to hide it, make it more see-through, or turn the hero pick helper off. There is also an experimental **Auto accept match** switch (off by default): while the Dota 2 window is in front it looks at a picture of the screen for the green ACCEPT button and clicks it. It never touches Dota's memory. Settings open in a normal window (or at `http://localhost:3838/settings`).

The Linux build has no overlay window; open `http://localhost:3838/` in a browser.

## Updating

The app checks this repository's Releases every 6 hours. Settings → Updates shows the new version; one click downloads it, verifies the checksum, swaps the exe and restarts. The data file refreshes by itself.

## Security

- Listens on `127.0.0.1` only. There is no option to expose it to the network.
- Every request must have the right `Host` header, and browser requests the right `Origin` (blocks other websites and DNS rebinding).
- Dota's messages must carry a random 128-bit token written into the config file at install time.
- Settings are validated on a copy before they are applied; a web page can never change the token or the update source.
- Updates come only from this repo's release downloads over https, and must match their SHA-256 file. Same for the data file.
- Strict content-security-policy; page text is inserted with `textContent` only. Request bodies are capped at 1 MB. Files are written atomically.
- Dota's raw messages are saved to `data/raw/` only to check field names; the token is stripped first.

## What is verified

- 44 automated tests: the recommender and its reasons, game-state parsing (including junk input), timers, data validation, OpenDota parsing, settings, the host/origin guard, the updater's repo/version/checksum rules.
- Run against a fake OpenDota server: first-start data build, the daily-file download, and refusal of a file whose checksum does not match.
- Drawn and clicked through in a real browser engine with simulated Dota messages.
- **Not yet verified:** a real match on a real Dota client. In particular the draft fields (`draft` block) and Roshan's `roshan_state_end_seconds` are taken from public documentation; the app saves the first real message of each kind to `data/raw/` so they can be checked. The Windows overlay window is compiled by CI only.

## Build it yourself

```
cargo test --workspace
cargo run -p dota-coach -- --demo          # made-up data, clearly marked, no internet needed
cargo build --release -p dota-coach --features window   # Windows overlay window
```

Layout: `core/` (engine: no networking, no UI), `coach/` (server, data builder, updater, window), `ui/` (screens that only draw what the engine sends).

Not affiliated with Valve. Dota 2 is a trademark of Valve Corporation. Hero and item pictures load from Valve's public CDN.

MIT license.
