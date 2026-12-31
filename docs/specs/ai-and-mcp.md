# AI and MCP: an agent can do anything TuneOx can

Status, 2026-12-31: the foundations, the artwork job and the AI panel are built. Items marked ✅ are built, 🟡 partly, and ➕ is still a proposal. The marks were checked against the command registry on 2026-12-31.

## The goal

Anything a DJ can do in TuneOx, an AI agent can do too, from outside the app (Claude Desktop, Claude Code, any MCP client) and from an AI panel inside it. The agent takes on the tedious library work: finding missing artwork and putting it where every player shows it, fixing tags, sorting out duplicates, preparing a gig. The DJ keeps the final say over anything that changes the library, their files or a stick.

The list below is long on purpose. Mark each item **yes / later / no**, and the decisions at the end settle the rest.

## Where it stands

- ✅ **Every command is exposed over MCP.** `tuneox mcp` serves the command registry over stdio (MCP 2026-07-28 and older clients). Each command has a JSON schema, a description written for models, and an effect that becomes MCP's read-only and destructive hints. Gap: the commands that write to sticks are declared `edit`, so they aren't marked destructive.
- ✅ **The UI goes through the same commands.** The desktop calls `run_command` for everything (`apps/desktop/src/api.ts`), so a feature in the UI is a command the agent can use.
- ✅ **The app and the agent share a live library** (I12). The app owns it and serves commands on a local socket; `tuneox mcp` and the CLI connect to that while the app is open.
- ✅ **Library-wide undo** (I11), with one step for a whole change set.
- ✅ **TuneOx writes tags and artwork into audio files** (`write_file_tags`, `set_artwork`), and USB export writes artwork.
- **TuneOx stays offline** (decided 2026-12-09, decision 6). An agent outside TuneOx (Claude Desktop, Claude Code) does the looking up and downloading, and hands TuneOx files on disk. TuneOx only goes online for the AI panel: Claude's API, and images the panel's agent found.
- ✅ **The AI panel's agent runs in the core** (`crates/tuneox-agent`, checklist AI04): every command is a tool, plus web search and fetch and `download_image`. `tuneox agent "…"` runs it from the command line, and the ✦ Assistant panel runs it in the app.

## Three ways in

```
 Claude Desktop / Claude Code / any MCP client        TuneOx app
        │ stdio: `tuneox mcp`  (proxy)                 ├─ AI panel (agent loop in the core)
        │ or HTTP: 127.0.0.1, token                    │
        └──────────────► app's local socket ◄──────────┘
                              │
                     command registry (one list)
                              │
                     library, files, sticks, decks
```

1. **External MCP over stdio (✅).** `tuneox mcp` is the way Claude Desktop and Claude Code start TuneOx. While the app is open it's a thin proxy to the running app, so an agent's edits show in the UI as they happen. When the app isn't running, it opens the library itself.
2. **External MCP over HTTP (not built; off by default).** The running app would also serve MCP over Streamable HTTP on `127.0.0.1` only, with a token shown in Settings, for clients that connect to a URL. It's never reachable from the network unless a later decision says so.
3. **The AI panel (✅).** A panel in the app where you paste an Anthropic API key and talk to an agent. It runs in the core, calling the same commands directly with no MCP hop. The key stays in the macOS Keychain and never reaches the web view.

Not built: a **Connect to Claude** section in Settings, with one button each for Claude Desktop and Claude Code that adds TuneOx as an MCP server (for Claude Code that's `claude mcp add tuneox -- tuneox mcp`). It also shows the HTTP address and token when that's on.

## The AI panel

**What it looks like**
- A side panel, toggled from the toolbar, docked beside the track list.
- A chat with streaming replies. Each tool call shows as a small line you can expand, for example "Searched 1,204 tracks without artwork".
- It knows what you're looking at: the open playlist or stick and the selected tracks go in with each message, so "fix the artwork on these" works.
- Recipe buttons for common jobs: *Find missing artwork*, *Clean up tags*, *Find duplicates*, *Prep a gig*, *What did I play last weekend?*
- Results can land in the track list. "Show me tracks over 128 BPM I haven't played this year" opens a temporary view the agent filled, which you can keep as a playlist.
- A running cost line for the chat (tokens and dollars). No budget (decision 8).

**How changes are approved** (this follows the commands' effects)

| Effect | In the panel |
|---|---|
| Read | Runs right away. |
| Edit (library) | Collected into a **change set**: a table of before and after (tags, artwork thumbnails, playlist changes). Apply all, apply some, or discard. Applying is one undo step. An "apply without asking" switch per chat for trusted jobs. |
| Writes to audio files (tags, artwork) | Decided: allowed. Always in a change set, with a backup of each file's old tags and artwork kept for undo. Only the tag section changes, never the audio. |
| Destructive, device writes (empty trash, export to a stick) | Always asks, every time. |
| Downloads | The agent's download tool fetches images it found (any site, decision 6); they're checked before they're kept. |
| Playback | Allowed only when you've switched on "agent may control the decks". |

Every applied change set goes in an **agent log** (what, when, which chat), and each one can be undone.

**Decided:** every change an agent makes is backed up and can be undone, whether it came from the panel or from any MCP client, and whether or not it was reviewed first. So this lives in the command layer, not in the panel. Before an agent changes a file, its old tags and artwork are kept. Checklist AI01.

**Built on the Claude API**
- **Model:** Claude Opus 5.5 (`claude-opus-5-5`) by default, with a picker for Sonnet 5.5 (cheaper) and Haiku 5.5 (bulk work). Effort `medium` for chat, `high` for big jobs.
- **Who runs the loop:** the app (Messages API with tool use). The tools act on the local library and files, so the app runs them itself. Rust has no official Anthropic SDK, so the core calls the HTTP API directly. That keeps the key out of the web view and lets `tuneox agent "…"` run the same agent from the command line.
- **Web search and web fetch** (`web_search_20260209`, `web_fetch_20260209`) are Anthropic's own server tools. Artwork and metadata lookups use them with nothing extra for us to host.
- **Tool search** (`tool_search_tool_bm25_20251119`, with `defer_loading` on rarely used tools) keeps 150-plus tools from filling the context. About 20 core tools always load, and the rest are found when needed.
- **Prompt caching** on tools and instructions. The tool list must keep the same order on every request, or the cache never hits.
- **Task budgets** cap the tokens one job can spend, so "fix all artwork" can't run away with the bill.
- **Refusals:** the server-side fallback is on, and the panel shows a clear message when a request is declined.
- **Other MCP servers** (later): the API's MCP connector can attach remote MCP servers to a chat (Discogs, Beatport and similar) with no code in TuneOx.

**Privacy:** the panel sends track metadata, file names and the tool results it asks for. It never sends audio. A setting can leave out file paths.

## Example job: missing artwork, start to finish

You say *"Lots of my tracks have no artwork. Find it and put it in properly."* The agent:

1. **Counts what's missing:** `find_tracks_without_artwork`, grouped by album (or by artist and title for singles), so a 12-track album is one lookup, not 12.
2. **Looks for candidates** with its own web tools, best source first (TuneOx stays offline):
   - MusicBrainz then Cover Art Archive (free, by artist and album), the iTunes Search API (free, good for commercial releases), and Discogs.
   - **SoundCloud and Bandcamp rips.** Many of your files are named like `scloudsave.com - Artist - Title`. For those, web search finds the SoundCloud or Bandcamp page, and the page's own cover image is the right one.
   - Web search as the last resort.
3. **Stages them:** the agent downloads each image to a file, then stages `set_artwork(track_ids, image_path)` steps in a change set. TuneOx checks each image is a real JPEG or PNG, at least 500 px and roughly square. No audio file is touched yet.
4. **You review a grid:** each track's current art (empty) next to the proposed one, with the source and how sure the agent is. Low-confidence matches are flagged. You untick any that are wrong.
5. **Apply:** `set_artwork` (new) writes the image into the file itself (ID3 `APIC` for MP3, FLAC `PICTURE`, MP4 `covr`, AIFF/WAV ID3 chunk) after backing up the old tags. It also updates TuneOx's artwork cache, so rekordbox, Apple Music, Finder and TuneOx all see it.
6. **On the players:** the next USB export writes the artwork onto the stick, in the Device Library and in OneLibrary, so it comes up on the CDJs and XDJs.
7. **Report:** "Added artwork to 214 tracks. 31 found nothing (list). 9 skipped by you."

Built: tag writing, change sets, undo, `find_tracks_without_artwork` (step 1, reading the files rather than a search filter) and `set_artwork` from an image file. USB export writes artwork, and the app has a review screen for staged change sets (artwork side by side, untick tracks, Apply or Discard). The AI panel uses it too.

## Everything it should be able to do

✅ have · 🟡 partly · ➕ not built. IDs are for marking up; checklist IDs are in brackets.

### A. Library and search
| ID | Capability | |
|---|---|---|
| A01 | Library summary, counts by genre, key, BPM range and file type | 🟡 counts only |
| A02 | Search with any filter: text, BPM range, compatible keys, genre, rating, colour, date added, play count, has artwork, analysed, file type, missing file | 🟡 text, BPM, key, genre, playlist |
| A03 | Saved queries and smart playlists from rules | ✅ `create_smart_playlist` |
| A04 | Library stats for the agent: BPM histogram, key spread, top artists and labels, growth over time | ➕ |
| A05 | "Tracks like this one": related tracks by key, BPM, genre, artist, label [B04] | ✅ `related_tracks`, `suggest_tracks` |
| A06 | Ask in plain words ("melodic techno around 124 I haven't played") and get a view | ➕ (agent + A02) |

### B. Tags and metadata
| ID | Capability | |
|---|---|---|
| B01 | Edit tags in the library, in bulk | ✅ `update_tracks` |
| B02 | Write tags into the audio files, with a backup and undo | ✅ `write_file_tags` |
| B03 | Read a file's tags and show where they differ from the library | ✅ `read_file_tags` |
| B04 | Clean-up suggestions: artist casing, "feat." style, strip `(Official Audio)`, `[PREMIERE]`, `scloudsave.com -`, stray track numbers | ➕ |
| B05 | Fill missing fields from the file name | ➕ |
| B06 | Fill missing album, label, year, genre and ISRC from MusicBrainz, Discogs, Bandcamp and Beatport | ➕ |
| B07 | Genre audit: map messy genres onto your own list, find tracks without one | ➕ |
| B08 | Rename and move files to a pattern (`Artist - Title.ext`), with the library following | ➕ |
| B09 | Ratings, colours, comments, My Tag in bulk | ✅ `update_tracks`, `tag_tracks` |

### C. Artwork
| ID | Capability | |
|---|---|---|
| C01 | Read a track's artwork | ✅ `get_artwork` |
| C02 | Find tracks without artwork, grouped by album | ✅ `find_tracks_without_artwork` |
| C03 | Look up candidates (Cover Art Archive, iTunes, Discogs, SoundCloud, Bandcamp, web) | 🟡 the agent's own web search |
| C04 | Download, check and stage an image for review | ✅ in the AI panel; outside agents download themselves |
| C05 | Set artwork: embed in the file, update the cache, undoable [L09] | ✅ `set_artwork` |
| C06 | Same artwork for every track on an album | ✅ `set_artwork` takes many tracks |
| C07 | Replace low-resolution artwork (under 500 px) | ➕ |
| C08 | Export artwork to sticks (Device Library and OneLibrary) | ✅ `export_usb` |

### D. Analysis
| ID | Capability | |
|---|---|---|
| D01 | Analyse, check progress, cancel | ✅ |
| D02 | Re-analyse a selection, with BPM range and key notation preferences | 🟡 `analyze_tracks` with ids; no BPM range |
| D03 | Loudness and auto-gain across the library | 🟡 analysed, not exposed as a job |
| D04 | Energy, mood and vocal presence per track | 🟡 vocals only (`get_vocal_regions`) |
| D05 | Phrase and section map (intro, drop, breakdown, outro) | ✅ `get_phrases`, `detect_phrases` |
| D06 | Find bad analysis: BPM double or half against the genre's normal range, low key confidence | ➕ |

### E. Cues and beat grids
| ID | Capability | |
|---|---|---|
| E01 | Grid edits: downbeat, shift, BPM, double, halve | ✅ |
| E02 | Set hot and memory cues directly (today it's through a deck) | ✅ `set_cues` |
| E03 | Automatic cues from rules: first downbeat, drop, last phrase before outro [C08] | ✅ `generate_cues` |
| E04 | Cue templates applied to a selection (A = first beat, B = drop, colours, names) | ➕ |
| E05 | Cue audit: tracks with no cues, cues off the grid, duplicate cues | ➕ |
| E06 | Copy cues between duplicate copies of a track | ✅ `copy_cues` |

### F. Playlists and set building
| ID | Capability | |
|---|---|---|
| F01 | Create, rename, move, delete, merge, reorder, set tracks | ✅ |
| F02 | Build a set: start and end BPM, key path, energy curve, length | ➕ |
| F03 | Score a transition between two tracks; suggest the next track | 🟡 `suggest_tracks` scores the next track |
| F04 | Playlist from a pasted tracklist (text, a screenshot of one, a 1001Tracklists or Spotify link) matched to your library, with what's missing | ➕ |
| F05 | Sort a playlist by key path, BPM or energy | ➕ |
| F06 | Remove duplicates from a playlist; find tracks in no playlist | ➕ |
| F07 | Export a playlist as M3U, a text tracklist, or rekordbox XML | ✅ `export_playlist_file`, `export_rekordbox_xml` |

### G. History and stats
| ID | Capability | |
|---|---|---|
| G01 | Bring history home from sticks; list and read sessions | ✅ |
| G02 | Most played, never played, not played since… | 🟡 play counts exist |
| G03 | A session as a tracklist (text, CUE sheet) to post | ➕ |
| G04 | Playlist from a session | ➕ |
| G05 | Count plays inside TuneOx too | ➕ [B09] |

### H. Collection health
| ID | Capability | |
|---|---|---|
| H01 | Add files and folders; trash and restore | ✅ |
| H02 | Missing files: find them, and relocate by searching folders | ✅ `list_missing_files`, `auto_relocate` |
| H03 | Duplicates: same audio, same tags, different quality; pick a keeper | ✅ `find_duplicate_tracks` |
| H04 | Audio files on disk that aren't in the library | ➕ |
| H05 | Watch folders: new downloads come in by themselves | ✅ `set_watch_folders` |
| H06 | Formats your players can't play (FLAC on an older CDJ), with conversion | 🟡 `convert_files`; nothing finds them |
| H07 | Library backup and restore | ✅ `backup_library`, `restore_library` |

### I. USB sticks and players
| ID | Capability | |
|---|---|---|
| I01 | List sticks, read both formats as one, export, edit playlists, undo | ✅ |
| I02 | History home | ✅ |
| I03 | Export preview: what will be copied, removed and replaced, before anything is written [U05] | ✅ `export_usb` with `dry_run` |
| I04 | Compare a stick with the library: what's missing, what's out of date | ➕ |
| I05 | Cue changes and playlists made on players coming home | ✅ cues, songs and tags; playlists stay on the stick on purpose |
| I06 | Space check and "will it fit" | ✅ in `export_usb` |
| I07 | Player settings on the stick (MYSETTING) [U06] | ✅ `set_player_settings` |

### J. Import and other apps
| ID | Capability | |
|---|---|---|
| J01 | rekordbox library import | ✅ |
| J02 | rekordbox XML in and out [M06] | ✅ `import_rekordbox_xml`, `export_rekordbox_xml` |
| J03 | Serato, Traktor, Engine DJ import | ➕ |
| J04 | Apple Music, Spotify, Beatport, SoundCloud playlist import (matched to your files, with what you don't own) | 🟡 Apple Music only |

### K. Decks and playback
| ID | Capability | |
|---|---|---|
| K01 | Load, play, cue, loop, sync, tempo, hot cues, mixer | ✅ |
| K02 | Preview a part of a track ("play me the drop") | ✅ `preview_play` from a position |
| K03 | What's playing and what's coming up | 🟡 `player_status` |
| K04 | Automix and mix recording, controlled by the agent | ✅ `automix_start`, `record_start` |

### L. Listening for the agent
| ID | Capability | |
|---|---|---|
| L01 | Waveform data | ✅ `get_waveform` |
| L02 | A short text summary of a track's sound: energy curve, sections, vocals, key confidence | ➕ |
| L03 | Similar-sounding tracks from audio embeddings, all local [B05] | ✅ `suggest_tracks` |

### M. Driving the app
| ID | Capability | |
|---|---|---|
| M01 | Open a playlist, stick or view; select tracks; show results in the track list | ➕ |
| M02 | Show a message or change-set review to the user | ✅ `stage_changes` |
| M03 | Undo and redo, list recent changes [I11] | ✅ `undo`, `redo`, `list_history_of_edits` |
| M04 | Read and change settings | ✅ `get_settings`, `set_settings` |
| M05 | Follow changes live (`subscribe_events`) [I12] | ✅ `subscribe_events` |

### N. Agent plumbing
| ID | Capability | |
|---|---|---|
| N01 | Long jobs with progress and cancel | ✅ analysis and export |
| N02 | `dry_run` on every bulk edit | 🟡 some commands |
| N03 | Change sets: stage, review, apply, discard, undo | ✅ `stage_changes`, `apply_change_set` |
| N04 | Agent log | ✅ `list_history_of_edits` |
| N05 | MCP resources: the library, a playlist, a track as readable resources | ➕ (architecture says yes) |
| N06 | MCP prompts: the recipes as prompts any MCP client lists | ➕ |
| N07 | Batching: one call for 1,000 tracks, not 1,000 calls | 🟡 |
| N08 | Network allow list and download checks | ➕ |

A rekordbox MCP server is already installed here (reklawdbox). Several of its tools match items above and are worth matching or beating: duplicate, broken-link and orphan-file scans, tag normalisation suggestions, genre audit, Discogs, MusicBrainz and Bandcamp lookups, cover art embedding, set building and transition scoring, and its "preview changes, then write" flow, which is the same idea as change sets.

## Keeping the MCP complete as TuneOx grows

1. **One list, generated everywhere.** The command registry stays the only definition. MCP tools, the AI panel's tools and the CLI all come from it, so a new command shows up everywhere with no extra work. (True today for MCP and the CLI.)
2. **No UI-only features.** The UI calls only `run_command`. A review check fails a change that adds a Tauri command outside the registry. The one exception is `agent`, the AI panel's own chat plumbing (send a message, save the key, answer a question), which isn't a library feature an agent could use.
3. **Tests over the catalog**, in CI:
   - every command appears in `tools/list` with a schema, a description and its effect hints;
   - every description passes a short lint (says what it returns, names its units, mentions `dry_run` where there is one);
   - (not built) a generated `docs/mcp-tools.md` that must match the registry, so the diff shows each change to what agents see.
4. **The parity checklist names commands.** `scripts/parity_check.py` already lists checklist commands that don't exist yet. That's the MCP to-do list.
5. **Agent evals** (decision 9). A small set of real jobs ("add artwork to these 10 tracks", "build a 60-minute set from this playlist", "find the duplicates") run against a fixture library through the panel's agent, with checks on the result. They run on demand or nightly with the API key secret, and catch a renamed field or vague description before users do. Each run costs a little money.

## Suggested order

Steps 1, 2 and 4 are built.

1. **Foundations** (decided: these come first; done): the app owns the library and serves commands on a socket (I12), library undo (I11) with backups for every agent change (AI01), change sets (AI03), tag writing (L07). No HTTP client: TuneOx stays offline (decision 6).
2. **The artwork job** (checklist AI02), end to end, once the foundations are in.
3. **Depth where it pays:** the rest of artwork (C), tag clean-up and lookups (B), collection health (H), export preview (I03), MCP resources and prompts.
4. **AI panel, first version:** key in the Keychain, chat, streaming, tool-call lines, change-set review, web search and fetch, the artwork and clean-up recipes, a cost line.
5. **DJ intelligence:** set building and transitions (F02, F03), auto cues (E03), audio summaries (L02), tracklist import (F04).
6. **Reach:** HTTP MCP, other MCP servers in the panel, agent evals in CI, other apps' imports.

## Decisions to make

1. **Which items above:** mark each yes, later or no.
2. **AI provider:** **Decided (2026-12-09):** Claude now (Opus 5.5 by default, Sonnet and Haiku in a picker), with the agent loop kept behind one interface so another provider can be added later.
3. **Writing into audio files:** **Decided:** yes. Tags and artwork go into the files themselves (the tag section only; the audio is never touched), so every app sees them. Each file's old tags and artwork are backed up first, and undo puts them back (AI01). Needs a tag-writing library (for example `lofty`).
4. **Approvals:** **Decided:** undo and a backup for every agent change (AI01). **Decided (2026-12-09):** edits are staged for review by default, and a chat can switch on "apply without asking". Destructive and stick writes still always ask.
5. **Who runs the agent:** **Decided (2026-12-09):** the app's core, with the key in the Keychain; `tuneox agent` runs the same agent from the CLI.
6. **Downloads:** **Decided:** TuneOx doesn't download. An outside agent fetches images and hands TuneOx files on disk. In the panel (decided 2026-12-09) the agent finds an image and asks for it by URL; since the panel's agent runs inside TuneOx, its download tool fetches that URL (any site), checks the image and hands it to `set_artwork`.
7. **HTTP MCP:** build it, and off or on by default?
8. **Costs:** **Decided (2026-12-09):** a running cost line per chat, no budget or limit.
9. **Agent evals:** run them in CI with the API key secret (costs a little per run), or only by hand?
10. **What first:** **Decided:** the foundations first, then the artwork job (AI02).
