import { expect, test } from "bun:test";
import type { Playlist } from "../api";
import { contents, exportIds } from "./ExportDialog";

const list = (id: number, parent_id: number | null, kind: Playlist["kind"] = "playlist") =>
  ({ id, parent_id, kind, name: String(id), track_count: 0 }) as Playlist;
// 1 ▸ (2, 3 ▸ (4, 5)), 6, 7 ▸ ()
const playlists = [list(1, null, "folder"), list(2, 1), list(3, 1, "folder"), list(4, 3), list(5, 3, "smart"), list(6, null), list(7, null, "folder")];

test("a folder stands for the playlists in it, at any depth", () => {
  expect(contents(playlists).get(1)).toEqual([2, 4, 5]);
  expect(contents(playlists).get(7)).toEqual([]);
});

test("whole folders are sent by their own ID, others by their playlists", () => {
  expect(exportIds(playlists, new Set([2, 4, 5]))).toEqual([1]);
  expect(exportIds(playlists, new Set([4, 5, 6]))).toEqual([3, 6]);
  expect(exportIds(playlists, new Set([4]))).toEqual([4]);
  expect(exportIds(playlists, new Set())).toEqual([]);
});
