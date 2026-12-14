// What analysis does (rekordbox's Track Analysis Setting), saved as the
// `analysis` app setting: it applies to new tracks and to Analyze.

import { useEffect, useState } from "react";
import { run } from "../api";

type Parts = { bpmGrid: boolean; key: boolean; phrases: boolean; vocals: boolean; cues: boolean };
const DEFAULTS: Parts = { bpmGrid: true, key: true, phrases: true, vocals: true, cues: false };
const LABELS: [keyof Parts, string][] = [
  ["bpmGrid", "BPM and beat grid"],
  ["key", "Key"],
  ["phrases", "Phrases"],
  ["vocals", "Vocal positions"],
  ["cues", "Generate cues (hot cues at the intro, drops, breaks and vocals)"],
];

export function AnalysisSettingsDialog({ onClose }: { onClose: () => void }) {
  const [parts, setParts] = useState<Parts | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    run<{ settings: { analysis?: Partial<Parts> } }>("get_settings", {}).then(
      (r) => setParts({ ...DEFAULTS, ...r.settings.analysis }),
      (e) => setError(String(e)),
    );
  }, []);

  const save = () =>
    run("set_settings", { settings: { analysis: parts } }).then(onClose, (e) => setError(String(e)));

  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog export-dialog" role="dialog" aria-label="Analysis settings">
        <h2>Analysis settings</h2>
        <p className="muted">
          For new tracks and for Analyze, which redoes them (rekordbox-analysed tracks keep rekordbox's phrases and
          vocals; locked tracks are left alone).
        </p>
        {error && <p className="dialog-warning">{error}</p>}
        {parts && (
          <fieldset className="dialog-group">
            <legend>Analyse</legend>
            {LABELS.map(([name, label]) => (
              <label key={name} className="dialog-check">
                <input
                  type="checkbox"
                  checked={parts[name]}
                  onChange={(e) => setParts({ ...parts, [name]: e.target.checked })}
                />{" "}
                {label}
              </label>
            ))}
          </fieldset>
        )}
        <div className="dialog-buttons">
          <button onClick={onClose}>Cancel</button>
          <button className="primary" onClick={save} disabled={!parts}>
            Save
          </button>
        </div>
      </div>
    </div>
  );
}
