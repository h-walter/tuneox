// Duplicate tracks (same artist and title, about the same length) and
// playlists with the same tracks. Merging keeps one copy, moves the others'
// playlist entries, plays and My Tags to it, and puts the others in the trash.

import { api, type DuplicateGroup, type Playlist, type Track } from "../api";

export function DuplicatesDialog({
  groups,
  playlistGroups,
  tracks,
  playlists,
  onMerged,
  onClose,
}: {
  groups: DuplicateGroup[];
  playlistGroups: number[][];
  tracks: Map<number, Track>;
  playlists: Playlist[];
  onMerged: (count: number) => void;
  onClose: () => void;
}) {
  const describe = (id: number) => {
    const t = tracks.get(id);
    if (!t) return `#${id}`;
    const quality = [t.file_type?.toUpperCase(), t.bitrate && `${t.bitrate} kbps`].filter(Boolean).join(" ");
    return `${quality} · ${t.path.split("/").slice(-2).join("/")}`;
  };
  const merge = async (list: DuplicateGroup[]) => {
    const { trashed } = await api.mergeDuplicateTracks(list);
    onMerged(trashed);
  };
  const playlistName = (id: number) => playlists.find((p) => p.id === id)?.name ?? `#${id}`;

  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog export-dialog duplicates" role="dialog" aria-label="Duplicates">
        <h2>Duplicates</h2>
        {groups.length === 0 && playlistGroups.length === 0 && <p className="muted">No duplicates.</p>}
        {groups.length > 0 && (
          <p className="muted">
            Merging keeps the copy marked "keep" (lossless, then highest bitrate) and gives it the others' playlist
            entries, plays and My Tags. The others go to the trash; their files stay on disk.
          </p>
        )}
        <ul className="missing-list">
          {groups.map((g) => {
            const t = tracks.get(g.keep);
            return (
              <li key={g.keep}>
                <div>
                  <div>{[t?.title, t?.artist].filter(Boolean).join(" · ")}</div>
                  <div className="muted path">keep: {describe(g.keep)}</div>
                  {g.others.map((o) => (
                    <div key={o} className="muted path">
                      merge: {describe(o)}
                    </div>
                  ))}
                </div>
                <button onClick={() => merge([g])}>Merge</button>
              </li>
            );
          })}
        </ul>
        {playlistGroups.length > 0 && (
          <>
            <h3>Playlists with the same tracks</h3>
            <ul className="missing-list">
              {playlistGroups.map((g) => (
                <li key={g[0]}>{g.map(playlistName).join(" = ")}</li>
              ))}
            </ul>
          </>
        )}
        <div className="dialog-buttons">
          {groups.length > 1 && <button onClick={() => merge(groups)}>Merge all</button>}
          <button className="primary" onClick={onClose}>
            Done
          </button>
        </div>
      </div>
    </div>
  );
}
