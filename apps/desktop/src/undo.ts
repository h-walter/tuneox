// Undo for library and stick edits: each edit pushes how to reverse it;
// ⌘Z or the toast's Undo button runs the latest.

import { toast } from "./decks/toast";

interface Step {
  label: string;
  undo: () => Promise<unknown>;
}

const LIMIT = 50;
const steps: Step[] = [];
let busy = false;
let undone: () => void = () => {};

/** Called after each undo, to refresh what's on screen. */
export function onUndone(refresh: () => void): void {
  undone = refresh;
}

/** Records an edit and shows `label` with an Undo button. */
export function pushUndo(label: string, undo: () => Promise<unknown>): void {
  steps.push({ label, undo });
  if (steps.length > LIMIT) steps.shift();
  toast(label, { label: "Undo", run: undoLast });
}

export async function undoLast(): Promise<void> {
  if (busy) return;
  const step = steps.pop();
  if (!step) {
    toast("Nothing to undo");
    return;
  }
  busy = true;
  try {
    await step.undo();
    toast(`Undone: ${step.label}`);
  } catch (e) {
    toast(e);
  } finally {
    busy = false;
    undone();
  }
}
