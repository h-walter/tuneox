# Performance extras: MERGE FX, pad editor, GROOVE CIRCUIT

What rekordbox 7 does for three P3 performance features (checklist F04, H05, S05), in enough detail to build them, plus what TuneOx already has. Behaviour only: no Pioneer content packs (MERGE FX.zip, GROOVE_CIRCUIT_FACTORY_SAMPLES.spp, `pad/` presets) were opened or copied, and nothing was decompiled.

## Sources

- **[M p.N]**: rekordbox 7.2.18 instruction manual (EN), <https://cdn.rekordbox.com/files/20260807093645/rekordbox7.2.18_manual_EN.pdf>. Printed page numbers; in this PDF they equal the PDF page index. No 7.3 manual was published as of 2026-12-18 (rekordbox's CDN lists 7.2.18 as the newest EN manual).
- **[PE p.N]**: rekordbox 7.2.8 PAD EDITOR Operation Guide (EN), <https://cdn.rekordbox.com/files/20251202174704/rekordbox7.2.8_pad_editor_operation_guide_EN.pdf>.
- **[GRV6 p.N]**: AlphaTheta DDJ-GRV6 operating instructions (EN), copy at <https://djcenter.ee/images/kasutusjuhendid/DDJ-GRV6_manual.pdf>. Printed page numbers.
- **[FLX6]**: Pioneer DJ DDJ-FLX6 product page (Merge FX blurb), <https://www.pioneerdj.com/en/product/controller/ddj-flx6/black/overview/>, and the Serato DDJ-FLX6 quick-start guide (same Merge FX hardware).
- **[CFG]**: rekordbox's per-user settings files under `~/Library/Application Support/Pioneer/rekordbox6/` on a Mac with rekordbox 7 installed (`MFXSettings.xml`, `GrooveCircuitSettings.xml`, `PadFxSettings.xml`, `pad/*.pad.csv`). Only their structure was read. They are written by rekordbox into user data. The `pad/*.csv` files are dated 2023 and match the factory `pad/` presets, so their *contents* are Pioneer's: describe the format, never copy them.

Downloads and text extracts live in `.re/manuals/` (gitignored).

Confidence: **(high)** stated directly by a manual or seen in a settings file. **(medium)** inferred from several sources that agree, or from field names. **(low)** a guess, also listed under open questions.

---

## 1. MERGE FX (F04)

### What rekordbox does

**Concept.** One control plays a whole transition: press to start a *build* (a build-up effect plus a riser-style sample or oscillator), turn the knob to push it, press again to *release* (a Release FX that ends the outgoing track, then a *drop* sample). It's meant for mixing out of one track into the next whatever the tempo or key [M p.191, FLX6] (high).

**A Merge FX preset has four parts** [M p.192] (high):

| Part | When it plays | What it is |
| --- | --- | --- |
| BUILD FX | from On until Off | an effect on the deck, driven by the knob |
| BUILD SAMPLE | from On until Off | a sample or oscillator sound, started together with the build; also driven by the knob. Two options (REPEAT SAMPLE, REPEAT UP SAMPLE) play a sampler slot the user picks instead of a built-in sound, so that slot must be loaded first |
| RELEASE FX | at Off | a Release FX applied to the track, the build effect *and* the build sample together |
| DROP SAMPLE | after the Release FX | a one-shot sample; one option (SAMPLER) plays a chosen sampler slot |

Pioneer says each part chooses from 41 types, giving "9,000+" combinations [FLX6] (medium: marketing, not a type list). The manual gives no list of types.

**Units and slots.**
- There are 4 preset slots, MERGE FX1–FX4. Each holds a factory preset name plus optional user overrides [M p.192] (high). In [CFG] `MFXSettings.xml`, each slot has `MERGE FXn ID` (a factory preset name, e.g. one ending in RISER or DROP) and `MERGE FXn PRESETS` holding a `<CUSTOM/>` element for edits (high for the structure, medium that CUSTOM is where the edits go).
- There are two playing units. MFX1 serves deck 1 or 3, MFX2 serves deck 2 or 4. Each has Parameter (knob), On, AssignDeck, Select Next/Back and Cancel. One global MFX Sample Volume covers both [M p.193, MIDI Learn list] (high). The on-screen MFX panel has a deck select, an On/Off button, a type select, the parameter knob, a sample volume and a settings button [M p.191] (high).

**Operation** [M p.191–192] (high unless marked):
1. Pick the deck and the preset (Select Next/Back cycles FX1→FX4) [FLX6].
2. **On**: the build effect goes on the deck that's playing and the build sample/oscillator starts at the same moment. Some build effects only become audible once the knob is turned.
3. **Knob**: turning it changes both the effect amount and the build sample (its level or pitch, for example). The manual says only that "applying the effect and sample sound is changed", so the exact mapping per type is unknown (medium). Hardware treats it as an endless encoder (MIDI Learn asks for a rotary encoder), and its rest position is the centre [M p.192–193].
4. **Off** (press again): the RELEASE FX runs on track + build effect + build sample together. "After a while" the DROP SAMPLE plays. The knob snaps back to centre.
5. **Cancel** (Shift + On/Off, or MFX Cancel): abandons the Merge FX without the release and drop (medium: the manual says "cancel" but doesn't spell out what you hear).
6. Option "Stop playing the operating deck after MERGE FX finishes" (Preferences › Controller › Effect): with it on, Off ends with the deck stopped [M p.191, p.242]. [FLX6] describes the stop as the normal hardware behaviour ("the track stops automatically, so you just start the other deck") (high).
7. **Hot cue after Off**: pressing a hot cue on that deck after Off cancels the pending stop and the not-yet-started drop sample, jumps to the cue and keeps playing. A drop sample that already started keeps playing [M p.192] (high). This is the "save the mix" escape.

**Sync/timing.** Release FX are beat-based in rekordbox (they take a beat length [M p.185]) and use the deck BPM in AUTO mode, so the release and drop are quantised to the deck's tempo (medium). Whether the drop waits a fixed number of beats or the Release FX's length is unknown.

**Interactions.**
- Not supported in external mixer mode [M p.191] (high).
- With stems on, a Merge FX Release FX applies to all stems whatever STEM FX targets are set [M p.215] (high). Merge FX is otherwise an "effect" that STEM FX can target [M p.215] (high).
- Merge FX is turned on in Preferences › Controller › Effect › Enable MERGE FX, which adds the MFX panel to the effect panel [M p.191, p.242] (high).

**Settings window** (gear in the MFX panel) [M p.192–193] (high): choose slot FX1–FX4 and its [PRESET], then change BUILD FX / BUILD SAMPLE / RELEASE FX / DROP SAMPLE per slot, with a sampler-slot picker ([ ? ]) for the sampler-based options. There's a lock toggle (protects the slot from edits) and RESET (back to the factory preset). Settings persist per slot (CFG).

### Open questions

- The full type lists for each of the four parts, and what the knob does for each type (amount, filter sweep, riser pitch?). Would need the app itself (UI inspection, not the content pack) or a hands-on session with a controller. **Design impact: decides whether our presets are data (effect id + param curve) or code.**
- How long "after a while" is before the drop sample: the Release FX length, a fixed bar, or the next downbeat. **Design impact: the scheduler.**
- Whether the build is beat-quantised on On, or starts immediately.
- Whether "factory preset" means a fixed bundle of four part choices (likely, given RESET), and whether a user can save named presets beyond the 4 slots (the manual shows only the 4 slots).
- What Cancel sounds like (instant dry, or a short fade?).

### TuneOx today

- Beat FX: one unit (`fx_set`, `fx_enable`) with Delay, Echo, Reverb, Flanger, Phaser, Filter, Roll, Trans, routed to deck 1–4 or master (`crates/tuneox-audio/src/fx.rs`).
- Release FX: VinylBrake, Backspin, EchoOut (`fx_release`). EchoOut already stops the deck and rings an 8-beat tail, which is the closest thing to a Merge FX release.
- Colour FX per channel (Filter, Space, DubEcho, Noise, Crush), with a −1…1 knob.
- Sampler: 16 slots, one-shot/loop, tempo-synced by speed (`sampler.rs`). Usable for "sampler slot" build/drop options.
- Missing: a second Beat FX unit, oscillator/riser generators, a sequenced build→release→drop state machine, a macro knob mapping one value to several params, the four preset slots and their storage, and "cancel pending stop on hot cue".

---

## 2. Performance pads, pad modes and the pad editor (H05)

### What rekordbox does: pad modes in the window

The deck's performance-pad area switches between modes [M p.132–139] (high):

| Mode | Per pad | Notes |
| --- | --- | --- |
| HOT CUE | Empty pad: set a hot cue here. Set pad: jump (or call its loop) | 16 pads (A–P), scrolled 8 at a time; right-click for comment/colour; [X] deletes [M p.132] |
| PAD FX | Hold = effect on, release = off. A Release FX pad toggles, or holds if HOLD is on | 2 banks × 16 pads. Each pad is BEAT FX, SOUND COLOR FX, SCENE FX or RELEASE FX with its own beats/param/level [M p.133, 188–190]. Several pads held stack their effects. Holding two pads with different beat values plays only the last one. A Release FX pad kills the others, and letting go returns to dry. `<`/`>` while holding changes beats temporarily. Edit mode sets effect, beats, parameter and HOLD per pad |
| SLICER | Hold = loop that pad's slice while the track runs on underneath. Release = carry on from the position it reached underneath | A beat-gridded range (LENGTH) is split into 8 slices. ROLL is 1/64–1/8 of LENGTH. In slicer mode the window moves on to the next 8 slices when playback leaves it; in slicer *loop* mode playback wraps to the start of the range. `<`/`>` shift the range by LENGTH [M p.134, 203–205]. Needs a beat grid |
| BEAT JUMP | Jump by that pad's size and direction (moves the loop during a loop) | Sizes: FINE (5 ms), 1/8, 1/4, 1/2, 1, 2, 4, 8, 16, 32, 64, 128 beats [M p.169] |
| BEAT LOOP | Start an auto loop of that length from here; press again to exit | Pad editor lists 1/64…512 beats [PE p.12] |
| KEYBOARD | Play the chosen hot cue transposed by that pad's semitones (−12…+12) | Pick the hot cue first; KEY RESET [M p.136, 171] |
| KEY SHIFT | Set the deck's key shift to that pad's value | −12…+12, KEY SYNC, SEMITONE UP/DOWN, KEY RESET [M p.171] |
| SEQ. CALL | Play saved sampler sequence 1–8 | [M p.137] |
| ACT. CENSR | Active Censor in/out/clear/jump, effect select | [M p.138] |
| MEMORY CUE | List of memory cues and loops | [M p.139] (not a pad grid in the usual sense) |

Hardware adds SAMPLER (slots 1–16), SP.SCRATCH (load a sampler slot onto the deck as a scratch sample), STEMS (Active Stem and Stem FX toggles), and, on the pad editor, LIGHTING and TRANSPORT [PE p.10–13] (high).

### What rekordbox does: the pad editor

- **Scope.** It only works with a controller that supports it connected (DDJ-FLX10, DJM-S7, DJM-S11, DDJ-XP2, DDJ-800, DDJ-1000, DDJ-XP1). It's opened with [PAD] in the global section, in PERFORMANCE mode only. The layout applies to all decks at once [PE p.4–7, M p.128] (high).
- **Model** [PE p.6–13] (high):
  - Two layouts, ASSIGN 1 and ASSIGN 2. Each maps the controller's **8 pad-mode buttons** to a pad mode.
  - A pad mode is one of the presets (HOT CUE, PAD FX1, BEAT JUMP, SAMPLER, KEYBOARD, KEY SHIFT, BEAT LOOP, PAD FX2, SLICER, ACTIVE CENSOR, SEQUENCE CALL, SP.SCRATCH, STEMS) or **USER 1–8**.
  - A USER mode is built by picking a **template** (any preset, plus LIGHTING, TRANSPORT and "Combination 1–9") to fill the 16 pads. Then each pad is set to any function from any category, with a value. Categories and values:
    - HOT CUE A–P, optionally with a key (KEY NON or −12…+12). This is KEYBOARD per pad.
    - PAD FX1/FX2 pad 1–16.
    - BEAT JUMP ◀/▶ × FINE…128.
    - Sampler slot 1–16.
    - KEY SHIFT values.
    - BEAT LOOP 1/64…512.
    - ACTIVE CENSOR, filling pads 1–8 or 9–16 as a block.
    - SEQUENCE CALL pattern 1–8.
    - LIGHTING scenes.
    - TRANSPORT: PLAY/PAUSE, CUE, PITCH BEND±, CUE/LOOP CALL ◀/▶, TEMPO RESET, SLIP, PREVIOUS/NEXT TRACK, ACTIVE LOOP, BPM± in small/medium/large steps.
    - SP.SCRATCH slot 1–16.
    - STEMS: Active Stem ×4, Active Stem FX ×4, Mute/Solo.
- **Storage** [CFG] (high for layout, medium for meanings):
  - Folder `pad/` with a `Version` file (here `1.7`).
  - `Mode.pad.csv` is the catalogue of modes, one line per mode as comma-separated `key=value` pairs:
    - `function`: internal id, e.g. `HotCue`, `PadFx1`, `UserBeatJump`, `User3`, `Combination2`.
    - `type`: preset, user, combination or separator.
    - Three on/off flags: `mode` (can sit on a mode button), `template` (offered as a template) and `pad` (offered as a per-pad category).
    - `text`: display name.
    - `select`: 1–8 on eight presets. Most likely the default mode-button order: HOT CUE, PAD FX1, BEAT JUMP, SAMPLER, KEYBOARD, PAD FX2, BEAT LOOP, KEY SHIFT (medium).
  - `UserN.pad.csv`: 16 lines, one per pad in order, each `function=<id>,value=<v>`. Values are a hot cue letter, a slot number, a signed beat fraction like `-1/2`, a key-shift action name, or a combination index.
  - Subfolder `assign1/` holds a copy of the same file set. The ASSIGN layout itself (which mode on which button) wasn't found in these files, so it may be in `assign1`/`assign2` or in the preferences (low).
- **PAD FX storage** [CFG] (high for layout, medium for meanings): `PadFxSettings.xml` has 128 `PADFXINFO_500` records, which is 4 decks × 2 banks (`modeIndex` 0/1) × 16 pads, so PAD FX is **per deck**. Each record has:
  - `fxGroup` 0–3, matching the manual's order BEAT FX / SOUND COLOR FX / SCENE FX / RELEASE FX (medium).
  - `fxType`.
  - Beats as `numerator`/`denominator`, with −1 for parameter-based effects.
  - `leveldepth` 0–100.
  - `roomSize`, `pitchShift`, `color` (per-effect params).
  - `holdType`: 1 on every Release FX pad, 2 elsewhere (medium: hold vs toggle).
  - `colorTableIndex` (pad LED colour).
  - `inherited`/`inheritedPadIndex`, presumably so a pad can mirror another.
- **Combination** is a pad function in PAD FX's family (`PadFxCombination`, values 1–n). Most likely one pad firing a preset stack of several effects (low).

### Open questions

- Where ASSIGN 1/2 (mode button → mode) is stored, and whether the pad editor works without a supported controller in 7.3. The manual says it needs one. **Design impact: none for TuneOx (we'd allow it without hardware), but it matters for importing a user's rekordbox layout.**
- What a "Combination" pad plays, and the contents of Combination 1–9.
- `fxType` numbering for each `fxGroup`, needed to import PAD FX banks.
- Whether a USER pad's HOT CUE + key plays the cue transposed and leaves the deck transposed after release (KEYBOARD behaviour), or reverts it.
- SLICER LENGTH choices (the manual says only "select the range"; the hardware usually offers 1–64 beats).

### TuneOx today

- Commands exist for most pad *actions*:
  - `deck_hot_cue` (press/release, gate option)
  - `deck_beat_jump`
  - `deck_loop`, `deck_loop_roll` (1/64–512, slips)
  - `deck_key_shift`, `deck_key_sync`
  - `sampler_play`
  - the `sequencer_*` commands
  - Active Censor regions
  - `deck_slip`, `deck_reverse`, `deck_brake`
- MIDI: rekordbox mappings drive `PADn_HotCue`, `PADn_Sampler`, `PADn_BeatLoop` and `PADn_BeatJump` from fixed 8-pad tables (`BEAT_LOOPS`, `BEAT_JUMPS` in `crates/tuneox-commands/src/midi.rs`). There's no notion of a pad mode, pages or user layouts.
- Desktop: the cue panel has MEMORY / HOT CUE / BANK (hot cue bank lists) / CENSOR / INFO tabs (`CuePanel.tsx`, `BankPanel.tsx`), and beat jump lives in `OperationPanel.tsx`. There's no 8/16-pad grid with mode switching, and `keymap.ts` binds hot cues, beat loops and beat jump directly.
- Missing:
  - a pad-mode model (mode → 16 pad actions)
  - PAD FX (per-deck banks of momentary effects; needs per-deck FX instances, not the one global Beat FX unit)
  - SLICER
  - KEYBOARD (hot cue + transpose)
  - the user-layout editor and its storage
  - importing `pad/` and `PadFxSettings.xml`

---

## 3. GROOVE CIRCUIT: DRUM SWAP / DRUM CAPTURE (S05)

### What rekordbox does

**Enable.** Turn on Preferences › Extensions › STEMS › Enable the STEMS Function *and* Enable the GROOVE CIRCUIT Function. This adds a per-deck GROOVE CIRCUIT panel [M p.128, 216] (high). Not available in rekordbox for iOS/Android or Serato. On the DDJ-GRV6 it isn't available in dual-deck mode [GRV6 p.86] (high).

**Panel, per deck** [M p.143–144, 217–220] (high):
- **DRUM LOOP BANK A/B**: two banks of 4 **DRUM SWAP SLOTs**, so 8 slots per deck. Hovering a slot shows Play, Unload, a per-slot gain knob, BPM and the loop length in beats. Dots under the slot's waveform mark its grid.
- **DRUM SWAP GAIN**: one level for all 8 slots of the deck.
- **Mode**: SINGLE or MULTI (below).
- **Drum presets**: load or save all 8 slots at once. Load picks from Factory Presets (5 sets by genre and BPM, downloaded, then imported via File › Additional Contents) or User Presets. "Save as New Preset" names a user preset. User presets can be loaded on any deck [M p.216, 219].
- **DRUM RELEASE FX**: a Release FX on the drums only.
- **DRUM CAPTURE**: makes slot audio from the deck.

**Loading a slot.** Load a drum preset, drag a track (any audio) from the track list onto a slot, or use DRUM CAPTURE [M p.216–217] (high). You can't replace the audio of a slot that's playing [GRV6 p.89] (high).

**Playing a slot (DRUM SWAP)** [M p.217–218, GRV6 p.86] (high):
- Play starts the slot looping **from its beginning, synced to the deck's BPM and beat position**. Press again to stop.
- The deck's track must have a beat grid (analysis or a BPM set in the Grid panel).
- A slot loops at most **32 beats**: longer audio loops its first 32 beats.
- The same slot position can't play from bank A and bank B at once.
- **SINGLE mode** *replaces* the drums. Starting a slot turns the deck's Active Stem DRUMS off, so the track's drum stem is muted, and stopping the slot turns it back on. Only one slot plays at a time, so starting another stops the first.
- **MULTI mode** *adds* drums. The track's drums stay on and several slots can play together (the intended use is one-instrument loops: kick, snare, hats). [GRV6] adds that in MULTI, slots from bank A and B can play together.
- **Auto-stop.** DRUM SWAP stops by itself when the deck stops (pause, back cue, end of track) or when beat sync to the deck can't be kept. The manual's examples are a **manual loop set with quantize off** and **reverse playback** [M p.218].

  Reading (medium): the slot's phase is derived from the deck's position on its beat grid. Anything that makes that position stop advancing in beat-aligned steps (an off-grid loop length, or reverse) can't be followed, so rekordbox stops the slot rather than drift. Quantized loops, hot cues and beat jumps with Q on keep the slot aligned. A beat jump by a whole number of beats keeps the phase.

**DRUM CAPTURE** [M p.148, 220–221, GRV6 p.89] (high):
- Press CAPTURE: a range starting at the current position (or at the **loop in point** if a loop is playing) is shown on the waveform, and every slot on every deck gets a white frame. Click a slot to load that range there.
- Range length steps through 4 → 8 → 16 → 32 → 4 beats (Shift+CAPTURE on hardware).
- By default it takes the **DRUMS stem**. Preferences › Extensions › STEMS › DRUM CAPTURE can switch it to the **original track** (full mix), and sets where captured files are saved.
- Captures are saved as `.rbsc` files, usable only in PERFORMANCE/LIGHTING mode under the account that made them. They can't be used in EXPORT/EDIT mode, USB/LINK export, CloudDirectPlay or mobile [M p.221]. In other words, an encrypted, account-locked stem clip.
- Whether the capture start snaps to a beat isn't stated. The GRV6 says the range starts "from the position where the button is pressed" (open question).
- The enlarged-waveform panel has a DRUM CAPTURE button too [M p.148].

**DRUM RELEASE FX** [M p.219, GRV6 p.88–89] (high):
- Applies to the deck's DRUMS stem, or to the slot playing in SINGLE mode.
- Momentary: on while the effect name (or the GRV6 lever) is held, off on release.
- Selectable type and beat length.
- While on, STEM FX targets switch to DRUMS only (VOCAL and INST off, DRUMS on).

**DRUM ROLL** (hardware, 4 buttons) [GRV6 p.88] (high):
- Hold for a Roll of 1/8, 1/4, 1/2 or 1 beat; Shift + hold for Trans at the same lengths.
- Applies to the playing slot, or to the deck's DRUMS stem if no slot is playing.
- Ends on release.

**Settings** [CFG] (medium): `GrooveCircuitSettings.xml` keeps, per deck 1–4:
- `visibleBank` (A/B)
- `singleMulti`
- `fxType` (the drum release FX)
- an `FxSet` with beat fractions per FX (`numerator`/`denominator`, default 1/2)

The loaded slots and user drum presets must be stored elsewhere (not found in the files read).

### Open questions

- **How a swapped loop is phase-locked.**
  - Does Play start the loop at its beat 0 on the next deck downbeat (bar-aligned) or immediately at the deck's current beat-in-bar?
  - Does it follow the deck's phrase or bar position afterwards?
  - The manual says only that it is synced to "beat position and BPM".

  **Design impact: high.** It decides whether slot phase = (deck beat − start beat) mod loop length or = deck beat mod loop length.
- How the loop is stretched to the deck BPM: resampled (pitch follows, like our sampler) or time-stretched (key-locked). It's likely time-stretched, since drum loops at a different speed would detune hats, but this is unconfirmed.
- Whether DRUM CAPTURE snaps the range start to the nearest beat (it probably does with Q on).
- Whether the slot BPM comes from analysis of the dropped file or from the capture source's grid.
- What happens to a playing slot when the deck loops with Q on, or jumps by a non-multiple of the loop length (it probably keeps phase with the deck's grid).
- The DRUM RELEASE FX type list.
- Where user drum presets and slot contents are stored, and the `.rbsc` format (not needed: TuneOx can store captures as plain WAV).

### TuneOx today

- Stems: Demucs (htdemucs) separates vocals/drums/bass/other in the background, cached as WAVs in `Stems/<track id>` (`crates/tuneox-commands/src/stems.rs`). Each deck sums its stems at per-stem gains (`deck_stem_set`, `Stems = [Arc<TrackPcm>; 4]` in `deck.rs`). So "Active Stem DRUMS off" already exists as drums gain 0. Stem cues also exist.
- No per-stem FX: Beat/Colour/Release FX act on the summed channel. Groove Circuit's DRUM RELEASE FX and DRUM ROLL need an FX insert on one stem.
- Sampler: 16 global slots, one-shot/loop, synced by speed (pitch follows), not phase-locked to a deck's grid. The sequencer already does "beat of the master deck" clocking (`sequencer.rs`), which is the closest thing to slot phase-locking.
- `deck_loop_roll` gives the roll behaviour, but on the whole deck.
- Missing:
  - per-deck drum slots (2×4) with deck-phase-locked looping and auto-stop rules
  - SINGLE/MULTI with automatic drums-stem mute
  - capture of a 4/8/16/32-beat range from the drums stem (or the full mix) into a slot
  - per-stem release FX and roll
  - drum preset save/load

---

## Design notes for TuneOx (not rekordbox behaviour)

- All three need **per-deck FX inserts**, ideally per stem. Today there is one global Beat FX unit. Building per-deck (and per-stem) inserts once serves PAD FX, Merge FX and DRUM RELEASE/ROLL.
- Phase-locked slot playback should reuse the sequencer's "position on the master deck's grid" clock, but take the clock from *its own* deck.
- Captures should be plain WAV in TuneOx's library folder: no account lock, and exportable.
- Pad modes should be data (mode → 16 `{command, args}`), so the window, MIDI and CLI share one table. That fits "every feature is a command".
