// rekordbox's EDIT mode: the track as bar blocks over its waveform. Select
// bars (shift-click for a range), delete, duplicate, copy/paste or move them;
// Save stores the arrangement (`set_track_edit`) and Render writes it to a
// new file and adds it to the collection (`render_edit`). The audio file
// itself is never changed.

import { useEffect, useMemo, useState } from "react";
import { api, run, type TrackEdit } from "../api";
import { toast, toastError } from "../decks/toast";
import { duplicate, move, paste, remove, toBlocks, toSegments, type Block } from "../edit/model";

export function EditModeDialog({ trackId, title, onRendered, onClose }: {
  trackId: number;
  title: string;
  onRendered: () => void;
  onClose: () => void;
}) {
  const [edit, setEdit] = useState<TrackEdit | null>(null);
  const [blocks, setBlocks] = useState<Block[]>([]);
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [anchor, setAnchor] = useState(0);
  const [clip, setClip] = useState<Block[]>([]);
  const [heights, setHeights] = useState<number[]>([]);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    api.trackEdit(trackId).then((e) => {
      setEdit(e);
      setBlocks(toBlocks(e.edit.segments, barPosition(e)));
    }, (e) => (toastError(e), onClose()));
    // A whole-track overview, drawn under each bar.
    run<{ columns: number; bytes_per_column: number; data_base64: string }>("get_waveform", {
      track_id: trackId,
      style: "blue",
      resolution: "preview",
    }).then((w) => {
      const bytes = Uint8Array.from(atob(w.data_base64), (c) => c.charCodeAt(0));
      setHeights(Array.from({ length: w.columns }, (_, i) => bytes[i * w.bytes_per_column] / 255));
    }, () => {});
    // Not on onClose: callers pass a fresh arrow each render.
  }, [trackId]);

  const beatUs = useMemo(() => (edit ? beatTime(edit) : () => 0), [edit]);
  const lengthUs = edit?.beats.length ? beatUs(edit.beats.length) : 1;

  const change = ([next, sel]: [Block[], Set<number>]) => {
    setBlocks(next);
    setSelected(sel);
  };
  const click = (i: number, shift: boolean) => {
    if (shift) {
      const [a, b] = [Math.min(anchor, i), Math.max(anchor, i)];
      setSelected(new Set(Array.from({ length: b - a + 1 }, (_, k) => a + k)));
    } else {
      setSelected(new Set([i]));
      setAnchor(i);
    }
  };
  const at = selected.size ? Math.max(...selected) + 1 : blocks.length;
  const save = async () => {
    if (blocks.length === 0) return toastError("The edit needs at least one bar");
    const saved = await api.setTrackEdit(trackId, toSegments(blocks)).catch((e) => (toastError(e), null));
    if (saved) setEdit(saved);
    return saved;
  };
  const render = async () => {
    setBusy(true);
    try {
      if (!(await save())) return;
      const r = await api.renderEdit(trackId);
      toast(`Rendered ${Math.round(r.duration_secs)} s to ${r.path.split("/").pop()} · added to the collection`);
      onRendered();
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };
  const reset = async () => {
    const e = await api.clearTrackEdit(trackId).catch((e) => (toastError(e), null));
    if (!e) return;
    setEdit(e);
    setBlocks(toBlocks(e.edit.segments, barPosition(e)));
    setSelected(new Set());
  };
  const editedBeats = blocks.reduce((n, b) => n + b.beats, 0);
  const bpm = edit?.beats[0] ? edit.beats[0].bpm_centi / 100 : 0;

  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog export-dialog edit-mode" role="dialog" aria-label="Edit mode">
        <h2>EDIT · {title}</h2>
        <p className="muted">
          Click a bar, shift-click for a range. {Math.ceil(editedBeats / 4)} bars
          {bpm ? ` · ${clock((editedBeats * 60) / bpm)}` : ""}. The original file isn't changed.
        </p>
        <div className="edit-blocks">
          {blocks.map((b, i) => {
            const from = beatUs(b.start) / lengthUs;
            const to = beatUs(b.start + b.beats) / lengthUs;
            const cols = heights.slice(Math.floor(from * heights.length), Math.ceil(to * heights.length));
            return (
              <button
                key={i}
                type="button"
                className={`edit-block${selected.has(i) ? " on" : ""}`}
                style={{ flexGrow: b.beats }}
                title={`Bar ${Math.floor(b.start / 4) + 1} of the original (beats ${b.start + 1}–${b.start + b.beats})`}
                onClick={(e) => click(i, e.shiftKey)}
              >
                <span className="edit-wave">
                  {cols.map((h, k) => (
                    <i key={k} style={{ height: `${Math.round(h * 100)}%` }} />
                  ))}
                </span>
                <span className="edit-label">{Math.floor(b.start / 4) + 1}</span>
              </button>
            );
          })}
        </div>
        <div className="dialog-buttons">
          <button disabled={!selected.size} onClick={() => change([remove(blocks, selected), new Set()])}>
            Delete
          </button>
          <button disabled={!selected.size} onClick={() => change(duplicate(blocks, selected))}>
            Duplicate
          </button>
          <button disabled={!selected.size} onClick={() => setClip([...selected].sort((a, b) => a - b).map((i) => blocks[i]))}>
            Copy
          </button>
          <button disabled={!clip.length} onClick={() => change(paste(blocks, clip, at))}>
            Paste
          </button>
          <button disabled={!selected.size} onClick={() => change(move(blocks, selected, -1))}>
            ◀ Move
          </button>
          <button disabled={!selected.size} onClick={() => change(move(blocks, selected, 1))}>
            Move ▶
          </button>
        </div>
        <div className="dialog-buttons">
          <button onClick={reset} disabled={!edit?.saved}>
            Reset
          </button>
          <button onClick={onClose}>Close</button>
          <button onClick={save}>Save</button>
          <button className="primary" disabled={busy} onClick={render}>
            {busy ? "Rendering…" : "Render to file"}
          </button>
        </div>
      </div>
    </div>
  );
}

const clock = (s: number) => `${Math.floor(s / 60)}:${String(Math.round(s % 60)).padStart(2, "0")}`;

/** Beat i's position in its bar; past the grid's ends the bars carry on. */
function barPosition(e: TrackEdit) {
  return (i: number) =>
    e.beats[i]?.bar_position ?? ((((e.beats[0]?.bar_position ?? 1) - 1 + i) % 4) + 4) % 4 + 1;
}

/** Where beat i falls, µs, as the server works it out (tempo carries on past the ends). */
function beatTime(e: TrackEdit) {
  const b = e.beats;
  const step = (x: (typeof b)[number]) => 6e9 / Math.max(1, x.bpm_centi);
  return (i: number) =>
    i < 0
      ? b[0].time_us + i * step(b[0])
      : i < b.length
        ? b[i].time_us
        : b[b.length - 1].time_us + (i - b.length + 1) * step(b[b.length - 1]);
}
