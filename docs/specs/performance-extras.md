# Spec: Merge FX, performance pads, GROOVE CIRCUIT

Status: **built** (2026-12-18), with hands-on checks still open. Where the build differs from the plan, each part's "As built" says so. Checklist items F04, H05, S05. Behaviour research: [research/performance-extras.md](../../research/performance-extras.md). If an implementation has to deviate from this contract, update this file in the same commit.

## Goal

The three P3 performance features rekordbox charges for, free:

- **Merge FX (F04)**: one control plays a whole transition out of a track: build (effect + riser) → release → drop.
- **Performance pads (H05)**: a 16-pad grid per deck with modes (hot cue, PAD FX, beat jump, beat loop, sampler, keyboard, key shift, slicer, sequence call, censor, stems) and user layouts anyone can edit, without a supported controller.
- **GROOVE CIRCUIT (S05)**: per-deck drum loop slots that replace or add to the track's drums in time, filled from a track or captured from the playing deck.

Out of scope: importing rekordbox's own pad layouts, PAD FX banks, Merge FX slots or drum presets (the open questions in the research block it); SCENE FX; lighting and TRANSPORT pads that need features we don't have; hardware pad-mode buttons beyond what the MIDI mappings already send.

## Decisions on the research's open questions

rekordbox's manual doesn't settle these; TuneOx picks the behaviour below. They're ours to change later.

| Question | Decision |
| --- | --- |
| Merge FX type lists | Our own, small and data-driven (below). No Pioneer content. |
| Merge FX build start | Immediately on On (no quantize): a riser that waits feels broken. |
| Merge FX release/drop timing | Off starts the Release FX on the next beat (Q on) or at once (Q off). The drop plays when the Release FX's length is over (its beats at the deck's tempo). |
| Merge FX cancel | 30 ms fade of build effect and sound back to dry; no release, no drop. |
| Merge FX knob | 0–1, rest at 0, snaps back to 0 after Off or Cancel. (rekordbox's rest is centre on an endless encoder; a 0-based amount is clearer on screen.) |
| Drum slot phase | Bar-locked: slot beat = deck's bar-aligned beat mod slot length, so slot beat 0 sits on the deck's downbeats whenever it's started. Starting waits for the next beat (Q on) with a 5 ms fade-in. |
| Drum slot tempo | Planned: time-stretched with the key lock stretcher, so drums keep their pitch. Built: resampled, so pitch follows tempo. |
| Drum capture start | Snaps to the beat at or before the playhead; a playing loop's in point instead when a loop is on. |
| Slot BPM | From the source track's beat grid (load) or the deck's (capture); a slot needs a grid. |
| PAD FX stacking | One effect per group per deck (BEAT, COLOR, RELEASE). Pads in different groups stack; a second pad in the same group replaces the first, which matches "two beat pads play only the last". |
| KEYBOARD | Jumps to the chosen hot cue and sets the deck's key shift to the pad's value; the shift stays until KEY RESET (rekordbox's KEYBOARD behaviour). |
| Pad editor without hardware | Allowed. USER 1–8 layouts are global (all decks); PAD FX banks are per deck. |

## Part 0. Per-deck effect inserts (foundation)

Owner: orchestrator. Lands first; the three features build on it.

Today the mixer has per-channel Colour FX and Release FX and **one** Beat FX unit routed to a deck or the master. Add, per mixer channel:

1. **Deck Beat FX**: its own `BeatUnit` (same effects as Beat FX: Delay, Echo, Reverb, Flanger, Phaser, Filter, Roll, Trans) with its own `BeatFxSettings`-like state `{ fx, beats, level, on }`. Chain per channel: EQ → Colour FX → **Deck Beat FX** → Release FX → (the global Beat FX when routed to that deck). The Release FX comes after the deck Beat FX so a release also sweeps what the build effect did.
2. **Deck extras bus**: a per-deck stereo buffer that features add their own voices into (Merge FX build sound, drum slots), summed into the deck's signal **before** the mixer channel, so the deck's EQ, fader, crossfader and Release FX apply to them. Rendered in `Core::render_block` right after `deck.render`.

Commands (`crates/tuneox-commands/src/decks.rs`, PLAYER, effect `playback`):

- `deck_fx_set { deck, fx?, beats?, level?, on? }` → `MixerState` (the channel's `deck_fx` field added to it).

The drums-stem insert GROOVE CIRCUIT needs is part of S05, since nothing else uses it.

**As built (2026-12-18).** `ChannelSettings.deck_fx` / `ChannelState.deck_fx` (a `BeatFxSettings` whose `channel` is unused), `MixerSettingsUpdate.deck_fx`, and `deck_fx_set`. The deck extras bus is left for Merge FX, its first user.

## Part 1. Merge FX (F04)

Owner: Merge FX agent. New files: `crates/tuneox-audio/src/merge_fx.rs`, `crates/tuneox-commands/src/merge_fx.rs`, `apps/desktop/src/components/decks/MergeFxPanel.tsx`.

**Preset** (data, serde, JSON in app settings):

```rust
pub struct MergeFxPreset {
    pub name: String,
    pub build_fx: BuildFx,        // Filter (high-pass sweep up), Flanger, Phaser, Echo, Reverb, Roll: one of the deck Beat FX, knob → level and a per-effect sweep
    pub build_sound: BuildSound,  // None, Riser (noise sweeping up), Uplifter (sine/saw pitch rising an octave), Siren, Sampler { slot: u8 }
    pub release_fx: ReleaseFx,    // VinylBrake, Backspin, EchoOut (existing)
    pub release_beats: f32,       // 1–16
    pub drop: DropSound,          // None, Impact (low boom + noise burst, generated), Sampler { slot: u8 }
    pub stop_deck: bool,          // pause the deck when the drop plays
}
```

Generated sounds are synthesised in the audio thread (no sample files, no allocation). TuneOx ships eight factory presets of its own, two per slot's default.

**Units.** Two units: MFX1 plays on deck 1 or 3, MFX2 on deck 2 or 4. Each has a chosen slot (1–4), a knob (0–1) and a state: `idle | building | releasing { drop_at } | dropping`. One global sample volume (0–1) for build sounds and drops.

**Flow.**
- On: the unit's deck Beat FX takes the preset's build effect and the build sound starts on the deck extras bus. Knob → effect level/sweep and sound level/pitch.
- Off: Release FX starts (next beat if Q) on the channel, covering track + build effect + build sound. When `release_beats` have passed, the build stops, the drop plays (on the deck extras bus, so it follows the fader) and, if `stop_deck`, the deck pauses. Knob returns to 0.
- Cancel: fade to dry in 30 ms, back to idle.
- A hot cue pressed on the deck while `releasing` cancels the stop and the pending drop and leaves the release to finish; a drop already playing keeps playing.

**Slots.** Four slots, each a preset plus `locked`. Reset puts a slot's factory preset back. Stored in app settings (`merge_fx` key), loaded at launch.

**Commands** (PLAYER):
- `merge_fx { unit: 1|2, action: on|off|cancel }` → `MergeFxState` (playback)
- `merge_fx_set { unit, deck?, slot?, knob?, sample_volume? }` → `MergeFxState` (playback)
- `merge_fx_slot_set { slot, preset?, locked?, reset? }` → `MergeFxState` (edit: saves settings)
- `merge_fx_status {}` → `MergeFxState { units: [..], slots: [..], factory: [MergeFxPreset] }`

Events: the unit state goes out with the mixer event so the panel lights On and shows release progress.

**UI.** An MFX panel beside the Beat FX in the mixer: per unit a deck select (1/3, 2/4), slot select, On/Off, knob; a gear opens the slot editor (four parts, lock, reset).

**As built (2026-12-18).** As above, with these changes:
- No `stop_deck` option: every Release FX TuneOx has ends with the deck paused, so the drop always follows a stop.
- The knob returns to 0 at the drop or on cancel, not at Off, so the build keeps its sound through the release.
- No separate extras bus: each unit renders into its deck's signal before the mixer channel, so the fader, EQ and Release FX apply to it. During a vinyl brake or backspin the build sound bends with the deck's speed and fades with the release.
- A sampler-slot build or drop plays through the sampler (its own level), not the deck's channel.
- ON overwrites the deck's own Beat FX settings with the build effect and turns it off at the drop.
- Status is polled every 125 ms while a unit is active (as the sequencer does); there is no Merge FX event.

## Part 2. Performance pads (H05)

Owner: pads agent. New files: `crates/tuneox-commands/src/pads.rs`, `apps/desktop/src/components/decks/PadsPanel.tsx`, `apps/desktop/src/components/PadEditor.tsx`, `apps/desktop/src/decks/pads.ts`; engine edits for slicer and keyboard in `crates/tuneox-audio/src/deck.rs`.

**Model** (data, so the window, MIDI and CLI share one table):

```rust
pub enum PadAction {
    Empty,
    HotCue { slot: u8, key: Option<i8> },      // key: KEYBOARD per pad
    PadFx { bank: u8, pad: u8 },               // 1–2, 1–16: the deck's PAD FX definition
    BeatJump { beats: f64 },                   // signed beats, 1/8–128
    FineJump { forward: bool },                // FINE: 5 ms
    BeatLoop { beats: f64 },                   // 1/64–512
    Sampler { slot: u8 },
    KeyShift { action: KeyShiftAction },       // Semitones(i8), Up, Down, Sync, Reset
    SequenceCall { pattern: u8 },              // 1–8: the saved pattern list's order
    Censor { action: CensorAction },           // In, Out, Clear, Jump
    Slice { index: u8 },                       // 1–8 of the slicer window
    Stem { action: StemAction },               // Toggle(stem), Solo(stem), Mute(stem)
    Transport { action: TransportAction },     // PlayPause, Cue, Slip, TempoReset, ActiveLoop
}
pub struct PadMode { pub id: String, pub name: String, pub pads: [PadAction; 16] }
pub struct PadFxDef { pub group: FxGroup /* beat|color|release */, pub fx: String, pub beats: f32, pub level: f32, pub hold: bool }
```

Built-in modes (fixed): HOT CUE, PAD FX 1, PAD FX 2, BEAT JUMP, BEAT LOOP, SAMPLER, KEYBOARD (the chosen hot cue × −12…+12, chosen in the panel), KEY SHIFT, SLICER, SEQ. CALL, ACT. CENSOR, STEMS. User modes USER 1–8 start from a template (any built-in) and each pad can be set to any action. PAD FX banks: per deck, 2 × 16 `PadFxDef`, with TuneOx defaults.

**Behaviour.**
- PAD FX: press turns the def's effect on the deck (BEAT → deck Beat FX; COLOR → the channel's Colour FX at the def's level as knob; RELEASE → the channel's Release FX), release turns it off unless `hold` (then a second press turns it off). A RELEASE pad turns the deck's other pad effects off.
- SLICER: `length` 1–64 beats (default 8), split in 8. Hold a slice pad: the slice loops (rolls) while the track runs underneath; release: playback carries on where the track has got to. When playback leaves the window, it moves to the next `length` (slicer mode) or wraps (slicer loop mode). Needs a grid. Engine: `deck_slicer { deck, on, length?, loop_mode? }` and `deck_loop_roll` gets an optional `from_us` (roll a range that isn't at the playhead).
- KEYBOARD and HotCue with a key: jump to the hot cue (as a press) and set key shift.

**Commands** (PLAYER unless noted):
- `pad_press { deck, mode, pad: 1–16, down: bool }` → the underlying command's result, as JSON. Runs the pad's action through the same command code (no duplicate logic).
- `pad_modes {}` → built-in and user modes (read).
- `pad_mode_set { id: "user1"…"user8", name?, template?, pads? }` → `PadMode` (edit; app settings `pad_modes`).
- `pad_fx_bank { deck, bank? }` / `pad_fx_bank_set { deck, bank, pad, def }` (edit; app settings `pad_fx`).
- `deck_slicer` as above.

**UI.** A PADS tab in each deck's cue panel: a mode menu and 16 pads (two rows of 8) that act on mouse down/up and keep the pad lit while held; a pad editor window (Edit… in the mode menu) for USER modes and PAD FX banks. The existing number keys keep their EXPORT meaning; nothing else in `keymap.ts` changes.

**As built (2026-12-18).** As above, with these changes:
- Commands are `pad_press`, `pad_modes`, `pad_mode_set`, `pad_fx_bank`, `pad_fx_set` and `deck_slice` (the spec's `deck_slicer`).
- The slicer has no on/off and no state. A slice pad works out its window from where the track is running underneath, so `deck_loop_roll` didn't need `from_us`. Slicer loop mode (wrapping) is left out.
- PAD FX has Beat and Colour groups only. TuneOx's Release FX all stop the deck, so RELEASE pads aren't offered.
- ACT. CENSOR (it has its own CENSOR tab) and TRANSPORT built-in modes are left out. Transport actions are available in user modes.
- There's no FINE beat jump.
- Added: `roll` and `transport` actions. KEYBOARD's chosen hot cue and the slicer length are `pad_press` inputs (`keyboard_cue`, `slicer_beats`), not stored settings.

## Part 3. GROOVE CIRCUIT (S05)

Owner: groove agent. New files: `crates/tuneox-audio/src/groove.rs`, `crates/tuneox-commands/src/groove.rs`, `apps/desktop/src/components/decks/GroovePanel.tsx`; engine edits in `deck.rs` (drums-stem insert) and `core.rs`.

**Engine.**
- Per deck: 2 banks × 4 slots. A slot holds PCM (≤ 32 beats), its BPM and beats, a gain; a deck has a mode (`single | multi`), a drum swap gain and the visible bank.
- A playing slot renders into the deck extras bus, phase-locked as in the decisions table, time-stretched with `KeyLock` to the deck's current tempo.
- SINGLE: starting a slot stops any other and sets the deck's drums stem gain to 0 with a 10 ms ramp; stopping restores it. MULTI: slots add. The same slot index can't play from both banks.
- Auto-stop: deck paused or at its end, reverse on, no grid, or a loop whose length isn't a whole number of beats.
- **Drums insert**: the deck renders its drums stem through a per-deck insert (a `BeatUnit` for Roll/Trans and a `ReleaseUnit`) before summing stems; in SINGLE mode a playing slot goes through the same insert. DRUM RELEASE FX (type + beats) and DRUM ROLL (1/8, 1/4, 1/2, 1 beat; Trans instead with a flag) are momentary. Without stems, the insert has nothing to act on and the commands say so.

**Capture.** `drum_capture { deck, beats: 4|8|16|32, bank, slot, source: drums|mix }` reads the range from the deck's stems PCM (drums) or the track PCM (mix), from the start in the decisions table, and writes a 16-bit WAV into `$TUNEOX_MUSIC_DIR/Drum Loops` (default `~/Music/TuneOx/Drum Loops`), named after the track and beat. Needs a grid; drums needs separated stems (the error says to run Separate stems).

**Loading.** `drum_slot_load { deck, bank, slot, track_id? , path? }`: a library track (its grid gives BPM and the first downbeat; the slot takes up to 32 beats from that downbeat) or a WAV made by capture; nothing empties the slot. A playing slot can't be replaced.

**Presets.** `drum_preset_save { deck, name }`, `drum_preset_load { deck, id }`, `drum_preset_list {}`, `drum_preset_delete { id }`: all 8 slots' sources and gains, stored in the library like sequencer patterns (`drum_preset` table, new schema version). Loadable on any deck.

**Commands** (PLAYER): `drum_swap { deck, bank, slot, play }`, `drum_set { deck, mode?, gain?, slot_gains?, visible_bank? }`, `drum_fx { deck, kind: release|roll, fx?, beats, trans?, on }`, `drum_status { deck? }`, plus capture, load and presets above (capture, load and preset save are `edit`).

**UI.** A GROOVE tab per deck (shown when stems are on): bank A/B, four slots with play/unload/gain and a mini waveform with beat dots, mode SINGLE/MULTI, swap gain, CAPTURE (4/8/16/32) which frames every slot until one is clicked, DRUM RELEASE FX and ROLL buttons held with the mouse, preset load/save. Tracks can be dragged onto a slot.

**As built (2026-12-18).** As above, with these changes:
- Commands: `drum_status`, `drum_slot_load` (slot 1–8 rather than bank + slot; also takes an audio file with its bpm), `drum_capture` (slot 1–8, loads what it captures), `drum_swap`, `drum_set` (`slot` + `slot_gain`; no `visible_bank`, the bank shown is the UI's), `drum_fx` (`kind: roll | fx`, held with press/release), `drum_preset_list/save/load/delete` (by name).
- Slots are **resampled** to the deck's tempo, phase-locked to its bars, so their pitch follows the tempo ratio; not KeyLock-stretched yet (`ponytail:` note in `groove.rs`).
- The drum insert acts on the **loops only**: DRUM ROLL repeats the loops and DRUM FX is a Beat FX on them. The track's drums stem isn't routed through it, so no DRUM RELEASE FX.
- SINGLE mutes the drums stem at once (the stem gain is restored when the loops stop); there's no 10 ms ramp on the stem, though the loops fade in and out over 5 ms.
- Capture starts at the downbeat at or before the playhead. Without stems it captures the mix; the error about separating stems only shows for an explicit `source: drums`.
- Presets live in `settings.json` (`drumPresets`) like the other P3 settings, not in a library table, so no schema change. Slots aren't restored at launch.
- Auto-stop leaves out "at its end" and loops of non-whole beats: a manual loop stops slots only when quantize is off.

## Parts and owners

| Part | Owner | Files |
| --- | --- | --- |
| 0. Per-deck inserts | orchestrator | `crates/tuneox-audio/src/{mixer,core,engine}.rs`, `crates/tuneox-commands/src/decks.rs` |
| 1. Merge FX | Merge FX agent | as listed in Part 1 |
| 2. Pads | pads agent | as listed in Part 2 |
| 3. GROOVE CIRCUIT | groove agent | as listed in Part 3 |

Shared edits that will conflict (orchestrator merges): the `Control` enum and render loop in `core.rs`, `Engine` methods in `engine.rs`, the `registry![…]` list in `crates/tuneox-commands/src/lib.rs`, `apps/desktop/src/api.ts`, the deck tabs in `CuePanel.tsx` and the mixer layout in `MixerPanel.tsx`, `docs/status.md`, `docs/parity/checklist.toml`, the library schema version.

Each part adds tests: offline renders (`Engine::offline`) for the DSP (a slot stays on the deck's downbeats across a tempo change, a Merge FX drop lands `release_beats` after Off, a PAD FX pad turns its effect on and off), command tests for storage, and `bun test` for pad layout logic. The render path stays allocation-free (the existing allocation test covers new voices).
