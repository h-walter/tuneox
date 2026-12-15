// Local library model: the UI keeps every track in memory so search and
// sorting answer on the next frame, with no round trip to the core.

import type { Track, TrackColor } from "./api";

export interface TrackRow extends Track {
  /** Normalized searchable text, words separated by single spaces. */
  haystack: string;
  /** Camelot notation, e.g. "8A". */
  camelot: string | null;
}

export function toRow(track: Track): TrackRow {
  const text = [
    track.title,
    track.artist,
    track.album,
    track.genre,
    track.label,
    track.remixer,
    track.composer,
    track.comment,
  ]
    .filter(Boolean)
    .join(" ");
  return {
    ...track,
    haystack: " " + words(text).join(" "),
    camelot: camelot(track.key),
  };
}

function words(text: string): string[] {
  return text
    .normalize("NFD")
    .replace(/\p{Diacritic}/gu, "")
    .toLowerCase()
    .split(/[^\p{L}\p{N}]+/u)
    .filter(Boolean);
}

/** Every word of the query must start a word in the track's text. */
export function matcher(query: string): (row: TrackRow) => boolean {
  const terms = words(query);
  if (terms.length === 0) return () => true;
  return (row) => terms.every((term) => row.haystack.includes(" " + term));
}

const TONICS: Record<string, number> = {
  C: 0,
  "C#": 1,
  Db: 1,
  D: 2,
  "D#": 3,
  Eb: 3,
  E: 4,
  F: 5,
  "F#": 6,
  Gb: 6,
  G: 7,
  "G#": 8,
  Ab: 8,
  A: 9,
  "A#": 10,
  Bb: 10,
  B: 11,
};

/** A key as the user likes to see it (the keyFormat preference). */
export function keyLabel(key: string | null, format: "camelot" | "classic"): string | null {
  return format === "classic" ? key : camelot(key);
}

/** "Ebm" → "2A", "C" → "8B". Mirrors MusicalKey::camelot in tuneox-core. */
export function camelot(key: string | null): string | null {
  if (!key) return null;
  const minor = key.endsWith("m");
  const tonic = TONICS[minor ? key.slice(0, -1) : key];
  if (tonic === undefined) return null;
  const base = minor ? 9 : 0;
  const steps = (((7 * (tonic - base)) % 12) + 12) % 12;
  return `${((steps + 7) % 12) + 1}${minor ? "A" : "B"}`;
}

const NAMES = ["C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];

/** A classic key name moved `semitones` up (negative: down): "Am", 2 → "Bm". */
export function shiftKey(key: string | null, semitones: number): string | null {
  if (!key || semitones === 0) return key;
  const minor = key.endsWith("m");
  const tonic = TONICS[minor ? key.slice(0, -1) : key];
  if (tonic === undefined) return key;
  return NAMES[(((tonic + semitones) % 12) + 12) % 12] + (minor ? "m" : "");
}

export function formatDuration(secs: number | null): string {
  if (secs == null) return "";
  const s = Math.round(secs);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** Microseconds → "1:05.739". */
export function formatPosition(us: number): string {
  const ms = Math.round(us / 1000);
  const minutes = Math.floor(ms / 60000);
  const seconds = Math.floor((ms % 60000) / 1000);
  return `${minutes}:${String(seconds).padStart(2, "0")}.${String(ms % 1000).padStart(3, "0")}`;
}

export const TRACK_COLORS: Record<TrackColor, string> = {
  pink: "#f06bbf",
  red: "#f04a4a",
  orange: "#f28c28",
  yellow: "#e8cc2e",
  green: "#3fc26b",
  aqua: "#2ec4c4",
  blue: "#4f8cff",
  purple: "#9a6bf0",
};

/** rekordbox's playlist icon colours, 1–8 (the track colour order). */
export const PLAYLIST_COLORS = Object.entries(TRACK_COLORS).map(([name, hex], i) => ({ id: i + 1, name, hex }));

export type ColumnId =
  | "position"
  | "artwork"
  | "preview"
  | "title"
  | "artist"
  | "album"
  | "genre"
  | "bpm"
  | "key"
  | "duration"
  | "rating"
  | "added"
  | "label"
  | "remixer"
  | "composer"
  | "comment"
  | "year"
  | "plays"
  | "bitrate"
  | "format";

export interface Column {
  id: ColumnId;
  label: string;
  /** CSS grid track size. */
  width: string;
  /** Narrowest the column can get, in px. */
  min: number;
  /** Columns with a drop rank are hidden, lowest rank first, when space runs out. */
  drop?: number;
  align?: "right" | "center";
  /** False for columns that can't be sorted by. */
  sortable?: boolean;
}

export const COLUMNS: Column[] = [
  {
    id: "position",
    label: "#",
    width: "40px",
    min: 40,
    drop: 5,
    align: "right",
  },
  {
    id: "artwork",
    label: "",
    width: "20px",
    min: 20,
    drop: 4.2,
    sortable: false,
  },
  {
    id: "preview",
    label: "Preview",
    width: "116px",
    min: 116,
    drop: 4.5,
    sortable: false,
  },
  { id: "title", label: "Title", width: "minmax(140px, 3fr)", min: 140 },
  { id: "artist", label: "Artist", width: "minmax(110px, 2fr)", min: 110 },
  {
    id: "album",
    label: "Album",
    width: "minmax(90px, 1.4fr)",
    min: 90,
    drop: 1,
  },
  { id: "genre", label: "Genre", width: "minmax(80px, 1fr)", min: 80, drop: 2 },
  { id: "bpm", label: "BPM", width: "56px", min: 56, align: "right" },
  { id: "key", label: "Key", width: "40px", min: 40, align: "center" },
  { id: "duration", label: "Time", width: "44px", min: 44, align: "right" },
  { id: "rating", label: "Rating", width: "60px", min: 60, drop: 4 },
  { id: "added", label: "Added", width: "80px", min: 80, drop: 3 },
  {
    id: "label",
    label: "Label",
    width: "minmax(80px, 1fr)",
    min: 80,
    drop: 0.5,
  },
  {
    id: "remixer",
    label: "Remixer",
    width: "minmax(80px, 1fr)",
    min: 80,
    drop: 0.4,
  },
  {
    id: "composer",
    label: "Composer",
    width: "minmax(80px, 1fr)",
    min: 80,
    drop: 0.4,
  },
  {
    id: "comment",
    label: "Comment",
    width: "minmax(90px, 1.2fr)",
    min: 90,
    drop: 0.3,
  },
  {
    id: "year",
    label: "Year",
    width: "44px",
    min: 44,
    drop: 0.6,
    align: "right",
  },
  {
    id: "plays",
    label: "Plays",
    width: "44px",
    min: 44,
    drop: 0.7,
    align: "right",
  },
  {
    id: "bitrate",
    label: "Bitrate",
    width: "60px",
    min: 60,
    drop: 0.2,
    align: "right",
  },
  { id: "format", label: "Format", width: "50px", min: 50, drop: 0.1 },
];

/** Which columns show, in what order and how wide: the user's, remembered. */
export interface ColumnLayout {
  order: ColumnId[];
  hidden: ColumnId[];
  /** Widths set by dragging a column's edge, px. */
  widths: Partial<Record<ColumnId, number>>;
}

export const DEFAULT_LAYOUT: ColumnLayout = {
  order: COLUMNS.map((c) => c.id),
  hidden: ["label", "remixer", "composer", "comment", "year", "plays", "bitrate", "format"],
  widths: {},
};

/** The layout's columns, in its order, with its widths. Columns it doesn't
 * know yet (added since it was saved) go at the end, hidden if they are by
 * default. */
export function layoutColumns(layout: ColumnLayout): Column[] {
  const known = layout.order.filter((id) => COLUMNS.some((c) => c.id === id));
  const added = COLUMNS.map((c) => c.id).filter((id) => !known.includes(id));
  const hidden = new Set([
    ...layout.hidden,
    ...added.filter((id) => DEFAULT_LAYOUT.hidden.includes(id)),
  ]);
  return [...known, ...added]
    .filter((id) => !hidden.has(id))
    .map((id) => {
      const column = COLUMNS.find((c) => c.id === id)!;
      const px = layout.widths[id];
      return px ? { ...column, width: `${px}px`, min: px } : column;
    });
}

/** `order` with `id` moved to just before `before` (the end if null). */
export function moveColumn(
  order: ColumnId[],
  id: ColumnId,
  before: ColumnId | null,
): ColumnId[] {
  const rest = order.filter((c) => c !== id);
  const at = before === null ? rest.length : rest.indexOf(before);
  rest.splice(at < 0 ? rest.length : at, 0, id);
  return rest;
}

const COLUMN_GAP = 10;
/** Color strip, row padding and a scrollbar. */
const ROW_CHROME = 10 + 8 + 16 + 15;

/** The columns that fit in `width` px, dropping the least important first. */
export function fitColumns(
  width: number,
  layout: ColumnLayout = DEFAULT_LAYOUT,
): Column[] {
  let columns = layoutColumns(layout);
  const needed = (cols: Column[]) =>
    ROW_CHROME +
    cols.reduce((sum, c) => sum + c.min, 0) +
    COLUMN_GAP * cols.length;
  const droppable = columns
    .filter((c) => c.drop != null)
    .sort((a, b) => a.drop! - b.drop!);
  for (const victim of droppable) {
    if (width === 0 || needed(columns) <= width) break;
    columns = columns.filter((c) => c !== victim);
  }
  return columns;
}

export interface Sort {
  column: ColumnId;
  descending: boolean;
}

const collator = new Intl.Collator(undefined, {
  numeric: true,
  sensitivity: "base",
});

/** Camelot wheel order: 1A, 1B, 2A, … 12B. */
function keyOrder(row: TrackRow): number | null {
  if (!row.camelot) return null;
  return parseInt(row.camelot, 10) * 2 + (row.camelot.endsWith("B") ? 1 : 0);
}

type Value = string | number | null;

function sortValue(item: Item, column: ColumnId): Value {
  const row = item.row;
  switch (column) {
    case "position":
      return item.position;
    case "artwork":
    case "preview":
      return null;
    case "title":
      return row.title || null;
    case "artist":
      return row.artist;
    case "album":
      return row.album;
    case "genre":
      return row.genre;
    case "bpm":
      return row.bpm;
    case "key":
      return keyOrder(row);
    case "duration":
      return row.duration_secs;
    case "rating":
      return row.rating;
    case "added":
      return row.date_added;
    case "label":
      return row.label;
    case "remixer":
      return row.remixer;
    case "composer":
      return row.composer ?? null;
    case "comment":
      return row.comment;
    case "year":
      return row.year;
    case "plays":
      return row.play_count;
    case "bitrate":
      return row.bitrate;
    case "format":
      return row.file_type;
  }
}

/** A row as shown in a view: the track plus its position in that view. */
export interface Item {
  row: TrackRow;
  /** 1-based position in the playlist, or in the collection's default order. */
  position: number;
}

/** Sorts in place. Empty values always go last. */
export function sortItems(items: Item[], sort: Sort): Item[] {
  const direction = sort.descending ? -1 : 1;
  return items.sort((a, b) => {
    const x = sortValue(a, sort.column);
    const y = sortValue(b, sort.column);
    if (x == null || y == null) {
      if (x == null && y == null) return a.position - b.position;
      return x == null ? 1 : -1;
    }
    const order =
      typeof x === "number" && typeof y === "number"
        ? x - y
        : collator.compare(String(x), String(y));
    return order !== 0 ? order * direction : a.position - b.position;
  });
}

/** Identifies a row in its view; a playlist can hold the same track twice. */
export const itemKey = (item: Item) => `${item.row.id}:${item.position}`;

/**
 * The selection after a click on `keys[index]` (the rows in view order):
 * Shift selects the range from the anchor (the last plain or Option click),
 * Option (or Cmd) adds or drops the one row, a plain click selects just that
 * row unless it's already part of the selection (so the group can be dragged).
 */
export function clickSelection(
  keys: string[],
  selected: ReadonlySet<string>,
  anchor: number,
  index: number,
  mods: { shift: boolean; toggle: boolean },
): Set<string> {
  const key = keys[index];
  if (mods.shift && anchor >= 0 && anchor < keys.length) {
    const [from, to] = anchor < index ? [anchor, index] : [index, anchor];
    return new Set(keys.slice(from, to + 1));
  }
  if (mods.toggle) {
    const next = new Set(selected);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    return next;
  }
  return selected.has(key) ? new Set(selected) : new Set([key]);
}

/**
 * Where moved entries start, from 0, when dropped on the row at `target`:
 * dragging down lands them after that row, dragging up before it, the way a
 * single entry behaves.
 */
export function reorderTarget(moved: number[], target: number): number {
  const movedSet = new Set(moved);
  let before = 0;
  for (let p = 0; p < target; p++) if (!movedSet.has(p)) before++;
  const down = target > Math.min(...moved);
  return before + (down && !movedSet.has(target) ? 1 : 0);
}

/** A playlist's total length: "54 min", "1 h 12 min". */
export function formatLength(secs: number): string {
  const minutes = Math.round(secs / 60);
  return minutes < 60
    ? `${minutes} min`
    : `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
}

/** Something wrong with a track, for the warning in the track list. */
export interface Issue {
  /** Stable id, kept when the user dismisses it. */
  id: string;
  text: string;
}

/** Commands that only change track warnings: no need to reload the library. */
export const ISSUE_COMMANDS = new Set([
  "check_audio_quality",
  "dismiss_track_issues",
]);

/**
 * Whether a file's sound stops below 16 kHz: worse than a 128 kbps stream.
 * 16 kHz is SoundCloud's quality, what most downloads have, so it passes.
 */
export function isLowQuality(
  cutoffHz: number | null | undefined,
): cutoffHz is number {
  return cutoffHz != null && cutoffHz < 16000;
}

/**
 * What's wrong with a track. `cutoffHz` is where its sound stops, from
 * check_audio_quality: undefined when it hasn't been checked, null when
 * there was nothing to judge by.
 */
export function trackIssues(
  track: Track,
  cutoffHz: number | null | undefined,
  staleGrid = false,
): Issue[] {
  const issues: Issue[] = [];
  const title = track.title ?? "";
  if (staleGrid)
    issues.push({
      id: "stale_grid",
      text: "Old beat grid: rekordbox's analysis went missing on the last import. Check the grid or analyze the track again.",
    });
  if (isLowQuality(cutoffHz))
    issues.push({
      id: "low_quality",
      text: `Low quality: the sound stops at ${cutoffHz / 1000} kHz, worse than a 128 kbps stream. Find a better copy.`,
    });
  const artist = track.artist?.trim() ?? "";
  // No artist alone isn't worth a warning (edits, bootlegs, white labels);
  // one sitting in the title is, as it can be moved.
  if (!artist) {
    if (/ [-–] /.test(title))
      issues.push({ id: "no_artist", text: "No artist (it's in the title)" });
  } else {
    const first = artist
      .split(/\s*(?:,|，|&| x | feat\.? | ft\.? )\s*/i)[0]
      .toLowerCase();
    const lower = title.toLowerCase();
    if (
      first &&
      lower.startsWith(first) &&
      /^\s*[-–]/.test(lower.slice(first.length))
    )
      issues.push({
        id: "artist_in_title",
        text: "The title repeats the artist",
      });
  }
  if (
    /premiere\s*[:：|｜-]|free\s*(dl|download)|\(official[^)]*\)/i.test(title)
  )
    issues.push({
      id: "title_junk",
      text: "Upload text in the title (Premiere, Free DL, Official…)",
    });
  if (
    [...(title + artist)].some(
      (c) => c.codePointAt(0)! > 0xffff || /[＀-￯]/.test(c),
    )
  )
    issues.push({
      id: "odd_characters",
      text: "Characters players may not show (fancy letters, full-width punctuation)",
    });
  return issues;
}

/**
 * Tracks for several My Tags at once: those with every tag (`all`) or with
 * any of them, in the order the first tag lists them, then the others'.
 */
export function combineTagTracks(lists: number[][], all: boolean): number[] {
  if (lists.length === 0) return [];
  if (all) {
    const sets = lists.slice(1).map((l) => new Set(l));
    return lists[0].filter((id) => sets.every((s) => s.has(id)));
  }
  return [...new Set(lists.flat())];
}

/** The My Tags a My Tag view shows: its tag and any picked with it. */
export function viewTags(view: { id: number; more?: number[] }): number[] {
  return [view.id, ...(view.more ?? [])];
}
