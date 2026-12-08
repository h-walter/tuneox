// A drag handle between two panels. Dragging it resizes the panel beside it
// (`resizes`: the one before or after it) by setting a CSS variable on the
// document, which the panel's CSS reads; the size is remembered.

const KEY = "tuneox.panel-sizes";
const saved: Record<string, number> = JSON.parse(localStorage.getItem(KEY) ?? "{}");
for (const [name, px] of Object.entries(saved)) document.documentElement.style.setProperty(`--${name}`, `${px}px`);

export function Splitter({
  name,
  axis,
  resizes,
  min,
  max,
}: {
  name: string;
  axis: "x" | "y";
  resizes: "before" | "after";
  min: number;
  max: number;
}) {
  return (
    <div
      className={`splitter splitter-${axis}`}
      role="separator"
      aria-orientation={axis === "x" ? "vertical" : "horizontal"}
      onDoubleClick={() => {
        document.documentElement.style.removeProperty(`--${name}`);
        delete saved[name];
        localStorage.setItem(KEY, JSON.stringify(saved));
      }}
      onPointerDown={(e) => {
        const handle = e.currentTarget;
        const panel = (resizes === "before" ? handle.previousElementSibling : handle.nextElementSibling) as HTMLElement;
        if (!panel) return;
        e.preventDefault();
        handle.setPointerCapture(e.pointerId);
        const rect = panel.getBoundingClientRect();
        const start = axis === "x" ? rect.width : rect.height;
        const from = axis === "x" ? e.clientX : e.clientY;
        const sign = resizes === "before" ? 1 : -1;
        const move = (m: PointerEvent) => {
          const px = Math.round(Math.min(max, Math.max(min, start + sign * ((axis === "x" ? m.clientX : m.clientY) - from))));
          document.documentElement.style.setProperty(`--${name}`, `${px}px`);
          saved[name] = px;
        };
        const up = () => {
          handle.removeEventListener("pointermove", move);
          handle.removeEventListener("pointerup", up);
          localStorage.setItem(KEY, JSON.stringify(saved));
        };
        handle.addEventListener("pointermove", move);
        handle.addEventListener("pointerup", up);
      }}
      title="Drag to resize · double-click to reset"
    />
  );
}
