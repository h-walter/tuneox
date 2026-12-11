import { expect, test } from "bun:test";
import { toBeatGrid } from "./grid";
import { phraseSpans } from "./phrases";

test("phrase spans follow the beat grid, the last to the end beat", () => {
  // 120 BPM from 0: beat n (from 1) at (n − 1) × 0.5 s.
  const grid = toBeatGrid(Array.from({ length: 64 }, (_, i) => ({ time_us: i * 500_000, bar_position: (i % 4) + 1, bpm_centi: 12000 })));
  const spans = phraseSpans(
    {
      mood: "high",
      end_beat: 49,
      phrases: [
        { beat: 1, kind: 1, label: "Intro", fill: false },
        { beat: 17, kind: 2, label: "Up", fill: true },
        { beat: 33, kind: 6, label: "Outro", fill: false },
      ],
    },
    grid,
  );
  expect(spans.map((s) => [s.label, s.start_us, s.end_us])).toEqual([
    ["Intro", 0, 8_000_000],
    ["Up", 8_000_000, 16_000_000],
    ["Outro", 16_000_000, 24_000_000],
  ]);
  expect(phraseSpans(null, grid)).toEqual([]);
});
