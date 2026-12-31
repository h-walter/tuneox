# TuneOx vs rekordbox 7.3 — audit and implementation backlog

> **Historical snapshot, 8 December 2026.** Most of what it lists as missing has been built since. For what works now, see [status.md](../status.md) and the [parity checklist](../parity/README.md).

Audit date: 8 December 2026 (Melbourne). TuneOx baseline: `3385561249130e116ff42fb6e8fd92e7416fb9bd`. Scope: source review, feature inventory, focused failure reproduction and read-only inspection of the installed reference UI. This is not an exhaustive runtime, audio, security or hardware certification.

## Assessment

Every backlog item below is tracked one by one in the runnable [parity checklist](../parity/README.md). `python3 scripts/parity_check.py` reports each item as done, needs QA, partial, missing or manual-only. CI runs it on every push without blocking.

TuneOx has a useful foundation for importing and preparing an existing rekordbox collection, including substantially implemented two-deck preparation. It cannot yet independently add/analyze a new music collection or export to either Pioneer USB library format. General editing, preservation of edits, and external-agent control of the running desktop also need work.

Prioritize trustworthy edits and responsive controls, then standalone preparation and both USB formats, followed by controller performance. Full parity spans several releases; a feature-count percentage would conceal major differences in scope and evidence.

## Verification completed

Latest validation: [runtime continuation](2026-12-08-runtime-validation.md).
It adds MCP and desktop checks, bringing targeted Rust coverage to 114 passing
tests plus desktop test-target compilation, and upgrades import/transport
findings to public-command reproductions. It also records 10k/100k backend
measurements, a desktop/backend search inconsistency and the isolated UI launch
blocker. Earlier pass notes below are retained with their original scope.

- `cargo fmt --all --check`: passed.
- Frontend `bun test`: 57 passed, 0 failed, 359 assertions.
- Frontend `bun run build`: passed (TypeScript and Vite).
- Local Rust workspace tests and clippy: blocked by uncached `anstream v1.0.0` and DNS failure for static.crates.io. These local checks did not pass or establish a code failure.
- Historical upstream CI for this exact commit: GitHub check `check` completed successfully on 12 October 2026 UTC. Its workflow runs frontend build/tests, fmt, clippy and workspace tests. [Run](https://github.com/sousa-stack/tuneox/actions/runs/38323594452/job/115057053265). This does not establish compatibility with newly installed rekordbox 7.3.
- Installed reference is now verified: `/Applications/rekordbox 7/rekordbox.app`, version/build **7.3.0.0379**, universal Mach-O (arm64 and x86_64). Executable SHA-256: `a77ce8a75d6373808e21198126a171e751e68e90fc636c0262aa37ad58e5cf55`.
- Read-only UI inspection confirms it is running in PERFORMANCE, 2Deck Horizontal. Observed FX, sampler, recording, headphone monitoring, key sync, master tempo, slip and hot cues A–P. Presence of a control does not establish its behavior or availability on every plan. The window showed a trial. No tracks were loaded or edited by this inspection.
- Reproduced a rejected-command display defect using actual frontend modules with mocked mixer transport: initial master volume 1; displayed volume after rejected change 0.25. Compact local evidence: `.re/audit-2026-12-08/mixer-rejection.json`.
- Ghidra 12.2 exists at `/opt/homebrew/opt/ghidra/libexec`; saved Codex configuration names it and JDK 25. Current connected REA 7.0.0 still reports Ghidra unconfigured after refreshing candidates. The saved registration names a different cached REA launcher from the live process.
- Scoped CLI diagnostics recognize Ghidra but fail Java readiness with `baseline_unavailable`. Direct `java -version` and `javac -version` report 25.0.5.1. A missing JDK is therefore not established; REA process admission remains unresolved. No binary was opened or decompiled in this pass.

### Continuation: isolated probes and native cue inspection

- Fresh full-workspace tests and clippy remain blocked before compilation by uncached `anstream v1.0.0` and DNS failure for `static.crates.io`. Targeted offline checks succeeded for core, library, audio, Pioneer and commands: **108 tests passed, 0 failed, 1 intentionally ignored real-audio-device test**. Targeted clippy passed for all five packages, all targets, with `-D warnings`. CLI, desktop and MCP packages are not covered by this result. Exact transcripts: `.re/audit-2026-12-08/package-checks.json` and `rust-checks-resume.json`.
- Executed the actual library SQL, extracted from `tuneox-library/src/lib.rs`, against the actual schema in disposable in-memory Python SQLite. Re-import erased a locally added hot cue, restored a locally deleted imported cue and cleared saved gain of -4.3 dB. This reproduces SQL semantics, not the full Rust/importer/player lifecycle. Probe and source hashes: `.re/audit-2026-12-08/library-sql-probe.py` and `.json`.
- The same SQL probe establishes last-write-wins hot-cue replacement and slot-only deletion without a revision precondition. A subsequent harness executed actual public command handlers with `Engine::offline`, synthetic silence and a disposable library. It reproduced two-deck cue divergence, gain reload mismatch and a cue remaining in engine state after rejected persistence. Details below and in `.re/audit-2026-12-08/command-probe.json`.
- REA accepted the installed reference target and verified the expected executable identity. A subsequent deep query failed Hopper bridge startup after 120 seconds with `cleanup_incomplete`; no usable decompilation was returned. REA MCP calls were stopped after repeated client approval failures. Retained Hopper document cleanup is unresolved; do not reopen or treat the failed readiness result as a completed analysis.
- Continued through local read-only `nm`, Xcode `llvm-objdump`, and digest-checked Mach-O file reads. Selected native instructions establish hot-cue index 0–2 → kind 1–3 and index 3–15 → kind 5–17. The SQL-kind conversion accepts 1–17 and 101. I–P → 10–17 remains a strongly supported candidate mapping until a disposable 7.3 DB/export fixture verifies persisted values and metadata. See [versioned cue research](../../research/rekordbox-7.3-cue-audit.md).
- Standalone `rustc` successfully compiled and ran the unmodified extracted TuneOx cue-mapping functions: kinds 10–17 and 101 return no hot-cue slot and are unknown. Current import retains raw kinds but exposes them as memory cues. This is a bounded pure-function check, not a workspace or end-to-end test.
- Built a disposable **SQLCipher 4.6.1 encrypted WAL fixture**. With its writer open, a read-only connection saw one committed row; the import's `std::fs::copy` main-file-only mechanism yielded a readable encrypted copy with zero rows. The WAL contained 4,152 bytes. This reproduces the mechanism with encrypted storage, not an occurrence in the user's Rekordbox library or the public import command. Evidence: `.re/audit-2026-12-08/encrypted-wal-probe.json` and `command-probe/src/bin/wal.rs`.
- Focused 7.3 preparation getter inspection confirms fallback setting IDs matching the older research: deck quantize 5, quantize mode 2, Export beat jump 2 and hot-cue colour type 4. Current user settings, UI label mapping and playback semantics were not exercised.

| Fresh Rust package tests | Passed | Failed | Ignored |
| --- | ---: | ---: | ---: |
| `tuneox-core` | 7 | 0 | 0 |
| `tuneox-library` | 10 | 0 | 0 |
| `tuneox-audio` | 61 | 0 | 1 |
| `tuneox-pioneer` | 16 | 0 | 0 |
| `tuneox-commands` | 14 | 0 | 0 |

Actual public-command/offline-engine reproductions:

| Case | Observed result |
| --- | --- |
| Same track on both decks | Store hot cue A at 10 s on deck 1: deck 2 remains empty. Store A at 20 s on deck 2: DB and deck 2 hold 20 s while deck 1 holds 10 s. Delete A on deck 1: DB is empty while deck 2 still holds 20 s. |
| Gain save/reload | Both +18 and -18 dB are applied and persisted; ordinary reload applies +12 and -12 dB respectively. |
| Rejected persistence | A disposable SQLite BEFORE INSERT trigger rejects a hot-cue save. The public command returns `injected persistence rejection`; the engine retains hot cue C at 3 s while stored cues remain empty. |

The harness opens no output device and uses no real collection. The injected rejection establishes the error path; it does not reproduce physical disk exhaustion or Tauri UI presentation. Existing `tuneox-library` test `a_reimport_replaces_cues_edited_in_tuneox` also passed, confirming replacement through real Rust library code. These observations strengthen the integrity findings despite all existing targeted tests passing.

### Continuation: REA feature-surface pass

- REA now starts with Ghidra and Hopper both reported available (`binary_session`). REA `inspect_desktop_application` inventoried the 7.3 bundle; `analyze_javascript_application` identified the helper `rekordboxAgent.app` as the `rb-cloud-agent` Cloud Library Sync agent. The native binary was not opened in Ghidra (293 MB; the earlier Hopper attempt timed out), so this pass is class-name and table-name evidence, not decompilation.
- Findings are in [research/rekordbox-7.3-feature-surface.md](../../research/rekordbox-7.3-feature-surface.md). New to this audit: on-device ML models for beat detection, auto cues and embeddings; the exact beat-grid edit operations; rule-based Related Tracks per attribute; recording auto-split/normalize/import; Ableton Link; and 7.3 `master.db` tables TuneOx doesn't import (stem cues, hot cue bank lists, related-track rules, sampler, censor, trash, tag list, sort/category layout).
- TuneOx's registry was rechecked at the same commit: 42 commands, none for playlist/metadata/tag editing, analysis, export or related tracks.

| ID | New or sharpened backlog item | Status | Priority | Spec source |
| --- | --- | --- | --- | --- |
| A02 | Beat-grid editor = `SetFirstBeat`, `MoveBeatPos`, `ApplyNewBpm`, double/half, `ExpandBeatInterval`, 1.1-bar shift | Missing | P1 | `djplay::BeatGridAdjustment` |
| A01 | Beat analysis has DSP (`BeatAnalyzer_2_0`) and neural ("High Precision", `detect_beat` model7/8) modes | Missing | P1 | bundle `models/` |
| A08 | Auto cue is model-driven (`detect_cue_model`) with a user sensitivity level | Missing | P2 | `MySettingAutoCueLevelComponent` |
| L13 | Related Tracks: per-attribute rules (artist, BPM, colour, comment, composer, date added, format, genre, history, key, label, matching, My Tag), async/cancellable; saved rule sets in `djmdRelatedTracks` | Partial (harmonic search only) | P1, cheap | `db::RelatedTrack*Search` |
| L19 | AI recommendations over track embeddings, done locally instead of via cloud | Missing | P2 | `AIRecommend*`, `embed_model`, `.3EX` |
| L10/L11 | Missing-file relocate (batch + auto), duplicate file merge, duplicate playlist finder | Missing | P1 | `MissingFileDialog`, `DuplicatedFileMergeDialog` |
| L15 | Library backup/restore (zip) and a trash for tracks/playlists | Missing | P1 | `db::BackupZipBuilder`, `djmdTrash*` |
| L01 | Import 7.3 tables: stem cues/sets, hot cue bank lists, related-track rules, sampler, tag list, censor regions, playlist icon colours, sort/category; skip trashed items | Missing | P0/P1 | binary table names; exact columns need a keyed schema dump |
| D13 | Ableton Link tempo sync | Missing | P3 | `rbxfrm::AbletonLinkUnit` |
| P03 | Recording: auto split on silence, auto normalize, auto import | Missing | P2 | `ControllerRecording*` |
| P01 | Controller mappings: 71 built-in `.midi.csv` files show the mapping model; read the user's installed copies rather than shipping them | Missing | P2 | `Resources/MidiMappings` |

## Confirmed implementation and gaps

Source inventory confirms library import/search, imported ANLZ waveforms, cue and gain editing, two preparation decks, preview, quantize, loops, sync and mixer. USB writers, independent track analysis, general playlist/metadata editing, smart-playlist evaluation, shared desktop/CLI/MCP process, undo history, controller support, recording, stems and network export remain missing. See `docs/status.md`, registry in `crates/tuneox-commands/src/lib.rs`, library schema and frontend.

## Findings to carry into the full audit

| Priority | Finding | Evidence and qualification | Required validation/fix |
| --- | --- | --- | --- |
| High | Re-import overwrites TuneOx cue/gain edits | Public importer fixture restores deleted A, removes added B and resets edited gain; local edits use real library APIs | Track local ownership and deletion tombstones; test merge conflicts and repeated import |
| High | Cue/gain persistence blocks player command context | Public commands/offline engine with desktop-like context mutex: five queued pauses took 657–676 ms behind a ~605 ms competing SQLite writer, vs 0.010–0.018 ms without contention | Durable asynchronous persistence and error recovery; validate actual Tauri/import responsiveness too |
| High | Engine edits precede database save; save failure can leave live/persisted state inconsistent | Actual public hot-cue command returned an injected SQLite save error while the offline engine retained the cue and storage remained empty; memory/gain failure paths still source-derived | Reconcile engine/storage with explicit persistence state; additionally test lock/full/unwritable cases and other edit types |
| High | Two decks holding one track have independent cue state | Actual public commands reproduced hot cue A at 10 s vs 20 s across decks; a later deletion emptied storage but left deck 2's cue active | Track revisions or conflict detection; extend validation to memory cues and recovery/reload |
| High | Main-file-only snapshot can omit committed WAL changes | Public importer on encrypted WAL fixture finds/stores zero while an independent live reader sees one committed track; no warning. Actual Rekordbox occurrence unverified | SQLCipher-aware consistent read snapshot; preserve this public-import case as a regression test |
| Medium | Rejected mixer command leaves displayed optimistic value | `apps/desktop/src/decks/actions.ts:461` updates store, rejection at `:508` only clears request/toasts; reproduced with mocked transport | Authoritative state plus reversible patches or explicit status refresh; preserve subsequent queued edits |
| Medium | Saved A-GAIN outside ±12 dB changes after reload | Actual public commands applied/persisted ±18 dB; deck reload applied ±12 dB. Preview clamp remains source-derived | Specify one consistent applied/stored policy; verify preview, manual overrides and boundary values |
| Medium | Missing/empty analysis on re-import leaves old beat grid | Public importer: changed metadata 126→140 BPM; missing/removed-path/empty/corrupt analysis all retain old 126 BPM grid and analysis directory | Expose stale state and distinguish missing analysis from intentional removal |
| Medium | Cyclic playlist parents are silently unreachable | Public importer fixture finds five playlists but creates only the rooted one; self-cycle/two-node cycle/descendant omitted without warnings | Warning and deterministic recovery or clear failure with affected IDs |
| Medium | Desktop and backend text searches disagree | Actual desktop matcher vs public backend: `re-ed` matches Red Edit and Re-edit on desktop, only Re-edit in backend; punctuation-only queries differ too | Specify shared tokenization/prefix behavior and cross-frontend cases |
| Medium | Desktop and CLI/MCP have separate engines and no live library synchronization | Separate Context construction; socket owner architecture remains planned | Prove agent edits and playback control reach the running desktop |
| Medium | Detail refresh uses 300 ms timer rather than save completion | `TrackDetail.tsx` subscribes to deck edits and refetches; previous status claim that it never refreshes is stale | Slow-save and failure tests; refresh on commit event |
| High integrity/parity gap | Current reference exposes A–P; TuneOx supports only A–H and classifies unknown kinds as memory cues | UI observed; native index conversion reaches kinds 10–17; compiled pure mapping functions return None for these; importer retains raw kind but ordinary cue reader drops that distinction | Verify candidate I–P mapping on a disposable fixture; expose unsupported types without changing semantics; separate desktop and device limits |

The table combines source mechanisms, frontend function probes, static native observations and isolated public-command/importer/engine reproductions. The linked runtime continuation distinguishes their authority and limitations. These do not establish Tauri end-to-end behavior, real 7.3 library compatibility, audible quality or hardware compatibility.

## Feature inventory

**Present** means implementation found, with fresh end-to-end validation still required. **Partial** means a useful subset exists. **Missing** means no implementation found in the inspected source/registry boundary. **External** means service cooperation or an independently specified alternative is needed. P0 protects data/control correctness; P1 makes preparation independently useful; P2 expands performance; P3 covers specialist and connected workflows. These priorities are delivery recommendations, not rekordbox subscription entitlements.

Evidence codes: **LIB** = `crates/tuneox-library/src/`; **IMP** = import command and `tuneox-pioneer/src/masterdb.rs`; **CMD** = complete `tuneox-commands/src/lib.rs` registry and handlers; **AUD** = `tuneox-audio/src/`; **WAV** = ANLZ readers and waveform command; **GUI** = `apps/desktop/src/`; **IPC** = desktop Tauri bridge, CLI main and MCP server; **PLAN** = existing architecture, feature scope, deck spec and research. Paths are relative to repository root.

### Collection and preparation

| ID | Capability | Status | Evidence | Next acceptance gate |
| --- | --- | --- | --- | --- |
| L01 | Existing rekordbox import | Partial, P0/P1 | IMP | Consistent snapshot, 7.3 schema/cue coverage, preserve local edits |
| L02 | Add files/folders independently | Missing, P1 | CMD, GUI | Read tags, stable identity, deduplicate and rescan |
| L03 | Collection/playlist browser | Present | GUI, LIB | Fresh 10k/100k ordering, keyboard and performance checks |
| L04 | Text search and sorting | Present | GUI, LIB | Accents, punctuation and frontend/backend consistency |
| L05 | BPM/key/genre/harmonic filtering | Partial, P1 | LIB, CMD, GUI | Backend filters exist; complete desktop workflow |
| L06 | Create/rename/move/reorder/delete playlists and folders | Missing, P1 | CMD, LIB, GUI | Commands, bulk operations and reversible edits |
| L07 | Intelligent/smart playlist evaluation | Partial, P1 | IMP, LIB | Evaluate stored rules and flag unsupported predicates |
| L08 | Edit metadata, ratings and track colours | Missing, P1 | CMD, GUI | Batch editing, validation and import preservation |
| L09 | My Tag categories/assignments | Missing, P1 | LIB, IMP | Schema, faithful import, editor and filters |
| L10 | Relocate missing audio | Missing, P1 | CMD, GUI | Manual/folder relocation retaining identity and prep |
| L11 | Duplicate management | Partial, P1 | IMP | Exact-path merging exists; inspectable identity/conflict workflow |
| L12 | Artwork | Missing in inspected UI, P1 | GUI, PLAN | Import/cache/display and device references |
| L13 | Matching/related tracks | Partial, P2 | LIB, GUI | Harmonic search exists; add pair persistence and matching workflow |
| L14 | History and play counts | Partial, P2 | IMP, LIB | Imported counts exist; session history and updates absent |
| L15 | Backup/restore and portable library | Missing, P1 | CMD, LIB | Restore complete prep state and independent analysis |
| L16 | Undo/redo and edit history | Missing, P0/P1 | CMD, LIB | Durable reversible operations; effect labels are insufficient |
| L17 | Live external-agent control | Partial, P0/P1 | IPC | One shared owner/event stream; CLI/MCP reaches desktop engine |
| L18 | Layouts, playlist palette, split browser | Partial, P2 | GUI | Existing browser/deck toggles are only a subset |

### Analysis, cues and playback

| ID | Capability | Status | Evidence | Next acceptance gate |
| --- | --- | --- | --- | --- |
| A01 | Independent BPM/beat-grid analysis | Missing, P1 | CMD, workspace | Accuracy corpus, variable tempo, jobs/cancellation and provenance |
| A02 | Beat-grid editing and lock | Missing, P1 | CMD, GUI | Downbeats, offsets, tempo segments, undo and persistence |
| A03 | Independent key detection | Missing, P1 | CMD, workspace | Labelled corpus, confidence and source distinction |
| A04 | Independent waveform generation | Missing, P1 | WAV, CMD | New audio gets overview/detail levels without ANLZ |
| A05 | Imported BLUE/RGB/3Band waveforms | Present | WAV, GUI | 7.3 visual comparisons and codec timing checks |
| A06 | Phrase analysis/editing | Missing, P2/P3 | CMD, GUI, PLAN | Generate, correct, persist and export segments |
| A07 | Vocal-position analysis | Missing, P2/P3 | WAV, PLAN | PVDI not decoded; choose independent analysis or verified import |
| A08 | Automatic/personalized cues | Missing, P2 | CMD, PLAN | Explicit rules/models, preview and undo |
| C01 | Hot cues/hot loops A–H | Partial, P0/P1 | AUD, CMD, GUI | Existing set/call/delete; resolve integrity findings |
| C02 | Hot cues I–P | Missing, P1/P2 | AUD, IMP, GUI | Verify encoding, import safely and expand appropriate paths |
| C03 | Memory cues/loops | Partial, P0/P1 | AUD, CMD, GUI | Existing calls/set/delete; preserve and synchronize edits |
| C04 | Cue colours/comments | Partial, P1 | IMP, GUI | Imported/displayed; editing commands/UI missing |
| C05 | Active loops and Smart Cue | Missing, P1/P2 | CMD, PLAN | Disposable-reference tests of activation and recall |
| C06 | Cue conversion/sorting/banks | Missing, P2 | CMD, GUI | Stable positions/metadata, undo and slot capacity rules |
| D01 | Two preparation decks | Present | AUD, GUI | Fresh transport/loop/scrub/tempo/sync and audible QA |
| D02 | Browser preview | Present | AUD, GUI | Failure handling, shortcuts and cue thumbnail markers |
| D03 | Quantize and beat jump | Present | AUD, CMD, GUI | Boundary, variable-grid and no-grid comparison |
| D04 | Beat/BPM sync and master handover | Present | AUD, CMD | Drift, seeks and transitions; bar sync is a TuneOx extra |
| D05 | Master tempo/key lock | Missing, P1 | AUD, PLAN | Time-stretch quality, CPU and latency budgets |
| D06 | Key shift/key sync | Missing, P2 | AUD, CMD | DSP, display/reset and transition tests |
| D07 | Audio device/channel selection | Missing, P1/P2 | AUD/output.rs, CMD | Enumeration, buffers, routing and reconnect |
| D08 | Independent headphone monitoring | Missing, P2 | AUD/output.rs, CMD | Separate master/cue buses on real interfaces |
| D09 | Mixer/EQ/kills/gain | Partial, P0/P1 | AUD, CMD, GUI | Failure reconciliation, gain consistency and response measurements |
| D10 | Four performance decks | Missing, P2 | AUD, GUI | Independent state, routing, headroom and assignments |
| D11 | Slip/reverse/jog performance controls | Missing, P2 | AUD, CMD, PLAN | Full performance contract; prep scrubbing is a subset |
| D12 | Codec/precision coverage | Partial, P1/P2 | AUD/decode.rs, pcm.rs | MP3/AAC-LC/ALAC/FLAC/WAV/AIFF corpus; HE-AAC/24-bit limitations |

### Devices and performance extensions

| ID | Capability | Status | Evidence | Next acceptance gate |
| --- | --- | --- | --- | --- |
| E01 | OneLibrary USB export | Missing, P1 | CMD, workspace, USB research | Writer, analysis/audio files, independent parsing and physical player |
| E02 | Device Library USB export | Missing, P1 | CMD, workspace | PDB/extension writer, cue ANLZ and older-family hardware |
| E03 | Incremental sync/both-format consistency | Missing, P1 | CMD, PLAN, [unification research](../../research/rekordbox-7.3-usb-unification.md) | Write both formats from the TuneOx library every time; before overwriting, offer to pull device-only playlists/history back into the library; full WAL checkpoint after writing. rekordbox 7.3 itself rewrites OneLibrary in full rather than syncing records |
| E04 | Safe export/recovery | Missing, P1 | CMD, PLAN | Dry-run, disk-full/cancel/unplug handling and publication rules |
| E05 | Device settings/artwork/metadata | Missing, P1/P2 | CMD, PLAN | Field coverage by player/firmware; unsupported fields visible |
| E06 | PRO DJ LINK / LINK EXPORT | Missing, P3 | CMD, workspace | Model/firmware tests including recent protocol/security behavior |
| P01 | Controller MIDI/HID/mappings | Missing, P2 | CMD, workspace | DDJ-400 as practical first target: pads/jogs/mixer/LEDs/routing |
| P02 | MIDI learn / pad editor | Missing, P2 | CMD, GUI | Discover, map, persist and reconnect |
| P03 | Mix recording | Missing, P2 | AUD, CMD | Files, levels, source selection and storage errors |
| P04 | Beat/colour/release effects | Missing, P2 | AUD, CMD | Original DSP, routing/tails and real-time budgets |
| P05 | Sampler/sequencer | Missing, P2 | AUD, CMD | Banks, polyphony, sync, editing and persistence |
| P06 | STEMS | Missing, P2/P3 | AUD, CMD | Suitable licensed model, quality/latency, cache and controls |
| P07 | MIX POINT LINK / Automix | Missing, P2/P3 | AUD, CMD | Scheduling rules, recovery and manual-control interaction |
| P08 | DVS/timecode | Missing, P3 | AUD, CMD | Input engine, calibration, drift, interfaces and latency |
| P09 | Drum capture/swap workflows | Missing, P3 | CMD, PLAN | Depends on stems/sampler; specify original workflow |

### Connected and specialist workflows

| ID | Capability | Status | Evidence | Next acceptance gate |
| --- | --- | --- | --- | --- |
| X01 | Offline edit/render | Missing, P3 | CMD, PLAN | Non-destructive edits, render and metadata policy |
| X02 | Video | Missing, P3 | CMD, PLAN | Media engine, routing and synchronization |
| X03 | Lighting/DMX | Missing, P3 | CMD, PLAN | Fixtures, timeline and protocol/interface coverage |
| X04 | Computer/mobile sync | Missing, P3 | CMD, PLAN | Offline conflict model, identity and own client/storage design |
| X05 | Collaboration/requests | Missing, P3 | CMD, PLAN | Own workflow, ownership and conflicts |
| X06 | Streaming services | External | CMD, PLAN | Supported provider access and subscriptions |
| X07 | AlphaTheta cloud analysis/direct play | External | PLAN | Separate feasibility work; local alternatives differ from integration |
| X08 | SoundSwitch | External | PLAN | Supported partner interface/licensing; separate from generic lighting |

This is a delivery inventory, not an assertion that every capability exists in every rekordbox plan/layout/controller/player. USB and desktop cue capacities must be specified separately. `docs/feature-parity.md` is historic desired scope, not a completion matrix; its pricing/unlock lists need current verification if relied upon.

## Reproduction and completion criteria

| Case | Reproduction | Required outcome |
| --- | --- | --- |
| Local edit ownership | Import, add/delete cue and change gain, import unchanged source again | Local edits and deletion tombstones survive; explicit conflict/replace policy |
| Save failures | Inject SQLite lock/full/unwritable errors during cue/gain edits | Consistent rollback or explicit pending/failed persistence with durable retry |
| Transport under write load | Hold competing write lock, issue cue edit then pause/seek | Measure p95/p99 latency; ordered writes cannot block transport queue |
| Same track on two decks | Empty A on both; store at 10 s on deck 1, 20 s on deck 2; delete on deck 1 | Both decks and DB converge, or stale edits are rejected visibly |
| WAL snapshot | Encrypted WAL fixture, open writer with committed changes, public import path | Consistent committed snapshot without source mutation; live sidecar copies alone are insufficient |
| Failed mixer command | Reject master-volume request in actual frontend modules | Failed patch removed/status refreshed without losing later queued successful changes |
| Gain reload | Save ±18 dB, reload deck and preview | Deliberate stored/applied policy, consistent and visible |
| Analysis lifecycle | Import grid, change BPM/audio then remove/empty/corrupt analysis, re-import | Stale/unavailable/removed states distinguished; no silent obsolete sync grid |
| Playlist corruption | Self-parent, multi-node cycle, dangling parent and deep tree fixtures | Clear failure or deterministic recovery with affected IDs/counts |
| External control | Use CLI/MCP while desktop is open to load/play/edit | Commands reach desktop engine and views update; reconnect/ownership tested |
| 16 hot cues | Disposable 7.3 A–P fixture; inspect import and both device formats | Verify real encodings; preserve slot/type/position/metadata; unsupported hardware limits explicit |
| Delayed detail refresh | Persistence delayed beyond 300 ms, then fails or succeeds | Refresh on commit/revision, not elapsed-time guesses |

### Reproduced mixer probe

Run from `apps/desktop`; this mocks transport and does not write the library or play audio:

```bash
bun -e 'import {mock} from "bun:test"; mock.module("./src/decks/commands.ts",()=>({commands:{mixer:()=>Promise.reject(new Error("injected rejection"))}})); const {store}=await import("./src/decks/store.ts"); const {mixerSet}=await import("./src/decks/actions.ts"); const initial=store.mixer.master_volume; mixerSet({master_volume:0.25}); await new Promise(resolve=>setTimeout(resolve,0)); console.log(JSON.stringify({initial,afterRejectedCommand:store.mixer.master_volume})); process.exit(0);'
```

Observed: `{"initial":1,"afterRejectedCommand":0.25}`. `actions.ts` changes mixer state optimistically but its rejection handler only clears the request/toasts. `tuneox-audio/src/events.rs:96` emits changed mixer state, so rejected commands need not trigger correction. This establishes frontend failure behavior, not a real-device transport failure.

## Proposed delivery order

| Stage | Work | Exit evidence |
| --- | --- | --- |
| 0: trustworthy edits | Ownership/merge, persistence, shared track revisions, command failure reconciliation, undo foundations | Fault injection and concurrency tests; responsive transport during bulk work |
| 1: everyday preparation | File import, playlists/metadata/tags/relocation, independent analysis/grid editor, cues, key lock, shared desktop control | Add previously unseen audio, analyze/correct/prep, restart and retain everything |
| 2: device replacement | Both export formats, incremental sync, recovery and metadata/artwork | Independent readers, 7.3 browsing, semantic diffs and model/firmware-specific hardware passes |
| 3: controller performance | Device routing/headphones, controllers, four decks, recording, FX, sampler | Full DDJ-400 session, disconnect recovery and long-run tests |
| 4: advanced scope | Stems, network, DVS, editing, lighting/video, sync/collaboration | Separate specifications, feasibility and measured quality for each |

Earlier maintainers prioritized OneLibrary because their test player was an XDJ-AZ. That sequence is not completion of USB support. For an RX3 workflow, the Device Library writer must also ship and pass hardware tests before replacing rekordbox for sticks. Previously documented hardware access is historical and has not been verified on this host.

## Runtime and reverse-engineering protocol

1. Record TuneOx commit/build, OS, reference version, audio device, rate/buffer, controller/player model and firmware. Record trial/entitlement state separately.
2. Use synthetic or authorized audio and disposable data under `.re/`. Set `TUNEOX_LIBRARY` to the test DB and `TUNEOX_MUTED=1`. Do not manufacture tests on the user's real library or gig sticks.
3. Cover non-ASCII paths, duplicates, moved/missing/corrupt files, supported codecs, long tracks, empty/large libraries, variable grids, two decks on one track, cue slots/colours/comments and loops.
4. Record input, actions, expected/actual results, timings and evidence path for each case. Source, visible controls and parsed files each establish only part of behavior.
5. Compare exports semantically: identities, playlist order, cue type/slot/times/metadata, beats, paths, analysis and artwork. Explain expected binary differences.
6. Exercise cancellation, crash/restart, contention, full/read-only storage and unplugging. Verify both device libraries agree after retries and no published paths point at incomplete files.
7. Validate with independent readers, rekordbox browsing and physical players; record each model/firmware. Unavailable hardware remains explicitly untested.
8. Benchmark startup, search/scrolling at 10k/100k, load-to-ready, p95/p99 command latency under bulk work, memory and long-session stability. Set thresholds before declaring performance complete.
9. Check focus/accessibility, keyboard paths, errors and previews, plus consistent UI/CLI/MCP results and failed-command recovery.

Use REA for specific unresolved questions after published format work, not ordinary source analysis or blanket decompilation:

| Question | Evidence needed | Deliverable |
| --- | --- | --- |
| 7.3 I–P storage | Disposable A–P library, field/schema diff, focused call path if needed | Versioned cue mapping and import tests |
| 7.3 dual-library USB synchronization | Controlled exports/edits, semantic before/after comparison | Conflict/ownership rules and writer acceptance cases |
| Cue/grid timing across codecs | Synthetic transients, multiple encoders, reference offsets | Alignment corpus tied to version and encoding |
| Inferred preparation defaults | Controlled quantize/cue/preview/sync/mixer changes | Measured contract separating preferences from defaults |
| Current LINK EXPORT behavior | Published protocol work and controlled network/hardware evidence | Bounded compatibility assessment and residual unknowns |

The saved Ghidra configuration still needs a future working connection before deep decompilation. Do not continue the repeated-approval REA MCP route in this session: the user requested that it stop. Local read-only binary inspection is working and has supplied the bounded cue findings above. Diagnose the CLI process-baseline failure before another Ghidra attempt; a direct working JDK version check is evidence against simply reinstalling Java. Do not weaken process isolation to suppress admission failures. Keep raw proprietary dumps/binaries/resources in gitignored `.re/`; commit original research notes with digests, version and confidence only.

## Next audit work

1. Installed reference identity, running UI, six Rust package suites, desktop compilation/build and targeted clippy are verified. Public-command/engine/importer probes reproduced integrity and contention issues. Complete the remaining workspace checks and isolated desktop QA; prior CI is supporting evidence only.
2. Complete CLI/full-workspace checks once dependencies are reachable. Resolve the fixture-backed desktop launch blocker recorded in the runtime continuation, then exercise the real desktop with `TUNEOX_LIBRARY` under `.re/` and `TUNEOX_MUTED=1`.
3. ~~Build a feature-by-feature matrix from the current manual; separate library/preparation, performance and service-dependent capabilities.~~ Done as a runnable checklist: [docs/parity/checklist.toml](../parity/checklist.toml) (153 items, 21 areas, priorities P0–P3/external), checked by `python3 scripts/parity_check.py`; see [docs/parity/README.md](../parity/README.md).
4. Capture reference workflows on a disposable library and synthetic audio, with exact expected/actual behavior and versions.
5. Use prior community format research first, and REA/Ghidra only for specific unresolved behavior or format questions. Keep raw proprietary output in gitignored `.re/`; commit original research notes only.
6. Prioritize edit integrity and responsiveness, then library editing/analysis and both USB formats; validate exports through independent readers, Rekordbox and model/firmware-specific hardware tests before claiming compatibility.
7. With DB keys set, dump the 7.3 template schema (`rbdb masterdb` on a copy of `Resources/master.db`) and diff it against `research/rekordbox-masterdb.md`.
8. ~~Ghidra on a thinned arm64 slice: where the USB writer lives and how 7.3 syncs the two USB formats.~~ Done: see [rekordbox-7.3-usb-unification.md](../../research/rekordbox-7.3-usb-unification.md). The Device Library side was traced too: rekordbox writes `export.pdb` through the linked DeviceSQL engine (`dsql*` wrappers), so TuneOx needs its own PDB page writer; 7.3 sticks also gain `rekordbox/exportSyncCore.db` (contents unknown). Still open: the suggested-pick rule and `exportSyncCore.db`.

## Official reference baseline

- [Release notes](https://rekordbox.com/en/support/releasenote/): 7.3.0 adds synchronization between the two USB library formats; 7.2.20 lists PRO DJ LINK security changes. Earlier research needs version-specific retesting.
- [7.3.0 instruction manual](https://cdn.rekordbox.com/files/20261125175011/rekordbox7.3.0_manual_EN.pdf).
- [Download](https://rekordbox.com/en/download/).

No production fixes, reference database edits, user-music edits or USB writes were made by this audit. The linked runtime continuation records the latest checks and launch limitations. Full-workspace execution, real 7.3 import/export comparisons, fixture-backed desktop QA, audible DSP comparisons, controller tests and physical-device tests remain open.
