// What the deck controls and keys do. Every action updates the screen at once
// (an optimistic patch where the outcome is certain), sends the command, and
// replaces the guess with the engine's state when the reply lands. Errors
// show as toasts; nothing waits on the engine.

import { positionAt, tempoFactor } from "./clock";
import { commands, type CueTarget, type GridEdit, type MixerInput } from "./commands";
import { memoryCueAt, withoutHotCue, withoutMemoryCue } from "./cues";
import { friendlyError } from "./errors";
import { FINE_JUMP_US, LOOP_SIZES, TAP_RESET_MS, jumpBeats, tapBpm } from "./grid";
import { settings, ZOOM_SPANS, DEFAULT_ZOOM, type QuantizeValue, type SyncPhase } from "./settings";
import { store } from "./store";
import { toast, toastError } from "./toast";
import { trackData, tracksEdited } from "./trackData";
import { pushUndo } from "../undo";
import { deckLetter, shownDecks, type AutoCue, type BendDirection, type ButtonAction, type DeckId, type DeckState, type MixerState } from "./types";

const engineNow = () => store.clock.engineNow(performance.now());

export function currentPosition(deck: DeckId): number {
  return positionAt(store.deck(deck), engineNow());
}

/** A deck's state right now, optimistic changes included. */
export function deckState(deck: DeckId): DeckState {
  return store.deck(deck);
}

const loaded = (deck: DeckId) => store.deck(deck).track_id != null;

/** The decks a transport action goes to: every shown deck with DUAL CONTROL on. */
function targets(deck: DeckId): DeckId[] {
  if (!settings.get().dualControl) return [deck];
  return shownDecks(settings.get().fourDecks).filter((d) => d === deck || loaded(d));
}

function send(deck: DeckId, request: Promise<DeckState>, patch?: Partial<DeckState>): Promise<void> {
  const id = patch ? store.patch(deck, patch) : 0;
  return request
    .then((state) => store.applyDeck(state))
    .catch((e) => void toastError(e))
    .finally(() => id && store.unpatch(deck, id));
}

// ── Loading ─────────────────────────────────────────────────────────────────

/** What each deck couldn't load, shown on it until the next load. */
const loadErrors = new Map<DeckId, number>();

export function loadTrack(deck: DeckId, trackId: number): void {
  store.unpatch(deck, loadErrors.get(deck) ?? 0);
  // Loading can start background analysis (a stick track's own waveforms).
  const load = commands.load(deck, trackId);
  load.then(
    () => window.dispatchEvent(new Event("tuneox-deck-loaded")),
    (e) => {
      store.unpatch(deck, loadErrors.get(deck) ?? 0);
      loadErrors.set(deck, store.patch(deck, { error: friendlyError(String(e)) }));
    },
  );
  send(deck, load, {
    track_id: trackId,
    loading: true,
    error: null,
    playing: false,
    rate: 0,
    position_us: 0,
    cue_us: null,
    cue_hot_cue: null,
    loop: null,
    last_loop: null,
    loop_in_us: null,
    hot_cues: [],
    memory_cues: [],
  });
}

/** Double-click in the browser: deck A unless it's playing, else deck B. */
export function loadToFreeDeck(trackId: number): void {
  loadTrack(store.deck(1).playing ? 2 : 1, trackId);
}

// ── Transport ───────────────────────────────────────────────────────────────

function play(deck: DeckId) {
  const state = store.deck(deck);
  if (state.track_id == null) return;
  send(deck, commands.play(deck), {
    playing: true,
    rate: state.loading && state.duration_us === 0 ? 0 : tempoFactor(state.tempo_percent),
    position_us: currentPosition(deck),
    at_ms: engineNow(),
  });
}

function pause(deck: DeckId) {
  if (!loaded(deck)) return;
  send(deck, commands.pause(deck), { playing: false, rate: 0, position_us: currentPosition(deck), at_ms: engineNow() });
}

export function playPause(deck: DeckId): void {
  const playing = store.deck(deck).playing;
  for (const d of targets(deck)) (playing ? pause : play)(d);
}

export function cuePress(deck: DeckId): void {
  for (const d of targets(deck)) if (loaded(d)) send(d, commands.cue(d, "press"));
}

export function cueRelease(deck: DeckId): void {
  for (const d of targets(deck)) if (loaded(d)) send(d, commands.cue(d, "release"));
}

export function beatJump(deck: DeckId, direction: -1 | 1): void {
  const beats = jumpBeats(settings.get().jump[deck - 1]);
  for (const d of targets(deck)) {
    if (!loaded(d)) continue;
    if (beats === 0) seekTo(d, currentPosition(d) + direction * FINE_JUMP_US);
    else send(d, commands.beatJump(d, direction * beats));
  }
}

export function hotCuePress(deck: DeckId, slot: number): void {
  if (loaded(deck)) send(deck, commands.hotCue(deck, slot, "press"));
}

export function hotCueRelease(deck: DeckId, slot: number): void {
  if (loaded(deck)) send(deck, commands.hotCue(deck, slot, "release"));
}

export function memoryCue(deck: DeckId, target: number | "next" | "prev"): void {
  const state = store.deck(deck);
  if (state.track_id == null) return;
  if (typeof target === "number" && target >= state.memory_cues.length) return;
  send(deck, commands.memoryCue(deck, target));
}

// ── Cue edits (saved to the track in the library by the engine side) ───────

/** ✕ on a hot cue row, ⌘1–3: clears the pad. */
export function hotCueDelete(deck: DeckId, slot: number): void {
  const state = store.deck(deck);
  if (state.track_id == null || !state.hot_cues.some((c) => c.slot === slot)) return;
  send(deck, commands.hotCueDelete(deck, slot), withoutHotCue(state, slot));
}

/** MEMORY / M: saves the cue point, or the current or last loop, as a memory cue. */
export function memoryCueSet(deck: DeckId): void {
  if (!loaded(deck)) return;
  const before = store.deck(deck).memory_cues.length;
  const saved = commands.memoryCueSet(deck);
  send(deck, saved);
  saved.then(
    (state) => state.memory_cues.length === before && toast("There's already a memory cue here"),
    () => {},
  );
}

/** ✕ on a memory cue row. */
export function memoryCueDelete(deck: DeckId, index: number): void {
  const state = store.deck(deck);
  if (state.track_id == null || index >= state.memory_cues.length) return;
  send(deck, commands.memoryCueDelete(deck, index), withoutMemoryCue(state, index));
}

/** X: deletes the memory cue the deck is parked on (call one first, as in rekordbox). */
export function memoryCueDeleteHere(deck: DeckId): void {
  const state = store.deck(deck);
  if (state.track_id == null) return;
  const index = memoryCueAt(state, currentPosition(deck));
  if (index == null) {
    toast(`Deck ${deckLetter(deck)} isn't on a memory cue. Call one first (A–; or N/B), then X deletes it.`);
    return;
  }
  memoryCueDelete(deck, index);
}

// Seeks coalesce: while one is in flight only the latest target waits, so a
// fast drag never queues up stale jumps.
const seeks: { busy: boolean; next: number | null; patch: number }[] = [
  { busy: false, next: null, patch: 0 },
  { busy: false, next: null, patch: 0 },
];

export function seekTo(deck: DeckId, positionUs: number): void {
  const state = store.deck(deck);
  if (state.track_id == null) return;
  const target = Math.max(0, state.duration_us > 0 ? Math.min(positionUs, state.duration_us) : positionUs);
  const s = seeks[deck - 1];
  if (s.patch) store.unpatch(deck, s.patch);
  // Leaving the loop ends it (engine rule); show that at once too.
  const leavesLoop = state.loop && (target < state.loop.start_us || target >= state.loop.end_us);
  s.patch = store.patch(deck, { position_us: target, at_ms: engineNow(), ...(leavesLoop ? { loop: null } : {}) });
  s.next = target;
  pumpSeek(deck);
}

function pumpSeek(deck: DeckId) {
  const s = seeks[deck - 1];
  if (s.busy || s.next == null) return;
  const target = s.next;
  const patch = s.patch;
  s.next = null;
  s.patch = 0;
  s.busy = true;
  commands
    .seek(deck, target)
    .then((state) => store.applyDeck(state))
    .catch((e) => void toastError(e))
    .finally(() => {
      store.unpatch(deck, patch);
      s.busy = false;
      pumpSeek(deck);
    });
}

// ── Scrubbing ───────────────────────────────────────────────────────────────
// Dragging the enlarged waveform moves the deck like a record (deck_scrub).
// The waveform follows the pointer exactly (a patch on the shown state); the
// audio follows in the engine. Commands go one at a time and consecutive
// moves collapse to the latest, so a fast drag never queues up. While the
// pointer is down the position is re-sent every KEEP_ALIVE_MS: the engine lets
// go of a scrub it hasn't heard from for 1.5 s, which keeps a lost pointer-up
// from leaving the deck held.

const KEEP_ALIVE_MS = 250;

interface ScrubOp {
  action: "start" | "move" | "end";
  position?: number;
}

interface Scrub {
  ops: ScrubOp[];
  busy: boolean;
  /** The patch showing the dragged position. */
  patch: number;
  /** Stops waiting for the engine to settle after a drag. */
  settle: (() => void) | null;
  /** Where the hand holds the record, and the timer re-sending it. */
  target: number;
  keepAlive: ReturnType<typeof setInterval> | undefined;
}

const scrubs: [Scrub, Scrub] = [
  { ops: [], busy: false, patch: 0, settle: null, target: 0, keepAlive: undefined },
  { ops: [], busy: false, patch: 0, settle: null, target: 0, keepAlive: undefined },
];

function showScrubPosition(deck: DeckId, positionUs: number, rate = 0) {
  const s = scrubs[deck - 1];
  const previous = s.patch;
  s.patch = store.patch(deck, { position_us: positionUs, at_ms: engineNow(), rate });
  if (previous) store.unpatch(deck, previous);
}

function queueScrub(deck: DeckId, op: ScrubOp) {
  const s = scrubs[deck - 1];
  const last = s.ops[s.ops.length - 1];
  if (op.action === "move" && last?.action === "move") last.position = op.position;
  else s.ops.push(op);
  pumpScrub(deck);
}

function pumpScrub(deck: DeckId) {
  const s = scrubs[deck - 1];
  const op = s.busy ? undefined : s.ops.shift();
  if (!op) return;
  s.busy = true;
  commands
    .scrub(deck, op.action, op.position)
    .then((state) => store.applyDeck(state))
    .catch((e) => void toastError(e))
    .finally(() => {
      s.busy = false;
      if (op.action === "end" && s.ops.length === 0) awaitSettle(deck);
      pumpScrub(deck);
    });
}

/** Keeps the dragged position on screen until the engine has settled or handed over to playback. */
function awaitSettle(deck: DeckId) {
  const s = scrubs[deck - 1];
  const patch = s.patch;
  const done = () => {
    stop();
    clearTimeout(timer);
    store.unpatch(deck, patch);
    if (s.patch === patch) s.patch = 0;
    if (s.settle === done) s.settle = null;
  };
  const stop = store.subscribeFrames((d) => d === deck && !store.deck(deck).scrubbing && done());
  const timer = setTimeout(done, 400);
  s.settle = done;
  if (!store.deck(deck).scrubbing) done();
}

/** Pointer down and moving on a lane: the hand goes on the record. Returns where it was. */
export function scrubStart(deck: DeckId): number {
  const state = store.deck(deck);
  if (state.track_id == null) return 0;
  const s = scrubs[deck - 1];
  s.settle?.();
  const position = currentPosition(deck);
  showScrubPosition(deck, position);
  queueScrub(deck, { action: "start", position });
  s.target = position;
  clearInterval(s.keepAlive);
  s.keepAlive = setInterval(() => {
    if (!loaded(deck)) clearInterval(s.keepAlive);
    else if (s.ops.length === 0) queueScrub(deck, { action: "move", position: s.target });
  }, KEEP_ALIVE_MS);
  return position;
}

export function scrubMove(deck: DeckId, positionUs: number): void {
  const state = store.deck(deck);
  if (state.track_id == null) return;
  const target = Math.max(0, state.duration_us > 0 ? Math.min(positionUs, state.duration_us) : positionUs);
  scrubs[deck - 1].target = target;
  showScrubPosition(deck, target);
  queueScrub(deck, { action: "move", position: target });
}

/** Pointer up: let go. A playing deck plays on from here; a paused one rests here. */
export function scrubEnd(deck: DeckId, positionUs: number): void {
  const s = scrubs[deck - 1];
  clearInterval(s.keepAlive);
  s.keepAlive = undefined;
  const state = store.deck(deck);
  if (state.track_id == null) return;
  const target = Math.max(0, state.duration_us > 0 ? Math.min(positionUs, state.duration_us) : positionUs);
  showScrubPosition(deck, target, state.playing ? tempoFactor(state.tempo_percent) : 0);
  queueScrub(deck, { action: "end", position: target });
}

// ── Loops ───────────────────────────────────────────────────────────────────

export function loopIn(deck: DeckId): void {
  if (loaded(deck)) send(deck, commands.loopIn(deck));
}

export function loopOut(deck: DeckId): void {
  if (loaded(deck)) send(deck, commands.loopOut(deck));
}

/** R / RELOOP-EXIT: exits an active loop, else returns to the last one. */
export function reloopExit(deck: DeckId): void {
  const state = store.deck(deck);
  if (state.track_id == null) return;
  if (state.loop) send(deck, commands.loopExit(deck), { loop: null });
  else send(deck, commands.reloop(deck));
}

export function beatLoop(deck: DeckId, beats: number): void {
  if (loaded(deck)) send(deck, commands.loop(deck, beats));
}

/** The auto loop button: loops the selected size (the same size again exits). */
export function autoLoop(deck: DeckId): void {
  beatLoop(deck, settings.get().loopBeats[deck - 1]);
}

/** `<` / `>`: halves or doubles the loop size, and an active loop with it. */
export function loopSize(deck: DeckId, factor: "half" | "double"): void {
  const current = settings.get().loopBeats[deck - 1];
  const index = LOOP_SIZES.indexOf(current);
  const next = LOOP_SIZES[Math.max(0, Math.min(LOOP_SIZES.length - 1, index + (factor === "double" ? 1 : -1)))];
  if (next !== undefined) settings.updateDeck("loopBeats", deck, next);
  if (store.deck(deck).loop) send(deck, commands.loopResize(deck, factor));
}

// ── Tempo and sync ──────────────────────────────────────────────────────────

export function toggleSync(deck: DeckId): void {
  const state = store.deck(deck);
  if (state.track_id == null) return;
  const on = state.sync_mode === "off";
  send(deck, commands.sync(deck, on), { sync_mode: on ? "beat" : "off" });
}

export function setMaster(deck: DeckId): void {
  if (loaded(deck)) send(deck, commands.setMaster(deck), { master: true });
}

/** The quantize resolution for both decks (persisted; sent to the engine). */
export function setQuantizeValue(beats: QuantizeValue): void {
  settings.update({ quantizeBeats: beats });
  commands.quantizeValue(beats).catch(toastError);
}

/** rekordbox's Smart Cue (persisted; sent to the engine). */
export function setSmartCue(on: boolean): void {
  settings.update({ smartCue: on });
  commands.smartCue(on).catch(toastError);
}

/** Hot cues play only while held when the deck is paused (persisted; sent to the engine). */
export function setHotCueGate(on: boolean): void {
  settings.update({ hotCueGate: on });
  commands.hotCueGate(on).catch(toastError);
}

/** A deck's tempo range, ± percent (persisted; sent to the engine). */
export function setTempoRange(deck: DeckId, range: number): void {
  settings.updateDeck("tempoRange", deck, range);
  send(deck, commands.setTempoRange(deck, range));
}

/** rekordbox's Auto Cue: where decks park on load (persisted; sent to the engine). */
export function setAutoCue(mode: AutoCue, level = settings.get().autoCueLevel): void {
  settings.update({ autoCue: mode, autoCueLevel: level });
  commands.autoCue(mode, level).catch(toastError);
}

/** Whether loading fills the pads with the track's hot cues (persisted; sent to the engine). */
export function setHotCueAutoLoad(on: boolean): void {
  settings.update({ hotCueAutoLoad: on });
  commands.hotCueAutoLoad(on).catch(toastError);
}

/** What beat sync aligns: the beat, or (a TuneOx extra) the bar. */
export function setSyncPhase(unit: SyncPhase): void {
  settings.update({ syncPhase: unit });
  commands.syncPhase(unit).catch(toastError);
}

/** At launch: hands the persisted player preferences to the engine. */
export function applyPlayerSettings(status: {
  quantize_beats: number;
  sync_phase: SyncPhase;
  smart_cue: boolean;
  hot_cue_gate?: boolean;
  auto_cue?: AutoCue;
  auto_cue_level_db?: number;
  hot_cue_auto_load?: boolean;
  decks: DeckState[];
}): void {
  const s = settings.get();
  status.decks.forEach((d, i) => {
    const on = s.masterTempo[i];
    if (d.master_tempo !== on) commands.setMasterTempo((i + 1) as DeckId, on).then((state) => store.applyDeck(state)).catch(toastError);
  });
  status.decks.forEach((d, i) => {
    if (d.tempo_range !== s.tempoRange[i]) send((i + 1) as DeckId, commands.setTempoRange((i + 1) as DeckId, s.tempoRange[i]));
  });
  if ((status.hot_cue_gate ?? false) !== s.hotCueGate) commands.hotCueGate(s.hotCueGate).catch(toastError);
  if (status.quantize_beats !== s.quantizeBeats) commands.quantizeValue(s.quantizeBeats).catch(toastError);
  if (status.sync_phase !== s.syncPhase) commands.syncPhase(s.syncPhase).catch(toastError);
  if (status.smart_cue !== s.smartCue) commands.smartCue(s.smartCue).catch(toastError);
  if ((status.auto_cue ?? "off") !== s.autoCue || (status.auto_cue_level_db ?? -60) !== s.autoCueLevel)
    commands.autoCue(s.autoCue, s.autoCueLevel).catch(toastError);
  if ((status.hot_cue_auto_load ?? true) !== s.hotCueAutoLoad) commands.hotCueAutoLoad(s.hotCueAutoLoad).catch(toastError);
}

// ── Cue colours and names ───────────────────────────────────────────────────

/** Sets the colour (palette index, null = the slot's default) of a cue on
 *  `deck`'s track. */
export function cueColor(deck: DeckId, target: CueTarget, color: number | null): void {
  const track = store.deck(deck).track_id;
  if (track == null) return;
  commands
    .setCueColor(track, target, color)
    .then(() => {
      refreshDecks();
      pushUndo("Cue colour changed", ["set_cue_color"]);
    })
    .catch(toastError);
}

/** Names a cue on `deck`'s track (empty removes the name). */
export function cueComment(deck: DeckId, target: CueTarget, comment: string): void {
  const track = store.deck(deck).track_id;
  if (track == null) return;
  commands
    .setCueComment(track, target, comment.trim() || null)
    .then(() => {
      refreshDecks();
      pushUndo("Cue renamed", ["set_cue_comment"]);
    })
    .catch(toastError);
}

/** Flags or unflags a memory loop as an active loop. */
export function activeLoop(deck: DeckId, startUs: number, active: boolean): void {
  const track = store.deck(deck).track_id;
  if (track == null) return;
  commands
    .setActiveLoop(track, startUs, active)
    .then(() => {
      refreshDecks();
      pushUndo(active ? "Active loop on" : "Active loop off", ["set_active_loop"]);
    })
    .catch(toastError);
}

/** Turns hot cues into memory cues or back, or sorts the hot cues A, B, C… by time. */
export function convertCues(
  deck: DeckId,
  change: { hot_cues?: number[]; memory_cues?: number[]; sort_hot_cues?: boolean },
  what: string,
): void {
  const track = store.deck(deck).track_id;
  if (track == null) return;
  commands
    .convertCues(track, change)
    .then(() => {
      refreshDecks();
      pushUndo(what, ["convert_cues"]);
    })
    .catch(toastError);
}

/** Copies one track's cues onto others (replacing theirs). */
export function copyCues(from: number, to: number[]): void {
  commands
    .copyCues(from, to)
    .then((r) => {
      refreshDecks();
      const ids = r.tracks.map((t) => t.track_id);
      tracksEdited(ids);
      const n = r.tracks.length;
      const past = r.tracks.reduce((sum, t) => sum + t.past_end, 0);
      const skipped = past ? ` · ${past} left out, past the end of the track` : "";
      pushUndo(`Cues pasted onto ${n} track${n === 1 ? "" : "s"}${skipped}`, ["copy_cues"]);
    })
    .catch(toastError);
}

// ── Beat grid edits ─────────────────────────────────────────────────────────

/** Runs a grid edit on `deck`'s track: the waveform and BPM update at once. */
async function gridEdit(label: string, edit: Promise<GridEdit>): Promise<void> {
  try {
    const r = await edit;
    trackData.setGrid(r.track_id, r.beats);
    refreshDecks();
    tracksEdited([r.track_id]); // the row's BPM and the detail pane
    pushUndo(label, ["grid_"]);
  } catch (e) {
    toastError(e);
  }
}

/** Shows the decks as the engine has them, e.g. after cues changed in the library. */
export function refreshDecks() {
  commands
    .status()
    .then((s) => s.decks.forEach((d) => store.applyDeck(d)))
    .catch(() => {});
}

export function gridSetDownbeat(deck: DeckId): void {
  if (loaded(deck)) gridEdit("Downbeat set at the playhead", commands.gridSetDownbeat(deck));
}

/** Moves the grid `ms` later (negative: earlier). */
export function gridShift(deck: DeckId, ms: number): void {
  if (loaded(deck)) gridEdit(`Grid moved ${ms > 0 ? "later" : "earlier"} ${Math.abs(ms)} ms`, commands.gridShift(deck, ms));
}

export function gridSetBpm(deck: DeckId, bpm: number): void {
  if (loaded(deck)) gridEdit(`Grid set to ${bpm.toFixed(2)} BPM`, commands.gridSetBpm(deck, bpm));
}

export function gridScale(deck: DeckId, factor: "double" | "half"): void {
  if (!loaded(deck)) return;
  gridEdit(factor === "double" ? "Grid BPM doubled" : "Grid BPM halved", factor === "double" ? commands.gridDouble(deck) : commands.gridHalve(deck));
}

/** Widens (positive ms per beat) or shrinks the beat interval around the playhead. */
export function gridStretch(deck: DeckId, ms: number): void {
  if (loaded(deck)) gridEdit(`Beat interval ${ms > 0 ? "widened" : "shrunk"} ${Math.abs(ms)} ms`, commands.gridStretch(deck, ms));
}

/** Makes the beat at the playhead beat 1 of a bar, moving nothing (1.1 Bars). */
export function gridShiftBars(deck: DeckId): void {
  if (loaded(deck)) gridEdit("Bar 1 set at the playhead", commands.gridShiftBars(deck));
}

/** Tap tempo: the BPM of the taps so far (see `tapBpm`), or null. */
const taps = new Map<DeckId, number[]>();
export function tapTempo(deck: DeckId, now = performance.now()): number | null {
  const list = taps.get(deck) ?? [];
  if (list.length && now - list[list.length - 1] > TAP_RESET_MS) list.length = 0;
  list.push(now);
  if (list.length > 16) list.shift();
  taps.set(deck, list);
  return tapBpm(list);
}

/** MASTER TEMPO: remembered per deck, like rekordbox. */
export function toggleMasterTempo(deck: DeckId): void {
  const on = !store.deck(deck).master_tempo;
  settings.updateDeck("masterTempo", deck, on);
  send(deck, commands.setMasterTempo(deck, on), { master_tempo: on });
}

/** KEY SHIFT: a semitone up or down (−12…12); 0 resets. */
export function keyShift(deck: DeckId, delta: number | "reset"): void {
  if (!loaded(deck)) return;
  const now = store.deck(deck).key_shift;
  const to = delta === "reset" ? 0 : Math.max(-12, Math.min(12, now + delta));
  if (to !== now) send(deck, commands.keyShift(deck, to), { key_shift: to });
}

/** KEY SYNC: into the other deck's key (or its relative major/minor). */
export function keySync(deck: DeckId): void {
  if (loaded(deck)) send(deck, commands.keySync(deck));
}

export function slip(deck: DeckId): void {
  const on = !store.deck(deck).slip;
  send(deck, commands.slip(deck, on), { slip: on });
}

export function reverse(deck: DeckId): void {
  const on = !store.deck(deck).reverse;
  send(deck, commands.reverse(deck, on), { reverse: on });
}

/** Brake (or spin back) a playing deck to a stop. */
export function brake(deck: DeckId, spinBack: boolean): void {
  if (store.deck(deck).playing) send(deck, commands.brake(deck, spinBack));
}

/** A roll pad going down or coming back up. */
export function loopRoll(deck: DeckId, beats: number, action: ButtonAction): void {
  if (loaded(deck)) send(deck, commands.loopRoll(deck, beats, action));
}

export function toggleQuantize(deck: DeckId): void {
  const on = !store.deck(deck).quantize;
  send(deck, commands.setQuantize(deck, on), { quantize: on });
}

export function tempoReset(deck: DeckId): void {
  if (loaded(deck)) send(deck, commands.tempoReset(deck));
}

export function setBpm(deck: DeckId, bpm: number): void {
  if (loaded(deck)) send(deck, commands.setBpm(deck, bpm));
}

function stepTempo(deck: DeckId, delta: number) {
  const state = store.deck(deck);
  if (state.track_id == null) return;
  const range = state.tempo_range || 10;
  const percent = Math.max(-range, Math.min(range, Math.round((state.tempo_percent + delta) * 10000) / 10000));
  if (percent === state.tempo_percent) return;
  const factor = tempoFactor(percent);
  send(deck, commands.setTempo(deck, percent), {
    tempo_percent: percent,
    bpm: state.original_bpm != null ? state.original_bpm * factor : state.bpm,
  });
}

/** −/+ hold: 0.02 % per step, 0.1 % once held 500 ms (rekordbox's EXPORT players). */
const FINE_STEP = 0.02;
const COARSE_STEP = 0.1;
const COARSE_AFTER_MS = 500;
const REPEAT_DELAY_MS = 300;
const REPEAT_MS = 50;
const repeaters = new Map<DeckId, ReturnType<typeof setTimeout>>();

export function tempoStepPress(deck: DeckId, direction: -1 | 1): void {
  tempoStepRelease(deck);
  const start = performance.now();
  stepTempo(deck, direction * FINE_STEP);
  const tick = () => {
    const held = performance.now() - start;
    stepTempo(deck, direction * (held >= COARSE_AFTER_MS ? COARSE_STEP : FINE_STEP));
    repeaters.set(deck, setTimeout(tick, REPEAT_MS));
  };
  repeaters.set(deck, setTimeout(tick, REPEAT_DELAY_MS));
}

export function tempoStepRelease(deck: DeckId): void {
  const timer = repeaters.get(deck);
  if (timer !== undefined) clearTimeout(timer);
  repeaters.delete(deck);
}

export function pitchBend(deck: DeckId, direction: BendDirection, action: "press" | "release"): void {
  if (loaded(deck)) send(deck, commands.pitchBend(deck, direction, action));
}

// ── View ────────────────────────────────────────────────────────────────────

export function toggleTimeMode(deck: DeckId): void {
  settings.updateDeck("timeMode", deck, settings.get().timeMode[deck - 1] === "remaining" ? "elapsed" : "remaining");
}

export function zoom(direction: -1 | 0 | 1): void {
  settings.update((s) => ({
    zoom: direction === 0 ? DEFAULT_ZOOM : Math.max(0, Math.min(ZOOM_SPANS.length - 1, s.zoom - direction)),
  }));
}

// ── Mixer ───────────────────────────────────────────────────────────────────

type MixerGroup = "1" | "2" | "global";
interface MixerQueue {
  /** Sent, not yet answered. */
  inFlight: MixerInput | null;
  /** Waiting for the one in flight. */
  next: MixerInput | null;
}
const mixerQueues = new Map<MixerGroup, MixerQueue>();
/** The mixer as the engine last reported it, without local changes on top. */
let engineMixer: MixerState | null = null;

function applyLocally(input: MixerInput): void {
  const m = store.mixer;
  const next: MixerState = { ...m, channels: m.channels.map((c) => ({ ...c })) };
  if (input.deck) {
    const { deck, ...channel } = input;
    Object.assign(next.channels[deck - 1], channel);
  }
  if (input.crossfader !== undefined) next.crossfader = input.crossfader;
  if (input.master_volume !== undefined) next.master_volume = input.master_volume;
  store.applyMixer(next);
}

/**
 * The engine's mixer state (event or reply), with changes it hasn't applied
 * yet kept on top, so a slow event never drags a fader back.
 */
export function applyEngineMixer(mixer: MixerState): void {
  engineMixer = mixer;
  store.applyMixer(mixer);
  for (const queue of mixerQueues.values()) {
    if (queue.inFlight || queue.next) applyLocally({ ...queue.inFlight, ...queue.next });
  }
}

/**
 * Sets mixer values. Shown at once; while a change is in flight only the
 * latest value per channel waits, so dragging a fader stays cheap.
 */
export function mixerSet(input: MixerInput): void {
  // Before the first engine reply the store holds the engine's (from status).
  engineMixer ??= store.mixer;
  applyLocally(input);
  const group: MixerGroup = input.deck ? (String(input.deck) as MixerGroup) : "global";
  const queue = mixerQueues.get(group) ?? { inFlight: null, next: null };
  mixerQueues.set(group, queue);
  queue.next = { ...queue.next, ...input };
  pumpMixer(queue);
}

function pumpMixer(queue: MixerQueue) {
  if (queue.inFlight || !queue.next) return;
  const input = queue.next;
  queue.next = null;
  queue.inFlight = input;
  commands
    .mixer(input)
    .then((mixer) => {
      queue.inFlight = null;
      applyEngineMixer(mixer);
    })
    .catch((e) => {
      queue.inFlight = null;
      // Show the engine's value again; changes still queued stay on top.
      if (engineMixer) applyEngineMixer(engineMixer);
      toastError(e);
    })
    .finally(() => pumpMixer(queue));
}
