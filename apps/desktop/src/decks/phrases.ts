// rekordbox's phrase analysis (get_phrases): phrases by beat, turned into
// times on the track's beat grid for the overview's phrase bars and the
// INFO tab.

import type { BeatGrid } from "./grid";

export interface Phrase {
  /** First beat, from 1 on the beat grid. */
  beat: number;
  kind: number;
  label: string;
  fill: boolean;
}

export interface PhraseData {
  mood: "high" | "mid" | "low" | null;
  end_beat: number | null;
  phrases: Phrase[];
}

/** Where a track has vocals (get_vocal_regions). */
export interface VocalRegion {
  start_us: number;
  end_us: number;
}

export interface PhraseSpan {
  start_us: number;
  end_us: number;
  label: string;
  color: string;
}

/** Colours by phrase name, in the spirit of rekordbox's phrase bars. */
export function phraseColor(label: string): string {
  if (label === "Intro" || label === "Outro") return "#5a6f8c";
  if (label === "Chorus") return "#d8a22e";
  if (label === "Up") return "#c8553d";
  if (label === "Down") return "#3d8fc8";
  if (label === "Bridge") return "#8a5ac8";
  return "#4f9e62"; // verses
}

/** The phrases as times: each runs to the next, the last to the end beat. */
export function phraseSpans(data: PhraseData | null, grid: BeatGrid | null): PhraseSpan[] {
  if (!data || !grid || grid.times.length === 0) return [];
  const at = (beat: number) => grid.times[Math.min(grid.times.length - 1, Math.max(0, beat - 1))];
  return data.phrases.map((p, i) => {
    const endBeat = data.phrases[i + 1]?.beat ?? data.end_beat ?? p.beat;
    return { start_us: at(p.beat), end_us: at(endBeat), label: p.label, color: phraseColor(p.label) };
  });
}
