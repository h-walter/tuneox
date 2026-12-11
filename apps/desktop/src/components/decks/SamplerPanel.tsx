// The sampler: 16 pads in two banks of 8. Drop a track on a pad to load it,
// click to play (again from the top; a playing loop stops). The row below
// sets the selected pad's mode, gain and sync, and the sampler volume.

import { useEffect, useState, useSyncExternalStore } from "react";
import { automixStore } from "../../decks/automix";
import { samplerStore, slotName } from "../../decks/sampler";
import { DeckButton, Knob } from "./controls";

const FADES = [0, 2, 4, 8, 16, 32];

/** Automix: on while a playlist plays through; stop, fade length and sync. */
export function AutomixStrip() {
  const state = useSyncExternalStore(automixStore.subscribe, automixStore.get);
  useEffect(() => {
    automixStore.refresh();
  }, []);
  useEffect(() => {
    if (!state.on && !state.link) return;
    const timer = setInterval(automixStore.refresh, 1000);
    return () => clearInterval(timer);
  }, [state.on, state.link]);
  return (
    <div className="automix" title="Automix: right-click a playlist and choose Automix">
      <span className={`strip-label${state.on ? " on" : ""}`}>
        AUTOMIX{state.on ? ` ▶ ${state.deck}${state.fading ? " ⇄" : ""} · ${state.queued.length} to go` : ""}
      </span>
      <select
        value={state.fade_secs}
        title="Automix crossfade length"
        onChange={(e) => automixStore.set({ fade_secs: Number(e.target.value) })}
      >
        {FADES.map((s) => (
          <option key={s} value={s}>
            {s === 0 ? "CUT" : `${s} s`}
          </option>
        ))}
      </select>
      <DeckButton active={state.sync} title="Beat-sync each track to the one before" onClick={() => automixStore.set({ sync: !state.sync })}>
        SYNC
      </DeckButton>
      <DeckButton
        active={!!state.link}
        title={
          state.link
            ? `MIX POINT LINK armed: deck ${state.link.to_deck} comes in when deck ${state.link.from_deck} reaches its mix-out point (click to cancel)`
            : "MIX POINT LINK: the other deck comes in from where it's cued when this one reaches its next memory cue"
        }
        onClick={automixStore.link}
      >
        LINK
      </DeckButton>
      {state.on && (
        <DeckButton title="Stop automix (the decks keep playing)" onClick={automixStore.stop}>
          STOP
        </DeckButton>
      )}
    </div>
  );
}

export function SamplerPanel() {
  const state = useSyncExternalStore(samplerStore.subscribe, samplerStore.get);
  const [bank, setBank] = useState(0);
  const [selected, setSelected] = useState(1);
  useEffect(() => {
    samplerStore.refresh();
  }, []);
  const playing = state.slots.some((s) => s.playing);
  useEffect(() => {
    // One-shots end on their own: follow them while anything plays.
    if (!playing) return;
    const timer = setInterval(samplerStore.refresh, 250);
    return () => clearInterval(timer);
  }, [playing]);
  const slot = (n: number) => state.slots.find((s) => s.slot === n);
  const chosen = slot(selected);
  return (
    <div className="sampler">
      <div className="sampler-head">
        <span className="strip-label">SAMPLER</span>
        {["A", "B"].map((name, i) => (
          <DeckButton key={name} active={bank === i} title={`Bank ${name}: pads ${i * 8 + 1}–${i * 8 + 8}`} onClick={() => setBank(i)}>
            {name}
          </DeckButton>
        ))}
        <Knob
          size={20}
          label="VOL"
          value={state.volume}
          min={0}
          max={1}
          title={`Sampler volume ${Math.round(state.volume * 100)} %`}
          onChange={(v) => samplerStore.set({ volume: Math.round(v * 100) / 100 })}
        />
      </div>
      <div className="sampler-pads">
        {Array.from({ length: 8 }, (_, i) => bank * 8 + i + 1).map((n) => {
          const s = slot(n);
          return (
            <button
              key={n}
              className={`pad${s ? " loaded" : ""}${s?.playing ? " playing" : ""}${n === selected ? " selected" : ""}`}
              data-track-drop="sampler"
              data-slot={n}
              title={s ? `${n}: ${slotName(s)}${s.bpm ? ` · ${s.bpm.toFixed(1)} BPM` : ""}` : `Pad ${n}: drop a track here`}
              onClick={() => {
                setSelected(n);
                if (s) samplerStore.play(n, !(s.playing && s.mode === "loop"));
              }}
            >
              {s ? slotName(s).slice(0, 10) : n}
            </button>
          );
        })}
      </div>
      {chosen && (
        <div className="sampler-slot">
          <span className="slot-name">{selected}</span>
          <select
            value={chosen.mode}
            title="Sampler pad mode"
            onChange={(e) => samplerStore.set({ slot: selected, mode: e.target.value as "one_shot" | "loop" })}
          >
            <option value="one_shot">ONE SHOT</option>
            <option value="loop">LOOP</option>
          </select>
          <Knob
            size={20}
            label="GAIN"
            value={chosen.gain}
            min={0}
            max={1}
            title={`Pad gain ${Math.round(chosen.gain * 100)} %`}
            onChange={(v) => samplerStore.set({ slot: selected, gain: Math.round(v * 100) / 100 })}
          />
          <DeckButton
            active={chosen.sync}
            title={chosen.bpm ? "Sync the pad to the master tempo" : "Sync needs the track's BPM"}
            onClick={() => samplerStore.set({ slot: selected, sync: !chosen.sync })}
          >
            SYNC
          </DeckButton>
          <DeckButton title="Empty this pad" onClick={() => samplerStore.load(selected, null)}>
            ✕
          </DeckButton>
        </div>
      )}
    </div>
  );
}
