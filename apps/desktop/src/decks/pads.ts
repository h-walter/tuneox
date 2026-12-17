// Performance pads: the pad actions the core's pad_modes returns, their
// labels, and the choices the pad editor offers for each kind.

export type KeyAction = "up" | "down" | "sync" | "reset";
export type Stem = "vocals" | "drums" | "bass" | "other";
export type TransportAction = "play_pause" | "cue" | "slip" | "reverse" | "tempo_reset";

export type PadAction =
  | { type: "empty" }
  | { type: "hot_cue"; slot: number; key?: number | null }
  | { type: "pad_fx"; bank: number; pad: number }
  | { type: "beat_jump"; beats: number }
  | { type: "beat_loop"; beats: number }
  | { type: "roll"; beats: number }
  | { type: "sampler"; slot: number }
  | { type: "key_shift"; semitones: number }
  | { type: "key"; action: KeyAction }
  | { type: "sequence_call"; pattern: number }
  | { type: "slice"; slice: number }
  | { type: "stem"; stem: Stem; solo?: boolean }
  | { type: "transport"; action: TransportAction };

export type PadType = PadAction["type"];

export interface PadMode {
  id: string;
  name: string;
  builtin: boolean;
  pads: PadAction[];
}

export type PadFxDef =
  | { group: "beat"; fx: string; beats: number; level: number; hold?: boolean }
  | { group: "color"; fx: string; knob: number; hold?: boolean };

const letter = (slot: number) => String.fromCharCode(64 + slot);

/** 0.25 → "1/4", 0.75 → "3/4", 2 → "2". */
export function beats(b: number): string {
  const a = Math.abs(b);
  if (a >= 1) return String(a);
  if (a === 0.75) return "3/4";
  return `1/${Math.round(1 / a)}`;
}

const signed = (n: number) => (n > 0 ? `+${n}` : String(n));
const KEY: Record<KeyAction, string> = { up: "KEY +", down: "KEY −", sync: "SYNC", reset: "RESET" };
const TRANSPORT: Record<TransportAction, string> = {
  play_pause: "PLAY", cue: "CUE", slip: "SLIP", reverse: "REV", tempo_reset: "TEMPO 0",
};

/** A pad's face. KEYBOARD's pads (slot 0) show only their key. */
export function padLabel(a: PadAction, fx?: PadFxDef): string {
  switch (a.type) {
    case "empty":
      return "";
    case "hot_cue":
      return a.slot === 0 ? signed(a.key ?? 0) : a.key != null ? `${letter(a.slot)} ${signed(a.key)}` : letter(a.slot);
    case "pad_fx":
      if (!fx) return `FX ${a.pad}`;
      return fx.group === "beat" ? `${fx.fx.toUpperCase()} ${beats(fx.beats)}` : `${fx.fx.replace("_", " ").toUpperCase()} ${signed(Math.round(fx.knob * 10) / 10)}`;
    case "beat_jump":
      return `${a.beats < 0 ? "◀" : "▶"} ${beats(a.beats)}`;
    case "beat_loop":
      return `⟲ ${beats(a.beats)}`;
    case "roll":
      return `ROLL ${beats(a.beats)}`;
    case "sampler":
      return `SMP ${a.slot}`;
    case "key_shift":
      return `KEY ${signed(a.semitones)}`;
    case "key":
      return KEY[a.action];
    case "sequence_call":
      return `SEQ ${a.pattern}`;
    case "slice":
      return `SLICE ${a.slice}`;
    case "stem":
      return `${a.stem.toUpperCase()}${a.solo ? " SOLO" : ""}`;
    case "transport":
      return TRANSPORT[a.action];
  }
}

const range = (from: number, to: number) => Array.from({ length: to - from + 1 }, (_, i) => from + i);
const LOOPS = range(-6, 9).map((p) => 2 ** p);
const JUMPS = range(-3, 7).map((p) => 2 ** p);

export const PAD_TYPES: [PadType, string][] = [
  ["empty", "EMPTY"],
  ["hot_cue", "HOT CUE"],
  ["pad_fx", "PAD FX"],
  ["beat_jump", "BEAT JUMP"],
  ["beat_loop", "BEAT LOOP"],
  ["roll", "ROLL"],
  ["sampler", "SAMPLER"],
  ["key_shift", "KEY SHIFT"],
  ["key", "KEY"],
  ["sequence_call", "SEQ. CALL"],
  ["slice", "SLICER"],
  ["stem", "STEMS"],
  ["transport", "TRANSPORT"],
];

/** What a pad of `type` can be set to in the editor. */
export function choices(type: PadType): PadAction[] {
  switch (type) {
    case "empty":
      return [{ type }];
    case "hot_cue":
      return range(1, 16).map((slot) => ({ type, slot }));
    case "pad_fx":
      return [1, 2].flatMap((bank) => range(1, 16).map((pad) => ({ type, bank, pad })));
    case "beat_jump":
      return JUMPS.flatMap((b) => [{ type, beats: -b }, { type, beats: b }]);
    case "beat_loop":
    case "roll":
      return LOOPS.map((b) => ({ type, beats: b }));
    case "sampler":
      return range(1, 16).map((slot) => ({ type, slot }));
    case "key_shift":
      return range(-12, 12).map((semitones) => ({ type, semitones }));
    case "key":
      return (["up", "down", "sync", "reset"] as KeyAction[]).map((action) => ({ type, action }));
    case "sequence_call":
      return range(1, 8).map((pattern) => ({ type, pattern }));
    case "slice":
      return range(1, 8).map((slice) => ({ type, slice }));
    case "stem":
      return [false, true].flatMap((solo) => (["vocals", "drums", "bass", "other"] as Stem[]).map((stem) => ({ type, stem, solo })));
    case "transport":
      return (Object.keys(TRANSPORT) as TransportAction[]).map((action) => ({ type, action }));
  }
}

/** The editor's label for a choice: pad FX say which bank. */
export function choiceLabel(a: PadAction): string {
  return a.type === "pad_fx" ? `BANK ${a.bank} · ${a.pad}` : padLabel(a) || "—";
}
