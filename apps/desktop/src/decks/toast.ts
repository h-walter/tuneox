// Brief, non-blocking messages (command errors such as "Deck B is synced to
// Deck A…"), worded for the UI by `friendlyError`.

import { friendlyError } from "./errors";

export interface Toast {
  id: number;
  message: string;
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

export function toast(error: unknown, action?: Toast["action"]): void {
  const message = friendlyError(String(error instanceof Error ? error.message : error));
  // Holding a key can repeat the same refusal; show it once.
  const existing = toasts.find((t) => t.message === message);
  if (existing) toasts = toasts.filter((t) => t !== existing);
  const item = { id: nextId++, message, action };
  toasts = [...toasts.slice(-3), item];
  emit();
  setTimeout(() => dismissToast(item.id), action ? VISIBLE_MS * 2 : VISIBLE_MS);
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
