// One deck's track information row, overview and function row
// (research/rekordbox-decks.md §1.3).

import { Artwork } from "../Artwork";
import { TEMPO_RANGES } from "../../decks/settings";
import { useEffect, useRef, useState } from "react";
import * as act from "../../decks/actions";
import { formatBeats } from "../../decks/grid";
import { useDeck, useSettings, useTrackData } from "../../decks/hooks";
import { animator } from "../../decks/render/animator";
import { deckLetter, type DeckId, type DeckState } from "../../decks/types";
import { keyLabel, shiftKey } from "../../model";
import { busyStickFor, useBusy } from "../../busy";
import { DeckButton, HoldButton } from "./controls";
import { commands, type DvsMode } from "../../decks/commands";
import { toastError } from "../../decks/toast";

export function DeckHeader({ deck }: { deck: DeckId }) {
  const { state } = useDeck(deck);
  const [gridMode, setGridMode] = useState(false);
  const toggleGrid = () => setGridMode((on) => !on);
  return (
    <div className={`deck-head deck-${deck}`} data-deck={deck}>
      <InfoRow deck={deck} state={state} />
      <Overview deck={deck} />
      {gridMode ? (
        <GridRow deck={deck} state={state} onDone={toggleGrid} />
      ) : (
        <FunctionRow deck={deck} state={state} onGrid={toggleGrid} />
      )}
    </div>
  );
}

/** Why a track didn't load; a missing file can be located from here. */
function DeckError({ error }: { error: string }) {
  return (
    <span className="deck-error" title={error}>
      {/audio file/.test(error) && (
        <button className="link-inline" onClick={() => window.dispatchEvent(new Event("tuneox-locate"))}>
          Locate…
        </button>
      )}{" "}
      {error}
    </span>
  );
}

function InfoRow({ deck, state }: { deck: DeckId; state: DeckState }) {
  const data = useTrackData(state.track_id);
  const track = data?.details?.track.id === state.track_id ? data.details.track : null;
  const loaded = state.track_id != null;
  const { keyFormat } = useSettings();
  // Loading from a stick that's being written to is slow: say so.
  const slowStick = busyStickFor(useBusy(), track?.path);
  const bpm = state.bpm ?? track?.bpm ?? null;
  const syncTitle =
    state.sync_mode === "bpm"
      ? "BPM sync (tempo only). Turn SYNC off and on to sync beats again."
      : state.sync_mode === "beat"
        ? "Beat sync: tempo and phase follow the master deck"
        : "Sync tempo and beats to the master deck (F1)";
  return (
    <div className="deck-info">
      <span className="deck-badge">{deckLetter(deck)}</span>
      {loaded && <Artwork trackId={state.track_id} className="deck-art" />}
      <div className="deck-title">
        {loaded ? (
          <>
            <div className="title" title={track?.title}>
              {track?.title ?? "Loading…"}
            </div>
            <div className="artist" title={track?.artist ?? undefined}>
              {state.error ? <DeckError error={state.error} /> : (track?.artist ?? "")}
              {state.loading && !state.error && (
                <span className="deck-loading">
                  {slowStick ? `Loading audio… slow while TuneOx writes to ${slowStick}` : "Loading audio…"}
                </span>
              )}
            </div>
          </>
        ) : (
          <>
            <div className="title muted">No track loaded</div>
            <div className="artist faint">{state.error ? <DeckError error={state.error} /> : "Drag a track here, or right-click or double-click one"}</div>
          </>
        )}
      </div>
      <div className="deck-bpm" title={state.original_bpm != null ? `Track ${state.original_bpm.toFixed(2)} BPM` : undefined}>
        <span className="bpm">{loaded && bpm != null ? bpm.toFixed(2) : "--.--"}</span>
        <span className="unit">BPM</span>
        <span
          className={`key${state.key_shift ? " shifted" : ""}`}
          title={state.key_shift ? `${track?.key ?? "?"} shifted ${state.key_shift > 0 ? "+" : ""}${state.key_shift}` : (track?.key ?? undefined)}
        >
          {keyLabel(shiftKey(track?.key ?? null, state.key_shift), keyFormat) ?? ""}
        </span>
      </div>
      <TimeDisplay deck={deck} loaded={loaded} />
      <div className="deck-sync">
        <DeckButton
          className={`sync-btn ${state.sync_mode}`}
          active={state.sync_mode !== "off"}
          disabled={!loaded}
          title={syncTitle}
          onClick={() => act.toggleSync(deck)}
        >
          BEAT SYNC
        </DeckButton>
        <DeckButton className="master-btn" active={state.master} disabled={!loaded} title="Make this deck the sync master" onClick={() => act.setMaster(deck)}>
          MASTER
        </DeckButton>
        <DvsModeButton deck={deck} />
      </div>
    </div>
  );
}

const DVS_LABEL: Record<DvsMode, string> = { internal: "INT", relative: "REL", absolute: "ABS" };
const DVS_NAME: Record<DvsMode, string> = {
  internal: "Internal, the deck plays by itself",
  relative: "Relative, the record sets speed and direction",
  absolute: "Absolute, the record sets speed, direction and position",
};
const DVS_NEXT: Record<DvsMode, DvsMode> = { internal: "relative", relative: "absolute", absolute: "internal" };

/** DVS mode: INT (the deck's own transport), REL or ABS (timecode vinyl/CD). */
function DvsModeButton({ deck }: { deck: DeckId }) {
  const [mode, setMode] = useState<DvsMode>("internal");
  useEffect(() => {
    commands.dvsCalibrate().then((s) => setMode(s.decks.find((d) => d.deck === deck)?.mode ?? "internal"), () => {});
  }, [deck]);
  const next = DVS_NEXT[mode];
  const choose = () =>
    commands.dvsEnable({ deck, mode: next }).then((s) => setMode(s.decks.find((d) => d.deck === deck)?.mode ?? "internal"), toastError);
  return (
    <DeckButton
      className="dvs-btn"
      active={mode !== "internal"}
      title={`Timecode vinyl or CD (DVS): ${DVS_NAME[mode]} · click for ${DVS_NAME[next].split(",")[0]} (inputs and timecode in Audio settings)`}
      onClick={choose}
    >
      {DVS_LABEL[mode]}
    </DeckButton>
  );
}

function TimeDisplay({ deck, loaded }: { deck: DeckId; loaded: boolean }) {
  const big = useRef<HTMLSpanElement>(null);
  const small = useRef<HTMLSpanElement>(null);
  useEffect(() => animator.attachTime(deck, big.current!, small.current!), [deck]);
  return (
    <div className={`deck-time${loaded ? "" : " empty"}`} title="T (⇧T for deck B) switches remaining and elapsed time" onClick={() => act.toggleTimeMode(deck)}>
      <span ref={big} className="time-big" />
      <span ref={small} className="time-small" />
    </div>
  );
}

function Overview({ deck }: { deck: DeckId }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const seeking = useRef(false);
  useEffect(() => animator.attachOverview(deck, canvas.current!), [deck]);
  const seekTo = (e: React.PointerEvent<HTMLCanvasElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const state = act.deckState(deck);
    if (state.track_id == null || state.duration_us <= 0) return;
    const fraction = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
    act.seekTo(deck, fraction * state.duration_us);
  };
  return (
    <canvas
      ref={canvas}
      className="overview"
      title="Click to jump; playback carries on"
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        seeking.current = true;
        seekTo(e);
      }}
      onPointerMove={(e) => seeking.current && seekTo(e)}
      onPointerUp={() => (seeking.current = false)}
      onPointerCancel={() => (seeking.current = false)}
    />
  );
}

/** Loop roll pad sizes, as rekordbox's roll pads. */
const ROLL_BEATS = [0.25, 0.5, 1, 2];
const ROLL_LABELS: Record<number, string> = { 0.25: "¼", 0.5: "½" };

function FunctionRow({ deck, state, onGrid }: { deck: DeckId; state: DeckState; onGrid: () => void }) {
  const settings = useSettings();
  const size = settings.loopBeats[deck - 1];
  const loaded = state.track_id != null;
  const loopActive = state.loop != null;
  const sizeActive = loopActive && state.loop!.beats != null && Math.abs(state.loop!.beats - size) < 1e-6;
  const percent = state.tempo_percent;
  return (
    <div className="deck-func">
      <DeckButton
        className="txt"
        disabled={!loaded || (state.cue_us == null && !state.loop && !state.last_loop)}
        title={`Save the cue point, or the loop, as a memory cue (${deck === 2 ? "⇧" : ""}M)`}
        onClick={() => act.memoryCueSet(deck)}
      >
        MEMORY
      </DeckButton>
      <DeckButton className="txt" disabled={!loaded} title="Edit the beat grid" onClick={onGrid}>
        GRID
      </DeckButton>
      <div className="group">
        <DeckButton className="txt" disabled={!loaded} active={state.loop_in_us != null && !loopActive} title="Loop in (I)" onClick={() => act.loopIn(deck)}>
          IN
        </DeckButton>
        <DeckButton className="txt" disabled={!loaded} title="Loop out (O)" onClick={() => act.loopOut(deck)}>
          OUT
        </DeckButton>
        <DeckButton
          className="txt reloop"
          disabled={!loaded || (!loopActive && !state.last_loop)}
          active={loopActive}
          title="Exit the loop, or reloop (R)"
          onClick={() => act.reloopExit(deck)}
        >
          {loopActive ? "EXIT" : "RELOOP"}
        </DeckButton>
      </div>
      <div className="group autoloop">
        <DeckButton className="arrow" disabled={!loaded} title="Halve the loop size" onClick={() => act.loopSize(deck, "half")}>
          ‹
        </DeckButton>
        <DeckButton className="loop-size" disabled={!loaded} active={sizeActive} title={`${formatBeats(size)}-beat loop (4–9 for 1–32 beats)`} onClick={() => act.autoLoop(deck)}>
          {formatBeats(size)}
        </DeckButton>
        <DeckButton className="arrow" disabled={!loaded} title="Double the loop size" onClick={() => act.loopSize(deck, "double")}>
          ›
        </DeckButton>
      </div>
      <DeckButton className="txt" disabled={!loaded} title="Make the beat at the playhead beat 1 of a bar, moving nothing (1.1 Bars)" onClick={() => act.gridShiftBars(deck)}>
        1.1
      </DeckButton>
      <div className="group">
        <DeckButton className="arrow" disabled={!loaded} title="Shrink the beat interval 0.1 ms (⇧-click: 1 ms); the beat at the playhead stays" onClick={(e) => act.gridStretch(deck, e.shiftKey ? -1 : -0.1)}>
          ⇤
        </DeckButton>
        <DeckButton className="arrow" disabled={!loaded} title="Widen the beat interval 0.1 ms (⇧-click: 1 ms); the beat at the playhead stays" onClick={(e) => act.gridStretch(deck, e.shiftKey ? 1 : 0.1)}>
          ⇥
        </DeckButton>
      </div>
      <div className="group tempo">
        <HoldButton className="arrow" disabled={!loaded} title="Tempo −0.02 % (hold: −0.1 %) (F6)" onPress={() => act.tempoStepPress(deck, -1)} onRelease={() => act.tempoStepRelease(deck)}>
          −
        </HoldButton>
        <BpmField deck={deck} state={state} />
        <HoldButton className="arrow" disabled={!loaded} title="Tempo +0.02 % (hold: +0.1 %) (F7)" onPress={() => act.tempoStepPress(deck, 1)} onRelease={() => act.tempoStepRelease(deck)}>
          +
        </HoldButton>
        <span className={`tempo-pct${percent !== 0 ? " shifted" : ""}`} title={`Tempo range: ±${state.tempo_range} % (click to change)`}>
          {percent > 0 ? "+" : percent < 0 ? "−" : "±"}
          {Math.abs(percent).toFixed(2)}%
          <select
            tabIndex={-1}
            aria-label="Tempo range"
            value={state.tempo_range}
            onChange={(e) => {
              act.setTempoRange(deck, Number(e.target.value));
              e.target.blur();
            }}
          >
            {TEMPO_RANGES.map((range) => (
              <option key={range} value={range}>
                ±{range} %{range === 100 ? " (wide)" : ""}
              </option>
            ))}
          </select>
        </span>
        <DeckButton className="txt mt" active={state.master_tempo} title="Master tempo: tempo changes keep the key" onClick={() => act.toggleMasterTempo(deck)}>
          MT
        </DeckButton>
      </div>
      <div className="group key-shift">
        <DeckButton className="arrow" disabled={!loaded} title="Key shift: a semitone down" onClick={() => act.keyShift(deck, -1)}>
          ♭
        </DeckButton>
        <DeckButton
          className="txt"
          disabled={!loaded}
          active={state.key_shift !== 0}
          title="Key shift in semitones (click to reset)"
          onClick={() => act.keyShift(deck, "reset")}
        >
          {state.key_shift === 0 ? "KEY" : `${state.key_shift > 0 ? "+" : "−"}${Math.abs(state.key_shift)}`}
        </DeckButton>
        <DeckButton className="arrow" disabled={!loaded} title="Key shift: a semitone up" onClick={() => act.keyShift(deck, 1)}>
          ♯
        </DeckButton>
        <DeckButton className="txt" disabled={!loaded} title="Key sync: shift into the other deck's key" onClick={() => act.keySync(deck)}>
          K.SYNC
        </DeckButton>
      </div>
      <div className="group">
        <HoldButton
          className="arrow bend"
          disabled={!loaded}
          active={state.pitch_bend === "back"}
          title="Pitch bend: slow down while held (F4)"
          onPress={() => act.pitchBend(deck, "back", "press")}
          onRelease={() => act.pitchBend(deck, "back", "release")}
        >
          ◀◀
        </HoldButton>
        <HoldButton
          className="arrow bend"
          disabled={!loaded}
          active={state.pitch_bend === "forward"}
          title="Pitch bend: speed up while held (F5)"
          onPress={() => act.pitchBend(deck, "forward", "press")}
          onRelease={() => act.pitchBend(deck, "forward", "release")}
        >
          ▶▶
        </HoldButton>
      </div>
      <DeckButton className="txt" disabled={!loaded} title="Tempo reset (F3)" onClick={() => act.tempoReset(deck)}>
        RST
      </DeckButton>
      <DeckButton
        className="txt q"
        active={state.quantize}
        title={`Quantize (Q): snaps to ${settings.quantizeBeats === 1 ? "the beat" : `1/${1 / settings.quantizeBeats} beat`}`}
        onClick={() => act.toggleQuantize(deck)}
      >
        Q
      </DeckButton>
      <div className="group slip">
        <DeckButton
          className="txt"
          active={state.slip}
          title="SLIP: reverse, scratching, pausing and loops leave the track running underneath; playback picks up there"
          onClick={() => act.slip(deck)}
        >
          SLIP
        </DeckButton>
        <DeckButton className="txt" disabled={!loaded} active={state.reverse} title="REV: play backwards" onClick={() => act.reverse(deck)}>
          REV
        </DeckButton>
        <DeckButton className="txt" disabled={!loaded || !state.playing} active={state.braking} title="Brake to a stop, like a turntable switched off (⌥-click: spin back)" onClick={(e) => act.brake(deck, e.altKey)}>
          BRAKE
        </DeckButton>
      </div>
      <div className="group roll" title="Loop roll: loops while held, then playback picks up where the track would have been">
        {ROLL_BEATS.map((beats) => (
          <HoldButton
            key={beats}
            className="txt"
            disabled={!loaded || state.bpm == null}
            active={state.loop_roll && state.loop?.beats != null && Math.abs(state.loop.beats - beats) < 1e-6}
            title={`Roll ${formatBeats(beats)} beat${beats > 1 ? "s" : ""} while held`}
            onPress={() => act.loopRoll(deck, beats, "press")}
            onRelease={() => act.loopRoll(deck, beats, "release")}
          >
            {ROLL_LABELS[beats] ?? beats}
          </HoldButton>
        ))}
      </div>
    </div>
  );
}

/** Grid edit mode, in place of the function row: nudge the grid, set the
 *  downbeat at the playhead, tap or type the BPM, double or halve it. */
function GridRow({ deck, state, onDone }: { deck: DeckId; state: DeckState; onDone: () => void }) {
  const loaded = state.track_id != null;
  const [tapped, setTapped] = useState<number | null>(null);
  const applyTap = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(applyTap.current), []);
  const tap = () => {
    const bpm = act.tapTempo(deck);
    setTapped(bpm);
    clearTimeout(applyTap.current);
    // Applied once the tapping stops.
    if (bpm != null)
      applyTap.current = setTimeout(() => {
        act.gridSetBpm(deck, bpm);
        setTapped(null);
      }, 1500);
  };
  const shiftTitle = (way: string) => `Move the grid ${way} 1 ms (⇧-click: 10 ms)`;
  return (
    <div className="deck-func grid-edit">
      <DeckButton className="txt" active title="Done editing the grid" onClick={onDone}>
        GRID
      </DeckButton>
      <div className="group">
        <DeckButton className="arrow" disabled={!loaded} title={shiftTitle("earlier")} onClick={(e) => act.gridShift(deck, e.shiftKey ? -10 : -1)}>
          ‹
        </DeckButton>
        <DeckButton className="arrow" disabled={!loaded} title={shiftTitle("later")} onClick={(e) => act.gridShift(deck, e.shiftKey ? 10 : 1)}>
          ›
        </DeckButton>
      </div>
      <DeckButton className="txt" disabled={!loaded} title="Put a downbeat (beat 1 of a bar) at the playhead; pause on the kick first" onClick={() => act.gridSetDownbeat(deck)}>
        SET 1
      </DeckButton>
      <div className="group tempo">
        <DeckButton className="txt" disabled={!loaded} title="Halve the grid BPM" onClick={() => act.gridScale(deck, "half")}>
          ½
        </DeckButton>
        <GridBpmField deck={deck} bpm={state.original_bpm} loaded={loaded} />
        <DeckButton className="txt" disabled={!loaded} title="Double the grid BPM" onClick={() => act.gridScale(deck, "double")}>
          ×2
        </DeckButton>
      </div>
      <DeckButton className="txt tap" disabled={!loaded} active={tapped != null} title="Tap along to the beat (4+ taps); the grid takes the BPM when you stop" onClick={tap}>
        {tapped != null ? tapped.toFixed(2) : "TAP"}
      </DeckButton>
    </div>
  );
}

/** The grid's own BPM in grid edit mode; double-click to type a new one. */
function GridBpmField({ deck, bpm, loaded }: { deck: DeckId; bpm: number | null; loaded: boolean }) {
  const [editing, setEditing] = useState<string | null>(null);
  if (editing !== null) {
    const commit = () => {
      const value = parseFloat(editing.replace(",", "."));
      setEditing(null);
      if (Number.isFinite(value)) act.gridSetBpm(deck, value);
    };
    return (
      <input
        className="bpm-input"
        autoFocus
        value={editing}
        inputMode="decimal"
        onFocus={(e) => e.target.select()}
        onChange={(e) => setEditing(e.target.value)}
        onBlur={() => setEditing(null)}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit();
          if (e.key === "Escape") setEditing(null);
          e.stopPropagation();
        }}
      />
    );
  }
  return (
    <span
      className={`bpm-field${bpm != null ? "" : " empty"}`}
      title="The grid's BPM. Double-click to type a new one."
      onDoubleClick={() => loaded && setEditing(bpm != null ? bpm.toFixed(2) : "")}
    >
      {bpm != null ? bpm.toFixed(2) : "--.--"}
    </span>
  );
}

/** The BPM between − and +; double-click to type one. */
function BpmField({ deck, state }: { deck: DeckId; state: DeckState }) {
  const [editing, setEditing] = useState<string | null>(null);
  const loaded = state.track_id != null && state.bpm != null;
  if (editing !== null) {
    const commit = () => {
      const bpm = parseFloat(editing.replace(",", "."));
      setEditing(null);
      if (Number.isFinite(bpm)) act.setBpm(deck, bpm);
    };
    return (
      <input
        className="bpm-input"
        autoFocus
        value={editing}
        inputMode="decimal"
        onFocus={(e) => e.target.select()}
        onChange={(e) => setEditing(e.target.value)}
        onBlur={() => setEditing(null)}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit();
          if (e.key === "Escape") setEditing(null);
          e.stopPropagation();
        }}
      />
    );
  }
  return (
    <span
      className={`bpm-field${loaded ? "" : " empty"}`}
      title="Double-click to type a BPM"
      onDoubleClick={() => loaded && setEditing(state.bpm!.toFixed(2))}
    >
      {loaded ? state.bpm!.toFixed(2) : "--.--"}
    </span>
  );
}
