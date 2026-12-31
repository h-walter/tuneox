# USB export: one stick, any player

Status, 2026-12-31: built; what's left is checking on more players. In detail: the stick reader (U08) and the Device Library export (`export_usb`, "Export to USB…") are built; the export is checked on an XDJ-RX3 (browse, sort, deck title, waveform, cues, beat grid). Playlist editing on any stick is built (sidebar and track menu; drag to move; tracks added to a stick or exported are analysed first if they haven't been, and ones there without analysis get it): `export.pdb` is patched in place, rewriting only the tables an edit touches, so rekordbox-written sticks keep their history and artwork. The merged reader is built: a stick shows one track list and one playlist tree from both `export.pdb` and `exportLibrary.db` (tracks matched by path; a playlist with the same name but different tracks shows twice, the OneLibrary one as "Name (newer players)"); a OneLibrary-only stick opens too. Playlists only in OneLibrary are read-only for now. The OneLibrary writer is built too: `export_usb` writes `exportLibrary.db` from the same plan as `export.pdb` (same playlist and track IDs) when the build has the key, and the stick playlist commands carry each edit over to OneLibrary (`onelibrary::sync_playlists`: playlists that match in both are replaced, ones only in OneLibrary are kept, undo restores both files). Checked by round-trip and on copies of real sticks; not yet on a newer player. Histories come home (`import_usb_history`): when a stick is plugged in and again before an export replaces its library, each player history goes into TuneOx's History (sidebar), with plays matched to collection tracks by title and file size (or title and artist) and their play counts raised; a session the player kept adding to grows instead of repeating. `stick.json` is written on every export (stick ID, formats, time, each audio and analysis file with its size, the source each audio copy came from, and the playlist IDs); exports skip audio already copied from the same unchanged file and remove the audio and analysis files only an earlier export needed, and playlist edits in TuneOx keep its playlist list current. Exports reuse audio already on the stick: a file stays where the last export put it when its artist or album changes, a copy whose only change is its tags or embedded cover isn't copied again (audio compared with tags set aside), and on a stick TuneOx didn't write, a track whose audio rekordbox already put there is pointed at that file instead of copied; analysis files are only rewritten when they changed. `stick.json` also records what was exported (library, playlists, players), and `sync_usb_sticks` exports it again on request. The app doesn't run it by itself: the stick is the source of truth (step 3 below). Exports and syncs run on their own library connection, so browsing, waveforms and decks keep working; the toolbar shows the job, and a deck loading from that stick says it's slow because of it. Cue changes come home too (`import_usb_cues`, same moments): export records per track the cues it left on the stick and the library's cues (`PIONEER/TuneOx/cues.json`), and the rule in step 5 below is applied per track. It reads the player's cues from the track's analysis files (checked on an XDJ-RX3). The next export writes the library's cues into the stick's analysis files, so the player's cues that came home stay on the stick, and so do cues edited in TuneOx (U03). Songs, playlists and tag edits made elsewhere come home too (`import_usb_changes`, which also runs the history and cue imports): see Bringing player-side changes home.

## The goal

A DJ thinks of a stick as one thing: "my tracks and playlists, ready to play". rekordbox makes them think about two. In TuneOx a stick is one library. The user ticks which players it should work on, and the export writes whatever files those players need. They never see, browse or manage two libraries.

## Why rekordbox is confusing

Pioneer players read one of two databases on a stick, and newer players read only the new one ([research/usb-export.md](../../research/usb-export.md)):

| OneLibrary (`exportLibrary.db`, encrypted SQLite) | Device Library (`export.pdb`, DeviceSQL pages) |
| --- | --- |
| CDJ-3000X, XDJ-AZ, OPUS-QUAD, OMNIS-DUO | CDJ-3000, XDJ-XZ, XDJ-RX3, XDJ-RR, CDJ-2000NXS2 and older |

rekordbox's internal name for OneLibrary is "Device Library Plus". From the rekordbox 7.3.0 interface text (`Resources/locale/*.lang`) and a 7.3 stick (WALTER):

- **The two are separate settings.** In EXPORT mode preferences the user selects Device Library, Device Library Plus, or both. Old help text says Device Library Plus "is not compatible with the existing Device Library".
- **Both show up as separate libraries.** "If both Device Library and Device Library Plus are selected, two libraries appear under Devices in the Tree View." The same stick appears twice, with two playlist trees.
- **They drift apart.** Players write back to the database they read: histories, playlists made on the player, hot cue bank lists. Work done on an XDJ-AZ lands in OneLibrary only, and work done on a CDJ-3000 lands in Device Library only. rekordbox has strings for exactly this: "Playlists found only in OneLibrary", "Histories with relatively new DJ equipment (OneLibrary)".
- **Repair is a manual merge.** 7.3 added "Make Device Library and OneLibrary the same". It shows both versions of each playlist, history and hot cue bank list, and asks the user to pick when "a playlist has the same name in both libraries but contains different tracks". Then it imports the picks back into the collection, clears OneLibrary, and rewrites it ([research/rekordbox-7.3-usb-unification.md](../../research/rekordbox-7.3-usb-unification.md)). Older sticks get a separate "Convert to OneLibrary" step.
- **Some settings are stored twice.** The stick's backup record (`PIONEER/DeviceLibBackup/rbDevLibBaInfo_*.json`) has both `background_color` and `background_color_libplus`, plus `merged_device: 1` once the merge has run.
- **A player can prefer one.** "CDJ-3000 with firmware ver. 3.30 or later support both … OneLibrary takes precedence." The same stick can show different playlists on two CDJ-3000s with different firmware.

The root cause is that rekordbox treats each database as its own library, with its own edits, and reconciles them afterwards. The user feels that as importing twice and managing two trees.

## How TuneOx does it

### One source of truth

The TuneOx library is the only library. A stick is an **output** of it, like a rendered file. Every export builds one plan from the library and writes each ticked format from that plan. TuneOx never writes one format from the other, and never edits a stick's database in place, except for the stick playlist commands (U14), which patch `export.pdb` table by table. Both formats then always match, because they come from the same data in the same run.

```
TuneOx library ──► export plan ──┬─► copy audio      (/Contents/…)          shared
                 (tracks, lists, ├─► write ANLZ files (/PIONEER/USBANLZ/…)   shared
                  cues, grids,   ├─► artwork          (/PIONEER/Artwork/…)   shared
                  histories)     ├─► [x] Device Library → export.pdb + exportExt.pdb
                                 └─► [x] OneLibrary     → exportLibrary.db
```

Both formats already share audio and analysis on real sticks: OneLibrary's paths point at the same `/Contents` and `/PIONEER/USBANLZ` files as `export.pdb`. So adding the second format costs one more database file, a few MB, not a second copy of the music.

Players find a track's analysis files by folder name, not by the path stored in `export.pdb`: they compute `/PIONEER/USBANLZ/P<3 hex>/<8 hex>` from the audio path themselves (a hash of its UTF-16 code units, mod 200003). TuneOx reproduces rekordbox's naming exactly (`analysis_dir` in `export_usb.rs`, checked against 465 rekordbox exports). An XDJ-RX3 test showed tracks whose folders were named any other way get no waveform, cues or beat grid, even with a correct stored path.

Players also need two parts of `export.pdb` that browsing alone doesn't reveal, both found on an XDJ-RX3 by swapping tables between a rekordbox file and TuneOx's: table 19's single row (track count and export date) and filled index pages. Without them the stick browses and plays, but the deck shows no title and the track list can't be sorted.

### What the user sees

- **One entry per stick under Devices.** Opening it shows one track list and one playlist tree, whichever formats are on it. No "Device Library" vs "OneLibrary" anywhere in normal use.
- **A "Works on" choice per stick,** shown in the export dialog and the stick's right-click menu. It's worded by player, not format:
  - [x] **Newer players**: CDJ-3000X, XDJ-AZ, OPUS-QUAD, OMNIS-DUO
  - [x] **Older players**: CDJ-3000, XDJ-RX3, XDJ-XZ, CDJ-2000NXS2 and earlier

  Both are ticked by default. The choice is remembered per stick (keyed by the stick's own ID, see below), with a default in Preferences. Unticking one removes that database from the stick on the next export.
- **An export is "sync this stick".** Pick playlists (or "everything"), then press Export. A second export copies only new or changed audio and analysis, and rewrites the databases. The databases are small: 3 MB for 4,000 tracks.
- **Filesystem warnings in plain words** (not built yet). For example: "This stick is exFAT. XDJ-RR and CDJ-2000NXS2 can't read it." ([research/usb-export.md](../../research/usb-export.md))

### Bringing player-side changes home

Players add things to a stick: play history, playlists made on the player, cue changes. rekordbox on another computer adds songs, playlists and tag edits. With one source of truth these have to come back into TuneOx before an export overwrites them. `import_usb_changes` does it when the stick is plugged in, and every export runs it first; if it fails, the stick isn't written. There's no merge screen:

1. **Histories** import into TuneOx's history. They're facts about what was played, so there is nothing to choose.
2. **Songs TuneOx didn't put there** are matched to the collection by title, artist and length. Ones it doesn't have are copied to `~/Music/TuneOx/Imported from <stick>` with their grids and cues.
3. **Playlists don't come home.** Only the tracks do: a stick's playlists stay on the stick (browse them under Devices). Two copies of every playlist, one per stick, would get confusing. The stick is the source of truth: TuneOx never pushes library changes to a stick on its own. Only an export you start writes the library's playlists to it, and it replaces only the playlists an export wrote: ones made on a player, in rekordbox or in TuneOx's stick view are kept with their songs (`keep_stick_playlists`). Editing a stick's playlists in TuneOx changes only the stick.
4. **Tag changes** come home without a prompt. `stick.json` records a hash of each track's tags as written. A track's tags changed on the stick if `export.pdb` was rewritten after the export and the hash differs; they changed in TuneOx if the library's hash differs. If only one side changed, that side wins. If both did, the newer change wins: `export.pdb`'s modification time against the track's `updated_at`. On any stick, including one rekordbox wrote, tags empty in the collection are filled from the stick, and the stick's cover is embedded in audio files that have none (the cover in the stick's copy of the audio, else rekordbox's 240 px one). Where both sides have a value, the collection's stays: `export.pdb` has no per-track edit time, and its modification time only says when the whole file was last written. A track TuneOx wrote whose tags are unchanged on the stick is left alone, so a field cleared in TuneOx stays cleared. Tracks are matched by the file TuneOx exported them from, else by title, artist and length (a stick another library exported). Like every import, one undo takes it back, covers included.
5. **Cue changes made on players** (an XDJ-RX3 saves them into the track's analysis files) come home through `import_usb_cues`: each export records the cues it left on the stick and the library's cues in `PIONEER/TuneOx/cues.json`. If only the player changed a track's cues, the player's replace the library's; if both changed, the library keeps its cues and gains the player's new ones as memory cues.
6. Then export as usual. Export writes the library's cues into each analysis file it copies (`AnlzFile::with_path_and_cues`), laid out as rekordbox does: a `.DAT` gets hot cues A–C and every memory cue in `PCOB`; an `.EXT` gets the hot cues after C in `PCOB` and all of them in `PCO2`, with rekordbox's palette index and pad colour. So cues edited in TuneOx and cues brought home from a player both end up on the stick. Hot cues past H are left off, because players have only eight. Checked on an XDJ-RX3: cues written this way show on the player. A track rekordbox never analysed gets analysis files built from TuneOx's own analysis (`anlz::build`: beat grid, blue, rgb and 3-band waveforms, cues), and a track brought in from a stick has that stick's analysis files copied next to the library (`analysis/<track id>`) when the stick is plugged in or the track is copied to the Mac, so exports don't depend on the stick it came from.

Not yet: a stick shared by two Macs. Rating, colour and key come home with the tags; BPM doesn't, because it follows the beat grid in the analysis files. A later rekordbox import still overwrites rating, colour and key.

A stick last written by rekordbox goes through the same steps the first time. That's how a user moves an existing stick to TuneOx without losing anything.

### Knowing which sticks are ours

TuneOx writes `PIONEER/TuneOx/stick.json` with:
- a stick ID,
- the ticked formats,
- the time of the last export,
- a list of what it wrote: file path and size per audio and ANLZ file, for audio the source file's path, size and modification time, and the playlist IDs and names (kept current by TuneOx's own stick edits; playlists made on a player aren't listed).

No content hashes yet: size and modification time are enough for one Mac. Hash the files before two Macs share a stick.

This drives incremental export, tells "made on the player" apart from "written by TuneOx", and lets two Macs share a stick safely. Players ignore unknown folders under `PIONEER/` (rekordbox already keeps `DeviceLibBackup/` there).

### Safety

- **Writes are crash-safe.** Write each database to a temp file next to it, fsync, then rename over the old one. Run a full WAL checkpoint and close the SQLite file before the rename, so no `-wal`/`-shm` is left behind. Audio and ANLZ files are written before the databases, so a pulled stick never has a database pointing at missing files.
- **Check free space first,** including copies of the databases.
- **Apply rekordbox's limits, with a warning when trimming:** 10,000 tracks per playlist, 1,000 lists and folders, 999 histories. Check path length and invalid characters.
- **Never touch** `PIONEER/extracted/` (credentials) or rekordbox's `DeviceLibBackup/`.

## What was built

The plan as written. All of it is built except the filesystem warning; the checklist items have the current state.

| Piece | Checklist | Notes |
| --- | --- | --- |
| Export plan from the library | U01, U02 | Pure function, library → plan. Unit-tested. |
| Audio copy + ANLZ writer | U03 | Start by copying analysis rekordbox already made, with the path tag rewritten. Generate our own files once TuneOx analyses tracks (A01). |
| Device Library writer (`export.pdb`, `exportExt.pdb`) | U02 | Our own DeviceSQL page writer, since rekordbox's comes from a linked engine. Round-trip through `pdb::read`, and compare structure with the WALTER and ROCKITTRAX6 exports. [kimtore/rex](https://github.com/kimtore/rex) is a reference; its author says rekordbox opens its output but not to gig on it. |
| OneLibrary writer (`exportLibrary.db`) | U01 | SQLCipher with the 22-table schema from the reference export. Needs the key at build time (`.keys.env`). Without keys, the "Newer players" box is disabled with a reason. |
| Stick reader for OneLibrary, merged view | U08 | One tree from both formats, matched by path. |
| Bring-home step | U04 | Histories automatic, foreign playlists offered. |
| Incremental export, manifest, safety | U05, U12, U13 | `stick.json`, temp + rename, limits. |
| UI | V09 | One Devices entry, "Works on" ticks, Export dialog. |

**Order:** plan → audio/ANLZ → Device Library writer (testable here today, no keys) → merged reader and bring-home → incremental → OneLibrary writer (needs keys). Each format is done only after a real player loads the stick, with its firmware version recorded.

**Test hardware.** The XDJ-RX3 (Device Library) is the hardware we have, so the Device Library is the format we can prove on a real player. The DDJ-400 is a controller that plays from the laptop, not from a stick, so it doesn't test export. OneLibrary needs a borrowed newer player (XDJ-AZ, OPUS-QUAD, OMNIS-DUO or CDJ-3000X) before it counts as done.

## Open questions

- **Does an XDJ-AZ accept a stick with only `export.pdb`?** The official table says no.
- ~~Cue changes made on a player~~ Settled 2026-12-10: the XDJ-RX3 (firmware 1.19) saves cues into the track's ANLZ files (`.DAT` and `.EXT`) and not into `export.pdb`. A hot cue set on Air Race on HUGOTECH came home through `import_usb_cues`. The player also adds lines to `PIONEER/log/*-alog_1.json` (mount events).
- **`exportSyncCore.db`:** same key and schema as `exportLibrary.db`, and on WALTER (7.3) the same rows: rekordbox's copy of OneLibrary as of its last sync, presumably the base it compares against. Sticks from 7.2 don't have it, so players don't need it. TuneOx's export moves it aside (it would be out of date) and doesn't write one.
