// PADS: a deck's 16 performance pads in a chosen mode, pressed with the mouse
// (held pads stay held). EDIT changes a user mode's pads, or a PAD FX bank.
// See docs/specs/performance-extras.md.

import { useCallback, useEffect, useMemo, useState } from "react";
import { run } from "../../api";
import { hotCues } from "../../decks/cues";
import { useDeck, useMixer } from "../../decks/hooks";
import { choiceLabel, choices, padLabel, PAD_TYPES, type PadAction, type PadFxDef, type PadMode, type PadType } from "../../decks/pads";
import { toastError } from "../../decks/toast";
import type { DeckId } from "../../decks/types";
import { DeckButton, HoldButton } from "./controls";

const BEAT_FX = ["echo", "delay", "reverb", "flanger", "phaser", "filter", "roll", "trans"];
const COLOR_FX = ["filter", "space", "dub_echo", "noise", "crush"];
const FX_BEATS = [1 / 16, 1 / 8, 1 / 4, 1 / 2, 3 / 4, 1, 2, 4, 8, 16];
const SLICER_BEATS = [2, 4, 8, 16, 32, 64];

export function PadsPanel({ deck }: { deck: DeckId }) {
  const { state } = useDeck(deck);
  const mixer = useMixer();
  const hot = useMemo(() => hotCues(state), [state]);
  const [modes, setModes] = useState<PadMode[]>([]);
  const [modeId, setModeId] = useState("hot_cue");
  const [banks, setBanks] = useState<PadFxDef[][]>([[], []]);
  const [keyboardCue, setKeyboardCue] = useState(1);
  const [slicerBeats, setSlicerBeats] = useState(8);
  const [editing, setEditing] = useState(false);
  const [selected, setSelected] = useState(0);
  const loadModes = useCallback(() => run<{ modes: PadMode[] }>("pad_modes").then((r) => setModes(r.modes), toastError), []);
  const loadBanks = useCallback(() => run<{ banks: PadFxDef[][] }>("pad_fx_bank", { deck }).then((r) => setBanks(r.banks), toastError), [deck]);
  useEffect(() => {
    loadModes();
    loadBanks();
  }, [loadModes, loadBanks]);
  const mode = modes.find((m) => m.id === modeId);
  if (!mode) return null;
  const fxBank = modeId === "pad_fx1" ? 0 : modeId === "pad_fx2" ? 1 : null;
  const editable = !mode.builtin || fxBank !== null;
  const press = (pad: number, action: "press" | "release") =>
    run("pad_press", { deck, mode: modeId, pad: pad + 1, action, keyboard_cue: keyboardCue, slicer_beats: slicerBeats }).catch(toastError);
  const setPad = (action: PadAction) =>
    run<PadMode>("pad_mode_set", { id: modeId, pad: selected + 1, action }).then(loadModes, toastError);
  const setFx = (fx: PadFxDef) =>
    run<{ banks: PadFxDef[][] }>("pad_fx_set", { deck, bank: (fxBank ?? 0) + 1, pad: selected + 1, fx }).then((r) => setBanks(r.banks), toastError);
  const fxOf = (a: PadAction) => (a.type === "pad_fx" ? banks[a.bank - 1]?.[a.pad - 1] : undefined);
  // A PAD FX pad is lit while its effect runs, so a HOLD pad shows it's latched.
  const channel = mixer.channels[deck - 1];
  const fxOn = (f?: PadFxDef) =>
    !!f && (f.group === "beat" ? !!channel?.deck_fx?.on && channel.deck_fx.fx === f.fx : channel?.color !== 0 && channel?.color_fx === f.fx);
  const color = (a: PadAction) => (a.type === "hot_cue" && a.slot > 0 ? hot[a.slot - 1]?.color : undefined);
  const action = mode.pads[selected];
  const fx = fxBank !== null ? banks[fxBank][selected] : undefined;
  return (
    <div className="pads-panel">
      <div className="pads-bar">
        <select value={modeId} title="Pad mode" onChange={(e) => (setModeId(e.target.value), setEditing(false))}>
          {modes.map((m) => (
            <option key={m.id} value={m.id}>
              {m.name}
            </option>
          ))}
        </select>
        {modeId === "keyboard" && (
          <select value={keyboardCue} title="The hot cue the keyboard plays" onChange={(e) => setKeyboardCue(Number(e.target.value))}>
            {hot.map((_, i) => (
              <option key={i} value={i + 1}>
                CUE {String.fromCharCode(65 + i)}
              </option>
            ))}
          </select>
        )}
        {modeId === "slicer" && (
          <select value={slicerBeats} title="Slicer length in beats (8 slices)" onChange={(e) => setSlicerBeats(Number(e.target.value))}>
            {SLICER_BEATS.map((b) => (
              <option key={b} value={b}>
                {b} BEATS
              </option>
            ))}
          </select>
        )}
        {editable && (
          <DeckButton active={editing} title={editing ? "Done: pads play again" : "Edit: click a pad to change it"} onClick={() => setEditing(!editing)}>
            EDIT
          </DeckButton>
        )}
      </div>
      <div className="pads-grid">
        {mode.pads.map((a, i) => {
          const label = padLabel(a, fxOf(a));
          const c = color(a);
          return editing ? (
            <DeckButton key={i} className="pad" active={i === selected} title={`Pad ${i + 1}`} onClick={() => setSelected(i)}>
              {label || "·"}
            </DeckButton>
          ) : (
            <HoldButton
              key={i}
              className="pad"
              disabled={a.type === "empty"}
              active={fxOn(fxOf(a))}
              title={label ? `Pad ${i + 1}: ${label}` : `Pad ${i + 1}: empty`}
              style={c ? { borderColor: c, color: c } : undefined}
              onPress={() => press(i, "press")}
              onRelease={() => press(i, "release")}
            >
              {label}
            </HoldButton>
          );
        })}
      </div>
      {editing && !mode.builtin && (
        <div className="pads-edit">
          <input
            key={mode.id}
            defaultValue={mode.name}
            title="Mode name"
            onBlur={(e) => e.target.value !== mode.name && run("pad_mode_set", { id: modeId, name: e.target.value }).then(loadModes, toastError)}
          />
          <select value="" title="Fill all 16 pads from a mode" onChange={(e) => run("pad_mode_set", { id: modeId, template: e.target.value }).then(loadModes, toastError)}>
            <option value="">FROM…</option>
            {modes.filter((m) => m.builtin).map((m) => (
              <option key={m.id} value={m.id}>
                {m.name}
              </option>
            ))}
          </select>
          <span>PAD {selected + 1}</span>
          <select value={action.type} title="What the pad does" onChange={(e) => setPad(choices(e.target.value as PadType)[0])}>
            {PAD_TYPES.map(([t, l]) => (
              <option key={t} value={t}>
                {l}
              </option>
            ))}
          </select>
          {choices(action.type).length > 1 && (
            <select
              value={choices(action.type).findIndex((c) => choiceLabel(c) === choiceLabel(action))}
              title="Its setting"
              onChange={(e) => setPad(choices(action.type)[Number(e.target.value)])}
            >
              <option value={-1}>—</option>
              {choices(action.type).map((c, i) => (
                <option key={i} value={i}>
                  {choiceLabel(c)}
                </option>
              ))}
            </select>
          )}
        </div>
      )}
      {editing && fx && (
        <div className="pads-edit">
          <span>PAD {selected + 1}</span>
          <select
            value={fx.group}
            title="Beat FX on the deck, or the channel's Colour FX"
            onChange={(e) => setFx(e.target.value === "beat" ? { group: "beat", fx: "echo", beats: 1, level: 0.6 } : { group: "color", fx: "filter", knob: 0.5 })}
          >
            <option value="beat">BEAT FX</option>
            <option value="color">COLOR FX</option>
          </select>
          <select value={fx.fx} title="Effect" onChange={(e) => setFx({ ...fx, fx: e.target.value })}>
            {(fx.group === "beat" ? BEAT_FX : COLOR_FX).map((f) => (
              <option key={f} value={f}>
                {f.replace("_", " ").toUpperCase()}
              </option>
            ))}
          </select>
          {fx.group === "beat" ? (
            <>
              <select value={fx.beats} title="Beats" onChange={(e) => setFx({ ...fx, beats: Number(e.target.value) })}>
                {FX_BEATS.map((b) => (
                  <option key={b} value={b}>
                    {padLabel({ type: "roll", beats: b }).replace("ROLL ", "")}
                  </option>
                ))}
              </select>
              <input type="range" min={0} max={1} step={0.05} value={fx.level} title={`Level ${Math.round(fx.level * 100)} %`} onChange={(e) => setFx({ ...fx, level: Number(e.target.value) })} />
            </>
          ) : (
            <input type="range" min={-1} max={1} step={0.1} value={fx.knob} title={`Knob ${fx.knob}`} onChange={(e) => setFx({ ...fx, knob: Number(e.target.value) })} />
          )}
          <DeckButton active={!!fx.hold} title="Hold: press on, press again off" onClick={() => setFx({ ...fx, hold: !fx.hold })}>
            HOLD
          </DeckButton>
          <DeckButton title="Put this bank back to the defaults" onClick={() => run<{ banks: PadFxDef[][] }>("pad_fx_set", { deck, bank: (fxBank ?? 0) + 1, reset: true }).then((r) => setBanks(r.banks), toastError)}>
            RESET
          </DeckButton>
        </div>
      )}
    </div>
  );
}
