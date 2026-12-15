// Related Tracks (rekordbox's panel of that name): collection tracks that go
// with the selected one, by a rule set. Drag one to a deck or playlist, or
// double-click it to load it.

import { useEffect, useState } from "react";
import { api, type RelatedRule, type RelatedRuleSet } from "../api";
import { loadToFreeDeck } from "../decks/actions";
import { beginTrackDrag } from "../decks/drag";
import { keyLabel, type TrackRow } from "../model";
import { settings } from "../decks/settings";

const SHOWN = 50;
const PICKED = "tuneox.related-set";

/** Every rule, as the editor offers it. */
const RULES: [RelatedRule["field"], string][] = [
  ["key", "Key"],
  ["bpm", "BPM"],
  ["artist", "Artist"],
  ["genre", "Genre"],
  ["label", "Label"],
  ["color", "Colour"],
  ["comment", "Comment"],
  ["composer", "Composer"],
  ["remixer", "Remixer"],
  ["year", "Year"],
  ["date_added", "Date added"],
  ["format", "Format"],
  ["rating", "Rating"],
  ["history", "Played together"],
  ["my_tag", "Shares a My Tag"],
];

export function RelatedTracks({
  trackId,
  rowOf,
  version,
}: {
  trackId: number;
  rowOf: (id: number) => TrackRow | undefined;
  /** Bumped when the track's tags change. */
  version?: number;
}) {
  const [setName, setSetName] = useState(() => localStorage.getItem(PICKED));
  const [sets, setSets] = useState<RelatedRuleSet[]>([]);
  const [used, setUsed] = useState<RelatedRuleSet | null>(null);
  const [found, setFound] = useState<{ track_id: number; matched: number }[]>([]);
  const [editing, setEditing] = useState<RelatedRuleSet | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let current = true;
    api
      .relatedTracks(trackId, setName)
      .then((r) => {
        if (!current) return;
        setSets(r.rule_sets);
        setUsed(r.rule_set);
        setFound(r.tracks);
        setError(null);
      })
      .catch((e) => current && setError(String(e)));
    return () => {
      current = false;
    };
  }, [trackId, setName, sets.length, version]);

  const pick = (name: string) => {
    localStorage.setItem(PICKED, name);
    setSetName(name);
    setEditing(null);
  };

  const toggle = (field: RelatedRule["field"]) =>
    setEditing((s) => {
      if (!s) return s;
      const has = s.rules.some((r) => r.field === field);
      const fresh: RelatedRule =
        field === "bpm"
          ? { field, percent: 6 }
          : field === "key"
            ? { field, compatible: true }
            : field === "date_added"
              ? { field, days: 30 }
              : ({ field } as RelatedRule);
      return { ...s, rules: has ? s.rules.filter((r) => r.field !== field) : [...s.rules, fresh] };
    });
  const change = (rule: RelatedRule) =>
    setEditing((s) => s && { ...s, rules: s.rules.map((r) => (r.field === rule.field ? rule : r)) });
  const save = () =>
    editing &&
    api.saveRelatedTracksRule(editing).then(
      (r) => {
        setSets(r.rule_sets);
        setEditing(null);
        setUsed(editing);
        setSetName(editing.name);
        api.relatedTracks(trackId, editing.name).then((x) => setFound(x.tracks));
      },
      (e) => setError(String(e)),
    );

  return (
    <section className="related">
      <h3>
        Related tracks {found.length > 0 && <span className="muted">{found.length}</span>}
        <select value={used?.name ?? ""} onChange={(e) => pick(e.target.value)} aria-label="Rule set">
          {sets.map((s) => (
            <option key={s.name}>{s.name}</option>
          ))}
        </select>
        <button className="link-button" onClick={() => setEditing(editing ? null : used)}>
          {editing ? "Close" : "Rules"}
        </button>
      </h3>
      {error && <p className="muted">{error}</p>}
      {editing && (
        <div className="related-rules">
          {RULES.map(([field, label]) => {
            const rule = editing.rules.find((r) => r.field === field);
            return (
              <label key={field}>
                <input type="checkbox" checked={!!rule} onChange={() => toggle(field)} /> {label}
                {rule?.field === "bpm" && (
                  <>
                    {" ±"}
                    <input
                      type="number"
                      min={0}
                      max={50}
                      value={rule.percent}
                      onChange={(e) => change({ field: "bpm", percent: Number(e.target.value) })}
                    />
                    %
                  </>
                )}
                {rule?.field === "date_added" && (
                  <>
                    {" within "}
                    <input
                      type="number"
                      min={0}
                      max={3650}
                      value={rule.days}
                      onChange={(e) => change({ field: "date_added", days: Number(e.target.value) })}
                    />
                    {" days"}
                  </>
                )}
                {rule?.field === "key" && (
                  <select
                    value={rule.compatible ? "compatible" : "same"}
                    onChange={(e) => change({ field: "key", compatible: e.target.value === "compatible" })}
                  >
                    <option value="same">same</option>
                    <option value="compatible">compatible</option>
                  </select>
                )}
              </label>
            );
          })}
          <label>
            <input type="checkbox" checked={editing.any} onChange={(e) => setEditing({ ...editing, any: e.target.checked })} />{" "}
            Any rule (not all)
          </label>
          <button onClick={save}>Save "{editing.name}"</button>
        </div>
      )}
      {!editing && found.length === 0 && !error && <p className="muted">No related tracks.</p>}
      {!editing && (
        <ul className="related-list">
          {found.slice(0, SHOWN).flatMap(({ track_id }) => {
            const row = rowOf(track_id);
            if (!row) return [];
            const label = [row.title, row.artist].filter(Boolean).join(" · ");
            return [
              <li
                key={track_id}
                title="Drag to a deck or playlist, or double-click to load"
                onMouseDown={(e) => beginTrackDrag([track_id], label, e.nativeEvent)}
                onDoubleClick={() => loadToFreeDeck(track_id)}
              >
                <span className="related-title">{label}</span>
                <span className="mono muted">{row.bpm?.toFixed(1)}</span>
                <span className="mono muted">{keyLabel(row.key, settings.get().keyFormat)}</span>
              </li>,
            ];
          })}
        </ul>
      )}
    </section>
  );
}
