// The Explorer (rekordbox's Explorer node): browse the Music folder, the home
// folder and mounted volumes; preview audio files without adding them, add
// them to the collection, or load one onto a deck (which adds it first).

import { useEffect, useState, useSyncExternalStore } from "react";
import { run } from "../api";
import { beginTrackDrag } from "../decks/drag";
import { preview, previewFileToggle } from "../decks/preview";
import { toastError } from "../decks/toast";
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
  /** False when TuneOx can't read it as audio. */
  readable: boolean;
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
  const playing = useSyncExternalStore(preview.subscribe, () => preview.view);
  useEffect(() => {
    let current = true;
    run<Listing>("list_directory", path ? { path } : {}).then((l) => current && setListing(l), toastError);
    return () => {
      current = false;
    };
  }, [path, version]);
  const add = async (paths: string[]) => {
    const ids = await onAdd(paths);
    setVersion((v) => v + 1);
    return ids;
  };
  const idOf = async (f: AudioFile) => f.track_id ?? (await add([f.path]))[0];
  const load = async (f: AudioFile) => {
    const id = await idOf(f);
    if (id != null) onLoad(id);
  };
  const readable = listing?.files.filter((f) => f.readable) ?? [];
  const fresh = readable.filter((f) => f.track_id == null);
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
            {fresh.length === readable.length ? `Add all ${fresh.length}` : `Add the ${fresh.length} new`} to the collection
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
              <th className="play" />
              <th>Title</th>
              <th>Artist</th>
              <th>Album</th>
              <th className="narrow">BPM</th>
              <th className="narrow">Key</th>
              <th className="narrow">Time</th>
              <th className="actions" />
            </tr>
          </thead>
          <tbody>
            {listing.files.map((f) => (
              <tr
                key={f.path}
                title={f.path}
                className={f.readable ? undefined : "unreadable"}
                onMouseDown={(e) => {
                  if (!f.readable || (e.target as HTMLElement).closest("button")) return;
                  // Added to the collection only once it's dropped somewhere.
                  beginTrackDrag(
                    async () => [await idOf(f)].filter((id) => id != null),
                    [f.title, f.artist].filter(Boolean).join(" · "),
                    e.nativeEvent,
                  );
                }}
                onDoubleClick={() => f.readable && load(f)}
              >
                <td className="play">
                  {f.readable && (
                    <button
                      className={`preview-btn${playing.playing && playing.file === f.path ? " on" : ""}`}
                      title={playing.playing && playing.file === f.path ? "Stop" : "Preview (doesn't add it)"}
                      onClick={() => previewFileToggle(f.path)}
                    >
                      {playing.playing && playing.file === f.path ? "■" : "▶"}
                    </button>
                  )}
                </td>
                <td>{f.title}</td>
                <td>{f.artist}</td>
                <td>{f.album}</td>
                <td>{f.bpm?.toFixed(1)}</td>
                <td>{f.key}</td>
                <td>{f.duration_secs != null ? formatDuration(f.duration_secs) : ""}</td>
                <td className="actions">
                  {!f.readable ? (
                    "Can't be played"
                  ) : f.track_id == null ? (
                    <button className="link-button" onClick={() => add([f.path])}>
                      Add
                    </button>
                  ) : (
                    <span className="muted">In collection</span>
                  )}{" "}
                  {f.readable && (
                    <button className="link-button" title="Load onto a deck (adds it to the collection)" onClick={() => load(f)}>
                      Load
                    </button>
                  )}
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
