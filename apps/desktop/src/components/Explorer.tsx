// The Explorer (rekordbox's Explorer node): browse the Music folder, the home
// folder and mounted volumes; preview audio files without adding them, add
// them to the collection, or load one onto a deck (which adds it first).

import { useEffect, useState } from "react";
import { run } from "../api";
import { toast } from "../decks/toast";
import { formatDuration } from "../model";

interface Folder {
  name: string;
  path: string;
}
interface AudioFile {
  path: string;
  name: string;
  title: string;
  artist: string | null;
  album: string | null;
  bpm: number | null;
  key: string | null;
  duration_secs: number | null;
  track_id: number | null;
}
interface Listing {
  path: string | null;
  parent: string | null;
  folders: Folder[];
  files: AudioFile[];
}

interface Props {
  path: string | null;
  onOpen: (path: string | null) => void;
  /** Adds files to the collection (add_files); resolves to their track IDs. */
  onAdd: (paths: string[]) => Promise<number[]>;
  onLoad: (trackId: number) => void;
}

export function Explorer({ path, onOpen, onAdd, onLoad }: Props) {
  const [listing, setListing] = useState<Listing | null>(null);
  const [version, setVersion] = useState(0);
  useEffect(() => {
    let current = true;
    run<Listing>("list_directory", path ? { path } : {}).then((l) => current && setListing(l), toast);
    return () => {
      current = false;
    };
  }, [path, version]);
  const add = async (paths: string[]) => {
    const ids = await onAdd(paths);
    setVersion((v) => v + 1);
    return ids;
  };
  const load = async (f: AudioFile) => {
    const id = f.track_id ?? (await add([f.path]))[0];
    if (id != null) onLoad(id);
  };
  const fresh = listing?.files.filter((f) => f.track_id == null) ?? [];
  if (!listing) return <p className="muted explorer-empty">Reading…</p>;
  return (
    <div className="explorer">
      <div className="explorer-bar">
        <button className="link-button" disabled={!listing.path} onClick={() => onOpen(listing.parent)}>
          ↑ Up
        </button>
        <span className="muted explorer-path" title={listing.path ?? ""}>
          {listing.path ?? "Places"}
        </span>
        {fresh.length > 0 && (
          <button className="link-button" onClick={() => add(fresh.map((f) => f.path))}>
            {fresh.length === listing.files.length ? `Add all ${fresh.length}` : `Add the ${fresh.length} new`} to the collection
          </button>
        )}
      </div>
      <ul className="explorer-list">
        {listing.folders.map((f) => (
          <li key={f.path}>
            <button className="explorer-folder" onClick={() => onOpen(f.path)} title={f.path}>
              ▸ {f.name}
            </button>
          </li>
        ))}
      </ul>
      {listing.files.length > 0 && (
        <table className="explorer-files">
          <thead>
            <tr>
              <th />
              <th>Title</th>
              <th>Artist</th>
              <th>Album</th>
              <th>BPM</th>
              <th>Key</th>
              <th>Time</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {listing.files.map((f) => (
              <tr key={f.path} title={f.path} onDoubleClick={() => load(f)}>
                <td>
                  <button
                    className="preview-btn"
                    title="Preview (doesn't add it)"
                    onClick={() => run("preview_file", { path: f.path }).catch(toast)}
                  >
                    ▶
                  </button>
                </td>
                <td>{f.title}</td>
                <td>{f.artist}</td>
                <td>{f.album}</td>
                <td>{f.bpm?.toFixed(1)}</td>
                <td>{f.key}</td>
                <td>{f.duration_secs != null ? formatDuration(f.duration_secs) : ""}</td>
                <td>
                  {f.track_id == null ? (
                    <button className="link-button" onClick={() => add([f.path])}>
                      Add
                    </button>
                  ) : (
                    <span className="muted">In collection</span>
                  )}{" "}
                  <button className="link-button" title="Load onto a deck (adds it to the collection)" onClick={() => load(f)}>
                    Load
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {listing.folders.length === 0 && listing.files.length === 0 && (
        <p className="muted explorer-empty">No folders or audio files here.</p>
      )}
    </div>
  );
}
