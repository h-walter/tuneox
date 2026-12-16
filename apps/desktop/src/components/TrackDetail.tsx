import { useEffect, useRef, useState } from "react";
import { Artwork } from "./Artwork";
import { RelatedTracks } from "./RelatedTracks";
import type { TrackRow } from "../model";
import { api, type Cue, type TrackDetails } from "../api";
import { useDeck, useMixer } from "../decks/hooks";
import { camelot, formatDuration, formatPosition } from "../model";

/** Waits for a deck's cue or A-GAIN edit to reach the library before reading it again. */
const EDIT_SETTLE_MS = 300;

export function TrackDetail({
  trackId,
  version,
  onEdit,
  rowOf,
}: {
  trackId: number | null;
  /** Library rows by ID, for Related Tracks; omit to leave it out (a stick's tracks). */
  rowOf?: (id: number) => TrackRow | undefined;
  /** Bumped when the track's tags change, to read them again. */
  version?: number;
  onEdit?: () => void;
}) {
  const [details, setDetails] = useState<TrackDetails | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Cue and A-GAIN edits made on a deck holding this track change what the
  // library has: read it again once they've settled.
  const decks = [useDeck(1).state, useDeck(2).state, useDeck(3).state, useDeck(4).state];
  const mixer = useMixer();
  const edits = decks
    .map((d, i) => (d.track_id === trackId ? JSON.stringify([d.hot_cues, d.memory_cues, mixer.channels[i].auto_gain_db]) : ""))
    .join("|");
  const shownFor = useRef<number | null>(null);
  const shownVersion = useRef(version);

  useEffect(() => {
    if (trackId == null) {
      setDetails(null);
      shownFor.current = null;
      return;
    }
    let current = true;
    const fetch = () =>
      api
        .track(trackId)
        .then((d) => current && (setDetails(d), setError(null)))
        .catch((e) => current && setError(String(e)));
    // A new selection or changed tags (saved already) load at once; a deck's
    // edit to the shown track takes a moment to be saved.
    const same = shownFor.current === trackId;
    if (!same || shownVersion.current !== version) fetch();
    shownFor.current = trackId;
    shownVersion.current = version;
    const timer = same ? setTimeout(fetch, EDIT_SETTLE_MS) : undefined;
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [trackId, edits, version]);

  if (trackId == null) {
    return <aside className="detail detail-empty">Select a track to see its cues and beat grid.</aside>;
  }
  if (error) return <aside className="detail detail-empty">{error}</aside>;
  if (!details || details.track.id !== trackId) return <aside className="detail" />;

  const { track, cues, beat_grid } = details;
  const facts: [string, string | number | null][] = [
    ["BPM", track.bpm?.toFixed(2) ?? null],
    ["Key", track.key ? `${camelot(track.key)} · ${track.key}` : null],
    ["Time", formatDuration(track.duration_secs) || null],
    ["Genre", track.genre],
    ["Label", track.label],
    ["Year", track.year],
    ["Plays", track.play_count || null],
    ["Auto gain", track.auto_gain_db != null ? `${track.auto_gain_db >= 0 ? "+" : ""}${track.auto_gain_db.toFixed(1)} dB` : null],
    [
      "Format",
      [track.file_type?.toUpperCase(), track.bit_depth && `${track.bit_depth}-bit`, track.sample_rate && `${(track.sample_rate / 1000).toFixed(1)} kHz`]
        .filter(Boolean)
        .join(" · ") || null,
    ],
  ];

  return (
    <aside className="detail">
      <Artwork trackId={track.id} className="detail-art" />
      {onEdit && (
        <button className="link-button detail-edit" onClick={onEdit} title="Edit title, artist, genre… (⌘I)">
          Edit
        </button>
      )}
      <div className="detail-title">{track.title}</div>
      <div className="detail-artist">{track.artist ?? "Unknown artist"}</div>
      {track.album && <div className="detail-album">{track.album}</div>}

      <dl className="facts">
        {facts
          .filter(([, value]) => value != null && value !== "")
          .map(([label, value]) => (
            <div key={label} className={label === "Format" ? "wide" : undefined}>
              <dt>{label}</dt>
              <dd>{value}</dd>
            </div>
          ))}
      </dl>

      {rowOf && <RelatedTracks trackId={track.id} rowOf={rowOf} version={version} />}

      <section>
        <h3>Beat grid</h3>
        {beat_grid ? (
          <p className="grid-summary">
            {beat_grid.beats.toLocaleString()} beats ·{" "}
            {beat_grid.constant_bpm != null ? `${beat_grid.constant_bpm.toFixed(2)} BPM` : "variable tempo"} · first beat at{" "}
            {formatPosition(beat_grid.first_beat_us)}
          </p>
        ) : (
          <p className="muted">Not analyzed yet.</p>
        )}
      </section>

      <section>
        <h3>Cues {cues.length > 0 && <span className="muted">{cues.length}</span>}</h3>
        {cues.length === 0 ? <p className="muted">No cues.</p> : <ul className="cues">{cues.map(cueRow)}</ul>}
      </section>

      <section>
        <h3>File</h3>
        <p className="path" title={track.path}>
          {track.path}
        </p>
      </section>
    </aside>
  );
}

function cueRow(cue: Cue, index: number) {
  const hot = cue.hot_cue != null;
  const loop = cue.end_us != null;
  const label = hot ? String.fromCharCode(65 + cue.hot_cue!) : loop ? "LOOP" : "MEM";
  return (
    <li key={index} className="cue">
      <span className={`cue-badge ${hot ? "hot" : "memory"}${loop ? " loop" : ""}`}>{label}</span>
      <span className="mono">{formatPosition(cue.start_us)}</span>
      {loop && <span className="muted mono">{((cue.end_us! - cue.start_us) / 1e6).toFixed(2)} s loop</span>}
      {cue.comment && <span className="cue-comment">{cue.comment}</span>}
    </li>
  );
}
