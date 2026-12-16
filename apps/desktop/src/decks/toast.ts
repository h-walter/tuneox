// Brief, non-blocking messages (command errors such as "Deck B is synced to
// Deck A…"), worded for the UI by `friendlyError`.

import { friendlyError } from "./errors";

export interface Toast {
  id: number;
  message: string;
  /** Something failed: shown in red. */
  error: boolean;
  /** A button on the toast, e.g. Undo. */
  action?: { label: string; run: () => void };
}

type Listener = () => void;

const VISIBLE_MS = 3500;
let toasts: Toast[] = [];
let nextId = 1;
const listeners = new Set<Listener>();

function emit() {
  for (const listener of listeners) listener();
}

/** Says something happened. Returns its id, for `dismissToast`. */
export function toast(message: string, action?: Toast["action"]): number {
  return show(message, false, action);
}

/** Says something failed. Takes whatever a promise was rejected with. */
export function toastError(error: unknown, action?: Toast["action"]): number {
  return show(friendlyError(String(error instanceof Error ? error.message : error)), true, action);
}

function show(message: string, error: boolean, action?: Toast["action"]): number {
  // Holding a key can repeat the same refusal; show it once.
  const others = toasts.filter((t) => t.message !== message);
  const item = { id: nextId++, message, error, action };
  // Two at most, so they don't cover what's under them.
  toasts = [...others.slice(-1), item];
  emit();
  setTimeout(() => dismissToast(item.id), action || error ? VISIBLE_MS * 2 : VISIBLE_MS);
  return item.id;
}

export function dismissToast(id: number): void {
  const next = toasts.filter((t) => t.id !== id);
  if (next.length !== toasts.length) {
    toasts = next;
    emit();
  }
}

export const toastStore = {
  get: () => toasts,
  subscribe(listener: Listener) {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
};
