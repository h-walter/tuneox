# TuneOx

An open-source DJ library manager and rekordbox alternative. [tuneox.com](https://tuneox.com)

TuneOx brings in your rekordbox library (or plain music files), analyzes tracks, preps cues and beat grids, plays and mixes on up to four decks, and exports USB sticks for Pioneer DJ / AlphaTheta players. Everything it does is also available from the `tuneox` command line and to AI agents over MCP.

> **Status: pre-alpha.** Built and tested on macOS only. There's no installer to download yet, so you build it from source. Keep a backup of any stick you export to, and test it before a gig. [docs/status.md](docs/status.md) has the details and known gaps.

## What works

- **Library:** import from rekordbox 6/7, rekordbox XML, Apple Music, M3U playlists and USB sticks, or add files and folders. Playlists, smart playlists, My Tags, tag and artwork editing, duplicate and missing-file tools, library backup, and undo across library edits.
- **Analysis:** BPM and beat grid, key, waveforms, loudness, phrases, vocal positions and similar-track suggestions, all on your computer.
- **Cues:** 16 hot cues, memory cues and loops, colors and names, rule-based cue generation, and beat grid editing.
- **USB export:** both on-device formats from one library, with incremental copying, player and display settings, and play history and cue changes brought home from the stick.
- **Decks:** four decks with sync, key lock, key shift, slip and loops; mixer, headphone cue, Beat/Color/Release/Merge FX, performance pads, sampler and sequencer, automix, recording, and stems (needs [Demucs](#optional-extras)).
- **Hardware and sync:** MIDI controllers with MIDI Learn, timecode vinyl/CD (DVS), Ableton Link, and LINK EXPORT to players over Ethernet.
- **AI:** an assistant panel in the app (with your own Anthropic API key) and an MCP server. The assistant's library edits wait for your review unless you turn that off.

**What's been tried on real hardware:** exports in the older Device Library format browse, play and show cues, waveforms and beat grids on an XDJ-RX3. OneLibrary exports haven't been checked on a newer player yet. DVS and LINK EXPORT haven't been checked on real gear.

**Not built:** streaming services, cloud sync, video, lighting, HID controllers and the mobile app. The [parity checklist](docs/parity/README.md) tracks every rekordbox feature.

## Install from source

You need a Mac with:

- **Xcode command line tools:** `xcode-select --install`
- **[Rust](https://rustup.rs)** (stable)
- **[Bun](https://bun.sh)**, for the desktop app
- **cmake**, which builds Ableton Link: `brew install cmake`

```bash
git clone https://github.com/h-walter/tuneox.git
cd tuneox
```

**Add rekordbox's database keys before you build**, in a file named `.keys.env` in the `tuneox` folder. [CONTRIBUTING.md](CONTRIBUTING.md#rekordbox-database-keys) explains the format. Without them TuneOx still builds and runs, but it can't import a rekordbox library or write OneLibrary, so its sticks only work on older players.

### Desktop app

```bash
scripts/update-app.sh --no-pull
```

This builds TuneOx, installs it as `/Applications/TuneOx.app` (replacing any copy there), and installs the `tuneox` command. The first build takes several minutes. To update later, run `scripts/update-app.sh`, which pulls the latest code first.

To try the app without installing it:

```bash
cd apps/desktop && bun install && bun run tauri dev
```

### Command line only

```bash
cargo install --locked --path apps/cli
```

Import your rekordbox library (rekordbox's files are only read, never changed), then search it:

```bash
tuneox import-rekordbox
tuneox search --bpm-min 124 --bpm-max 128 --compatible-with 8A
```

`tuneox commands` lists everything TuneOx can do, and `tuneox run <command> '<json>'` runs any of it.

### Use it from Claude Code or another MCP client

```bash
claude mcp add --scope user tuneox -- tuneox mcp
```

While the app is open, agents and the command line work through it, so their changes show up in the window.

### Optional extras

- **Stems** need Demucs: `pip install demucs`. If `demucs` isn't on your `PATH`, set `TUNEOX_DEMUCS` to its full path.
- **The AI assistant** needs an Anthropic API key, saved from the ✦ Assistant panel or with `tuneox agent --set-key`. It's kept in the macOS Keychain.

## Goals

- **Works on every Pioneer player.** By default an export writes both on-device library formats: Device Library (`export.pdb`), read by the CDJ-3000 and older players, and OneLibrary (`exportLibrary.db`), read by the CDJ-3000X, XDJ-AZ, OPUS-QUAD and OMNIS-DUO. One stick works on any player.
- **No lag.** Setting a cue, scrolling a waveform or searching the library responds on the next frame. Disk writes never block the UI.
- **Faster than rekordbox.** Fast startup, instant search across 100k+ tracks, and analysis that uses every CPU core.
- **Your library comes with you.** Import tracks, playlists, cues, beatgrids and analysis from an existing rekordbox install without re-analyzing.
- **Drive it with an AI agent.** Everything TuneOx can do is a command, available from the app, the `tuneox` CLI and an MCP server. Ask Claude (or any MCP client) to build a set, cue a playlist or prep a USB, and watch it happen in the app. Library edits can be undone.
- **Everything is free.** Features that sit behind a rekordbox subscription or hardware unlock are free in TuneOx. No plans, no license checks. See [docs/feature-parity.md](docs/feature-parity.md).

## What's next

Most of the planned features are built. The current work is checking them by hand and on real players: see "Next" in [docs/status.md](docs/status.md).

## Stack

- **Core (Rust):** audio engine, analysis, library database (SQLite), device export
- **Desktop app (Tauri 2):** React + TypeScript UI

See [docs/architecture.md](docs/architecture.md).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/status.md](docs/status.md) for what's done and what's next.

## Prior art

TuneOx stands on years of community reverse-engineering work:

- [Deep Symmetry](https://github.com/Deep-Symmetry): crate-digger, beat-link and the [DJ Link ecosystem analysis](https://djl-analysis.deepsymmetry.org/)
- [rekordcrate](https://github.com/holzhaus/rekordcrate): Rust parser for rekordbox device exports
- [pyrekordbox](https://github.com/dylanljones/pyrekordbox): Python access to rekordbox databases, ANLZ files and OneLibrary
- [Mixxx](https://github.com/mixxxdj/mixxx): the open-source DJ application

## License

[GPL-3.0](LICENSE)

TuneOx is not affiliated with or endorsed by AlphaTheta Corporation or Pioneer DJ. rekordbox, CDJ, XDJ and Pioneer DJ are trademarks of their respective owners.
