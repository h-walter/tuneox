// Player and mixer settings ("My Settings"), written to every stick TuneOx
// exports to. Players load them when the stick goes in.

import { useEffect, useState } from "react";
import { api, type PlayerSetting } from "../api";

/** "jog_lcd_brightness" → "Jog LCD brightness". */
const label = (name: string) =>
  name
    .replace(/_/g, " ")
    .replace(/\b(lcd|eq|fx|midi|cdj)\b/g, (s) => s.toUpperCase())
    .replace(/^type(?=\d)/, "type ")
    .replace(/^(?!rekordbox)./, (c) => c.toUpperCase());

export function PlayerSettingsDialog({ onClose }: { onClose: () => void }) {
  const [settings, setSettings] = useState<PlayerSetting[] | null>(null);
  const [changed, setChanged] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.playerSettings().then(setSettings, (e) => setError(String(e)));
  }, []);

  const save = () =>
    api.setPlayerSettings(changed).then(onClose, (e) => setError(String(e)));

  const group = (name: string, title: string) => (
    <fieldset className="dialog-group">
      <legend>{title}</legend>
      {settings
        ?.filter((s) => s.group === name)
        .map((s) => (
          <label key={s.name} className="dialog-field">
            <span>{label(s.name)}</span>
            <select
              value={changed[s.name] ?? s.value}
              onChange={(e) => setChanged((c) => ({ ...c, [s.name]: e.target.value }))}
            >
              {s.options.map((o) => (
                <option key={o} value={o}>
                  {label(o)}
                </option>
              ))}
            </select>
          </label>
        ))}
    </fieldset>
  );

  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog export-dialog player-settings" role="dialog" aria-label="Player settings">
        <h2>Player settings</h2>
        <p className="muted">Every export writes these to the stick. Players load them when it goes in.</p>
        {error && <p className="dialog-warning">{error}</p>}
        {settings && group("player", "Players")}
        {settings && group("mixer", "Mixer")}
        <div className="dialog-buttons">
          <button onClick={onClose}>Cancel</button>
          <button className="primary" onClick={save} disabled={Object.keys(changed).length === 0}>
            Save
          </button>
        </div>
      </div>
    </div>
  );
}
