// What every dialog shares: while one is open the shortcuts behind it are off,
// and Escape closes it the way a click beside it does.

const backdrops = () => document.querySelectorAll(".dialog-backdrop");

export const dialogOpen = () => backdrops().length > 0;

/** Escape closes the topmost dialog, unless something inside it took the key. */
export function closeDialogOnEscape(): () => void {
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || e.defaultPrevented) return;
    [...backdrops()].pop()?.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
  };
  window.addEventListener("keydown", onKey);
  return () => window.removeEventListener("keydown", onKey);
}
