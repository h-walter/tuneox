// A track's artwork (from its audio file's tags, or rekordbox's copy on a USB
// stick), or an empty square when it has none. Fetched once per track, and
// again after the library changes.

import { useEffect, useState } from "react";
import { onLibraryChanged, run } from "../api";
import { ISSUE_COMMANDS } from "../model";

// ponytail: keeps the last 400 tracks' images (full size, as data URLs);
// downscale in the backend if memory shows up while scrolling big libraries.
const cache = new Map<number, Promise<string | null>>();
const CACHED = 400;

// An agent may have set artwork (or undone it): fetch again.
const shown = new Set<() => void>();
onLibraryChanged((command) => {
  if (!ISSUE_COMMANDS.has(command)) forgetArtwork();
});

/** Fetches every image again, e.g. after artwork was set or undone. */
export function forgetArtwork(): void {
  cache.clear();
  shown.forEach((refresh) => refresh());
}

function artwork(trackId: number) {
  let url = cache.get(trackId);
  if (url) {
    cache.delete(trackId); // most recently used goes last
  } else {
    if (cache.size >= CACHED) cache.delete(cache.keys().next().value!);
    url = run<{ media_type: string | null; data_base64: string | null }>("get_artwork", { track_id: trackId })
      .then((a) => (a.data_base64 ? `data:${a.media_type ?? "image/jpeg"};base64,${a.data_base64}` : null))
      .catch(() => null);
  }
  cache.set(trackId, url);
  return url;
}

export function Artwork({ trackId, className }: { trackId: number | null; className: string }) {
  const [url, setUrl] = useState<string | null>(null);
  const [changes, setChanges] = useState(0);
  useEffect(() => {
    const refresh = () => setChanges((n) => n + 1);
    shown.add(refresh);
    return () => void shown.delete(refresh);
  }, []);
  useEffect(() => {
    setUrl(null);
    if (trackId === null) return;
    let current = true;
    artwork(trackId).then((u) => current && setUrl(u));
    return () => {
      current = false;
    };
  }, [trackId, changes]);
  return <div className={`artwork ${className}`}>{url && <img src={url} alt="" draggable={false} />}</div>;
}

/** A playlist's artwork: its first track's that has some (as rekordbox shows), or nothing. */
export function PlaylistArtwork({ playlistId, trackCount }: { playlistId: number; trackCount: number }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    setUrl(null);
    let current = true;
    run<{ media_type: string | null; data_base64: string | null }>("get_playlist_artwork", { id: playlistId })
      .then((a) => current && setUrl(a.data_base64 ? `data:${a.media_type ?? "image/jpeg"};base64,${a.data_base64}` : null))
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [playlistId, trackCount]);
  return url ? (
    <div className="artwork playlist-artwork">
      <img src={url} alt="" draggable={false} />
    </div>
  ) : null;
}
