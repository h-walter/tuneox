import { useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  loadAllTracks,
  onLibraryChanged,
  onProgress,
  run,
  type Device,
  type HistorySession,
  type MyTag,
  type AddFilesReport,
  type ImportReport,
  type Playlist,
  type Progress,
  type UsbLibrary,
  type MissingFile,
  type DuplicateGroup,
  type TrackColor,
} from "./api";
import {
  ISSUE_COMMANDS,
  formatLength,
  itemKey,
  matcher,
  reorderTarget,
  sortItems,
  toRow,
  isLowQuality,
  trackIssues,
  combineTagTracks,
  PLAYLIST_COLORS,
  viewTags,
  type ColumnId,
  type Issue,
  type Item,
  type Sort,
  type TrackRow,
} from "./model";
import { EditTracks, type TrackChanges } from "./components/EditTracks";
import {
  Sidebar,
  historyName,
  isStickAllTracks,
  type DeviceEdits,
  type MyTagEdits,
  type PlaylistEdits,
  type View,
} from "./components/Sidebar";
import { TrackTable } from "./components/TrackTable";
import { Explorer } from "./components/Explorer";
import { TrackDetail } from "./components/TrackDetail";
import { DualPlayer } from "./components/decks/DualPlayer";
import { ExportDialog, exportSummary } from "./components/ExportDialog";
import { describeBusy, stickName, useBusy } from "./busy";
import { AiPanel } from "./components/AiPanel";
import { ReviewDialog } from "./components/ReviewDialog";
import { MissingFilesDialog } from "./components/MissingFilesDialog";
import { DuplicatesDialog } from "./components/DuplicatesDialog";
import { EditModeDialog } from "./components/EditModeDialog";
import { AnalysisSettingsDialog } from "./components/AnalysisSettingsDialog";
import { SmartPlaylistDialog } from "./components/SmartPlaylistDialog";
import { Splitter } from "./components/Splitter";
import { ContextMenu, Dialog, NamePrompt, Toasts, type MenuItem } from "./components/decks/Overlays";
import { store } from "./decks/store";
import { toast, toastError } from "./decks/toast";
import { previewSkip, previewToggle } from "./decks/preview";
import { isTextEntry } from "./decks/keymap";
import { closeDialogOnEscape, dialogOpen } from "./dialogs";
import { onUndone, pushStickUndo, pushUndo, undoLast } from "./undo";
import { forgetThumbnail, refreshThumbnailMarks } from "./decks/thumbnails";
import { onTracksEdited, trackData, tracksEdited } from "./decks/trackData";
import { onStickSaved, rememberStickTracks, saveStickEdits } from "./stickEdits";
import { forgetArtwork, PlaylistArtwork } from "./components/Artwork";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  copyCues,
  loadToFreeDeck,
  loadTrack,
  setAutoCue,
  setHotCueAutoLoad,
  setQuantizeValue,
  setSmartCue,
  setSyncPhase,
  refreshDecks,
} from "./decks/actions";
import { AUTO_CUE_LEVELS, DECKS, type AutoCue, type DeckId } from "./decks/types";

const AUTO_CUE_NEXT: Record<AutoCue, AutoCue> = { off: "first_beat", first_beat: "memory_cue", memory_cue: "first_sound", first_sound: "off" };
const AUTO_CUE_LABEL: Record<AutoCue, string> = {
  off: "Auto Cue",
  first_beat: "Auto Cue: beat",
  memory_cue: "Auto Cue: memory",
  first_sound: "Auto Cue: sound",
};
import { beginTrackDrag, dropAt, dropTracks, endDrag, fileDropPoint, setTrackDropHandler, showDrag } from "./decks/drag";
import { samplerStore } from "./decks/sampler";
import { useDeckEngine, useSettings } from "./decks/hooks";
import { useDeckKeys } from "./decks/keyboard";
import { settings as deckSettings, type QuantizeValue } from "./decks/settings";
import type { WaveformStyle } from "./decks/types";
import { BackupIcon, ExportIcon, ImportIcon, KeyboardIcon, PlusIcon, SpeakerIcon } from "./components/icons";
import { AudioDialog } from "./components/AudioDialog";
import { KeyboardDialog } from "./components/KeyboardDialog";
import "./App.css";
import "./decks.css";

const STYLES: [WaveformStyle, string][] = [
  ["blue", "BLUE"],
  ["rgb", "RGB"],
  ["three_band", "3BAND"],
];

/** rekordbox's "Quantize Beat Value" choices. */
const QUANTIZE_LABELS: [QuantizeValue, string][] = [
  [0.125, "1/8"],
  [0.25, "1/4"],
  [0.5, "1/2"],
  [1, "1"],
];

/** Where files from Finder were dropped: on a deck, or on a drop target. */
type FileDrop = { deck: DeckId | null; target?: DOMStringMap };

type Loading = { loaded: number; total: number } | null;

/** "3 tracks (9 files)" for a stick delete's result. */
function tracksDeleted(r: { tracks: number; files: number }): string {
  return `${r.tracks} ${r.tracks === 1 ? "track" : "tracks"} (${r.files} ${r.files === 1 ? "file" : "files"})`;
}

export default function App() {
  const [tracks, setTracks] = useState<Map<number, TrackRow>>(new Map());
  const [loading, setLoading] = useState<Loading>({ loaded: 0, total: 0 });
  const [playlists, setPlaylists] = useState<Playlist[]>([]);
  const [view, setView] = useState<View>({ kind: "collection" });
  const [playlistIds, setPlaylistIds] = useState<number[] | null>(null);
  const playlistIdsRef = useRef(playlistIds);
  playlistIdsRef.current = playlistIds;
  const [query, setQuery] = useState("");
  const deferredQuery = useDeferredValue(query);
  const [sort, setSort] = useState<Sort | null>(null);
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [selectedKeys, setSelectedKeys] = useState<Set<string>>(new Set());
  const [error, setError] = useState<string | null>(null);
  const [importing, setImporting] = useState<Progress | "starting" | null>(null);
  const [lastImport, setLastImport] = useState<ImportReport | null>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  // EDIT mode open on a track.
  const [editMode, setEditMode] = useState<{ id: number; title: string } | null>(null);
  /** Tracks waiting on the Analyze dialog. */
  const [analysisSettings, setAnalysisSettings] = useState<number[] | null>(null);
  /** For the open track menu: how many of the chosen tracks have each My Tag. */
  const [menuTags, setMenuTags] = useState<Map<number, number> | null>(null);
  const [ask, setAsk] = useState<
    | { kind: "new"; trackIds: number[] }
    | { kind: "dupes"; playlist: Playlist; trackIds: number[]; dupes: number }
    | null
  >(null);
  const closeMenu = useCallback(() => setMenu(null), []);
  const [devices, setDevices] = useState<Device[]>([]);
  const [usb, setUsb] = useState<{
    path: string;
    library: UsbLibrary;
    /** The stick's own ID of each track, by its ID in the library, which is what the window uses. */
    stickIds: Map<number, number>;
  } | null>(null);
  /** The stick whose playlists show in the sidebar, whatever list is open. */
  const [openStick, setOpenStick] = useState<string | null>(null);
  /** Export to USB is open, on this stick (null: the first one). */
  const [exporting, setExporting] = useState<{ path: string | null } | null>(null);
  /** A folder just made, for the sidebar to show. */
  const [revealed, setRevealed] = useState<{ id: number } | null>(null);
  // Change sets an agent staged for review.
  const [staged, setStaged] = useState(0);
  const [reviewing, setReviewing] = useState(false);
  // Tracks whose file isn't where the library says, checked on each load.
  const [missing, setMissing] = useState<MissingFile[]>([]);
  const [relocating, setRelocating] = useState(false);
  // Duplicate tracks and playlists, checked on each load.
  const [dupes, setDupes] = useState<{ tracks: DuplicateGroup[]; playlists: number[][] }>({ tracks: [], playlists: [] });
  const [deduping, setDeduping] = useState(false);
  const [smart, setSmart] = useState<{ parent: number | null } | { playlist: Playlist } | null>(null);
  const refreshDupes = () =>
    Promise.all([api.duplicateTracks(), api.duplicatePlaylists()]).then(
      ([tracks, playlists]) => setDupes({ tracks, playlists }),
      () => {},
    );
  const [aiOpen, setAiOpen] = useState(() => localStorage.getItem("ai-open") === "1");
  const refreshStaged = useCallback(async () => {
    const { change_sets } = await run<{ change_sets: unknown[] }>("list_change_sets", { status: "staged" });
    setStaged(change_sets.length);
  }, []);
  useEffect(() => {
    refreshStaged().catch(() => {});
  }, [refreshStaged]);
  // Bumped after an export so an open stick is read again.
  const [stickVersion, setStickVersion] = useState(0);
  const busy = useBusy();
  const decks = useSettings();
  useDeckEngine();
  useDeckKeys();

  const [trash, setTrash] = useState<TrackRow[]>([]);
  const refreshTrash = useCallback(async () => setTrash((await api.listTrash()).map(toRow)), []);
  const [histories, setHistories] = useState<HistorySession[]>([]);
  const refreshHistory = useCallback(async () => setHistories(await api.listHistory()), []);
  const [myTags, setMyTags] = useState<MyTag[]>([]);
  // "Add My Tags to comments": tag edits then change comments too, so the
  // tracks are read again with the tags.
  const [tagsInComment, setTagsInComment] = useState(false);
  const tagsInCommentRef = useRef(false);
  tagsInCommentRef.current = tagsInComment;
  const reloadRef = useRef<() => void>(() => {});
  const refreshMyTags = useCallback(async () => {
    setMyTags(await api.listMyTags());
    if (tagsInCommentRef.current) reloadRef.current();
  }, []);

  const [detailVersion, setDetailVersion] = useState(0);
  // A track's library data changed (cues, grid, tags): read it again
  // wherever it shows.
  useEffect(
    () =>
      onTracksEdited(async (ids) => {
        saveStickEdits(ids);
        ids.forEach((id) => trackData.refresh(id));
        refreshThumbnailMarks(ids);
        setDetailVersion((v) => v + 1);
        const fresh = await Promise.all(ids.map((id) => api.track(id).catch(() => null)));
        setTracks((current) => {
          const next = new Map(current);
          for (const d of fresh) if (d && next.has(d.track.id)) next.set(d.track.id, toRow(d.track));
          return next;
        });
      }),
    [],
  );
  // Set once pollAnalysis exists, for the outside-edit listener above it.
  const pollRef = useRef(() => {});
  const load = useCallback(async () => {
    setLoading({ loaded: 0, total: 0 });
    // Anything may have changed: the decks, thumbnails, artwork, the detail
    // pane and the open view read it again too.
    trackData.refreshAll();
    refreshThumbnailMarks();
    forgetArtwork();
    setDetailVersion((v) => v + 1);
    setView((v) => ({ ...v }));
    try {
      setPlaylists(await api.playlists());
      refreshTrash();
      refreshHistory();
      api.missingFiles().then(setMissing, () => {});
      refreshDupes();
      api.listMyTags().then(setMyTags, () => {}); // not refreshMyTags: it may read the tracks again too
      const next = new Map<number, TrackRow>();
      await loadAllTracks((page, loaded, total) => {
        for (const track of page) next.set(track.id, toRow(track));
        setTracks(new Map(next));
        setLoading(loaded < total ? { loaded, total } : null);
      });
      setLoading(null);
    } catch (e) {
      setError(String(e));
      setLoading(null);
    }
  }, [refreshTrash, refreshHistory, refreshMyTags]);

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    const unlisten = onProgress((p) => p.command === "import_rekordbox" && setImporting(p));
    return () => {
      unlisten.then((stop) => stop());
    };
  }, []);

  // Track warnings: measured quality and dismissed warnings, by track.
  const [issueData, setIssueData] = useState({
    quality: new Map<number, number | null>(),
    dismissed: new Map<number, Set<string>>(),
  });
  const loadIssues = useCallback(async () => {
    const r = await api.listTrackIssues();
    const dismissed = new Map<number, Set<string>>();
    for (const d of r.dismissed) dismissed.set(d.track_id, (dismissed.get(d.track_id) ?? new Set()).add(d.issue));
    setIssueData({ quality: new Map(r.quality.map((q) => [q.track_id, q.cutoff_hz ?? null])), dismissed });
  }, []);
  useEffect(() => {
    loadIssues().catch(() => {});
  }, [loadIssues]);
  const issuesFor = useCallback(
    (row: TrackRow): { active: Issue[]; dismissed: Issue[] } => {
      const all = trackIssues(row, issueData.quality.get(row.id));
      const gone = issueData.dismissed.get(row.id);
      return { active: all.filter((i) => !gone?.has(i.id)), dismissed: all.filter((i) => gone?.has(i.id)) };
    },
    [issueData],
  );
  const toggleIssues = useCallback(
    async (row: TrackRow) => {
      const { active, dismissed } = issuesFor(row);
      const restore = active.length === 0;
      await api
        .dismissTrackIssues([row.id], (restore ? dismissed : active).map((i) => i.id), restore)
        .catch((e) => setError(`Couldn't change the warning: ${e}`));
      await loadIssues().catch(() => {});
    },
    [issuesFor, loadIssues],
  );

  // An agent or the CLI changed the library through this app: reload it and
  // the open playlist, once the burst of changes settles.
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const unlisten = onLibraryChanged((command) => {
      if (ISSUE_COMMANDS.has(command)) {
        loadIssues().catch(() => {});
        return;
      }
      if (command === "analyze_tracks") pollRef.current();
      clearTimeout(timer);
      timer = setTimeout(async () => {
        load();
        loadIssues().catch(() => {}); // a fresh grid clears stale_grid
        refreshStaged().catch(() => {});
        setView((v) => ({ ...v }));
        if (command === "stage_changes") {
          toast("An agent has changes for you to review", { label: "Review", run: () => setReviewing(true) });
          return;
        }
        // Offer to undo it: every outside edit is recorded in the core. Not
        // when the last command made no edit (the newest is an older one).
        const [edit] = await api.listEdits(1).catch(() => []);
        if (!edit || edit.undone || edit.command !== command) return;
        const what = edit.command.replace(/_/g, " ");
        toast(`Changed from outside TuneOx: ${what}`, {
          label: "Undo",
          run: async () => {
            try {
              await api.undoEdit(edit.id);
              toast(`Undone: ${what}`);
              load();
              setView((v) => ({ ...v }));
            } catch (e) {
              toastError(e);
            }
          },
        });
      }, 300);
    });
    return () => {
      clearTimeout(timer);
      unlisten.then((stop) => stop());
    };
  }, [load, loadIssues, refreshStaged]);

  // Playlist, history and My Tag contents come from the core; everything else is local.
  useEffect(() => {
    if (view.kind !== "playlist" && view.kind !== "history" && view.kind !== "my_tag" && view.kind !== "tag_list") {
      setPlaylistIds(null);
      return;
    }
    let current = true;
    setPlaylistIds(null);
    (view.kind === "playlist"
      ? api.playlistTrackIds(view.id)
      : view.kind === "history"
        ? api.historyTrackIds(view.id)
        : view.kind === "my_tag"
          ? Promise.all(viewTags(view).map(api.myTagTrackIds)).then((lists) => combineTagTracks(lists, view.all ?? true))
          : api.tagListIds()
    )
      .then((ids) => current && setPlaylistIds(ids))
      .catch((e) => current && setError(String(e)));
    return () => {
      current = false;
    };
  }, [view]);

  // Playlist edits: each refreshes the tree (counts change) and the open playlist.
  const openPlaylist = view.kind === "playlist" ? view.id : null;
  const openPlaylistRef = useRef(openPlaylist);
  openPlaylistRef.current = openPlaylist;
  // Only plain playlists take hand-ordered tracks; smart ones are rules.
  const editablePlaylist = playlists.some((p) => p.id === openPlaylist && p.kind === "playlist");
  /** The open stick playlist (not a history), whose entries can be removed. */
  const stickPlaylist =
    view.kind === "device" && !view.history && view.playlist !== null ? { path: view.path, id: view.playlist } : null;
  const reorderable = editablePlaylist && !sort && !deferredQuery;
  // Smart playlists follow the tracks and their tags: a track added, retagged
  // or analysed may belong in others now, and bring or empty one.
  const playlistsRef = useRef(playlists);
  playlistsRef.current = playlists;
  useEffect(() => {
    if (!playlistsRef.current.some((p) => p.kind === "smart" || p.group_by)) return;
    const timer = setTimeout(async () => {
      const all = await api.playlists().catch(() => null);
      if (!all) return;
      setPlaylists(all);
      const open = openPlaylistRef.current;
      if (open === null) return;
      const now = all.find((p) => p.id === open);
      if (!now) return setView({ kind: "collection" });
      if (now.kind !== "smart") return;
      const ids = await api.playlistTrackIds(open).catch(() => null);
      if (ids && openPlaylistRef.current === open) setPlaylistIds(ids);
    }, 200);
    return () => clearTimeout(timer);
  }, [tracks, myTags]);
  const afterEdit = useCallback(
    async (tracksOf?: { playlist: { id: number }; track_ids: number[] }) => {
      if (tracksOf && tracksOf.playlist.id === openPlaylist) setPlaylistIds(tracksOf.track_ids);
      setPlaylists(await api.playlists());
    },
    [openPlaylist],
  );
  const attempt = useCallback(
    <T,>(edit: Promise<T>) =>
      edit.catch((e) => {
        setError(String(e));
        return null;
      }),
    [],
  );
  const edits: PlaylistEdits = {
    create: async (parent, folder, name) => {
      const created = await attempt(api.createPlaylist(name ?? (folder ? "New folder" : "New playlist"), parent, folder));
      await afterEdit();
      if (created) pushUndo(`Created ${created.name}`, ["create_playlist"]);
      return created?.id ?? null;
    },
    rename: (id, name) => {
      attempt(api.renamePlaylist(id, name)).then((r) => {
        afterEdit();
        if (r) pushUndo(`Renamed to "${name}"`, ["rename_playlist"]);
      });
    },
    setColor: async (ids, color) => {
      for (const id of ids) if ((await attempt(api.setPlaylistColor(id, color))) === null) break;
      await afterEdit();
      pushUndo(color ? "Coloured playlist" : "Cleared playlist colour", ["set_playlist_color"]);
    },
    move: async (ids, target) => {
      try {
        if (target !== "top" && "into" in target) {
          for (const id of ids) await api.movePlaylist(id, target.into, null);
        } else {
          // Each goes to the front (or just before or after the target), last one first,
          // so they end up in their original order.
          for (const id of [...ids].reverse()) {
            if (target === "top") {
              await api.movePlaylist(id, null, 0);
              continue;
            }
            const list = await api.playlists();
            const after = "after" in target;
            const onto = list.find((p) => p.id === (after ? target.after : target.before));
            const me = list.find((p) => p.id === id);
            if (!onto || !me) continue;
            // Moving out of the same folder first shifts later siblings up.
            const shift = me.parent_id === onto.parent_id && me.position < onto.position ? 1 : 0;
            await api.movePlaylist(id, onto.parent_id, onto.position + (after ? 1 : 0) - shift);
          }
        }
      } catch (e) {
        setError(String(e));
      }
      await afterEdit();
      pushUndo(ids.length === 1 ? "Moved playlist" : `Moved ${ids.length} items`, ["move_playlist"]);
    },
    remove: async (ids) => {
      const name = playlists.find((p) => p.id === ids[0])?.name;
      for (const id of ids) if ((await attempt(api.deletePlaylist(id))) === null) break;
      const remaining = await api.playlists();
      setPlaylists(remaining);
      if (openPlaylist !== null && !remaining.some((p) => p.id === openPlaylist)) setView({ kind: "collection" });
      // Its tracks stay in the collection, which holds every track: only
      // deleting them from the collection sends them to the Trash.
      const what = ids.length === 1 ? `"${name}"` : `${ids.length} items`;
      pushUndo(`Deleted ${what}`, ["delete_playlist"]);
    },
    merge: async (ids, name) => {
      const merged = await attempt(api.mergePlaylists(ids, name));
      await afterEdit();
      if (merged) pushUndo(`Merged into "${name}"`, ["merge_playlists"]);
      return merged?.playlist.id ?? null;
    },
    group: async (field, options) => {
      const r = await attempt(api.groupIntoPlaylists(field, options));
      if (!r) return;
      setPlaylists(await api.playlists());
      setRevealed({ id: r.folder_id });
      const by = field === "bpm" ? "BPM" : field;
      pushUndo(r.existed ? `Smart playlists by ${by} brought up to date` : `Smart playlists by ${by}: ${r.playlists} made`, [
        "group_into_playlists",
      ]);
    },
  };

  // Tracks that are only on a stick are copied to this Mac (into the
  // collection) before they go into a Mac playlist.
  const toMac = async (ids: number[]) => {
    const away = [...new Set(ids.filter((id) => !tracks.has(id)))];
    if (away.length === 0 || !usb) return ids;
    toast("Copying from the stick…");
    const copies = await attempt(api.copyUsbTracks(usb.path, away));
    if (!copies) return null;
    await load();
    const map = new Map(away.map((id, i) => [id, copies[i]]));
    return ids.map((id) => map.get(id) ?? id);
  };

  // Adding tracks to a playlist: asks first when some are already in it.
  // `note` goes after what was added, e.g. files that couldn't be read.
  const addTracks = async (playlistId: number, given: number[], skipCheck = false, note = "") => {
    const playlist = playlists.find((p) => p.id === playlistId);
    if (!playlist) return;
    // Already checked: tracks just added here or copied off the stick, which
    // `tracks` may not list yet.
    const trackIds = skipCheck ? given : await toMac(given);
    if (!trackIds) return;
    const existing = await attempt(api.playlistTrackIds(playlistId));
    if (existing === null) return;
    if (!skipCheck) {
      const have = new Set(existing);
      const dupes = trackIds.filter((id) => have.has(id)).length;
      if (dupes > 0) {
        setAsk({ kind: "dupes", playlist, trackIds, dupes });
        return;
      }
    }
    const r = await attempt(api.addToPlaylist(playlistId, trackIds));
    if (!r) return;
    afterEdit(r);
    const n = trackIds.length;
    pushUndo(`Added ${n} ${n === 1 ? "track" : "tracks"} to "${playlist.name}"${note}`, ["add_to_playlist"]);
  };
  const addTracksRef = useRef(addTracks);
  addTracksRef.current = addTracks;
  const newPlaylistWith = async (name: string, given: number[]) => {
    const trackIds = await toMac(given);
    if (!trackIds) return;
    const created = await attempt(api.createPlaylist(name, null, false));
    if (!created) return;
    const r = await attempt(api.addToPlaylist(created.id, trackIds));
    await afterEdit(r ?? undefined);
    pushUndo(`Created "${name}"`, ["add_to_playlist", "create_playlist"]);
  };

  // Stick playlist edits patch the stick's export.pdb, then re-read the stick.
  const stickEdit = useCallback(
    <T,>(edit: Promise<T>) =>
      attempt(edit).then((r) => {
        setStickVersion((v) => v + 1);
        return r;
      }),
    [attempt],
  );
  /** The last stick edit gave tracks on it their missing analysis. */
  const stickFilledIn = useRef(false);
  /** A stick edit, undone by putting the stick's previous export.pdb back. */
  const stickStep = <T,>(path: string, label: string | ((r: T) => string), edit: Promise<T>) =>
    // Wrapped: some edits answer with nothing, which isn't a failure.
    stickEdit(edit.then((r) => ({ r }))).then((done) => {
      if (!done) return null;
      pushStickUndo(typeof label === "string" ? label : label(done.r), () => api.undoDeviceEdit(path));
      return done.r;
    });
  const deviceEdits: DeviceEdits = {
    create: (path, parent, folder, name) =>
      stickStep(path, `Created "${name}" on the stick`, api.createDevicePlaylist(path, name, parent, folder)),
    rename: (path, id, name) => stickStep(path, `Renamed to "${name}"`, api.renameDevicePlaylist(path, id, name)),
    group: (path, field) => {
      stickStep(
        path,
        (r) => `Grouped by ${field === "bpm" ? "BPM" : field} on the stick: ${r.playlists} playlists`,
        api.groupIntoPlaylists(field, { path }),
      );
      setView((v) => (v.kind === "device" && v.path === path && !v.history ? { ...v, playlist: null } : v));
    },
    move: (path, id, parent, position) =>
      stickStep(path, "Moved playlist on the stick", api.moveDevicePlaylist(path, id, parent, position)),
    remove: (path, id, withTracks) => {
      const name = usb?.library.playlists.find((p) => p.id === id)?.name ?? "playlist";
      if (withTracks) {
        // Audio is deleted too, so there's no undo.
        stickEdit(api.deleteDevicePlaylist(path, id, true)).then((r) => r && toast(`Deleted "${name}" and ${tracksDeleted(r)}`));
      } else {
        stickStep(path, `Deleted "${name}" from the stick`, api.deleteDevicePlaylist(path, id));
      }
      setView((v) => (v.kind === "device" && v.path === path && !v.history && v.playlist === id ? { ...v, playlist: null } : v));
    },
    clear: (path) => {
      stickEdit(api.clearDevice(path)).then((r) => r && toast(`Cleared the stick: ${tracksDeleted(r)}`));
      setView((v) => (v.kind === "device" && v.path === path && !v.history ? { ...v, playlist: null } : v));
    },
    importAll: async (path) => {
      const name = path.split("/").pop();
      toast(`Importing ${name}…`);
      const r = await attempt(api.importUsbLibrary(path));
      if (!r) return;
      await load();
      const songs = r.home.tracks_added ? `, ${r.home.tracks_added} new songs copied to this Mac` : "";
      const skipped = r.skipped_entries ? ` · ${r.skipped_entries} entries skipped` : "";
      toast(`${name}: ${r.playlists} playlists in ${r.folders + 1} folders${songs}${skipped}`);
    },
    backup: async (path) => {
      const r = await attempt(api.backupUsb(path));
      if (r) toast(`Backed up ${r.stick_name}: ${r.files} files, ${(r.bytes / 1e6).toFixed(1)} MB`);
    },
    backups: () => api.usbBackups(),
    restore: async (path, backup, force) => {
      const r = await stickEdit(api.restoreUsb(backup.path, path, force));
      if (r) toast(`Restored ${backup.stick_name}'s library: ${r.files} files`);
    },
  };
  const addToStick = useCallback(
    async (path: string, id: number, trackIds: number[], note = "") => {
      // Shown in the playlist at once; the copy carries on behind it. Not
      // the stick's All tracks: with ids its track list doesn't have yet it
      // would stop being recognised and show as a second playlist.
      setUsb((u) =>
        u?.path === path && !u.library.playlists.some((p) => p.id === id && isStickAllTracks(p, u.library.tracks))
          ? {
              ...u,
              library: {
                ...u.library,
                playlists: u.library.playlists.map((p) =>
                  p.id === id ? { ...p, track_ids: [...p.track_ids, ...trackIds] } : p,
                ),
              },
            }
          : u,
      );
      const r = await stickEdit(api.addToDevicePlaylist(path, id, trackIds));
      if (!r) return;
      const stick = devices.find((d) => d.path === path)?.name ?? "the stick";
      const n = (k: number) => `${k} ${k === 1 ? "track" : "tracks"}`;
      const parts = [r.added ? `Added ${n(r.added)} to ${stick}` : `Nothing new for ${stick}`];
      if (r.already_there) parts.push(`${n(r.already_there)} already on it`);
      if (r.filled_in) stickFilledIn.current = true;
      if (r.filled_in) parts.push(`filled in the missing waveform, BPM or key of ${n(r.filled_in)}`);
      if (r.missing.length) parts.push(`${r.missing.length} missing their audio file`);
      if (r.added) pushStickUndo(parts.join(" · ") + note, () => api.undoDeviceEdit(path));
      else toast(parts.join(" · ") + note);
    },
    [stickEdit, devices],
  );

  // A track dropped on a sidebar playlist is added to its end; dropped on a row
  // of the open playlist it came from, it moves there.
  useEffect(() => {
    setTrackDropHandler((trackIds, target, from) => {
      if (target.trackDrop === "playlist") {
        addTracksRef.current(Number(target.playlistId), trackIds);
      } else if (target.trackDrop === "device-playlist") {
        addToStick(target.devicePath!, Number(target.playlistId), trackIds);
      } else if (target.trackDrop === "sampler") {
        samplerStore.load(Number(target.slot), trackIds[0]);
      } else if (target.trackDrop === "drum") {
        run("drum_slot_load", { deck: Number(target.deck), slot: Number(target.slot), track_id: trackIds[0] }).catch(toastError);
      } else if (target.trackDrop === "my_tag") {
        tagDropRef.current(Number(target.myTagId), trackIds);
      } else if (target.trackDrop === "tag_list") {
        editTagList({ add: trackIds });
      } else if (target.trackDrop === "trash") {
        removeTracks(trackIds);
      } else if (target.trackDrop === "new") {
        setAsk({ kind: "new", trackIds });
      } else if (target.trackDrop === "smart") {
        toast("A smart playlist fills itself from its rules. Right-click it to edit them.");
      } else if (target.trackDrop === "row-sorted" && !trackIds.includes(Number(target.trackId))) {
        toast("Clear the search and the sort to put this playlist in your own order.");
      } else if (target.trackDrop === "row" && from && from.playlistId === openPlaylist) {
        const to = reorderTarget(from.positions, Number(target.position));
        attempt(api.reorderPlaylist(from.playlistId, from.positions, to)).then((r) => {
          if (!r) return;
          afterEdit(r);
          pushUndo("Reordered", ["reorder_playlist"]);
          // The moved entries are now at to, to + 1, …: keep them selected.
          setSelectedKeys(new Set(from.positions.map((_, i) => `${r.track_ids[to + i]}:${to + i + 1}`)));
        });
      }
    });
    return () => setTrackDropHandler(null);
  }, [attempt, afterEdit, addToStick, openPlaylist]);

  // Delete or Backspace takes the selected tracks out of the open playlist.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Delete" && e.key !== "Backspace") return;
      if (selectedKeys.size === 0) return;
      // Only while the track list has focus; the sidebar has its own Delete.
      if (!(e.target as HTMLElement).closest(".table-body")) return;
      if (view.kind === "collection") {
        e.preventDefault();
        removeFromCollection.current();
        return;
      }
      if (stickPlaylist) {
        e.preventDefault();
        removeFromStick.current();
        return;
      }
      if (!editablePlaylist || openPlaylist === null) return;
      e.preventDefault();
      removeSelected.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [openPlaylist, editablePlaylist, stickPlaylist, selectedKeys, view.kind]);
  // In the collection, Delete moves the selection to the Trash.
  const removeFromCollection = useRef(() => {});
  const removeSelected = useRef(() => {});
  const removeFromStick = useRef(() => {});
  removeFromStick.current = () => {
    if (!stickPlaylist) return;
    const positions = [...selectedKeys].map((key) => Number(key.split(":")[1]) - 1);
    const n = positions.length;
    stickStep(
      stickPlaylist.path,
      `Removed ${n} ${n === 1 ? "track" : "tracks"} from the stick playlist`,
      api.removeFromDevicePlaylist(stickPlaylist.path, stickPlaylist.id, positions),
    ).then(() => setSelectedKeys(new Set()));
  };
  removeSelected.current = () => {
    if (openPlaylist === null) return;
    const positions = [...selectedKeys].map((key) => Number(key.split(":")[1]) - 1);
    const id = openPlaylist;
    attempt(api.removeFromPlaylist(id, positions)).then((r) => {
      if (!r) return;
      afterEdit(r);
      const n = positions.length;
      pushUndo(`Removed ${n} ${n === 1 ? "track" : "tracks"} from the playlist`, ["remove_from_playlist"]);
      setSelectedKeys(new Set());
    });
  };

  useEffect(closeDialogOnEscape, []);

  // ⌘Z undoes the last edit; afterwards everything on screen is re-read.
  useEffect(() => {
    onUndone((library) => {
      if (library) {
        load();
        refreshDecks();
      }
      setStickVersion((v) => v + 1);
    });
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.shiftKey || e.altKey || e.code !== "KeyZ") return;
      if (dialogOpen()) return;
      // A text field keeps ⌘Z for its text, except the name box a new playlist
      // opens in, until something is typed there.
      const field = e.target as HTMLInputElement;
      const untouchedName = field.matches?.(".tree-rename") && field.value === field.defaultValue;
      if (isTextEntry(field) && !untouchedName) return;
      e.preventDefault();
      undoLast();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [refreshTrash]);

  // Sticks come and go; listing /Volumes is cheap, so poll. A stick's play
  // history comes home once each time it's plugged in.
  // ponytail: 3 s polling; a mount-event watcher if this ever shows up in a profile.
  const historyChecked = useRef(new Set<string>());
  useEffect(() => {
    let current = true;
    const poll = () =>
      api
        .devices()
        .then((list) => {
          if (!current) return;
          const checked = historyChecked.current;
          for (const path of checked) if (!list.some((d) => d.path === path)) checked.delete(path);
          for (const d of list) {
            if (checked.has(d.path) || !(d.device_library || d.onelibrary)) continue;
            checked.add(d.path);
            api
              .importUsbChanges(d.path)
              .then((home) => {
                const parts = [
                  [home.tracks_added, "new song", "new songs"],
                  [home.tags_updated, "tag edit", "tag edits"],
                  [home.artwork_added, "cover", "covers"],
                  [home.cues_updated, "cue edit", "cue edits"],
                  [home.history_plays, "play", "plays"],
                  [home.analysis_kept, "track's analysis kept on this Mac", "tracks' analysis kept on this Mac"],
                ] as const;
                const said = parts.filter(([n]) => n > 0).map(([n, one, many]) => `${n} ${n === 1 ? one : many}`);
                if (said.length === 0) return;
                toast(`From ${d.name}: ${said.join(", ")}`);
                load(); // tracks, playlists or play counts changed
              })
              .catch((e) => console.warn(`changes from ${d.path}:`, e));
          }
          setDevices((old) => (JSON.stringify(old) === JSON.stringify(list) ? old : list));
          const gone = (path: string) => !list.some((d) => d.path === path);
          setView((v) => (v.kind === "device" && gone(v.path) ? { kind: "collection" } : v));
          setOpenStick((path) => (path && gone(path) ? null : path));
          setUsb((u) => (u && gone(u.path) ? null : u));
        })
        .catch(() => {});
    poll();
    const timer = setInterval(poll, 3000);
    return () => {
      current = false;
      clearInterval(timer);
    };
  }, [load]);

  // Read a stick when it's opened, and import its tracks so preview, waveforms,
  // drag and the detail panel work on them like on any library track. The
  // library keeps stick-only tracks out of the collection.
  const devicePath = view.kind === "device" ? view.path : openStick;
  useEffect(() => {
    if (devicePath === null) return;
    let current = true;
    setUsb((u) => (u?.path === devicePath ? u : null));
    (async () => {
      const library = await api.usbLibrary(devicePath);
      const ids = await api.importUsbTracks(devicePath, library.tracks.map((t) => t.id));
      const toLibrary = new Map(library.tracks.map((t, i) => [t.id, ids[i]]));
      const mapped: UsbLibrary = {
        ...library,
        tracks: library.tracks.map((t) => ({ ...t, id: toLibrary.get(t.id)! })),
        playlists: library.playlists.map((p) => ({ ...p, track_ids: p.track_ids.flatMap((id) => toLibrary.get(id) ?? []) })),
        histories: library.histories.map((h) => ({ ...h, track_ids: h.track_ids.flatMap((id) => toLibrary.get(id) ?? []) })),
      };
      rememberStickTracks(ids);
      if (stickFilledIn.current) {
        // Their empty waveforms are cached.
        stickFilledIn.current = false;
        for (const id of ids) {
          forgetThumbnail(id);
          trackData.forget(id);
        }
      }
      if (current) setUsb({ path: devicePath, library: mapped, stickIds: new Map(library.tracks.map((t, i) => [ids[i], t.id])) });
    })().catch((e) => current && setError(`Couldn't read the USB stick: ${e}`));
    return () => {
      current = false;
    };
  }, [devicePath, stickVersion]);

  useEffect(() => onStickSaved(() => setStickVersion((v) => v + 1)), []);

  const usbRows = useMemo(() => new Map((usb?.library.tracks ?? []).map((t) => [t.id, toRow(t)])), [usb]);

  // Cmd/Ctrl+F focuses search; ⌘P / ⌘[ preview the selected track (play/stop, skip 30 s).
  const previewTarget = useRef<{ id: number | null; durationUs: number }>({ id: null, durationUs: 0 });
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey || dialogOpen()) return;
      if (e.key.toLowerCase() === "f") {
        e.preventDefault();
        searchRef.current?.focus();
        searchRef.current?.select();
      }
      const { id, durationUs } = previewTarget.current;
      if ((e.code === "KeyP" || e.code === "BracketLeft") && id != null) {
        e.preventDefault();
        if (e.code === "KeyP") previewToggle(id, durationUs);
        else previewSkip(id, durationUs);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // The view's own order: playlist order, or newest first for the collection.
  const base = useMemo<Item[]>(() => {
    if (view.kind === "device") {
      if (usb?.path !== view.path) return [];
      const ids =
        view.playlist === null
          ? usb.library.tracks.map((t) => t.id)
          : ((view.history ? usb.library.histories : usb.library.playlists).find((p) => p.id === view.playlist)
              ?.track_ids ?? []);
      return ids.flatMap((id, i) => {
        // A track just dropped on a stick playlist shows from the library
        // while its audio is still copying.
        const row = usbRows.get(id) ?? tracks.get(id);
        return row ? [{ row, position: i + 1 }] : [];
      });
    }
    if (view.kind === "trash") return trash.map((row, i) => ({ row, position: i + 1 }));
    if (view.kind === "assistant")
      return view.ids.flatMap((id, i) => {
        const row = tracks.get(id);
        return row ? [{ row, position: i + 1 }] : [];
      });
    if (view.kind === "playlist" || view.kind === "history" || view.kind === "my_tag" || view.kind === "tag_list") {
      return (playlistIds ?? []).flatMap((id, i) => {
        const row = tracks.get(id);
        return row ? [{ row, position: i + 1 }] : [];
      });
    }
    return [...tracks.values()]
      .sort((a, b) => (b.date_added ?? "").localeCompare(a.date_added ?? "") || b.id - a.id)
      .map((row, i) => ({ row, position: i + 1 }));
  }, [view, playlistIds, tracks, usb, usbRows, trash]);

  // Measure the audio quality of tracks in view that haven't been checked,
  // a few at a time so other edits never wait long. Once per file: results
  // are kept, and files that can't be read aren't tried again this session.
  const checking = useRef(false);
  const tried = useRef(new Set<number>());
  const [checkRound, setCheckRound] = useState(0);
  useEffect(() => {
    if (checking.current) return;
    const todo = base.map((i) => i.row.id).filter((id) => !issueData.quality.has(id) && !tried.current.has(id));
    if (todo.length === 0) return;
    checking.current = true;
    (async () => {
      for (let i = 0; i < todo.length; i += 4) {
        // A loading deck reads its file meanwhile, often from the same stick.
        while (DECKS.some((d) => store.deck(d).loading)) await new Promise((r) => setTimeout(r, 250));
        const batch = todo.slice(i, i + 4);
        batch.forEach((id) => tried.current.add(id));
        await api.checkAudioQuality(batch).catch((e) => console.warn("quality check:", e));
        await loadIssues().catch(() => {});
      }
    })().finally(() => {
      checking.current = false;
      setCheckRound((n) => n + 1); // the view may have changed meanwhile
    });
  }, [base, issueData, loadIssues, checkRound]);

  const items = useMemo<Item[]>(() => {
    const matches = matcher(deferredQuery);
    const filtered = base.filter((item) => matches(item.row));
    return sort ? sortItems(filtered, sort) : filtered;
  }, [base, deferredQuery, sort]);
  {
    const row = items.find((item) => item.row.id === selectedId)?.row;
    previewTarget.current = { id: row ? row.id : null, durationUs: (row?.duration_secs ?? 0) * 1e6 };
  }

  const viewKey =
    view.kind === "my_tag"
      ? `my_tag:${viewTags(view).join(",")}:${view.all ?? true}`
      : view.kind === "assistant"
      ? `assistant:${view.title}:${view.ids.join(",")}`
      : view.kind === "playlist" || view.kind === "history"
      ? `${view.kind}:${view.id}`
      : view.kind === "device"
        ? `device:${view.path}:${view.history ? "h" : ""}${view.playlist}`
        : view.kind;
  const filter = useMemo(() => ({ view: viewKey, query: deferredQuery }), [viewKey, deferredQuery]);

  const onSort = (column: ColumnId) =>
    setSort((current) => {
      if (current?.column !== column) return { column, descending: column === "rating" || column === "added" };
      if (current.descending === (column === "rating" || column === "added")) {
        return { column, descending: !current.descending };
      }
      return null; // third click: back to the view's own order
    });

  // The trash: removing tracks from the collection, restoring, emptying.
  const [emptyAsk, setEmptyAsk] = useState<number[] | "all" | null>(null);
  const [stickDeleteAsk, setStickDeleteAsk] = useState<number[] | null>(null);
  const afterTrashChange = async () => {
    setPlaylists(await api.playlists());
    if (openPlaylist !== null) setPlaylistIds(await api.playlistTrackIds(openPlaylist));
    await refreshTrash();
    refreshMyTags(); // their counts are of tracks in the collection
    refreshDupes();
    setSelectedKeys(new Set());
  };
  // The Tag List: edited from the track menu or by dropping tracks on it.
  const editTagList = (edit: { add?: number[]; remove?: number[] }) =>
    api.editTagList(edit).then(() => {
      setView((v) => (v.kind === "tag_list" ? { ...v } : v));
      const n = (edit.add ?? edit.remove ?? []).length;
      const what = `${n} ${n === 1 ? "track" : "tracks"}`;
      pushUndo(edit.add ? `Added ${what} to the Tag List` : `Took ${what} off the Tag List`, ["set_tag_list"]);
    }, toastError);

  const removeTracks = async (ids: number[]) => {
    const r = await attempt(api.removeTracks(ids));
    if (!r) return;
    setTracks((current) => {
      const next = new Map(current);
      for (const id of ids) next.delete(id);
      return next;
    });
    await afterTrashChange();
    pushUndo(`Moved ${r.count} ${r.count === 1 ? "track" : "tracks"} to the Trash`, ["remove_tracks"]);
  };
  const restoreTracks = async (ids: number[]) => {
    const r = await attempt(api.restoreFromTrash(ids));
    if (!r) return;
    const back = new Set(ids);
    setTracks((current) => {
      const next = new Map(current);
      for (const row of trash) if (back.has(row.id)) next.set(row.id, row);
      return next;
    });
    await afterTrashChange();
    toast(`Restored ${r.count} ${r.count === 1 ? "track" : "tracks"}`);
  };
  const emptyTrash = async (ids: number[] | "all") => {
    setEmptyAsk(null);
    if ((await attempt(api.emptyTrash(ids === "all" ? undefined : ids))) === null) return;
    await afterTrashChange();
  };

  // Editing tags of the selected tracks.
  const [editing, setEditing] = useState<TrackRow[] | null>(null);
  const saveEdits = async (rows: TrackRow[], changes: TrackChanges) => {
    setEditing(null);
    const { analysis_locked, ...tags } = changes;
    const ids = rows.map((row) => row.id);
    // The lock keeps the grid from following a new BPM: unlock before the
    // tags change, lock after.
    const lock = async (on: boolean) => analysis_locked !== on || (await attempt(api.setAnalysisLock(ids, on))) !== null;
    if (!(await lock(false))) return;
    const r = await attempt(api.updateTracks(ids, tags));
    if (!r || !(await lock(true))) return;
    if (tags.key !== undefined || tags.bpm !== undefined || analysis_locked !== undefined) {
      // Read back: the key is stored as entered in either notation.
      const fresh = await Promise.all(ids.map((id) => api.track(id)));
      setTracks((current) => {
        const next = new Map(current);
        for (const d of fresh) if (next.has(d.track.id)) next.set(d.track.id, toRow(d.track));
        return next;
      });
      tracksEdited(ids);
      return;
    }
    setTracks((current) => {
      const next = new Map(current);
      for (const row of rows) {
        const old = next.get(row.id);
        if (old) next.set(row.id, toRow({ ...old, ...changes } as TrackRow));
      }
      return next;
    });
    tracksEdited(ids);
  };
  /** Stars or colour, from the list or its menu: shown at once. */
  const setMarks = async (ids: number[], changes: { rating: number } | { color: TrackColor | null }) => {
    setTracks((current) => {
      const next = new Map(current);
      for (const id of ids) {
        const row = next.get(id);
        if (row) next.set(id, { ...row, ...changes });
      }
      return next;
    });
    await attempt(api.updateTracks(ids, changes));
    tracksEdited(ids); // what was saved, also when that failed
  };
  const selectedRows = () => {
    const ids = new Set(base.filter((item) => selectedKeys.has(itemKey(item))).map((item) => item.row.id));
    return [...ids].flatMap((id) => tracks.get(id) ?? []);
  };
  // ⌘I edits the selected tracks.
  const editSelected = useRef(() => {});
  editSelected.current = () => {
    if (view.kind === "device") {
      // The stick's rows lack what only the library has, like the lock.
      const ids = new Set(base.filter((item) => selectedKeys.has(itemKey(item))).map((item) => item.row.id));
      attempt(Promise.all([...ids].map((id) => api.track(id)))).then((r) => r?.length && setEditing(r.map((d) => toRow(d.track))));
      return;
    }
    const rows = selectedRows();
    if (rows.length > 0) setEditing(rows);
  };
  removeFromCollection.current = () => {
    const rows = selectedRows();
    if (rows.length > 0) removeTracks(rows.map((row) => row.id));
  };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.code !== "KeyI" || e.shiftKey || e.altKey || dialogOpen()) return;
      if ((e.target as HTMLElement).closest("input, textarea")) return;
      e.preventDefault();
      editSelected.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // TuneOx's own analysis (waveforms, auto gain) runs in the background;
  // poll while it works and refresh each track as it finishes.
  const [analyzing, setAnalyzing] = useState(0);
  const analysisSeq = useRef(0);
  const polling = useRef(false);
  // Stick tracks Analyze was asked for: the result goes on the stick. Not
  // what loading one on a deck fills in by itself.
  const analyzedForStick = useRef(new Set<number>());
  const pollAnalysis = useCallback(async () => {
    if (polling.current) return;
    polling.current = true;
    try {
      for (;;) {
        const s = await api.analysisStatus(analysisSeq.current);
        analysisSeq.current = s.seq;
        for (const id of s.finished) {
          forgetThumbnail(id);
          trackData.forget(id);
        }
        saveStickEdits(s.finished.filter((id) => analyzedForStick.current.delete(id)));
        if (s.finished.length) {
          setDetailVersion((v) => v + 1);
          // Analysis can set BPM and auto gain: refresh those rows.
          const fresh = await Promise.all(s.finished.map((id) => api.track(id).catch(() => null)));
          setTracks((current) => {
            const next = new Map(current);
            for (const d of fresh) if (d && next.has(d.track.id)) next.set(d.track.id, toRow(d.track));
            return next;
          });
        }
        setAnalyzing(s.queued + s.running);
        if (s.queued + s.running === 0) break;
        await new Promise((r) => setTimeout(r, 1000));
      }
    } catch (e) {
      console.warn("analysis status:", e);
    } finally {
      polling.current = false;
    }
  }, []);
  pollRef.current = pollAnalysis;
  useEffect(() => {
    window.addEventListener("tuneox-deck-loaded", pollAnalysis);
    return () => window.removeEventListener("tuneox-deck-loaded", pollAnalysis);
  }, [pollAnalysis]);
  const analyze = useCallback(
    async (ids?: number[]) => {
      const r = await api.analyzeTracks(ids).catch(() => ({ count: 0 }));
      if (r.count) pollAnalysis();
      return r.count;
    },
    [pollAnalysis],
  );
  useEffect(() => {
    analyze();
  }, [analyze]);
  // A recording was added to the collection (MixerPanel's REC).
  useEffect(() => {
    const onRecorded = (e: Event) => {
      load();
      analyze((e as CustomEvent<number[]>).detail);
    };
    const onAnalyze = (e: Event) => {
      const ids = (e as CustomEvent<number[]>).detail;
      analyze(ids).then((n) => toast(n ? "Analysing the track…" : "Its analysis is locked"));
    };
    const onLocate = () => setRelocating(true);
    window.addEventListener("tuneox-recorded", onRecorded);
    window.addEventListener("tuneox-analyze", onAnalyze);
    window.addEventListener("tuneox-locate", onLocate);
    return () => {
      window.removeEventListener("tuneox-recorded", onRecorded);
      window.removeEventListener("tuneox-analyze", onAnalyze);
      window.removeEventListener("tuneox-locate", onLocate);
    };
  }, [load, analyze]);
  // Adding audio files and folders (dropped on the window or picked).
  const [adding, setAdding] = useState(false);
  /** What dropping files from Finder here would do, while they're over the window. */
  const [dropping, setDropping] = useState<string | null>(null);
  const [addMenu, setAddMenu] = useState<{ x: number; y: number } | null>(null);
  const [backupMenu, setBackupMenu] = useState<{ x: number; y: number } | null>(null);
  const [audioOpen, setAudioOpen] = useState(false);
  const [keysOpen, setKeysOpen] = useState(false);
  const [importMenu, setImportMenu] = useState<{ x: number; y: number } | null>(null);
  /** Folders whose new files join the collection by themselves (rekordbox's Auto Import). */
  const [watchFolders, setWatchFolders] = useState<string[]>([]);
  useEffect(() => {
    run<{ settings: { watchFolders?: string[] } }>("get_settings")
      .then((r) => setWatchFolders(r.settings.watchFolders ?? []))
      .catch(() => {});
  }, []);
  const saveWatchFolders = (folders: string[]) =>
    run<{ folders: string[] }>("set_watch_folders", { folders }).then((r) => setWatchFolders(r.folders), toastError);
  const watchFolder = async () => {
    const picked = await openDialog({ directory: true, title: "Watch a folder: new music in it joins the collection" });
    if (typeof picked === "string") saveWatchFolders([...watchFolders, picked]);
  };
  // New files in the watch folders, at launch and every 30 s.
  useEffect(() => {
    if (watchFolders.length === 0) return;
    const scan = () =>
      run<{ added: number[] }>("scan_watch_folders", {})
        .then((r) => {
          if (r.added.length === 0) return;
          toast(`${r.added.length} new ${r.added.length === 1 ? "track" : "tracks"} from your watch folders`);
          load();
        })
        .catch((e) => console.warn("watch folders:", e));
    scan();
    const timer = setInterval(scan, 30_000);
    return () => clearInterval(timer);
  }, [watchFolders]);
  type AppleMusic = { added: number; not_on_this_mac: number; playlists: number; failed: number };
  const importAppleMusic = async () => {
    let r = await run<AppleMusic>("import_apple_music", {}).catch(() => null);
    if (!r) {
      const picked = await openDialog({
        title: "Apple Music library XML (in Music: File › Library › Export Library…)",
        filters: [{ name: "Music library", extensions: ["xml"] }],
      });
      if (typeof picked !== "string") return;
      toast("Importing the Apple Music library…");
      r = await attempt(run<AppleMusic>("import_apple_music", { path: picked }));
      if (!r) return;
    }
    await load();
    const away = r.not_on_this_mac ? ` · ${r.not_on_this_mac} not on this Mac` : "";
    const bad = r.failed ? ` · ${r.failed} unreadable` : "";
    toast(`Apple Music: ${r.added} new songs, ${r.playlists} playlists in the "Apple Music" folder${away}${bad}`);
  };
  const pickXml = async () => {
    const picked = await openDialog({
      title: "Import a rekordbox XML collection",
      filters: [{ name: "rekordbox XML", extensions: ["xml"] }],
    });
    if (typeof picked === "string") runImport(picked);
  };
  const exportXml = async () => {
    const path = await saveDialog({
      title: "Export the collection as rekordbox XML",
      defaultPath: "TuneOx collection.xml",
      filters: [{ name: "rekordbox XML", extensions: ["xml"] }],
    });
    if (!path) return;
    api.exportRekordboxXml(path).then(
      (r) => toast(`Exported ${r.tracks.toLocaleString()} tracks and ${r.playlists} playlists to ${path.split("/").pop()}`),
      toastError,
    );
  };
  const playlistFile = async (action: { importInto: number | null } | { export: Playlist; as: "m3u8" | "txt" }) => {
    if ("export" in action) {
      const path = await saveDialog({
        title: `Export "${action.export.name}"`,
        defaultPath: `${action.export.name.replace(/[/:]/g, "-")}.${action.as}`,
        filters: [
          action.as === "m3u8"
            ? { name: "Playlist (m3u8)", extensions: ["m3u8"] }
            : { name: "Track list (tab-separated text)", extensions: ["txt"] },
        ],
      });
      if (!path) return;
      api.exportPlaylistFile(action.export.id, path).then(
        (r) => toast(`Exported ${r.tracks.toLocaleString()} tracks to ${path.split("/").pop()}`),
        toastError,
      );
      return;
    }
    const picked = await openDialog({
      title: "Import a playlist file",
      filters: [{ name: "Playlist", extensions: ["m3u", "m3u8"] }],
    });
    if (typeof picked !== "string") return;
    const r = await attempt(api.importM3u(picked, action.importInto));
    if (!r) return;
    await load();
    setView({ kind: "playlist", id: r.playlist_id });
    pushUndo(`Imported "${r.name}"`, ["import_m3u"]);
    const gone = r.missing.length ? ` · ${r.missing.length} not found` : "";
    toast(`"${r.name}": ${r.tracks} tracks${r.added ? `, ${r.added} new to the collection` : ""}${gone}`);
  };
  /** A backup picked to restore, waiting for the user to confirm. */
  const [restoring, setRestoring] = useState<string | null>(null);
  // One automatic backup a day, kept for a week.
  useEffect(() => {
    run("backup_library", { auto: true }).catch(() => {});
  }, []);
  const backUp = () =>
    run<{ path: string }>("backup_library", {}).then(
      (r) => toast(`Backed up to ${r.path.split("/").slice(-2).join("/")}`),
      toastError,
    );
  const pickBackup = async () => {
    const picked = await openDialog({
      title: "Restore the library from a backup",
      filters: [{ name: "TuneOx backup", extensions: ["tuneoxbackup"] }],
    });
    if (typeof picked === "string") setRestoring(picked);
  };
  const restore = async (path: string, undo = true) => {
    try {
      const { before } = await run<{ before: string }>("restore_library", { path });
      load();
      if (undo) toast("Library restored", { label: "Undo", run: () => restore(before, false) });
      else toast("Library put back as it was");
    } catch (e) {
      toastError(e);
    }
  };
  // Added files also go into the playlist they were dropped on, or else the open one.
  // Says whether they went somewhere besides the collection.
  const placeAdded = useRef((_ids: number[], _drop: FileDrop | undefined, _note: string): boolean => false);
  placeAdded.current = (ids, drop, note) => {
    if (ids.length === 0) return false;
    const target = drop?.target;
    if (drop?.deck) {
      loadTrack(drop.deck, ids[0]);
      return false;
    }
    if (target?.trackDrop === "playlist") addTracks(Number(target.playlistId), ids, true, note);
    else if (target?.trackDrop === "device-playlist") addToStick(target.devicePath!, Number(target.playlistId), ids, note);
    else if (target && ["sampler", "drum", "my_tag", "tag_list", "new", "smart"].includes(target.trackDrop!)) {
      dropTracks(ids, target);
      return false;
    } else if (editablePlaylist && openPlaylist !== null) addTracks(openPlaylist, ids, true, note);
    else if (view.kind === "device" && !view.history && usb?.path === view.path) {
      // Dropped on a stick's open track list: its playlist, or its All tracks.
      const id = view.playlist ?? usb.library.playlists.find((p) => isStickAllTracks(p, usb.library.tracks))?.id;
      if (id === undefined) return false;
      addToStick(view.path, id, ids, note);
    } else return false;
    return true;
  };
  // The same choices as placeAdded, in words.
  const describeDrop = useRef((_drop: FileDrop): string => "");
  describeDrop.current = ({ deck, target }) => {
    if (deck) return `Add to your collection and load on deck ${"ABCD"[deck - 1]}`;
    const stick = (path: string) => devices.find((d) => d.path === path)?.name ?? "the stick";
    switch (target?.trackDrop) {
      case "playlist":
        return `Add to "${playlists.find((p) => p.id === Number(target.playlistId))?.name ?? "playlist"}"`;
      case "device-playlist":
        return `Add to "${usb?.library.playlists.find((p) => p.id === Number(target.playlistId))?.name ?? "playlist"}" on ${stick(target.devicePath!)}`;
      case "my_tag":
        return `Add, tagged ${myTags.find((t) => t.id === Number(target.myTagId))?.name ?? ""}`;
      case "tag_list":
        return "Add to the Tag List";
      case "new":
        return "Add to a new playlist";
      case "sampler":
        return `Load on sampler pad ${target.slot}`;
      case "drum":
        return `Load on drum slot ${target.slot}`;
    }
    if (view.kind === "device" && !view.history) return `Add to ${view.playlist === null ? `${stick(view.path)} › All tracks` : title}`;
    return editablePlaylist ? `Add to "${title}"` : "Add to your collection";
  };
  const addMusic = useCallback(
    async (paths: string[], drop?: FileDrop) => {
      if (paths.length === 0) return;
      setAdding(true);
      try {
        const r = await api.addFiles(paths);
        await load();
        const n = r.added.length;
        const failed = r.failed_count ? [unreadable(r)] : [];
        // Dropped on a playlist or stick, that add says it all in one message.
        const note = [...(n ? [`${n} new to your collection`] : []), ...failed].map((s) => ` · ${s}`).join("");
        if (!placeAdded.current(r.track_ids, drop, note)) {
          const parts = [`Added ${n} ${n === 1 ? "track" : "tracks"} to your collection`];
          if (r.already_in_library) parts.push(`${r.already_in_library} already there`);
          toast([...parts, ...failed].join(" · "));
        }
        if (r.added.length) analyze();
        if (r.failed.length) console.warn("Files TuneOx couldn't read:", r.failed);
      } catch (e) {
        setError(String(e));
      } finally {
        setAdding(false);
      }
    },
    [load, analyze],
  );
  const pickMusic = async (folder: boolean) => {
    const picked = await openDialog({
      multiple: true,
      directory: folder,
      title: folder ? "Add a folder of music" : "Add music files",
    });
    if (picked) addMusic(Array.isArray(picked) ? picked : [picked]);
  };
  useEffect(() => {
    const webview = getCurrentWebview();
    // The webview's own height, which Finder drops are measured against; re-read as each drag starts.
    let frameHeight = window.innerHeight;
    const measure = () =>
      webview.size().then((size) => (frameHeight = size.height / devicePixelRatio), () => {});
    measure();
    const unlisten = webview.onDragDropEvent(({ payload }) => {
      if (payload.type === "leave") {
        setDropping(null);
        endDrag();
        return;
      }
      if (payload.type === "enter") measure();
      const [x, y] = fileDropPoint(payload.position, {
        userAgent: navigator.userAgent,
        devicePixelRatio,
        frameHeight,
        innerHeight: window.innerHeight,
      });
      if (payload.type === "drop") {
        setDropping(null);
        endDrag();
        const { deck, target } = dropAt(x, y);
        addMusic(payload.paths, { deck, target: target?.dataset });
        return;
      }
      const { deck, target } = showDrag(x, y);
      setDropping(describeDrop.current({ deck, target: target?.dataset }));
    });
    return () => {
      endDrag();
      unlisten.then((stop) => stop());
    };
  }, [addMusic]);

  /** Imports rekordbox's own library, or with `xml` a rekordbox XML collection. */
  const runImport = async (xml?: string) => {
    setImporting("starting");
    setError(null);
    try {
      setLastImport(await (xml ? api.importRekordboxXml(xml) : api.importRekordbox()));
      await load();
    } catch (e) {
      setError(String(e));
    } finally {
      setImporting(null);
    }
  };

  const onDevice = view.kind === "device";
  const deviceName = devices.find((d) => view.kind === "device" && d.path === view.path)?.name ?? "USB";
  const title =
    view.kind === "playlist"
      ? (playlists.find((p) => p.id === view.id)?.name ?? "Playlist")
      : view.kind === "device"
        ? view.playlist === null
          ? deviceName
          : `${deviceName} › ${(view.history ? usb?.library.histories : usb?.library.playlists)?.find((p) => p.id === view.playlist)?.name ?? ""}`
        : view.kind === "trash"
          ? "Trash"
          : view.kind === "tag_list"
            ? "Tag List"
          : view.kind === "assistant"
            ? `✦ ${view.title}`
          : view.kind === "explorer"
            ? "Explorer"
          : view.kind === "history"
            ? (() => {
                const h = histories.find((x) => x.id === view.id);
                return h ? `History › ${historyName(h)}` : "History";
              })()
            : view.kind === "my_tag"
              ? (() => {
                  const ids = viewTags(view);
                  if (ids.length > 1) {
                    const names = ids.map((id) => myTags.find((t) => t.id === id)?.name ?? "?");
                    return names.join((view.all ?? true) ? " + " : " or ");
                  }
                  const tag = myTags.find((t) => t.id === view.id);
                  const column = myTags.find((t) => t.id === tag?.parent_id);
                  return tag ? `${column ? `${column.name} › ` : ""}${tag.name}` : "My Tag";
                })()
              : "All tracks";
  const empty = loading === null && tracks.size === 0 && view.kind === "collection";
  // What the AI panel's agent is told the user is looking at.
  const aiContext = () => {
    const where = openPlaylist !== null ? `the playlist "${title}" (id ${openPlaylist})` : `"${title}"`;
    const ids = view.kind === "device" ? [] : selectedRows().map((t) => t.id);
    const chosen = ids.length
      ? `; selected track ids: ${ids.slice(0, 200).join(", ")}${ids.length > 200 ? ` and ${ids.length - 200} more` : ""}`
      : "; no tracks selected";
    return `The user is looking at ${where}${chosen}`;
  };

  // Right-click on tracks: acts on the whole selection, in view order.
  // A better copy of a track's audio: cues, tags and playlists stay.
  const replaceFile = async (id: number) => {
    const picked = await openDialog({
      title: "Choose the new file for this track",
      filters: [{ name: "Audio", extensions: ["mp3", "wav", "wave", "aif", "aiff", "flac", "m4a", "mp4", "aac"] }],
    });
    if (typeof picked !== "string") return;
    const r = await attempt(api.replaceTrackFile(id, picked));
    if (!r) return;
    // Check the new copy now, so it's clear whether it's any better.
    const before = issueData.quality.get(id);
    const check = await api.checkAudioQuality([id]).catch(() => null);
    const after = check?.files[0]?.cutoff_hz;
    tried.current.delete(id);
    await load();
    await loadIssues().catch(() => {});
    const kHz = (hz: number) => `${Math.round(hz / 1000)} kHz`;
    const verdict =
      after === undefined
        ? "cues and playlists kept"
        : after !== null && !isLowQuality(after)
          ? `good copy, sound goes up to ${kHz(after)}`
          : before !== undefined && before !== null && after <= before
            ? `but it's no better: the sound still stops at ${kHz(after)}`
            : `but it's low quality too: the sound stops at ${kHz(after)}`;
    toast(`File replaced · ${verdict}${onDevice ? " · the stick gets it at its next export" : ""}`);
  };
  // Dismiss (or bring back) the warnings on every selected track.
  const setIssuesDismissed = async (rows: TrackRow[], restore: boolean) => {
    if (restore) {
      const all = [...new Set(rows.flatMap((r) => issuesFor(r).dismissed.map((i) => i.id)))];
      await api
        .dismissTrackIssues(
          rows.map((r) => r.id),
          all,
          true,
        )
        .catch((e) => setError(`Couldn't bring the warnings back: ${e}`));
    } else {
      // Only each track's own warnings, so a problem it doesn't have yet still shows up later.
      const groups = new Map<string, number[]>();
      for (const r of rows) {
        const key = issuesFor(r)
          .active.map((i) => i.id)
          .join(",");
        if (key) groups.set(key, [...(groups.get(key) ?? []), r.id]);
      }
      for (const [key, ids] of groups) {
        await api.dismissTrackIssues(ids, key.split(","), false).catch((e) => setError(`Couldn't dismiss the warnings: ${e}`));
      }
    }
    await loadIssues().catch(() => {});
  };
  const menuChosen = useMemo(
    () => base.filter((item) => selectedKeys.has(itemKey(item))).map((item) => item.row.id),
    [base, selectedKeys],
  );
  useEffect(() => {
    setMenuTags(null);
    if (!menu || myTags.length === 0 || menuChosen.length === 0) return;
    let current = true;
    api.tracksMyTags(menuChosen).then(
      (t) => current && setMenuTags(t),
      () => {},
    );
    return () => {
      current = false;
    };
  }, [menu, onDevice, myTags, menuChosen]);
  /** Offers Cmd+Z for the My Tag edit just made. */
  const undoableTagEdit = (label: string) =>
    pushUndo(label, ["create_my_tag", "rename_my_tag", "move_my_tag", "delete_my_tag", "tag_tracks", "untag_tracks"]);
  // Quietly, once the pages are in: no decks, artwork or My Tags (which
  // would call back here).
  reloadRef.current = () => {
    const next = new Map<number, TrackRow>();
    loadAllTracks((page) => {
      for (const track of page) next.set(track.id, toRow(track));
    }).then(() => setTracks(next), toastError);
  };
  useEffect(() => {
    run<{ settings: { myTagsInComment?: boolean } }>("get_settings", {}).then(
      (r) => setTagsInComment(r.settings.myTagsInComment === true),
      () => {},
    );
  }, []);
  const myTagEdits: MyTagEdits = {
    inComment: tagsInComment,
    setInComment: async (on) => {
      if (!(await attempt(run("set_settings", { settings: { myTagsInComment: on } })))) return;
      setTagsInComment(on);
      reloadRef.current();
      toast(on ? "My Tags are now at the front of comments" : "Took My Tags out of comments");
    },
    create: async (name, column) => {
      if (!(await attempt(api.createMyTag(name, column)))) return;
      await refreshMyTags();
      undoableTagEdit(`Created "${name.trim()}"`);
    },
    rename: async (id, name) => {
      const r = await attempt(api.renameMyTag(id, name));
      if (!r) return;
      setMyTags(r.tags);
      undoableTagEdit(`Renamed to "${name.trim()}"`);
    },
    move: async (id, column, position) => {
      const r = await attempt(api.moveMyTag(id, column, position));
      if (!r) return;
      setMyTags(r.tags);
      undoableTagEdit("Moved");
    },
    remove: async (id) => {
      const name = myTags.find((t) => t.id === id)?.name ?? "";
      if (!(await attempt(api.deleteMyTag(id)))) return;
      undoableTagEdit(`Deleted "${name}"`);
      if (view.kind === "my_tag" && viewTags(view).some((v) => v === id || myTags.find((t) => t.id === v)?.parent_id === id)) {
        setView({ kind: "collection" });
      }
      await refreshMyTags();
    },
  };
  /** Tags the tracks, or takes the tag off when they all have it already. */
  const toggleTag = async (tag: MyTag, chosen: number[], all: boolean) => {
    const r = await attempt(all ? api.untagTracks(tag.id, chosen) : api.tagTracks(tag.id, chosen));
    if (!r) return;
    await refreshMyTags();
    if (view.kind === "my_tag" && viewTags(view).includes(tag.id)) setView({ ...view }); // reload its tracks
    const n = `${r.count} ${r.count === 1 ? "track" : "tracks"}`;
    undoableTagEdit(all ? `Took ${tag.name} off ${n}` : `Put ${tag.name} on ${n}`);
  };
  // Tracks dropped on a tag in the sidebar get it.
  const tagDropRef = useRef((_id: number, _tracks: number[]) => {});
  tagDropRef.current = (id, chosen) => {
    const tag = myTags.find((t) => t.id === id);
    if (tag) toggleTag(tag, chosen, false);
  };
  const tagItems = (chosen: number[]): MenuItem[] =>
    myTags
      .filter((c) => c.parent_id === null)
      .flatMap((column) => [
        { label: column.name, disabled: true, onSelect: () => {} },
        ...myTags
          .filter((t) => t.parent_id === column.id)
          .map((t) => {
            const has = menuTags?.get(t.id) ?? 0;
            const all = has === chosen.length;
            return {
              label: `${all ? "✓ " : has ? "– " : ""}${t.name}`,
              indent: 1,
              disabled: menuTags === null,
              onSelect: () => toggleTag(t, chosen, all),
            };
          }),
      ]);
  /** The track "Copy cues" picked, for "Paste cues". */
  const cueSource = useRef<number | null>(null);
  const trackMenuItems = (): MenuItem[] => {
    const chosen = menuChosen;
    if (chosen.length === 0) return [];
    const plural = chosen.length > 1 ? ` (${chosen.length})` : "";
    const targets: MenuItem[] = [];
    const walk = (parent: number | null, depth: number) => {
      for (const p of playlists.filter((x) => x.parent_id === parent)) {
        if (p.kind === "folder") {
          const heading = targets.push({ label: p.name, disabled: true, indent: depth, onSelect: () => {} });
          walk(p.id, depth + 1);
          if (targets.length === heading) targets.pop(); // nothing in it takes tracks
        } else if (p.kind === "playlist") {
          targets.push({ label: p.name, indent: depth, onSelect: () => addTracks(p.id, chosen) });
        }
      }
    };
    walk(null, 1);
    targets.unshift({ label: "On this Mac", disabled: true, onSelect: () => {} });
    // The open stick's playlists: adding copies the audio there if needed.
    if (usb) {
      const stick = devices.find((d) => d.path === usb.path)?.name ?? "USB";
      targets.push({ label: stick, disabled: true, onSelect: () => {} });
      const usbWalk = (parent: number | null, depth: number) => {
        for (const p of usb.library.playlists.filter((x) => x.parent_id === parent)) {
          const heading = targets.push(
            p.is_folder
              ? { label: p.name, disabled: true, indent: depth, onSelect: () => {} }
              : { label: p.name, indent: depth, onSelect: () => addToStick(usb.path, p.id, chosen) },
          );
          if (!p.is_folder) continue;
          usbWalk(p.id, depth + 1);
          if (targets.length === heading) targets.pop();
        }
      };
      usbWalk(null, 1);
    }
    // Kept short: one entry per job, the rest in submenus (Load, Add to, Cues, File).
    const deckItems: MenuItem[] = (decks.fourDecks ? [1, 2, 3, 4] : [1, 2]).map((d) => ({
      label: `Deck ${"ABCD"[d - 1]}`,
      onSelect: () => loadTrack(d as 1 | 2 | 3 | 4, chosen[0]),
    }));
    const items: MenuItem[] = [{ label: "Load to deck", onSelect: () => {}, submenu: deckItems }];
    if (onDevice) {
      items.push({ label: `Add to playlist${plural}`, onSelect: () => {}, submenu: targets });
      if (stickPlaylist) {
        items.push({ label: `Remove from playlist${plural}`, danger: true, onSelect: () => removeFromStick.current() });
      }
    }
    if (view.kind === "trash") {
      return [
        { label: `Restore${plural}`, onSelect: () => restoreTracks(chosen) },
        { label: `Remove from TuneOx${plural}…`, danger: true, onSelect: () => setEmptyAsk(chosen) },
      ];
    }
    const convert = async (format: "wav" | "aiff" | "mp3" | "aac") => {
      toast(`Converting ${chosen.length} track${chosen.length > 1 ? "s" : ""}…`);
      const r = await attempt(api.convertFiles(chosen, format));
      if (!r) return;
      await load();
      const failed = r.failed.length ? ` · ${r.failed.length} failed: ${r.failed[0].error}` : "";
      pushUndo(`Converted ${r.converted.length} to ${format.toUpperCase()}; the originals are kept${failed}`, ["convert_files"]);
    };
    const cueItems: MenuItem[] = [
      {
        label: `Generate cues${plural}`,
        onSelect: async () => {
          let [added, removed] = [0, 0];
          const failed: { id: number; error: string }[] = [];
          for (const id of chosen) {
            const r = await run<{ added: number; removed: number }>("generate_cues", { track_id: id, apply: true }).catch(
              (e) => (failed.push({ id, error: String(e) }), null),
            );
            added += r?.added ?? 0;
            removed += r?.removed ?? 0;
          }
          if (added || removed) {
            tracksEdited(chosen);
            pushUndo(
              `Generated ${added} cue${added === 1 ? "" : "s"} at phrase changes, drops, breaks and vocals${removed ? ` (replacing ${removed})` : ""}`,
              ["generate_cues"],
            );
          } else if (failed.length === 0) toast("No cues to generate");
          if (failed.length === 0) return;
          const named = failed.slice(0, 3).map((f) => `"${tracks.get(f.id)?.title ?? usbRows.get(f.id)?.title ?? f.id}"`);
          const who = named.join(", ") + (failed.length > 3 ? ` and ${failed.length - 3} more` : "");
          const unanalysed = failed.every((f) => f.error.includes("analyze it first"));
          if (unanalysed) {
            toastError(`No cues for ${who}: ${failed.length === 1 ? "it needs" : "they need"} analysing first`, {
              label: "Analyze…",
              run: () => setAnalysisSettings(failed.map((f) => f.id)),
            });
          } else toastError(`No cues for ${who}: ${failed[0].error}`);
        },
      },
    ];
    if (chosen.length === 1) {
      cueItems.push({
        label: "Copy cues",
        onSelect: () => {
          cueSource.current = chosen[0];
          toast(`Copied the cues of "${tracks.get(chosen[0])?.title ?? "the track"}". Right-click other tracks and choose Cues › Paste cues.`);
        },
      });
    }
    const from = cueSource.current;
    const onto = chosen.filter((id) => id !== from);
    if (from != null && onto.length) {
      const name = tracks.get(from)?.title ?? "the copied track";
      cueItems.push({
        label: `Paste cues from "${name}"${onto.length > 1 ? ` (${onto.length})` : ""}`,
        onSelect: () => copyCues(from, onto),
      });
    }
    // On a stick: only what leaves the stick's audio files as they are.
    const stickFiles = (item: MenuItem) => !onDevice || ["Reload tags from file", "Separate stems"].includes(item.label);
    const fileItems: MenuItem[] = [
      ...(chosen.length === 1 ? [{ label: "Replace file…", onSelect: () => replaceFile(chosen[0]) }] : []),
      {
        label: "Convert to",
        onSelect: () => {},
        submenu: [
          { label: "WAV", onSelect: () => convert("wav") },
          { label: "AIFF", onSelect: () => convert("aiff") },
          { label: "MP3 (320 kbps)", onSelect: () => convert("mp3") },
          { label: "AAC (256 kbps)", onSelect: () => convert("aac") },
        ],
      },
      {
        // rekordbox's Edit artwork: embedded in the files, so other apps and players see it; ⌘Z puts the old one back.
        label: "Set artwork…",
        onSelect: async () => {
          const image = await openDialog({ filters: [{ name: "Image", extensions: ["jpg", "jpeg", "png"] }] });
          if (typeof image !== "string") return;
          const r = await attempt(
            run<{ track_ids: number[]; small: boolean; failed: unknown[] }>("set_artwork", { ids: chosen, image_path: image }),
          );
          if (!r) return;
          const n = r.track_ids.length;
          const parts = [`Artwork set on ${n} ${n === 1 ? "track" : "tracks"}`];
          if (r.small) parts.push("under 500 px, so soft on big screens");
          if (r.failed.length) parts.push(`${r.failed.length} couldn't be written`);
          toast(parts.join(" · "));
        },
      },
      {
        label: "Reload tags from file",
        onSelect: () =>
          run<{ updated: number; failed: unknown[] }>("reload_tags", { ids: chosen }).then((r) => {
            toast(`Tags reloaded: ${r.updated} changed${r.failed.length ? `, ${r.failed.length} unreadable` : ""}`);
            if (r.updated) load();
          }, toastError),
      },
      {
        label: "Copy into TuneOx folder",
        onSelect: async () => {
          const r = await attempt(api.consolidateTracks(chosen));
          if (!r) return;
          await load();
          const parts = [`Copied ${r.copied.length} ${r.copied.length === 1 ? "track" : "tracks"} to Music/TuneOx`];
          if (r.already_inside) parts.push(`${r.already_inside} already there`);
          if (r.failed_count) parts.push(`${r.failed_count} couldn't be copied`);
          toast(parts.join(" · "));
          if (r.failed.length) console.warn("Tracks TuneOx couldn't copy:", r.failed);
        },
      },
      {
        label: "Separate stems",
        onSelect: () =>
          run("separate_stems", { track_ids: chosen }).then(() => {
            toast(`Separating stems of ${chosen.length} track${chosen.length > 1 ? "s" : ""}…`);
            return followStems(chosen);
          }, toastError).catch(toastError),
      },
    ];
    const addItems: MenuItem[] = [
      ...(view.kind === "tag_list" ? [] : [{ label: "Tag List", onSelect: () => editTagList({ add: chosen }) }]),
      { label: "New playlist…", onSelect: () => setAsk({ kind: "new", trackIds: chosen }) },
      ...targets,
    ];
    // A stick track's edits are saved on the stick (stickEdits.ts).
    items.push(
      { label: `Edit info${plural}…`, onSelect: () => editSelected.current() },
      {
        label: `Rating${plural}`,
        onSelect: () => {},
        submenu: [5, 4, 3, 2, 1, 0].map((rating) => ({
          label: rating ? "★".repeat(rating) : "None",
          onSelect: () => setMarks(chosen, { rating }),
        })),
      },
      {
        label: `Colour${plural}`,
        onSelect: () => {},
        submenu: [
          ...PLAYLIST_COLORS.map((c) => ({
            label: capitalize(c.name),
            color: c.hex,
            onSelect: () => setMarks(chosen, { color: c.name as TrackColor }),
          })),
          { label: "None", onSelect: () => setMarks(chosen, { color: null }) },
        ],
      },
    );
    if (!onDevice && chosen.length === 1) {
      items.push({ label: "Edit mode…", onSelect: () => setEditMode({ id: chosen[0], title: tracks.get(chosen[0])?.title ?? "" }) });
    }
    items.push({ label: `Analyze${plural}…`, onSelect: () => setAnalysisSettings(chosen) });
    if (!onDevice) items.push({ label: `Add to${plural}`, onSelect: () => {}, submenu: addItems });
    if (myTags.some((t) => t.parent_id !== null)) {
      items.push({ label: `My Tags${plural}`, onSelect: () => {}, submenu: tagItems(chosen) });
    }
    items.push(
      { label: "Cues", onSelect: () => {}, submenu: cueItems },
      { label: `File${plural}`, onSelect: () => {}, submenu: fileItems.filter(stickFiles) },
    );
    if (onDevice) {
      if (!view.history) {
        items.push({ label: `Delete from stick${plural}…`, danger: true, onSelect: () => setStickDeleteAsk(chosen) });
      }
      return items;
    }
    const rows = base.filter((item) => selectedKeys.has(itemKey(item))).map((item) => item.row);
    const warned = rows.filter((r) => issuesFor(r).active.length > 0);
    const quiet = rows.filter((r) => issuesFor(r).dismissed.length > 0);
    const count = (n: number) => (chosen.length > 1 ? ` (${n})` : "");
    if (warned.length) {
      items.push({ label: `Dismiss warnings${count(warned.length)}`, onSelect: () => setIssuesDismissed(warned, false) });
    }
    if (quiet.length) {
      items.push({ label: `Bring back warnings${count(quiet.length)}`, onSelect: () => setIssuesDismissed(quiet, true) });
    }
    if (view.kind === "tag_list") {
      items.push({ label: `Remove from Tag List${plural}`, danger: true, onSelect: () => editTagList({ remove: chosen }) });
    }
    if (editablePlaylist) {
      items.push({ label: `Remove from playlist${plural}`, danger: true, onSelect: () => removeSelected.current() });
    }
    items.push({ label: `Remove from collection${plural}`, danger: true, onSelect: () => removeTracks(chosen) });
    return items;
  };
  const reading = view.kind === "device" && usb?.path !== view.path;
  const emptyText = reading
    ? "Reading the stick…"
    : base.length > 0
      ? `No tracks match "${deferredQuery.trim()}".`
      : view.kind === "trash"
        ? "The Trash is empty."
        : view.kind === "tag_list"
          ? "The Tag List is empty. Drag tracks onto it to put them aside for the set."
          : view.kind === "playlist" && playlistIds === null
            ? ""
            : editablePlaylist || stickPlaylist
              ? "This playlist is empty. Drag tracks onto its name in the sidebar, or drop music files here."
              : view.kind === "playlist"
                ? "No tracks match this playlist's rules yet."
                : view.kind === "my_tag"
                  ? "No tracks have this tag yet. Drag tracks onto it, or right-click them and choose My Tags."
                  : "No tracks here.";
  const playlistLength =
    view.kind === "playlist" ? formatLength(base.reduce((sum, item) => sum + (item.row.duration_secs ?? 0), 0)) : null;

  return (
    <div className="app">
      <header className="toolbar">
        <div className="brand">
          Tune<span>Ox</span>
        </div>
        <div className="toolbar-status">
          {loading
            ? loading.total
              ? `Loading ${loading.loaded.toLocaleString()} of ${loading.total.toLocaleString()}…`
              : "Loading…"
            : `${items.length.toLocaleString()} ${items.length === 1 ? "track" : "tracks"}`}
        </div>
        {busy && (
          <div className="toolbar-busy" title="TuneOx carries on while this runs. Loading tracks from that stick is slow until it's done.">
            <span className="spinner" aria-hidden /> <span>{describeBusy(busy)}</span>
            {["export_usb", "sync_usb_sticks", "add_to_device_playlist"].includes(busy.command) && (
              <button
                className="link-button"
                data-tip="Stop before the next track: the stick keeps its last library, and what's copied isn't copied again"
                onClick={() => run("cancel_export", {}).catch(toastError)}
              >
                Cancel
              </button>
            )}
          </div>
        )}
        <button
          className={`toolbar-ai${aiOpen ? " on" : ""}`}
          onClick={() =>
            setAiOpen((open) => {
              localStorage.setItem("ai-open", open ? "0" : "1");
              return !open;
            })
          }
          title="The assistant: ask Claude to do things in TuneOx"
        >
          ✦ Assistant
        </button>
        <div className="toolbar-decks">
          <div className="segmented" role="radiogroup" aria-label="Waveform colour">
            {STYLES.map(([style, label]) => (
              <button
                key={style}
                role="radio"
                aria-checked={decks.style === style}
                className={decks.style === style ? "on" : ""}
                title="Waveform colour"
                onClick={() => deckSettings.update({ style })}
              >
                {label}
              </button>
            ))}
          </div>
          <div
            className="segmented compact"
            role="radiogroup"
            aria-label="Quantize resolution"
            title="Quantize resolution (both decks): with Q on, cue, loop and hot cue points snap to this"
          >
            <span className="seg-label">Q</span>
            {QUANTIZE_LABELS.map(([beats, label]) => (
              <button
                key={beats}
                role="radio"
                aria-checked={decks.quantizeBeats === beats}
                className={decks.quantizeBeats === beats ? "on" : ""}
                onClick={() => setQuantizeValue(beats)}
              >
                {label}
              </button>
            ))}
          </div>
          <div
            className="segmented compact"
            role="radiogroup"
            aria-label="Beat sync aligns"
            title="BEAT SYNC aligns beats (as rekordbox does), or whole bars, downbeat to downbeat"
          >
            <span className="seg-label">SYNC</span>
            {(["beat", "bar"] as const).map((unit) => (
              <button
                key={unit}
                role="radio"
                aria-checked={decks.syncPhase === unit}
                className={decks.syncPhase === unit ? "on" : ""}
                onClick={() => setSyncPhase(unit)}
              >
                {unit.toUpperCase()}
              </button>
            ))}
          </div>
          <button
            className={`tool-toggle${decks.smartCue ? " on" : ""}`}
            aria-pressed={decks.smartCue}
            title="Smart Cue (rekordbox, off by default): pressing a hot cue also moves the cue point there; the cue marker and CUE take the pad's colour"
            onClick={() => setSmartCue(!decks.smartCue)}
          >
            Smart Cue
          </button>
          <button
            className={`tool-toggle${decks.autoCue !== "off" ? " on" : ""}`}
            title="Auto Cue: where a deck parks when a track loads. Click to cycle: off (0:00) → first beat → first memory cue → first sound above the level"
            onClick={() => setAutoCue(AUTO_CUE_NEXT[decks.autoCue])}
          >
            {AUTO_CUE_LABEL[decks.autoCue]}
          </button>
          {decks.autoCue === "first_sound" && (
            <select
              className="tool-toggle on"
              title="Auto Cue level: the first sound louder than this is where a deck parks"
              value={decks.autoCueLevel}
              onChange={(e) => setAutoCue("first_sound", Number(e.target.value))}
            >
              {AUTO_CUE_LEVELS.map((db) => (
                <option key={db} value={db}>
                  {db} dB
                </option>
              ))}
            </select>
          )}
          <button
            className={`tool-toggle${decks.hotCueAutoLoad ? " on" : ""}`}
            aria-pressed={decks.hotCueAutoLoad}
            title="Hot cue auto load (on by default): loading fills the pads with the track's hot cues. Off: pads start empty and pressing one recalls its saved cue"
            onClick={() => setHotCueAutoLoad(!decks.hotCueAutoLoad)}
          >
            Hot Cue Load
          </button>
          <button
            className={`tool-toggle${decks.mixerOpen ? " on" : ""}`}
            title="Show channel faders, EQ and master volume"
            onClick={() => deckSettings.update((s) => ({ mixerOpen: !s.mixerOpen, decksVisible: true }))}
          >
            Mixer
          </button>
          <button
            className={`tool-toggle${decks.decksVisible ? " on" : ""}`}
            title="Show or hide the dual player"
            onClick={() => deckSettings.update((s) => ({ decksVisible: !s.decksVisible }))}
          >
            Decks
          </button>
        </div>
      </header>

      {error && (
        <div className="banner error" role="alert">
          {error}
          <button onClick={() => setError(null)}>Dismiss</button>
        </div>
      )}

      {decks.decksVisible && (
        <>
          <DualPlayer />
          <Splitter name={decks.fourDecks ? "decks-h4" : "decks-h"} axis="y" resizes="before" min={300} max={900} />
        </>
      )}

      <div className="body">
        <Sidebar
          playlists={playlists}
          trackCount={tracks.size}
          trashCount={trash.length}
          histories={histories}
          myTags={myTags}
          myTagEdits={myTagEdits}
          devices={devices}
          usb={usb}
          openStick={openStick}
          onToggleStick={(path) => {
            if (document.body.classList.contains("dragging-tree")) return;
            setOpenStick((open) => (open === path ? null : path));
            // One stick is read at a time.
            if (view.kind === "device" && view.path !== path) setView({ kind: "device", path, playlist: null });
          }}
          revealed={revealed}
          view={view}
          onSelect={(v) => {
            if (v.kind === "device") setOpenStick(v.path);
            setView(v);
            setSelectedKeys(new Set());
            setSort(null);
          }}
          edits={edits}
          deviceEdits={deviceEdits}
          onSmart={setSmart}
          onExport={(path) => setExporting({ path })}
          onPlaylistFile={playlistFile}
          footer={
            <>
              <button
                className="icon-button"
                disabled={adding}
                data-tip={adding ? "Adding music…" : "Add music…"}
                aria-label="Add music"
                onClick={(e) => {
                  const rect = e.currentTarget.getBoundingClientRect();
                  setAddMenu({ x: rect.left, y: rect.top - 70 });
                }}
              >
                <PlusIcon />
              </button>
              <button
                className="icon-button"
                data-tip="Export to USB…"
                aria-label="Export to USB"
                onClick={() => setExporting({ path: null })}
              >
                <ExportIcon />
              </button>
              <button
                className="icon-button"
                data-tip={importing ? progressLabel(importing) : "Import, watch folders, export to rekordbox…"}
                aria-label="Import"
                onClick={(e) => {
                  const rect = e.currentTarget.getBoundingClientRect();
                  setImportMenu({ x: rect.left, y: rect.top - 70 });
                }}
                disabled={importing !== null}
              >
                <ImportIcon />
              </button>
              <button
                className="icon-button"
                data-tip="Back up or restore the library"
                aria-label="Library backups"
                onClick={(e) => {
                  const rect = e.currentTarget.getBoundingClientRect();
                  setBackupMenu({ x: rect.left, y: rect.top - 70 });
                }}
              >
                <BackupIcon />
              </button>
              <button
                className="icon-button"
                data-tip="Audio output: device, sample rate, buffer"
                aria-label="Audio output"
                onClick={() => setAudioOpen(true)}
              >
                <SpeakerIcon />
              </button>
              <button
                className="icon-button"
                data-tip="Keyboard: change the deck keys"
                aria-label="Keyboard"
                onClick={() => setKeysOpen(true)}
              >
                <KeyboardIcon />
              </button>
              {analyzing > 0 && (
                <span className="analyzing">
                  Analyzing {analyzing} {analyzing === 1 ? "track" : "tracks"}…{" "}
                  <button className="link-button" onClick={() => api.cancelAnalysis()} data-tip="Stop analysing the tracks still waiting">
                    Stop
                  </button>
                </span>
              )}
              {missing.length > 0 && (
                <button className="link-button review-button" onClick={() => setRelocating(true)}>
                  Missing files ({missing.length})
                </button>
              )}
              {dupes.tracks.length + dupes.playlists.length > 0 && (
                <button className="link-button review-button" onClick={() => setDeduping(true)}>
                  Duplicates ({dupes.tracks.length + dupes.playlists.length})
                </button>
              )}
              {staged > 0 && (
                <button className="link-button review-button" onClick={() => setReviewing(true)}>
                  Review changes ({staged})
                </button>
              )}
            </>
          }
        />
        <Splitter name="sidebar-w" axis="x" resizes="before" min={160} max={480} />
        <main className="main">
          {empty ? (
            <Welcome importing={importing} onImport={() => runImport()} onAddMusic={pickMusic} />
          ) : (
            <>
              <div className="view-title">
                {view.kind === "playlist" && (
                  <PlaylistArtwork playlistId={view.id} trackCount={base.length} />
                )}
                <h1>{title}</h1>
                {view.kind === "trash" && (
                  <>
                    <span className="muted">
                      Removed tracks. Restore puts them back in their playlists; the audio files are never deleted.
                    </span>
                    {trash.length > 0 && (
                      <button className="link-button danger-link" onClick={() => setEmptyAsk("all")}>
                        Empty Trash
                      </button>
                    )}
                  </>
                )}
                {playlistLength && (
                  <span className="muted">
                    {base.length.toLocaleString()} {base.length === 1 ? "track" : "tracks"} · {playlistLength}
                  </span>
                )}
                {onDevice && (
                  <span className="muted">
                    {usb?.path === view.path
                      ? "Drag a track to a deck, or double-click it. Drag tracks onto a stick playlist to add them."
                      : "Reading the stick…"}
                  </span>
                )}
                {!onDevice && !playlistLength && lastImport && (
                  <span className="muted">
                    Imported {lastImport.tracks.found.toLocaleString()} tracks ({lastImport.tracks.created.toLocaleString()} new), {lastImport.playlists.found} playlists and{" "}
                    {lastImport.cues.toLocaleString()} cues in {(lastImport.elapsed_ms / 1000).toFixed(1)} s
                  </span>
                )}
                {/* Right above the list it filters, not up in the toolbar. */}
                {view.kind !== "explorer" && (
                  <input
                    ref={searchRef}
                    className="search"
                    type="search"
                    placeholder="Search title, artist, album, genre, label…"
                    value={query}
                    onChange={(e) => setQuery(e.target.value)}
                    onKeyDown={(e) => e.key === "Escape" && setQuery("")}
                    spellCheck={false}
                  />
                )}
              </div>
              {view.kind === "explorer" ? (
                <Explorer
                  path={view.path}
                  onOpen={(path) => setView({ kind: "explorer", path })}
                  onAdd={async (paths) => {
                    const r = await attempt(api.addFiles(paths));
                    if (!r) return [];
                    await load();
                    const parts = [`Added ${r.added.length} ${r.added.length === 1 ? "track" : "tracks"}`];
                    if (r.already_in_library) parts.push(`${r.already_in_library} already in the collection`);
                    if (r.failed_count) parts.push(unreadable(r));
                    toast(parts.join(" · "));
                    if (r.added.length) analyze();
                    return r.track_ids;
                  }}
                  onLoad={loadToFreeDeck}
                />
              ) : (
              <TrackTable
                items={items}
                issues={issuesFor}
                onToggleIssues={toggleIssues}
                selectedId={selectedId}
                selectedKeys={selectedKeys}
                onSelect={(id, keys) => {
                  setSelectedId(id);
                  setSelectedKeys(keys);
                }}
                sort={sort}
                onSort={onSort}
                filter={filter}
                onRowMouseDown={(dragged, e) =>
                  beginTrackDrag(
                    dragged.map((i) => i.row.id),
                    dragged.length > 1
                      ? `${dragged.length} tracks`
                      : [dragged[0].row.title, dragged[0].row.artist].filter(Boolean).join(" · "),
                    e,
                    reorderable && openPlaylist !== null
                      ? { playlistId: openPlaylist, positions: dragged.map((i) => i.position - 1) }
                      : undefined,
                  )
                }
                dropRows={reorderable ? "row" : editablePlaylist ? "row-sorted" : undefined}
                empty={emptyText}
                onRate={(id, rating) => setMarks([id], { rating })}
                onRowDoubleClick={loadToFreeDeck}
                onRowContextMenu={(_trackId, x, y) => setMenu({ x, y })}
              />
              )}
            </>
          )}
          <Toasts />
        </main>
        {!empty && (
          <>
            <Splitter name="detail-w" axis="x" resizes="after" min={220} max={640} />
            <TrackDetail
              trackId={selectedId}
              version={detailVersion}
              onEdit={() => editSelected.current()}
              rowOf={onDevice ? undefined : (id) => tracks.get(id)}
            />
          </>
        )}
        {aiOpen && <Splitter name="ai-w" axis="x" resizes="after" min={280} max={720} />}
        <AiPanel
          hidden={!aiOpen}
          context={aiContext}
          onReview={() => setReviewing(true)}
          onShowTracks={(title, ids) => setView({ kind: "assistant", title, ids })}
        />
      </div>
      {menu && <ContextMenu x={menu.x} y={menu.y} items={trackMenuItems()} onClose={closeMenu} />}
      {stickDeleteAsk && view.kind === "device" && (
        <Dialog
          title={`Delete ${stickDeleteAsk.length} ${stickDeleteAsk.length === 1 ? "track" : "tracks"} from the stick?`}
          message="They leave every playlist on the stick, and their audio files are deleted from it. Your collection on this computer isn't touched. This can't be undone."
          confirmLabel="Delete"
          danger
          onCancel={() => setStickDeleteAsk(null)}
          onSubmit={() => {
            // The list has the tracks' IDs in the library; the stick knows its own.
            const [path, ids] = [view.path, stickDeleteAsk.flatMap((id) => usb?.stickIds.get(id) ?? [])];
            setStickDeleteAsk(null);
            stickEdit(api.deleteDeviceTracks(path, ids)).then((r) => {
              if (!r) return;
              toast(`Deleted ${tracksDeleted(r)} from the stick`);
              setSelectedKeys(new Set());
            });
          }}
        />
      )}
      {emptyAsk && (
        <Dialog
          title={
            emptyAsk === "all"
              ? `Empty the Trash (${trash.length} ${trash.length === 1 ? "track" : "tracks"})?`
              : `Remove ${emptyAsk.length} ${emptyAsk.length === 1 ? "track" : "tracks"} from TuneOx?`
          }
          message="They leave TuneOx and their places in playlists are forgotten. The audio files stay on disk: adding a file again brings its track back, with its cues."
          confirmLabel={emptyAsk === "all" ? "Empty Trash" : "Remove"}
          danger
          onCancel={() => setEmptyAsk(null)}
          onSubmit={() => emptyTrash(emptyAsk)}
        />
      )}
      {editing && (
        <EditTracks tracks={editing} onStick={onDevice} onCancel={() => setEditing(null)} onSave={(changes) => saveEdits(editing, changes)} />
      )}
      {addMenu && (
        <ContextMenu
          x={addMenu.x}
          y={addMenu.y}
          onClose={() => setAddMenu(null)}
          items={[
            { label: "Choose files…", onSelect: () => pickMusic(false) },
            { label: "Choose a folder (adds everything in it)…", onSelect: () => pickMusic(true) },
          ]}
        />
      )}
      {importMenu && (
        <ContextMenu
          x={importMenu.x}
          y={importMenu.y}
          onClose={() => setImportMenu(null)}
          items={[
            { label: "rekordbox library on this Mac", onSelect: () => runImport() },
            { label: "rekordbox XML file…", onSelect: pickXml },
            { label: "Apple Music library", onSelect: importAppleMusic },
            { label: "Export a rekordbox XML file…", onSelect: exportXml },
            { label: "Watch a folder…", onSelect: watchFolder },
            ...watchFolders.map((f) => ({
              label: `Stop watching ${f.split("/").pop()}`,
              onSelect: () => saveWatchFolders(watchFolders.filter((x) => x !== f)),
            })),
          ]}
        />
      )}
      {audioOpen && <AudioDialog onClose={() => setAudioOpen(false)} />}
      {keysOpen && <KeyboardDialog onClose={() => setKeysOpen(false)} />}
      {backupMenu && (
        <ContextMenu
          x={backupMenu.x}
          y={backupMenu.y}
          onClose={() => setBackupMenu(null)}
          items={[
            { label: "Back up now", onSelect: backUp },
            { label: "Restore from a backup…", onSelect: pickBackup },
          ]}
        />
      )}
      {restoring && (
        <Dialog
          title="Restore the library?"
          message={`Everything in the library (tracks, tags, cues, playlists, history) is replaced with the backup "${restoring.split("/").pop()}". Your library as it is now is backed up first, and Undo puts it back. Audio files aren't touched.`}
          confirmLabel="Restore"
          danger
          onSubmit={() => {
            const path = restoring;
            setRestoring(null);
            restore(path);
          }}
          onCancel={() => setRestoring(null)}
        />
      )}
      {dropping && <div className="drop-banner">{dropping}</div>}
      {ask?.kind === "new" && (
        <Dialog
          title={`New playlist with ${ask.trackIds.length} ${ask.trackIds.length === 1 ? "track" : "tracks"}`}
          initial="New playlist"
          confirmLabel="Create"
          onCancel={() => setAsk(null)}
          onSubmit={(name) => {
            setAsk(null);
            newPlaylistWith(name, ask.trackIds);
          }}
        />
      )}
      {ask?.kind === "dupes" && (
        <Dialog
          title={`Already in "${ask.playlist.name}"`}
          message={
            ask.dupes === ask.trackIds.length
              ? ask.dupes === 1
                ? "This track is already in the playlist."
                : `All ${ask.dupes} tracks are already in the playlist.`
              : `${ask.dupes} of ${ask.trackIds.length} tracks are already in the playlist.`
          }
          confirmLabel={ask.dupes === ask.trackIds.length ? "Add anyway" : "Skip those"}
          altLabel={ask.dupes === ask.trackIds.length ? undefined : "Add all"}
          onAlt={() => {
            setAsk(null);
            addTracks(ask.playlist.id, ask.trackIds, true);
          }}
          onCancel={() => setAsk(null)}
          onSubmit={async () => {
            setAsk(null);
            if (ask.dupes === ask.trackIds.length) {
              addTracks(ask.playlist.id, ask.trackIds, true);
              return;
            }
            const existing = new Set((await attempt(api.playlistTrackIds(ask.playlist.id))) ?? []);
            addTracks(
              ask.playlist.id,
              ask.trackIds.filter((id) => !existing.has(id)),
              true,
            );
          }}
        />
      )}
      {exporting && (
        <ExportDialog
          devices={devices}
          playlists={playlists}
          initialPath={exporting.path ?? devicePath}
          trackCount={tracks.size}
          onClose={() => setExporting(null)}
          onError={(e) => toastError(e)}
          onDone={(path, report) => {
            setStickVersion((v) => v + 1);
            toast(exportSummary(stickName(path), report));
            if (report.history_plays > 0 || report.cue_changes > 0) load(); // history, play counts, cues
          }}
        />
      )}
      {smart && (
        <SmartPlaylistDialog
          playlist={"playlist" in smart ? smart.playlist : undefined}
          parent={"parent" in smart ? smart.parent : undefined}
          myTags={myTags}
          onCreate={async (name, parent) => {
            const id = await edits.create(parent, false, name);
            if (id !== null) setView({ kind: "playlist", id });
          }}
          onGroup={(field, name, parentId) => edits.group(field, { name, parentId })}
          onDone={async (id, name) => {
            setPlaylists(await api.playlists());
            pushUndo("playlist" in smart ? `Changed the rules of "${name}"` : `Created ${name}`, [
              "create_smart_playlist",
              "update_smart_playlist",
              "rename_playlist",
            ]);
            if (openPlaylistRef.current === id) setPlaylistIds(await api.playlistTrackIds(id));
            else setView({ kind: "playlist", id });
          }}
          onClose={() => setSmart(null)}
        />
      )}
      {analysisSettings && (
        <AnalysisSettingsDialog
          tracks={analysisSettings.length}
          onClose={() => setAnalysisSettings(null)}
          onAnalyze={async () => {
            if (onDevice) analysisSettings.forEach((id) => analyzedForStick.current.add(id));
            const n = await analyze(analysisSettings);
            toast(n ? `Analysing ${n} track${n > 1 ? "s" : ""}` : "Their analysis is locked");
          }}
        />
      )}
      {editMode && (
        <EditModeDialog
          trackId={editMode.id}
          title={editMode.title}
          onRendered={load}
          onClose={() => setEditMode(null)}
        />
      )}
      {deduping && (
        <DuplicatesDialog
          groups={dupes.tracks}
          playlistGroups={dupes.playlists}
          tracks={tracks}
          playlists={playlists}
          onMerged={(n) => {
            pushUndo(`Merged ${n} duplicate ${n === 1 ? "track" : "tracks"} (they're in the trash)`, ["merge_duplicate_tracks"]);
            load();
          }}
          onClose={() => setDeduping(false)}
        />
      )}
      {relocating && (
        <MissingFilesDialog
          missing={missing}
          onChanged={() => {
            api.missingFiles().then(setMissing, () => {});
            load();
          }}
          onClose={() => setRelocating(false)}
        />
      )}
      {reviewing && (
        <ReviewDialog
          tracks={tracks}
          onClose={() => {
            setReviewing(false);
            refreshStaged().catch(() => {});
          }}
          onApplied={(title) => {
            pushUndo(`Applied: ${title}`, ["apply_change_set"]);
            load();
          }}
        />
      )}
      <NamePrompt />
    </div>
  );
}

type StemState = { track_id: number; state: "none" | "separating" | "done" | "failed"; error?: string };

/** Says how a stem separation went, once its last track is done. */
async function followStems(ids: number[]): Promise<void> {
  for (;;) {
    const tracks = await run<StemState[]>("stems_status", { track_ids: ids });
    if (!tracks.some((t) => t.state === "separating")) {
      const done = tracks.filter((t) => t.state === "done").length;
      const failed = tracks.filter((t) => t.state === "failed");
      if (done) toast(`Stems ready for ${done} ${done === 1 ? "track" : "tracks"}`);
      if (failed.length) {
        toastError(`Stems failed for ${failed.length} ${failed.length === 1 ? "track" : "tracks"}: ${failed[0].error}`);
      }
      return;
    }
    await new Promise((r) => setTimeout(r, 2000));
  }
}

function progressLabel(p: Progress | "starting"): string {
  if (p === "starting") return "Starting import…";
  return p.total > 1 ? `${capitalize(p.stage)}… ${Math.round((100 * p.done) / p.total)}%` : `${capitalize(p.stage)}…`;
}

function capitalize(text: string) {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** "2 couldn't be read: a.mp3, b.wav", naming the first three. */
function unreadable(r: AddFilesReport): string {
  const names = r.failed.slice(0, 3).map((f) => f.path.split("/").pop());
  const more = r.failed_count - names.length;
  return `${r.failed_count} couldn't be read: ${names.join(", ")}${more > 0 ? ` and ${more} more` : ""}`;
}

function Welcome({
  importing,
  onImport,
  onAddMusic,
}: {
  importing: Progress | "starting" | null;
  onImport: () => void;
  onAddMusic: (folder: boolean) => void;
}) {
  const percent = importing && importing !== "starting" && importing.total > 1 ? (100 * importing.done) / importing.total : null;
  return (
    <div className="welcome">
      <h1>Bring your rekordbox library</h1>
      <p>
        TuneOx reads your tracks, playlists, cues and beat grids straight from rekordbox. rekordbox's files are only
        read, never changed, and you can re-import any time.
      </p>
      <button className="primary" onClick={onImport} disabled={importing !== null}>
        {importing ? progressLabel(importing) : "Import from rekordbox"}
      </button>
      <p className="muted">
        No rekordbox?{" "}
        <button className="link-inline" onClick={() => onAddMusic(false)}>
          Add music files
        </button>
        ,{" "}
        <button className="link-inline" onClick={() => onAddMusic(true)}>
          a whole folder
        </button>{" "}
        or drop them here.
      </p>
      {importing && (
        <div className="progress">
          <div className="progress-bar" style={{ width: percent != null ? `${percent}%` : "8%" }} />
        </div>
      )}
    </div>
  );
}
