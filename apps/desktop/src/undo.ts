// ⌘Z. The library keeps the record of its own edits (edit_log), so undo goes
// through that, newest first, whatever made the edit: this file only adds the
// names shown for them, and the stick edits, which the library doesn't record.

import { api, type LibraryEdit } from "./api";
import { dismissToast, toast, toastError } from "./decks/toast";

interface LibraryStep {
  label: string;
  /** Its message, which goes once the step is undone. */
  toast?: number;
  edits: LibraryEdit[];
}
interface StickStep {
  label: string;
  toast?: number;
  at: number;
  undo: () => Promise<unknown>;
}

const LIMIT = 50;
/** ⌘Z stops at what was done before TuneOx was opened. */
const opened = Date.now();
let steps: LibraryStep[] = [];
let stickSteps: StickStep[] = [];
let busy = false;
let undone: (library: boolean) => void = () => {};

/** Called after each undo, to refresh what's on screen. `library`: more than a stick changed. */
export function onUndone(refresh: (library: boolean) => void): void {
  undone = refresh;
}

const same = (a: LibraryEdit, b: LibraryEdit) => a.id === b.id && a.made_at === b.made_at;
const stepOf = (edit: LibraryEdit) => steps.find((s) => s.edits.some((e) => same(e, edit)));

/** This session's edits that can be undone, newest first. */
const undoable = async () =>
  (await api.listEdits(100)).filter((e) => !e.undone && !e.background && e.made_at >= opened);

/**
 * Names the library edit just made and shows it with an Undo button. One step
 * can be several commands (a playlist created, then filled): the newest edits
 * by `commands` (names, or their first letters) not named yet are taken back together.
 */
export async function pushUndo(label: string, commands: string[]): Promise<void> {
  const edits: LibraryEdit[] = [];
  for (const edit of await undoable().catch(() => [])) {
    if (stepOf(edit) || !commands.some((c) => edit.command.startsWith(c))) break;
    edits.push(edit);
  }
  if (edits.length === 0) {
    toast(label); // nothing changed
    return;
  }
  const step: LibraryStep = { label, edits };
  steps = [...steps, step].slice(-LIMIT);
  offer(step);
}

/** Shows a step with its own Undo button, in place of the step before's. */
function offer(step: LibraryStep | StickStep): void {
  for (const s of [...steps, ...stickSteps]) if (s.toast !== undefined) dismissToast(s.toast);
  step.toast = toast(step.label, { label: "Undo", run: () => undoLast(step) });
}

/** Records a stick edit and how to reverse it, and shows it with an Undo button. */
export function pushStickUndo(label: string, undo: () => Promise<unknown>): void {
  const step: StickStep = { label, at: Date.now(), undo };
  stickSteps = [...stickSteps, step].slice(-LIMIT);
  offer(step);
}

/** Edits without a label of their own. */
const NAMES: Record<string, string> = {
  deck_hot_cue: "Hot cue set",
  deck_hot_cue_delete: "Hot cue deleted",
  deck_memory_cue_set: "Memory cue set",
  deck_memory_cue_delete: "Memory cue deleted",
  update_tracks: "Track info edited",
  set_artwork: "Artwork changed",
  reload_tags: "Tags reloaded",
  add_files: "Files added",
  generate_cues: "Cues generated",
  set_tag_list: "Tag List changed",
  apply_change_set: "Reviewed changes applied",
};
const nameOf = (command: string) => {
  const words = command.replace(/_/g, " ");
  return NAMES[command] ?? words[0].toUpperCase() + words.slice(1);
};

/** Undoes the newest edit, library or stick. With `only`, just that step: not whatever was done since. */
export async function undoLast(only?: LibraryStep | StickStep): Promise<void> {
  if (busy) return;
  busy = true;
  let library = false;
  try {
    const edits = await undoable();
    const stick = stickSteps[stickSteps.length - 1];
    const newest = stick && (edits.length === 0 || stick.at >= edits[0].made_at) ? stick : edits[0] && stepOf(edits[0]);
    if (only && newest !== only) {
      toast("Something else has changed since. ⌘Z undoes the newest change first.");
      return;
    }
    if (newest?.toast !== undefined) dismissToast(newest.toast);
    if (stick && newest === stick) {
      stickSteps = stickSteps.slice(0, -1);
      await stick.undo();
      toast(`Undone: ${stick.label}`);
    } else if (edits.length > 0) {
      library = true;
      const step = stepOf(edits[0]);
      const label = step?.label ?? nameOf(edits[0].command);
      const errors: string[] = [];
      // Newest first; one undone some other way meanwhile isn't listed any more.
      for (const edit of step ? edits.filter((e) => step.edits.some((s) => same(s, e))) : [edits[0]]) {
        errors.push(...(await api.undoEdit(edit.id)).file_errors);
      }
      steps = steps.filter((s) => s !== step);
      toast(`Undone: ${label}${errors.length ? ` · ${errors.length} audio files couldn't be put back` : ""}`);
    } else {
      toast("Nothing to undo");
      return;
    }
  } catch (e) {
    toastError(e);
  } finally {
    busy = false;
  }
  undone(library);
}
