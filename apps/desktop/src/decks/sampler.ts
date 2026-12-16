// The sampler's state, shared by its panel and the track drop handler.

import { run } from "../api";
import { toast, toastError } from "./toast";

export type SamplerMode = "one_shot" | "loop";

export interface SamplerSlot {
  /** 1–16. */
  slot: number;
  track_id: number | null;
  path: string | null;
  bpm: number | null;
  mode: SamplerMode;
  gain: number;
  sync: boolean;
  /** Starts on the master deck's next beat. */
  quantize: boolean;
  /** Keeps its pitch when synced. */
  key_lock: boolean;
  playing: boolean;
}

export interface SamplerState {
  volume: number;
  slots: SamplerSlot[];
}

export interface SamplerInput {
  slot?: number;
  mode?: SamplerMode;
  gain?: number;
  sync?: boolean;
  quantize?: boolean;
  key_lock?: boolean;
  volume?: number;
}

let state: SamplerState = { volume: 0.8, slots: [] };
const listeners = new Set<() => void>();

function set(next: SamplerState) {
  state = next;
  for (const listener of listeners) listener();
}

const call = (name: string, input: object = {}) => run<SamplerState>(name, input).then(set, toastError);

export const samplerStore = {
  get: () => state,
  subscribe(listener: () => void) {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
  refresh: () => call("sampler_status"),
  load: (slot: number, trackId: number | null) => call("sampler_load", trackId === null ? { slot } : { slot, track_id: trackId }),
  /** A sampler playlist: its tracks fill the pads from 1. */
  loadPlaylist: (playlistId: number) => call("sampler_load", { slot: 1, playlist_id: playlistId }),
  play: (slot: number, play: boolean) => call("sampler_play", { slot, action: play ? "play" : "stop" }),
  set: (input: SamplerInput) => call("sampler_set", input),
  /** rekordbox's first bank of pads into pads 1–16. */
  importRekordbox: () =>
    run<{ loaded: number; not_in_library: string[]; other_banks: number; sampler: SamplerState }>("sampler_import_rekordbox").then((r) => {
      set(r.sampler);
      const missing = r.not_in_library.length ? `; ${r.not_in_library.length} not in the library (import from rekordbox first)` : "";
      if (!r.loaded && !missing) {
        toast("rekordbox's sampler has no samples in its first bank, so there's nothing to load");
        return;
      }
      toast(`Loaded ${r.loaded} of rekordbox's pads${missing}`);
    }, toastError),
};

/** A slot's name: its file's name without the extension. */
export const slotName = (s: SamplerSlot | undefined) => s?.path?.split("/").pop()?.replace(/\.[^.]+$/, "") ?? "";
