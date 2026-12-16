// Export to a USB stick (docs/specs/usb-export.md): pick the stick, which
// players it should work on, and which playlists. One library, whatever the
// formats: the user never sees "Device Library" vs "OneLibrary". Both are
// written from one plan; newer players need this build to have the key.

import { useMemo, useState } from "react";
import { PlayerSettingsDialog } from "./PlayerSettingsDialog";
import { api, type Device, type ExportReport, type Playlist } from "../api";

const OLDER = "XDJ-RX3, XDJ-XZ, XDJ-RR, CDJ-3000, CDJ-2000NXS2 and earlier";
const NEWER = "XDJ-AZ, OPUS-QUAD, OMNIS-DUO, CDJ-3000X";

export function ExportDialog({
  devices,
  playlists,
  initialPath,
  trackCount,
  onClose,
  onDone,
  onError,
}: {
  devices: Device[];
  playlists: Playlist[];
  initialPath: string | null;
  trackCount: number;
  onClose: () => void;
  onDone: (path: string, report: ExportReport) => void;
  onError: (message: string) => void;
}) {
  const [path, setPath] = useState(initialPath ?? devices[0]?.path ?? "");
  // Nothing until it's picked: a whole collection can be hours of copying.
  const [chosen, setChosen] = useState<Set<number>>(() => new Set());
  const [allTracks, setAllTracks] = useState(false);
  const [replace, setReplace] = useState(false);
  const canNewer = devices[0]?.onelibrary_writable ?? false;
  const [newer, setNewer] = useState(canNewer);
  const [settingsOpen, setSettingsOpen] = useState(false);

  const device = devices.find((d) => d.path === path);
  const foreign = device && (device.device_library || device.onelibrary) && !device.tuneox;
  const depth = useMemo(() => {
    const parent = new Map(playlists.map((p) => [p.id, p.parent_id]));
    const of = (id: number): number => {
      const up = parent.get(id);
      return up == null ? 0 : 1 + of(up);
    };
    return new Map(playlists.map((p) => [p.id, of(p.id)]));
  }, [playlists]);
  const all = playlists.length > 0 && chosen.size === playlists.length;

  const toggle = (id: number) =>
    setChosen((s) => {
      const next = new Set(s);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  // The dialog closes as the export starts: the toolbar shows how it's
  // going, and a message says how it went.
  const run = () => {
    onClose();
    const ids = all ? null : [...chosen];
    api.exportUsb(path, ids, replace, newer && canNewer, allTracks).then(
      (report) => onDone(path, report),
      (e) => onError(String(e)),
    );
  };

  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog export-dialog" role="dialog" aria-label="Export to USB">
        <h2>Export to USB</h2>
            <label className="dialog-field">
              <span>Stick</span>
              <select value={path} onChange={(e) => setPath(e.target.value)}>
                {devices.length === 0 && <option value="">Plug in a USB stick</option>}
                {devices.map((d) => (
                  <option key={d.path} value={d.path}>
                    {d.name}
                  </option>
                ))}
              </select>
            </label>
            {foreign && (
              <label className="dialog-check dialog-warning">
                <input type="checkbox" checked={replace} onChange={(e) => setReplace(e.target.checked)} />
                <span>
                  This stick has a library from rekordbox. Replace it with TuneOx's? It's backed up on the stick
                  first.
                </span>
              </label>
            )}

            <fieldset className="dialog-group">
              <legend>Works on</legend>
              <label className="dialog-check">
                <input type="checkbox" checked readOnly />
                <span>
                  Older players <span className="muted">{OLDER}</span>
                </span>
              </label>
              <label
                className={`dialog-check${canNewer ? "" : " disabled"}`}
                title={canNewer ? undefined : "This build of TuneOx was made without OneLibrary support"}
              >
                <input
                  type="checkbox"
                  checked={newer && canNewer}
                  disabled={!canNewer}
                  onChange={(e) => setNewer(e.target.checked)}
                />
                <span>
                  Newer players <span className="muted">{NEWER}</span>
                </span>
              </label>
            </fieldset>

            <fieldset className="dialog-group">
              <legend>
                Playlists{" "}
                <button
                  className="link-inline"
                  onClick={() => setChosen(all ? new Set() : new Set(playlists.map((p) => p.id)))}
                >
                  {all ? "None" : "All"}
                </button>
              </legend>
              <div className="dialog-list">
                <label className="dialog-check" title="Your whole collection, as an All tracks playlist on the stick">
                  <input type="checkbox" checked={allTracks} onChange={(e) => setAllTracks(e.target.checked)} />
                  <span>
                    All tracks <span className="muted">{trackCount.toLocaleString()}</span>
                  </span>
                </label>
                {playlists.length === 0 && <p className="muted">No playlists yet.</p>}
                {playlists.map((p) => (
                  <label key={p.id} className="dialog-check" style={{ paddingLeft: 12 * (depth.get(p.id) ?? 0) }}>
                    <input type="checkbox" checked={chosen.has(p.id)} onChange={() => toggle(p.id)} />
                    <span>
                      {p.name}
                      {p.kind !== "folder" && <span className="muted"> {p.track_count}</span>}
                    </span>
                  </label>
                ))}
              </div>
            </fieldset>

            <div className="dialog-buttons">
              <button className="link-inline" onClick={() => setSettingsOpen(true)}>
                Player settings…
              </button>
              <button className="link-inline" onClick={onClose}>
                Cancel
              </button>
              <button
                className="primary"
                onClick={run}
                title={chosen.size === 0 && !allTracks ? "Tick a playlist, or All tracks" : undefined}
                disabled={!path || (chosen.size === 0 && !allTracks) || (foreign && !replace)}
              >
                Export
              </button>
            </div>
      </div>
      {settingsOpen && <PlayerSettingsDialog onClose={() => setSettingsOpen(false)} />}
    </div>
  );
}

/** How an export went, in a line. */
export function exportSummary(stick: string, r: ExportReport): string {
  const copied = r.audio_copied > 0 ? `, ${formatBytes(r.bytes_copied)} of audio copied` : ", no new audio";
  const missing = r.missing.length ? ` · ${r.missing.length} left out (audio file missing)` : "";
  const warnings = r.warnings.length ? ` · ${r.warnings.join(" ")}` : "";
  return `Exported to ${stick}: ${r.tracks.toLocaleString()} tracks, ${r.playlists} playlists${copied}${missing}${warnings}. Eject it in Finder before unplugging.`;
}

function formatBytes(n: number) {
  return n >= 1e9 ? `${(n / 1e9).toFixed(1)} GB` : `${Math.round(n / 1e6)} MB`;
}
