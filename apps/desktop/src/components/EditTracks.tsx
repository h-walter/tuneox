// "Edit info" for one track or many: fields that differ across the tracks
// show as "Mixed", and only fields the user touches are saved.

import { useEffect, useState } from "react";
import type { TrackRow } from "../model";

const FIELDS = [
  ["title", "Title"],
  ["artist", "Artist"],
  ["album", "Album"],
  ["genre", "Genre"],
  ["label", "Label"],
  ["remixer", "Remixer"],
  ["comment", "Comment"],
  ["year", "Year"],
  ["track_number", "Track no."],
] as const;

type Field = (typeof FIELDS)[number][0];
const NUMERIC: ReadonlySet<Field> = new Set(["year", "track_number"]);

/** What to change: a value, or null to clear the field. */
export type TrackChanges = Partial<Record<Field, string | number | null>>;

export function EditTracks({
  tracks,
  onSave,
  onCancel,
}: {
  tracks: TrackRow[];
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

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onCancel();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const changes: TrackChanges = {};
    for (const field of touched) {
      const text = values[field].trim();
      if (field === "title" && !text) return setProblem("A track needs a title.");
      if (NUMERIC.has(field)) {
        const n = Number(text);
        if (text && (!Number.isInteger(n) || n < 0 || (field === "year" && n > 9999))) {
          return setProblem(`${field === "year" ? "Year" : "Track no."} must be a whole number.`);
        }
        changes[field] = text ? n : null;
      } else {
        changes[field] = text || null;
      }
    }
    onSave(changes);
  };

  const many = tracks.length > 1;
  return (
    <div className="dialog-backdrop" onMouseDown={onCancel}>
      <form className="dialog edit-tracks" onMouseDown={(e) => e.stopPropagation()} onSubmit={submit}>
        <h2>{many ? `Edit ${tracks.length} tracks` : `Edit "${tracks[0].title}"`}</h2>
        {many && <p>Only the fields you change are set on every track.</p>}
        <div className="edit-grid">
          {FIELDS.map(([field, label], i) => (
            <label key={field} className={field === "comment" ? "wide" : undefined}>
              <span>{label}</span>
              <input
                value={values[field]}
                placeholder={common(field) === null && !touched.has(field) ? "Mixed" : ""}
                inputMode={NUMERIC.has(field) ? "numeric" : undefined}
                autoFocus={i === (many ? 1 : 0)}
                onChange={(e) => {
                  setValues({ ...values, [field]: e.target.value });
                  setTouched(new Set(touched).add(field));
                  setProblem(null);
                }}
              />
            </label>
          ))}
        </div>
        {problem && <p className="edit-problem">{problem}</p>}
        <div className="dialog-buttons">
          <button type="button" onClick={onCancel}>
            Cancel
          </button>
          <button type="submit" className="primary" disabled={touched.size === 0}>
            Save
          </button>
        </div>
      </form>
    </div>
  );
}
