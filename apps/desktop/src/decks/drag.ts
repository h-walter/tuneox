// Dragging a track from the browser onto a deck. Done with mouse events
// rather than HTML5 drag and drop, which the Tauri window uses for file
// drops. Drop zones are elements with `data-deck="1"` … `"4"`, or
// `data-deck="split"` (the stacked waveforms: one lane per shown deck).
// Elements with `data-track-drop` (a playlist in the sidebar, a row of the
// open playlist) go to the handler set with `setTrackDropHandler`.

import { springHover } from "../components/treeDrag";
import { loadTrack } from "./actions";
import { settings } from "./settings";
import { DECKS, shownDecks, type DeckId } from "./types";

type Listener = () => void;

let target: DeckId | null = null;
let active = false;
const listeners = new Set<Listener>();

function set(nextActive: boolean, nextTarget: DeckId | null) {
  if (nextActive === active && nextTarget === target) return;
  active = nextActive;
  target = nextTarget;
  for (const listener of listeners) listener();
}

export const dragStore = {
  /** The deck under a track being dragged, 0 while dragging elsewhere, null when not dragging. */
  get: (): DeckId | 0 | null => (active ? (target ?? 0) : null),
  subscribe(listener: Listener) {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
};

export function deckAt(x: number, y: number): DeckId | null {
  const element = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-deck]");
  if (!element) return null;
  const value = element.dataset.deck;
  if (value === "split") {
    const rect = element.getBoundingClientRect();
    const shown = shownDecks(settings.get().fourDecks);
    const lane = Math.floor(((y - rect.top) / rect.height) * shown.length);
    return shown[Math.min(shown.length - 1, Math.max(0, lane))];
  }
  return DECKS.find((d) => String(d) === value) ?? null;
}

/** Where dragged tracks came from, when they're entries of the open playlist. */
export interface DragSource {
  playlistId: number;
  /** From 0, one per dragged track. */
  positions: number[];
}

/** Tracks to drag, or how to get them once they're dropped somewhere (files not added yet). */
export type Dragged = number[] | (() => Promise<number[]>);

type DropHandler = (trackIds: number[], target: DOMStringMap, from: DragSource | undefined) => void;
let dropHandler: DropHandler | null = null;

export function setTrackDropHandler(handler: DropHandler | null): void {
  dropHandler = handler;
}

/** Drops tracks on a target, as letting go of a drag there does. */
export function dropTracks(trackIds: number[], target: DOMStringMap, from?: DragSource): void {
  dropHandler?.(trackIds, target, from);
}

const THRESHOLD_PX = 5;

// The drop target under a dragged track gets `drop-hover`: the webview
// doesn't update :hover while the mouse button is held.
let hovered: HTMLElement | null = null;
function hover(element: HTMLElement | null) {
  if (element === hovered) return;
  hovered?.classList.remove("drop-hover");
  element?.classList.add("drop-hover");
  hovered = element;
}

/**
 * A Finder drop's position (Tauri's `onDragDropEvent`) as a point in the page.
 * Windows sends physical pixels. A Mac sends points measured from the top of
 * the webview's frame, which runs under the title bar while the page starts
 * below it, so the difference (`frameHeight`, the webview's height in points,
 * minus the page's) comes off. In full screen it's 0.
 */
export function fileDropPoint(
  position: { x: number; y: number },
  win: { userAgent: string; devicePixelRatio: number; frameHeight: number; innerHeight: number },
): [number, number] {
  if (win.userAgent.includes("Windows")) return [position.x / win.devicePixelRatio, position.y / win.devicePixelRatio];
  const inset = win.userAgent.includes("Mac") ? Math.max(0, win.frameHeight - win.innerHeight) : 0;
  return [position.x, position.y - inset];
}

/** What letting go at a point would hit: a drop target (a GROOVE slot sits
 * inside its deck), or else a deck. */
export function dropAt(x: number, y: number): { deck: DeckId | null; target: HTMLElement | null } {
  const target = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-track-drop]") ?? null;
  return { deck: target ? null : deckAt(x, y), target };
}

/** Marks what's under a drag, of tracks or of files from Finder, and opens what it waits over. */
export function showDrag(x: number, y: number) {
  document.body.classList.add("dragging-track");
  const at = dropAt(x, y);
  set(true, at.deck);
  hover(at.target);
  springHover(document.elementFromPoint(x, y));
  return at;
}

export function endDrag(): void {
  document.body.classList.remove("dragging-track");
  hover(null);
  springHover(null);
  set(false, null);
}

/**
 * Call on mousedown over a track row; becomes a drag once the mouse moves.
 * A deck takes the first track; a drop target takes them all.
 */
export function beginTrackDrag(tracks: Dragged, label: string, event: MouseEvent, from?: DragSource): void {
  if (event.button !== 0) return;
  const startX = event.clientX;
  const startY = event.clientY;
  let ghost: HTMLElement | null = null;

  const move = (e: MouseEvent) => {
    if (!ghost) {
      if (Math.hypot(e.clientX - startX, e.clientY - startY) < THRESHOLD_PX) return;
      ghost = document.createElement("div");
      ghost.className = "drag-ghost";
      ghost.textContent = label;
      document.body.appendChild(ghost);
      // A selection started in the detail panel would follow the mouse.
      window.getSelection()?.removeAllRanges();
    }
    ghost.style.transform = `translate(${e.clientX + 12}px, ${e.clientY + 10}px)`;
    showDrag(e.clientX, e.clientY);
  };
  const up = async (e: MouseEvent) => {
    window.removeEventListener("mousemove", move);
    window.removeEventListener("mouseup", up);
    window.removeEventListener("keydown", cancel);
    if (!ghost) return;
    ghost.remove();
    endDrag();
    const { deck, target } = dropAt(e.clientX, e.clientY);
    if (!deck && !target) return;
    // Files that aren't in the collection can't go to its Trash.
    if (typeof tracks === "function" && target?.dataset.trackDrop === "trash") return;
    const trackIds = typeof tracks === "function" ? await tracks() : tracks;
    if (trackIds.length === 0) return;
    if (deck) loadTrack(deck, trackIds[0]);
    else dropTracks(trackIds, target!.dataset, from);
  };
  const cancel = (e: KeyboardEvent) => {
    if (e.key !== "Escape") return;
    window.removeEventListener("mousemove", move);
    window.removeEventListener("mouseup", up);
    window.removeEventListener("keydown", cancel);
    ghost?.remove();
    endDrag();
  };
  window.addEventListener("mousemove", move);
  window.addEventListener("mouseup", up);
  window.addEventListener("keydown", cancel);
}
