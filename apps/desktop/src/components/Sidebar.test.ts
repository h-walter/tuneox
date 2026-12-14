import { expect, test } from "bun:test";
import { isStickAllTracks } from "./Sidebar";

const tracks = [{ id: 1 }, { id: 2 }, { id: 3 }];
const all = { parent_id: null, is_folder: false, name: "All tracks", track_ids: [3, 1, 2] };

test("a stick's whole-collection playlist is folded into its All tracks row", () => {
  expect(isStickAllTracks(all, tracks)).toBe(true);
  expect(isStickAllTracks({ ...all, track_ids: [1, 2] }, tracks)).toBe(false);
  expect(isStickAllTracks({ ...all, track_ids: [1, 1, 2] }, tracks)).toBe(false);
  expect(isStickAllTracks({ ...all, name: "Warmup" }, tracks)).toBe(false);
  expect(isStickAllTracks({ ...all, parent_id: 4 }, tracks)).toBe(false);
});
