import { describe, expect, test } from "bun:test";
import { choiceLabel, choices, padLabel, PAD_TYPES } from "./pads";

describe("pad labels", () => {
  test("say what the pad does", () => {
    expect(padLabel({ type: "hot_cue", slot: 3 })).toBe("C");
    expect(padLabel({ type: "hot_cue", slot: 0, key: -2 })).toBe("-2");
    expect(padLabel({ type: "hot_cue", slot: 1, key: 5 })).toBe("A +5");
    expect(padLabel({ type: "beat_jump", beats: -0.5 })).toBe("◀ 1/2");
    expect(padLabel({ type: "beat_loop", beats: 1 / 64 })).toBe("⟲ 1/64");
    expect(padLabel({ type: "pad_fx", bank: 1, pad: 2 }, { group: "beat", fx: "echo", beats: 0.75, level: 0.6 })).toBe("ECHO 3/4");
    expect(padLabel({ type: "pad_fx", bank: 2, pad: 7 }, { group: "color", fx: "dub_echo", knob: -0.6 })).toBe("DUB ECHO -0.6");
    expect(padLabel({ type: "empty" })).toBe("");
  });

  test("every pad kind has choices the editor can label", () => {
    for (const [type] of PAD_TYPES) {
      const list = choices(type);
      expect(list.length).toBeGreaterThan(0);
      expect(list.every((a) => a.type === type && choiceLabel(a).length > 0)).toBe(true);
    }
    expect(choices("beat_loop").map((a) => (a.type === "beat_loop" ? a.beats : 0))).toEqual([
      1 / 64, 1 / 32, 1 / 16, 1 / 8, 1 / 4, 1 / 2, 1, 2, 4, 8, 16, 32, 64, 128, 256, 512,
    ]);
    expect(choices("pad_fx")).toHaveLength(32);
  });
});
