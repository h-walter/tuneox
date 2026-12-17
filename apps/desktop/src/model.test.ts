import { expect, test } from "bun:test";
import {
  camelot,
  formatDuration,
  combineTagTracks,
  viewTags,
  PLAYLIST_COLORS,
  shiftKey,
  DEFAULT_LAYOUT,
  clickSelection,
  fitColumns,
  formatLength,
  itemKey,
  layoutColumns,
  moveColumn,
  reorderTarget,
  trackIssues,
  type ColumnLayout,
  type Item,
  type TrackRow,
} from "./model";

const items: Item[] = [10, 11, 12, 13, 10].map((id, i) => ({ row: { id } as TrackRow, position: i + 1 }));
const keys = (s: Set<string>) => [...s].sort();
const all = items.map(itemKey);
const none = { shift: false, toggle: false };

test("plain, shift and option clicks", () => {
  expect(keys(clickSelection(all, new Set(), -1, 1, none))).toEqual(["11:2"]);
  expect(keys(clickSelection(all, new Set(["11:2"]), 1, 3, { shift: true, toggle: false }))).toEqual([
    "11:2",
    "12:3",
    "13:4",
  ]);
  const picked = clickSelection(all, new Set(["11:2"]), 1, 4, { shift: false, toggle: true });
  expect(keys(picked)).toEqual(["10:5", "11:2"]);
  expect(keys(clickSelection(all, picked, 4, 4, { shift: false, toggle: true }))).toEqual(["11:2"]);
  // A plain click on a selected row keeps the group, for dragging it.
  expect(keys(clickSelection(all, picked, 1, 1, none))).toEqual(keys(picked));
  expect(itemKey(items[0])).not.toBe(itemKey(items[4]));
});

test("reorder target matches single-entry moves", () => {
  expect(reorderTarget([1], 4)).toBe(4); // down: after row 4
  expect(reorderTarget([4], 1)).toBe(1); // up: before row 1
  expect(reorderTarget([0, 2], 4)).toBe(3); // [1,3,4,(0,2)]
  expect(reorderTarget([3, 4], 1)).toBe(1); // [0,(3,4),1,2]
  expect(reorderTarget([1, 2], 2)).toBe(1); // onto itself: stays
});

test("playlist length", () => {
  expect(formatLength(54 * 60 + 10)).toBe("54 min");
  expect(formatLength(72 * 60)).toBe("1 h 12 min");
});

test("track warnings name what's wrong", () => {
  const track = (title: string, artist: string | null, genre: string | null = "Techno") =>
    ({ title, artist, genre }) as TrackRow;
  const ids = (t: TrackRow, cutoff?: number | null) => trackIssues(t, cutoff).map((i) => i.id);
  expect(ids(track("Dreaming", "Aiden Francis"), 20000)).toEqual([]);
  expect(ids(track("Dreaming", "Aiden Francis"), 16000)).toEqual([]);
  expect(ids(track("Dreaming", "Aiden Francis"), 15000)).toEqual(["low_quality"]);
  expect(ids(track("Dreaming", "Aiden Francis"), null)).toEqual([]);
  expect(ids(track("Aiden Francis - Dreaming", "Aiden Francis"))).toEqual(["artist_in_title"]);
  expect(ids(track("Acid Blood", "999999999， FLKN"))).toEqual(["odd_characters"]);
  expect(ids(track("PREMIERE: Maara - Climate Of Clop", "Bolting Bits", null))).toEqual(["title_junk"]);
  expect(trackIssues(track("Silva Bumpa - On 2nite", null), undefined)[0].text).toBe("No artist (it's in the title)");
  expect(ids(track("Chapa", null))).toEqual([]);
});

test("column layouts keep the user's order, hidden columns and widths", () => {
  const ids = (cols: { id: string }[]) => cols.map((c) => c.id);
  // Defaults: the extra columns stay hidden.
  expect(ids(layoutColumns(DEFAULT_LAYOUT))).not.toContain("label");
  const order = moveColumn(DEFAULT_LAYOUT.order, "bpm", "title");
  expect(order.indexOf("bpm")).toBe(order.indexOf("title") - 1);
  expect(moveColumn(["a", "b", "c"] as never, "a" as never, null)).toEqual(["b", "c", "a"]);
  const layout = { order, hidden: ["album", "artwork"], widths: { title: 300 } } as ColumnLayout;
  const cols = layoutColumns(layout);
  expect(ids(cols)).not.toContain("album");
  expect(cols.find((c) => c.id === "title")!.width).toBe("300px");
  // A layout saved before new columns existed: they come at the end, hidden if they are by default.
  const old = layoutColumns({ order: ["title", "artist", "bpm"], hidden: [], widths: {} });
  expect(ids(old).slice(0, 3)).toEqual(["title", "artist", "bpm"]);
  expect(ids(old)).toContain("key");
  expect(ids(old)).not.toContain("comment");
  // Narrow windows still drop the least important columns first.
  expect(ids(fitColumns(400, layout))).toContain("title");
});

test("shifted keys move round the wheel", () => {
  expect(shiftKey("Am", 2)).toBe("Bm");
  expect(shiftKey("C", -1)).toBe("B");
  expect(shiftKey("Ebm", 12)).toBe("Ebm");
  expect(camelot(shiftKey("Am", 7))).toBe("9A"); // a fifth up: one step clockwise
  expect(shiftKey(null, 3)).toBe(null);
});

test("playlist colours are rekordbox's palette, 1 pink to 8 purple", () => {
  expect(PLAYLIST_COLORS.map((c) => [c.id, c.name])).toEqual([
    [1, "pink"],
    [2, "red"],
    [3, "orange"],
    [4, "yellow"],
    [5, "green"],
    [6, "aqua"],
    [7, "blue"],
    [8, "purple"],
  ]);
});

test("several My Tags: tracks with all of them, or with any", () => {
  const lists = [
    [5, 1, 3],
    [3, 4, 5],
  ];
  expect(combineTagTracks(lists, true)).toEqual([5, 3]);
  expect(combineTagTracks(lists, false)).toEqual([5, 1, 3, 4]);
  expect(combineTagTracks([], true)).toEqual([]);
  expect(viewTags({ id: 2, more: [7] })).toEqual([2, 7]);
});

test("a stale beat grid is a warning", () => {
  const row = { title: "Dreaming", artist: "Aiden Francis" } as TrackRow;
  expect(trackIssues(row, undefined, true).map((i) => i.id)).toContain("stale_grid");
  expect(trackIssues(row, undefined).map((i) => i.id)).not.toContain("stale_grid");
});

test("durations round before splitting into minutes and seconds", () => {
  expect(formatDuration(119.6)).toBe("2:00");
  expect(formatDuration(113.7)).toBe("1:54");
});
