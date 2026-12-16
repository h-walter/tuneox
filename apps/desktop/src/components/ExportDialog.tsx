// Export to a USB stick (docs/specs/usb-export.md): pick the stick, which
// players it should work on, and which playlists. One library, whatever the
// formats: the user never sees "Device Library" vs "OneLibrary". Both are
// written from one plan; newer players need this build to have the key.

import { useEffect, useMemo, useState } from "react";
import { PlayerSettingsDialog } from "./PlayerSettingsDialog";
import { api, type Device, type ExportReport, type Playlist } from "../api";

const OLDER = "XDJ-RX3, XDJ-XZ, XDJ-RR, CDJ-3000, CDJ-2000NXS2 and earlier";
const NEWER = "XDJ-AZ, OPUS-QUAD, OMNIS-DUO, CDJ-3000X";

/** The core's: room a stick needs beyond the audio, for the library itself. */
const SPACE_MARGIN = 32 * 1024 * 1024;

/** What was ticked the last time, per stick. */
const ticksKey = (path: string) => `tuneox.export.${path}`;
function savedTicks(path: string): { playlists: number[]; allTracks: boolean } {
  try {
    const saved = JSON.parse(localStorage.getItem(ticksKey(path)) ?? "{}");
    return { playlists: Array.isArray(saved.playlists) ? saved.playlists : [], allTracks: saved.allTracks === true };
  } catch {
    return { playlists: [], allTracks: false };
  }
}

/** The playlists in each folder, at any depth. */
export function contents(playlists: Playlist[]): Map<number, number[]> {
  const parent = new Map(playlists.map((p) => [p.id, p.parent_id]));
  const inside = new Map<number, number[]>(playlists.filter((p) => p.kind === "folder").map((p) => [p.id, []]));
  for (const p of playlists) {
    if (p.kind === "folder") continue;
    for (let up = parent.get(p.id); up != null; up = parent.get(up)) inside.get(up)?.push(p.id);
  }
  return inside;
}

/** What to send for the ticked playlists: a whole folder by its own ID, so
 *  playlists added to it later go along in a sync. */
export function exportIds(playlists: Playlist[], chosen: Set<number>): number[] {
  const inside = contents(playlists);
  const whole = (id: number) => {
    const lists = inside.get(id);
    return lists ? lists.length > 0 && lists.every((x) => chosen.has(x)) : chosen.has(id);
  };
  return playlists.filter((p) => whole(p.id) && !(p.parent_id != null && whole(p.parent_id))).map((p) => p.id);
}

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
  // Last time's ticks for this stick; nothing the first time, as a whole
  // collection can be hours of copying. Folders aren't in it: they show what's
  // ticked inside them.
  const lists = useMemo(() => playlists.filter((p) => p.kind !== "folder"), [playlists]);
  const ticked = (stick: string) => {
    const saved = new Set(savedTicks(stick).playlists);
    return new Set(lists.filter((p) => saved.has(p.id)).map((p) => p.id));
  };
  const [chosen, setChosen] = useState<Set<number>>(() => ticked(path));
  const [allTracks, setAllTracks] = useState(() => savedTicks(path).allTracks);
  const pickStick = (stick: string) => {
    setPath(stick);
    setChosen(ticked(stick));
    setAllTracks(savedTicks(stick).allTracks);
    setReplace(false);
  };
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
  const inside = useMemo(() => contents(playlists), [playlists]);
  const all = lists.length > 0 && chosen.size === lists.length;

  /** Ticks or unticks playlists: a folder's all at once. */
  const tick = (ids: number[], on: boolean) =>
    setChosen((s) => {
      const next = new Set(s);
      for (const id of ids) on ? next.add(id) : next.delete(id);
      return next;
    });

  // What it would copy, against what's free (a dry run writes nothing).
  const nothing = chosen.size === 0 && !allTracks;
  const [size, setSize] = useState<ExportReport | null>(null);
  useEffect(() => {
    setSize(null);
    if (!path || nothing) return;
    let current = true;
    const timer = setTimeout(() => {
      api.exportUsb(path, all ? null : exportIds(playlists, chosen), true, newer && canNewer, allTracks, true).then(
        (r) => current && setSize(r),
        () => {}, // the export itself says what's wrong
      );
    }, 250);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [path, chosen, allTracks, nothing, all, playlists, newer, canNewer]);
  const full = size != null && size.free_bytes != null && size.bytes_to_copy + SPACE_MARGIN > size.free_bytes;

  // The dialog closes as the export starts: the toolbar shows how it's
  // going, and a message says how it went.
  const run = () => {
    onClose();
    localStorage.setItem(ticksKey(path), JSON.stringify({ playlists: [...chosen], allTracks }));
    const ids = all ? null : exportIds(playlists, chosen);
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
              <select value={path} onChange={(e) => pickStick(e.target.value)}>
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
                  onClick={() => tick(lists.map((p) => p.id), !all)}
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
                {playlists.map((p) => {
                  const ids = inside.get(p.id) ?? [p.id];
                  const on = ids.filter((id) => chosen.has(id)).length;
                  const whole = on > 0 && on === ids.length;
                  return (
                  <label key={p.id} className="dialog-check" style={{ paddingLeft: 12 * (depth.get(p.id) ?? 0) }}>
                    <input
                      type="checkbox"
                      checked={whole}
                      disabled={ids.length === 0}
                      ref={(el) => {
                        if (el) el.indeterminate = on > 0 && !whole;
                      }}
                      onChange={() => tick(ids, !whole)}
                    />
                    <span>
                      {p.name}
                      {p.kind !== "folder" && <span className="muted"> {p.track_count}</span>}
                    </span>
                  </label>
                  );
                })}
              </div>
            </fieldset>

            <p className={full ? "dialog-warning" : "muted"} role="status">
              {!path || nothing
                ? "Tick what goes on the stick."
                : !size
                  ? "Working out the size…"
                  : `${size.tracks.toLocaleString()} ${size.tracks === 1 ? "track" : "tracks"}, ${
                      size.bytes_to_copy ? `${formatBytes(size.bytes_to_copy)} to copy` : "no audio to copy"
                    }${size.free_bytes != null ? `, ${formatBytes(size.free_bytes)} free` : ""}${full ? ". It won't fit: untick some playlists." : "."}`}
            </p>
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
                disabled={!path || nothing || full || (foreign && !replace)}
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
  return `Exported to ${stick}: ${r.tracks.toLocaleString()} tracks, ${r.playlists} ${r.playlists === 1 ? "playlist" : "playlists"}${copied}${missing}${warnings}. Eject it in Finder before unplugging.`;
}

function formatBytes(n: number) {
  return n >= 1e9 ? `${(n / 1e9).toFixed(1)} GB` : `${Math.round(n / 1e6)} MB`;
}
