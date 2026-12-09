import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  TRACK_COLORS,
  fitColumns,
  formatDuration,
  type Column,
  type ColumnId,
  clickSelection,
  itemKey,
  type Issue,
  type Item,
  type Sort,
  type TrackRow,
} from "../model";
import { Artwork } from "./Artwork";
import { PreviewCell } from "./PreviewCell";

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
  /** Rows accept dropped tracks (reordering the open playlist). */
  dropRows?: boolean;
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
  onRowDoubleClick,
  onRowContextMenu,
  issues,
  onToggleIssues,
}: Props) {
  const [tip, setTip] = useState<{ x: number; y: number; active: Issue[]; dismissed: Issue[] } | null>(null);
  const tableRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  /** The selection just moved by keyboard: bring it into view. */
  const keyboardMove = useRef(false);
  const lastFilter = useRef(filter);

  useLayoutEffect(() => {
    const element = tableRef.current;
    if (!element) return;
    const observer = new ResizeObserver(([entry]) => setWidth(entry.contentRect.width));
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const columns = useMemo(() => fitColumns(width), [width]);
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
    const filterChanged = filter.view !== lastFilter.current.view || filter.query !== lastFilter.current.query;
    const sameView = filter.view === lastFilter.current.view;
    lastFilter.current = filter;
    const element = scrollRef.current;
    if (keyboardMove.current) {
      keyboardMove.current = false;
      if (selectedIndex >= 0) virtualizer.scrollToIndex(selectedIndex, { align: "auto" });
      return;
    }
    if (!filterChanged || !element) return;
    const searching = sameView && filter.query.trim() !== "";
    if (searching && selectedIndex >= 0) {
      const top = selectedIndex * ROW_HEIGHT;
      const visible = top >= element.scrollTop && top + ROW_HEIGHT <= element.scrollTop + element.clientHeight;
      if (!visible) virtualizer.scrollToIndex(selectedIndex, { align: "center" });
      return;
    }
    element.scrollTop = 0;
  }, [filter, selectedIndex, virtualizer]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (items.length === 0) return;
    const steps: Record<string, number> = { ArrowDown: 1, ArrowUp: -1, PageDown: 20, PageUp: -20 };
    const step = steps[e.key];
    if (!step) return;
    e.preventDefault();
    const from = selectedIndex < 0 ? (step > 0 ? -1 : items.length) : selectedIndex;
    const next = items[Math.min(items.length - 1, Math.max(0, from + step))].row.id;
    if (next === selectedId) return;
    keyboardMove.current = true;
    anchor.current = items.findIndex((item) => item.row.id === next);
    onSelect(next, new Set([itemKey(items[anchor.current])]));
  };

  const warning = (row: TrackRow) => {
    const found = issues?.(row);
    if (!found || found.active.length + found.dismissed.length === 0) return <span />;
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
          {tip.dismissed.length > 0 && <div className="issue-tip-head">Dismissed</div>}
          {tip.dismissed.map((i) => (
            <div key={i.id} className="muted">
              {i.text}
            </div>
          ))}
          <div className="issue-tip-hint">{tip.active.length ? "Click to dismiss" : "Click to bring back"}</div>
        </div>
      )}
      <div className="table-head" style={{ gridTemplateColumns: template }}>
        <span />
        <span />
        {columns.map((column) =>
          column.sortable === false ? (
            <span key={column.id} className="th static">
              {column.label}
            </span>
          ) : (
            <button
              key={column.id}
              className={`th${column.align ? ` align-${column.align}` : ""}${sort?.column === column.id ? " sorted" : ""}`}
              onClick={() => onSort(column.id)}
            >
              {column.label}
              {sort?.column === column.id && <span className="sort-arrow">{sort.descending ? "↓" : "↑"}</span>}
            </button>
          ),
        )}
      </div>
      <div className="table-body" ref={scrollRef} tabIndex={0} onKeyDown={onKeyDown}>
        {items.length === 0 ? (
          <div className="table-empty">No tracks match.</div>
        ) : (
          <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
            {virtualizer.getVirtualItems().map((virtual) => {
              const item = items[virtual.index];
              const { row } = item;
              return (
                <div
                  key={`${row.id}:${item.position}`}
                  className={`tr${selectedKeys.has(itemKey(item)) ? " selected" : ""}${virtual.index % 2 ? " odd" : ""}`}
                  style={{ gridTemplateColumns: template, height: ROW_HEIGHT, transform: `translateY(${virtual.start}px)` }}
                  data-track-drop={dropRows ? "row" : undefined}
                  data-position={dropRows ? item.position - 1 : undefined}
                  onMouseDown={(e) => {
                    if (e.button !== 0) return;
                    e.preventDefault(); // no text selection on Shift-click
                    e.currentTarget.closest<HTMLElement>(".table-body")?.focus();
                    const mods = { shift: e.shiftKey, toggle: e.altKey || e.metaKey };
                    const keys = clickSelection(items.map(itemKey), selectedKeys, anchor.current, virtual.index, mods);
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
                    const moved = Math.hypot(e.clientX - downAt.current.x, e.clientY - downAt.current.y);
                    if (e.shiftKey || e.altKey || e.metaKey || moved >= 5 || selectedKeys.size < 2) return;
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
                  <span className="color-dot" style={{ background: row.color ? TRACK_COLORS[row.color] : "transparent" }} />
                  {warning(row)}
                  {columns.map((column) => cell(column, item))}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}

function cell(column: Column, { row, position }: Item) {
  const align = column.align ? ` align-${column.align}` : "";
  const span = (className: string, content: React.ReactNode, title?: string) => (
    <span key={column.id} className={`td${align} ${className}`} title={title}>
      {content}
    </span>
  );
  switch (column.id) {
    case "position":
      return span("muted mono", position);
    case "artwork":
      return (
        <span key={column.id} className="td">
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
      return span("mono", row.camelot, row.key ?? undefined);
    case "duration":
      return span("mono muted", formatDuration(row.duration_secs));
    case "rating":
      return span("rating", row.rating > 0 ? "★".repeat(row.rating) : "");
    case "added":
      return span("mono muted", row.date_added);
  }
}
