// One tooltip for every button, knob and fader, shown at once: the system's
// `title` one takes a second or two, and a CSS one can't stay inside the
// window. It goes on a click, so it never covers the menu that opens.

const TARGETS =
  "[data-tip], button[title], button[data-title], select[title], select[data-title], .knob, .fader, .segmented, .tempo-pct, .icon-button";
const GAP = 6;

type Box = { left: number; top: number; width: number; height: number };

/** Where a tip of `size` goes: under its control, or above when there's no
 *  room, and never past the window's edges. */
export function placeTip(at: Box, size: { width: number; height: number }, win: { width: number; height: number }) {
  const left = Math.max(GAP, Math.min(win.width - size.width - GAP, at.left + at.width / 2 - size.width / 2));
  const below = at.top + at.height + GAP;
  const top = below + size.height <= win.height - GAP ? below : Math.max(GAP, at.top - GAP - size.height);
  return { left, top };
}

export function installTooltips(): void {
  const tip = document.createElement("div");
  tip.className = "tooltip";
  tip.setAttribute("aria-hidden", "true"); // the control keeps its own label
  tip.hidden = true;
  document.body.append(tip);
  let over: HTMLElement | null = null;

  const show = () => {
    if (!over) return;
    // The title moves aside while the mouse is here, or the system shows it too.
    const title = over.getAttribute("title");
    if (title != null) {
      over.dataset.title = title;
      over.removeAttribute("title");
    }
    const text = over.dataset.tip ?? over.dataset.title;
    tip.hidden = !text;
    if (!text) return;
    tip.textContent = text;
    const { left, top } = placeTip(
      over.getBoundingClientRect(),
      { width: tip.offsetWidth, height: tip.offsetHeight },
      { width: innerWidth, height: innerHeight },
    );
    tip.style.left = `${left}px`;
    tip.style.top = `${top}px`;
  };
  // A knob's title changes as it turns.
  const watch = new MutationObserver(() => {
    if (over?.hasAttribute("title")) tip.hidden ? (over.dataset.title = over.title) : show();
  });
  const leave = () => {
    if (!over) return;
    watch.disconnect();
    if (over.dataset.title != null) {
      if (!over.hasAttribute("title")) over.setAttribute("title", over.dataset.title);
      delete over.dataset.title;
    }
    over = null;
    tip.hidden = true;
  };

  document.addEventListener("pointerover", (e) => {
    const next = (e.target as Element).closest?.<HTMLElement>(TARGETS) ?? null;
    if (next === over) return;
    leave();
    if (!next || e.buttons) return;
    over = next;
    show();
    watch.observe(next, { attributes: true, attributeFilter: ["title", "data-tip"] });
  });
  document.documentElement.addEventListener("pointerleave", leave);
  document.addEventListener(
    "pointerdown",
    () => {
      // Turning a knob: its value stays in view.
      if (!over?.matches(".knob, .fader")) tip.hidden = true;
    },
    true,
  );
  for (const gone of ["keydown", "wheel"]) document.addEventListener(gone, () => (tip.hidden = true), { capture: true, passive: true });
}
