// The cue panel's BANK tab: hot cue bank lists (rekordbox's Hot Cue Bank
// List). Pick or make a list, fill it from the loaded track's hot cues, and
// click a pad to load its track onto this deck parked on the cue.

import { useEffect, useState } from "react";
import { api, run } from "../../api";
import { formatClock } from "../../decks/render/animator";
import { useDeck } from "../../decks/hooks";
import { toastError } from "../../decks/toast";
import type { DeckId } from "../../decks/types";
import { askName } from "./Overlays";

interface Pad {
  slot: number;
  track_id: number;
  start_us: number;
  comment: string | null;
}
interface BankList {
  id: number;
  name: string;
  pads: Pad[];
}

export function BankPanel({ deck }: { deck: DeckId }) {
  const { state } = useDeck(deck);
  const [lists, setLists] = useState<BankList[]>([]);
  const [chosen, setChosen] = useState<number | null>(null);
  const [titles, setTitles] = useState<Map<number, string>>(new Map());
  const refresh = () =>
    run<{ lists: BankList[] }>("list_hot_cue_bank_lists", {}).then((r) => {
      setLists(r.lists);
      setChosen((c) => (r.lists.some((l) => l.id === c) ? c : (r.lists[0]?.id ?? null)));
    }, toastError);
  useEffect(() => {
    refresh();
  }, []);
  const list = lists.find((l) => l.id === chosen) ?? null;
  // Titles of the tracks on the pads.
  useEffect(() => {
    const missing = [...new Set(list?.pads.map((p) => p.track_id) ?? [])].filter((id) => !titles.has(id));
    if (missing.length === 0) return;
    Promise.all(missing.map((id) => api.track(id).then((t) => [id, t.track.title] as const, () => [id, `Track ${id}`] as const))).then(
      (found) => setTitles((old) => new Map([...old, ...found])),
    );
  }, [list]);

  const create = async () => {
    const name = await askName({ title: "New bank list", initial: "Bank list", confirmLabel: "Create" });
    if (!name) return;
    run<BankList>("create_hot_cue_bank_list", { name }).then((l) => {
      setChosen(l.id);
      refresh();
    }, toastError);
  };
  const addHotCues = async () => {
    if (!list || state.track_id == null) return;
    for (const cue of state.hot_cues) {
      try {
        await run("add_to_hot_cue_bank_list", { list_id: list.id, track_id: state.track_id, hot_cue: cue.slot });
      } catch (e) {
        toastError(e);
        break;
      }
    }
    refresh();
  };
  const call = (slot: number) =>
    run("deck_load_hot_cue_bank", { deck, list_id: list?.id, slot }).catch(toastError);
  const clear = (slot: number) =>
    run("remove_from_hot_cue_bank_list", { list_id: list?.id, slot }).then(refresh, toastError);

  return (
    <div className="cue-list bank">
      <div className="bank-bar">
        <select value={chosen ?? ""} onChange={(e) => setChosen(Number(e.target.value))} disabled={lists.length === 0}>
          {lists.length === 0 && <option value="">No bank lists</option>}
          {lists.map((l) => (
            <option key={l.id} value={l.id}>
              {l.name}
            </option>
          ))}
        </select>
        <button type="button" tabIndex={-1} title="New hot cue bank list" onClick={create}>
          New
        </button>
        <button
          type="button"
          tabIndex={-1}
          disabled={!list || state.hot_cues.length === 0}
          title="Put this deck's hot cues on the list's free pads"
          onClick={addHotCues}
        >
          + Hot cues
        </button>
        {list && (
          <button
            type="button"
            tabIndex={-1}
            title={`Delete the bank list "${list.name}" (the tracks keep their cues)`}
            onClick={() => run("remove_from_hot_cue_bank_list", { list_id: list.id }).then(refresh, toastError)}
          >
            Delete
          </button>
        )}
      </div>
      <ul className="cue-list hot">
        {list?.pads.map((p) => (
          <li key={p.slot} className="cue-item">
            <button type="button" tabIndex={-1} className="cue-row" title="Load this track here, parked on the cue" onClick={() => call(p.slot)}>
              <span className="pad">{String.fromCharCode(65 + p.slot)}</span>
              <span className="cue-time">{formatClock(p.start_us)}</span>
              <span className="cue-note">{p.comment ?? titles.get(p.track_id) ?? ""}</span>
            </button>
            <button type="button" tabIndex={-1} className="cue-delete" title="Clear this pad" onClick={() => clear(p.slot)}>
              ✕
            </button>
          </li>
        ))}
        {list && list.pads.length === 0 && <li className="cue-empty">Load a track and add its hot cues.</li>}
      </ul>
    </div>
  );
}
