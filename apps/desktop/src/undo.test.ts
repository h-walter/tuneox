import { afterAll, beforeEach, expect, test } from "bun:test";
import type { LibraryEdit } from "./api";
import { dismissToast, toastStore } from "./decks/toast";
import { pushStickUndo, pushUndo, undoLast } from "./undo";

// The library's log, newest first, and what was undone in it.
let log: LibraryEdit[] = [];
let undone: string[] = [];
let clock = Date.now();
const said = () => toastStore.get().map((t) => t.message);
const made = (command: string, extra: Partial<LibraryEdit> = {}) =>
  log.unshift({ id: log.length + 1, command, made_at: ++clock, rows: 1, undone: false, background: false, ...extra });

// The bridge to the core, as far as undo uses it.
const scope = globalThis as { window?: unknown };
const before = scope.window;
scope.window = {
  __TAURI_INTERNALS__: {
    invoke: async (_: string, { name, input }: { name: string; input: { id: number } }) => {
      if (name === "list_history_of_edits") return { edits: log };
      const edit = log.find((e) => e.id === input.id)!;
      edit.undone = true;
      undone.push(edit.command);
      return { edit, file_errors: [] };
    },
  },
};
afterAll(() => {
  scope.window = before;
});

beforeEach(() => {
  log = [];
  undone = [];
  for (const t of toastStore.get()) dismissToast(t.id);
});

test("undoes the newest edit first, named by the window or not", async () => {
  made("create_playlist");
  await pushUndo("Created Set", ["create_playlist"]);
  made("deck_hot_cue_delete"); // a deck's edit, never pushed
  await undoLast();
  expect(said().at(-1)).toBe("Undone: Hot cue deleted");
  await undoLast();
  await undoLast();
  expect(undone).toEqual(["deck_hot_cue_delete", "create_playlist"]);
  expect(said()).toEqual(["Undone: Created Set", "Nothing to undo"]);
});

test("a step of several commands is undone whole, and only that step", async () => {
  made("add_to_playlist");
  await pushUndo("Added 1 track", ["add_to_playlist", "create_playlist"]);
  made("create_playlist");
  made("add_to_playlist");
  await pushUndo('Created "New"', ["add_to_playlist", "create_playlist"]);
  await undoLast();
  expect(undone).toEqual(["add_to_playlist", "create_playlist"]);
});

test("a message's Undo button only undoes its own step", async () => {
  made("update_tracks");
  await pushUndo("Genre changed", ["update_tracks"]);
  made("delete_playlist");
  await pushUndo("Deleted A", ["delete_playlist"]);
  // The older message went when the newer one came.
  expect(said()).toEqual(["Deleted A"]);
  const button = toastStore.get()[0].action!.run;
  await undoLast(); // ⌘Z: its message goes too
  expect(said()).toEqual(["Undone: Deleted A"]);
  await button();
  expect(undone).toEqual(["delete_playlist"]);

  made("rename_playlist");
  await pushUndo("Renamed", ["rename_playlist"]);
  const rename = toastStore.get().at(-1)!.action!.run;
  made("deck_hot_cue"); // a deck's edit, with no message
  await rename();
  expect(undone).toEqual(["delete_playlist"]);
});

test("leaves background edits and last session's alone", async () => {
  made("update_tracks", { made_at: 1 });
  made("import_usb_changes", { background: true });
  await undoLast();
  expect(undone).toEqual([]);
  expect(said()).toEqual(["Nothing to undo"]);
});

test("stick and library edits undo in the order they were made", async () => {
  made("update_tracks", { made_at: Date.now() });
  let stick = 0;
  pushStickUndo("Created X on the stick", async () => stick++);
  made("rename_playlist", { made_at: Date.now() + 50 });
  await undoLast();
  expect([undone.length, stick]).toEqual([1, 0]);
  await undoLast();
  expect([undone.length, stick]).toEqual([1, 1]);
  await undoLast();
  expect(undone).toEqual(["rename_playlist", "update_tracks"]);
});
