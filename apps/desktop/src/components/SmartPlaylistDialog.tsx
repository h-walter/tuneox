// Create a playlist, or edit a smart one's rules. A new one is plain (tracks
// added by hand) or smart: rules that pick collection tracks, or one playlist
// per genre, key and so on. Smart ones keep up as the collection changes.

import { useEffect, useState } from "react";
import { PLAYLIST_COLORS } from "../model";
import { api, type GroupField, type MyTag, type SmartField, type SmartOp, type SmartRule, type SmartRules } from "../api";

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
const EMPTY: [SmartOp, string] = ["empty", "is empty"];
const OPS: Record<string, [SmartOp, string][]> = {
  text: [
    ["contains", "contains"],
    ["is", "is"],
    ["is_not", "is not"],
    ["not_contains", "doesn't contain"],
    EMPTY,
  ],
  number: [
    ["between", "is between"],
    ["is", "is"],
    ["at_least", "is at least"],
    ["at_most", "is at most"],
    ["less_than", "is below"],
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
const opsFor = (f: SmartField) => {
  if (f === "bpm" || f === "year") return [...OPS.number, EMPTY];
  if (f === "key") return [...OPS.pick, EMPTY];
  return NUMBER.includes(f) ? OPS.number : f === "added" ? OPS.added : ["color", "format", "my_tag"].includes(f) ? OPS.pick : OPS.text;
};
/** What a smart folder can keep a playlist per value of. */
export const GROUP_FIELDS: [GroupField, string][] = [
  ["genre", "Genre"],
  ["artist", "Artist"],
  ["label", "Label"],
  ["key", "Key"],
  ["bpm", "BPM"],
  ["year", "Year"],
];
const FORMATS = ["mp3", "m4a", "flac", "wav", "aiff"];

/** What's wrong with a rule as filled in, if anything. */
export function ruleProblem(r: SmartRule): string | null {
  const name = FIELDS.find(([f]) => f === r.field)?.[1] ?? r.field;
  const value = r.value.trim();
  if (r.op === "empty") return null;
  if (r.op !== "between") return value ? null : `Fill in the ${name} rule, or remove it.`;
  const value2 = (r.value2 ?? "").trim();
  if (!value || !value2) return `Fill in both ends of the ${name} range, or remove the rule.`;
  return Number(value) > Number(value2) ? `The ${name} range is back to front: put the lower number first.` : null;
}

export function SmartPlaylistDialog({
  playlist,
  parent,
  myTags,
  onCreate,
  onGroup,
  onDone,
  onClose,
}: {
  /** The smart playlist to edit; omit to create a playlist. */
  playlist?: { id: number; name: string };
  parent?: number | null;
  myTags: MyTag[];
  /** Create a plain playlist. */
  onCreate: (name: string, parent: number | null) => void;
  /** Make a smart folder; no `name` for the usual "By Genre". */
  onGroup: (field: GroupField, name: string | undefined, parent: number | null) => void;
  /** A smart playlist was created or its rules saved. */
  onDone: (id: number, name: string) => void;
  onClose: () => void;
}) {
  const [name, setName] = useState(playlist?.name ?? "");
  const [smart, setSmart] = useState(playlist !== undefined);
  const [group, setGroup] = useState<GroupField | "">("");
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

  const usualName = smart && group ? `By ${GROUP_FIELDS.find(([f]) => f === group)?.[1]}` : "New playlist";
  const save = async () => {
    if (!smart || group) {
      if (smart && group) onGroup(group, name.trim() || undefined, parent ?? null);
      else onCreate(name.trim() || usualName, parent ?? null);
      return onClose();
    }
    const problem = rules.rules.map(ruleProblem).find(Boolean);
    if (problem) return setNote(problem);
    try {
      const saved = playlist
        ? await api.updateSmartPlaylist(playlist.id, rules)
        : await api.createSmartPlaylist(name.trim() || usualName, parent ?? null, rules);
      if (playlist && name.trim() && name.trim() !== playlist.name) await api.renamePlaylist(playlist.id, name.trim());
      onDone(saved.id, name.trim() || saved.name);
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
    if (r.field === "color")
      return (
        <>
          {choose(PLAYLIST_COLORS.map((c) => [c.name, c.name[0].toUpperCase() + c.name.slice(1)]))}
          {value && <span className="color-swatch" style={{ background: PLAYLIST_COLORS.find((c) => c.name === value)?.hex }} aria-hidden />}
        </>
      );
    if (r.field === "format") return choose(FORMATS.map((f) => [f, f.toUpperCase()]));
    if (r.field === "my_tag")
      return (
        <select value={value} onChange={(e) => set(e.target.value)}>
          <option value="">…</option>
          {myTags
            .filter((column) => column.parent_id == null)
            .map((column) => (
              <optgroup key={column.id} label={column.name}>
                {myTags
                  .filter((t) => t.parent_id === column.id)
                  .map((t) => (
                    <option key={t.id} value={String(t.id)}>
                      {t.name}
                    </option>
                  ))}
              </optgroup>
            ))}
        </select>
      );
    const numeric = NUMBER.includes(r.field) || r.op === "in_last_days";
    return (
      <input
        type={numeric ? "number" : r.field === "added" ? "date" : "text"}
        value={value}
        min={numeric ? 0 : undefined}
        max={r.field === "rating" ? 5 : undefined}
        placeholder={r.field === "key" ? "8A or Am" : r.field === "rating" ? "0–5" : ""}
        onChange={(e) => set(r.field === "rating" && Number(e.target.value) > 5 ? "5" : e.target.value)}
      />
    );
  };

  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog export-dialog smart-dialog" role="dialog" aria-label={playlist ? "Edit smart playlist" : "New playlist"}>
        <h2>{playlist ? "Edit smart playlist" : "New playlist"}</h2>
        <label className="dialog-field">
          <span>Name</span>
          <input
            value={name}
            placeholder={usualName}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && !e.nativeEvent.isComposing && save()}
            autoFocus={!playlist}
          />
        </label>
        {!playlist && (
          <label className="smart-toggle">
            <input type="checkbox" checked={smart} onChange={(e) => setSmart(e.target.checked)} />
            Smart: fills itself, and keeps up as you add and edit tracks
          </label>
        )}
        {!playlist && smart && (
          <label className="dialog-field">
            <span>Make</span>
            <select value={group} onChange={(e) => setGroup(e.target.value as GroupField | "")}>
              <option value="">one playlist that follows your rules</option>
              {GROUP_FIELDS.map(([f, label]) => (
                <option key={f} value={f}>
                  a playlist for each {f === "bpm" ? "BPM range" : label.toLowerCase()}
                </option>
              ))}
            </select>
          </label>
        )}
        {note && <p className="dialog-warning">{note}</p>}
        {smart && group && (
          <p className="muted">
            A folder of smart playlists, one per {group === "bpm" ? "BPM range" : group}. New tracks go into theirs by
            themselves, and a new {group === "bpm" ? "range" : group} gets its own playlist.
          </p>
        )}
        {smart && !group && (
          <>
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
                <select value={r.op} onChange={(e) =>
                    setRule(i, e.target.value === "empty" ? { op: "empty", value: "", value2: undefined } : { op: e.target.value as SmartOp })
                  }>
                  {opsFor(r.field).map(([op, label]) => (
                    <option key={op} value={op}>
                      {label}
                    </option>
                  ))}
                </select>
                {r.op !== "empty" && valueInput(r, i, "value")}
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
              <span className="muted nowrap">newest first</span>
            </label>
          </>
        )}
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
