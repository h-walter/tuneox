// rekordbox's DUAL PLAYER (research/rekordbox-decks.md §1.2): deck A on top,
// deck B below, their enlarged waveforms stacked in the middle facing each
// other. Columns: operation | mixer | (TuneOx mixer extras) | decks | cue lists.
// The 4-deck layout puts C above A and D below B (lanes C, A, B, D), with
// C and D's controls beside A and B's.

import { memo, useEffect, useRef, useSyncExternalStore } from "react";
import { dragStore } from "../../decks/drag";
import { useSettings } from "../../decks/hooks";
import { animator } from "../../decks/render/animator";
import { Splitter } from "../Splitter";
import { CuePanel } from "./CuePanel";
import { DeckHeader } from "./DeckHeader";
import { DetailWaveforms } from "./DetailWaveforms";
import { ChannelStrip, Crossfader, MixerExtras } from "./MixerPanel";
import { DualControl, FourDecks, OperationPanel } from "./OperationPanel";
import type { DeckId } from "../../decks/types";
import { AutomixStrip, SamplerPanel } from "./SamplerPanel";

export const DualPlayer = memo(function DualPlayer() {
  const settings = useSettings();
  const dropTarget = useSyncExternalStore(dragStore.subscribe, dragStore.get);
  const dropClass = dropTarget === null ? "" : ` dragging drop-${dropTarget}`;
  const four = settings.fourDecks;
  // Top and bottom halves: [outer, inner] in 4-deck mode.
  const top: DeckId[] = four ? [3, 1] : [1];
  const bottom: DeckId[] = four ? [2, 4] : [2];
  const pair = (decks: DeckId[], Part: (p: { deck: DeckId }) => React.ReactNode) =>
    four ? (
      <div className="deck-pair">
        {decks.map((d) => (
          <Part key={d} deck={d} />
        ))}
      </div>
    ) : (
      <Part deck={decks[0]} />
    );
  return (
    <section className={`dual${four ? " four" : ""}${dropClass}`} aria-label={four ? "4-deck player" : "Dual player"}>
      <div className="col op-col">
        {pair(top, OperationPanel)}
        <div className="op-toggles">
          <DualControl />
          <FourDecks />
        </div>
        {pair(bottom, OperationPanel)}
      </div>
      <div className="col mix-col">
        {pair(top, ChannelStrip)}
        <Crossfader />
        {pair(bottom, ChannelStrip)}
      </div>
      {settings.mixerOpen && (
        <div className="mixer-cols">
          <div className="col extras-col">
            <MixerExtras />
          </div>
          <div className="col sampler-col">
            <AutomixStrip />
            <SamplerPanel />
          </div>
        </div>
      )}
      <div className="col deck-col">
        {top.map((d) => (
          <DeckHeader key={d} deck={d} />
        ))}
        <DetailWaveforms />
        {bottom.map((d) => (
          <DeckHeader key={d} deck={d} />
        ))}
      </div>
      <Splitter name="cue-w" axis="x" resizes="after" min={160} max={420} />
      <div className="col sub-col">
        {[...top, ...bottom].map((d) => (
          <CuePanel key={d} deck={d} />
        ))}
      </div>
      {settings.hud && <PerfHud />}
    </section>
  );
});

function PerfHud() {
  const element = useRef<HTMLDivElement>(null);
  useEffect(() => animator.attachHud(element.current!), []);
  return <div ref={element} className="perf-hud" title="⌥⇧P hides this" />;
}
