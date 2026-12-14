// Export to a USB stick (docs/specs/usb-export.md): pick the stick, which
// players it should work on, and which playlists. One library, whatever the
// formats: the user never sees "Device Library" vs "OneLibrary". Both are
// written from one plan; newer players need this build to have the key.

import { useEffect, useMemo, useState } from "react";
import { PlayerSettingsDialog } from "./PlayerSettingsDialog";
import { api, onProgress, type Device, type ExportReport, type Playlist, type Progress } from "../api";

const OLDER = "XDJ-RX3, XDJ-XZ, XDJ-RR, CDJ-3000, CDJ-2000NXS2 and earlier";
const NEWER = "XDJ-AZ, OPUS-QUAD, OMNIS-DUO, CDJ-3000X";

export function ExportDialog({
  devices,
  playlists,
  initialPath,
  allTracks: initialAllTracks = false,
  trackCount,
  onClose,
  onDone,
}: {
  devices: Device[];
  playlists: Playlist[];
  initialPath: string | null;
  /** Start with the whole collection ticked (All tracks' right-click). */
  allTracks?: boolean;
  trackCount: number;
  onClose: () => void;
  onDone: (path: string, report: ExportReport) => void;
}) {
  const [path, setPath] = useState(initialPath ?? devices[0]?.path ?? "");
  const [chosen, setChosen] = useState<Set<number>>(() => new Set(playlists.map((p) => p.id)));
  const [allTracks, setAllTracks] = useState(initialAllTracks);
  const [replace, setReplace] = useState(false);
  const canNewer = devices[0]?.onelibrary_writable ?? false;
  const [newer, setNewer] = useState(canNewer);
  const [running, setRunning] = useState<Progress | "starting" | null>(null);
  const [report, setReport] = useState<ExportReport | null>(null);
  const [error, setError] = useState<string | null>(null);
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
  const all = chosen.size === playlists.length;

  useEffect(() => {
    const off = onProgress((p) => p.command === "export_usb" && setRunning(p));
    return () => {
      off.then((f) => f());
    };
  }, []);

  const toggle = (id: number) =>
    setChosen((s) => {
      const next = new Set(s);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const run = async () => {
    setRunning("starting");
    setError(null);
    try {
      const ids = all ? null : [...chosen];
      const done = await api.exportUsb(path, ids, replace, newer && canNewer, allTracks);
      setReport(done);
      onDone(path, done);
    } catch (e) {
      setError(String(e));
    } finally {
      setRunning(null);
    }
  };

  const percent = running && running !== "starting" && running.total > 0 ? (100 * running.done) / running.total : null;

  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && !running && onClose()}>
      <div className="dialog export-dialog" role="dialog" aria-label="Export to USB">
        <h2>Export to USB</h2>
        {report ? (
          <>
            <p>
              Exported {report.tracks.toLocaleString()} tracks and {report.playlists} playlists to {device?.name ?? path}.{" "}
              {report.audio_copied > 0
                ? `Copied ${report.audio_copied} audio files (${formatBytes(report.bytes_copied)}).`
                : "No new audio to copy."}{" "}
              {report.removed > 0 && `Removed ${report.removed} files earlier exports needed and this one doesn't. `}
              {report.newer_players ? "Works on older and newer players." : "Works on older players."}
            </p>
            {report.cue_changes > 0 && (
              <p className="muted">First brought home {report.cue_changes} cue changes made on players.</p>
            )}
            {report.history_plays > 0 && (
              <p className="muted">
                First brought home {report.history_plays} plays from the stick's history; they're under History.
              </p>
            )}
            {report.warnings.map((w) => (
              <p key={w} className="dialog-warning">{w}</p>
            ))}
            {report.missing.length > 0 && (
              <p className="dialog-warning">
                {report.missing.length} tracks were left out because their audio file is missing.
              </p>
            )}
            {report.backup && <p className="muted">The library that was on the stick is backed up in {report.backup}.</p>}
            <p className="muted">Eject the stick in Finder before unplugging it.</p>
            <div className="dialog-buttons">
              <button className="primary" onClick={onClose}>
                Done
              </button>
            </div>
          </>
        ) : (
          <>
            <label className="dialog-field">
              <span>Stick</span>
              <select value={path} onChange={(e) => setPath(e.target.value)} disabled={running !== null}>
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

            {error && <p className="dialog-warning">{error}</p>}
            {running && (
              <div className="progress">
                <div className="progress-bar" style={{ width: percent != null ? `${percent}%` : "8%" }} />
              </div>
            )}
            <div className="dialog-buttons">
              <button className="link-inline" onClick={() => setSettingsOpen(true)} disabled={running !== null}>
                Player settings…
              </button>
              <button
                className="link-inline"
                onClick={onClose}
                title={running ? "The export carries on; the toolbar shows how it's going" : undefined}
              >
                {running ? "Keep working" : "Cancel"}
              </button>
              <button
                className="primary"
                onClick={run}
                disabled={running !== null || !path || (chosen.size === 0 && !allTracks) || (foreign && !replace)}
              >
                {running ? (running === "starting" ? "Starting…" : `${capitalize(running.stage)}…`) : "Export"}
              </button>
            </div>
          </>
        )}
      </div>
      {settingsOpen && <PlayerSettingsDialog onClose={() => setSettingsOpen(false)} />}
    </div>
  );
}

function formatBytes(n: number) {
  return n >= 1e9 ? `${(n / 1e9).toFixed(1)} GB` : `${Math.round(n / 1e6)} MB`;
}

function capitalize(text: string) {
  return text.charAt(0).toUpperCase() + text.slice(1);
}
