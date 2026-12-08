import { useMemo, useRef, useState } from "react";
import type { Device, Playlist, UsbLibrary } from "../api";
import { ContextMenu, type MenuItem } from "./decks/Overlays";

export type View =
  | { kind: "collection" }
  | { kind: "playlist"; id: number }
  /** A USB stick: all its tracks (playlist null) or one of its playlists. */
  | { kind: "device"; path: string; playlist: number | null };

/** Playlist tree edits; each refreshes the tree when done. */
export interface PlaylistEdits {
  /** Returns the new playlist's ID (so it can be named in place), or null if it failed. */
  create: (parent: number | null, folder: boolean) => Promise<number | null>;
  rename: (id: number, name: string) => void;
  move: (id: number, parent: number | null, position: number | null) => void;
  remove: (id: number) => void;
}

interface Props {
  playlists: Playlist[];
  trackCount: number;
  devices: Device[];
  /** The open stick's contents, once read. */
  usb: { path: string; library: UsbLibrary } | null;
  view: View;
  onSelect: (view: View) => void;
  edits: PlaylistEdits;
  footer: React.ReactNode;
}

const DRAG_THRESHOLD_PX = 5;

export function Sidebar({ playlists, trackCount, devices, usb, view, onSelect, edits, footer }: Props) {
  const children = useMemo(() => {
    const map = new Map<number | null, Playlist[]>();
    for (const p of playlists) {
      const siblings = map.get(p.parent_id) ?? [];
      siblings.push(p);
      map.set(p.parent_id, siblings);
    }
    return map;
  }, [playlists]);
  const [collapsed, setCollapsed] = useState<Set<number>>(new Set());
  const [editing, setEditing] = useState<number | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; playlist: Playlist | null } | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<number | null>(null);
  const [dragging, setDragging] = useState<number | null>(null);
  /** A drag just ended: swallow the click that follows the mouseup. */
  const justDragged = useRef(false);

  const toggle = (id: number) =>
    setCollapsed((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const create = async (parent: number | null, folder: boolean) => {
    if (parent !== null) setCollapsed((c) => new Set([...c].filter((id) => id !== parent)));
    const id = await edits.create(parent, folder);
    if (id !== null) setEditing(id);
  };

  // Dragging a playlist or folder: onto a folder moves it inside, onto a
  // playlist puts it just before that one, onto the heading moves it to the top.
  const beginDrag = (p: Playlist, event: React.MouseEvent) => {
    if (event.button !== 0 || editing !== null) return;
    const startX = event.clientX;
    const startY = event.clientY;
    let started = false;
    const move = (e: MouseEvent) => {
      if (!started && Math.hypot(e.clientX - startX, e.clientY - startY) < DRAG_THRESHOLD_PX) return;
      started = true;
      setDragging(p.id);
    };
    const up = (e: MouseEvent) => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      if (!started) return;
      setDragging(null);
      justDragged.current = true;
      setTimeout(() => (justDragged.current = false));
      const target = document.elementFromPoint(e.clientX, e.clientY)?.closest<HTMLElement>("[data-tree-drop]");
      if (!target) return;
      if (target.dataset.treeDrop === "root") {
        edits.move(p.id, null, null);
        return;
      }
      const onto = playlists.find((o) => o.id === Number(target.dataset.treeDrop));
      if (!onto || onto.id === p.id) return;
      if (onto.kind === "folder") {
        edits.move(p.id, onto.id, null);
      } else {
        // The dragged one leaves its old place first, so a later sibling shifts up.
        const shift = onto.parent_id === p.parent_id && p.position < onto.position ? 1 : 0;
        edits.move(p.id, onto.parent_id, onto.position - shift);
      }
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  const menuItems = (p: Playlist | null): MenuItem[] => {
    const parent = p?.kind === "folder" ? p.id : (p?.parent_id ?? null);
    const items: MenuItem[] = [
      { label: "New playlist", onSelect: () => create(parent, false) },
      { label: "New folder", onSelect: () => create(parent, true) },
    ];
    if (p) {
      items.push({ label: "Rename", onSelect: () => setEditing(p.id) });
      items.push(
        confirmDelete === p.id
          ? {
              label: p.kind === "folder" ? "Delete folder and its contents" : "Delete playlist",
              danger: true,
              onSelect: () => edits.remove(p.id),
            }
          : { label: "Delete…", danger: true, keepOpen: true, onSelect: () => setConfirmDelete(p.id) },
      );
    }
    return items;
  };

  const renderLevel = (parent: number | null, depth: number): React.ReactNode =>
    (children.get(parent) ?? []).map((p) => {
      const isFolder = p.kind === "folder";
      const open = isFolder && !collapsed.has(p.id);
      const selected = view.kind === "playlist" && view.id === p.id;
      return (
        <li key={p.id}>
          {editing === p.id ? (
            <input
              className="tree-rename"
              style={{ marginLeft: 12 + depth * 14 }}
              defaultValue={p.name}
              autoFocus
              onFocus={(e) => e.target.select()}
              onKeyDown={(e) => {
                if (e.key === "Enter") e.currentTarget.blur();
                if (e.key === "Escape") {
                  e.currentTarget.value = p.name;
                  e.currentTarget.blur();
                }
              }}
              onBlur={(e) => {
                setEditing(null);
                const name = e.target.value.trim();
                if (name && name !== p.name) edits.rename(p.id, name);
              }}
            />
          ) : (
            <button
              className={`tree-item${selected ? " selected" : ""}${dragging === p.id ? " dragging" : ""}`}
              style={{ paddingLeft: 12 + depth * 14 }}
              data-tree-drop={p.id}
              data-track-drop={p.kind === "playlist" ? "playlist" : undefined}
              data-playlist-id={p.id}
              onMouseDown={(e) => beginDrag(p, e)}
              onClick={() => {
                if (justDragged.current) return;
                if (isFolder) toggle(p.id);
                else onSelect({ kind: "playlist", id: p.id });
              }}
              onDoubleClick={() => setEditing(p.id)}
              onContextMenu={(e) => {
                e.preventDefault();
                setConfirmDelete(null);
                setMenu({ x: e.clientX, y: e.clientY, playlist: p });
              }}
              title={p.name}
            >
              <span className="tree-icon" aria-hidden>
                {isFolder ? (open ? "▾" : "▸") : p.kind === "smart" ? "✦" : "♪"}
              </span>
              <span className="tree-name">{p.name}</span>
              {!isFolder && <span className="tree-count">{p.track_count}</span>}
            </button>
          )}
          {open && <ul>{renderLevel(p.id, depth + 1)}</ul>}
        </li>
      );
    });

  return (
    <nav className={`sidebar${dragging !== null ? " tree-dragging" : ""}`}>
      <div className="sidebar-scroll">
        <button
          className={`tree-item collection${view.kind === "collection" ? " selected" : ""}`}
          onClick={() => onSelect({ kind: "collection" })}
        >
          <span className="tree-icon" aria-hidden>
            ◉
          </span>
          <span className="tree-name">Collection</span>
          <span className="tree-count">{trackCount.toLocaleString()}</span>
        </button>
        <div
          className="sidebar-heading with-actions"
          data-tree-drop="root"
          onContextMenu={(e) => {
            e.preventDefault();
            setMenu({ x: e.clientX, y: e.clientY, playlist: null });
          }}
        >
          <span>Playlists</span>
          <button className="heading-action" title="New playlist" onClick={() => create(null, false)}>
            +
          </button>
          <button className="heading-action" title="New folder" onClick={() => create(null, true)}>
            ⊞
          </button>
        </div>
        {playlists.length === 0 ? (
          <p className="sidebar-empty">No playlists yet. Press + to make one.</p>
        ) : (
          <ul className="tree">{renderLevel(null, 0)}</ul>
        )}
        <div className="sidebar-heading">Devices</div>
        {devices.length === 0 ? (
          <p className="sidebar-empty">Plug in a rekordbox USB stick.</p>
        ) : (
          <ul className="tree">
            {devices.map((d) => {
              const open = view.kind === "device" && view.path === d.path;
              return (
                <li key={d.path}>
                  <button
                    className={`tree-item device${open && view.playlist === null ? " selected" : ""}`}
                    onClick={() => onSelect({ kind: "device", path: d.path, playlist: null })}
                    title={d.device_library ? `${d.name}: all tracks` : `${d.name}: no Device Library (export.pdb) to read`}
                    disabled={!d.device_library}
                  >
                    <span className="tree-icon" aria-hidden>
                      {open ? "▾" : "▸"}
                    </span>
                    <span className="tree-name">{d.name}</span>
                    {open && usb?.path === d.path && (
                      <span className="tree-count">{usb.library.tracks.length.toLocaleString()}</span>
                    )}
                  </button>
                  {open && usb?.path === d.path && (
                    <UsbTree library={usb.library} path={d.path} view={view} onSelect={onSelect} />
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </div>
      <div className="sidebar-footer">{footer}</div>
      {menu && (
        <ContextMenu x={menu.x} y={menu.y} items={menuItems(menu.playlist)} onClose={() => setMenu(null)} />
      )}
    </nav>
  );
}

function UsbTree({
  library,
  path,
  view,
  onSelect,
}: {
  library: UsbLibrary;
  path: string;
  view: View;
  onSelect: (view: View) => void;
}) {
  const [collapsed, setCollapsed] = useState<Set<number>>(new Set());
  const level = (parent: number | null, depth: number): React.ReactNode => (
    <ul>
      {library.playlists
        .filter((p) => p.parent_id === parent)
        .map((p) => {
          const open = p.is_folder && !collapsed.has(p.id);
          const selected = view.kind === "device" && view.playlist === p.id;
          return (
            <li key={p.id}>
              <button
                className={`tree-item${selected ? " selected" : ""}`}
                style={{ paddingLeft: 12 + depth * 14 }}
                title={p.name}
                onClick={() =>
                  p.is_folder
                    ? setCollapsed((c) => {
                        const next = new Set(c);
                        if (!next.delete(p.id)) next.add(p.id);
                        return next;
                      })
                    : onSelect({ kind: "device", path, playlist: p.id })
                }
              >
                <span className="tree-icon" aria-hidden>
                  {p.is_folder ? (open ? "▾" : "▸") : "♪"}
                </span>
                <span className="tree-name">{p.name}</span>
                {!p.is_folder && <span className="tree-count">{p.track_ids.length}</span>}
              </button>
              {open && level(p.id, depth + 1)}
            </li>
          );
        })}
    </ul>
  );
  return level(null, 1);
}
