import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  COLUMNS,
  DEFAULT_LAYOUT,
  TRACK_COLORS,
  fitColumns,
  moveColumn,
  type ColumnLayout,
  formatDuration,
  type Column,
  type ColumnId,
  clickSelection,
  itemKey,
  type Issue,
  type Item,
  type Sort,
  type TrackRow,
  keyLabel,
} from "../model";
import { Artwork } from "./Artwork";
import { PreviewCell } from "./PreviewCell";
import { previewPlay, previewSkip, previewStopTrack } from "../decks/preview";
import { ContextMenu } from "./decks/Overlays";
import { settings } from "../decks/settings";
import { useSettings } from "../decks/hooks";

const LAYOUT_KEY = "tuneox.columns";

/**
 * Each kind of view (collection, playlists, history, My Tags, a stick…)
 * keeps its own columns, as rekordbox does; one never set starts from the
 * layout every view shared before.
 */
export function layoutKey(view: string): string {
  return `${LAYOUT_KEY}.${view.split(":")[0]}`;
}

function savedLayout(key: string): ColumnLayout {
  try {
    return {
      ...DEFAULT_LAYOUT,
      ...JSON.parse(localStorage.getItem(key) ?? localStorage.getItem(LAYOUT_KEY) ?? "{}"),
    };
  } catch {
    return DEFAULT_LAYOUT;
  }
}

const ROW_HEIGHT = 26;

interface Props {
  items: Item[];
  /** The focused row's track: shown in the detail panel, moved by the arrow keys. */
  selectedId: number | null;
  /** Every selected row, by `itemKey`. */
  selectedKeys: ReadonlySet<string>;
  onSelect: (id: number, keys: Set<string>) => void;
  sort: Sort | null;
  onSort: (column: ColumnId) => void;
  /**
   * The view and search text the items are filtered by. When it changes
   * the list starts from the top, or keeps the selected row in sight if a
   * search the user typed still matches it.
   */
  filter: { view: string; query: string };
  /** Mouse down on a row: may become a drag of the selected rows (in view order). */
  onRowMouseDown?: (items: Item[], event: MouseEvent) => void;
  /** What dropping tracks on a row does: reorder the open playlist, or say why it can't now. */
  dropRows?: "row" | "row-sorted";
  /** Shown in place of the rows when there are none. */
  empty?: string;
  /** A star was clicked: 0–5. */
  onRate?: (id: number, rating: number) => void;
  onRowDoubleClick?: (id: number) => void;
  onRowContextMenu?: (id: number, x: number, y: number) => void;
  /** What's wrong with a track: shown as a warning icon with a tooltip. */
  issues?: (row: TrackRow) => { active: Issue[]; dismissed: Issue[] };
  /** The warning icon was clicked: dismiss its warnings, or bring them back. */
  onToggleIssues?: (row: TrackRow) => void;
}

export function TrackTable({
  items,
  selectedId,
  selectedKeys,
  onSelect,
  sort,
  onSort,
  filter,
  onRowMouseDown,
  dropRows,
  empty,
  onRate,
  onRowDoubleClick,
  onRowContextMenu,
  issues,
  onToggleIssues,
}: Props) {
  const { keyFormat, previewCues } = useSettings();
  const [tip, setTip] = useState<{
    x: number;
    y: number;
    active: Issue[];
    dismissed: Issue[];
  } | null>(null);
  const tableRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  /** The selection just moved by keyboard: bring it into view. */
  const keyboardMove = useRef(false);
  const lastFilter = useRef(filter);

  useLayoutEffect(() => {
    const element = tableRef.current;
    if (!element) return;
    const observer = new ResizeObserver(([entry]) =>
      setWidth(entry.contentRect.width),
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const key = layoutKey(filter.view);
  const [layout, setLayoutState] = useState(() => savedLayout(key));
  useEffect(() => setLayoutState(savedLayout(key)), [key]);
  const setLayout = (next: ColumnLayout) => {
    setLayoutState(next);
    localStorage.setItem(key, JSON.stringify(next));
  };
  const [headMenu, setHeadMenu] = useState<{ x: number; y: number } | null>(
    null,
  );
  /** A header drag just ended: don't take its click as a sort. */
  const dragged = useRef(false);
  const columns = useMemo(() => fitColumns(width, layout), [width, layout]);

  /** Drag a header sideways to move its column, or its right edge to resize it. */
  const onHeadMouseDown = (
    e: React.MouseEvent,
    id: ColumnId,
    resize: boolean,
  ) => {
    if (e.button !== 0) return;
    const startX = e.clientX;
    const startWidth = (
      e.currentTarget.closest("[data-col]") as HTMLElement
    ).getBoundingClientRect().width;
    const current = layout;
    let moved = false;
    const onMove = (m: MouseEvent) => {
      if (Math.abs(m.clientX - startX) > 4) moved = true;
      if (resize && moved) {
        const min = COLUMNS.find((c) => c.id === id)!.min;
        setLayoutState({
          ...current,
          widths: {
            ...current.widths,
            [id]: Math.max(min, Math.round(startWidth + m.clientX - startX)),
          },
        });
      }
    };
    const onUp = (u: MouseEvent) => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      if (!moved) return;
      dragged.current = true;
      setTimeout(() => (dragged.current = false));
      if (resize) {
        setLayoutState(
          (l) => (localStorage.setItem(key, JSON.stringify(l)), l),
        );
        return;
      }
      const target = (
        document.elementFromPoint(u.clientX, u.clientY) as HTMLElement | null
      )?.closest("[data-col]") as HTMLElement | null;
      if (!target || target.dataset.col === id) return;
      const box = target.getBoundingClientRect();
      const order = current.order.filter((c) => c !== id);
      const over = target.dataset.col as ColumnId;
      const before =
        u.clientX < box.left + box.width / 2
          ? over
          : (order[order.indexOf(over) + 1] ?? null);
      setLayout({ ...current, order: moveColumn(current.order, id, before) });
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const headMenuItems = () => [
    ...COLUMNS.filter((c) => c.id !== "title").map((c) => {
      const shown = !layout.hidden.includes(c.id);
      return {
        label: `${shown ? "✓" : "\u2003"} ${c.label || "Artwork"}`,
        keepOpen: true,
        onSelect: () =>
          setLayout({
            ...layout,
            hidden: shown
              ? [...layout.hidden, c.id]
              : layout.hidden.filter((h) => h !== c.id),
          }),
      };
    }),
    {
      label: keyFormat === "camelot" ? "Show keys as Am, C#…" : "Show keys as 8A, 3B…",
      onSelect: () => settings.update({ keyFormat: keyFormat === "camelot" ? "classic" : "camelot" }),
    },
    {
      label: previewCues ? "Hide cue markers on preview" : "Show cue markers on preview",
      onSelect: () => settings.update({ previewCues: !previewCues }),
    },
    { label: "Reset columns", onSelect: () => setLayout(DEFAULT_LAYOUT) },
  ];
  const template = `10px 14px ${columns.map((c) => c.width).join(" ")}`;

  const virtualizer = useVirtualizer({
    count: items.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 20,
  });

  const selectedIndex = items.findIndex((item) => item.row.id === selectedId);
  /** Where a Shift-click range starts. */
  const anchor = useRef(-1);
  /** Where the last mousedown was, so a click after a drag doesn't collapse the selection. */
  const downAt = useRef({ x: 0, y: 0 });

  // Scroll only when the user asked for it: a keyboard move brings the
  // selection into view; a new search or view starts at the top, unless a
  // search the user typed still matches the selected row, which then stays
  // in sight. Library reloads, sorting and clicks never scroll, and clearing
  // the search doesn't jump to the selection deep in the collection.
  useEffect(() => {
    const filterChanged =
      filter.view !== lastFilter.current.view ||
      filter.query !== lastFilter.current.query;
    const sameView = filter.view === lastFilter.current.view;
    lastFilter.current = filter;
    const element = scrollRef.current;
    if (keyboardMove.current) {
      keyboardMove.current = false;
      if (selectedIndex >= 0)
        virtualizer.scrollToIndex(selectedIndex, { align: "auto" });
      return;
    }
    if (!filterChanged || !element) return;
    const searching = sameView && filter.query.trim() !== "";
    if (searching && selectedIndex >= 0) {
      const top = selectedIndex * ROW_HEIGHT;
      const visible =
        top >= element.scrollTop &&
        top + ROW_HEIGHT <= element.scrollTop + element.clientHeight;
      if (!visible)
        virtualizer.scrollToIndex(selectedIndex, { align: "center" });
      return;
    }
    element.scrollTop = 0;
  }, [filter, selectedIndex, virtualizer]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (items.length === 0) return;
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "a") {
      e.preventDefault();
      onSelect(selectedId ?? items[0].row.id, new Set(items.map(itemKey)));
      return;
    }
    const steps: Record<string, number> = {
      ArrowDown: 1,
      ArrowUp: -1,
      PageDown: 20,
      PageUp: -20,
    };
    const step = steps[e.key];
    if (!step) return;
    e.preventDefault();
    const from =
      selectedIndex < 0 ? (step > 0 ? -1 : items.length) : selectedIndex;
    const next =
      items[Math.min(items.length - 1, Math.max(0, from + step))].row.id;
    if (next === selectedId) return;
    keyboardMove.current = true;
    anchor.current = items.findIndex((item) => item.row.id === next);
    onSelect(next, new Set([itemKey(items[anchor.current])]));
  };

  const warning = (row: TrackRow) => {
    const found = issues?.(row);
    if (!found || found.active.length + found.dismissed.length === 0)
      return <span />;
    const quiet = found.active.length === 0;
    return (
      <button
        className={`issue-icon${quiet ? " dismissed" : ""}`}
        aria-label={quiet ? "Dismissed warnings" : "Warnings"}
        onMouseDown={(e) => e.stopPropagation()}
        onDoubleClick={(e) => e.stopPropagation()}
        onClick={(e) => {
          e.stopPropagation();
          setTip(null);
          onToggleIssues?.(row);
        }}
        onMouseEnter={(e) => {
          const r = e.currentTarget.getBoundingClientRect();
          setTip({ x: r.right + 6, y: r.top, ...found });
        }}
        onMouseLeave={() => setTip(null)}
      >
        ⚠
      </button>
    );
  };

  return (
    <div className="table" ref={tableRef}>
      {tip && (
        <div className="issue-tip" style={{ left: tip.x, top: tip.y }}>
          {tip.active.map((i) => (
            <div key={i.id}>⚠ {i.text}</div>
          ))}
          {tip.dismissed.length > 0 && (
            <div className="issue-tip-head">Dismissed</div>
          )}
          {tip.dismissed.map((i) => (
            <div key={i.id} className="muted">
              {i.text}
            </div>
          ))}
          <div className="issue-tip-hint">
            {tip.active.length ? "Click to dismiss" : "Click to bring back"}
          </div>
        </div>
      )}
      <div
        className="table-head"
        style={{ gridTemplateColumns: template }}
        title="Right-click to choose columns; drag to move or resize them"
        onContextMenu={(e) => {
          e.preventDefault();
          setHeadMenu({ x: e.clientX, y: e.clientY });
        }}
      >
        <span />
        <span />
        {columns.map((column) => (
          <div key={column.id} className="th-cell" data-col={column.id}>
            {column.sortable === false ? (
              <span
                className="th static"
                onMouseDown={(e) => onHeadMouseDown(e, column.id, false)}
              >
                {column.label}
              </span>
            ) : (
              <button
                className={`th${column.align ? ` align-${column.align}` : ""}${sort?.column === column.id ? " sorted" : ""}`}
                onMouseDown={(e) => onHeadMouseDown(e, column.id, false)}
                onClick={() => dragged.current || onSort(column.id)}
              >
                {column.label}
                {sort?.column === column.id && (
                  <span className="sort-arrow">
                    {sort.descending ? "↓" : "↑"}
                  </span>
                )}
              </button>
            )}
            <span
              className="col-resize"
              onMouseDown={(e) => (
                e.stopPropagation(),
                onHeadMouseDown(e, column.id, true)
              )}
            />
          </div>
        ))}
      </div>
      {headMenu && (
        <ContextMenu
          x={headMenu.x}
          y={headMenu.y}
          items={headMenuItems()}
          onClose={() => setHeadMenu(null)}
        />
      )}
      <div
        className="table-body"
        ref={scrollRef}
        tabIndex={0}
        onKeyDown={onKeyDown}
      >
        {items.length === 0 ? (
          <div className="table-empty">{empty ?? "No tracks match."}</div>
        ) : (
          <div
            style={{ height: virtualizer.getTotalSize(), position: "relative" }}
          >
            {virtualizer.getVirtualItems().map((virtual) => {
              const item = items[virtual.index];
              const { row } = item;
              return (
                <div
                  key={`${row.id}:${item.position}`}
                  className={`tr${selectedKeys.has(itemKey(item)) ? " selected" : ""}${virtual.index % 2 ? " odd" : ""}`}
                  style={{
                    gridTemplateColumns: template,
                    height: ROW_HEIGHT,
                    transform: `translateY(${virtual.start}px)`,
                  }}
                  data-track-drop={dropRows}
                  data-track-id={row.id}
                  data-position={dropRows ? item.position - 1 : undefined}
                  onMouseDown={(e) => {
                    if (e.button !== 0) return;
                    e.preventDefault(); // no text selection on Shift-click
                    e.currentTarget
                      .closest<HTMLElement>(".table-body")
                      ?.focus();
                    const mods = {
                      shift: e.shiftKey,
                      toggle: e.altKey || e.metaKey,
                    };
                    const keys = clickSelection(
                      items.map(itemKey),
                      selectedKeys,
                      anchor.current,
                      virtual.index,
                      mods,
                    );
                    if (!mods.shift) anchor.current = virtual.index;
                    downAt.current = { x: e.clientX, y: e.clientY };
                    onSelect(row.id, keys);
                    if (keys.has(itemKey(item)) && !mods.shift) {
                      onRowMouseDown?.(
                        items.filter((i) => keys.has(itemKey(i))),
                        e.nativeEvent,
                      );
                    }
                  }}
                  onClick={(e) => {
                    // A plain click that didn't drag narrows a group to this row.
                    const moved = Math.hypot(
                      e.clientX - downAt.current.x,
                      e.clientY - downAt.current.y,
                    );
                    if (
                      e.shiftKey ||
                      e.altKey ||
                      e.metaKey ||
                      moved >= 5 ||
                      selectedKeys.size < 2
                    )
                      return;
                    onSelect(row.id, new Set([itemKey(item)]));
                  }}
                  onDoubleClick={() => onRowDoubleClick?.(row.id)}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    if (!selectedKeys.has(itemKey(item))) {
                      anchor.current = virtual.index;
                      onSelect(row.id, new Set([itemKey(item)]));
                    }
                    onRowContextMenu?.(row.id, e.clientX, e.clientY);
                  }}
                >
                  <span
                    className="color-dot"
                    style={{
                      background: row.color
                        ? TRACK_COLORS[row.color]
                        : "transparent",
                    }}
                  />
                  {warning(row)}
                  {columns.map((column) => cell(column, item, onRate))}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}

function cell(column: Column, { row, position }: Item, onRate?: (id: number, rating: number) => void) {
  const align = column.align ? ` align-${column.align}` : "";
  const span = (
    className: string,
    content: React.ReactNode,
    title?: string,
  ) => (
    <span key={column.id} className={`td${align} ${className}`} title={title}>
      {content}
    </span>
  );
  switch (column.id) {
    case "position":
      return span("muted mono", position);
    case "artwork":
      return (
        // rekordbox: hovering the artwork previews from the start, leaving
        // stops, each click skips 30 s.
        <span
          key={column.id}
          className="td"
          onMouseEnter={() => previewPlay(row.id, 0, (row.duration_secs ?? 0) * 1e6)}
          onMouseLeave={() => previewStopTrack(row.id)}
          onClick={() => previewSkip(row.id, (row.duration_secs ?? 0) * 1e6)}
        >
          <Artwork trackId={row.id} className="row-art" />
        </span>
      );
    case "preview":
      return (
        <span key={column.id} className="td preview">
          <PreviewCell trackId={row.id} durationSecs={row.duration_secs} />
        </span>
      );
    case "title":
      return span("strong", row.title, row.title);
    case "artist":
      return span("", row.artist, row.artist ?? undefined);
    case "album":
      return span("muted", row.album, row.album ?? undefined);
    case "genre":
      return span("muted", row.genre, row.genre ?? undefined);
    case "bpm":
      return span("mono", row.bpm?.toFixed(2));
    case "key":
      return span("mono", keyLabel(row.key, settings.get().keyFormat), row.key ?? undefined);
    case "duration":
      return span("mono muted", formatDuration(row.duration_secs));
    case "rating":
      if (!onRate) return span("rating", "★".repeat(row.rating));
      return span(
        "rating",
        [1, 2, 3, 4, 5].map((n) => (
          <button
            key={n}
            className={n <= row.rating ? "on" : ""}
            tabIndex={-1}
            aria-label={`${n} ${n === 1 ? "star" : "stars"}`}
            onMouseDown={(e) => e.stopPropagation()}
            onDoubleClick={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation();
              onRate(row.id, n === row.rating ? 0 : n); // the same star again takes them off
            }}
          >
            ★
          </button>
        )),
      );
    case "added":
      return span("mono muted", row.date_added);
    case "label":
      return span("muted", row.label, row.label ?? undefined);
    case "remixer":
      return span("muted", row.remixer, row.remixer ?? undefined);
    case "composer":
      return span("muted", row.composer, row.composer ?? undefined);
    case "comment":
      return span("muted", row.comment, row.comment ?? undefined);
    case "year":
      return span("mono muted", row.year);
    case "plays":
      return span("mono muted", row.play_count || null);
    case "bitrate":
      return span("mono muted", row.bitrate ? `${row.bitrate}` : null);
    case "format":
      return span("muted", row.file_type?.toUpperCase());
  }
}
