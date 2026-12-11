import { expect, test } from "bun:test";
import { duplicate, move, paste, remove, toBlocks, toSegments } from "./model";

// The grid's first beat is beat 3 of its bar.
const bar = (i: number) => ((((i + 2) % 4) + 4) % 4) + 1;

test("edit blocks start on downbeats and merge back into segments", () => {
  const blocks = toBlocks([{ start_beat: 0, beats: 10 }], bar);
  expect(blocks.map((b) => [b.start, b.beats])).toEqual([
    [0, 2],
    [2, 4],
    [6, 4],
  ]);
  expect(toSegments(blocks)).toEqual([{ start_beat: 0, beats: 10, gain_db: 0 }]);
});

test("edit blocks delete, duplicate, move and paste", () => {
  const blocks = toBlocks([{ start_beat: 2, beats: 12 }], bar); // three bars: 2, 6, 10
  expect(toSegments(remove(blocks, new Set([1])))).toEqual([
    { start_beat: 2, beats: 4, gain_db: 0 },
    { start_beat: 10, beats: 4, gain_db: 0 },
  ]);
  const [twice, sel] = duplicate(blocks, new Set([0]));
  expect(twice.map((b) => b.start)).toEqual([2, 2, 6, 10]);
  expect([...sel]).toEqual([1]);
  const [moved, at] = move(blocks, new Set([2]), -2);
  expect(moved.map((b) => b.start)).toEqual([10, 2, 6]);
  expect([...at]).toEqual([0]);
  const [pasted] = paste(blocks, [blocks[0]], 3);
  expect(pasted.map((b) => b.start)).toEqual([2, 6, 10, 2]);
});
