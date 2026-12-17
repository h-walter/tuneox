// GROOVE: a deck's GROOVE CIRCUIT. Eight drum loop slots (banks A/B) that
// play on the deck's bars; SINGLE swaps the track's drums for one, MULTI
// layers them. Drop a track on a slot, or CAPTURE beats from the deck.
// See docs/specs/performance-extras.md Part 3.

import { useCallback, useEffect, useState } from "react";
import { run } from "../../api";
import { useDeck } from "../../decks/hooks";
import { toastError } from "../../decks/toast";
import type { DeckId } from "../../decks/types";
import { DeckButton, HoldButton, Knob } from "./controls";
import { askName } from "./Overlays";

interface Slot {
  loaded: boolean;
  playing: boolean;
  gain: number;
  beats: number;
}
interface Groove {
  mode: "single" | "multi";
  gain: number;
  roll: number | null;
  slots: Slot[];
  sources: ({ label: string } | null)[];
}

const ROLLS = [1 / 8, 1 / 4, 1 / 2, 1];
const FX = ["echo", "filter", "trans", "flanger"];

export function GroovePanel({ deck }: { deck: DeckId }) {
  const { state } = useDeck(deck);
  const [g, setG] = useState<Groove | null>(null);
  const [bank, setBank] = useState(0);
  const [capture, setCapture] = useState<number | null>(null);
  const [presets, setPresets] = useState<string[]>([]);
  const call = useCallback((name: string, input: object = {}) => run<Groove>(name, { deck, ...input }).then(setG, toastError), [deck]);
  const loadPresets = useCallback(() => run<{ presets: { name: string }[] }>("drum_preset_list").then((r) => setPresets(r.presets.map((p) => p.name)), toastError), []);
  useEffect(() => {
    loadPresets();
    // Slots stop on their own (deck paused, reversed) and load from drops.
    call("drum_status");
    const timer = setInterval(() => call("drum_status"), 300);
    return () => clearInterval(timer);
  }, [call, loadPresets]);
  if (!g) return null;
  const hasStems = !!state.stems;
  const click = (n: number) => {
    const s = g.slots[n - 1];
    if (capture !== null) {
      call("drum_capture", { slot: n, beats: capture, source: hasStems ? "drums" : "mix" });
      setCapture(null);
    } else if (s.loaded) call("drum_swap", { slot: n, action: s.playing ? "stop" : "play" });
  };
  return (
    <div className="groove-panel">
      <div className="pads-bar">
        <DeckButton active={bank === 0} onClick={() => setBank(0)}>A</DeckButton>
        <DeckButton active={bank === 1} onClick={() => setBank(1)}>B</DeckButton>
        <select value={g.mode} title="SINGLE: one loop replaces the track's drums. MULTI: loops add." onChange={(e) => call("drum_set", { mode: e.target.value })}>
          <option value="single">SINGLE</option>
          <option value="multi">MULTI</option>
        </select>
        <Knob value={g.gain} min={0} max={1} size={22} label="GAIN" title={`Drum swap gain ${Math.round(g.gain * 100)} %`} onChange={(v) => call("drum_set", { gain: v })} onReset={() => call("drum_set", { gain: 1 })} />
        <select
          value={capture ?? ""}
          title={hasStems ? "Capture the deck's drums into a slot: pick a length, then a slot" : "Capture the deck's mix into a slot (separate stems to capture only the drums)"}
          onChange={(e) => setCapture(e.target.value ? Number(e.target.value) : null)}
        >
          <option value="">CAPTURE…</option>
          {[4, 8, 16, 32].map((b) => (
            <option key={b} value={b}>{b} BEATS</option>
          ))}
        </select>
      </div>
      <div className="groove-slots">
        {[1, 2, 3, 4].map((i) => {
          const n = bank * 4 + i;
          const s = g.slots[n - 1];
          const label = g.sources[n - 1]?.label;
          return (
            <div key={n} className="groove-slot">
              <button
                className={`pad${s.loaded ? " loaded" : ""}${s.playing ? " playing" : ""}${capture !== null ? " selected" : ""}`}
                data-track-drop="drum"
                data-deck={deck}
                data-slot={n}
                title={capture !== null ? `Capture ${capture} beats into ${"AB"[bank]}${i}` : label ? `${"AB"[bank]}${i}: ${label} · ${s.beats} beats` : `${"AB"[bank]}${i}: drop a track here`}
                onClick={() => click(n)}
              >
                <span>{label ?? `${"AB"[bank]}${i}`}</span>
              </button>
              {s.loaded && (
                <div className="groove-slot-controls">
                  <input type="range" min={0} max={1} step={0.05} value={s.gain} title={`Gain ${Math.round(s.gain * 100)} %`} onChange={(e) => call("drum_set", { slot: n, slot_gain: Number(e.target.value) })} />
                  <button className="groove-unload" title="Empty the slot" disabled={s.playing} onClick={() => call("drum_slot_load", { slot: n })}>
                    ×
                  </button>
                </div>
              )}
            </div>
          );
        })}
      </div>
      <div className="pads-bar">
        <span>ROLL</span>
        {ROLLS.map((b) => (
          <HoldButton key={b} active={g.roll === b} title={`Drum roll: ${b} beat while held`} onPress={() => call("drum_fx", { kind: "roll", beats: b, action: "press" })} onRelease={() => call("drum_fx", { kind: "roll", beats: b, action: "release" })}>
            {b < 1 ? `1/${1 / b}` : "1"}
          </HoldButton>
        ))}
        <span>FX</span>
        {FX.map((fx) => (
          <HoldButton key={fx} title={`${fx} on the drum loops while held`} onPress={() => call("drum_fx", { kind: "fx", fx, beats: 0.5, action: "press" })} onRelease={() => call("drum_fx", { kind: "fx", fx, beats: 0.5, action: "release" })}>
            {fx.toUpperCase()}
          </HoldButton>
        ))}
      </div>
      <div className="pads-bar">
        <select value="" title="Load a preset into this deck's slots" onChange={(e) => e.target.value && call("drum_preset_load", { name: e.target.value })}>
          <option value="">PRESETS…</option>
          {presets.map((p) => (
            <option key={p} value={p}>{p}</option>
          ))}
        </select>
        <DeckButton
          title="Save this deck's slots as a preset"
          onClick={() => {
            askName({ title: "Save drum preset", initial: "", confirmLabel: "Save" }).then(
              (name) => {
                if (name) run("drum_preset_save", { deck, name }).then(loadPresets, toastError);
              },
            );
          }}
        >
          SAVE
        </DeckButton>
      </div>
    </div>
  );
}
