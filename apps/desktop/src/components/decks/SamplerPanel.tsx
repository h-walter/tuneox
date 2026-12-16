// The sampler: 16 pads in two banks of 8. Drop a track on a pad to load it,
// click to play (again from the top; a playing loop stops). The row below
// sets the selected pad's mode, gain, sync, quantize and key lock, and the
// sampler volume (RB loads rekordbox's pads); the
// sequencer row records pad hits into a pattern that loops on the master beat.

import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { run } from "../../api";
import { toastError } from "../../decks/toast";
import { automixStore, type AutomixState } from "../../decks/automix";
import { samplerStore, slotName } from "../../decks/sampler";
import { DeckButton, Knob } from "./controls";
import { askName } from "./Overlays";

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
      <select
        value={state.transition}
        title="Where each transition starts (Outro and Cue out fall back to the end when a track has none)"
        onChange={(e) => automixStore.set({ transition: e.target.value as AutomixState["transition"] })}
      >
        <option value="end">END</option>
        <option value="outro">OUTRO</option>
        <option value="cue_out">CUE OUT</option>
      </select>
      <DeckButton active={state.sync} title="Beat-sync each track to the one before" onClick={() => automixStore.set({ sync: !state.sync })}>
        SYNC
      </DeckButton>
      <DeckButton
        active={state.tempo_return}
        title="After a synced transition, ease each track back to its own tempo over 16 s"
        onClick={() => automixStore.set({ tempo_return: !state.tempo_return })}
      >
        BPM ↩
      </DeckButton>
      <DeckButton
        active={state.skip_silence}
        title="Start each track at its first sound and fade before its last, skipping silence at the ends"
        onClick={() => automixStore.set({ skip_silence: !state.skip_silence })}
      >
        SKIP SILENCE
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
        <DeckButton title="Load rekordbox's sampler pads (its first bank) into pads 1–16" onClick={samplerStore.importRekordbox}>
          RB
        </DeckButton>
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
              {s ? <span>{slotName(s)}</span> : n}
            </button>
          );
        })}
      </div>
      <SequencerStrip selected={selected} />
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
          <DeckButton
            active={chosen.quantize}
            title="Quantize: the pad starts on the master deck's next beat (at the quantize value)"
            onClick={() => samplerStore.set({ slot: selected, quantize: !chosen.quantize })}
          >
            Q
          </DeckButton>
          <DeckButton
            active={chosen.key_lock}
            title="Key lock: keep the pad's pitch when sync changes its tempo"
            onClick={() => samplerStore.set({ slot: selected, key_lock: !chosen.key_lock })}
          >
            KEY
          </DeckButton>
          <DeckButton title="Empty this pad" onClick={() => samplerStore.load(selected, null)}>
            ✕
          </DeckButton>
        </div>
      )}
    </div>
  );
}

interface SequencerState {
  recording: boolean;
  playing: boolean;
  bars: number;
  quantize_beats: number;
  beat: number;
  muted: number[];
  steps: { slot: number; beat: number }[];
}

interface SavedPattern {
  id: number;
  name: string;
}

const QUANTIZE: [number, string][] = [
  [0, "OFF"],
  [0.125, "1/32"],
  [0.25, "1/16"],
  [0.5, "1/8"],
  [1, "1/4"],
];

/** The sampler sequencer: REC, play, length, quantize, the selected pad's
 * mute and erase, the pattern's hits, and saved patterns. */
function SequencerStrip({ selected }: { selected: number }) {
  const [state, setState] = useState<SequencerState | null>(null);
  const [saved, setSaved] = useState<SavedPattern[]>([]);
  const call = useCallback((name: string, input: object = {}) => run<SequencerState>(name, input).then(setState, toastError), []);
  const list = useCallback(() => run<{ patterns: SavedPattern[] }>("sequencer_list").then((l) => setSaved(l.patterns), toastError), []);
  useEffect(() => {
    call("sequencer_status");
    list();
  }, [call, list]);
  const playing = !!state?.playing;
  useEffect(() => {
    // Follow the position (and recorded hits) while it runs.
    if (!playing) return;
    const timer = setInterval(() => call("sequencer_status"), 125);
    return () => clearInterval(timer);
  }, [playing, call]);
  if (!state) return null;
  const set = (input: object) => call("sequencer_set", input);
  const cells = state.bars * 16;
  const hit = new Set(state.steps.map((s) => Math.floor(s.beat * 4)));
  const mine = new Set(state.steps.filter((s) => s.slot === selected).map((s) => Math.floor(s.beat * 4)));
  const now = Math.floor(state.beat * 4);
  const muted = state.muted.includes(selected);
  const save = async () => {
    const name = await askName({ title: "Save the sequence", initial: "Pattern", confirmLabel: "Save" });
    if (name) run("sequencer_save", { name }).then(list, toastError);
  };
  return (
    <div className="sequencer">
      <div className="sampler-slot">
        <span className={`strip-label${state.playing ? " on" : ""}`}>SEQ</span>
        <DeckButton active={state.recording} title="Record pad presses into the pattern (on the master deck's beat)" onClick={() => set({ record: !state.recording })}>
          REC
        </DeckButton>
        <DeckButton active={state.playing} title={state.playing ? "Stop the sequence" : "Play the sequence"} onClick={() => set({ play: !state.playing })}>
          {state.playing ? "■" : "▶"}
        </DeckButton>
        <select value={state.bars} title="Pattern length" onChange={(e) => set({ bars: Number(e.target.value) })}>
          {[1, 2, 4].map((b) => (
            <option key={b} value={b}>
              {b} BAR
            </option>
          ))}
        </select>
        <select value={state.quantize_beats} title="Quantize recorded hits" onChange={(e) => set({ quantize_beats: Number(e.target.value) })}>
          {QUANTIZE.map(([q, name]) => (
            <option key={q} value={q}>
              Q {name}
            </option>
          ))}
        </select>
        <DeckButton active={muted} title={`Mute pad ${selected}'s hits`} onClick={() => set({ mute: { slot: selected, muted: !muted } })}>
          MUTE
        </DeckButton>
        <DeckButton title={`Erase pad ${selected}'s hits (shift-click: all)`} onClick={(e) => set(e.shiftKey ? { erase_all: true } : { erase: selected })}>
          ERASE
        </DeckButton>
      </div>
      <div className="sequencer-steps" style={{ gridTemplateColumns: `repeat(${cells}, 1fr)` }} title={`${state.steps.length} hits`}>
        {Array.from({ length: cells }, (_, i) => (
          <span key={i} className={`${i % 4 === 0 ? "beat" : ""}${hit.has(i) ? " hit" : ""}${mine.has(i) ? " mine" : ""}${state.playing && i === now ? " now" : ""}`} />
        ))}
      </div>
      <div className="sampler-slot">
        <select
          value=""
          title="Load a saved sequence"
          onChange={(e) => {
            if (e.target.value) call("sequencer_load", { id: Number(e.target.value) }).then(() => samplerStore.refresh());
          }}
        >
          <option value="">LOAD…</option>
          {saved.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
        </select>
        <DeckButton title="Save the sequence" onClick={save}>
          SAVE
        </DeckButton>
        {saved.length > 0 && (
          <select
            value=""
            title="Delete a saved sequence"
            onChange={(e) => {
              if (e.target.value) run<{ patterns: SavedPattern[] }>("sequencer_delete", { id: Number(e.target.value) }).then((l) => setSaved(l.patterns), toastError);
            }}
          >
            <option value="">DELETE…</option>
            {saved.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
        )}
      </div>
    </div>
  );
}
