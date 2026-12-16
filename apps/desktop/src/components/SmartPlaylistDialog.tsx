// Create or edit a smart playlist: rules that pick collection tracks, kept up
// to date as the collection changes.

import { useEffect, useState } from "react";
import { api, type MyTag, type SmartField, type SmartOp, type SmartRule, type SmartRules } from "../api";

const FIELDS: [SmartField, string][] = [
  ["genre", "Genre"],
  ["artist", "Artist"],
  ["title", "Title"],
  ["album", "Album"],
  ["label", "Label"],
  ["remixer", "Remixer"],
  ["comment", "Comment"],
  ["bpm", "BPM"],
  ["key", "Key"],
  ["rating", "Rating"],
  ["color", "Colour"],
  ["year", "Year"],
  ["plays", "Plays"],
  ["added", "Date added"],
  ["format", "Format"],
  ["my_tag", "My Tag"],
];
const NUMBER: SmartField[] = ["bpm", "rating", "year", "plays"];
const OPS: Record<string, [SmartOp, string][]> = {
  text: [
    ["contains", "contains"],
    ["is", "is"],
    ["is_not", "is not"],
    ["not_contains", "doesn't contain"],
  ],
  number: [
    ["between", "is between"],
    ["is", "is"],
    ["at_least", "is at least"],
    ["at_most", "is at most"],
    ["is_not", "is not"],
  ],
  added: [
    ["in_last_days", "in the last … days"],
    ["at_least", "on or after"],
    ["at_most", "on or before"],
  ],
  pick: [
    ["is", "is"],
    ["is_not", "is not"],
  ],
};
const opsFor = (f: SmartField) =>
  NUMBER.includes(f) ? OPS.number : f === "added" ? OPS.added : ["key", "color", "format", "my_tag"].includes(f) ? OPS.pick : OPS.text;
const COLOURS = ["pink", "red", "orange", "yellow", "green", "aqua", "blue", "purple"];
const FORMATS = ["mp3", "m4a", "flac", "wav", "aiff"];

/** What's wrong with a rule as filled in, if anything. */
export function ruleProblem(r: SmartRule): string | null {
  const name = FIELDS.find(([f]) => f === r.field)?.[1] ?? r.field;
  const value = r.value.trim();
  if (r.op !== "between") return value ? null : `Fill in the ${name} rule, or remove it.`;
  const value2 = (r.value2 ?? "").trim();
  if (!value || !value2) return `Fill in both ends of the ${name} range, or remove the rule.`;
  return Number(value) > Number(value2) ? `The ${name} range is back to front: put the lower number first.` : null;
}

export function SmartPlaylistDialog({
  playlist,
  parent,
  myTags,
  onDone,
  onClose,
}: {
  /** The smart playlist to edit; omit to create one. */
  playlist?: { id: number; name: string };
  parent?: number | null;
  myTags: MyTag[];
  onDone: (id: number) => void;
  onClose: () => void;
}) {
  const [name, setName] = useState(playlist?.name ?? "New smart playlist");
  const [rules, setRules] = useState<SmartRules>({
    rules: [{ field: "genre", op: "contains", value: "" }],
    any: false,
  });
  const [note, setNote] = useState<string | null>(null);
  useEffect(() => {
    if (!playlist) return;
    api.smartPlaylist(playlist.id).then((r) => {
      if (r) setRules(r);
      else setNote("These rules came from rekordbox and TuneOx can't read them. Set new ones here.");
    });
  }, [playlist]);

  const setRule = (i: number, change: Partial<SmartRule>) =>
    setRules((r) => ({ ...r, rules: r.rules.map((x, k) => (k === i ? { ...x, ...change } : x)) }));
  const setField = (i: number, field: SmartField) => setRule(i, { field, op: opsFor(field)[0][0], value: "", value2: undefined });

  const save = async () => {
    const problem = rules.rules.map(ruleProblem).find(Boolean);
    if (problem) return setNote(problem);
    try {
      const saved = playlist
        ? await api.updateSmartPlaylist(playlist.id, rules)
        : await api.createSmartPlaylist(name.trim() || "Smart playlist", parent ?? null, rules);
      if (playlist && name.trim() && name.trim() !== playlist.name) await api.renamePlaylist(playlist.id, name.trim());
      onDone(saved.id);
      onClose();
    } catch (e) {
      setNote(String(e));
    }
  };

  const valueInput = (r: SmartRule, i: number, which: "value" | "value2") => {
    const value = (which === "value" ? r.value : r.value2) ?? "";
    const set = (v: string) => setRule(i, { [which]: v });
    const choose = (options: [string, string][]) => (
      <select value={value} onChange={(e) => set(e.target.value)}>
        <option value="">…</option>
        {options.map(([v, label]) => (
          <option key={v} value={v}>
            {label}
          </option>
        ))}
      </select>
    );
    if (r.field === "color") return choose(COLOURS.map((c) => [c, c]));
    if (r.field === "format") return choose(FORMATS.map((f) => [f, f.toUpperCase()]));
    if (r.field === "my_tag")
      return choose(myTags.filter((t) => t.parent_id != null).map((t) => [String(t.id), t.name]));
    const numeric = NUMBER.includes(r.field) || r.op === "in_last_days";
    return (
      <input
        type={numeric ? "number" : r.field === "added" ? "date" : "text"}
        value={value}
        placeholder={r.field === "key" ? "8A or Am" : ""}
        onChange={(e) => set(e.target.value)}
      />
    );
  };

  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog export-dialog smart-dialog" role="dialog" aria-label="Smart playlist">
        <h2>{playlist ? "Edit smart playlist" : "New smart playlist"}</h2>
        <label className="dialog-field">
          <span>Name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} autoFocus={!playlist} />
        </label>
        {note && <p className="dialog-warning">{note}</p>}
        <p className="muted">
          Tracks matching{" "}
          <select value={rules.any ? "any" : "all"} onChange={(e) => setRules({ ...rules, any: e.target.value === "any" })}>
            <option value="all">all</option>
            <option value="any">any</option>
          </select>{" "}
          of these rules. It updates itself as your collection changes.
        </p>
        {rules.rules.map((r, i) => (
          <div key={i} className="smart-rule">
            <select value={r.field} onChange={(e) => setField(i, e.target.value as SmartField)}>
              {FIELDS.map(([f, label]) => (
                <option key={f} value={f}>
                  {label}
                </option>
              ))}
            </select>
            <select value={r.op} onChange={(e) => setRule(i, { op: e.target.value as SmartOp })}>
              {opsFor(r.field).map(([op, label]) => (
                <option key={op} value={op}>
                  {label}
                </option>
              ))}
            </select>
            {valueInput(r, i, "value")}
            {r.op === "between" && <>and {valueInput(r, i, "value2")}</>}
            <button
              className="link-button"
              aria-label="Remove rule"
              onClick={() => setRules({ ...rules, rules: rules.rules.filter((_, k) => k !== i) })}
            >
              ✕
            </button>
          </div>
        ))}
        <button
          className="link-button"
          onClick={() => setRules({ ...rules, rules: [...rules.rules, { field: "bpm", op: "between", value: "", value2: "" }] })}
        >
          + Add rule
        </button>
        <label className="dialog-field">
          <span>Limit</span>
          <input
            type="number"
            min={1}
            placeholder="no limit"
            value={rules.limit ?? ""}
            onChange={(e) => setRules({ ...rules, limit: e.target.value ? Number(e.target.value) : undefined })}
          />
          <span className="muted">newest first</span>
        </label>
        <div className="dialog-buttons">
          <button onClick={onClose}>Cancel</button>
          <button className="primary" onClick={save}>
            {playlist ? "Save" : "Create"}
          </button>
        </div>
      </div>
    </div>
  );
}
