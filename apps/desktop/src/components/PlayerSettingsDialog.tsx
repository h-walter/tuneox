// How players show and play a stick: display settings (waveform color, key
// display), player and mixer settings ("My Settings"). Either TuneOx's own,
// written to every stick it exports to, or one stick's, where each change is
// saved to the stick as it's made.

import { useEffect, useRef, useState } from "react";
import { api, type PlayerSetting } from "../api";

const LABELS: Record<string, string> = {
  waveform_color: "Waveform color",
  waveform_position: "Playhead position",
  device_waveform_divisions: "Waveform divisions",
  overview_waveform: "Overview waveform",
  rgb: "RGB",
  "3band": "3Band",
};

const SECTIONS: [PlayerSetting["group"], string][] = [
  ["display", "Display"],
  ["player", "Players"],
  ["mixer", "Mixer"],
];

/** "jog_lcd_brightness" → "Jog LCD brightness". */
const label = (name: string) =>
  LABELS[name] ??
  name
    .replace(/_/g, " ")
    .replace(/\b(lcd|eq|fx|midi|cdj)\b/g, (s) => s.toUpperCase())
    .replace(/^type(?=\d)/, "type ")
    .replace(/^(?!rekordbox)./, (c) => c.toUpperCase());

export function PlayerSettingsDialog({
  stick,
  onClose,
}: {
  /** The stick to change, or TuneOx's own settings without one. */
  stick?: { name: string; path: string };
  onClose: () => void;
}) {
  const [settings, setSettings] = useState<PlayerSetting[] | null>(null);
  const [changed, setChanged] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(0);
  const [section, setSection] = useState<PlayerSetting["group"]>("display");
  /** Changes to a stick go one at a time, in the order they were made. */
  const queue = useRef<Promise<unknown>>(Promise.resolve());

  useEffect(() => {
    api.playerSettings(stick?.path).then(setSettings, (e) => setError(String(e)));
  }, [stick?.path]);

  const change = (name: string, value: string) => {
    setChanged((c) => ({ ...c, [name]: value }));
    if (!stick) return;
    setError(null);
    setSaving((n) => n + 1);
    queue.current = queue.current
      .then(() => api.setPlayerSettings({ [name]: value }, stick.path))
      .then(setSettings)
      .catch((e) => {
        setError(`${label(name)} wasn't saved: ${e}`);
        // Show what's on the stick again, not what didn't get there.
        setChanged((c) => {
          if (c[name] !== value) return c; // changed again since
          const { [name]: _, ...rest } = c;
          return rest;
        });
      })
      .finally(() => setSaving((n) => n - 1));
  };

  const save = () => api.setPlayerSettings(changed).then(onClose, (e) => setError(String(e)));

  const valueOf = (s: PlayerSetting) => changed[s.name] ?? s.value;
  const color = settings?.find((s) => s.name === "waveform_color");
  const threeBand = !!color && valueOf(color) === "3band";

  const fields = (
    <>
      {settings
        ?.filter((s) => s.group === section)
        .map((s) => {
          // As in rekordbox: 3Band only comes with the half overview.
          const fixed = s.name === "overview_waveform" && threeBand;
          return (
            <label key={s.name} className="dialog-field">
              <span>{label(s.name)}</span>
              <select
                value={fixed ? "half" : valueOf(s)}
                disabled={fixed}
                title={fixed ? "3Band waveforms always use the half overview" : undefined}
                onChange={(e) => change(s.name, e.target.value)}
              >
                {s.options.map((o) => (
                  <option key={o} value={o}>
                    {label(o)}
                  </option>
                ))}
              </select>
            </label>
          );
        })}
    </>
  );

  const title = stick ? `${stick.name} settings` : "Player settings";
  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog export-dialog player-settings" role="dialog" aria-label={title}>
        <h2>{title}</h2>
        <p className="muted">
          {stick
            ? "Changes are saved to the stick as you make them, for this stick only. Players load them when it goes in."
            : "Every export writes these to the stick, except where you've changed a stick's own settings. Players load them when it goes in."}
        </p>
        <div className="settings-body">
          <nav aria-label="Sections">
            {SECTIONS.map(([id, name]) => (
              <button key={id} aria-current={section === id || undefined} onClick={() => setSection(id)}>
                {name}
              </button>
            ))}
          </nav>
          {/* Keyed, so each section opens at its top. */}
          <div key={section} className="settings-fields">
            {fields}
          </div>
        </div>
        {error && (
          <p className="dialog-warning" role="alert">
            {error}
          </p>
        )}
        <div className="dialog-buttons">
          {stick ? (
            <>
              <span className="muted" role="status">
                {saving ? "Saving…" : !error && Object.keys(changed).length ? `Saved to ${stick.name}` : ""}
              </span>
              <button className="primary" onClick={onClose}>
                Done
              </button>
            </>
          ) : (
            <>
              <button onClick={onClose}>Cancel</button>
              <button className="primary" onClick={save} disabled={Object.keys(changed).length === 0}>
                Save
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
