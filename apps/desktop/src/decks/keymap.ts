// rekordbox's EXPORT keyboard preset (research/rekordbox-decks.md §6): plain
// keys act on deck A, ⇧ on deck B. Matched on `KeyboardEvent.code`, so the
// keys stay put on any keyboard layout.

import type { BendDirection, DeckId } from "./types";

export type KeyAction =
  | { kind: "playPause" }
  | { kind: "cue" }
  | { kind: "beatJump"; direction: -1 | 1 }
  | { kind: "hotCue"; slot: number }
  | { kind: "hotCueDelete"; slot: number }
  | { kind: "memoryCueSet" }
  | { kind: "memoryCueDelete" }
  | { kind: "loopIn" }
  | { kind: "loopOut" }
  | { kind: "reloopExit" }
  | { kind: "beatLoop"; beats: number }
  | { kind: "loopHalve" }
  | { kind: "sync" }
  | { kind: "tempoReset" }
  | { kind: "pitchBend"; direction: BendDirection }
  | { kind: "tempoStep"; direction: -1 | 1 }
  | { kind: "timeMode" }
  | { kind: "quantize" }
  | { kind: "memoryCue"; target: number | "next" | "prev" }
  | { kind: "zoom"; direction: -1 | 0 | 1 };

export interface KeyBinding {
  deck: DeckId;
  action: KeyAction;
  /** Acts while held: the key's release matters (CUE, hot cues, pitch bend, tempo auto-repeat). */
  held: boolean;
}

export interface Modifiers {
  shiftKey: boolean;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
}

const BEAT_LOOPS: Record<string, number> = { Digit4: 1, Digit5: 2, Digit6: 4, Digit7: 8, Digit8: 16, Digit9: 32 };
/** Hot cues D–P have no EXPORT key; these stand in for them until one is assigned. */
const SPARE_HOT_CUES = "DEFGHIJKLMNOP".split("").map((letter) => `HotCue${letter}`);
const HOT_CUES: Record<string, number> = {
  Digit1: 0,
  Digit2: 1,
  Digit3: 2,
  ...Object.fromEntries(SPARE_HOT_CUES.map((code, i) => [code, i + 3])),
};
const MEMORY_CUES = ["KeyA", "KeyS", "KeyD", "KeyF", "KeyG", "KeyH", "KeyJ", "KeyK", "KeyL", "Semicolon"];

function action(code: string): [KeyAction, boolean] | null {
  if (code in HOT_CUES) return [{ kind: "hotCue", slot: HOT_CUES[code] }, true];
  if (code in BEAT_LOOPS) return [{ kind: "beatLoop", beats: BEAT_LOOPS[code] }, false];
  const memory = MEMORY_CUES.indexOf(code);
  if (memory >= 0) return [{ kind: "memoryCue", target: memory }, false];
  switch (code) {
    case "Space":
      return [{ kind: "playPause" }, false];
    case "KeyC":
      return [{ kind: "cue" }, true];
    case "ArrowLeft":
      return [{ kind: "beatJump", direction: -1 }, false];
    case "ArrowRight":
      return [{ kind: "beatJump", direction: 1 }, false];
    case "KeyI":
      return [{ kind: "loopIn" }, false];
    case "KeyO":
      return [{ kind: "loopOut" }, false];
    case "KeyR":
      return [{ kind: "reloopExit" }, false];
    case "Slash":
      return [{ kind: "loopHalve" }, false];
    case "KeyN":
      return [{ kind: "memoryCue", target: "next" }, false];
    case "KeyB":
      return [{ kind: "memoryCue", target: "prev" }, false];
    case "KeyM":
      return [{ kind: "memoryCueSet" }, false];
    case "KeyX":
      return [{ kind: "memoryCueDelete" }, false];
    case "KeyQ":
      return [{ kind: "quantize" }, false];
    case "KeyT":
      return [{ kind: "timeMode" }, false];
    case "F1":
      return [{ kind: "sync" }, false];
    case "F3":
      return [{ kind: "tempoReset" }, false];
    case "F4":
      return [{ kind: "pitchBend", direction: "back" }, true];
    case "F5":
      return [{ kind: "pitchBend", direction: "forward" }, true];
    case "F6":
      return [{ kind: "tempoStep", direction: -1 }, true];
    case "F7":
      return [{ kind: "tempoStep", direction: 1 }, true];
    // Waveform zoom, as in rekordbox's Performance presets.
    case "Equal":
      return [{ kind: "zoom", direction: 1 }, false];
    case "Minus":
      return [{ kind: "zoom", direction: -1 }, false];
    default:
      return null;
  }
}

/** The user's assignments: an EXPORT key (its function) → the key that now does it. */
export type KeyRemap = Record<string, string>;

/**
 * The EXPORT key whose function a pressed key does: the one moved onto it,
 * else itself, unless its own function was moved elsewhere ("" = none).
 */
export function resolveKey(code: string, keys: KeyRemap): string {
  for (const [from, to] of Object.entries(keys)) if (to === code) return from;
  return code in keys ? "" : code;
}

/**
 * `keys` with function `fn` moved to `code`. Whatever did `code` before is
 * left without a key; moving a function back to its own key drops the entry.
 */
export function assignKey(keys: KeyRemap, fn: string, code: string): KeyRemap {
  const next = { ...keys };
  const owner = resolveKey(code, keys);
  if (owner && owner !== fn) next[owner] = "";
  if (code === fn) delete next[fn];
  else next[fn] = code;
  // A function whose own key is free again gets it back.
  for (const [from, to] of Object.entries(next)) if (to === "" && !Object.values(next).includes(from)) delete next[from];
  return next;
}

/** Every remappable function, by its EXPORT key, in the order the Keyboard dialog lists them. */
export const KEY_FUNCTIONS: [string, string][] = [
  ["Space", "Play / pause"],
  ["KeyC", "Cue"],
  ["ArrowLeft", "Beat jump back"],
  ["ArrowRight", "Beat jump forward"],
  ["Digit1", "Hot cue A"],
  ["Digit2", "Hot cue B"],
  ["Digit3", "Hot cue C"],
  ...SPARE_HOT_CUES.map((code): [string, string] => [code, `Hot cue ${code.slice(6)}`]),
  ["KeyI", "Loop in"],
  ["KeyO", "Loop out"],
  ["KeyR", "Reloop / exit"],
  ["Slash", "Halve loop"],
  ...[1, 2, 4, 8, 16, 32].map((b, i): [string, string] => [`Digit${i + 4}`, `${b}-beat loop`]),
  ["KeyM", "Set memory cue"],
  ["KeyX", "Delete memory cue"],
  ["KeyN", "Next memory cue"],
  ["KeyB", "Previous memory cue"],
  ...MEMORY_CUES.map((c, i): [string, string] => [c, `Memory cue ${i + 1}`]),
  ["KeyQ", "Quantize"],
  ["KeyT", "Time mode"],
  ["F1", "Sync"],
  ["F3", "Tempo reset"],
  ["F4", "Pitch bend −"],
  ["F5", "Pitch bend +"],
  ["F6", "Tempo −"],
  ["F7", "Tempo +"],
  ["Equal", "Zoom in (⇧ resets)"],
  ["Minus", "Zoom out"],
];

/** A key code as printed on the key. */
export function keyLabel(code: string): string {
  if (!code || code.startsWith("HotCue")) return "—";
  const named: Record<string, string> = {
    Space: "Space", ArrowLeft: "←", ArrowRight: "→", ArrowUp: "↑", ArrowDown: "↓", Slash: "/", Semicolon: ";",
    Equal: "=", Minus: "-", Comma: ",", Period: ".", Quote: "'", BracketLeft: "[", BracketRight: "]", Backslash: "\\",
    Backquote: "`", Enter: "Return", Tab: "Tab",
  };
  return named[code] ?? code.replace(/^(Key|Digit|Numpad)/, (m) => (m === "Numpad" ? "Num " : ""));
}

/**
 * The deck action for a key, or null. ⌘ with a hot cue's key (Ctrl on other
 * systems; ⇧ for deck B) clears that hot cue; other ⌘/Ctrl/⌥ combinations are left to the
 * app (⌘F etc.). `keys` are the user's own assignments (resolveKey).
 */
export function bindKey(code: string, mods: Modifiers, keys: KeyRemap = {}): KeyBinding | null {
  code = resolveKey(code, keys);
  const command = mods.metaKey !== mods.ctrlKey;
  if (command && !mods.altKey && code in HOT_CUES) {
    return { deck: mods.shiftKey ? 2 : 1, action: { kind: "hotCueDelete", slot: HOT_CUES[code] }, held: false };
  }
  if (mods.metaKey || mods.ctrlKey || mods.altKey) return null;
  const found = action(code);
  if (!found) return null;
  const [act, held] = found;
  // Zoom is shared by both lanes: ⇧= resets instead of picking deck B.
  if (act.kind === "zoom") {
    return { deck: 1, action: mods.shiftKey && act.direction === 1 ? { kind: "zoom", direction: 0 } : act, held };
  }
  return { deck: mods.shiftKey ? 2 : 1, action: act, held };
}

/**
 * Typing in these never triggers deck keys. A focused `<select>` (the beat
 * jump size) isn't one: deck keys take precedence over its keyboard use.
 */
export function isTextEntry(target: EventTarget | null): boolean {
  if (!target || typeof (target as Element).closest !== "function") return false;
  const element = target as HTMLElement;
  if (element.isContentEditable) return true;
  const tag = element.tagName;
  if (tag === "TEXTAREA") return true;
  if (tag !== "INPUT") return false;
  const type = (element as HTMLInputElement).type;
  return !["button", "checkbox", "radio", "range", "submit", "reset", "color"].includes(type);
}
