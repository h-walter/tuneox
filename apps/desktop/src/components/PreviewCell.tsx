// The track table's Preview column (rekordbox's browser preview player,
// research §1.5): a play/stop button and the track's overview thumbnail.
// Clicking the thumbnail previews from that spot (pausing any playing deck);
// a playhead moves across the previewing row. Only rows on screen exist
// (the table is virtualized), so only they fetch thumbnails.

import { memo, useCallback, useEffect, useLayoutEffect, useRef, useSyncExternalStore } from "react";
import { useSettings } from "../decks/hooks";
import { attachPlayhead, preview, previewPlay, previewToggle } from "../decks/preview";
import { snapToMark, type PreviewMark } from "../decks/cues";
import { thumbnailData, thumbnailImage, thumbnailMarks, watchThumbnail } from "../decks/thumbnails";
import type { WaveformStyle } from "../decks/types";

const NO_MARKS: PreviewMark[] = [];
const stop = (e: React.SyntheticEvent) => e.stopPropagation();

function useThumbnail(trackId: number, style: WaveformStyle) {
  const subscribe = useCallback((onChange: () => void) => watchThumbnail(trackId, style, onChange), [trackId, style]);
  return [
    useSyncExternalStore(subscribe, () => thumbnailData(trackId, style)),
    useSyncExternalStore(subscribe, () => thumbnailMarks(trackId)),
  ] as const;
}

export const PreviewCell = memo(function PreviewCell({ trackId, durationSecs }: { trackId: number; durationSecs: number | null }) {
  const { style, previewCues } = useSettings();
  const view = useSyncExternalStore(preview.subscribe, () => preview.view);
  const [thumb, allMarks] = useThumbnail(trackId, style);
  const marks = (previewCues && allMarks) || NO_MARKS;
  const canvas = useRef<HTMLCanvasElement>(null);
  const playhead = useRef<HTMLDivElement>(null);
  const active = view.trackId === trackId;
  const playing = active && view.playing;

  useLayoutEffect(() => {
    const element = canvas.current;
    if (!element) return;
    const dpr = window.devicePixelRatio || 1;
    const rect = element.getBoundingClientRect();
    const width = Math.max(1, Math.round(rect.width * dpr));
    const height = Math.max(1, Math.round(rect.height * dpr));
    if (element.width !== width) element.width = width;
    if (element.height !== height) element.height = height;
    const ctx = element.getContext("2d");
    if (!ctx) return;
    if (!thumb) return ctx.clearRect(0, 0, width, height);
    ctx.putImageData(thumbnailImage(trackId, thumb, width, height), 0, 0);
    // rekordbox's [Display Cue Markers on Preview]: hot cues as triangles along
    // the top, memory cues along the bottom.
    const duration = durationUs();
    if (duration <= 0) return;
    const size = 4 * dpr;
    for (const m of marks) {
      const x = Math.round((m.start_us / duration) * width);
      const y = m.hot ? 0 : height;
      ctx.fillStyle = m.color;
      ctx.beginPath();
      ctx.moveTo(x - size, y);
      ctx.lineTo(x + size, y);
      ctx.lineTo(x, m.hot ? y + size : y - size);
      ctx.fill();
    }
  }, [thumb, trackId, marks, durationSecs]);

  useEffect(() => {
    if (!active || !playhead.current) return;
    return attachPlayhead(trackId, playhead.current);
  }, [active, trackId]);

  const durationUs = () => {
    const s = preview.state;
    return s.track_id === trackId && s.duration_us > 0 ? s.duration_us : (durationSecs ?? 0) * 1e6;
  };

  return (
    <div className="preview-cell" onDoubleClick={stop} onContextMenu={stop}>
      <button
        type="button"
        tabIndex={-1}
        className={`preview-btn${playing ? " on" : ""}`}
        title={playing ? "Stop the preview" : "Preview this track (pauses the decks)"}
        aria-label={playing ? "Stop preview" : "Preview"}
        onMouseDown={stop}
        onClick={() => previewToggle(trackId, durationUs())}
      >
        {playing ? (
          <svg viewBox="0 0 10 10" width="8" height="8" aria-hidden>
            <rect x="1" y="1" width="8" height="8" />
          </svg>
        ) : (
          <svg viewBox="0 0 10 10" width="8" height="8" aria-hidden>
            <path d="M2 1 L9 5 L2 9 Z" />
          </svg>
        )}
      </button>
      <div
        className={`preview-thumb${thumb === null ? " none" : ""}`}
        title={thumb === null ? "No waveform yet: right-click the track and choose Analyze" : "Click to preview from here"}
        onClick={(e) => {
          const rect = e.currentTarget.getBoundingClientRect();
          const fraction = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
          const duration = durationUs();
          previewPlay(trackId, snapToMark(fraction * duration, duration, rect.width, marks), duration);
        }}
      >
        <canvas ref={canvas} />
        {active && <div ref={playhead} className={`preview-playhead${playing ? " playing" : ""}`} />}
      </div>
    </div>
  );
});
