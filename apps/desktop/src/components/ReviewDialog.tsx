// Review what an agent staged (docs/specs/ai-and-mcp.md, change sets): every
// step with the agent's note, artwork side by side with what the tracks have
// now, every library row a step would change. Untick what's wrong, then
// apply it as one undo step, or discard it.

import { useEffect, useState } from "react";
import { run, type Track } from "../api";
import { Artwork } from "./Artwork";

interface Step {
  command: string;
  input: { ids?: number[]; [key: string]: unknown };
  note?: string;
  unsure: boolean;
}

interface StepPreview {
  command: string;
  output: { preview?: string | null; width?: number; height?: number; small?: boolean } | null;
  error: string | null;
}

interface RowChange {
  table: string;
  op: string;
  key: string[];
  track: string | null;
  columns: { column: string; before: string | null; after: string | null }[];
}

interface ChangeSet {
  id: number;
  title: string;
  created_at: number;
  steps: Step[];
  preview: { steps: StepPreview[]; rows: RowChange[]; total_rows: number } | null;
}

interface Staged {
  id: number;
  title: string;
}

export function ReviewDialog({
  tracks,
  onClose,
  onApplied,
}: {
  tracks: Map<number, Track>;
  onClose: () => void;
  onApplied: (title: string) => void;
}) {
  const [staged, setStaged] = useState<Staged[] | null>(null);
  const [id, setId] = useState<number | null>(null);
  const [set, setSet] = useState<ChangeSet | null>(null);
  // Steps (by index) and tracks the reviewer unticked.
  const [skipped, setSkipped] = useState<Set<number>>(new Set());
  const [excluded, setExcluded] = useState<Set<number>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = async (keep: number | null) => {
    const { change_sets } = await run<{ change_sets: Staged[] }>("list_change_sets", { status: "staged" });
    setStaged(change_sets);
    setId(change_sets.some((s) => s.id === keep) ? keep : (change_sets[0]?.id ?? null));
  };

  useEffect(() => {
    refresh(null).catch((e) => setError(String(e)));
  }, []);

  useEffect(() => {
    setSet(null);
    setSkipped(new Set());
    setExcluded(new Set());
    if (id === null) return;
    let current = true;
    run<ChangeSet>("get_change_set", { id })
      .then((s) => current && setSet(s))
      .catch((e) => current && setError(String(e)));
    return () => {
      current = false;
    };
  }, [id]);

  const toggle = (setter: typeof setSkipped, value: number) =>
    setter((s) => {
      const next = new Set(s);
      if (next.has(value)) next.delete(value);
      else next.add(value);
      return next;
    });

  // A step still applies if it isn't unticked and, when it lists tracks, keeps one.
  const applies = (step: Step, i: number) =>
    !skipped.has(i) && (!step.input.ids || step.input.ids.some((t) => !excluded.has(t)));
  const chosen = set ? set.steps.flatMap((s, i) => (applies(s, i) ? [i + 1] : [])) : [];

  const finish = async (apply: boolean) => {
    if (!set) return;
    setBusy(true);
    setError(null);
    try {
      if (apply) {
        const out = await run<{ status: string; error: string | null }>("apply_change_set", {
          id: set.id,
          steps: chosen,
          exclude_track_ids: [...excluded],
        });
        if (out.status !== "applied") throw new Error(`Nothing was changed: ${out.error}`);
        onApplied(set.title);
      } else {
        await run("discard_change_set", { id: set.id });
      }
      await refresh(null);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    if (staged && staged.length === 0 && !error) onClose();
  }, [staged, error, onClose]);

  const name = (trackId: number) => {
    const t = tracks.get(trackId);
    return t ? [t.title, t.artist].filter(Boolean).join(" — ") : `Track ${trackId}`;
  };

  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && !busy && onClose()}>
      <div className="dialog review-dialog" role="dialog" aria-label="Review changes">
        <div className="review-head">
          <h2>Review changes</h2>
          {staged && staged.length > 1 && (
            <select value={id ?? ""} onChange={(e) => setId(Number(e.target.value))} disabled={busy}>
              {staged.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.title}
                </option>
              ))}
            </select>
          )}
        </div>
        {!set ? (
          <p>{error ?? "Loading…"}</p>
        ) : (
          <>
            <p>
              <strong>{set.title}</strong>. Nothing has changed yet. Untick anything that's wrong; applying it is one step
              you can undo.
            </p>
            <div className="review-steps">
              {set.steps.map((step, i) => {
                const preview = set.preview?.steps[i];
                const art = step.command === "set_artwork" ? preview?.output : null;
                return (
                  <div key={i} className={`review-step${applies(step, i) ? "" : " off"}${step.unsure ? " unsure" : ""}`}>
                    <label className="review-step-head">
                      <input type="checkbox" checked={!skipped.has(i)} onChange={() => toggle(setSkipped, i)} />
                      {art?.preview && <img className="review-proposed" src={art.preview} alt="Proposed artwork" />}
                      <span>
                        <span className="review-command">{describe(step)}</span>
                        {art?.width && (
                          <span className="muted">
                            {" "}
                            {art.width}×{art.height}
                            {art.small && " (small)"}
                          </span>
                        )}
                        {step.unsure && <span className="review-flag">Not sure: check this one</span>}
                        {step.note && <span className="review-note">{step.note}</span>}
                        {preview?.error && <span className="review-error">Would fail: {preview.error}</span>}
                      </span>
                    </label>
                    {art && step.input.ids && (
                      <ul className="review-tracks">
                        {step.input.ids.map((t) => (
                          <li key={t}>
                            <label>
                              <input
                                type="checkbox"
                                checked={!excluded.has(t) && !skipped.has(i)}
                                disabled={skipped.has(i)}
                                onChange={() => toggle(setExcluded, t)}
                              />
                              <Artwork trackId={t} className="review-current" />
                              <span>{name(t)}</span>
                            </label>
                          </li>
                        ))}
                      </ul>
                    )}
                  </div>
                );
              })}
            </div>
            {set.preview && set.preview.rows.length > 0 && (
              <details className="review-rows">
                <summary>
                  {set.preview.total_rows.toLocaleString()} library {set.preview.total_rows === 1 ? "change" : "changes"}
                </summary>
                <table>
                  <tbody>
                    {set.preview.rows.map((r, n) => (
                      <tr key={n}>
                        <td>{r.track ?? `${r.table} ${r.key.join(", ")}`}</td>
                        <td>{r.op === "update" ? "" : r.op === "insert" ? "added" : "removed"}</td>
                        <td>
                          {r.columns.map((c) => (
                            <div key={c.column}>
                              {c.column.replace(/_/g, " ")}: <s>{c.before ?? "—"}</s> → {c.after ?? "—"}
                            </div>
                          ))}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </details>
            )}
            {error && <p className="dialog-warning">{error}</p>}
            <div className="dialog-buttons">
              <button onClick={() => finish(false)} disabled={busy}>
                Discard
              </button>
              <button onClick={onClose} disabled={busy}>
                Later
              </button>
              <button className="primary" onClick={() => finish(true)} disabled={busy || chosen.length === 0}>
                {busy ? "Applying…" : "Apply"}
              </button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}

function describe(step: Step): string {
  const n = step.input.ids?.length;
  const what = step.command.replace(/_/g, " ");
  if (step.command === "set_artwork") return `Artwork for ${n} ${n === 1 ? "track" : "tracks"}`;
  return n ? `${what[0].toUpperCase()}${what.slice(1)} (${n} ${n === 1 ? "track" : "tracks"})` : what;
}
