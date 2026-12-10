import { describe, expect, test } from "bun:test";
import { HOT_CUE_PALETTE, MEMORY_CUE_DEFAULT, UI } from "./colors";
import { cuePointColor, hotCues, memoryCueAt, memoryCues, previewMarks, snapToMark, withoutHotCue, withoutMemoryCue } from "./cues";
import { emptyDeck, type DeckState } from "./types";

function deck(): DeckState {
  return {
    ...emptyDeck(1),
    track_id: 5,
    cue_us: 6_000_000,
    hot_cues: [
      { slot: 0, start_us: 1_000_000, end_us: null, color: 22, comment: "drop" },
      { slot: 2, start_us: 3_000_000, end_us: 4_000_000, color: null, comment: null },
      { slot: 3, start_us: 5_000_000, end_us: null, color: null, comment: "" },
      { slot: 15, start_us: 7_000_000, end_us: null, color: null, comment: "out" },
    ],
    memory_cues: [
      { index: 0, start_us: 2_000_000, end_us: null, color: null, comment: null, active_loop: false },
      { index: 1, start_us: 6_000_000, end_us: null, color: 3, comment: "break", active_loop: false },
      { index: 2, start_us: 9_000_000, end_us: 11_000_000, color: null, comment: null, active_loop: true },
    ],
  };
}

describe("cues from the deck state", () => {
  test("hot cues take their own colour, else the slot or hot loop default", () => {
    const slots = hotCues(deck());
    expect(slots.length).toBe(16);
    expect(String.fromCharCode(65 + slots.length - 1)).toBe("P"); // pads A–P
    expect(slots[0]).toEqual({ id: 0, start_us: 1_000_000, end_us: null, color: HOT_CUE_PALETTE[22], comment: "drop" });
    expect(slots[1]).toBeNull();
    expect(slots[2]?.color).toBe("#FF8C00"); // COLORFUL hot loop
    expect(slots[3]?.color).toBe("#AA72FF"); // COLORFUL slot D
    expect(slots[3]?.comment).toBeNull();
    // Pads I–P repeat A–H's default colours (rekordbox 7.3).
    expect(slots[15]?.color).toBe("#C3AF04"); // as slot H
    expect(slots[15]?.comment).toBe("out");
  });

  test("Smart Cue: the cue point takes its pad's colour", () => {
    expect(cuePointColor(deck())).toBe(UI.currentCue);
    expect(cuePointColor({ ...deck(), cue_hot_cue: 0 })).toBe(HOT_CUE_PALETTE[22]);
    expect(cuePointColor({ ...deck(), cue_hot_cue: 1 })).toBe(UI.currentCue); // pad since deleted
  });

  test("memory cues: palette colour or red", () => {
    const cues = memoryCues(deck());
    expect(cues.map((c) => c.color)).toEqual([MEMORY_CUE_DEFAULT, HOT_CUE_PALETTE[3], MEMORY_CUE_DEFAULT]);
    expect(cues[1].comment).toBe("break");
    expect(cues.map((c) => c.active_loop)).toEqual([false, false, true]);
  });

  test("X finds the memory cue the deck is parked on", () => {
    const state = deck();
    expect(memoryCueAt(state, 0)).toBe(1); // at the cue point
    expect(memoryCueAt({ ...state, cue_us: null }, 9_001_000)).toBe(2); // at the playhead
    expect(memoryCueAt({ ...state, cue_us: null }, 7_000_000)).toBeNull();
  });

  test("optimistic deletes", () => {
    expect(withoutHotCue(deck(), 2).hot_cues.map((c) => c.slot)).toEqual([0, 3, 15]);
    const { memory_cues } = withoutMemoryCue(deck(), 0);
    expect(memory_cues.map((c) => [c.index, c.start_us])).toEqual([
      [0, 6_000_000],
      [1, 9_000_000],
    ]);
  });
});

describe("preview cue markers", () => {
  const marks = previewMarks([
    { hot_cue: 0, start_us: 10_000_000, end_us: null, color: null },
    { hot_cue: null, start_us: 60_000_000, end_us: null, color: null },
  ]);

  test("hot cues and memory cues get their colours and rows", () => {
    expect(marks.map((m) => m.hot)).toEqual([true, false]);
    expect(marks[1].color).toBe("#FF0000");
  });

  test("a click near a cue marker previews from the cue", () => {
    // 100 s across 200 px: 4 px is 2 s.
    expect(snapToMark(11_000_000, 100_000_000, 200, marks)).toBe(10_000_000);
    expect(snapToMark(30_000_000, 100_000_000, 200, marks)).toBe(30_000_000);
    expect(snapToMark(59_000_000, 100_000_000, 200, [])).toBe(59_000_000);
  });
});
