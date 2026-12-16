// "Edit info" for one track or many: fields that differ across the tracks
// show as "Mixed", and only fields the user touches are saved.

import { useState } from "react";
import { PLAYLIST_COLORS, type TrackRow } from "../model";
import type { TrackColor } from "../api";

const FIELDS = [
  ["title", "Title"],
  ["artist", "Artist"],
  ["album", "Album"],
  ["genre", "Genre"],
  ["label", "Label"],
  ["remixer", "Remixer"],
  ["composer", "Composer"],
  ["comment", "Comment"],
  ["year", "Year"],
  ["track_number", "Track no."],
  ["bpm", "BPM"],
  ["key", "Key"],
] as const;

type Field = (typeof FIELDS)[number][0];
const NUMERIC: ReadonlySet<Field> = new Set(["year", "track_number"]);

/** What to change: a value, or null to clear the field; and the analysis lock. */
export type TrackChanges = Partial<Record<Field, string | number | null>> & {
  rating?: number;
  color?: TrackColor | null;
  analysis_locked?: boolean;
};

export function EditTracks({
  tracks,
  onStick,
  onSave,
  onCancel,
}: {
  tracks: TrackRow[];
  /** Tracks on a USB stick, whose library has no composer TuneOx writes. */
  onStick?: boolean;
  onSave: (changes: TrackChanges) => void;
  onCancel: () => void;
}) {
  const common = (field: Field): string | null => {
    const values = new Set(tracks.map((t) => String(t[field] ?? "")));
    return values.size === 1 ? [...values][0] : null;
  };
  const [values, setValues] = useState(() => Object.fromEntries(FIELDS.map(([f]) => [f, common(f) ?? ""])));
  const [touched, setTouched] = useState<Set<Field>>(new Set());
  const [problem, setProblem] = useState<string | null>(null);
  const allLocked = tracks.every((t) => t.analysis_locked);
  const [locked, setLocked] = useState(allLocked);
  // Rating and colour are picked, not typed: undefined while untouched.
  const [rating, setRating] = useState<number>();
  const [color, setColor] = useState<TrackColor | null>();
  const same = <T,>(of: (t: TrackRow) => T) => (tracks.every((t) => of(t) === of(tracks[0])) ? of(tracks[0]) : undefined);
  const shownRating = rating ?? same((t) => t.rating);
  const shownColor = color !== undefined ? color : same((t) => t.color);

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const changes: TrackChanges = {};
    for (const field of touched) {
      const text = values[field].trim();
      if (field === "title" && !text) return setProblem("A track needs a title.");
      if (field === "bpm") {
        const n = Number(text);
        if (text && !(n > 0 && n < 1000)) return setProblem("BPM must be a number, like 126.5.");
        changes.bpm = text ? n : null;
      } else if (NUMERIC.has(field)) {
        const n = Number(text);
        if (text && (!Number.isInteger(n) || n < 0 || (field === "year" && n > 9999))) {
          return setProblem(`${field === "year" ? "Year" : "Track no."} must be a whole number.`);
        }
        changes[field] = text ? n : null;
      } else {
        changes[field] = text || null;
      }
    }
    if (rating !== undefined) changes.rating = rating;
    if (color !== undefined) changes.color = color;
    if (locked !== allLocked) changes.analysis_locked = locked;
    onSave(changes);
  };

  const many = tracks.length > 1;
  return (
    <div className="dialog-backdrop" onMouseDown={onCancel}>
      <form className="dialog edit-tracks" onMouseDown={(e) => e.stopPropagation()} onSubmit={submit}>
        <h2>{many ? `Edit ${tracks.length} tracks` : `Edit "${tracks[0].title}"`}</h2>
        {many && <p>Only the fields you change are set on every track.</p>}
        {onStick && <p>Saved on the stick. The next sync brings it to your collection.</p>}
        <div className="edit-grid">
          {FIELDS.filter(([field]) => !(onStick && field === "composer")).map(([field, label], i) => (
            <label key={field} className={field === "comment" ? "wide" : undefined}>
              <span>{label}</span>
              <input
                value={values[field]}
                placeholder={
                  common(field) === null && !touched.has(field) ? "Mixed" : field === "key" ? "8A or Am" : ""
                }
                inputMode={NUMERIC.has(field) ? "numeric" : field === "bpm" ? "decimal" : undefined}
                autoFocus={i === (many ? 1 : 0)}
                onChange={(e) => {
                  setValues({ ...values, [field]: e.target.value });
                  setTouched(new Set(touched).add(field));
                  setProblem(null);
                }}
              />
            </label>
          ))}
          <label>
            <span>Rating</span>
            <select value={shownRating ?? ""} onChange={(e) => setRating(Number(e.target.value))}>
              {shownRating === undefined && <option value="">Mixed</option>}
              {[0, 1, 2, 3, 4, 5].map((n) => (
                <option key={n} value={n}>
                  {n ? "★".repeat(n) : "None"}
                </option>
              ))}
            </select>
          </label>
          <label>
            <span>Colour</span>
            <span className="edit-colour">
              <select value={shownColor === undefined ? "" : (shownColor ?? "none")} onChange={(e) => setColor(e.target.value === "none" ? null : (e.target.value as TrackColor))}>
                {shownColor === undefined && <option value="">Mixed</option>}
                <option value="none">None</option>
                {PLAYLIST_COLORS.map((c) => (
                  <option key={c.name} value={c.name}>
                    {c.name[0].toUpperCase() + c.name.slice(1)}
                  </option>
                ))}
              </select>
              {shownColor && <span className="color-swatch" style={{ background: PLAYLIST_COLORS.find((c) => c.name === shownColor)?.hex }} aria-hidden />}
            </span>
          </label>
        </div>
        <label className="edit-lock">
          <input type="checkbox" checked={locked} onChange={(e) => setLocked(e.target.checked)} /> Lock analysis: keep
          this BPM, key and beat grid when analysing, and don't let the grid be edited
        </label>
        {problem && <p className="edit-problem">{problem}</p>}
        <div className="dialog-buttons">
          <button type="button" onClick={onCancel}>
            Cancel
          </button>
          <button type="submit" className="primary" disabled={touched.size === 0 && locked === allLocked && rating === undefined && color === undefined}>
            Save
          </button>
        </div>
      </form>
    </div>
  );
}
