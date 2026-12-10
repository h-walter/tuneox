// Hot cues and memory cues as the decks draw and list them. The engine's
// DeckState carries each cue's colour and comment from the library (none for
// cues stored on the deck, which use their slot's default colour).

import { hotCueColor, memoryCueColor, UI } from "./colors";
import type { DeckState } from "./types";

export interface ShownCue {
  /** Hot cue slot 0–15, or the memory cue index. */
  id: number;
  start_us: number;
  end_us: number | null;
  color: string;
  comment: string | null;
  /** A memory loop flagged active (memory cues only). */
  active_loop?: boolean;
}

/** Hot cues A–P in slot order; null for an empty slot. */
/** The cue point's colour: the pad's when Smart Cue moved it there, else
 *  rekordbox's orange. */
export function cuePointColor(state: DeckState): string {
  const pad = state.cue_hot_cue == null ? null : hotCues(state)[state.cue_hot_cue];
  return pad?.color ?? UI.currentCue;
}

/** Hot cue pads A–P, as rekordbox 7.3's PERFORMANCE screen. */
export const HOT_CUE_SLOTS = 16;

export function hotCues(state: DeckState): (ShownCue | null)[] {
  const slots: (ShownCue | null)[] = new Array(HOT_CUE_SLOTS).fill(null);
  for (const cue of state.hot_cues) {
    if (cue.slot < 0 || cue.slot >= HOT_CUE_SLOTS) continue;
    slots[cue.slot] = {
      id: cue.slot,
      start_us: cue.start_us,
      end_us: cue.end_us,
      color: hotCueColor(cue.slot, cue.color, cue.end_us != null),
      comment: cue.comment || null,
    };
  }
  return slots;
}

export function memoryCues(state: DeckState): ShownCue[] {
  return state.memory_cues.map((cue) => ({
    id: cue.index,
    start_us: cue.start_us,
    end_us: cue.end_us,
    color: memoryCueColor(cue.color),
    comment: cue.comment || null,
    active_loop: cue.active_loop,
  }));
}

/** Positions closer than this are the same cue (the library stores µs; the UI shows ms). */
const SAME_US = 2000;

/**
 * The memory cue X deletes: the one the deck is parked on (rekordbox: call a
 * memory cue, then delete it), matched at the cue point or the playhead.
 */
export function memoryCueAt(state: DeckState, positionUs: number): number | null {
  const at = (us: number | null) => us != null && state.memory_cues.find((c) => Math.abs(c.start_us - us) <= SAME_US);
  const found = at(state.cue_us) || at(positionUs);
  return found ? found.index : null;
}

/** The deck's state with hot cue `slot` cleared (shown before the engine answers). */
export function withoutHotCue(state: DeckState, slot: number): Pick<DeckState, "hot_cues"> {
  return { hot_cues: state.hot_cues.filter((c) => c.slot !== slot) };
}

/** The deck's state with memory cue `index` removed and the later ones moved up. */
export function withoutMemoryCue(state: DeckState, index: number): Pick<DeckState, "memory_cues"> {
  return {
    memory_cues: state.memory_cues.filter((c) => c.index !== index).map((c, i) => ({ ...c, index: i })),
  };
}

/** A cue marker on a browser preview thumbnail. */
export interface PreviewMark {
  start_us: number;
  color: string;
  hot: boolean;
}

/** A track's markers from its library cues (`get_track`) or a deck holding it. */
export function previewMarks(
  cues: { hot_cue: number | null; start_us: number; end_us: number | null; color: number | null }[],
): PreviewMark[] {
  return cues.map((c) => ({
    start_us: c.start_us,
    color: c.hot_cue == null ? memoryCueColor(c.color) : hotCueColor(c.hot_cue, c.color, c.end_us != null),
    hot: c.hot_cue != null,
  }));
}

export function deckPreviewMarks(state: DeckState): PreviewMark[] {
  return [
    ...hotCues(state).flatMap((c) => (c ? [{ start_us: c.start_us, color: c.color, hot: true }] : [])),
    ...memoryCues(state).map((c) => ({ start_us: c.start_us, color: c.color, hot: false })),
  ];
}

/**
 * Where a click on a thumbnail `widthPx` wide previews from: the nearest cue
 * within a few pixels (rekordbox: clicking near a marker starts there), else
 * the clicked spot.
 */
export function snapToMark(positionUs: number, durationUs: number, widthPx: number, marks: PreviewMark[]): number {
  if (durationUs <= 0 || widthPx <= 0) return positionUs;
  const reach = (4 / widthPx) * durationUs;
  let best = positionUs;
  let distance = reach;
  for (const m of marks) {
    const d = Math.abs(m.start_us - positionUs);
    if (d <= distance) [best, distance] = [m.start_us, d];
  }
  return best;
}
