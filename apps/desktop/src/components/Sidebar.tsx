import { useMemo, useState } from "react";
import type { Device, Playlist, UsbLibrary } from "../api";

export type View =
  | { kind: "collection" }
  | { kind: "playlist"; id: number }
  /** A USB stick: all its tracks (playlist null) or one of its playlists. */
  | { kind: "device"; path: string; playlist: number | null };

interface Props {
  playlists: Playlist[];
  trackCount: number;
  devices: Device[];
  /** The open stick's contents, once read. */
  usb: { path: string; library: UsbLibrary } | null;
  view: View;
  onSelect: (view: View) => void;
  footer: React.ReactNode;
}

export function Sidebar({ playlists, trackCount, devices, usb, view, onSelect, footer }: Props) {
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

  const toggle = (id: number) =>
    setCollapsed((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const renderLevel = (parent: number | null, depth: number): React.ReactNode =>
    (children.get(parent) ?? []).map((p) => {
      const isFolder = p.kind === "folder";
      const open = isFolder && !collapsed.has(p.id);
      const selected = view.kind === "playlist" && view.id === p.id;
      return (
        <li key={p.id}>
          <button
            className={`tree-item${selected ? " selected" : ""}`}
            style={{ paddingLeft: 12 + depth * 14 }}
            onClick={() => (isFolder ? toggle(p.id) : onSelect({ kind: "playlist", id: p.id }))}
            title={p.name}
          >
            <span className="tree-icon" aria-hidden>
              {isFolder ? (open ? "▾" : "▸") : p.kind === "smart" ? "✦" : "♪"}
            </span>
            <span className="tree-name">{p.name}</span>
            {!isFolder && <span className="tree-count">{p.track_count}</span>}
          </button>
          {open && <ul>{renderLevel(p.id, depth + 1)}</ul>}
        </li>
      );
    });

  return (
    <nav className="sidebar">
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
        <div className="sidebar-heading">Playlists</div>
        {playlists.length === 0 ? (
          <p className="sidebar-empty">No playlists yet.</p>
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
