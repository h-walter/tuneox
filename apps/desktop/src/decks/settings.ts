// App preferences: waveform style, zoom, quantize, sync, key notation and
// panel toggles. Saved next to the library (`set_settings`) and applied at
// launch; localStorage keeps a copy so the first frame already has them.

import { DEFAULT_JUMP, DEFAULT_LOOP_BEATS, JUMP_SIZES, LOOP_SIZES, type JumpSizeId } from "./grid";
import type { KeyRemap } from "./keymap";
import { AUTO_CUE_LEVELS, type AutoCue, type DeckId, type PerDeck, type WaveformStyle } from "./types";
import { run } from "../api";

/**
 * Visible span of the detail waveforms in seconds, full width. rekordbox's
 * PERFORMANCE players step through 1–24 s with 8 s as the default; EXPORT's
 * steps aren't known (research §4.7), so TuneOx uses these, default 8 s.
 */
export const ZOOM_SPANS = [2, 4, 6, 8, 12, 16, 24, 32];
export const DEFAULT_ZOOM = 3;

/** Tempo ranges in ± percent, as on the players; 100 is WIDE. */
export const TEMPO_RANGES = [6, 10, 16, 100] as const;

export type TimeMode = "remaining" | "elapsed";

/** Quantize resolutions in beats (rekordbox EXPORT's "Quantize Beat Value"). */
export const QUANTIZE_VALUES = [0.125, 0.25, 0.5, 1] as const;
export type QuantizeValue = (typeof QUANTIZE_VALUES)[number];
/** What beat sync aligns: the beat (rekordbox) or the bar (a TuneOx extra). */
export type SyncPhase = "beat" | "bar";
/** How keys are shown: Camelot (`8A`) or classic (`Am`). */
export type KeyFormat = "camelot" | "classic";

export interface Settings {
  style: WaveformStyle;
  zoom: number;
  dualControl: boolean;
  jump: PerDeck<JumpSizeId>;
  loopBeats: PerDeck<number>;
  timeMode: PerDeck<TimeMode>;
  cueTab: PerDeck<CueTab>;
  /** rekordbox's 4-deck layout. */
  fourDecks: boolean;
  mixerOpen: boolean;
  decksVisible: boolean;
  hud: boolean;
  quantizeBeats: QuantizeValue;
  syncPhase: SyncPhase;
  masterTempo: PerDeck<boolean>;
  /** Tempo range per deck, ± percent. */
  tempoRange: PerDeck<number>;
  /** A hot cue pressed while its deck is paused plays only until released. */
  hotCueGate: boolean;
  /** rekordbox's Smart Cue (off by default). */
  smartCue: boolean;
  /** Where decks park on load (off: 0:00). */
  autoCue: AutoCue;
  /** Auto Cue's first-sound threshold, dBFS. */
  autoCueLevel: number;
  /** Loading fills the pads with the track's hot cues (on by default). */
  hotCueAutoLoad: boolean;
  keyFormat: KeyFormat;
  /** Cue markers on the browser's preview thumbnails. */
  previewCues: boolean;
  /** Deck keys the user moved (keymap.ts resolveKey). */
  keys: KeyRemap;
}

const STORAGE_KEY = "tuneox.decks.v1";
const PERSISTED: (keyof Settings)[] = [
  "style",
  "zoom",
  "jump",
  "loopBeats",
  "timeMode",
  "cueTab",
  "fourDecks",
  "mixerOpen",
  "decksVisible",
  "quantizeBeats",
  "syncPhase",
  "masterTempo",
  "tempoRange",
  "hotCueGate",
  "smartCue",
  "autoCue",
  "autoCueLevel",
  "hotCueAutoLoad",
  "keyFormat",
  "keys",
  "previewCues",
];

const defaults: Settings = {
  // rekordbox's default (kWaveColorTypeDefaultValue = 3Band).
  style: "three_band",
  zoom: DEFAULT_ZOOM,
  dualControl: false,
  jump: [DEFAULT_JUMP, DEFAULT_JUMP, DEFAULT_JUMP, DEFAULT_JUMP],
  loopBeats: [DEFAULT_LOOP_BEATS, DEFAULT_LOOP_BEATS, DEFAULT_LOOP_BEATS, DEFAULT_LOOP_BEATS],
  timeMode: ["remaining", "remaining", "remaining", "remaining"],
  cueTab: ["hot", "hot", "hot", "hot"],
  fourDecks: false,
  mixerOpen: false,
  decksVisible: true,
  hud: false,
  quantizeBeats: 1,
  syncPhase: "beat",
  masterTempo: [false, false, false, false],
  tempoRange: [10, 10, 10, 10],
  hotCueGate: false,
  smartCue: false,
  autoCue: "off",
  autoCueLevel: -60,
  hotCueAutoLoad: true,
  keyFormat: "camelot",
  keys: {},
  previewCues: true,
};

function valid(s: Settings): Settings {
  const styles: WaveformStyle[] = ["blue", "rgb", "three_band"];
  const jumpIds = JUMP_SIZES.map((j) => j.id as JumpSizeId);
  // Saved before 4 decks: two entries, decks 3 and 4 get the defaults.
  const pair = <T>(value: unknown, ok: (v: unknown) => boolean, fallback: PerDeck<T>): PerDeck<T> =>
    Array.isArray(value) && (value.length === 2 || value.length === 4) && value.every(ok)
      ? (fallback.map((d, i) => (i < value.length ? value[i] : d)) as PerDeck<T>)
      : fallback;
  return {
    ...s,
    style: styles.includes(s.style) ? s.style : defaults.style,
    zoom: Number.isInteger(s.zoom) && s.zoom >= 0 && s.zoom < ZOOM_SPANS.length ? s.zoom : DEFAULT_ZOOM,
    jump: pair(s.jump, (v) => jumpIds.includes(v as JumpSizeId), defaults.jump),
    loopBeats: pair(s.loopBeats, (v) => LOOP_SIZES.includes(v as number), defaults.loopBeats),
    timeMode: pair(s.timeMode, (v) => v === "remaining" || v === "elapsed", defaults.timeMode),
    cueTab: pair(s.cueTab, (v) => v === "hot" || v === "memory" || v === "pads" || v === "groove" || v === "bank" || v === "censor" || v === "info", defaults.cueTab),
    mixerOpen: s.mixerOpen === true,
    decksVisible: s.decksVisible !== false,
    quantizeBeats: QUANTIZE_VALUES.includes(s.quantizeBeats) ? s.quantizeBeats : 1,
    syncPhase: s.syncPhase === "bar" ? "bar" : "beat",
    fourDecks: s.fourDecks === true,
    masterTempo: pair(s.masterTempo, (v) => typeof v === "boolean", defaults.masterTempo),
    tempoRange: pair(s.tempoRange, (v) => (TEMPO_RANGES as readonly unknown[]).includes(v), defaults.tempoRange),
    hotCueGate: s.hotCueGate === true,
    smartCue: s.smartCue === true,
    autoCue: s.autoCue === "first_beat" || s.autoCue === "memory_cue" || s.autoCue === "first_sound" ? s.autoCue : "off",
    autoCueLevel: (AUTO_CUE_LEVELS as readonly number[]).includes(s.autoCueLevel) ? s.autoCueLevel : -60,
    hotCueAutoLoad: s.hotCueAutoLoad !== false,
    keyFormat: s.keyFormat === "classic" ? "classic" : "camelot",
    previewCues: s.previewCues !== false,
    keys:
      s.keys && typeof s.keys === "object" && Object.values(s.keys).every((v) => typeof v === "string") ? s.keys : {},
  };
}

function load(): Settings {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw) return valid({ ...defaults, ...JSON.parse(raw) });
  } catch {
    // Storage unavailable or corrupt: defaults.
  }
  return { ...defaults };
}

type Listener = () => void;

class SettingsStore {
  private value: Settings = load();
  private listeners = new Set<Listener>();

  get(): Settings {
    return this.value;
  }

  private saving: ReturnType<typeof setTimeout> | undefined;

  private persisted(): Record<string, unknown> {
    return Object.fromEntries(PERSISTED.map((k) => [k, this.value[k]]));
  }

  update(change: Partial<Settings> | ((s: Settings) => Partial<Settings>)): void {
    const partial = typeof change === "function" ? change(this.value) : change;
    this.value = { ...this.value, ...partial };
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(this.persisted()));
    } catch {
      // Not persisted; fine.
    }
    // Dragging a slider shouldn't write the file each step.
    clearTimeout(this.saving);
    this.saving = setTimeout(() => {
      run("set_settings", { settings: this.persisted() }).catch(() => {});
    }, 300);
    for (const listener of this.listeners) listener();
  }

  /** At launch: the library's saved preferences win; with none yet, this
   * viewer's are saved there. */
  async hydrate(): Promise<void> {
    const saved = await run<{ settings: Partial<Settings> }>("get_settings").then((r) => r.settings, () => null);
    if (!saved) return;
    if (Object.keys(saved).length === 0) {
      await run("set_settings", { settings: this.persisted() }).catch(() => {});
      return;
    }
    this.value = valid({ ...this.value, ...saved });
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(this.persisted()));
    } catch {
      // Fine.
    }
    for (const listener of this.listeners) listener();
  }

  /** Replaces one deck's entry of a per-deck pair. */
  updateDeck<K extends "jump" | "loopBeats" | "timeMode" | "cueTab" | "masterTempo" | "tempoRange">(key: K, deck: DeckId, value: Settings[K][number]): void {
    this.update((s) => {
      const pair = [...s[key]] as Settings[K];
      pair[deck - 1] = value;
      return { [key]: pair } as Partial<Settings>;
    });
  }

  subscribe(listener: Listener): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }
}

export const settings = new SettingsStore();

/** The deck cue panel's tabs. */
export type CueTab = "hot" | "memory" | "pads" | "groove" | "bank" | "censor" | "info";
