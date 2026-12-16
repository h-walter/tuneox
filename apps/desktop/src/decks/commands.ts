// Typed deck, mixer and waveform commands (spec part C) and the engine's
// events. Everything goes through `run_command`, like the rest of the UI.

import type { PhraseData, VocalRegion } from "./phrases";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { run } from "../api";
import type { SaveFailure } from "./errors";
import type {
  BeatFx,
  ColorFx,
  FxChannel,
  Beat,
  BendDirection,
  AutoCue,
  ButtonAction,
  DeckEvent,
  DeckId,
  DeckState,
  MixerState,
  PlayerStatus,
  PreviewEvent,
  PreviewState,
  WaveformResolution,
  WaveformResponse,
  WaveformStyle,
} from "./types";

export interface MixerInput {
  deck?: DeckId;
  volume?: number;
  eq_low?: number;
  eq_mid?: number;
  eq_high?: number;
  kill_low?: boolean;
  kill_mid?: boolean;
  kill_high?: boolean;
  auto_gain_db?: number;
  crossfader?: number;
  master_volume?: number;
  color_fx?: ColorFx;
  color?: number;
  cue?: boolean;
  cue_mix?: number;
  phones_level?: number;
  booth_level?: number;
}

const deck = (name: string) => (d: DeckId) => run<DeckState>(name, { deck: d });

/** Which cue an edit is for: a hot cue's slot, or a memory cue's start. */
export type CueTarget = { hot_cue: number } | { start_us: number };

/** A cue edit's result: the cue(s) as they were, for undo. */
export interface CueEdit {
  previous: { color: number | null; comment: string | null }[];
  decks: number[];
}

/** A beat grid edit's result: the grid now and the one it replaced (for undo). */
export interface GridEdit {
  track_id: number;
  bpm: number | null;
  first_beat_us: number | null;
  beats: Beat[];
  previous: Beat[];
}

export const commands = {
  fxSet: (input: BeatFxInput) => run<MixerState>("fx_set", input),
  fxEnable: (on: boolean) => run<MixerState>("fx_enable", { on }),
  recordStart: () => run<Recording>("record_start", {}),
  recordStop: () => run<Recording>("record_stop"),
  recordStatus: () => run<Recording | null>("record_status"),

  linkEnable: (on: boolean) => run<LinkStatus>("link_enable", { on }),
  linkStatus: () => run<LinkStatus>("link_status"),
  dvsEnable: (input: DvsEnableInput) => run<DvsCalibration>("dvs_enable", input),
  dvsCalibrate: () => run<DvsCalibration>("dvs_calibrate"),
  fxRelease: (deck: DeckId, fx: "vinyl_brake" | "backspin" | "echo_out") => run<DeckState>("fx_release", { deck, fx }),
  load: (d: DeckId, trackId: number) => run<DeckState>("deck_load", { deck: d, track_id: trackId }),
  play: deck("deck_play"),
  pause: deck("deck_pause"),
  cue: (d: DeckId, action: ButtonAction) => run<DeckState>("deck_cue", { deck: d, action }),
  hotCue: (d: DeckId, slot: number, action: ButtonAction) => run<DeckState>("deck_hot_cue", { deck: d, slot, action }),
  hotCueDelete: (d: DeckId, slot: number) => run<DeckState>("deck_hot_cue_delete", { deck: d, slot }),
  memoryCue: (d: DeckId, target: number | "next" | "prev") =>
    run<DeckState>("deck_memory_cue", { deck: d, action: "call", target }),
  memoryCueSet: deck("deck_memory_cue_set"),
  memoryCueDelete: (d: DeckId, index: number) => run<DeckState>("deck_memory_cue_delete", { deck: d, index }),
  seek: (d: DeckId, positionUs: number) => run<DeckState>("deck_seek", { deck: d, position_us: Math.round(positionUs) }),
  scrub: (d: DeckId, action: "start" | "move" | "end", positionUs?: number) =>
    run<DeckState>("deck_scrub", {
      deck: d,
      action,
      ...(positionUs === undefined ? {} : { position_us: Math.max(0, Math.round(positionUs)) }),
    }),
  previewPlay: (trackId: number, positionUs: number) =>
    run<PreviewState>("preview_play", { track_id: trackId, position_us: Math.max(0, Math.round(positionUs)) }),
  previewFile: (path: string) => run<PreviewState>("preview_file", { path }),
  previewStop: () => run<PreviewState>("preview_stop"),
  beatJump: (d: DeckId, beats: number) => run<DeckState>("deck_beat_jump", { deck: d, beats }),
  loop: (d: DeckId, beats: number) => run<DeckState>("deck_loop", { deck: d, beats }),
  loopIn: deck("deck_loop_in"),
  loopOut: deck("deck_loop_out"),
  reloop: deck("deck_reloop"),
  loopExit: deck("deck_loop_exit"),
  loopResize: (d: DeckId, factor: "double" | "half") => run<DeckState>("deck_loop_resize", { deck: d, factor }),
  setTempo: (d: DeckId, percent: number) => run<DeckState>("deck_set_tempo", { deck: d, percent }),
  setBpm: (d: DeckId, bpm: number) => run<DeckState>("deck_set_bpm", { deck: d, bpm }),
  tempoReset: deck("deck_tempo_reset"),
  pitchBend: (d: DeckId, direction: BendDirection, action: ButtonAction) =>
    run<DeckState>("deck_pitch_bend", { deck: d, direction, action }),
  sync: (d: DeckId, on: boolean) => run<DeckState>("deck_sync", { deck: d, on }),
  setMaster: deck("deck_set_master"),
  setQuantize: (d: DeckId, on: boolean) => run<DeckState>("deck_set_quantize", { deck: d, on }),
  setMasterTempo: (d: DeckId, on: boolean) => run<DeckState>("deck_set_master_tempo", { deck: d, on }),
  keyShift: (d: DeckId, semitones: number) => run<DeckState>("deck_key_shift", { deck: d, semitones }),
  keySync: (d: DeckId) => run<{ deck: DeckState }>("deck_key_sync", { deck: d }).then((r) => r.deck),
  phrases: (trackId: number) => run<PhraseData>("get_phrases", { track_id: trackId }),
  vocals: (trackId: number) => run<{ regions: VocalRegion[] }>("get_vocal_regions", { track_id: trackId }),
  slip: (d: DeckId, on: boolean) => run<DeckState>("deck_slip", { deck: d, on }),
  reverse: (d: DeckId, on: boolean) => run<DeckState>("deck_reverse", { deck: d, on }),
  brake: (d: DeckId, spin_back: boolean) => run<DeckState>("deck_brake", { deck: d, spin_back }),
  loopRoll: (d: DeckId, beats: number, action: ButtonAction) => run<DeckState>("deck_loop_roll", { deck: d, beats, action }),
  mixer: (input: MixerInput) => run<MixerState>("mixer_set", input),
  status: () => run<PlayerStatus>("player_status"),
  quantizeValue: (beats: number) => run<PlayerStatus>("player_set_quantize_value", { beats }),
  syncPhase: (unit: "beat" | "bar") => run<PlayerStatus>("player_set_sync_phase", { unit }),
  setTempoRange: (d: DeckId, range: number) => run<DeckState>("deck_set_tempo_range", { deck: d, range }),
  hotCueGate: (on: boolean) => run<PlayerStatus>("player_set_hot_cue_gate", { on }),
  smartCue: (on: boolean) => run<PlayerStatus>("player_set_smart_cue", { on }),
  autoCue: (mode: AutoCue, level_db: number) => run<PlayerStatus>("player_set_auto_cue", { mode, level_db }),
  hotCueAutoLoad: (on: boolean) => run<PlayerStatus>("player_set_hot_cue_auto_load", { on }),
  waveform: (trackId: number, style: WaveformStyle, resolution: WaveformResolution) =>
    run<WaveformResponse>("get_waveform", { track_id: trackId, style, resolution }),
  beatGrid: (trackId: number) => run<{ track_id: number; beats: Beat[] }>("get_beat_grid", { track_id: trackId }),
  gridSetDownbeat: (d: DeckId) => run<GridEdit>("grid_set_downbeat", { deck: d }),
  gridShift: (d: DeckId, ms: number) => run<GridEdit>("grid_shift", { deck: d, ms }),
  gridSetBpm: (d: DeckId, bpm: number) => run<GridEdit>("grid_set_bpm", { deck: d, bpm }),
  gridDouble: (d: DeckId) => run<GridEdit>("grid_double", { deck: d }),
  gridHalve: (d: DeckId) => run<GridEdit>("grid_halve", { deck: d }),
  gridStretch: (d: DeckId, ms: number) => run<GridEdit>("grid_stretch", { deck: d, ms }),
  gridShiftBars: (d: DeckId) => run<GridEdit>("grid_shift_bars", { deck: d }),
  setBeatGrid: (trackId: number, beats: Beat[]) => run<{ decks: number[] }>("set_beat_grid", { track_id: trackId, beats }),
  setCueColor: (trackId: number, target: CueTarget, color: number | null) =>
    run<CueEdit>("set_cue_color", { track_id: trackId, ...target, color }),
  setActiveLoop: (trackId: number, startUs: number, active: boolean) =>
    run<CueEdit>("set_active_loop", { track_id: trackId, start_us: startUs, active }),
  setCues: (trackId: number, cues: unknown[]) => run<CueEdit>("set_cues", { track_id: trackId, cues }),
  convertCues: (trackId: number, change: { hot_cues?: number[]; memory_cues?: number[]; sort_hot_cues?: boolean }) =>
    run<{ previous: unknown[]; decks: number[] }>("convert_cues", { track_id: trackId, ...change }),
  copyCues: (from: number, to: number[]) =>
    run<{ tracks: { track_id: number; previous: unknown[]; past_end: number }[]; decks: number[] }>("copy_cues", { from, to }),
  setCueComment: (trackId: number, target: CueTarget, comment: string | null) =>
    run<CueEdit>("set_cue_comment", { track_id: trackId, ...target, comment }),
};

export function onDeckEvent(handler: (event: DeckEvent) => void): Promise<UnlistenFn> {
  return listen<DeckEvent>("tuneox://deck", (event) => handler(event.payload));
}

export function onMixerEvent(handler: (mixer: MixerState) => void): Promise<UnlistenFn> {
  return listen<MixerState>("tuneox://mixer", (event) => handler(event.payload));
}

/** Peak meters (linear, 1 = full scale) and the master limiter's gain reduction in dB. */
export interface Levels {
  channels: [number, number];
  master: [number, number];
  limiter_db: number;
}

/** A recording of the master, finished or going. */
/** Ableton Link: the session TuneOx's master tempo shares. */
export interface LinkStatus {
  enabled: boolean;
  peers: number;
  tempo_bpm: number | null;
  beat: number | null;
  phase: number | null;
  quantum: number;
  phase_error_beats: number | null;
}

export type DvsMode = "internal" | "relative" | "absolute";
export type Timecode = "serato_2a" | "serato_2b" | "serato_cd" | "traktor_a" | "traktor_b" | "pioneer_a" | "pioneer_b";

export interface DvsEnableInput {
  deck: number;
  mode: DvsMode;
  timecode?: Timecode;
  input?: number;
  device?: string;
}

export interface DvsReading {
  pitch: number;
  position_secs: number | null;
  level_db: number;
  phase_degrees: number;
  quality: number;
}

/** DVS routing, each deck's mode and timecode reading, and the audio inputs. */
export interface DvsCalibration {
  config: { device: string | null; decks: { deck: number; mode: DvsMode; timecode: Timecode; input: number }[] };
  device: string | null;
  sample_rate: number | null;
  decks: { deck: number; mode: DvsMode; reading: DvsReading }[];
  input_devices?: { name: string; inputs: number }[];
}

export interface Recording {
  /** Space left on its disk (record_status only). */
  free_bytes?: number | null;
  path: string;
  seconds: number;
  dropped_frames: number;
  error: string | null;
}

/** Beat FX settings to change; left out, a setting stays. */
export interface BeatFxInput {
  fx?: BeatFx;
  beats?: number;
  level?: number;
  channel?: FxChannel;
}

export function onLevelsEvent(handler: (levels: Levels) => void): Promise<UnlistenFn> {
  return listen<Levels>("tuneox://levels", (event) => handler(event.payload));
}

export function onSaveFailed(handler: (failure: SaveFailure) => void): Promise<UnlistenFn> {
  return listen<SaveFailure>("tuneox://save-failed", (event) => handler(event.payload));
}

export function onPreviewEvent(handler: (event: PreviewEvent) => void): Promise<UnlistenFn> {
  return listen<PreviewEvent>("tuneox://preview", (event) => handler(event.payload));
}
