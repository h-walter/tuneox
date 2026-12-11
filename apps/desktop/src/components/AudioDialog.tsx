// Audio output: device, sample rate and buffer size. Saved with the library's
// settings and used at every launch; an unplugged device gives way to the
// default output until it's back.

import { useCallback, useEffect, useState } from "react";
import { api, type AudioDevices, type OutputChoice, type OutputRouting } from "../api";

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
          <option value="external">External mixer (deck 1 and 2 on their own outputs)</option>
        </select>
      </label>
      {pair(external ? "Deck 1 (deck 2 on the next pair)" : "Master", routing.master, (v) => set({ master: v ?? 1 }))}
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
