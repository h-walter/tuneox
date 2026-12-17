// Merge FX: per unit a deck, a preset slot, ON/OFF and the knob; ⚙ edits the
// four slots. See docs/specs/performance-extras.md.

import { useCallback, useEffect, useState } from "react";
import { run } from "../../api";
import { toastError } from "../../decks/toast";
import type { BeatFx } from "../../decks/types";
import { DeckButton, Knob } from "./controls";

type Phase = "idle" | "building" | "waiting" | "releasing";
type BuildSound = { kind: "none" | "riser" | "uplifter" | "siren" } | { kind: "sampler"; slot: number };
type DropSound = { kind: "none" | "impact" } | { kind: "sampler"; slot: number };
type ReleaseFx = "vinyl_brake" | "backspin" | "echo_out";

export interface MergeFxPreset {
  build_fx: BeatFx;
  build_beats: number;
  build_sound: BuildSound;
  release_fx: ReleaseFx;
  release_beats: number;
  drop: DropSound;
}

interface Unit {
  unit: number;
  deck: number;
  slot: number;
  knob: number;
  phase: Phase;
  dropping: boolean;
}

interface Status {
  units: Unit[];
  sample_volume: number;
  slots: { slot: number; name: string; preset: MergeFxPreset; locked: boolean }[];
  factory: { name: string; preset: MergeFxPreset }[];
}

const BUILD_FX: BeatFx[] = ["filter", "echo", "delay", "reverb", "flanger", "phaser", "roll", "trans"];
const BUILD_SOUNDS = ["none", "riser", "uplifter", "siren"] as const;
const RELEASES: [ReleaseFx, string][] = [
  ["echo_out", "ECHO OUT"],
  ["vinyl_brake", "BRAKE"],
  ["backspin", "SPIN"],
];
const BEATS = [0.25, 0.5, 1, 2, 4, 8, 16];

export function MergeFxPanel() {
  const [status, setStatus] = useState<Status | null>(null);
  const [editing, setEditing] = useState<number | null>(null);
  const call = useCallback((name: string, input: object = {}) => run<Status>(name, input).then(setStatus, toastError), []);
  useEffect(() => {
    call("merge_fx_status");
  }, [call]);
  const busy = !!status?.units.some((u) => u.phase !== "idle" || u.dropping);
  useEffect(() => {
    // Follow the release and drop as they play out.
    if (!busy) return;
    const timer = setInterval(() => call("merge_fx_status"), 125);
    return () => clearInterval(timer);
  }, [busy, call]);
  if (!status) return null;
  const set = (input: object) => call("merge_fx_set", input);
  const edit = editing === null ? null : status.slots[editing - 1];
  const editSlot = (input: object) => call("merge_fx_slot_set", { slot: editing, ...input });
  const preset = (change: Partial<MergeFxPreset>) => edit && editSlot({ preset: { ...edit.preset, ...change } });
  return (
    <div className="beat-fx merge-fx">
      <span className="strip-label" title="Merge FX: ON builds (an effect plus a rising sound, driven by the knob), OFF releases and drops">
        MERGE FX
      </span>
      {status.units.map((u) => (
        <span key={u.unit} className="mfx-unit">
          <select value={u.deck} title={`Merge FX ${u.unit}: deck`} disabled={u.phase !== "idle"} onChange={(e) => set({ unit: u.unit, deck: Number(e.target.value) })}>
            <option value={u.unit}>{u.unit}</option>
            <option value={u.unit + 2}>{u.unit + 2}</option>
          </select>
          <select value={u.slot} title={`Merge FX ${u.unit}: preset slot`} onChange={(e) => set({ unit: u.unit, slot: Number(e.target.value) })}>
            {status.slots.map((s) => (
              <option key={s.slot} value={s.slot}>
                {s.slot} {s.name}
              </option>
            ))}
          </select>
          <DeckButton
            className="fx-on"
            active={u.phase !== "idle"}
            title={u.phase === "building" ? "OFF: release and drop (shift-click cancels)" : "ON: start the build on this deck (shift-click cancels)"}
            onClick={(e: React.MouseEvent) =>
              call("merge_fx", { unit: u.unit, action: e.shiftKey ? "cancel" : u.phase === "idle" ? "on" : "off" })
            }
          >
            {u.phase === "idle" ? (u.dropping ? "DROP" : "ON") : u.phase === "building" ? "OFF" : "…"}
          </DeckButton>
          <Knob
            size={22}
            label={`MFX${u.unit}`}
            value={u.knob}
            min={0}
            max={1}
            title={`Merge FX ${u.unit} knob ${Math.round(u.knob * 100)} %`}
            onChange={(v) => set({ unit: u.unit, knob: Math.round(v * 100) / 100 })}
            onReset={() => set({ unit: u.unit, knob: 0 })}
          />
        </span>
      ))}
      <Knob
        size={22}
        label="SMPL"
        value={status.sample_volume}
        min={0}
        max={1}
        title={`Merge FX sound level ${Math.round(status.sample_volume * 100)} %`}
        onChange={(v) => set({ sample_volume: Math.round(v * 100) / 100 })}
      />
      <DeckButton title="Edit the Merge FX slots" active={editing !== null} onClick={() => setEditing(editing === null ? 1 : null)}>
        ⚙
      </DeckButton>
      {edit && (
        <div className="mfx-edit">
          <select value={edit.slot} title="Slot" onChange={(e) => setEditing(Number(e.target.value))}>
            {status.slots.map((s) => (
              <option key={s.slot} value={s.slot}>
                SLOT {s.slot}
              </option>
            ))}
          </select>
          <select value="" title="Take a built-in preset" disabled={edit.locked} onChange={(e) => editSlot({ factory: e.target.value })}>
            <option value="">{edit.name}</option>
            {status.factory.map((f) => (
              <option key={f.name} value={f.name}>
                {f.name}
              </option>
            ))}
          </select>
          <label title="Build effect and its beats">
            BUILD
            <select value={edit.preset.build_fx} disabled={edit.locked} onChange={(e) => preset({ build_fx: e.target.value as BeatFx })}>
              {BUILD_FX.map((f) => (
                <option key={f} value={f}>
                  {f.toUpperCase()}
                </option>
              ))}
            </select>
            <select value={edit.preset.build_beats} disabled={edit.locked} onChange={(e) => preset({ build_beats: Number(e.target.value) })}>
              {BEATS.map((b) => (
                <option key={b} value={b}>
                  {b}
                </option>
              ))}
            </select>
          </label>
          <label title="The rising sound (a sampler slot if one's chosen)">
            SOUND
            <select
              value={edit.preset.build_sound.kind === "sampler" ? `s${edit.preset.build_sound.slot}` : edit.preset.build_sound.kind}
              disabled={edit.locked}
              onChange={(e) => preset({ build_sound: sound(e.target.value) as BuildSound })}
            >
              {BUILD_SOUNDS.map((s) => (
                <option key={s} value={s}>
                  {s.toUpperCase()}
                </option>
              ))}
              <SamplerOptions />
            </select>
          </label>
          <label title="Release FX and its beats; the deck stops at its end">
            RELEASE
            <select value={edit.preset.release_fx} disabled={edit.locked} onChange={(e) => preset({ release_fx: e.target.value as ReleaseFx })}>
              {RELEASES.map(([v, l]) => (
                <option key={v} value={v}>
                  {l}
                </option>
              ))}
            </select>
            <select value={edit.preset.release_beats} disabled={edit.locked} onChange={(e) => preset({ release_beats: Number(e.target.value) })}>
              {BEATS.map((b) => (
                <option key={b} value={b}>
                  {b}
                </option>
              ))}
            </select>
          </label>
          <label title="The one-shot after the release">
            DROP
            <select
              value={edit.preset.drop.kind === "sampler" ? `s${edit.preset.drop.slot}` : edit.preset.drop.kind}
              disabled={edit.locked}
              onChange={(e) => preset({ drop: sound(e.target.value) as DropSound })}
            >
              <option value="none">NONE</option>
              <option value="impact">IMPACT</option>
              <SamplerOptions />
            </select>
          </label>
          <DeckButton active={edit.locked} title="Lock this slot against changes" onClick={() => editSlot({ locked: !edit.locked })}>
            LOCK
          </DeckButton>
          <DeckButton title="Back to this slot's original preset" disabled={edit.locked} onClick={() => editSlot({ reset: true })}>
            RESET
          </DeckButton>
        </div>
      )}
    </div>
  );
}

/** "s3" is sampler slot 3; anything else is a sound's kind. */
function sound(value: string) {
  return value.startsWith("s") && value !== "siren" ? { kind: "sampler", slot: Number(value.slice(1)) } : { kind: value };
}

function SamplerOptions() {
  return (
    <>
      {Array.from({ length: 16 }, (_, i) => (
        <option key={i} value={`s${i + 1}`}>
          SAMPLER {i + 1}
        </option>
      ))}
    </>
  );
}
