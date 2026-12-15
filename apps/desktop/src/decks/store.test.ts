import { expect, test } from "bun:test";
import { DeckStore } from "./store";
import { DECKS, emptyDeck } from "./types";

test("says when a loaded track's cues change, not when a track loads", () => {
  const store = new DeckStore();
  const changed: number[] = [];
  store.onCuesChanged = (id) => changed.push(id);
  const deck = (at_ms: number, track_id: number, start_us: number, loading = false) =>
    store.applyDeck({ ...emptyDeck(1), track_id, loading, at_ms, memory_cues: [{ start_us }] as never });
  deck(1, 7, 0, true);
  deck(2, 7, 100);
  deck(3, 7, 100);
  expect(changed).toEqual([]);
  deck(4, 7, 200);
  expect(changed).toEqual([7]);
  deck(5, 8, 300);
  expect(changed).toEqual([7]);
});

test("every deck takes the engine's state, C and D included", () => {
  const store = new DeckStore();
  for (const deck of DECKS) {
    const patch = store.patch(deck, { track_id: 7, loading: true });
    store.applyDeck({ ...emptyDeck(deck), track_id: 7, at_ms: 1 });
    store.unpatch(deck, patch);
    expect(store.deck(deck).track_id).toBe(7);
  }
});
