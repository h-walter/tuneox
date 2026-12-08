# Status

Where TuneOx stands. Update this in the same commit as the change it describes.

_Last updated: 2026-12-08_

## Done

**Foundation**
- Rust workspace + Tauri 2 desktop app, GPL-3.0, CI on macOS (fmt, clippy `-D warnings`, tests, frontend build).
- rekordbox database keys compiled in at build time from env / `.keys.env` / GitHub secrets, never in the repo.
- REA + Ghidra set up for reverse engineering rekordbox 7 (7.2.9 and 7.2.19 binaries studied).

**rekordbox import** (`import_rekordbox`)
- Reads rekordbox 6/7 `master.db` (SQLCipher) read-only from a temporary copy: tracks with full metadata and Auto Gain (`djmdMixerParam`), playlists and folders, smart playlists (rules stored, not evaluated), cues (memory, hot A–H, loops, colors, comments), beat grids from ANLZ `PQTZ`.
- Re-imports update instead of duplicating; duplicate files merge (first entry wins); dry run supported.
- Verified on a real 10,361-track library: every track, playlist and cue imports; cues and beat grids match what rekordbox 7.2.19 writes to a USB export. Import ~2.8 s, re-import ~1.2 s.

**Library** (`tuneox-library`)
- SQLite schema v2 (migrations from older versions run on open) with FTS5 search; search by text, BPM range, key and harmonic compatibility (Camelot neighbors).
- Single edits that leave the rest of a track alone: add a cue (a hot cue replaces its slot), delete a hot cue by slot or a memory cue by position, set the auto gain. Cues and gains edited in TuneOx are TuneOx's from then on (but see the re-import gap below).

**Commands, CLI and MCP**
- Command registry: `library_summary`, `list_playlists`, `get_playlist`, `create_playlist`, `rename_playlist`, `move_playlist`, `delete_playlist`, `add_to_playlist`, `remove_from_playlist`, `reorder_playlist`, `merge_playlists`, `add_files`, `add_folder`, `update_tracks`, `remove_tracks`, `list_trash`, `restore_from_trash`, `empty_trash`, `search_tracks`, `list_tracks`, `get_track`, `get_beat_grid`, `get_waveform`, `import_rekordbox`, plus the deck and mixer commands (see the audio engine above).
- `tuneox` CLI over the registry; `tuneox mcp` serves them as MCP tools (protocol 2026-07-28 and legacy `initialize` clients), with progress notifications.

**Audio engine** (`tuneox-audio`; spec part C: [specs/decks.md](specs/decks.md))
- Two decks and a mixer for testing transitions (rekordbox's DUAL PLAYER): symphonia decoding of MP3, M4A (AAC-LC/ALAC), FLAC, WAV and AIFF into 16-bit stereo in memory (~10.6 MB per minute), playable while it decodes; all 113 files in the maintainers' test folder decode, at 1,000–4,000× real time.
- Transport, tempo and sync follow rekordbox 7's EXPORT-mode players (research part A): CUE, hot cues that jump and play (gate mode optional), memory cue calls, auto beat loops and manual loops with reloop/resize (sample-accurate wraps), beat jump, per-deck quantize, tempo ±6/10/16/100 % within 40–499 BPM with typed BPM and reset, pitch bend, beat/BPM sync with master handover and locked slave tempo; cubic resampling (vinyl mode).
- Mixer: the DUAL PLAYER's per-band kills, auto gain and crossfader, plus channel faders, isolator EQ and master volume as extras.
- cpal output on its own thread (follows the default device; runs silently on a timer without one), real-time-safe core (a counting allocator test proves the render path doesn't allocate), offline engine for tests.
- Cue editing saved to the library like rekordbox: hot cues stored from empty pads, hot cue delete, memory cue set (MEMORY: the active loop, the loop just played, or the cue point; up to 10 per track) and delete, and A-GAIN trims (saved as the track's auto gain, so reloads and previews use them). Cue colours and comments come with the deck state, joined off the audio thread.
- Smooth scrubbing (`deck_scrub`): the read head follows a drag like a record moved by hand (speed from the target over time, critically damped, level following speed, no per-move fades), then plays on or rests where it was let go.
- Browser preview player: a third voice that plays a track from a position at its own auto gain through the master; starting it pauses the decks, a deck starting stops it.
- Quantize resolution (rekordbox EXPORT's "Quantize Beat Value": 1/8, 1/4, 1/2, 1 beat) and, as a TuneOx extra, bar sync (beat sync aligning downbeats, at most half a bar's jump).
- Commands (effect `playback`, or `edit` when they can save to the library): `deck_load`, `deck_play`, `deck_pause`, `deck_cue`, `deck_hot_cue` (edit), `deck_hot_cue_delete` (edit), `deck_memory_cue`, `deck_memory_cue_set` (edit), `deck_memory_cue_delete` (edit), `deck_seek`, `deck_scrub`, `deck_beat_jump`, `deck_loop`, `deck_loop_in`, `deck_loop_out`, `deck_reloop`, `deck_loop_resize`, `deck_loop_exit`, `deck_set_tempo`, `deck_set_bpm`, `deck_tempo_reset`, `deck_set_tempo_range`, `deck_pitch_bend`, `deck_sync`, `deck_set_master`, `deck_set_quantize`, `player_set_hot_cue_gate`, `player_set_quantize_value`, `player_set_sync_phase`, `mixer_set` (edit), `preview_play`, `preview_stop`, `player_status`. The desktop app starts the engine at launch and forwards `tuneox://deck` / `tuneox://mixer` / `tuneox://preview` events.

**Desktop app**
- Library view: Collection and playlist tree, virtualized track table (10k+ tracks), instant local search and sorting, Camelot keys, responsive columns, detail panel with cues and beat grid summary, first-run import with live progress. Playlist editing (P01–P02): + buttons and a right-click menu make playlists and folders, double-click renames, drag moves them in the tree; drag a track onto a playlist to add it, Shift-click selects a range and Option-click (or Cmd-click) picks single rows, so several tracks can be dragged, reordered or removed (Delete) at once; reordering works in an unsorted, unfiltered playlist. The playlist tree has the same Shift/Option multi-select: drag a group into a folder, delete several at once, or right-click → Merge into a new playlist (named in a prompt; the originals stay). Duplicate, Enter to rename, Delete to delete (with a prompt), ⌘N / ⇧⌘N for a new playlist / folder. The webview's own right-click menu (Reload) is turned off. Music can be added without rekordbox (L02): drop files or folders on the window, or Add music… in the sidebar footer (files or a folder, through the system picker). Tags fill in title, artist, album, genre, label, remixer, comment, key, BPM, year and track number; the length and format come from the file. Folders are searched with their subfolders, hidden files are skipped, and paths already in the library are left alone. Tags can be edited (T01, T03): Edit info… on the track menu, the detail panel's Edit, or ⌘I opens one window for one track or many (fields that differ show "Mixed"; only changed fields are saved). Title, artist, album, genre, label, remixer, comment, year and track number; edited tags survive a rekordbox re-import (schema 5, `track.meta_edited`). The audio files' own tags aren't changed. The Trash (L04, schema 6): Remove from collection (track menu, Delete in the Collection, or drop on Trash) takes tracks out of the collection and their playlists; Restore puts them back where they were; Empty Trash removes them from TuneOx for good, keeping a marker so a rekordbox re-import doesn't bring them back (adding the file again does). Audio files are never deleted. Right-clicking tracks offers Load to Deck A/B, Add to playlist ▸ (the playlist tree), New playlist from selection… and Remove from playlist; dropping tracks on the "new playlist" box under the tree makes one from them. Adding tracks a playlist already has asks whether to skip them or add them again. A playlist's header shows its track count and total length. The sidebar has two collapsible sections, On this Mac (Collection and playlists) and Devices (each stick with its tracks and playlists), each with a "+ New" menu (playlist or folder) and instant tooltips. A stick's right-click menu and its "+ New" show the edit actions greyed out until USB export can write playlists to the stick. Playlists edited or deleted in TuneOx stay that way on re-import.
- Dual player (spec part D) above the library, after rekordbox's DUAL PLAYER: stacked facing detail waveforms with one shared playhead and bar counters, overviews, BLUE/RGB/3Band waveforms drawn with rekordbox's colours (3Band default), beat grid, hot cue/memory cue/loop markers, transport (CUE press/release, beat jump, loops, hot cues, memory cues), tempo −/+/typed BPM/reset, pitch bend, BEAT SYNC (orange when it falls back to BPM sync), MASTER, Q, DUAL CONTROL, A-GAIN, band kills, crossfader, mixer extras (EQ, channel faders, master), HOT CUE / MEMORY lists, loading by drag/context menu/double-click, rekordbox's EXPORT key map, error toasts. Cached waveform tiles and one animation loop driven by the engine clock (~1 ms of drawing per frame); frontend unit tests under `bun test`.
- Cue editing: MEMORY button, M / X (set / delete the memory cue the deck is on), ⌘1–3 (⌘⇧ for deck B) to clear hot cues A–C, ✕ on HOT CUE and MEMORY rows; cue colours and comments straight from the deck state; the detail panel refreshes after a deck edits its track.
- Dragging the enlarged waveform scrubs smoothly (`deck_scrub`); a playing deck plays on when let go.
- Preview column in the track table: overview thumbnails (only rows on screen fetch, cached) with a play/stop button; clicking previews from that spot, with a moving playhead.
- Toolbar: quantize resolution (Q 1/8 · 1/4 · 1/2 · 1) and SYNC BEAT · BAR, persisted and applied at launch. Error toasts say Deck A / Deck B in sentences. The track table only scrolls to the selection on keyboard moves or a search that still matches it.

**Waveform data** (`get_waveform`)
- All six rekordbox waveforms (blue, RGB, 3-band × overview, detail) decode from ANLZ files on demand into `tuneox_core::Waveform` (~0.2 ms for a 5-minute detail waveform), with the 3-band gains (`PWVC`).

**Own analysis (A05, A07, A10)**
- `analyze_tracks` analyses tracks rekordbox never analysed: 3-band overview and detail, RGB detail and BLUE detail in rekordbox's record layouts (150 columns/s, 1200-column overview), plus integrated loudness (BS.1770, gated), which sets the auto gain unless the track already has one. Results live in the `analysis` table (schema 7); `get_waveform` falls back to them. About 0.1 s for a 3-minute WAV.
- The desktop runs it on background threads (half the cores, own library connections) so browsing isn't blocked: added music is analysed automatically, and so is anything left at launch. The sidebar footer shows "Analyzing N tracks…" with Stop (`cancel_analysis`); the track menu has Analyze; waveforms and the detail panel refresh as each track finishes (`analysis_status`). The CLI and MCP server analyse before returning.

**Research** (see `research/`)
- `master.db` schema and field encodings, cue kinds (1–3, 5–9 = hot cues A–H; 4 = slotless loop exported as a memory loop), key notations, local ANLZ files carry no cues, `.3EX` = MessagePack audio embeddings.
- MP3 timing (`mp3-timing.md`): rekordbox plays a non-FFmpeg Xing/Info header frame as a frame of silence (26.1 ms) and doesn't trim encoder delay; TuneOx's decoder matches it, so imported cues and grids line up on MP3s (verified on 50 tracks against rekordbox's own waveforms).
- Waveforms (`waveforms.md`): every ANLZ waveform layout; 3-band bytes are low/mid/high (Deep Symmetry has the order wrong); `PWVC` = 3-band gains; `PVDI` = vocal detection.
- Decks (`rekordbox-decks.md`): rekordbox's DUAL PLAYER layout and controls, CUE/hot cue/memory cue/loop/quantize/beat jump rules, tempo and sync behavior, how each waveform style is drawn and colored, the 62-color hot cue palette and per-slot defaults, the EXPORT keyboard map.
- USB formats: which players read Device Library vs OneLibrary; a fresh rekordbox 7.2.19 export dissected (cues live in ANLZ files; OneLibrary `cue` table is empty; `.DAT` holds hot cues A–C only).

## In progress

**Rekordbox parity audit**
- [Source audit and feature backlog](audits/2026-12-08-rekordbox-parity.md) completed against commit `3385561`; fresh full runtime/hardware validation remains open. Installed/running reference verified as rekordbox **7.3.0.0379**. Frontend: 57 tests and production build passed; formatting passed. Exact-commit upstream CI succeeded historically; fresh local Rust tests/clippy are blocked by dependency download/DNS.
- Ghidra 12.2 and JDK 25 are installed and named in saved REA configuration; the live MCP connection has not loaded that configuration. A scoped CLI fallback also reports `baseline_unavailable` despite direct Java/Javac version checks succeeding. Native decompilation remains unverified.
- [Runtime continuation](audits/2026-12-08-runtime-validation.md): 114 Rust tests passed across core/library/audio/Pioneer/commands/MCP; one real-device test intentionally ignored. Desktop check, test-target compilation (zero tests), clippy and debug app bundle passed. CLI/full-workspace checks remain blocked; fixture-backed interactive QA hit a launch timeout.
- Public importer probes now reproduce lost local edits, committed WAL tracks omitted, cyclic playlists dropped without warnings and stale beat grids. Public commands with desktop-like mutex routing reproduced queued pause delays of 657–676 ms under database contention. Backend 100k pagination/serialization took a median 2.694 s in debug; narrow searches stayed below 1 ms. Desktop/backend punctuation-search results differ. Earlier engine findings remain confirmed. Local cue-format research and actual 7.3 fixture limitations are linked from the audit; REA MCP calls remain stopped.
- REA feature-surface pass (REA now reports Ghidra and Hopper available): bundle inventory, cloud agent ASAR and 5,818 app class names mapped to subsystems in [research/rekordbox-7.3-feature-surface.md](../research/rekordbox-7.3-feature-surface.md). Adds backlog items to the audit: beat-grid edit operations, neural beat/auto-cue/embedding models, per-attribute Related Tracks, relocate/duplicates/backup/trash, and 7.3 `master.db` tables the importer skips (stem cues, hot cue bank lists, related-track rules, sampler, censor, tag list, trash). Ghidra (through REA) then located the OneLibrary writer (`db::DevSqliteDBController`) and the 7.3 two-format merge: it pulls the user's chosen device playlists/history into the collection, then clears and rewrites OneLibrary and checkpoints the WAL ([research](../research/rekordbox-7.3-usb-unification.md)). TuneOx's export plan: write both formats from its own library each time. `export.pdb` is written by the DeviceSQL engine linked into rekordbox, not by rekordbox's own code, so the Device Library writer must be TuneOx's own; 7.3 also adds `rekordbox/exportSyncCore.db` to sticks (not yet examined).
- Parity checklist: [docs/parity/checklist.toml](parity/checklist.toml) lists 153 rekordbox features with the commands, UI and tests that prove each one. Run it with `python3 scripts/parity_check.py`, or add `--run` to execute the test suites. CI runs it as an informational, non-blocking job (`.github/workflows/parity.yml`). Current static count: 17 done, 5 need QA, 6 partial, 106 missing, 19 manual-only. A strings pass placed `exportSyncCore.db` in 7.3's merge/update flow and found the stick limits (10,000 tracks per playlist, 1,000 lists, 999 histories), now checklist items U12–U13.

**Decks: waveforms, preview player and dual player** (spec: [specs/decks.md](specs/decks.md))
- Parts A (research), B (waveform data), C (audio engine + deck commands) and D (deck UI) are done, with the follow-ups (cue editing, scrubbing, preview player, quantize resolution, bar sync); see above.
- Next: key lock / master tempo.

## Next

Ordered from the [parity checklist](parity/checklist.toml) (2026-12-08: every existing test passes; 7 of the 20 P0 items are missing). Data safety comes first, because every later feature writes to the library.

1. **Stop losing edits (P0, I01–I07).** Re-import keeps TuneOx cue and gain edits; a write-behind save queue; a failed save rolls back or shows as unsaved; two decks on one track converge; import reads WAL pages; a rejected command restores the UI value; one ±dB gain policy.
2. **USB sticks (P1).** Design: [specs/usb-export.md](specs/usb-export.md), one library on the stick with a "Works on" tick per player family. Browsing a stick is in (U08: Devices in the sidebar, double-click loads a track). Device Library export is in for older players (U02, "Export to USB…") and checked on an XDJ-RX3: browse, sort, deck title, waveform, cues, beat grid. Playlist editing on TuneOx-written sticks is in as commands (U14, no UI yet). Next: OneLibrary (`exportLibrary.db`, needs the keys) for newer players, CDJ-3000/2000NXS2 checks, U04–U05 and U12–U13. This is what makes TuneOx usable at a gig.
3. **A library without rekordbox (P1, L02, P01–P02, T01).** Composer and disc number (schema change), missing-file relocation (L05) and duplicates (L06). Adding files and folders (L02), tag editing (T01, T03), the trash (L04) and playlist editing are done. Today every track has to come from a rekordbox import.
4. **Own analysis (P1, A01, A04).** BPM and beat grid, then key, for tracks rekordbox never analyzed. Waveforms, auto gain and the background queue (A05, A07, A10) are done. Then grid editing (R01–R05).
5. **One library owner (P1, I10–I12).** Desktop, CLI and MCP share one process; undo/redo.
6. **Sidebar design (V09).** rekordbox's left column puts every source in one place: Collection, Playlists, Devices, Histories, iTunes/Apple Music, the streaming services (Beatport, Beatsource, SoundCloud, TIDAL, Spotify), Dropbox and Google Drive. Design how TuneOx fits these in (sections, an icon rail, or a source switcher), with mockups to pick from, before adding more sources. Today's sidebar is Collection, Playlists and Devices.

Shipping: [releasing.md](releasing.md) covers updating your installed app from the repo and building the `.dmg` installer.

## Known gaps

- Added files have no beat grid or (unless tagged) BPM and key until TuneOx detects them (A01, A04); waveforms and auto gain come from its own analysis.
- Own analysis is close to rekordbox, not identical. Checked on 395 rekordbox-analysed tracks: the auto gain (rekordbox's −10 LUFS target) is within 0.5 dB of rekordbox's for 96 % of tracks (median 0.11 dB). The 3-band levels match on average, but the shapes correlate 0.86 / 0.72 / 0.73 (low / mid / high), because rekordbox's band filters aren't known. No BLUE or RGB overview is generated, so those overviews fall back to 3-band. Re-analysing doesn't change an auto gain the track already has.
- **Hands-on check needed: playlist reorder drop line.** While dragging rows within a playlist, the highlight is always a line at the top of the row under the pointer, but dragging downward drops the tracks below that row. Try it in the app and decide whether the line should follow the drag direction.
- The desktop app doesn't notice library changes made by another process (CLI/MCP) until it's reopened.
- Smart playlists are imported with their rules but not evaluated.
- Beat grids are stored per beat (~12 bytes/beat); a 10k-track library is ~106 MB. Can be packed much smaller without losing precision.
- The desktop app and MCP server both open the library file directly; the planned "one process owns the library" socket isn't built yet.
- rekordbox's normal scrolling waveform is computed from the audio at load time; drawing ANLZ data gives the CDJ / MIX POINT LINK look. Matching the smoother desktop look needs our own waveform generation.
- Remaining waveform/deck unknowns (exact RGB overview layering, played-portion dimming, crossfader curve, some defaults) are listed under "Open questions" in `research/rekordbox-decks.md` and `research/waveforms.md`. `PVDI` (vocal detection) isn't decoded.
- Gain policy (I07): a trim saved in TuneOx reloads as set (mixer range ±24 dB); a gain imported from rekordbox is capped at ±12 dB. The UI knob is ±12 dB.
- Decks: no key lock / master tempo yet (pitch follows tempo; rekordbox defaults it off; time-stretching is next, see the spec's "Later"), no headphone cue output, slip, reverse or jog (rekordbox's EXPORT players have none either).
- Re-import keeps cues and A-GAIN trims edited in TuneOx (schema 3 marks a track's cues/gain as edited). It's per track: once a track's cues are edited in TuneOx, later cue changes made to that track in rekordbox aren't imported (the report counts them as `kept_tuneox_cues`). There's no "take rekordbox's cues again" action yet.
- Deck edits (cues, A-GAIN) save through a write-behind queue in the desktop (`tuneox_commands::Saver`, its own connection, waits up to 60 s for an import's lock), so deck commands never wait on SQLite. A failed save resets every deck holding the track to the library's cues/gain and shows a toast (`tuneox://save-failed`). `deck_load` waits for queued saves first. The CLI and MCP server still save before returning. Quitting writes queued saves first. Not yet checked by hand during a real import.
- Decks: no automatic active loops, Smart Cue or cue colour/comment editing yet.
- Decks: a few behaviors are still guesses (the spec's "Open behavior questions"): pitch bend amount, crossfader curve, some defaults, a deck starting stopping the preview, MEMORY's "just after loop play", the scrub feel constants.
- Decks: the output is always the default device (no device picker); AAC is LC only (symphonia has no HE-AAC); 24-bit sources are stored at 16 bits.
- Deck UI gaps (spec part D, "Not built"): key shift / KEY SYNC / MT, INFO tab, phrase bars, artwork, the Matching button, preview keys (⌘P, ⌘[) and cue markers on preview thumbnails. How the scrub sounds hasn't been judged by ear yet.
- Hands-on QA in the real window (2026-10-12, muted): loading by double-click and drag, facing 3-band/RGB/BLUE waveforms, beat sync alignment across the shared playhead, 60 fps at ~0.3 ms drawing per frame on Retina, overview seek, CUE set, hot cue jump-and-play, palette colors, kills, mixer extras and master handover all work. Bar sync was added since as an option.
- Hands-on QA of the follow-ups (2026-10-12): the preview column and preview playback, bar sync, the quantize resolution, MEMORY (a quantized memory cue, saved to the library), ⌘3 deleting a hot cue (saved), A-GAIN trims (saved as the track's gain; double-click restores it), scrubbing a paused deck (rests where let go) and a playing one (plays on) all work. A scrub that looked stuck during QA (most likely a stale screenshot) showed that a lost pointer-up would have left the deck held; scrubs now also end on a pointer-up anywhere in the window, lost pointer capture or window blur, and the engine lets go after 1.5 s without a command. The ✕ on cue rows was `display: none` until hover, so automation couldn't reach it; it now fades in instead.
- The detail panel refetches after deck cue/gain changes using a 300 ms timer. A delayed save can outlast that timer; it needs a commit/revision event.
- A cue edit on one deck (hot cue store/delete, MEMORY set/delete) now also goes to the other deck when it holds the same track (I04). Audit findings: Cyclic playlist parents and stale analysis need explicit handling. See the audit for evidence and reproduction criteria.
- Import now copies `master.db` together with `master.db-wal` (retrying if a checkpoint rewrites the main file mid-copy), so changes rekordbox committed but hasn't checkpointed are imported (`import_sees_committed_wal_changes`). Not yet checked against a live rekordbox 7.3 library.
- A rejected mixer command puts the engine's last reported value back on screen, keeping any newer queued changes (I06). Deck commands already undo their optimistic patch on failure.
- rekordbox 7.3's Performance UI exposes hot cues A–P; TuneOx engine/UI are limited to A–H. Static index conversion supports candidate I–P kinds 10–17, which the importer currently exposes as memory cues with raw kind retained. Disposable DB/export verification and public-import runtime tests remain open.

## Decision log

- **2026-12-08** Established a versioned 7.3.0.0379 audit baseline, feature inventory and prioritized backlog. Preserve edits and command correctness before expanding preparation/export/performance scope; retain explicit runtime and hardware verification gates.
- **2026-10-12** Stack: Rust core + Tauri 2 (React/TS) UI. The core is headless; every feature is a command.
- **2026-10-12** License GPL-3.0.
- **2026-10-12** rekordbox DB keys are injected at build time (GitHub secrets / `.keys.env`), never committed.
- **2026-10-12** Export order: OneLibrary first (XDJ-AZ test unit reads it; plain SQLite), then Device Library (CDJ-3000).
- **2026-10-12** LLM control is a core requirement: one command registry serves the UI, CLI and MCP.
- **2026-10-12** Every rekordbox paid feature is free in TuneOx ([feature-parity.md](feature-parity.md)).
- **2026-10-12** Imported tracks keep pointing at rekordbox's ANLZ files for waveform data instead of copying 3.9 GB of analysis.
- **2026-10-12** Big features are built by parallel agents in worktrees against a written spec in `docs/specs/`, orchestrated and merged by one session.
- **2026-10-12** Audio engine crates: symphonia (decoding, incl. AIFF), cpal (output), rtrb (command queue), triple_buffer (state out). Tracks are decoded fully into memory as 16-bit stereo (4 bytes/frame) rather than streamed: seeks, hot cues and loops never touch the disk, at ~11 MB per minute per deck.
- **2026-10-12** Playback commands are effect class `playback`. In the desktop app they run on their own `Context` (second library connection, shared engine) so library work never delays a deck.
- **2026-10-12** A command that can write the library is `edit` even when it also plays (`deck_hot_cue`, `mixer_set`, the cue edit commands). The desktop routes engine commands by a separate `player` flag on each command (`Command::PLAYER`), not by effect class.
- **2026-10-12** Cue edits made on a deck and A-GAIN trims save to the library at once, as rekordbox does; a trim becomes the track's `auto_gain_db` (rekordbox overwrites its gain the same way) rather than a separate column.
- **2026-10-12** Bar sync (beat sync aligning downbeats) is a TuneOx extra beyond rekordbox, off by default.
- **2026-10-12** A held scrub lets go by itself after 1.5 s without a command; the UI re-sends its position every 250 ms while the pointer is down. A lost pointer-up, a reloaded window or an agent that forgets `end` can't leave a deck held.

## Test setup the maintainers use

- rekordbox 7.2.19 on macOS with a ~10k-track library.
- Hardware: XDJ-AZ (OneLibrary); CDJ-3000s (Device Library) available for testing.
- A reference USB export (one playlist, four AIFF tracks) and a real gig stick, kept locally in `.re/fixtures/` (never committed).
