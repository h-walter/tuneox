// EDIT mode's arrangement as bar blocks: the stored edit is an ordered list
// of source beat ranges (`set_track_edit`); the editor works on bars (up to
// four beats each) and merges them back into ranges to save.

export interface EditSegment {
  start_beat: number;
  beats: number;
  gain_db?: number;
}

/** One block in the editor: `beats` beats of the original from `start`. */
export interface Block {
  start: number;
  beats: number;
  gain_db: number;
}

/** Splits segments into blocks that start on downbeats. `barPosition(i)`
 * is beat i's position in its bar, 1–4. */
export function toBlocks(segments: EditSegment[], barPosition: (beat: number) => number): Block[] {
  const blocks: Block[] = [];
  for (const s of segments) {
    let at = s.start_beat;
    const end = s.start_beat + s.beats;
    while (at < end) {
      const toBar = (5 - barPosition(at)) % 4 || 4;
      const beats = Math.min(toBar, end - at);
      blocks.push({ start: at, beats, gain_db: s.gain_db ?? 0 });
      at += beats;
    }
  }
  return blocks;
}

/** Joins blocks that follow on from each other at the same gain. */
export function toSegments(blocks: Block[]): EditSegment[] {
  const out: EditSegment[] = [];
  for (const b of blocks) {
    const last = out[out.length - 1];
    if (last && last.start_beat + last.beats === b.start && (last.gain_db ?? 0) === b.gain_db) last.beats += b.beats;
    else out.push({ start_beat: b.start, beats: b.beats, gain_db: b.gain_db });
  }
  return out;
}

/** The blocks without the selected ones. */
export function remove(blocks: Block[], selected: Set<number>): Block[] {
  return blocks.filter((_, i) => !selected.has(i));
}

/** The selected blocks copied in after the last of them. Returns the new
 * blocks and the copies' indices. */
export function duplicate(blocks: Block[], selected: Set<number>): [Block[], Set<number>] {
  if (selected.size === 0) return [blocks, selected];
  const picked = [...selected].sort((a, b) => a - b);
  const after = picked[picked.length - 1] + 1;
  const copies = picked.map((i) => ({ ...blocks[i] }));
  const next = [...blocks.slice(0, after), ...copies, ...blocks.slice(after)];
  return [next, new Set(copies.map((_, k) => after + k))];
}

/** Moves the selected blocks, kept together in order, `by` places. */
export function move(blocks: Block[], selected: Set<number>, by: number): [Block[], Set<number>] {
  if (selected.size === 0) return [blocks, selected];
  const picked = [...selected].sort((a, b) => a - b);
  const moving = picked.map((i) => blocks[i]);
  const rest = remove(blocks, selected);
  const at = Math.max(0, Math.min(rest.length, picked[0] + by));
  const next = [...rest.slice(0, at), ...moving, ...rest.slice(at)];
  return [next, new Set(moving.map((_, k) => at + k))];
}

/** Pastes `clip` before block `at`. */
export function paste(blocks: Block[], clip: Block[], at: number): [Block[], Set<number>] {
  const next = [...blocks.slice(0, at), ...clip.map((b) => ({ ...b })), ...blocks.slice(at)];
  return [next, new Set(clip.map((_, k) => at + k))];
}
