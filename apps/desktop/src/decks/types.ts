// JSON shapes of the deck, mixer and waveform commands (spec part C,
// docs/specs/decks.md). Mirrors crates/tuneox-audio/src/state.rs.

export type DeckId = 1 | 2 | 3 | 4;
export const DECKS: readonly DeckId[] = [1, 2, 3, 4];

/** The decks shown, top to bottom: 1 over 2, or in the 4-deck layout 3
 * and 1 over 2 and 4, so decks 1 and 2 still face each other. */
export function shownDecks(fourDecks: boolean): readonly DeckId[] {
  return fourDecks ? [3, 1, 2, 4] : [1, 2];
}

/** A per-deck setting: one entry for each of decks 1–4. */
export type PerDeck<T> = [T, T, T, T];

export type SyncMode = "off" | "beat" | "bpm";
export type BendDirection = "back" | "forward";
export type ButtonAction = "press" | "release";

export interface LoopState {
  start_us: number;
  end_us: number;
  /** Length in beats on the grid, if the track has one. */
  beats: number | null;
}

export interface HotCueState {
  /** 0 = A … 7 = H. */
  slot: number;
  start_us: number;
  /** End of a hot loop. */
  end_us: number | null;
  /** Hot cue palette index; null = the slot's default colour. */
  color: number | null;
  comment: string | null;
}

export interface MemoryCueState {
  /** 0 = the earliest; what deck_memory_cue calls. */
  index: number;
  start_us: number;
  end_us: number | null;
  /** Palette index; null = the default (red). */
  color: number | null;
  comment: string | null;
  /** A memory loop that engages when playback reaches it. */
  active_loop: boolean;
}

export interface DeckState {
  deck: DeckId;
  track_id: number | null;
  loading: boolean;
  error: string | null;
  playing: boolean;
  /** Where the deck was (as heard) at `at_ms`. */
  position_us: number;
  /** Engine clock, monotonic ms. */
  at_ms: number;
  /** Track µs per real µs, including a held pitch bend; 0 when paused. */
  rate: number;
  duration_us: number;
  tempo_percent: number;
  tempo_range: number;
  bpm: number | null;
  original_bpm: number | null;
  sync_mode: SyncMode;
  master: boolean;
  quantize: boolean;
  /** Master tempo (key lock): tempo changes keep the pitch. */
  master_tempo: boolean;
  /** Key shift in semitones, −12…12. */
  key_shift: number;
  /** Stem levels (vocals, drums, bass, other) once the track's stems are attached. */
  stems: [number, number, number, number] | null;
  /** SLIP: reverse, scratching, pausing and beat loops leave the track running underneath. */
  slip: boolean;
  /** REV: playing backwards. */
  reverse: boolean;
  /** During a slip move or loop roll: where the track running underneath has got to. */
  slip_position_us: number | null;
  /** A loop roll is held. */
  loop_roll: boolean;
  /** A brake or spin-back is slowing the deck. */
  braking: boolean;
  pitch_bend: BendDirection | null;
  cue_us: number | null;
  /** The hot cue slot Smart Cue moved the cue point to; null otherwise. */
  cue_hot_cue: number | null;
  loop: LoopState | null;
  last_loop: LoopState | null;
  loop_in_us: number | null;
  /** Being dragged with deck_scrub; `rate` is the drag speed (negative backwards). */
  scrubbing: boolean;
  hot_cues: HotCueState[];
  memory_cues: MemoryCueState[];
  /** The track's censor regions (rekordbox's Active Censor), in order. */
  censors?: CensorState[];
  /** Censoring switched off on this deck (`deck_censor`). */
  censor_off?: boolean;
}

/** A censored stretch, played backwards (`reverse`) or muted. */
export interface CensorState {
  start_us: number;
  end_us: number;
  reverse: boolean;
}

/** The browser's preview player (`preview_play`): a clock like a deck's. */
export interface PreviewState {
  track_id: number | null;
  playing: boolean;
  loading: boolean;
  error: string | null;
  position_us: number;
  at_ms: number;
  /** 1 while playing, 0 when stopped or waiting for the decoder. */
  rate: number;
  duration_us: number;
  auto_gain_db: number;
}

/** A `tuneox://preview` event. */
export interface PreviewEvent extends PreviewState {
  sent_at_ms: number;
}

export function idlePreview(): PreviewState {
  return {
    track_id: null,
    playing: false,
    loading: false,
    error: null,
    position_us: 0,
    at_ms: 0,
    rate: 0,
    duration_us: 0,
    auto_gain_db: 0,
  };
}

/** A `tuneox://deck` event: the state plus the engine clock at send time. */
export interface DeckEvent extends DeckState {
  sent_at_ms: number;
}

/** A channel's Sound Colour FX. */
export type ColorFx = "filter" | "space" | "dub_echo" | "noise" | "crush";

export interface ChannelState {
  deck: DeckId;
  volume: number;
  eq_low: number;
  eq_mid: number;
  eq_high: number;
  kill_low: boolean;
  kill_mid: boolean;
  kill_high: boolean;
  auto_gain_db: number;
  color_fx: ColorFx;
  /** The colour knob, −1…1; 0 is off. */
  color: number;
  /** Heard in the headphones. */
  cue: boolean;
  /** The channel's own Beat FX (PAD FX); its `channel` is unused. */
  deck_fx?: BeatFxState;
}

export type BeatFx = "delay" | "echo" | "reverb" | "flanger" | "phaser" | "filter" | "roll" | "trans";
export type FxChannel = "1" | "2" | "master";

export interface BeatFxState {
  fx: BeatFx;
  /** 1/16 … 16 beats. */
  beats: number;
  /** Level/depth 0–1. */
  level: number;
  on: boolean;
  channel: FxChannel;
}

export interface MixerState {
  beat_fx: BeatFxState;
  /** Headphones: 0 = cue only, 1 = master only. */
  cue_mix: number;
  phones_level: number;
  booth_level: number;
  /** Decks 1–4. */
  channels: ChannelState[];
  /** −1 = the A side only (decks 1 and 3) … 1 = the B side only (2 and 4). */
  crossfader: number;
  master_volume: number;
}

export interface OutputInfo {
  device: string | null;
  sample_rate: number;
  channels: number;
  latency_ms: number;
  error: string | null;
  /** A chosen device that isn't connected, and the default standing in. */
  note?: string | null;
}

export interface PlayerStatus {
  running: boolean;
  /** Decks 1–4. */
  decks: DeckState[];
  mixer: MixerState;
  hot_cue_gate: boolean;
  /** rekordbox's Smart Cue: a hot cue press also moves the cue point there. */
  smart_cue: boolean;
  auto_cue?: AutoCue;
  auto_cue_level_db?: number;
  hot_cue_auto_load?: boolean;
  /** Quantize resolution in beats: 0.125, 0.25, 0.5 or 1. */
  quantize_beats: number;
  /** What beat sync aligns: "beat" (rekordbox) or "bar" (a TuneOx extra). */
  sync_phase: "beat" | "bar";
  preview: PreviewState;
  output: OutputInfo | null;
}

export type WaveformStyle = "blue" | "rgb" | "three_band";
export type WaveformResolution = "preview" | "detail";

export interface BandGains {
  low: number;
  mid: number;
  high: number;
}

/** `get_waveform` output. */
export interface WaveformResponse {
  track_id: number;
  style: WaveformStyle;
  resolution: WaveformResolution;
  columns: number;
  columns_per_second: number | null;
  bytes_per_column: number;
  data_base64: string;
  band_gains: BandGains | null;
}

/** One beat of `get_beat_grid`. */
export interface Beat {
  time_us: number;
  /** 1 = downbeat … 4. */
  bar_position: number;
  /** BPM × 100. */
  bpm_centi: number;
}

export function emptyDeck(deck: DeckId): DeckState {
  return {
    deck,
    track_id: null,
    loading: false,
    error: null,
    playing: false,
    position_us: 0,
    at_ms: 0,
    rate: 0,
    duration_us: 0,
    tempo_percent: 0,
    tempo_range: 10,
    bpm: null,
    original_bpm: null,
    sync_mode: "off",
    master: false,
    quantize: true,
    master_tempo: false,
    key_shift: 0,
    stems: null,
    slip: false,
    reverse: false,
    slip_position_us: null,
    loop_roll: false,
    braking: false,
    pitch_bend: null,
    cue_us: null,
    cue_hot_cue: null,
    loop: null,
    last_loop: null,
    loop_in_us: null,
    scrubbing: false,
    hot_cues: [],
    memory_cues: [],
  };
}

export function emptyMixer(): MixerState {
  const channel = (deck: DeckId): ChannelState => ({
    deck,
    volume: 1,
    eq_low: 0,
    eq_mid: 0,
    eq_high: 0,
    kill_low: false,
    kill_mid: false,
    kill_high: false,
    auto_gain_db: 0,
    color_fx: "filter",
    color: 0,
    cue: false,
  });
  return {
    channels: DECKS.map(channel),
    crossfader: 0,
    master_volume: 1,
    beat_fx: { fx: "delay", beats: 1, level: 0.5, on: false, channel: "master" },
    cue_mix: 0,
    phones_level: 0.8,
    booth_level: 0.8,
  };
}

export const deckLetter = (deck: DeckId) => "ABCD"[deck - 1];

/** Where a deck parks on load (rekordbox's Auto Cue). */
export type AutoCue = "off" | "first_beat" | "memory_cue" | "first_sound";
/** The players' Auto Cue levels, dBFS. */
export const AUTO_CUE_LEVELS = [-36, -42, -48, -54, -60, -66, -72, -78] as const;
