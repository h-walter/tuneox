import { useEffect, useMemo, useRef, useState } from "react";
import { automixStore } from "../decks/automix";
import { samplerStore } from "../decks/sampler";
import { beginTreeDrag, rowZone, type TreeDrop } from "./treeDrag";
import type { Device, GroupField, HistorySession, MyTag, Playlist, UsbBackup, UsbLibrary, UsbPlaylist } from "../api";
import { dialogOpen } from "../dialogs";
import { clickSelection, PLAYLIST_COLORS, viewTags } from "../model";
import { LinkExport } from "./LinkExport";
import { PlayerSettingsDialog } from "./PlayerSettingsDialog";
import { GROUP_FIELDS } from "./SmartPlaylistDialog";
import { ContextMenu, Dialog, type MenuItem } from "./decks/Overlays";

/** An export with the whole collection writes an "All tracks" playlist for the players. It holds
 *  exactly the stick's tracks, so the stick's own All tracks row already shows it. */
export function isStickAllTracks(
  p: { parent_id: number | null; is_folder: boolean; name: string; track_ids: number[] },
  tracks: { id: number }[],
): boolean {
  if (p.parent_id !== null || p.is_folder || p.name !== "All tracks") return false;
  // A set: one an older build doubled up still counts.
  const ids = new Set(p.track_ids);
  return ids.size === tracks.length && tracks.every((t) => ids.has(t.id));
}

export type View =
  | { kind: "collection" }
  | { kind: "playlist"; id: number }
  /** Tracks removed from the collection. */
  | { kind: "trash" }
  /** Tracks put aside for the set (rekordbox's Tag List). */
  | { kind: "tag_list" }
  /** Tracks the assistant listed (show_tracks): until another view is opened. */
  | { kind: "assistant"; title: string; ids: number[] }
  /** A play history session brought home from a stick. */
  | { kind: "history"; id: number }
  /** The collection tracks with a My Tag. */
  /** The tracks with a My Tag; with `more`, also the tags ⌘-clicked with it: tracks with all of them (`all`) or any. */
  | { kind: "my_tag"; id: number; more?: number[]; all?: boolean }
  /** The Explorer: a folder on this computer (null: the places to start from). */
  | { kind: "explorer"; path: string | null }
  /** A USB stick: all its tracks (playlist null), one of its playlists, or a play history. */
  | { kind: "device"; path: string; playlist: number | null; history?: boolean };

/** Where dragged playlists go: into a folder (at its end), before or after a playlist, or to the top. */
export type MoveTarget = { into: number } | { before: number } | { after: number } | "top";

/** Playlist tree edits; each refreshes the tree when done. */
export interface PlaylistEdits {
  /** Returns the new playlist's ID (so it can be named in place), or null if it failed. */
  create: (parent: number | null, folder: boolean, name?: string) => Promise<number | null>;
  rename: (id: number, name: string) => void;
  /** Icon colour 1–8 (rekordbox's palette), or null for none. */
  setColor: (ids: number[], color: number | null) => void;
  /** Moves `ids`, keeping their order. */
  move: (ids: number[], target: MoveTarget) => void;
  remove: (ids: number[]) => void;
  /** A new playlist with the tracks of `ids` in order, just after the first; returns its ID. */
  merge: (ids: number[], name: string) => Promise<number | null>;
  /** A smart folder with a playlist per value of `field`; the one there is, brought up to date. */
  group: (field: GroupField, options?: { name?: string; parentId?: number | null }) => void;
}

/** Playlist edits on a stick; each re-reads the stick when done. */
export interface DeviceEdits {
  create: (path: string, parent: number | null, folder: boolean, name: string) => void;
  rename: (path: string, id: number, name: string) => void;
  /** Into `parent` (null: top level) at `position` among its children (null: the end). */
  move: (path: string, id: number, parent: number | null, position: number | null) => void;
  /** With `withTracks`, its tracks no other playlist has go too, audio included. */
  remove: (path: string, id: number, withTracks: boolean) => void;
  /** Every track and playlist on the stick, audio included. */
  clear: (path: string) => void;
  /** Bring the stick's songs and playlists into the collection. */
  importAll: (path: string) => void;
  /** Copy the stick's device library (PIONEER folder) to a backup on this computer. */
  backup: (path: string) => void;
  /** The device library backups, newest first. */
  backups: () => Promise<UsbBackup[]>;
  /** Put a backup back on the stick, replacing its library. */
  restore: (path: string, backup: UsbBackup, force: boolean) => void;
  /** Every track on the stick into a "By …" folder of playlists on the stick. */
  group: (path: string, field: GroupField) => void;
}

const groupMenu = (label: string, onGroup: (field: GroupField) => void): MenuItem => ({
  label,
  onSelect: () => {},
  submenu: GROUP_FIELDS.map(([field, name]) => ({ label: name, onSelect: () => onGroup(field) })),
});

type DeviceAsk =
  | { kind: "create"; path: string; parent: number | null; folder: boolean }
  | { kind: "rename"; path: string; playlist: UsbPlaylist }
  | { kind: "delete"; path: string; playlist: UsbPlaylist; withTracks: boolean }
  | { kind: "clear"; path: string; name: string }
  | { kind: "restore"; path: string; name: string; backup: UsbBackup };

interface Props {
  playlists: Playlist[];
  trackCount: number;
  trashCount: number;
  histories: HistorySession[];
  myTags: MyTag[];
  myTagEdits: MyTagEdits;
  devices: Device[];
  /** The open stick's contents, once read. */
  usb: { path: string; library: UsbLibrary } | null;
  /** The stick whose playlists show, whatever list is open. */
  openStick: string | null;
  onToggleStick: (path: string) => void;
  view: View;
  onSelect: (view: View) => void;
  edits: PlaylistEdits;
  deviceEdits: DeviceEdits;
  footer: React.ReactNode;
  /** Open the dialog that creates a playlist in `parent`, or edits a smart one. */
  onSmart: (target: { parent: number | null } | { playlist: Playlist }) => void;
  /** Import an .m3u/.m3u8 into a folder (or the top level), or export a playlist to a file. */
  onPlaylistFile: (action: { importInto: number | null } | { export: Playlist; as: "m3u8" | "txt" }) => void;
  /** Open Export to USB, on a stick if given. */
  onExport: (path: string | null) => void;
  /** A folder just made: open the tree to it and select it. */
  revealed: { id: number } | null;
}


type Source = "collection" | "playlists" | "my_tags" | "histories" | "explorer" | "devices";

/** The rail down the sidebar's left edge: each icon picks what the panel shows. */
const SOURCES: { id: Source; label: string; tip: string; icon: React.ReactNode }[] = [
  { id: "collection", label: "Collection", tip: "Every track on this Mac", icon: <svg width="20" height="20" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden><circle cx="8" cy="8" r="6" /><circle cx="8" cy="8" r="1.5" /></svg> },
  { id: "playlists", label: "Playlists", tip: "Playlists and folders on this Mac", icon: <svg width="20" height="20" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden><path d="M3 4h10M3 8h10M3 12h6" /></svg> },
  { id: "my_tags", label: "My Tags", tip: "Tags for your tracks, in columns", icon: <svg width="20" height="20" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden><path d="M2 2h6l6 6-6 6-6-6z" /><circle cx="5.5" cy="5.5" r="1" /></svg> },
  { id: "histories", label: "Histories", tip: "What was played from your sticks", icon: <svg width="20" height="20" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden><circle cx="8" cy="8" r="6" /><path d="M8 4.5V8l2.5 1.5" /></svg> },
  { id: "explorer", label: "Explorer", tip: "Browse folders and drives, preview files without adding them", icon: <svg width="20" height="20" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden><path d="M1.5 3.5h5l1.5 1.5h6.5v8h-13z" /></svg> },
  { id: "devices", label: "Devices", tip: "USB sticks and SD cards", icon: <svg width="20" height="20" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden><path d="M5 1h6v6H5zM4 7h8v8H4z" /></svg> },
];

/** The rail source a view lives in; Tag List sits under every panel, Trash at the rail's foot. */
function sourceOf(view: View): Source | null {
  switch (view.kind) {
    case "collection":
      return "collection";
    case "playlist":
      return "playlists";
    case "my_tag":
      return "my_tags";
    case "history":
      return "histories";
    case "explorer":
      return "explorer";
    case "device":
      return "devices";
    default:
      return null;
  }
}

type Ask = { kind: "merge" | "delete"; ids: number[] };

export function Sidebar({
  playlists,
  trackCount,
  trashCount,
  histories,
  myTags,
  myTagEdits,
  devices,
  usb,
  openStick,
  onToggleStick,
  view,
  onSelect,
  edits,
  deviceEdits,
  footer,
  onSmart,
  onPlaylistFile,
  onExport,
  revealed,
}: Props) {
  const children = useMemo(() => {
    const map = new Map<number | null, Playlist[]>();
    for (const p of playlists) {
      const siblings = map.get(p.parent_id) ?? [];
      siblings.push(p);
      map.set(p.parent_id, siblings);
    }
    return map;
  }, [playlists]);
  const byId = useMemo(() => new Map(playlists.map((p) => [p.id, p])), [playlists]);
  // Closed folders stay closed across launches.
  const [collapsed, setCollapsed] = useState<Set<number>>(
    () => new Set(JSON.parse(localStorage.getItem("sidebar-closed-folders") ?? "[]") as number[]),
  );
  useEffect(() => localStorage.setItem("sidebar-closed-folders", JSON.stringify([...collapsed])), [collapsed]);
  /** What the panel beside the rail shows; kept across launches. */
  const [source, setSource] = useState<Source>(() => {
    const saved = localStorage.getItem("sidebar-source") as Source | null;
    return SOURCES.some((x) => x.id === saved) ? saved! : "playlists";
  });
  useEffect(() => localStorage.setItem("sidebar-source", source), [source]);
  // Something chosen elsewhere (a link, a shortcut) brings its source forward.
  // By what it shows: a refresh hands over a new object for the same view.
  // Not at launch, where the saved source counts.
  const shown = JSON.stringify(view);
  const lastShown = useRef(shown);
  useEffect(() => {
    if (shown === lastShown.current) return;
    lastShown.current = shown;
    const s = sourceOf(view);
    if (s) setSource(s);
  }, [shown]);
  /** The "+ New" menu or a device's right-click menu. */
  const [collectionMenu, setCollectionMenu] = useState<{ x: number; y: number } | null>(null);
  const [newMenu, setNewMenu] = useState<{ x: number; y: number; parent: number | null } | null>(null);
  const [deviceMenu, setDeviceMenu] = useState<{
    x: number;
    y: number;
    device: Device;
    playlist: UsbPlaylist | null;
  } | null>(null);
  const [deviceAsk, setDeviceAsk] = useState<DeviceAsk | null>(null);
  const [stickSettings, setStickSettings] = useState<Device | null>(null);
  const [backups, setBackups] = useState<UsbBackup[]>([]);
  useEffect(() => {
    if (deviceMenu && !deviceMenu.playlist) deviceEdits.backups().then(setBackups, () => setBackups([]));
  }, [deviceMenu]);
  const [editing, setEditing] = useState<number | null>(null);
  /** Selected playlists and folders, by ID as text. */
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const anchor = useRef(-1);
  const [menu, setMenu] = useState<{ x: number; y: number; playlist: Playlist | null } | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [ask, setAsk] = useState<Ask | null>(null);
  const [dragging, setDragging] = useState<Set<number> | null>(null);
  /** A drag just ended: swallow the click that follows the mouseup. */
  const justDragged = useRef(false);
  const navRef = useRef<HTMLElement>(null);

  // The tree's rows as shown, top to bottom: what Shift-click ranges over.
  const visible = useMemo(() => {
    const out: number[] = [];
    const walk = (parent: number | null) => {
      for (const p of children.get(parent) ?? []) {
        out.push(p.id);
        if (p.kind === "folder" && !collapsed.has(p.id)) walk(p.id);
      }
    };
    walk(null);
    return out;
  }, [children, collapsed]);
  const visibleKeys = useMemo(() => visible.map(String), [visible]);
  /** `ids` without those inside another of them (they go with their folder). */
  const outermost = (ids: number[]) => {
    const set = new Set(ids);
    return ids.filter((id) => {
      for (let parent = byId.get(id)?.parent_id; parent != null; parent = byId.get(parent)?.parent_id) {
        if (set.has(parent)) return false;
      }
      return true;
    });
  };
  /** The selection in tree order. */
  const pickedIds = () => outermost(visible.filter((id) => picked.has(String(id))));

  // Leaving the playlists (Collection, a stick) clears the selection.
  useEffect(() => {
    if (view.kind !== "playlist") setPicked(new Set());
    // Opened from elsewhere (one just made): highlight that one.
    else setPicked((p) => (p.size > 0 && !p.has(String(view.id)) ? new Set() : p));
  }, [view.kind, view.kind === "playlist" ? view.id : null]);

  useEffect(() => {
    if (!revealed) return;
    setSource("playlists");
    const above = new Set<number>();
    for (let up = byId.get(revealed.id)?.parent_id; up != null; up = byId.get(up)?.parent_id) above.add(up);
    setCollapsed((c) => new Set([...c].filter((id) => !above.has(id))));
    setPicked(new Set([String(revealed.id)]));
    // Once the tree has drawn it.
    const timer = setTimeout(() => navRef.current?.querySelector(`[data-tree-drop="${revealed.id}"]`)?.scrollIntoView({ block: "nearest" }), 50);
    return () => clearTimeout(timer);
  }, [revealed]);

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
    if (id !== null) {
      setPicked(new Set([String(id)]));
      setEditing(id);
    }
  };

  const duplicate = async (p: Playlist) => {
    const id = await edits.merge([p.id], `${p.name} copy`);
    if (id !== null) {
      setPicked(new Set([String(id)]));
      setEditing(id);
    }
  };

  // ⌘N: new playlist, ⇧⌘N: new folder, next to the selection.
  const createNearSelection = useRef((_folder: boolean) => {});
  createNearSelection.current = (folder) => {
    const first = byId.get(pickedIds()[0]);
    const parent = first ? (first.kind === "folder" ? first.id : first.parent_id) : null;
    if (folder) create(parent, true);
    else onSmart({ parent });
  };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.altKey || e.code !== "KeyN" || dialogOpen()) return;
      if ((e.target as HTMLElement).closest("input, textarea")) return;
      e.preventDefault();
      createNearSelection.current(e.shiftKey);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Enter renames, Delete asks to delete, while the tree has focus.
  const onTreeKey = (e: React.KeyboardEvent) => {
    if (editing !== null || (e.target as HTMLElement).closest("input, select")) return;
    const row = (e.target as HTMLElement).closest<HTMLElement>(".tree-item");
    // Up and down move through the panel's rows; a playlist row is picked too,
    // for Enter and Delete. Space opens. Left and right close and open a folder.
    if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      const rows = [...navRef.current!.querySelectorAll<HTMLElement>(".sidebar-panel .tree-item:not(:disabled)")];
      const at = row ? rows.indexOf(row) : rows.findIndex((r) => r.classList.contains("selected"));
      const next = rows[Math.max(0, Math.min(rows.length - 1, at + (e.key === "ArrowDown" ? 1 : -1)))];
      if (!next) return;
      e.preventDefault();
      e.stopPropagation(); // not the track list's keys too
      next.focus();
      const id = next.dataset.playlistId;
      if (id && next.dataset.treeDrop) {
        anchor.current = visible.indexOf(Number(id));
        setPicked(new Set([id]));
      }
      return;
    }
    if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      const folder = row?.dataset.treeDrop ? byId.get(Number(row.dataset.treeDrop)) : undefined;
      if (folder?.kind !== "folder") return;
      e.preventDefault();
      e.stopPropagation();
      if (collapsed.has(folder.id) === (e.key === "ArrowRight")) toggle(folder.id);
      return;
    }
    const ids = pickedIds();
    if (ids.length === 0) return;
    if (e.key === "Enter" && ids.length === 1) {
      e.preventDefault();
      setEditing(ids[0]);
    } else if (e.key === "Delete" || e.key === "Backspace") {
      e.preventDefault();
      setAsk({ kind: "delete", ids });
    }
  };

  const onItemMouseDown = (p: Playlist, e: React.MouseEvent) => {
    if (e.button !== 0 || editing !== null) return;
    e.preventDefault(); // keep focus on the tree, no text selection on Shift-click
    navRef.current?.focus();
    const index = visible.indexOf(p.id);
    const mods = { shift: e.shiftKey, toggle: e.altKey || e.metaKey };
    const next = clickSelection(visibleKeys, picked, anchor.current, index, mods);
    if (!mods.shift) anchor.current = index;
    setPicked(next);
    if (!mods.shift && next.has(String(p.id))) beginDrag(next, e);
  };

  const onItemClick = (p: Playlist, e: React.MouseEvent) => {
    if (justDragged.current || e.shiftKey || e.altKey || e.metaKey) return;
    setPicked(new Set([String(p.id)]));
    if (p.kind === "folder") toggle(p.id);
    else onSelect({ kind: "playlist", id: p.id });
  };

  // Dragging playlists or folders: above or below a row, into a folder (its
  // middle, or the bottom of an open one), or onto the heading for the top.
  const beginDrag = (selection: Set<string>, event: React.MouseEvent) => {
    const ids = visible.filter((id) => selection.has(String(id)));
    beginTreeDrag(event, {
      target: (under, y): TreeDrop | null => {
        const el = under?.closest<HTMLElement>("[data-tree-drop]");
        if (!el) return null;
        if (el.dataset.treeDrop === "root") {
          const first = navRef.current?.querySelector<HTMLElement>(".tree > li");
          return first ? { el: first, mark: "before", drop: () => edits.move(outermost(ids), "top") } : null;
        }
        const onto = byId.get(Number(el.dataset.treeDrop));
        const li = el.closest("li");
        if (!onto || !li || ids.includes(onto.id)) return null;
        const folder = onto.kind === "folder";
        let mark = rowZone(el, y, folder);
        if (folder && mark === "after" && !collapsed.has(onto.id)) mark = "into";
        const target: MoveTarget = mark === "into" ? { into: onto.id } : mark === "before" ? { before: onto.id } : { after: onto.id };
        return { el: mark === "into" ? el : li, mark, drop: () => edits.move(outermost(ids), target) };
      },
      onStart: () => setDragging(new Set(ids)),
      onEnd: () => {
        setDragging(null);
        justDragged.current = true;
        setTimeout(() => (justDragged.current = false));
      },
    });
  };

  const menuItems = (p: Playlist | null): MenuItem[] => {
    const parent = p?.kind === "folder" ? p.id : (p?.parent_id ?? null);
    const items: MenuItem[] = [
      { label: "New playlist…", onSelect: () => onSmart({ parent }) },
      { label: "New folder", onSelect: () => create(parent, true) },
      { label: "Import playlist file…", onSelect: () => onPlaylistFile({ importInto: parent }) },
    ];
    if (!p) return items;
    const ids = pickedIds();
    const chosen = ids.map((id) => byId.get(id)).filter((x): x is Playlist => !!x);
    if (chosen.length === 1) {
      items.push({ label: "Rename", onSelect: () => setEditing(p.id) });
      if (p.kind === "playlist") items.push({ label: "Duplicate", onSelect: () => duplicate(p) });
      const groupBy = p.group_by;
      if (groupBy) items.push({ label: "Bring back removed playlists", onSelect: () => edits.group(groupBy) });
      if (p.kind === "smart") items.push({ label: "Edit rules…", onSelect: () => onSmart({ playlist: p }) });
      if (p.kind !== "folder") {
        items.push({ label: "Export as playlist file (.m3u8)…", onSelect: () => onPlaylistFile({ export: p, as: "m3u8" }) });
        items.push({ label: "Export as track list (.txt)…", onSelect: () => onPlaylistFile({ export: p, as: "txt" }) });
      }
      if (p.kind === "playlist") {
        items.push({ label: "Automix", onSelect: () => automixStore.start(p.id) });
        items.push({ label: "Load into the sampler", onSelect: () => samplerStore.loadPlaylist(p.id) });
      }
    } else if (chosen.every((c) => c.kind === "playlist")) {
      items.push({ label: `Merge ${chosen.length} playlists…`, onSelect: () => setAsk({ kind: "merge", ids }) });
    }
    items.push({
      label: "Colour",
      onSelect: () => {},
      submenu: [
        ...PLAYLIST_COLORS.map((c) => ({
          label: `${c.name[0].toUpperCase()}${c.name.slice(1)}`,
          color: c.hex,
          onSelect: () => edits.setColor(ids, c.id),
        })),
        { label: "None", onSelect: () => edits.setColor(ids, null) },
      ],
    });
    const what =
      chosen.length > 1 ? `${chosen.length} items` : p.kind === "folder" ? "folder and its contents" : "playlist";
    items.push(
      confirmDelete
        ? { label: `Delete ${what}`, danger: true, onSelect: () => edits.remove(ids) }
        : { label: "Delete…", danger: true, keepOpen: true, onSelect: () => setConfirmDelete(true) },
    );
    return items;
  };

  const tabRow = view.kind === "playlist" && visible.includes(view.id) ? view.id : visible[0];
  const renderLevel = (parent: number | null, depth: number): React.ReactNode =>
    (children.get(parent) ?? []).map((p) => {
      const isFolder = p.kind === "folder";
      const open = isFolder && !collapsed.has(p.id);
      const selected = picked.size > 0 ? picked.has(String(p.id)) : view.kind === "playlist" && view.id === p.id;
      const isOpen = view.kind === "playlist" && view.id === p.id;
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
                navRef.current?.focus();
                const name = e.target.value.trim();
                if (name && name !== p.name) edits.rename(p.id, name);
              }}
            />
          ) : (
            <button
              className={`tree-item${selected ? " selected" : ""}${isOpen ? " open" : ""}${dragging?.has(p.id) ? " dragging" : ""}`}
              style={{ paddingLeft: 12 + depth * 14 }}
              // Tab reaches one row of the tree, the open one or the first; arrows do the rest.
              tabIndex={p.id === tabRow ? 0 : -1}
              data-tree-drop={p.id}
              data-spring={isFolder && !open ? "" : undefined}
              data-track-drop={p.kind === "folder" ? undefined : p.kind}
              data-playlist-id={p.id}
              onMouseDown={(e) => onItemMouseDown(p, e)}
              onClick={(e) => onItemClick(p, e)}
              onDoubleClick={() => setEditing(p.id)}
              onContextMenu={(e) => {
                e.preventDefault();
                if (!picked.has(String(p.id))) {
                  anchor.current = visible.indexOf(p.id);
                  setPicked(new Set([String(p.id)]));
                }
                setConfirmDelete(false);
                setMenu({ x: e.clientX, y: e.clientY, playlist: p });
              }}
              title={p.name}
            >
              <span
                className="tree-icon"
                aria-hidden
                style={p.color ? { color: PLAYLIST_COLORS[p.color - 1]?.hex } : undefined}
              >
                {isFolder ? (open ? "▾" : "▸") : p.kind === "smart" ? "✦" : "♪"}
              </span>
              <span className="tree-name" style={p.color ? { color: PLAYLIST_COLORS[p.color - 1]?.hex } : undefined}>
                {p.name}
              </span>
              {!isFolder && <span className="tree-count">{p.track_count}</span>}
              {p.group_by && (
                <span className="tree-count" title={`Smart folder: a playlist for each ${p.group_by === "bpm" ? "BPM range" : p.group_by}, kept up to date`}>
                  ✦
                </span>
              )}
            </button>
          )}
          {open && <ul>{renderLevel(p.id, depth + 1)}</ul>}
        </li>
      );
    });

  const askNames = ask?.ids.map((id) => byId.get(id)?.name ?? "") ?? [];

  return (
    <nav
      ref={navRef}
      tabIndex={-1}
      onKeyDown={onTreeKey}
      className="sidebar"
    >
      <div className="sidebar-rail" role="tablist" aria-label="Sources" aria-orientation="vertical">
        {SOURCES.map((x) => (
          <button
            key={x.id}
            role="tab"
            aria-selected={source === x.id}
            className={`rail-button${source === x.id ? " selected" : ""}`}
            data-spring={source === x.id ? undefined : ""}
            title={x.tip}
            onClick={() => setSource(x.id)}
          >
            {x.icon}
            <span>{x.label}</span>
          </button>
        ))}
        {/* Trash: pinned to the bottom of the rail. */}
        <button
          className={`rail-button trash${view.kind === "trash" ? " selected" : ""}`}
          data-track-drop="trash"
          title="Trash: tracks removed from the collection. Drop tracks here to remove them."
          onClick={() => onSelect({ kind: "trash" })}
        >
          {trashCount > 0 && <span className="rail-count">{trashCount.toLocaleString()}</span>}
          <svg width="20" height="20" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden>
            <path d="M2.5 4h11M6 4V2.5h4V4M4 4l.7 9.5h6.6L12 4M6.5 6.5v5M9.5 6.5v5" />
          </svg>
          <span>Trash</span>
        </button>
      </div>
      <div className="sidebar-panel" role="tabpanel">
      <div className="sidebar-scroll">
        {source === "collection" && (
          <>
            <div className="panel-heading">Collection</div>
            <button
              className={`tree-item collection${view.kind === "collection" ? " selected" : ""}`}
              onClick={() => onSelect({ kind: "collection" })}
              onContextMenu={(e) => {
                e.preventDefault();
                setCollectionMenu({ x: e.clientX, y: e.clientY });
              }}
            >
              <span className="tree-icon" aria-hidden>
                ◉
              </span>
              <span className="tree-name">All tracks</span>
              <span className="tree-count">{trackCount.toLocaleString()}</span>
            </button>
          </>
        )}
        {source === "playlists" && (
          <>
            <div
              className="panel-heading"
              data-tree-drop="root"
              onContextMenu={(e) => {
                e.preventDefault();
                setMenu({ x: e.clientX, y: e.clientY, playlist: null });
              }}
            >
              Playlists
              <NewButton
                tip="Create a playlist or folder on this Mac (⌘N / ⇧⌘N)"
                onOpen={(x, y) => setNewMenu({ x, y, parent: null })}
              />
            </div>
            {playlists.length === 0 ? (
              <p className="sidebar-empty">No playlists yet. Press + New to make one.</p>
            ) : (
              <ul className="tree">{renderLevel(null, 1)}</ul>
            )}
            <div className="tree-drop-new" data-track-drop="new">
              Drop tracks here for a new playlist
            </div>
          </>
        )}
        {source === "my_tags" && (
          <>
            <MyTagTree tags={myTags} view={view} onSelect={onSelect} edits={myTagEdits} />
          </>
        )}
        {source === "histories" && (
          <>
            <div className="panel-heading">Histories</div>
            {histories.length === 0 ? (
              <p className="sidebar-empty">What your players record comes home here when you plug the stick in.</p>
            ) : (
              <HistoryTree histories={histories} view={view} onSelect={onSelect} />
            )}
          </>
        )}
        {source === "explorer" && (
          <>
            <div className="panel-heading">Explorer</div>
            <button
              className={`tree-item${view.kind === "explorer" ? " selected" : ""}`}
              title="Explorer: browse folders and drives, preview files without adding them"
              onClick={() => onSelect({ kind: "explorer", path: null })}
            >
              <span className="tree-icon" aria-hidden>
                ▤
              </span>
              <span className="tree-name">Folders and drives</span>
            </button>
          </>
        )}
        {source === "devices" && <div className="panel-heading">Devices</div>}
        {source === "devices" &&
          (devices.length === 0 ? (
            <p className="sidebar-empty">Plug in a rekordbox USB stick.</p>
          ) : (
            <ul className="tree">
              {devices.map((d) => {
                const open = openStick === d.path;
                const shown = view.kind === "device" && view.path === d.path;
                const readable = d.device_library || d.onelibrary;
                const deviceContextMenu = (e: React.MouseEvent, playlist: UsbPlaylist | null) => {
                  e.preventDefault();
                  e.stopPropagation();
                  setDeviceMenu({ x: e.clientX, y: e.clientY, device: d, playlist });
                };
                return (
                  <li key={d.path}>
                    <div
                      className="device-row"
                      data-stick-drop="root"
                      data-device-path={d.path}
                      onContextMenu={(e) => deviceContextMenu(e, null)}
                    >
                      <button
                        className="device-toggle"
                        aria-label={open ? `Close ${d.name}` : `Show ${d.name}'s playlists`}
                        aria-expanded={open}
                        title={open ? "Close" : "Show its playlists, e.g. to drag tracks onto them"}
                        data-spring={open ? undefined : ""}
                        disabled={!readable}
                        onClick={() => onToggleStick(d.path)}
                      >
                        {open ? "▾" : "▸"}
                      </button>
                      <button
                        className={`tree-item device${shown && view.playlist === null ? " selected" : ""}`}
                        data-spring={open ? undefined : ""}
                        onClick={() =>
                          // Waited over with tracks: open it, and keep the list they come from.
                          document.body.matches(".dragging-track, .dragging-tree")
                            ? onToggleStick(d.path)
                            : onSelect({ kind: "device", path: d.path, playlist: null })
                        }
                        title={
                          readable ? `${d.name}: all tracks` : `${d.name}: no rekordbox library to read`
                        }
                        disabled={!readable}
                      >
                        <span className="tree-name">{d.name}</span>
                        {open && usb?.path === d.path && (
                          <span className="tree-count">{usb.library.tracks.length.toLocaleString()}</span>
                        )}
                      </button>
                      <NewButton
                        tip={`Create a playlist or folder on ${d.name}`}
                        onOpen={(x, y) => setDeviceMenu({ x, y, device: d, playlist: null })}
                      />
                    </div>
                    {open && usb?.path !== d.path && <p className="sidebar-empty">Reading the stick…</p>}
                    {open && usb?.path === d.path && (
                      <UsbTree
                        library={usb.library}
                        path={d.path}
                        view={view}
                        onSelect={onSelect}
                        onMenu={deviceContextMenu}
                        onMove={(id, parent, position) => deviceEdits.move(d.path, id, parent, position)}
                      />
                    )}
                  </li>
                );
              })}
            </ul>
          ))}
        {source === "devices" && <LinkExport />}
      </div>
      {/* Always in the same place, however long the tree gets. */}
      <div className="sidebar-pinned">
        <button
          className={`tree-item${view.kind === "tag_list" ? " selected" : ""}`}
          data-track-drop="tag_list"
          title="Tag List: tracks put aside for the set. Drop tracks here, or right-click › Add to Tag List."
          onClick={() => onSelect({ kind: "tag_list" })}
        >
          <span className="tree-icon" aria-hidden>
            ☰
          </span>
          <span className="tree-name">Tag List</span>
        </button>
      </div>
      <div className="sidebar-footer">{footer}</div>
      </div>
      {menu && (
        <ContextMenu x={menu.x} y={menu.y} items={menuItems(menu.playlist)} onClose={() => setMenu(null)} />
      )}
      {collectionMenu && (
        <ContextMenu
          x={collectionMenu.x}
          y={collectionMenu.y}
          onClose={() => setCollectionMenu(null)}
          items={[
            groupMenu("Smart playlists by", edits.group),
            devices.length
              ? { label: "Export to USB…", onSelect: () => onExport(null) }
              : { label: "Export to USB: plug in a stick first", disabled: true, onSelect: () => {} },
          ]}
        />
      )}
      {newMenu && (
        <ContextMenu
          x={newMenu.x}
          y={newMenu.y}
          onClose={() => setNewMenu(null)}
          items={[
            { label: "New playlist…", onSelect: () => onSmart({ parent: newMenu.parent }) },
            { label: "New folder", onSelect: () => create(newMenu.parent, true) },
            { label: "Import playlist file…", onSelect: () => onPlaylistFile({ importInto: newMenu.parent }) },
          ]}
        />
      )}
      {deviceMenu && (
        <ContextMenu
          x={deviceMenu.x}
          y={deviceMenu.y}
          onClose={() => setDeviceMenu(null)}
          items={[
            ...(deviceMenu.playlist
              ? []
              : [
                  { label: "Export to this stick…", onSelect: () => onExport(deviceMenu.device.path) },
                  {
                    label: "Device settings (waveform, key display)…",
                    onSelect: () => setStickSettings(deviceMenu.device),
                  },
                ]),
            ...deviceMenuItems(deviceMenu.device, deviceMenu.playlist, setDeviceAsk, deviceEdits),
            ...(deviceMenu.playlist ? [] : backupMenuItems(deviceMenu.device, backups, setDeviceAsk, deviceEdits)),
          ]}
        />
      )}
      {stickSettings && <PlayerSettingsDialog stick={stickSettings} onClose={() => setStickSettings(null)} />}
      {deviceAsk?.kind === "restore" && (
        <Dialog
          title={`Restore the backup onto ${deviceAsk.name}?`}
          message={`The stick's library (playlists, analysis, artwork) is replaced by the backup of "${deviceAsk.backup.stick_name}" from ${new Date(deviceAsk.backup.created_at * 1000).toLocaleString()}. ${deviceAsk.backup.stick_name === deviceAsk.name ? "" : "It comes from another stick: what's on this one now is lost. "}Audio already on the stick stays.`}
          confirmLabel="Restore"
          danger
          onCancel={() => setDeviceAsk(null)}
          onSubmit={() => {
            setDeviceAsk(null);
            deviceEdits.restore(deviceAsk.path, deviceAsk.backup, deviceAsk.backup.stick_name !== deviceAsk.name);
          }}
        />
      )}
      {deviceAsk && (deviceAsk.kind === "create" || deviceAsk.kind === "rename") && (
        <Dialog
          title={
            deviceAsk.kind === "rename"
              ? `Rename "${deviceAsk.playlist.name}"`
              : deviceAsk.folder
                ? "New folder on the stick"
                : "New playlist on the stick"
          }
          initial={
            deviceAsk.kind === "rename" ? deviceAsk.playlist.name : deviceAsk.folder ? "New folder" : "New playlist"
          }
          confirmLabel={deviceAsk.kind === "rename" ? "Rename" : "Create"}
          onCancel={() => setDeviceAsk(null)}
          onSubmit={(value) => {
            setDeviceAsk(null);
            const name = value.trim();
            if (!name) return;
            if (deviceAsk.kind === "rename") deviceEdits.rename(deviceAsk.path, deviceAsk.playlist.id, name);
            else deviceEdits.create(deviceAsk.path, deviceAsk.parent, deviceAsk.folder, name);
          }}
        />
      )}
      {deviceAsk?.kind === "delete" && (
        <Dialog
          title={`Delete "${deviceAsk.playlist.name}"${deviceAsk.withTracks ? " and its tracks" : ""} from the stick?`}
          message={
            (deviceAsk.playlist.is_folder ? "The folder is deleted with everything in it. " : "") +
            (deviceAsk.withTracks
              ? "Its tracks are deleted from the stick too, audio files included, except ones another playlist still has. This can't be undone."
              : "The tracks and their audio stay on the stick, in All tracks.")
          }
          confirmLabel="Delete"
          danger
          onCancel={() => setDeviceAsk(null)}
          onSubmit={() => {
            setDeviceAsk(null);
            deviceEdits.remove(deviceAsk.path, deviceAsk.playlist.id, deviceAsk.withTracks);
          }}
        />
      )}
      {deviceAsk?.kind === "clear" && (
        <Dialog
          title={`Clear ${deviceAsk.name}?`}
          message="Every track and playlist is deleted from the stick, audio files included. Play histories stay. This can't be undone."
          confirmLabel="Clear stick"
          danger
          onCancel={() => setDeviceAsk(null)}
          onSubmit={() => {
            setDeviceAsk(null);
            deviceEdits.clear(deviceAsk.path);
          }}
        />
      )}
      {ask?.kind === "merge" && (
        <Dialog
          title={`Merge ${ask.ids.length} playlists`}
          message="A new playlist gets their tracks in this order. The originals stay as they are."
          initial={askNames.join(" + ")}
          confirmLabel="Merge"
          onCancel={() => setAsk(null)}
          onSubmit={async (name) => {
            setAsk(null);
            const id = await edits.merge(ask.ids, name);
            if (id !== null) {
              setPicked(new Set([String(id)]));
              onSelect({ kind: "playlist", id });
            }
          }}
        />
      )}
      {ask?.kind === "delete" && (
        <Dialog
          title={ask.ids.length === 1 ? `Delete "${askNames[0]}"?` : `Delete ${ask.ids.length} items?`}
          message={
            ask.ids.some((id) => byId.get(id)?.kind === "folder")
              ? "Folders are deleted with everything in them. The tracks stay in the collection (⌘Z or Undo brings it all back)."
              : "Its tracks stay in the collection (⌘Z or Undo brings it back)."
          }
          confirmLabel="Delete"
          danger
          onCancel={() => setAsk(null)}
          onSubmit={() => {
            setAsk(null);
            edits.remove(ask.ids);
            setPicked(new Set());
          }}
        />
      )}
    </nav>
  );
}

/** A stick's backup items: back up now, or restore one of the backups. */
function backupMenuItems(d: Device, backups: UsbBackup[], ask: (a: DeviceAsk) => void, edits: DeviceEdits): MenuItem[] {
  const items: MenuItem[] = [];
  if (d.device_library || d.onelibrary) items.push({ label: "Back up device library", onSelect: () => edits.backup(d.path) });
  items.push({
    label: "Restore a backup",
    onSelect: () => {},
    submenu: backups.length
      ? backups.map((b) => ({
          label: `${b.stick_name} · ${new Date(b.created_at * 1000).toLocaleString()}${b.audio ? " · with audio" : ""}`,
          onSelect: () => ask({ kind: "restore", path: d.path, name: d.name, backup: b }),
        }))
      : [{ label: "No backups yet", disabled: true, onSelect: () => {} }],
  });
  return items;
}

/** A stick's right-click menu: create, rename, delete on its playlists. */
function deviceMenuItems(d: Device, p: UsbPlaylist | null, ask: (a: DeviceAsk) => void, edits: DeviceEdits): MenuItem[] {
  const importAll: MenuItem[] =
    p || !(d.device_library || d.onelibrary)
      ? []
      : [{ label: "Import into the collection", onSelect: () => edits.importAll(d.path) }];
  if (!d.device_library) return importAll; // nothing on it to edit until something's exported
  if (p?.format === "onelibrary")
    return [{ label: "Only on newer players (OneLibrary): can't edit yet", disabled: true, onSelect: () => {} }];
  const parent = p ? (p.is_folder ? p.id : p.parent_id) : null;
  const items: MenuItem[] = [
    ...importAll,
    { label: "New playlist…", onSelect: () => ask({ kind: "create", path: d.path, parent, folder: false }) },
    { label: "New folder…", onSelect: () => ask({ kind: "create", path: d.path, parent, folder: true }) },
    ...(p ? [] : [groupMenu("Group into playlists by", (field) => edits.group(d.path, field))]),
  ];
  if (p) {
    items.push(
      { label: "Rename…", onSelect: () => ask({ kind: "rename", path: d.path, playlist: p }) },
      { label: "Delete…", danger: true, onSelect: () => ask({ kind: "delete", path: d.path, playlist: p, withTracks: false }) },
      {
        label: "Delete with its tracks…",
        danger: true,
        onSelect: () => ask({ kind: "delete", path: d.path, playlist: p, withTracks: true }),
      },
    );
  } else {
    items.push({ label: "Clear stick…", danger: true, onSelect: () => ask({ kind: "clear", path: d.path, name: d.name }) });
  }
  if (d.onelibrary && !d.onelibrary_writable) {
    items.push({ label: "Newer players won't see edits (this build can't write OneLibrary)", disabled: true, onSelect: () => {} });
  }
  return items;
}

/** My Tag edits; each refreshes the tags when done. */
export interface MyTagEdits {
  create: (name: string, column: number | null) => void;
  rename: (id: number, name: string) => void;
  /** To `position` among the columns (`column` null for a column) or in `column`. */
  move: (id: number, column: number | null, position: number) => void;
  remove: (id: number) => void;
  /** rekordbox's "Add My Tag to the Comments": tags kept at the front of comments. */
  inComment: boolean;
  setInComment: (on: boolean) => void;
}

type TagAsk =
  { kind: "create"; column: MyTag | null } | { kind: "rename"; tag: MyTag } | { kind: "delete"; tag: MyTag };

/** My Tags: each column a folder of its tags; closed until opened. Right-click
 * anywhere to edit; drag a tag or column to reorder it, or a tag onto another
 * column to move it there. */
function MyTagTree({
  tags,
  view,
  onSelect,
  edits,
}: {
  tags: MyTag[];
  view: View;
  onSelect: (view: View) => void;
  edits: MyTagEdits;
}) {
  const [open, setOpen] = useState<Set<number>>(new Set());
  const picked = view.kind === "my_tag" ? viewTags(view) : [];
  // Click shows one tag; ⌘-click adds a tag to the ones shown, or takes it off.
  const pick = (id: number, add: boolean) => {
    if (!add || view.kind !== "my_tag") return onSelect({ kind: "my_tag", id });
    const next = picked.includes(id) ? picked.filter((x) => x !== id) : [...picked, id];
    if (next.length === 0) return onSelect({ kind: "collection" });
    onSelect({ kind: "my_tag", id: next[0], more: next.slice(1), all: view.all });
  };
  const [menu, setMenu] = useState<{
    x: number;
    y: number;
    tag: MyTag | null;
  } | null>(null);
  const [ask, setAsk] = useState<TagAsk | null>(null);
  const [dragging, setDragging] = useState<number | null>(null);
  /** A drag just ended: swallow the click that follows the mouseup. */
  const justDragged = useRef(false);
  const toggle = (id: number) =>
    setOpen((o) => {
      const next = new Set(o);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  const onMenu = (e: React.MouseEvent, tag: MyTag | null) => {
    e.preventDefault();
    e.stopPropagation();
    setMenu({ x: e.clientX, y: e.clientY, tag });
  };
  const columns = tags.filter((c) => c.parent_id === null);
  // A tag goes above or below the tag it's dropped on, or onto a column's
  // name to go at the end of it. A column goes above or below another (the
  // line drawn under its tags when it's open), or below the last one when
  // dropped on the empty space under them.
  const dropAt = (t: MyTag, under: Element | null, y: number): TreeDrop | null => {
    const el = under?.closest<HTMLElement>("[data-tag-drop]");
    const key = el?.dataset.tagDrop;
    if (!el || key === undefined || key === "none") return null;
    const onto = tags.find((x) => x.id === Number(key));
    if (onto?.id === t.id) return null;
    if (t.parent_id !== null) {
      if (!onto) return null;
      if (onto.parent_id === null)
        return {
          el,
          mark: "into",
          drop: () => {
            setOpen((o) => new Set([...o, onto.id]));
            edits.move(t.id, onto.id, tags.length);
          },
        };
      const mark = rowZone(el, y, false);
      const others = tags.filter((x) => x.parent_id === onto.parent_id && x.id !== t.id);
      return { el, mark, drop: () => edits.move(t.id, onto.parent_id, others.indexOf(onto) + (mark === "after" ? 1 : 0)) };
    }
    const others = columns.filter((c) => c.id !== t.id);
    if (!onto) {
      const last = others[others.length - 1];
      const li = last && document.querySelector<HTMLElement>(`[data-tag-drop="${last.id}"]`)?.closest("li");
      if (!li || columns[columns.length - 1].id === t.id) return null;
      return { el: li, mark: "after", drop: () => edits.move(t.id, null, others.length) };
    }
    if (onto.parent_id !== null) return null;
    const li = el.closest("li");
    if (!li) return null;
    const mark = open.has(onto.id) ? "before" : rowZone(el, y, false);
    return { el: li, mark, drop: () => edits.move(t.id, null, others.indexOf(onto) + (mark === "after" ? 1 : 0)) };
  };
  const beginDrag = (t: MyTag, event: React.MouseEvent) =>
    beginTreeDrag(event, {
      target: (under, y) => dropAt(t, under, y),
      onStart: () => setDragging(t.id),
      onEnd: () => {
        setDragging(null);
        justDragged.current = true;
        setTimeout(() => (justDragged.current = false));
      },
    });
  const menuItems = (tag: MyTag | null): MenuItem[] => {
    if (!tag)
      return [
        {
          label: "New column…",
          onSelect: () => setAsk({ kind: "create", column: null }),
        },
        {
          label: `${edits.inComment ? "✓ " : ""}Add My Tags to comments`,
          onSelect: () => edits.setInComment(!edits.inComment),
        },
      ];
    const column = tag.parent_id === null;
    return [
      ...(column
        ? [
            {
              label: "New tag…",
              onSelect: () => setAsk({ kind: "create", column: tag }),
            },
          ]
        : []),
      { label: "Rename…", onSelect: () => setAsk({ kind: "rename", tag }) },
      {
        label: column ? "Delete column…" : "Delete tag…",
        danger: true,
        onSelect: () => setAsk({ kind: "delete", tag }),
      },
    ];
  };
  return (
    <>
      <div
        className="my-tags"
        data-tag-drop="end"
        title="Right-click to add a column. Drag tags and columns to reorder them."
        onContextMenu={(e) => onMenu(e, null)}
      >
        <div className="panel-heading" data-tag-drop="none">
          My Tags
        </div>
        {picked.length > 1 && view.kind === "my_tag" && (
          <div className="tag-match" data-tag-drop="none" title="Tracks with every picked tag, or with any of them. ⌘-click tags to pick more.">
            <span>{picked.length} tags · match</span>
            <div className="segmented compact" role="radiogroup" aria-label="Match">
              {([true, false] as const).map((all) => (
                <button
                  key={String(all)}
                  role="radio"
                  aria-checked={(view.all ?? true) === all}
                  className={(view.all ?? true) === all ? "on" : ""}
                  onClick={() => onSelect({ ...view, all })}
                >
                  {all ? "All" : "Any"}
                </button>
              ))}
            </div>
          </div>
        )}
        {tags.every((t) => t.parent_id == null) && (
          <p className="sidebar-empty">
            Your own tags, such as a mood or a part of the night, in columns. Right-click tracks to tag them, then click a tag here to see its tracks.
          </p>
        )}
        <ul className="tree">
          {columns.length === 0 && (
            <li>
              <button className="tree-item" style={{ paddingLeft: 26 }} onClick={() => setAsk({ kind: "create", column: null })}>
                <span className="tree-name">+ New column</span>
              </button>
            </li>
          )}
          {columns.map((column) => (
            <li key={column.id}>
              <button
                className={`tree-item${dragging === column.id ? " dragging" : ""}`}
                style={{ paddingLeft: 26 }}
                data-tag-drop={column.id}
                data-spring={open.has(column.id) ? undefined : ""}
                onMouseDown={(e) => beginDrag(column, e)}
                onClick={() => !justDragged.current && toggle(column.id)}
                onContextMenu={(e) => onMenu(e, column)}
              >
                <span className="tree-icon" aria-hidden>
                  {open.has(column.id) ? "▾" : "▸"}
                </span>
                <span className="tree-name">{column.name}</span>
              </button>
              {open.has(column.id) && (
                <ul>
                  {tags
                    .filter((t) => t.parent_id === column.id)
                    .map((t) => (
                      <li key={t.id}>
                        <button
                          className={`tree-item${picked.includes(t.id) ? " selected" : ""}${dragging === t.id ? " dragging" : ""}`}
                          style={{ paddingLeft: 40 }}
                          data-tag-drop={t.id}
                          data-track-drop="my_tag"
                          data-my-tag-id={t.id}
                          onMouseDown={(e) => beginDrag(t, e)}
                          onClick={(e) => !justDragged.current && pick(t.id, e.metaKey || e.ctrlKey)}
                          onContextMenu={(e) => onMenu(e, t)}
                        >
                          <span className="tree-icon" aria-hidden>
                            #
                          </span>
                          <span className="tree-name">{t.name}</span>
                          <span className="tree-count">{t.tracks}</span>
                        </button>
                      </li>
                    ))}
                  {!tags.some((t) => t.parent_id === column.id) && (
                    <li>
                      <button className="tree-item" style={{ paddingLeft: 40 }} onClick={() => setAsk({ kind: "create", column })}>
                        <span className="tree-name">+ New tag</span>
                      </button>
                    </li>
                  )}
                </ul>
              )}
            </li>
          ))}
        </ul>
      </div>
      {menu && <ContextMenu x={menu.x} y={menu.y} items={menuItems(menu.tag)} onClose={() => setMenu(null)} />}
      {ask && ask.kind !== "delete" && (
        <Dialog
          title={
            ask.kind === "rename"
              ? `Rename "${ask.tag.name}"`
              : ask.column
                ? `New tag in ${ask.column.name}`
                : "New My Tag column"
          }
          initial={ask.kind === "rename" ? ask.tag.name : ""}
          confirmLabel={ask.kind === "rename" ? "Rename" : "Create"}
          onCancel={() => setAsk(null)}
          onSubmit={(name) => {
            setAsk(null);
            if (!name.trim()) return;
            if (ask.kind === "rename") edits.rename(ask.tag.id, name);
            else {
              edits.create(name, ask.column?.id ?? null);
              if (ask.column) setOpen((o) => new Set([...o, ask.column!.id]));
            }
          }}
        />
      )}
      {ask?.kind === "delete" && (
        <Dialog
          title={`Delete "${ask.tag.name}"?`}
          message={
            ask.tag.parent_id === null
              ? "The column goes with all its tags, and they come off your tracks. The tracks stay."
              : "It comes off your tracks. The tracks stay."
          }
          confirmLabel="Delete"
          danger
          onCancel={() => setAsk(null)}
          onSubmit={() => {
            setAsk(null);
            edits.remove(ask.tag.id);
          }}
        />
      )}
    </>
  );
}

/** Play history brought home from sticks, newest first; closed until opened. */
function HistoryTree({
  histories,
  view,
  onSelect,
}: {
  histories: HistorySession[];
  view: View;
  onSelect: (view: View) => void;
}) {
  const [open, setOpen] = useState(true);
  return (
    <ul className="tree">
      <li>
        <button
          className="tree-item"
          style={{ paddingLeft: 26 }}
          title="What was played from your sticks, brought home when they're plugged in"
          onClick={() => setOpen(!open)}
        >
          <span className="tree-icon" aria-hidden>
            {open ? "▾" : "▸"}
          </span>
          <span className="tree-name">History</span>
        </button>
        {open && (
          <ul>
            {histories.map((h) => (
              <li key={h.id}>
                <button
                  className={`tree-item${view.kind === "history" && view.id === h.id ? " selected" : ""}`}
                  style={{ paddingLeft: 40 }}
                  title={`${h.name} on ${h.source}`}
                  onClick={() => onSelect({ kind: "history", id: h.id })}
                >
                  <span className="tree-icon" aria-hidden>
                    ◷
                  </span>
                  <span className="tree-name">{historyName(h)}</span>
                  <span className="tree-count">{h.plays}</span>
                </button>
              </li>
            ))}
          </ul>
        )}
      </li>
    </ul>
  );
}

/** "12 Dec 2026 · WALTER": the day it was played, if the player named it by
 *  date ("HISTORY 2026-12-07 (8)"), or came home; and from which stick. */
export function historyName(h: HistorySession): string {
  const played = /(\d{4})-(\d\d)-(\d\d)/.exec(h.name);
  const day = played ? new Date(+played[1], +played[2] - 1, +played[3]) : new Date(h.imported_at);
  const date = day.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
  return `${date} · ${h.source}`;
}

/** The "History" folder under a stick: the play histories its players recorded. */
const HISTORY_FOLDER = -1;

function UsbTree({
  library,
  path,
  view,
  onSelect,
  onMenu,
  onMove,
}: {
  library: UsbLibrary;
  path: string;
  view: View;
  onSelect: (view: View) => void;
  onMenu: (e: React.MouseEvent, playlist: UsbPlaylist | null) => void;
  onMove: (id: number, parent: number | null, position: number | null) => void;
}) {
  const [dragging, setDragging] = useState<number | null>(null);
  // Dragging a stick playlist: above or below a row, into a folder (its
  // middle, or the bottom of an open one), or onto the stick's own row for
  // the end of the top level.
  const beginDrag = (p: UsbPlaylist, event: React.MouseEvent) =>
    beginTreeDrag(event, {
      target: (under, y): TreeDrop | null => {
        const el = under?.closest<HTMLElement>("[data-stick-drop]");
        if (!el || el.dataset.devicePath !== path) return null;
        if (el.dataset.stickDrop === "root") return { el, mark: "into", drop: () => onMove(p.id, null, null) };
        const onto = library.playlists.find((x) => x.id === Number(el.dataset.stickDrop));
        const li = el.closest("li");
        if (!onto || !li || onto.id === p.id) return null;
        let mark = rowZone(el, y, onto.is_folder);
        if (onto.is_folder && mark === "after" && !collapsed.has(onto.id)) mark = "into";
        if (mark === "into") return { el, mark, drop: () => onMove(p.id, onto.id, null) };
        const siblings = library.playlists.filter((x) => x.parent_id === onto.parent_id && x.id !== p.id);
        const at = siblings.indexOf(onto) + (mark === "after" ? 1 : 0);
        return { el: li, mark, drop: () => onMove(p.id, onto.parent_id, at) };
      },
      onStart: () => setDragging(p.id),
      onEnd: () => setDragging(null),
    });
  const [collapsed, setCollapsed] = useState<Set<number>>(new Set([HISTORY_FOLDER]));
  const toggle = (id: number) =>
    setCollapsed((c) => {
      const next = new Set(c);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  // The stick's own "All tracks" playlist, hidden behind this row: tracks
  // dropped on the row go into it (and so onto the stick).
  const allId = library.playlists.find((p) => isStickAllTracks(p, library.tracks))?.id;
  const allTracks = (
    <li>
      <button
        className={`tree-item${view.kind === "device" && !view.history && view.playlist === null ? " selected" : ""}`}
        style={{ paddingLeft: 12 + 14 }}
        title="Every track on the stick"
        data-track-drop={allId === undefined ? undefined : "device-playlist"}
        data-playlist-id={allId}
        data-device-path={path}
        onContextMenu={(e) => onMenu(e, null)}
        onClick={() => onSelect({ kind: "device", path, playlist: null })}
      >
        <span className="tree-icon" aria-hidden>
          ♪
        </span>
        <span className="tree-name">All tracks</span>
        <span className="tree-count">{library.tracks.length.toLocaleString()}</span>
      </button>
    </li>
  );
  const level = (parent: number | null, depth: number): React.ReactNode => (
    <ul>
      {library.playlists
        .filter((p) => p.parent_id === parent && !isStickAllTracks(p, library.tracks))
        .map((p) => {
          const open = p.is_folder && !collapsed.has(p.id);
          const selected = view.kind === "device" && !view.history && view.playlist === p.id;
          return (
            <li key={p.id}>
              <button
                className={`tree-item${selected ? " selected" : ""}${dragging === p.id ? " dragging" : ""}`}
                style={{ paddingLeft: 12 + depth * 14 }}
                title={p.name}
                data-stick-drop={p.id}
                data-spring={p.is_folder && !open ? "" : undefined}
                onMouseDown={(e) => beginDrag(p, e)}
                data-track-drop={p.is_folder ? undefined : "device-playlist"}
                data-playlist-id={p.id}
                data-device-path={path}
                onContextMenu={(e) => onMenu(e, p)}
                onClick={() => (p.is_folder ? toggle(p.id) : onSelect({ kind: "device", path, playlist: p.id }))}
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
  const historyOpen = !collapsed.has(HISTORY_FOLDER);
  return (
    <>
      <ul>{allTracks}</ul>
      {level(null, 1)}
      {library.histories.length > 0 && (
        <ul>
          <li>
            <button
              className="tree-item"
              style={{ paddingLeft: 26 }}
              title="Tracks played from this stick, as the players recorded them"
              onClick={() => toggle(HISTORY_FOLDER)}
            >
              <span className="tree-icon" aria-hidden>
                {historyOpen ? "▾" : "▸"}
              </span>
              <span className="tree-name">History</span>
            </button>
            {historyOpen && (
              <ul>
                {library.histories.map((h) => (
                  <li key={h.id}>
                    <button
                      className={`tree-item${view.kind === "device" && view.history && view.playlist === h.id ? " selected" : ""}`}
                      style={{ paddingLeft: 40 }}
                      title={h.name}
                      onClick={() => onSelect({ kind: "device", path, playlist: h.id, history: true })}
                    >
                      <span className="tree-icon" aria-hidden>
                        ◷
                      </span>
                      <span className="tree-name">{h.name}</span>
                      <span className="tree-count">{h.track_ids.length}</span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </li>
        </ul>
      )}
    </>
  );
}

/** "+ New": opens a menu of what can be created here; the tip shows on hover. */
function NewButton({ tip, onOpen }: { tip: string; onOpen: (x: number, y: number) => void }) {
  return (
    <button
      className="heading-action new-button"
      data-tip={tip}
      aria-label={tip}
      onMouseDown={(e) => e.stopPropagation()}
      onClick={(e) => {
        e.stopPropagation();
        const rect = e.currentTarget.getBoundingClientRect();
        onOpen(rect.left, rect.bottom + 4);
      }}
    >
      + New
    </button>
  );
}
