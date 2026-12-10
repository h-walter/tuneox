import { expect, test } from "bun:test";
import { clickSelection, formatLength, itemKey, reorderTarget, trackIssues, type Item, type TrackRow } from "./model";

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
  expect(ids(track("PREMIERE: Maara - Climate Of Clop", "Bolting Bits", null))).toEqual(["title_junk", "no_genre"]);
  expect(trackIssues(track("Silva Bumpa - On 2nite", null), undefined)[0].text).toBe("No artist (it's in the title)");
});
