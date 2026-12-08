// App-level overlays for the decks: toasts and the track context menu.

import { useEffect } from "react";
import { loadTrack } from "../../decks/actions";
import { useToasts } from "../../decks/hooks";
import { dismissToast } from "../../decks/toast";

export function Toasts() {
  const toasts = useToasts();
  return (
    <div className="toasts" aria-live="polite">
      {toasts.map((t) => (
        <div key={t.id} className="toast" onClick={() => dismissToast(t.id)}>
          {t.message}
        </div>
      ))}
    </div>
  );
}

export interface MenuRequest {
  trackId: number;
  x: number;
  y: number;
}

export interface MenuItem {
  label: string;
  onSelect: () => void;
  danger?: boolean;
  /** Keep the menu open after selecting (e.g. a "click again to confirm"). */
  keepOpen?: boolean;
}

/** A right-click menu at (x, y). Any click elsewhere, Escape or scrolling closes it. */
export function ContextMenu({ x, y, items, onClose }: { x: number; y: number; items: MenuItem[]; onClose: () => void }) {
  useEffect(() => {
    const close = () => onClose();
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("mousedown", close);
    window.addEventListener("blur", close);
    window.addEventListener("resize", close);
    window.addEventListener("keydown", onKey);
    window.addEventListener("wheel", close, { passive: true });
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("blur", close);
      window.removeEventListener("resize", close);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("wheel", close);
    };
  }, [onClose]);
  const left = Math.min(x, window.innerWidth - 200);
  const top = Math.min(y, window.innerHeight - 30 * items.length - 10);
  return (
    <div className="context-menu" role="menu" style={{ left, top }} onContextMenu={(e) => e.preventDefault()}>
      {items.map((item) => (
        <button
          key={item.label}
          type="button"
          role="menuitem"
          className={item.danger ? "danger" : undefined}
          onMouseDown={(e) => e.stopPropagation()}
          onClick={() => {
            item.onSelect();
            if (!item.keepOpen) onClose();
          }}
        >
          {item.label}
        </button>
      ))}
    </div>
  );
}

export function TrackMenu({ request, onClose }: { request: MenuRequest; onClose: () => void }) {
  return (
    <ContextMenu
      x={request.x}
      y={request.y}
      onClose={onClose}
      items={[
        { label: "Load to Deck A", onSelect: () => loadTrack(1, request.trackId) },
        { label: "Load to Deck B", onSelect: () => loadTrack(2, request.trackId) },
      ]}
    />
  );
}

/** A small modal asking to confirm, or for a name when `initial` is given. */
export function Dialog({
  title,
  message,
  initial,
  confirmLabel,
  danger,
  onSubmit,
  onCancel,
}: {
  title: string;
  message?: string;
  initial?: string;
  confirmLabel: string;
  danger?: boolean;
  onSubmit: (value: string) => void;
  onCancel: () => void;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onCancel();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);
  return (
    <div className="dialog-backdrop" onMouseDown={onCancel}>
      <form
        className="dialog"
        role="dialog"
        aria-label={title}
        onMouseDown={(e) => e.stopPropagation()}
        onSubmit={(e) => {
          e.preventDefault();
          const value = String(new FormData(e.currentTarget).get("value") ?? "").trim();
          if (initial !== undefined && !value) return;
          onSubmit(value);
        }}
      >
        <h2>{title}</h2>
        {message && <p>{message}</p>}
        {initial !== undefined && (
          <input name="value" defaultValue={initial} autoFocus onFocus={(e) => e.target.select()} />
        )}
        <div className="dialog-buttons">
          <button type="button" onClick={onCancel}>
            Cancel
          </button>
          <button type="submit" className={danger ? "danger" : "primary"} autoFocus={initial === undefined}>
            {confirmLabel}
          </button>
        </div>
      </form>
    </div>
  );
}
