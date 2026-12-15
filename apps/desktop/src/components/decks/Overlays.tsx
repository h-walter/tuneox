// App-level overlays: toasts, right-click menus and prompts.

import { useEffect, useState } from "react";
import { useToasts } from "../../decks/hooks";
import { dismissToast } from "../../decks/toast";

export function Toasts() {
  const toasts = useToasts();
  return (
    <div className="toasts" aria-live="polite">
      {toasts.map((t) => (
        <div key={t.id} className="toast" onClick={() => dismissToast(t.id)}>
          {t.message}
          {t.action && (
            <button className="toast-action" onClick={t.action.run}>
              {t.action.label}
            </button>
          )}
        </div>
      ))}
    </div>
  );
}

export interface MenuItem {
  label: string;
  onSelect: () => void;
  danger?: boolean;
  /** Keep the menu open after selecting (e.g. a "click again to confirm"). */
  keepOpen?: boolean;
  /** Shown greyed out, not clickable (e.g. a folder heading in a list of playlists). */
  disabled?: boolean;
  /** Indent levels, for a tree. */
  indent?: number;
  /** Opens to the side on hover instead of running `onSelect`. */
  submenu?: MenuItem[];
}

/**
 * Puts a submenu beside its row, inside the window: fixed, so a scrolling
 * parent menu doesn't clip it; moved up when it would run off the bottom,
 * and to the left when there's no room on the right. Long ones scroll.
 */
function placeSubmenu(row: HTMLElement) {
  const sub = row.querySelector<HTMLElement>(":scope > .submenu");
  if (!sub) return;
  const r = row.getBoundingClientRect();
  sub.style.maxHeight = `${window.innerHeight - 16}px`;
  const { width, height } = sub.getBoundingClientRect();
  sub.style.top = `${Math.max(8, Math.min(r.top - 5, window.innerHeight - 8 - height))}px`;
  sub.style.left = `${r.right + width > window.innerWidth - 8 ? r.left - width : r.right}px`;
}

function MenuButtons({ items, onClose }: { items: MenuItem[]; onClose: () => void }) {
  return items.map((item, i) =>
    item.submenu ? (
      <div
        key={`${i}:${item.label}`}
        className="has-submenu"
        role="menuitem"
        aria-haspopup="menu"
        onMouseEnter={(e) => placeSubmenu(e.currentTarget)}
        onMouseDown={(e) => e.stopPropagation()}
      >
        <span>{item.label}</span>
        <span aria-hidden>▸</span>
        <div className="context-menu submenu" role="menu">
          {item.submenu.length === 0 ? (
            <button type="button" disabled>
              No playlists
            </button>
          ) : (
            <MenuButtons items={item.submenu} onClose={onClose} />
          )}
        </div>
      </div>
    ) : (
      <button
        key={`${i}:${item.label}`}
        type="button"
        role="menuitem"
        className={item.danger ? "danger" : undefined}
        disabled={item.disabled}
        style={item.indent ? { paddingLeft: 12 + item.indent * 12 } : undefined}
        onMouseDown={(e) => e.stopPropagation()}
        onClick={() => {
          item.onSelect();
          if (!item.keepOpen) onClose();
        }}
      >
        {item.label}
      </button>
    ),
  );
}

/** A right-click menu at (x, y). Any click elsewhere, Escape or scrolling closes it. */
export function ContextMenu({ x, y, items, onClose }: { x: number; y: number; items: MenuItem[]; onClose: () => void }) {
  useEffect(() => {
    const close = () => onClose();
    // Scrolling inside the menu scrolls it; anywhere else closes it.
    const onWheel = (e: WheelEvent) => !(e.target as Element | null)?.closest?.(".context-menu") && onClose();
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("mousedown", close);
    window.addEventListener("blur", close);
    window.addEventListener("resize", close);
    window.addEventListener("keydown", onKey);
    window.addEventListener("wheel", onWheel, { passive: true });
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("blur", close);
      window.removeEventListener("resize", close);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("wheel", onWheel);
    };
  }, [onClose]);
  const left = Math.min(x, window.innerWidth - 200);
  const top = Math.max(8, Math.min(y, window.innerHeight - 30 * items.length - 10));
  return (
    <div
      className="context-menu"
      role="menu"
      style={{ left, top }}
      onContextMenu={(e) => e.preventDefault()}
    >
      <MenuButtons items={items} onClose={onClose} />
    </div>
  );
}

/** A small modal asking to confirm, or for a name when `initial` is given. */
export function Dialog({
  title,
  message,
  initial,
  confirmLabel,
  danger,
  altLabel,
  onAlt,
  onSubmit,
  onCancel,
}: {
  title: string;
  message?: string;
  initial?: string;
  confirmLabel: string;
  danger?: boolean;
  /** A third choice, between Cancel and the confirm button. */
  altLabel?: string;
  onAlt?: () => void;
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
          {altLabel && (
            <button type="button" onClick={onAlt}>
              {altLabel}
            </button>
          )}
          <button type="submit" className={danger ? "danger" : "primary"} autoFocus={initial === undefined}>
            {confirmLabel}
          </button>
        </div>
      </form>
    </div>
  );
}

interface NameAsk {
  title: string;
  initial: string;
  confirmLabel: string;
  message?: string;
}

let showAsk: (ask: NameAsk & { done: (name: string | null) => void }) => void = () => {};

/** Asks for a name in a dialog; null if cancelled. Use this, not
 *  `window.prompt`, which does nothing in the Mac app's web view. */
export function askName(ask: NameAsk): Promise<string | null> {
  return new Promise((done) => showAsk({ ...ask, done }));
}

/** Where `askName` shows its dialog. Mount once, at the top of the app. */
export function NamePrompt() {
  const [ask, setAsk] = useState<Parameters<typeof showAsk>[0] | null>(null);
  useEffect(() => {
    showAsk = setAsk;
  }, []);
  if (!ask) return null;
  const finish = (name: string | null) => {
    setAsk(null);
    ask.done(name);
  };
  const { done: _, ...props } = ask;
  return <Dialog {...props} onSubmit={finish} onCancel={() => finish(null)} />;
}
