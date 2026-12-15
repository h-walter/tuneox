// What a background job is writing to a stick (an export, a sync), from
// `tuneox://busy`, so the window can show it and say why loading from that
// stick is slow while it runs.

import { useSyncExternalStore } from "react";
import { onBusy, type Busy } from "./api";

let current: Busy | null = null;
const listeners = new Set<() => void>();
onBusy((busy) => {
  current = busy;
  listeners.forEach((l) => l());
}).catch(() => {});

export function useBusy(): Busy | null {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => current,
  );
}

/** A stick's name from its mount path: `/Volumes/WALTER` → `WALTER`. */
export function stickName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

/** The stick being written that `file` is on, if any. */
export function busyStickFor(busy: Busy | null, file: string | undefined): string | null {
  if (!busy?.path || !file) return null;
  const root = busy.path.replace(/[\\/]+$/, "");
  return file.startsWith(`${root}/`) || file.startsWith(`${root}\\`) ? stickName(root) : null;
}

/** One line for the toolbar: "Exporting to WALTER · copying tracks 37 of 148". */
export function describeBusy(busy: Busy): string {
  const stick = busy.path ? stickName(busy.path) : null;
  const what =
    busy.command === "export_usb"
      ? `Exporting to ${stick ?? "a stick"}`
      : busy.command === "sync_usb_sticks"
        ? `Updating ${stick ?? "sticks"}`
        : busy.command === "add_to_device_playlist"
          ? `Copying to ${stick ?? "a stick"}`
          : busy.command === "import_usb_changes"
          ? `Bringing ${stick ?? "a stick"}'s changes home`
          : busy.command === "save_to_stick"
          ? "Saving your edits to the stick"
          : busy.command === "consolidate_tracks"
          ? "Copying tracks to this Mac"
          : busy.command;
  const step = busy.total > 0 ? ` · ${busy.stage} ${busy.done.toLocaleString()} of ${busy.total.toLocaleString()}` : "";
  const wait = (busy.path && busy.command !== "import_usb_changes") || busy.command === "save_to_stick" ? " · don't eject it yet" : "";
  return `${what}${step}${wait}`;
}
