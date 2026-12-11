import { expect, test } from "bun:test";
import { DeckStore } from "./store";
import { DECKS, emptyDeck } from "./types";

test("every deck takes the engine's state, C and D included", () => {
  const store = new DeckStore();
  for (const deck of DECKS) {
    const patch = store.patch(deck, { track_id: 7, loading: true });
    store.applyDeck({ ...emptyDeck(deck), track_id: 7, at_ms: 1 });
    store.unpatch(deck, patch);
    expect(store.deck(deck).track_id).toBe(7);
  }
});
