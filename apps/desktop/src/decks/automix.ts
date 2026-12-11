// Automix's state, shared by its strip and the playlist menu.

import { run } from "../api";
import { toast } from "./toast";

export interface AutomixState {
  on: boolean;
  fade_secs: number;
  sync: boolean;
  /** The deck playing out. */
  deck: 1 | 2;
  fading: boolean;
  /** Track ids still to come after the one waiting. */
  queued: (number | null)[];
}

let state: AutomixState = { on: false, fade_secs: 8, sync: true, deck: 1, fading: false, queued: [] };
const listeners = new Set<() => void>();

function set(next: AutomixState) {
  state = next;
  for (const listener of listeners) listener();
}

const call = (name: string, input: object = {}) => run<AutomixState>(name, input).then(set, toast);

export const automixStore = {
  get: () => state,
  subscribe(listener: () => void) {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
  refresh: () => call("automix_set"),
  start: (playlistId: number) => call("automix_start", { playlist_id: playlistId, fade_secs: state.fade_secs, sync: state.sync }),
  stop: () => call("automix_stop"),
  set: (input: { fade_secs?: number; sync?: boolean }) => call("automix_set", input),
};
