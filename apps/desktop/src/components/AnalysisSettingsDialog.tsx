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

/** Analyze: choose what to work out, then analyse `tracks` tracks with it (also kept for new tracks). */
export function AnalysisSettingsDialog({
  tracks,
  onClose,
  onAnalyze,
}: {
  tracks: number;
  onClose: () => void;
  onAnalyze: () => void;
}) {
  const [parts, setParts] = useState<Parts | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    run<{ settings: { analysis?: Partial<Parts> } }>("get_settings", {}).then(
      (r) => setParts({ ...DEFAULTS, ...r.settings.analysis }),
      (e) => setError(String(e)),
    );
  }, []);

  const save = () =>
    run("set_settings", { settings: { analysis: parts } }).then(
      () => {
        onClose();
        onAnalyze();
      },
      (e) => setError(String(e)),
    );

  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog export-dialog" role="dialog" aria-label="Analyze">
        <h2>Analyze {tracks === 1 ? "1 track" : `${tracks} tracks`}</h2>
        <p className="muted">
          What to work out. Kept for new tracks too. Analyzing redoes these (rekordbox-analysed tracks keep rekordbox's phrases and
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
          <button className="primary" onClick={save} disabled={!parts || !Object.values(parts).some(Boolean)}>
            Analyze
          </button>
        </div>
      </div>
    </div>
  );
}
