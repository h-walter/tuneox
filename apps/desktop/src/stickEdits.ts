// Edits to tracks opened from a USB stick, saved on the stick shortly after
// they're made: cues, beat grid, tags and BPM. The command compares first and
// writes only what differs, so saying "maybe changed" too often costs nothing.

import { api } from "./api";
import { store } from "./decks/store";
import { toastError } from "./decks/toast";

/** Gathers edits made together into one write. */
const WAIT_MS = 500;

/** Library IDs of the tracks on sticks opened since launch. */
const onStick = new Set<number>();
const waiting = new Set<number>();
let timer: ReturnType<typeof setTimeout> | undefined;
let saved: () => void = () => {};

export function rememberStickTracks(ids: number[]): void {
  ids.forEach((id) => onStick.add(id));
}

/** Called after tags or BPM were written to a stick, to read it again. */
export function onStickSaved(refresh: () => void): void {
  saved = refresh;
}

/** Saves these tracks' edits to their stick; tracks not on one are skipped. */
export function saveStickEdits(ids: number[]): void {
  const mine = ids.filter((id) => onStick.has(id));
  if (mine.length === 0) return;
  mine.forEach((id) => waiting.add(id));
  clearTimeout(timer);
  timer = setTimeout(async () => {
    timer = undefined;
    const batch = [...waiting];
    waiting.clear();
    try {
      if ((await api.saveToStick(batch)).tags > 0) saved();
    } catch (e) {
      toastError(`Not saved on the stick: ${e}`);
    }
  }, WAIT_MS);
}

store.onCuesChanged = (trackId) => saveStickEdits([trackId]);
