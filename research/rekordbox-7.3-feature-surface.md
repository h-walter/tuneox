# rekordbox 7.3 feature surface (from the shipped app)

What rekordbox 7.3.0.0379 (macOS, `/Applications/rekordbox 7/rekordbox.app`) ships, read from the bundle layout, RTTI class names and table names in the binary. Written 2026-12-08 to turn "what's missing in TuneOx" into a list grounded in the real app rather than the manual alone.

**Method.** REA 7.0.0 `inspect_desktop_application` on the bundle (evidence `ev_db4bf8f8…`, 3,218 entries), REA `analyze_javascript_application` on the helper agent's `app.asar` (evidence `ev_e41a592e…`, structure-only), plus `nm`/`c++filt` on the arm64 slice: 9,660 RTTI type names, 5,818 after dropping std/JUCE/boost/TensorFlow. No code was decompiled for this note. Raw lists are in `.re/audit-2026-12-08/rb73/` (gitignored). Class names show that a subsystem is compiled in; they don't prove how it behaves or which plan unlocks it.

**Confidence.** High for "this subsystem exists in 7.3". Low for behavior details; each item below that TuneOx builds still needs a controlled reference test.

## Bundle layout

| Piece | What it tells us |
| --- | --- |
| `MacOS/rekordbox` (293 MB, universal, JUCE C++) | The app. |
| `Frameworks/libDemucs3.dylib`, `libSpleeter.dylib`, `libonnxruntime 1.18`, `libtensorflow_cc 2.16` | Stem separation runs locally on Demucs v3 / Spleeter-class models through ONNX Runtime and TensorFlow. |
| `Resources/models/detect_beat/{model7,model8}` (Keras) | A neural beat detector: the "High Precision Beat" analysis option (`AnalysisTrackAnalysisHighPrecisionBeatComponent`). Two model generations shipped side by side. |
| `Resources/models/detect_cue_model` | Model behind automatic cue placement (`AnalysisAutoCue`, `ControllerAutoCue`, `MySettingAutoCueLevelComponent`). |
| `Resources/models/embed_model` | Track embeddings ("Embedding Analysis") feeding AI recommendations. Matches the `.3EX` MessagePack embeddings already noted in `rekordbox-masterdb.md`. |
| `Resources/vd_param*.pb` | Vocal detection parameters (the `PVDI` ANLZ tag). |
| `Resources/MidiMappings/*.midi.csv` (71 files) | Built-in controller mappings: DDJ-200…FLX10, REV, GRV6, OMNIS-DUO, OPUS-QUAD, DJM mixers, legacy XDJ. CSV, so a mapping format TuneOx could read for the user's own controller. Don't copy the files into the repo. |
| `Resources/LIGHTING_DB.zip`, `MERGE FX.zip`, `OSC_SAMPLER.zip`, `GROOVE_CIRCUIT_FACTORY_SAMPLES.spp`, `pad/`, `skins/` | Lighting fixture library, FX/sampler content packs, pad editor presets, skins. Content, not code; never commit. |
| `Resources/master.db`, `product.db` | Template (empty) library DB and product catalog, both SQLCipher. |
| `MacOS/libftd2xx` | FTDI driver for ENTTEC DMX USB (`EnttecDMXUSBPro`, `EnttecDMXUSBOpen`). |
| `MacOS/rb_http_server` (Go) | Local HTTP/2 server; likely the mobile/LINK side channel. Not investigated. |
| `MacOS/rekordboxAgent.app` (Electron, package `rb-cloud-agent`, uses `@journeyapps/sqlcipher`) | Cloud Library Sync agent, out of process. |
| `Frameworks/Syphon.framework` | Video output sharing to other apps. |
| `Frameworks/clatc.framework` | Obfuscated client-auth/licensing library (symbol names scrambled). TuneOx needs nothing from it. |

## Subsystems by class-name count

Rough size of each area, from keyword matches over the 5,818 app classes (overlapping; UI widgets included):

| Area | Classes | Notable names |
| --- | --- | --- |
| Controller MIDI/HID | 559 | `djplay::PdjUsbHidOutputHelper`, `USBDeviceValidation`, jog display artwork |
| Effects | 414 | Beat FX, Release FX (`VinylBrake`, `EchoOut`), Merge FX, `MFXDeviceManager` |
| Playlists / My Tag / history | 422 | `BrowseMyTagView`, `WriteOrEraseMyTagWindow`, `RelatedTrackMyTagSearch` |
| Cues / loops | 231 | `ActiveLoopBehavior`, `AutoCueBehavior`, `SmartCueStatusPresenter`, `HotCueBanklistCue` |
| Analysis | 184 | `BeatAnalyzer_1_0` and `_2_0` (DSP), `AnalysisKeyAnalysis`, `analyzer::PhraseInfo`, `VocalDetectView` |
| Edit mode | 154 | `editapp::ExportEditFileWindow`, `editfrw::IEditFileExporter` (render to file) |
| Sampler / sequencer | 124 | `MidiSequencerAudioRecorderUnit` |
| Lighting / DMX | 104 | fixture maps, scene/macro editors with undo, `LightingPhraseModel` (lighting driven by phrases) |
| Related tracks / AI | 100 | see below |
| DVS | 57 | `DVSSignalDecoder` (disc side + polarity detection), noise calibration, relative/absolute modes |
| Automix / MIX POINT LINK | 51 | `AutoMixUnit`, `AutoMixTempoController`, `DjPlayerMixPointLink` |
| Recording | 41 | auto split by silence, auto normalize, auto import, storage-full handling |
| Stems | 32 | `audiopart::AudioPartSeparatorManager`, `StemsPadView` (mute/solo/FX per stem), `StemCue` |
| Video | 31 | Syphon output |
| Also present | | `rbxfrm::AbletonLinkUnit` (Ableton Link), `KeySyncManager`, `KeyShiftView`, `f2dsp::TimeStretch*` (master tempo), `ArtworkCache` |

## Features worth copying first (they're cheap and clearly specified by the class names)

- **Beat grid editing.** `djplay::BeatGridAdjustment` has exactly these operations: `SetFirstBeat`, `MoveBeatPos`, `ApplyNewBpm`, `DoubleBeat` (and by symmetry half), `ExpandBeatInterval`, `Set11Bars` (the "1.1 bars" shift). That's the command list for TuneOx's grid editor (audit A02).
- **Related Tracks.** Rule-based, one search class per attribute: artist, BPM, colour, comment, composer, date added, file format, genre, history, key, label, matching, My Tag (`db::RelatedTrack*Search`), filtered by `RelatedTrackFilter`, run async and cancellable. All are plain SQL over data TuneOx already imports. The AI variant (`AIRecommend*`, `NetworkRecommend`) goes through the cloud agent with per-track embeddings; TuneOx can do the nearest-neighbour search locally over the same imported embeddings or its own.
- **Library hygiene.** `MissingFileDialog` with batch relocate, `DetailAutoRelocate`, `SearchDuplicatedFile` + `DuplicatedFileMergeDialog`, `SearchDuplicatedPlaylist`, `db::BackupZipBuilder` / `LibraryBackupThread` / `RestoreFromLocalBackupThread`, and a trash (`djmdTrashContent`, `djmdTrashPlaylist`).
- **Recording.** Auto split on silence, auto normalize, auto import into the collection.

## master.db tables in 7.3 that TuneOx didn't read

As of 2026-12-08. Most of the prep-data tables are imported since 2026-12-11 (checklist M10, M03).

Table names referenced by the 7.3 binary (`djmd*` strings and `rb::middleware::db::rekordbox::*Entity` DAOs), minus the ones TuneOx's importer or research already cover (`djmdAlbum/Artist/Color/Content/Cue/Genre/History/Key/Label/MixerParam/MyTag/Playlist/Property/SongHistory/SongMyTag/SongPlaylist`):

| Table(s) | Probably holds | Why TuneOx cares |
| --- | --- | --- |
| `djmdStemCue`, `djmdStemSet`, `djmdStemSource` | Per-cue stem mute state; separated stem files | New 7.x prep data: lost on import today |
| `djmdHotCueBanklist`, `djmdSongHotCueBanklist` | Hot cue bank lists (cue sets reused across tracks) | Prep data |
| `djmdRelatedTracks`, `djmdSongRelatedTracks` | Saved Related Tracks rule sets | Import with playlists |
| `djmdSampler`, `djmdSongSampler` | Sampler slot assignments | Needed with the sampler |
| `djmdSongTagList` | Tag list ("Tag List" panel) | Prep workflow |
| `djmdActiveCensor` | Censor regions per track | Playback behavior on imported tracks |
| `djmdPlaylistIconColor` | Playlist icon colours | Cosmetic, cheap |
| `djmdTrashContent`, `djmdTrashPlaylist`, `djmdTrashSongPlaylist` | Recycle bin | Don't import trashed items as live |
| `djmdCategory`, `djmdMenuItems`, `djmdSort`, `djmdTrackSort` | Browser column/category layout and sort orders | Faithful browser import |
| `djmdImage` | Artwork references | Artwork (audit L12) |
| `djmdDevice` | Known devices | Export bookkeeping |
| `djmdCloud*`, `djmdSharedPlaylist*`, `djmdSongRequestList`, `djmdRecommendLike`, `cloudAgentRegistry` | Cloud sync, collaborative playlists, requests, AI likes | Service-dependent; read only to avoid losing data |

Column layouts are unverified: the template `master.db` is encrypted and no key is configured on this machine. Next step is `rbdb masterdb` on a copy of `Resources/master.db` with keys set, to get the exact 7.3 schema.

## Open questions

- ~~Where the USB export writer lives~~ and ~~how 7.3 keeps the two USB formats in sync~~: answered by Ghidra in [rekordbox-7.3-usb-unification.md](rekordbox-7.3-usb-unification.md) (`db::DevSqliteDBController`; the merge rewrites OneLibrary in full after pulling the user's chosen device playlists back into the collection).
- Which `detect_beat` model (7 or 8) the default analysis uses, and whether the DSP `BeatAnalyzer_2_0` is still the default path.
