// The two enlarged waveforms, stacked and facing each other, with zoom
// controls on the left edge (also scroll, two-finger swipe or pinch over the lanes). Click a lane to move that deck's playhead there;
// drag to move it like a record (deck_scrub: the audio follows the drag, and
// a playing deck plays on when let go). A drag also ends if the canvas never
// sees the pointer-up: a pointer-up anywhere in the window, lost pointer
// capture, or the window losing focus lets go where the record was.

import { useEffect, useRef } from "react";
import * as act from "../../decks/actions";
import { useSettings } from "../../decks/hooks";
import { animator } from "../../decks/render/animator";
import { ZOOM_SPANS } from "../../decks/settings";
import { shownDecks, type DeckId } from "../../decks/types";
import { DeckButton } from "./controls";

interface Drag {
  deck: DeckId;
  startX: number;
  /** Once scrubbing: where the drag took hold, and the deck's position then. */
  originX: number;
  originUs: number;
  targetUs: number;
  moved: boolean;
}

const CLICK_SLOP_PX = 3;
/** Wheel/swipe/pinch delta (px) per zoom step; raise it if trackpad zoom feels twitchy. */
const WHEEL_STEP = 40;

export function DetailWaveforms() {
  const canvas = useRef<HTMLCanvasElement>(null);
  const drag = useRef<Drag | null>(null);
  const settings = useSettings();
  useEffect(() => animator.attachDetail(canvas.current!), []);

  // A vertical wheel / two-finger swipe steps the zoom, as on rekordbox's
  // MIX POINT LINK panel (manual 7.3, p. 225); up zooms in. A pinch arrives
  // as a ctrl+wheel and takes the same path. Mostly-horizontal swipes pass
  // through. Native and non-passive, so neither the page scrolls nor zooms.
  useEffect(() => {
    const el = canvas.current!;
    let acc = 0;
    let last = 0;
    const onWheel = (e: WheelEvent) => {
      if (Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
      e.preventDefault();
      if (e.timeStamp - last > 300) acc = 0; // a new gesture
      last = e.timeStamp;
      acc += e.deltaMode === 0 ? e.deltaY : e.deltaY * 40;
      if (Math.abs(acc) < WHEEL_STEP) return;
      act.zoom(acc < 0 ? 1 : -1);
      acc = 0;
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  /** Lets go of a drag (a click that never moved does nothing). */
  const release = () => {
    const d = drag.current;
    drag.current = null;
    if (d?.moved) act.scrubEnd(d.deck, d.targetUs);
  };

  useEffect(() => {
    // Bubble phase: the canvas's own pointer-up runs first when it gets one.
    window.addEventListener("pointerup", release);
    window.addEventListener("blur", release);
    return () => {
      window.removeEventListener("pointerup", release);
      window.removeEventListener("blur", release);
      release();
    };
  }, []);

  const deckAt = (e: React.PointerEvent<HTMLCanvasElement>): DeckId => {
    const rect = e.currentTarget.getBoundingClientRect();
    const view = animator.detailView;
    const shown = shownDecks(settings.fourDecks);
    return view ? shown[view.laneAtY((e.clientY - rect.top) * view.dpr)] : shown[0];
  };

  /** Track µs per CSS pixel on a deck's lane. */
  const usPerPixel = (deck: DeckId) => {
    const view = animator.detailView;
    if (!view) return 0;
    return view.dpr / view.pxPerUs(ZOOM_SPANS[settings.zoom], act.deckState(deck));
  };

  return (
    <div className="detail-area">
      <div className="zoom-controls">
        <DeckButton className="zoom" title="Zoom in (=)" disabled={settings.zoom === 0} onClick={() => act.zoom(1)}>
          +
        </DeckButton>
        <DeckButton className="zoom rst" title={`Reset zoom (⇧=) · ${ZOOM_SPANS[settings.zoom]} s visible`} onClick={() => act.zoom(0)}>
          RST
        </DeckButton>
        <DeckButton className="zoom" title="Zoom out (−)" disabled={settings.zoom === ZOOM_SPANS.length - 1} onClick={() => act.zoom(-1)}>
          −
        </DeckButton>
        <span className="zoom-span">{ZOOM_SPANS[settings.zoom]}s</span>
      </div>
      <canvas
        ref={canvas}
        className="detail"
        data-deck="split"
        onPointerDown={(e) => {
          if (e.button !== 0) return;
          release();
          const deck = deckAt(e);
          if (act.deckState(deck).track_id == null) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          drag.current = { deck, startX: e.clientX, originX: 0, originUs: 0, targetUs: 0, moved: false };
        }}
        onPointerMove={(e) => {
          const d = drag.current;
          if (!d) return;
          if (!d.moved) {
            if (Math.abs(e.clientX - d.startX) < CLICK_SLOP_PX) return;
            // The hand goes on the record here.
            d.moved = true;
            d.originX = e.clientX;
            d.originUs = act.scrubStart(d.deck);
            d.targetUs = d.originUs;
            return;
          }
          // Dragging right pulls the track back, as the waveform moves right.
          const target = d.originUs - (e.clientX - d.originX) * usPerPixel(d.deck);
          if (target !== d.targetUs) {
            d.targetUs = target;
            act.scrubMove(d.deck, target);
          }
        }}
        onPointerUp={(e) => {
          const d = drag.current;
          drag.current = null;
          if (!d) return;
          if (d.moved) {
            act.scrubEnd(d.deck, d.targetUs);
            return;
          }
          // A click moves the playhead to the clicked spot.
          const rect = e.currentTarget.getBoundingClientRect();
          const offset = e.clientX - (rect.left + rect.width / 2);
          act.seekTo(d.deck, act.currentPosition(d.deck) + offset * usPerPixel(d.deck));
        }}
        onPointerCancel={release}
        onLostPointerCapture={release}
      />
    </div>
  );
}
