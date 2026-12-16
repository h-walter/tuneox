// Audio output: device, sample rate and buffer size. Saved with the library's
// settings and used at every launch; an unplugged device gives way to the
// default output until it's back.

import { useCallback, useEffect, useState } from "react";
import { api, run, type AudioDevices, type OutputChoice, type OutputRouting } from "../api";
import { commands, type DvsCalibration, type DvsEnableInput, type DvsMode, type Timecode } from "../decks/commands";

const TIMECODES: [Timecode, string][] = [
  ["serato_2a", "Serato vinyl, side A"],
  ["serato_2b", "Serato vinyl, side B"],
  ["serato_cd", "Serato CD"],
  ["traktor_a", "Traktor vinyl, side A"],
  ["traktor_b", "Traktor vinyl, side B"],
  ["pioneer_a", "rekordbox vinyl, side A"],
  ["pioneer_b", "rekordbox vinyl, side B"],
];
const BUFFERS = [64, 128, 256, 512, 1024, 2048];
const DEFAULT_ROUTING: OutputRouting = { mode: "internal", master: 1, phones: null, split_cue: false, booth: null };
/** Output pairs a device with `outputs` outputs has: 1–2, 3–4, … */
export const pairs = (outputs: number) => Array.from({ length: Math.floor(outputs / 2) }, (_, i) => 2 * i + 1);

export function AudioDialog({ onClose }: { onClose: () => void }) {
  const [audio, setAudio] = useState<AudioDevices | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const refresh = useCallback(() => api.audioDevices().then(setAudio, (e) => setProblem(String(e))), []);
  useEffect(() => {
    refresh();
  }, [refresh]);

  const choose = async (change: Partial<OutputChoice>) => {
    if (!audio) return;
    const next = { ...audio.choice, ...change };
    // A rate or buffer only means something for the device it was picked for.
    if ("device" in change) Object.assign(next, { sample_rate: null, buffer_frames: null });
    try {
      await api.setAudioDevice(next);
      setAudio({ ...audio, choice: next });
      // The device takes a moment to open.
      setTimeout(refresh, 700);
    } catch (e) {
      setProblem(String(e));
    }
  };

  const chosen = audio?.devices.find((d) => d.name === audio.choice.device) ?? audio?.devices.find((d) => d.default);
  const [minBuffer, maxBuffer] = chosen?.buffer_frames ?? [0, Infinity];
  const out = audio?.output;
  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog export-dialog" role="dialog" aria-label="Audio output">
        <h2>Audio output</h2>
        {!audio ? (
          <p className="muted">Looking for devices…</p>
        ) : (
          <>
            <label className="dialog-field">
              <span>Device</span>
              <select value={audio.choice.device ?? ""} onChange={(e) => choose({ device: e.target.value || null })}>
                <option value="">System default{audio.devices.find((d) => d.default) ? ` (${audio.devices.find((d) => d.default)?.name})` : ""}</option>
                {audio.devices.map((d) => (
                  <option key={d.name} value={d.name}>
                    {d.name}
                  </option>
                ))}
                {audio.choice.device && !audio.devices.some((d) => d.name === audio.choice.device) && (
                  <option value={audio.choice.device}>{audio.choice.device} (not connected)</option>
                )}
              </select>
            </label>
            <label className="dialog-field">
              <span>Sample rate</span>
              <select
                value={audio.choice.sample_rate ?? ""}
                onChange={(e) => choose({ sample_rate: e.target.value ? Number(e.target.value) : null })}
              >
                <option value="">Device default</option>
                {(chosen?.sample_rates ?? []).map((r) => (
                  <option key={r} value={r}>
                    {(r / 1000).toFixed(1)} kHz
                  </option>
                ))}
              </select>
            </label>
            <label className="dialog-field">
              <span>Buffer</span>
              <select
                value={audio.choice.buffer_frames ?? ""}
                onChange={(e) => choose({ buffer_frames: e.target.value ? Number(e.target.value) : null })}
              >
                <option value="">256 frames (default)</option>
                {BUFFERS.filter((b) => b >= minBuffer && b <= maxBuffer).map((b) => (
                  <option key={b} value={b}>
                    {b} frames · {((b / (out?.sample_rate ?? 48000)) * 1000).toFixed(1)} ms
                  </option>
                ))}
              </select>
            </label>
            <p className="muted">
              Smaller buffers respond faster but may crackle on a busy Mac.
              {out &&
                (out.device
                  ? ` Playing through ${out.device} at ${(out.sample_rate / 1000).toFixed(1)} kHz, ${out.latency_ms.toFixed(1)} ms latency.`
                  : ` No device in use: ${out.error ?? "unknown"}.`)}
            </p>
            {out?.note && <p className="dialog-warning">{out.note}</p>}
            <Routing
              routing={audio.choice.routing ?? DEFAULT_ROUTING}
              outputs={out?.channels ?? 2}
              onChange={(routing) => choose({ routing })}
            />
          </>
        )}
        <Dvs />
        <Midi />
        {problem && <p className="edit-problem">{problem}</p>}
        <div className="dialog-buttons">
          <button className="primary" onClick={onClose}>
            Done
          </button>
        </div>
      </div>
    </div>
  );
}

/** Mixer mode and which outputs carry the master, headphones and booth. */
function Routing({
  routing,
  outputs,
  onChange,
}: {
  routing: OutputRouting;
  outputs: number;
  onChange: (routing: OutputRouting) => void;
}) {
  const set = (change: Partial<OutputRouting>) => onChange({ ...routing, ...change });
  const pair = (label: string, value: number | null, change: (v: number | null) => void, none?: string) => (
    <label className="dialog-field">
      <span>{label}</span>
      <select value={value ?? ""} onChange={(e) => change(e.target.value ? Number(e.target.value) : null)}>
        {none && <option value="">{none}</option>}
        {pairs(Math.max(outputs, value ? value + 1 : 0)).map((p) => (
          <option key={p} value={p}>
            Outputs {p}–{p + 1}
            {p + 1 > outputs ? " (not on this device)" : ""}
          </option>
        ))}
      </select>
    </label>
  );
  const external = routing.mode === "external";
  return (
    <>
      <label className="dialog-field">
        <span>Mixer mode</span>
        <select
          value={routing.mode}
          title="Internal: TuneOx mixes. External: each deck unmixed on its own outputs, for a DJ mixer."
          onChange={(e) => set({ mode: e.target.value as OutputRouting["mode"] })}
        >
          <option value="internal">Internal (TuneOx mixes)</option>
          <option value="external">External mixer (decks A and B on their own outputs)</option>
        </select>
      </label>
      {pair(external ? "Deck A (deck B on the next pair)" : "Master", routing.master, (v) => set({ master: v ?? 1 }))}
      {!external && (
        <>
          {pair("Headphones", routing.phones, (phones) => set({ phones }), "None")}
          <label className="dialog-field">
            <span>Split cue</span>
            <input
              type="checkbox"
              checked={routing.split_cue}
              title="Headphones split: cue in the left ear, master in the right"
              onChange={(e) => set({ split_cue: e.target.checked })}
            />
          </label>
          {pair("Booth", routing.booth, (booth) => set({ booth }), "None")}
        </>
      )}
    </>
  );
}

/** DVS: per deck, the timecode input pair, timecode and mode, with the calibration readout. */
function Dvs() {
  const [dvs, setDvs] = useState<DvsCalibration | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const refresh = useCallback(() => commands.dvsCalibrate().then(setDvs, (e) => setProblem(String(e))), []);
  useEffect(() => {
    refresh();
    const timer = setInterval(refresh, 500);
    return () => clearInterval(timer);
  }, [refresh]);
  if (!dvs) return null;
  const set = (input: DvsEnableInput) =>
    commands.dvsEnable(input).then(
      () => {
        setProblem(null);
        refresh();
      },
      (e) => setProblem(String(e)),
    );
  const inputs = dvs.input_devices ?? [];
  const device = dvs.config.device;
  const channels = inputs.find((d) => d.name === device)?.inputs ?? inputs[0]?.inputs ?? 2;
  return (
    <>
      <h3>DVS (timecode vinyl and CDs)</h3>
      <label className="dialog-field">
        <span>Input device</span>
        <select value={device ?? ""} onChange={(e) => set({ deck: 1, mode: dvs.decks[0]?.mode ?? "internal", device: e.target.value })}>
          <option value="">System default</option>
          {inputs.map((d) => (
            <option key={d.name} value={d.name}>
              {d.name} ({d.inputs} {d.inputs === 1 ? "input" : "inputs"})
            </option>
          ))}
        </select>
      </label>
      {[1, 2, 3, 4].map((deck) => {
        const config = dvs.config.decks.find((d) => d.deck === deck);
        const state = dvs.decks.find((d) => d.deck === deck);
        const mode = state?.mode ?? "internal";
        const r = state?.reading;
        return (
          <div className="dialog-field" key={deck}>
            <span>Deck {"ABCD"[deck - 1]}</span>
            <select value={mode} title="Internal: the deck plays by itself. Relative: the record sets speed and direction. Absolute: the needle's position too." onChange={(e) => set({ deck, mode: e.target.value as DvsMode })}>
              <option value="internal">Internal</option>
              <option value="relative">Relative</option>
              <option value="absolute">Absolute</option>
            </select>
            <select value={config?.timecode ?? "serato_2a"} title="Timecode" onChange={(e) => set({ deck, mode, timecode: e.target.value as Timecode })}>
              {TIMECODES.map(([t, name]) => (
                <option key={t} value={t}>
                  {name}
                </option>
              ))}
            </select>
            <select value={config?.input ?? 2 * deck - 1} title="Input pair" onChange={(e) => set({ deck, mode, input: Number(e.target.value) })}>
              {pairs(Math.max(channels, 2 * deck)).map((p) => (
                <option key={p} value={p}>
                  Inputs {p}–{p + 1}
                </option>
              ))}
            </select>
            {mode !== "internal" && r && (
              <span className="muted" title="Level (about −20 to −6 dB is good) · phase between channels (90° is right) · bits read correctly · speed">
                {r.level_db.toFixed(0)} dB · {r.phase_degrees.toFixed(0)}° · {r.quality.toFixed(0)}% · ×{r.pitch.toFixed(2)}
              </span>
            )}
          </div>
        );
      })}
      {problem && <p className="edit-problem">{problem}</p>}
    </>
  );
}

interface MidiDevices {
  inputs: string[];
  rekordbox_mappings: string[];
  host: {
    connected: string[];
    mapping: string | null;
    bindings: number;
    learned: { function: string; deck: number }[];
    learning: { function: string; deck: number } | null;
  } | null;
}

const LEARNABLE = [
  ["PlayPause", "Play / pause"],
  ["Cue", "Cue"],
  ["Sync", "Beat sync"],
  ["HeadphoneCue", "Headphone cue"],
  ["LoopIn", "Loop in"],
  ["LoopOut", "Loop out"],
  ["ReloopExit", "Reloop / exit"],
  ["ChannelFader", "Channel fader"],
  ["TempoSlider", "Tempo slider"],
  ["EQHigh", "EQ high"],
  ["EQMid", "EQ mid"],
  ["EQLow", "EQ low"],
  ["CrossFader", "Crossfader"],
  ["MasterLevel", "Master level"],
];

/** MIDI controllers: which rekordbox mapping to use, and MIDI Learn. */
function Midi() {
  const [devices, setDevices] = useState<MidiDevices | null>(null);
  const [learn, setLearn] = useState({ function: "PlayPause", deck: 1 });
  const [problem, setProblem] = useState<string | null>(null);
  const refresh = useCallback(() => run<MidiDevices>("list_midi_devices").then(setDevices, (e) => setProblem(String(e))), []);
  useEffect(() => {
    refresh();
    const timer = setInterval(refresh, 1000);
    return () => clearInterval(timer);
  }, [refresh]);
  const call = (name: string, input: object) => run(name, input).then(refresh, (e) => setProblem(String(e)));
  if (!devices) return null;
  const host = devices.host;
  return (
    <>
      <h3>MIDI controllers</h3>
      <p className="muted">{host?.connected.length ? `Connected: ${host.connected.join(", ")}` : "No MIDI controller connected."}</p>
      <label className="dialog-field">
        <span>Controller mapping</span>
        <select
          title="rekordbox MIDI mapping for the controller"
          value={host?.mapping ?? ""}
          onChange={(e) => e.target.value && call("load_controller_mapping", { mapping: e.target.value })}
        >
          <option value="">None</option>
          {devices.rekordbox_mappings.map((m) => (
            <option key={m} value={m}>
              {m}
            </option>
          ))}
        </select>
      </label>
      {devices.rekordbox_mappings.length === 0 && <p className="muted">Install rekordbox to use its controller mappings.</p>}
      <div className="dialog-field">
        <span>MIDI Learn</span>
        <select value={learn.function} onChange={(e) => setLearn({ ...learn, function: e.target.value })}>
          {LEARNABLE.map(([f, name]) => (
            <option key={f} value={f}>
              {name}
            </option>
          ))}
        </select>
        <select value={learn.deck} onChange={(e) => setLearn({ ...learn, deck: Number(e.target.value) })}>
          <option value={1}>Deck A</option>
          <option value={2}>Deck B</option>
        </select>
        <button
          title="Learn: move a control on the controller next"
          onClick={() => call("midi_learn", host?.learning ? {} : learn)}
        >
          {host?.learning ? "Waiting… (cancel)" : "Learn"}
        </button>
        {!!host?.learned.length && (
          <button onClick={() => call("midi_learn", { clear: true })}>Forget {host.learned.length} learned</button>
        )}
      </div>
      {problem && <p className="edit-problem">{problem}</p>}
    </>
  );
}
