// Dragging rows of a sidebar tree (playlists, My Tags, stick playlists) with
// mouse events. The row a drop would land on is marked while dragging:
// `drop-into` highlights it (into a folder or column), `drop-before` /
// `drop-after` draw a line where the rows would go. Marked from JS because
// the webview doesn't update :hover while the mouse button is held.

export type DropMark = "into" | "before" | "after";

/** What a drop at the pointer would do: the element to mark, and the move. */
export interface TreeDrop {
  el: HTMLElement;
  mark: DropMark;
  drop: () => void;
}

const THRESHOLD_PX = 5;

// Spring-loading: while dragging (tracks or tree rows), hovering an element
// with `data-spring` (a sidebar tab, a closed folder or column) clicks it
// after a moment, so a drag can reach places that weren't showing. Each
// element springs once per hover; open folders drop the attribute.
const SPRING_MS = 800;
let spring: { el: Element; timer: number } | null = null;
export function springHover(under: Element | null): void {
  const el = under?.closest("[data-spring]") ?? null;
  if (el === spring?.el) return;
  if (spring) clearTimeout(spring.timer);
  spring = el && { el, timer: window.setTimeout(() => (el as HTMLElement).click(), SPRING_MS) };
}

/**
 * Where in a row the pointer is: its top or bottom half, or with `into`
 * its top quarter, middle or bottom quarter.
 */
export function rowZone(el: Element, y: number, into: boolean): DropMark {
  const r = el.getBoundingClientRect();
  const f = (y - r.top) / r.height;
  if (!into) return f < 0.5 ? "before" : "after";
  return f < 0.25 ? "before" : f > 0.75 ? "after" : "into";
}

let marked: { el: HTMLElement; cls: string } | null = null;
function mark(drop: TreeDrop | null) {
  const cls = drop && `drop-${drop.mark}`;
  if (marked?.el === drop?.el && marked?.cls === cls) return;
  marked?.el.classList.remove(marked.cls);
  marked = drop && cls ? { el: drop.el, cls } : null;
  if (marked) marked.el.classList.add(marked.cls);
}

/**
 * Call on mousedown over a row; becomes a drag once the mouse moves.
 * `target` says what a drop on the element under the pointer would do (or
 * null for nothing). `onStart` / `onEnd` bracket an actual drag; Escape
 * cancels it.
 */
export function beginTreeDrag(
  event: { button: number; clientX: number; clientY: number },
  opts: {
    target: (under: Element | null, y: number) => TreeDrop | null;
    onStart: () => void;
    onEnd: () => void;
  },
): void {
  if (event.button !== 0) return;
  const [startX, startY] = [event.clientX, event.clientY];
  let started = false;
  const at = (e: MouseEvent) => opts.target(document.elementFromPoint(e.clientX, e.clientY), e.clientY);
  const stop = () => {
    window.removeEventListener("mousemove", move);
    window.removeEventListener("mouseup", up);
    window.removeEventListener("keydown", cancel);
    mark(null);
    springHover(null);
    document.body.classList.remove("dragging-tree");
    if (started) opts.onEnd();
  };
  const move = (e: MouseEvent) => {
    if (!started) {
      if (Math.hypot(e.clientX - startX, e.clientY - startY) < THRESHOLD_PX) return;
      started = true;
      document.body.classList.add("dragging-tree");
      opts.onStart();
    }
    mark(at(e));
    springHover(document.elementFromPoint(e.clientX, e.clientY));
  };
  const up = (e: MouseEvent) => {
    const drop = started ? at(e) : null;
    stop();
    drop?.drop();
  };
  const cancel = (e: KeyboardEvent) => {
    if (e.key === "Escape") stop();
  };
  window.addEventListener("mousemove", move);
  window.addEventListener("mouseup", up);
  window.addEventListener("keydown", cancel);
}
