# TuneOx audit: runtime validation continuation

> **Historical snapshot, 8 December 2026.** Most of what it lists as missing has been built since. For what works now, see [status.md](../status.md) and the [parity checklist](../parity/README.md).

8 December 2026 (Melbourne). Source baseline:
`3385561249130e116ff42fb6e8fd92e7416fb9bd`.
This continues the [parity audit](2026-12-08-rekordbox-parity.md).

The importer and command probes now reproduce the main data-integrity and
responsiveness findings through real Rust code. They do not establish complete
desktop, reference-version or hardware compatibility. No production fix was
applied in this continuation.

## Build and check coverage

| Package | Passing tests | Ignored tests | All-target clippy with `-D warnings` |
| --- | ---: | ---: | --- |
| Core | 7 | 0 | Passed |
| Library | 10 | 0 | Passed |
| Audio | 61 | 1 | Passed |
| Pioneer | 16 | 0 | Passed |
| Commands | 14 | 0 | Passed |
| MCP | 6 | 0 | Passed |
| Desktop | 0; test targets compile/run | 0 | Passed |
| CLI | Blocked before compilation | — | Not established |

Total: **114 passing Rust tests, zero failures, one intentionally ignored
real-audio-device test**. All checks above used cached dependencies and offline
mode. Desktop `cargo check` also passed. The debug Tauri application bundle built
successfully, including a fresh TypeScript/Vite production-frontend build.
Desktop's zero-test result is compilation evidence, not UI test coverage.

The CLI and therefore the full-workspace checks remain blocked by uncached
`anstream v1.0.0`; the earlier network attempt could not resolve
`static.crates.io`. No dependency/configuration repair or approval loop was used.

Evidence under `.re/audit-2026-12-08/`: `package-checks.json`,
`mcp-checks.json`, `desktop-build.json`/`.log`, `desktop-tests.json`/`.log`,
`desktop-clippy.json`/`.log`.

## Public importer reproductions

The harness calls the actual public `import_rekordbox` handler, using synthetic
encrypted SQLCipher sources and real ANLZ parsing. Its made-up source key is
build-scoped to a separate target directory. No real reference database,
reference keys, music or USB contents are used. The recognized synthetic schema
is not a complete Rekordbox 7.3 migration corpus.

| Finding | Controlled input and observed output | Remaining qualification |
| --- | --- | --- |
| Re-import destroys local preparation edits | Import hot cue A at 1 s and gain −6.0206 dB. Delete A, add B at 2 s and save +3 dB using real library APIs. Re-import the unchanged source: A returns, B disappears, gain resets to −6.0206 dB. | Local edits in this fixture use library APIs, not the player/UI. Public re-import is exercised. |
| Main-file copying omits committed WAL data | Keep an encrypted source writer open after committing one track into its 4,152-byte WAL. An independent live reader sees one track before and after public import. Import finds/stores zero tracks, without warnings. | Confirms public-import behavior on encrypted WAL; occurrence in a real user's reference library remains unknown. |
| Cyclic playlists disappear without diagnostics | Source has five playlists: one rooted folder, a self-cycle, a two-node cycle and a descendant of that cycle. Import reports five found, one created and no warnings; only the rooted folder is stored. | Further fixtures are needed for deep trees, dangling parents and deterministic repair policy. |
| Old analysis survives source changes | Import a 126 BPM, three-beat grid. Change metadata BPM to 140, then separately remove the file, remove its source path, supply a valid empty grid or supply corrupt analysis. Every case retains the old 126 BPM grid and analysis directory. | Missing analysis increments its counter; corrupt analysis increments its counter and warns. Removed paths/empty grids have no warning. No freshness signal accompanies the retained grid. |
| Unknown cue types become memory cues in the public view | Synthetic kinds 10–17 and 101 produce nine unmapped counts/warnings. Raw destination storage retains all nine kinds, but `get_track` returns nine cues with `hot_cue: null` and no raw-kind field. | This proves TuneOx handling of these supplied types. It does not prove that the real reference writes them or establish kind 101 semantics. |

Evidence: `import-probe.json`, `import-probe-run.log`,
`import-probe/src/main.rs`, `import-probe/schema.sql`. The JSON includes source
digests and reproduction command. Previous SQL-only and main-file-copy probes
remain supporting evidence; the public-command results above supersede their
narrower reproduction status.

## Player commands under database contention

The isolated harness uses real public commands, `Engine::offline`, a real
disposable library and a caller-owned mutex arranged like desktop player-context
routing. It starts silent playback, holds a competing SQLite write transaction,
starts a cue save and queues pause behind the occupied context. The pause budget
was declared as 100 ms before measuring, as an audit reference rather than an
established product SLA.

Five controlled repetitions gave:

| Measurement | Range |
| --- | --- |
| Uncontended pause, end to end | 0.010–0.018 ms |
| Competing writer hold after pause queued | 604–605 ms |
| Queued pause, end to end | 657–676 ms |
| Pause handler after obtaining context | 0.096–0.229 ms |

All five queued pauses exceeded the declared budget. Playback remained active
before writer release, then pause applied successfully and cues persisted.
The delay is almost entirely context-mutex waiting. The separate player and
library contexts do not isolate transport from writes performed by player edit
commands. This reproduces the underlying scheduling problem without executing
the Tauri window or async runtime. Five samples are not p95/p99 estimates.

Evidence: `contention-probe.json`, `contention-probe/src/main.rs`.

The earlier actual command/offline-engine probe also established independent
same-track cue state across decks, failed persistence leaving a live cue unsaved,
and ±18 dB gain reloading as ±12 dB (`command-probe.json`). Those findings remain
open for fixes and additional memory-cue/preview/error-path coverage.

## Backend scale and search

Actual library import APIs seed disposable 10,000- and 100,000-track databases.
Public command results are serialized to JSON. Measurements are five warm
samples on a local unoptimized debug build, with uncontrolled host load. They
exclude Tauri transport, JSON parsing in the webview, rendering, scrolling,
browser memory and audio. Synthetic audio paths are deliberately absent.

| Median measurement | 10,000 tracks | 100,000 tracks |
| --- | ---: | ---: |
| First 5,000-track page, handler plus serialization | 120.6 ms | 118.2 ms |
| Last 5,000-track page, handler plus serialization | 121.2 ms | 126.0 ms |
| Complete pagination plus serialization | 257.1 ms | 2,694.1 ms |
| Distinctive tail-title search | 0.121 ms | 0.255 ms |
| Serialized collection payload | 5.52 MB | 55.39 MB |

Every collection traversal returned exactly the expected count with unique,
monotonically increasing IDs. The terminal page was empty. Re-importing a renamed
track retained its ID/count, removed the old search match and added the new one.
Queries for accented/unaccented artist names, Japanese text, punctuation and
duplicate titles returned their expected narrow matches.

The predeclared 200 ms per-response reference budget was met; the 100k complete
collection traversal exceeded the 2 s reference budget in all five samples
(2.624–2.819 s). This is an optimization lead, not a release-app benchmark or
proof of UI lag. Release-mode and actual webview measurements remain necessary.
The frontend currently loads the entire collection, so payload/parse/model-copy
costs should be measured together before making startup claims.

Evidence: `scale-probe.json`, `scale-probe/src/main.rs`.

### Search behavior differs between desktop and backend

Ran the actual desktop `model.ts` matcher through Bun against the same three
titles used by an actual public-backend-command fixture. This tests the frontend
search function, not a rendered window. Results differ:

| Query | Desktop matcher | Public `search_tracks` |
| --- | --- | --- |
| `re-ed` | Red Edit; Re-edit | Re-edit |
| `re ed` | Red Edit; Re-edit | Red Edit; Re-edit |
| `*` | All three tracks | No tracks |
| `---` | All three tracks | No tracks |

The desktop splits on punctuation and treats every word as a prefix. The backend
splits only on whitespace and quotes each resulting term as an FTS phrase; the
suffix wildcard then has different semantics. Consequently, the desktop and an
agent can obtain different collections for the same search. Define one text
search contract and share normalization/tokenization cases across frontends.
This is a reproduced consistency finding, not a SQL injection claim. Numeric
`100` and `100%` produced identical backend sets as expected for token prefixes.

Evidence: `search-matcher-probe.ts`/`.json`, `scale-search-semantics.json`,
`scale-probe/src/bin/query_semantics.rs`.

## Desktop launch and limits

The source debug app built successfully. A normal application selection showed
an empty collection/onboarding view, with unloaded transport and hot-cue controls
disabled. Because the disposable four-track fixture was not visible, that window
was closed before any import, playback or editing action. This observation is
only an empty-window smoke check.

A separate audit-only bundle was then created under `.re/`, with its own bundle
identifier, fixture `TUNEOX_LIBRARY` and `TUNEOX_MUTED=1` in launch metadata. Its
launch timed out; inventory reported it running, but accessing its window timed
out too. A shell launch through Launch Services separately reported
`kLSNoExecutableErr` despite the built executable existing. These are unresolved
test-launch/environment observations, not an established production app defect.
Fixture-backed interactive QA is **not passed**. The isolated audit process was
still reported running at the last UI observation; its termination is unverified.

REA MCP calls remain stopped. A brief executor disconnect also interrupted this
continuation; after reconnection, saved results were read and completed checks
were not rerun.

## Next acceptance gates

1. Fix import ownership/tombstones, consistent snapshots, persistence recovery
   and player-write scheduling before adding new preparation scope. Add the
   corresponding integration/regression cases to the product test suite when
   implementing those fixes.
2. Establish explicit stale-analysis and unsupported-cue representations; reject
   or recover corrupt playlist hierarchies with affected IDs/counts.
3. Complete CLI/full-workspace checks and a correctly isolated desktop session:
   Unicode loading/search, missing/corrupt audio, keyboard/focus, edit/reload,
   error display, cancellation, restart and long-session behavior.
4. Verify actual 7.3 A–P/database/export fixtures, unknown kind 101 and
   dual-library synchronization. Static candidate mappings and synthetic importer
   tests do not substitute for those fixtures.
5. Complete release/UI performance and audible/device validation. USB export
   writers and controller support are not implemented, so RX3/DDJ-400 compatibility
   cannot be certified by the current source or these tests.
