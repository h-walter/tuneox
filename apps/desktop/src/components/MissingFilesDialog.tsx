// Missing files: tracks whose audio isn't where the library says. Locate one
// (others from the same folder follow if they're in the new folder too), or
// search a folder for them all by file name.

import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { useState } from "react";
import { api, type MissingFile } from "../api";

const folderOf = (path: string) => path.slice(0, path.lastIndexOf("/"));

export function MissingFilesDialog({
  missing,
  onChanged,
  onClose,
}: {
  missing: MissingFile[];
  /** Tracks were relocated: read the library and the list again. */
  onChanged: () => void;
  onClose: () => void;
}) {
  const [note, setNote] = useState<string | null>(null);

  const report = (r: { relocated: number[]; ambiguous: number[] }) => {
    const found = r.relocated.length;
    setNote(
      `Found ${found} ${found === 1 ? "track" : "tracks"}.` +
        (r.ambiguous.length
          ? ` ${r.ambiguous.length} had more than one match; locate those one by one.`
          : ""),
    );
    if (found) onChanged();
  };
  const fail = (e: unknown) => setNote(String(e));

  const locate = async (m: MissingFile) => {
    const picked = await openDialog({
      title: `Where is "${m.title}"?`,
      defaultPath: folderOf(m.path),
    });
    if (typeof picked !== "string") return;
    try {
      const one = await api.relocateTracks({
        moves: [{ track_id: m.track_id, path: picked }],
      });
      // The rest of its old folder may have moved to the same place.
      const rest = await api.relocateTracks({
        from: folderOf(m.path),
        to: folderOf(picked),
      });
      report({
        relocated: [...one.relocated, ...rest.relocated],
        ambiguous: [],
      });
    } catch (e) {
      fail(e);
    }
  };

  const search = async () => {
    const picked = await openDialog({
      directory: true,
      title: "Search a folder for the missing files",
    });
    if (typeof picked !== "string") return;
    setNote("Searching…");
    api.autoRelocate([picked]).then(report, fail);
  };

  return (
    <div
      className="dialog-backdrop"
      onMouseDown={(e) => e.target === e.currentTarget && onClose()}
    >
      <div
        className="dialog export-dialog missing-files"
        role="dialog"
        aria-label="Missing files"
      >
        <h2>Missing files</h2>
        <p className="muted">
          {missing.length === 0
            ? "Every track's file is where TuneOx expects it."
            : `${missing.length} ${missing.length === 1 ? "track's file isn't" : "tracks' files aren't"} where TuneOx expects. Moved them? Search the folder they're in now to find them all, or locate one by picking its file. Tags, cues and playlists stay.`}
        </p>
        {note && <p className="dialog-warning">{note}</p>}
        <ul className="missing-list">
          {missing.map((m) => (
            <li key={m.track_id}>
              <div>
                <div>{[m.title, m.artist].filter(Boolean).join(" · ")}</div>
                <div className="muted path" title={m.path}>
                  {m.path}
                </div>
              </div>
              <button onClick={() => locate(m)}>Locate file…</button>
            </li>
          ))}
        </ul>
        <div className="dialog-buttons">
          {missing.length > 0 && (
            <button onClick={search}>Search a folder…</button>
          )}
          <button className="primary" onClick={onClose}>
            Done
          </button>
        </div>
      </div>
    </div>
  );
}
