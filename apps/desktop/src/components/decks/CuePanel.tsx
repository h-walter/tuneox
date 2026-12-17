// The sub-information panel (research §1.3): HOT CUE A–P (click a stored pad
// to jump and play, an empty one to store the position) and MEMORY (click to
// jump and pause). Hovering a row shows ✎ (name and colour) and ✕, which
// deletes the cue from the deck and the track. Colours and comments come with
// the engine's cues.

import { useMemo, useState } from "react";
import * as act from "../../decks/actions";
import { formatClock } from "../../decks/render/animator";
import { hotCues, memoryCues } from "../../decks/cues";
import { useDeck, useSettings, useTrackData } from "../../decks/hooks";
import { phraseSpans } from "../../decks/phrases";
import { keyLabel, shiftKey } from "../../model";
import { Artwork } from "../Artwork";
import { HOT_CUE_PALETTE } from "../../decks/colors";
import type { CueTarget } from "../../decks/commands";
import { settings as settingsStore, type CueTab } from "../../decks/settings";
import type { DeckId } from "../../decks/types";
import { BankPanel } from "./BankPanel";
import { CensorPanel } from "./CensorPanel";
import { PadsPanel } from "./PadsPanel";
import { GroovePanel } from "./GroovePanel";

const noFocus = (e: React.MouseEvent) => e.preventDefault();

function DeleteButton({ title, onDelete }: { title: string; onDelete: () => void }) {
  return (
    <button
      type="button"
      tabIndex={-1}
      className="cue-delete"
      title={title}
      aria-label={title}
      onMouseDown={noFocus}
      onPointerDown={(e) => e.stopPropagation()}
      onClick={onDelete}
    >
      ✕
    </button>
  );
}

function EditButton({ title, onEdit, label = "✎" }: { title: string; onEdit: () => void; label?: string }) {
  return (
    <button
      type="button"
      tabIndex={-1}
      className={`cue-delete ${label === "✎" ? "cue-edit-btn" : "cue-convert"}`}
      title={title}
      aria-label={title}
      onMouseDown={noFocus}
      onPointerDown={(e) => e.stopPropagation()}
      onClick={onEdit}
    >
      {label}
    </button>
  );
}

/** Rekordbox's 62 hot cue colours (palette 1–62), without black and white. */
const SWATCHES = HOT_CUE_PALETTE.slice(1, 63);

/** Names a cue and picks its colour; Enter or a swatch saves, Esc closes. */
function CueEditor({ deck, target, comment, onClose }: { deck: DeckId; target: CueTarget; comment: string | null; onClose: () => void }) {
  const [name, setName] = useState(comment ?? "");
  const saveName = () => {
    if (name.trim() !== (comment ?? "")) act.cueComment(deck, target, name);
  };
  return (
    <div className="cue-editor">
      <input
        className="cue-name"
        autoFocus
        value={name}
        placeholder="Name"
        maxLength={64}
        onChange={(e) => setName(e.target.value)}
        onBlur={() => {
          saveName();
          onClose();
        }}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Enter") e.currentTarget.blur();
          if (e.key === "Escape") {
            setName(comment ?? "");
            onClose();
          }
        }}
      />
      <div className="swatches" onMouseDown={noFocus}>
        <button type="button" tabIndex={-1} className="swatch default" title="The pad's default colour" onClick={() => act.cueColor(deck, target, null)} />
        {SWATCHES.map((color, i) => (
          <button key={color} type="button" tabIndex={-1} className="swatch" style={{ background: color }} title={`Colour ${i + 1}`} onClick={() => act.cueColor(deck, target, i + 1)} />
        ))}
      </div>
    </div>
  );
}

/** INFO: the track's artwork and tags, and rekordbox's phrases (click one
 * to jump there). */
function InfoPanel({ deck }: { deck: DeckId }) {
  const { state } = useDeck(deck);
  const data = useTrackData(state.track_id);
  const { keyFormat } = useSettings();
  const track = data?.details?.track.id === state.track_id ? data.details.track : null;
  const spans = useMemo(() => phraseSpans(data?.phrases ?? null, data?.grid ?? null), [data?.phrases, data?.grid]);
  if (state.track_id == null) return <div className="deck-info-panel empty">No track loaded</div>;
  const key = keyLabel(shiftKey(track?.key ?? null, state.key_shift), keyFormat);
  const facts: [string, string | null | undefined][] = [
    ["BPM", state.bpm != null ? state.bpm.toFixed(2) : track?.bpm?.toFixed(2)],
    ["Key", key ? (state.key_shift ? `${key} (${state.key_shift > 0 ? "+" : ""}${state.key_shift})` : key) : null],
    ["Album", track?.album],
    ["Genre", track?.genre],
    ["Label", track?.label],
    ["Year", track?.year != null ? String(track.year) : null],
    ["Mood", data?.phrases?.mood ? data.phrases.mood[0].toUpperCase() + data.phrases.mood.slice(1) : null],
  ];
  return (
    <div className="deck-info-panel">
      <div className="info-top">
        <Artwork trackId={state.track_id} className="info-art" />
        <dl>
          {facts
            .filter(([, v]) => v)
            .map(([k, v]) => (
              <div key={k}>
                <dt>{k}</dt>
                <dd title={v ?? undefined}>{v}</dd>
              </div>
            ))}
        </dl>
      </div>
      {spans.length > 0 ? (
        <ul className="phrase-list">
          {spans.map((p) => (
            <li key={p.start_us} onMouseDown={noFocus} onClick={() => act.seekTo(deck, p.start_us)} title="Jump here">
              <span className="phrase-swatch" style={{ background: p.color }} />
              <span className="phrase-name">{p.label}</span>
              <span className="phrase-time">{formatClock(p.start_us)}</span>
            </li>
          ))}
        </ul>
      ) : (
        <div className="phrase-none">
          No phrases yet.{" "}
          <button
            className="link-inline"
            onClick={() => window.dispatchEvent(new CustomEvent("tuneox-analyze", { detail: [state.track_id] }))}
          >
            Analyze this track
          </button>{" "}
          to find them.
        </div>
      )}
    </div>
  );
}

export function CuePanel({ deck }: { deck: DeckId }) {
  const { state } = useDeck(deck);
  const settings = useSettings();
  const hot = useMemo(() => hotCues(state), [state]);
  const memory = useMemo(() => memoryCues(state), [state]);
  const tab = settings.cueTab[deck - 1];
  const loaded = state.track_id != null;
  const shift = deck === 2 ? "⇧" : "";
  // The cue being named/coloured: "h<slot>" or "m<start_us>".
  const [editing, setEditing] = useState<string | null>(null);
  const tabButton = (id: CueTab, label: string, count: number) => (
    <button type="button" tabIndex={-1} className={tab === id ? "on" : ""} onMouseDown={noFocus} onClick={() => settingsStore.updateDeck("cueTab", deck, id)}>
      {label}
      {loaded && count > 0 && <span className="count">{count}</span>}
    </button>
  );
  return (
    <div className={`cue-panel deck-${deck}`} data-deck={deck}>
      <div className="cue-tabs">
        {tabButton("memory", "MEMORY", memory.length)}
        {tabButton("hot", "HOT CUE", hot.filter(Boolean).length)}
        {tabButton("pads", "PADS", 0)}
        {tabButton("groove", "GROOVE", 0)}
        {tabButton("bank", "BANK", 0)}
        {tabButton("censor", "CENSOR", state.censors?.length ?? 0)}
        {tabButton("info", "INFO", 0)}
        {tab === "hot" && loaded && hot.filter(Boolean).length > 1 && (
          <button
            type="button"
            tabIndex={-1}
            title="Sort hot cues: A, B, C… in track order"
            aria-label="Sort hot cues"
            onMouseDown={noFocus}
            onClick={() => act.convertCues(deck, { sort_hot_cues: true }, "Hot cues sorted")}
          >
            A↓
          </button>
        )}
      </div>
      {tab === "info" ? (
        <InfoPanel deck={deck} />
      ) : tab === "bank" ? (
        <BankPanel deck={deck} />
      ) : tab === "pads" ? (
        <PadsPanel deck={deck} />
      ) : tab === "groove" ? (
        <GroovePanel deck={deck} />
      ) : tab === "censor" ? (
        <CensorPanel deck={deck} />
      ) : tab === "hot" ? (
        <ul className="cue-list hot">
          {hot.map((cue, slot) => {
            const letter = String.fromCharCode(65 + slot);
            if (cue && editing === `h${slot}`) {
              return (
                <li key={slot} className="cue-item editing">
                  <CueEditor deck={deck} target={{ hot_cue: slot }} comment={cue.comment} onClose={() => setEditing(null)} />
                </li>
              );
            }
            return (
              <li key={slot} className="cue-item">
                <button
                  type="button"
                  tabIndex={-1}
                  className={`cue-row${cue ? "" : " empty"}`}
                  disabled={!loaded}
                  title={cue ? `Hot cue ${letter}: jump and play` : `Store hot cue ${letter} here`}
                  onMouseDown={noFocus}
                  onPointerDown={(e) => {
                    if (e.button !== 0) return;
                    e.currentTarget.setPointerCapture(e.pointerId);
                    act.hotCuePress(deck, slot);
                  }}
                  onPointerUp={() => act.hotCueRelease(deck, slot)}
                >
                  <span className="pad" style={cue ? { background: cue.color, borderColor: cue.color } : undefined}>
                    {letter}
                  </span>
                  {cue ? (
                    <>
                      <span className="cue-time">{formatClock(cue.start_us)}</span>
                      <span className="cue-note">{cue.comment ?? (cue.end_us != null ? loopLabel(cue.start_us, cue.end_us, state.original_bpm) : "")}</span>
                    </>
                  ) : (
                    <span className="cue-note faint">—</span>
                  )}
                </button>
                {cue && (
                  <>
                    <EditButton title={`Name or colour hot cue ${letter}`} onEdit={() => setEditing(`h${slot}`)} />
                    <EditButton
                      label="⇄"
                      title={`Make hot cue ${letter} a memory cue`}
                      onEdit={() => act.convertCues(deck, { hot_cues: [slot] }, `Hot cue ${letter} made a memory cue`)}
                    />
                    <DeleteButton
                      title={`Delete hot cue ${letter}${slot < 3 ? ` (${shift}⌘${slot + 1})` : ""}`}
                      onDelete={() => act.hotCueDelete(deck, slot)}
                    />
                  </>
                )}
              </li>
            );
          })}
        </ul>
      ) : (
        <ul className="cue-list memory">
          {memory.length === 0 && <li className="cue-empty">{loaded ? `No memory cues. MEMORY (${shift}M) saves one.` : ""}</li>}
          {memory.map((cue) =>
            editing === `m${cue.start_us}` ? (
              <li key={cue.id} className="cue-item editing">
                <CueEditor deck={deck} target={{ start_us: cue.start_us }} comment={cue.comment} onClose={() => setEditing(null)} />
              </li>
            ) : (
            <li key={cue.id} className="cue-item">
              <button
                type="button"
                tabIndex={-1}
                className="cue-row"
                title="Jump here and pause"
                onMouseDown={noFocus}
                onClick={() => act.memoryCue(deck, cue.id)}
              >
                <span className="mem-marker" style={{ borderTopColor: cue.color }} />
                <span className="cue-time">{formatClock(cue.start_us)}</span>
                <span className="cue-note">{cue.comment ?? (cue.end_us != null ? loopLabel(cue.start_us, cue.end_us, state.original_bpm) : "")}</span>
              </button>
              {cue.end_us != null && (
                <button
                  type="button"
                  tabIndex={-1}
                  className={`active-loop${cue.active_loop ? " on" : ""}`}
                  title={cue.active_loop ? "Active loop: engages when playback reaches it (click to turn off)" : "Make this an active loop: it engages when playback reaches it"}
                  aria-label="Active loop"
                  aria-pressed={!!cue.active_loop}
                  onMouseDown={noFocus}
                  onPointerDown={(e) => e.stopPropagation()}
                  onClick={() => act.activeLoop(deck, cue.start_us, !cue.active_loop)}
                >
                  ⟳
                </button>
              )}
              <EditButton title={`Name or colour this memory ${cue.end_us != null ? "loop" : "cue"}`} onEdit={() => setEditing(`m${cue.start_us}`)} />
              <EditButton
                label="⇄"
                title="Make this a hot cue (the first free pad)"
                onEdit={() => act.convertCues(deck, { memory_cues: [cue.start_us] }, "Memory cue made a hot cue")}
              />
              <DeleteButton title={`Delete this memory ${cue.end_us != null ? "loop" : "cue"}`} onDelete={() => act.memoryCueDelete(deck, cue.id)} />
            </li>
            ),
          )}
        </ul>
      )}
    </div>
  );
}

function loopLabel(start: number, end: number, bpm: number | null): string {
  const seconds = (end - start) / 1e6;
  if (bpm) {
    const beats = Math.round(((seconds * bpm) / 60) * 100) / 100;
    return `Loop ${beats} beats`;
  }
  return `Loop ${seconds.toFixed(2)} s`;
}
