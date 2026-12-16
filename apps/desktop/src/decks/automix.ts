// Automix's state, shared by its strip and the playlist menu.

import { run } from "../api";
import { store } from "./store";
import { toastError } from "./toast";

export interface AutomixState {
  on: boolean;
  fade_secs: number;
  sync: boolean;
  /** Where transitions start: near the end, at the Outro phrase, or at the last memory cue. */
  transition: "end" | "outro" | "cue_out";
  skip_silence: boolean;
  tempo_return: boolean;
  /** The deck playing out. */
  deck: 1 | 2;
  fading: boolean;
  /** Track ids still to come after the one waiting. */
  queued: (number | null)[];
  /** The armed MIX POINT LINK. */
  link?: { from_deck: number; out_us: number; to_deck: number; in_us: number; sync: boolean } | null;
}

let state: AutomixState = {
  on: false,
  fade_secs: 8,
  sync: true,
  transition: "end",
  skip_silence: true,
  tempo_return: true,
  deck: 1,
  fading: false,
  queued: [],
};
const listeners = new Set<() => void>();

function set(next: AutomixState) {
  state = next;
  for (const listener of listeners) listener();
}

const call = (name: string, input: object = {}) => run<AutomixState>(name, input).then(set, toastError);

export const automixStore = {
  get: () => state,
  subscribe(listener: () => void) {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
  refresh: () => call("automix_set"),
  start: (playlistId: number) =>
    call("automix_start", {
      playlist_id: playlistId,
      fade_secs: state.fade_secs,
      sync: state.sync,
      transition: state.transition,
      skip_silence: state.skip_silence,
      tempo_return: state.tempo_return,
    }),
  stop: () => call("automix_stop"),
  set: (input: Partial<Pick<AutomixState, "fade_secs" | "sync" | "transition" | "skip_silence" | "tempo_return">>) =>
    call("automix_set", input),
  /** MIX POINT LINK: the playing deck's next memory cue is the mix-out
   * point; the other deck comes in from where it's cued. */
  link() {
    if (state.link) return call("player_mix_point_link", { clear: true });
    const [a, b] = [store.view(1).state, store.view(2).state];
    const [from, to] = b.playing && !a.playing ? [b, a] : [a, b];
    const fromDeck = from === a ? 1 : 2;
    const out = from.memory_cues.map((c) => c.start_us).find((us) => us > from.position_us);
    if (out == null || to.track_id == null) {
      toastError(new Error("For MIX POINT LINK, cue the next track where it should come in, and put a memory cue at the mix-out point on the other deck"));
      return Promise.resolve();
    }
    return call("player_mix_point_link", { from_deck: fromDeck, out_us: out, to_deck: 3 - fromDeck, in_us: to.position_us, sync: state.sync });
  },
};
