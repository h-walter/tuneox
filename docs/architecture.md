# Architecture

TuneOx is a headless Rust core with thin front ends on top. The numbered rules below are requirements; where the code doesn't meet one yet, it says so. Everything that touches audio, files or the database lives in the core. The desktop UI, the `tuneox` CLI and the MCP server are all clients of the same command layer, so anything a person can do in the UI, an LLM agent or a script can do too. That split is also what lets us hit the latency goals, and it keeps the UI replaceable.

```
 apps/desktop (Tauri 2)             tuneox CLI                 tuneox mcp
 React + TS UI, canvas waves        scripts, CI, power users   LLM agents (Claude etc.)
          │ Tauri IPC                      │                          │ MCP over stdio
          └───────────────────┬────────────┴──────────────────────────┘
                              ▼
┌──────────────────────────────── Rust core (crates/) ───────────────────────────┐
│  tuneox-commands    every user-facing operation as a typed command: schema,    │
│                     description, effect class; import, export and USB sync     │
│  tuneox-core        domain types: Track, Cue, BeatGrid, Playlist, Waveform     │
│  tuneox-library     SQLite library DB, FTS5 search, undo record, backups       │
│  tuneox-audio       decode, four decks, sync, mixer, effects, output, and      │
│                     track analysis: BPM, beat grid, key, waveforms, vocals     │
│  tuneox-pioneer     rekordbox/Pioneer formats: master.db, ANLZ, PDB, OneLibrary│
│  tuneox-mcp         MCP server over the command registry (stdio)               │
│  tuneox-agent       AI assistant: Claude with every command as a tool          │
└────────────────────────────────────────────────────────────────────────────────┘
```

## Automation: commands, CLI and MCP

TuneOx is built to be driven by an LLM as well as by hand, for requests like "build a 90-minute peak-time set from my tech house at 124–128 BPM in harmonic order", "put a memory cue on the first downbeat of every track in this playlist", or "export my Saturday playlists to the stick in the XDJ-AZ".

1. **Every feature is a command first.** A feature lands as a command in `tuneox-commands`: typed request and response (serde), a JSON Schema, and a description written for both people and models. The UI, the CLI and the MCP server are generated from or mapped onto that one registry. A feature that exists only in the UI is a bug.
2. **Three front doors, one behavior.** Tauri IPC for the desktop app, `tuneox run <command> '<json>'` (plus a few shorthand subcommands) for scripts and tests, `tuneox mcp` for agents. MCP tools come from the command registry. MCP resources and prompts aren't built.
3. **One process owns the library.** When the desktop app is running, it owns the database and serves the command layer on a local socket; the CLI and MCP server connect to it, so an agent's changes show up in the UI live and nothing is written twice. When the app isn't running, the CLI or MCP server opens the library itself (headless) and holds the lock. The socket is `library.sock` beside the database, readable only by its owner; each request is one JSON line `{name, input}`, answered by progress lines and then `{ok}` or `{error}` (`crates/tuneox-commands/src/host.rs`).
4. **Agents get guard rails, not a separate API.** Every command declares an effect class: read, edit, playback, destructive or device write. Edits are undoable and recorded in a history the UI shows ("Claude changed 42 cues — undo"). Agents can stage edits as a change set for review (`stage_changes`). The app's own assistant always asks before a stick write or a destructive command. **Not there yet:** commands take no `confirm` input, `dry_run` exists only on some (`export_usb`, the rekordbox imports, `write_file_tags`, `set_artwork`), and the stick-writing commands are still declared `edit`, so outside MCP clients see them as non-destructive.
5. **Built for bulk work.** Commands take filters and ID lists, so "every track in playlist X" is one call, not hundreds. Results are compact and structured with stable IDs. Long jobs report progress and can be stopped (`cancel_analysis`, `cancel_export`).

## Latency rules

These are the reasons TuneOx should feel faster than rekordbox. Treat them as requirements.

1. **The UI never waits on disk.** Edits (cue set, rating, playlist reorder) apply to in-memory state and render on the next frame. A background write-behind queue persists them to SQLite (WAL mode). If a write fails, the UI is told and rolls back; it is never blocked waiting for one.
2. **Waveforms are computed once.** Analysis stores waveform data as compact binary at several zoom levels. The UI receives it once per track as raw bytes (no JSON) and paints it once into cached canvas tiles. Zooming, scrolling and drawing cue markers are pure redraws with no round trip to the core.
3. **The playhead is a clock, not a stream of positions.** The audio engine publishes `(sample_position, host_time, rate)` whenever playback state changes. The UI extrapolates the position every animation frame, so the waveform scrolls smoothly regardless of IPC timing.
4. **Cue points are snapped by the engine.** When the user sets a cue during playback, the UI draws it immediately at its extrapolated position and the engine returns the sample-accurate (and beat-snapped, if quantize is on) position, which replaces it within a frame.
5. **The audio thread never blocks.** No allocation, locks or I/O on the real-time thread. It talks to the rest of the core through lock-free queues.
6. **Library views are virtualized and paged.** Only visible rows are rendered or fetched. Search uses SQLite FTS5 plus in-memory indexes, so it stays instant at 100k+ tracks.
7. **Analysis uses every core** and is prioritized: the loaded track first, then tracks visible on screen, then the rest of the collection. It can be cancelled.

### Audio engine threads

`tuneox-audio` keeps the real-time path separate from everything else:

| Thread | Does | Talks through |
| --- | --- | --- |
| Audio callback (cpal) | Applies queued commands, renders the decks (cubic resampling, tempo, loops, scrubbing) and the browser's preview voice, sync, mixer. No allocation, locks, logging or I/O. | Pops commands from an `rtrb` SPSC queue; writes a state snapshot to a `triple_buffer` once per block (plain numbers only: cue colours and comments are joined in when the non-real-time side builds `DeckState`); pushes replaced tracks onto a "garbage" queue so they're freed elsewhere. |
| Output (`tuneox-audio-out`) | Opens the default device and owns the cpal stream (so the engine handle is `Send + Sync`), reopens it if the device disappears, or drives the core silently on a timer when there's no device. | |
| Events (`tuneox-audio-events`) | Every 5 ms: turns the latest snapshot into `DeckState`/`MixerState` events (on change, ~20 Hz while playing), frees garbage. | Engine event handler (the desktop app re-emits as `tuneox://deck` / `tuneox://mixer`). |
| Decoder (`tuneox-decode`, one per load) | symphonia decode into 16-bit stereo chunks (4 bytes/frame, ~10.6 MB per minute at 44.1 kHz) that the audio thread reads while decoding continues. | Atomics: chunks are published through `OnceLock`, the decoded frame count with release/acquire. |
| DVS input (`tuneox-dvs-in`, while a deck is in DVS mode) | Owns the cpal input stream; its callback decodes timecode (xwax's method, `dvs.rs`) for each DVS deck. | Atomics per deck (speed, position, calibration figures) the audio thread reads once per block. Ableton Link needs no thread of ours: the audio thread captures/commits Link's realtime-safe audio session state once per block (`link.rs`). |
| Callers (commands) | `Engine` methods queue a command and return once the audio thread has applied it (one device buffer, ~1–6 ms), with the resulting state. | The command queue (behind a mutex on the non-real-time side) and the snapshot. |

The audio callback reaches the DSP core through a `Mutex` it only ever `try_lock`s: in real-time mode nothing else takes that lock while a stream runs, so it's one atomic swap, and if it were ever contended the callback would output silence rather than wait. The offline engine (`Engine::offline`) runs the same core on the caller's thread, with time advanced by `render`, which is how the tests drive it.

Positions in the clock (`position_us` at `at_ms`) are what's heard: the callback adds the device's reported output latency to the time a block is rendered.

Commands that act on the engine (decks, mixer, preview player, player settings) set `Command::PLAYER`. The desktop app runs those on a second `Context` with its own library connection, so an import never delays a deck; it routes by that flag rather than by effect class, because some of them also save to the library (a hot cue stored from a pad, an A-GAIN trim) and are therefore effect `edit`.

## Device export

Pioneer/AlphaTheta hardware reads one of two on-device library formats. TuneOx writes both so a single USB works everywhere.

| Format | Database | Read by |
| --- | --- | --- |
| Device Library | `PIONEER/rekordbox/export.pdb` + `exportExt.pdb`, a paged binary database ("DeviceSQL") | CDJ-3000, CDJ-2000NXS2 and older, XDJ-XZ, XDJ-RX3, XDJ-RR, XDJ-1000MK2, XDJ-700 |
| OneLibrary (was "Device Library Plus") | `PIONEER/rekordbox/exportLibrary.db`, SQLCipher-encrypted SQLite | CDJ-3000X, XDJ-AZ, OPUS-QUAD, OMNIS-DUO, and AlphaTheta's upcoming products |

Both formats point at the same per-track analysis files (`PIONEER/USBANLZ/**/ANLZ0000.DAT/.EXT/.2EX`) and the same audio under `Contents/`. An export writes those once, then writes the two databases. Details, including what a real rekordbox stick contains, are in [research/usb-export.md](../research/usb-export.md).

Both writers are built (`export_usb`; the databases are written in `tuneox-pioneer`'s `pdb_write.rs` and `onelibrary.rs`). Device Library exports are checked on an XDJ-RX3. OneLibrary is checked by round trip and on copies of real sticks, not yet on a newer player, and needs its key at build time. How sticks, player-side changes and edits in place work: [specs/usb-export.md](specs/usb-export.md).

Export is incremental. `PIONEER/TuneOx/stick.json` records each file an export wrote with its size and source; unchanged audio isn't copied again and analysis files are rewritten only when they change. The databases are small and are rewritten on every export.

### Proving compatibility

"Works on all players" has to be tested, not assumed:

1. **Golden comparisons.** Export the same playlists with rekordbox and with TuneOx, parse both, and diff them field by field. Differences must be explained in `research/`.
2. **Independent readers.** TuneOx exports must parse cleanly in rekordcrate, crate-digger and pyrekordbox, not only in our own reader.
3. **rekordbox as a validator.** rekordbox can browse a USB device's library. A TuneOx export should show up there with correct tracks, cues and waveforms.
4. **Hardware matrix.** Real players, tracked per model and firmware version.

## rekordbox import

`tuneox-pioneer` reads the local rekordbox library (`master.db`, SQLCipher) plus its ANLZ files, and maps tracks, playlists, cues, beatgrids and waveforms into the TuneOx library without re-analyzing. The user's live rekordbox files are opened read-only and are never modified.
