// The cue panel's CENSOR tab: the loaded track's censor regions (rekordbox's
// Active Censor). A region is played backwards or muted while the track runs
// on underneath. Add one from the deck's loop; switch censoring off per deck.

import { useEffect, useState } from "react";
import { run } from "../../api";
import { formatClock } from "../../decks/render/animator";
import { useDeck } from "../../decks/hooks";
import { toastError } from "../../decks/toast";
import type { DeckId } from "../../decks/types";

interface Region {
  id: number;
  start_us: number;
  end_us: number;
  mode: "reverse" | "mute";
}

export function CensorPanel({ deck }: { deck: DeckId }) {
  const { state } = useDeck(deck);
  const track = state.track_id;
  const [regions, setRegions] = useState<Region[]>([]);
  const shown = JSON.stringify(state.censors ?? []);
  useEffect(() => {
    if (track == null) return setRegions([]);
    run<{ censors: Region[] }>("list_censors", { track_id: track }).then((r) => setRegions(r.censors), toastError);
  }, [track, shown]);
  const range = state.loop ?? state.last_loop;
  const add = (mode: Region["mode"]) =>
    range &&
    run<{ censors: Region[] }>("add_censor", { track_id: track, start_us: range.start_us, end_us: range.end_us, mode }).then(
      (r) => setRegions(r.censors),
      toastError,
    );
  const remove = (id: number) =>
    run<{ censors: Region[] }>("remove_censor", { track_id: track, id }).then((r) => setRegions(r.censors), toastError);

  return (
    <div className="cue-list bank">
      <div className="bank-bar">
        <button
          type="button"
          tabIndex={-1}
          className={state.censor_off ? "" : "on"}
          title="Censoring on this deck: off plays the regions as they are"
          disabled={track == null}
          onClick={() => run("deck_censor", { deck, on: !!state.censor_off }).catch(toastError)}
        >
          {state.censor_off ? "Off" : "On"}
        </button>
        <button
          type="button"
          tabIndex={-1}
          disabled={track == null || !range}
          title="Censor the loop's range: played backwards"
          onClick={() => add("reverse")}
        >
          + Loop reversed
        </button>
        <button
          type="button"
          tabIndex={-1}
          disabled={track == null || !range}
          title="Censor the loop's range: silent"
          onClick={() => add("mute")}
        >
          + Loop muted
        </button>
      </div>
      <ul className="cue-list hot">
        {regions.map((r) => (
          <li key={r.id} className="cue-item">
            <span className="cue-row">
              <span className="cue-time">{formatClock(r.start_us)}</span>
              <span className="cue-note">
                → {formatClock(r.end_us)} {r.mode === "reverse" ? "reversed" : "muted"}
              </span>
            </span>
            <button type="button" tabIndex={-1} className="cue-delete" title="Remove this region" onClick={() => remove(r.id)}>
              ✕
            </button>
          </li>
        ))}
        {track != null && regions.length === 0 && (
          <li className="cue-empty">No censor regions. Set a loop, then add it here.</li>
        )}
      </ul>
    </div>
  );
}
