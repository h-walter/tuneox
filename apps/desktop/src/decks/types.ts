// JSON shapes of the deck, mixer and waveform commands (spec part C,
// docs/specs/decks.md). Mirrors crates/tuneox-audio/src/state.rs.

export type DeckId = 1 | 2;
export const DECKS: readonly DeckId[] = [1, 2];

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
  channels: [ChannelState, ChannelState];
  /** −1 = deck 1 only … 1 = deck 2 only. */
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
  decks: [DeckState, DeckState];
  mixer: MixerState;
  hot_cue_gate: boolean;
  /** rekordbox's Smart Cue: a hot cue press also moves the cue point there. */
  smart_cue: boolean;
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
    channels: [channel(1), channel(2)],
    crossfader: 0,
    master_volume: 1,
    beat_fx: { fx: "delay", beats: 1, level: 0.5, on: false, channel: "master" },
    cue_mix: 0,
    phones_level: 0.8,
    booth_level: 0.8,
  };
}

export const deckLetter = (deck: DeckId) => (deck === 1 ? "A" : "B");
