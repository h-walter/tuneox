// Typed access to TuneOx commands. Every call goes through the same command
// registry the CLI and MCP server use (crates/tuneox-commands).

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { Beat, OutputInfo } from "./decks/types";
import type { EditSegment } from "./edit/model";

export type TrackColor =
  | "pink"
  | "red"
  | "orange"
  | "yellow"
  | "green"
  | "aqua"
  | "blue"
  | "purple";

export interface Track {
  id: number;
  path: string;
  title: string;
  artist: string | null;
  album: string | null;
  genre: string | null;
  label: string | null;
  remixer: string | null;
  composer?: string | null;
  comment: string | null;
  /** Classic notation, e.g. "Am", "F#m", "Db". */
  key: string | null;
  bpm: number | null;
  duration_secs: number | null;
  rating: number;
  color: TrackColor | null;
  file_type: string | null;
  sample_rate: number | null;
  bit_depth: number | null;
  bitrate: number | null;
  file_size: number | null;
  play_count: number;
  year: number | null;
  track_number: number | null;
  date_added: string | null;
  /** Playback gain for loudness matching, dB (rekordbox Auto Gain). */
  auto_gain_db: number | null;
  /** Analysis leaves BPM, key and grid alone; the grid can't be edited. */
  analysis_locked?: boolean;
}

export type PlaylistKind = "folder" | "playlist" | "smart";

export interface Playlist {
  id: number;
  parent_id: number | null;
  name: string;
  kind: PlaylistKind;
  position: number;
  track_count: number;
  /** Icon colour, rekordbox's palette: 1 pink … 8 purple; absent for none. */
  color?: number;
  /** Set on a smart folder: it keeps a smart playlist per value of this. */
  group_by?: GroupField;
}

/** EDIT mode: a track's arrangement (`get_track_edit`). */
export interface TrackEdit {
  track_id: number;
  edit: { segments: EditSegment[] };
  saved: boolean;
  beats: Beat[];
  length_us: number;
}

/** A playlist after a change to its tracks. */
export interface PlaylistTracks {
  playlist: Playlist;
  track_ids: number[];
}

export interface Cue {
  /** 0 = A … 7 = H; null for memory cues. */
  hot_cue: number | null;
  start_us: number;
  end_us: number | null;
  color: number | null;
  comment: string | null;
}

export interface GridSummary {
  beats: number;
  first_beat_us: number;
  first_beat_bar_position: number;
  constant_bpm: number | null;
}

export interface TrackDetails {
  track: Track;
  cues: Cue[];
  beat_grid: GridSummary | null;
}

export interface Summary {
  tracks: number;
  playlists: number;
  folders: number;
  cues: number;
  beat_grids: number;
  library_path: string | null;
}

export interface Counts {
  found: number;
  created: number;
  updated: number;
}

export interface ImportReport {
  dry_run: boolean;
  tracks: Counts;
  playlists: Counts;
  cues: number;
  beat_grids: number;
  missing_audio_files: number;
  missing_analysis_files: number;
  warnings: string[];
  elapsed_ms: number;
}

/** A mounted drive (a USB stick), with or without a library on it. */
export interface Device {
  name: string;
  path: string;
  /** Has export.pdb, which TuneOx can browse. */
  device_library: boolean;
  onelibrary: boolean;
  /** This build can write OneLibrary (newer players). */
  onelibrary_writable: boolean;
  /** TuneOx exported to it last. */
  tuneox: boolean;
}

export interface ExportReport {
  tracks: number;
  playlists: number;
  audio_copied: number;
  bytes_copied: number;
  /** Audio still to copy, and the stick's free space before it. */
  bytes_to_copy: number;
  free_bytes: number | null;
  analysed: number;
  missing: string[];
  backup: string | null;
  /** OneLibrary was written too, for newer players. */
  newer_players: boolean;
  /** Plays from the stick's history brought home before it was replaced. */
  history_plays: number;
  /** Audio and analysis files only an earlier export needed, removed from the stick. */
  removed: number;
  /** Cue changes made on players brought home first. */
  cue_changes: number;
  /** What a player couldn't take and was left off (stick limits). */
  warnings: string[];
}

/** A My Tag column (parent_id null) or a tag in one, from rekordbox. */
export type GroupField = "genre" | "artist" | "label" | "key" | "bpm" | "year";

export type SmartField =
  | "title"
  | "artist"
  | "album"
  | "genre"
  | "label"
  | "remixer"
  | "comment"
  | "key"
  | "bpm"
  | "rating"
  | "color"
  | "year"
  | "plays"
  | "added"
  | "format"
  | "my_tag";
export type SmartOp = "is" | "is_not" | "contains" | "not_contains" | "at_least" | "at_most" | "less_than" | "between" | "in_last_days" | "empty";
export interface SmartRule {
  field: SmartField;
  op: SmartOp;
  value: string;
  value2?: string;
}
/** A smart playlist's rules (`create_smart_playlist`). */
export interface SmartRules {
  rules: SmartRule[];
  /** Any rule rather than all. */
  any: boolean;
  /** At most this many, newest first. */
  limit?: number;
}

export interface MyTag {
  id: number;
  parent_id: number | null;
  name: string;
  /** Collection tracks with this tag. */
  tracks: number;
}

/** A play history session brought home from a stick. */
export interface HistorySession {
  id: number;
  /** As the player named it, e.g. "HISTORY 001". */
  name: string;
  /** The stick it came from. */
  source: string;
  /** Milliseconds since 1970. */
  imported_at: number;
  plays: number;
}

export interface UsbPlaylist {
  id: number;
  parent_id: number | null;
  name: string;
  is_folder: boolean;
  track_ids: number[];
  /** Which of the stick's libraries it's in: both, or only the older/newer players' one. */
  format: UsbFormat;
}

export type UsbFormat = "both" | "device_library" | "onelibrary";

/** A play history the players recorded on a stick ("HISTORY 001", …). */
export interface UsbHistory {
  id: number;
  name: string;
  /** In play order. */
  track_ids: number[];
  format: UsbFormat;
}

/** A stick's tracks (ids are the stick's own, not library ids), playlists and histories. */
/** A device library backup (`backup_usb`). */
export interface UsbBackup {
  path: string;
  stick_name: string;
  stick_id: string | null;
  /** Seconds since 1970. */
  created_at: number;
  device_library: boolean;
  onelibrary: boolean;
  audio: boolean;
  files: number;
  bytes: number;
}

export interface DeletedTracks {
  tracks: number;
  files: number;
}

export interface UsbLibrary {
  name: string;
  tracks: Track[];
  playlists: UsbPlaylist[];
  histories: UsbHistory[];
}

export interface Progress {
  command: string;
  stage: string;
  done: number;
  total: number;
}

/** `analysis_status` output. */
export interface AnalysisStatus {
  queued: number;
  running: number;
  done: number;
  failed: number;
  seq: number;
  finished: number[];
}

export interface LibraryEdit {
  id: number;
  command: string;
  made_at: number;
  rows: number;
  undone: boolean;
  /** TuneOx made it by itself (a stick plugged in, a watched folder). */
  background: boolean;
}

export function run<T>(name: string, input: object = {}): Promise<T> {
  return invoke<T>("run_command", { name, input });
}

export interface AddFilesReport {
  added: number[];
  /** Every readable file's track, new or not, in order. */
  track_ids: number[];
  already_in_library: number;
  failed: { path: string; error: string }[];
  failed_count: number;
  not_audio: number;
}

export interface TrackIssueData {
  quality: { track_id: number; quality: "low" | "medium" | "full" | "unclear"; cutoff_hz?: number }[];
  dismissed: { track_id: number; issue: string }[];
  stale_grids: number[];
}

export const api = {
  /** Measures where tracks' sound stops and keeps the result; skips files already checked. */
  checkAudioQuality: (ids: number[]) =>
    run<{ files: { track_id?: number; cutoff_hz?: number }[] }>("check_audio_quality", {
      track_ids: ids,
      only_unchecked: true,
    }),
  listTrackIssues: () => run<TrackIssueData>("list_track_issues"),
  dismissTrackIssues: (ids: number[], issues: string[], restore: boolean) =>
    run("dismiss_track_issues", { track_ids: ids, issues, restore }),
  removeTracks: (ids: number[]) => run<{ count: number }>("remove_tracks", { ids }),
  listMyTags: () => run<{ tags: MyTag[] }>("list_my_tags").then((r) => r.tags),
  myTagTrackIds: (id: number) =>
    run<{ track_ids: number[] }>("get_my_tag_tracks", { id }).then((r) => r.track_ids),
  /** For each tag any of these tracks has: how many of them have it. */
  tracksMyTags: (trackIds: number[]) =>
    run<{ tags: { track_id: number; my_tag_id: number }[] }>("get_tracks_my_tags", { track_ids: trackIds }).then((r) => {
      const counts = new Map<number, number>();
      for (const t of r.tags) counts.set(t.my_tag_id, (counts.get(t.my_tag_id) ?? 0) + 1);
      return counts;
    }),
  tagTracks: (id: number, trackIds: number[]) => run<{ count: number }>("tag_tracks", { id, track_ids: trackIds }),
  untagTracks: (id: number, trackIds: number[]) => run<{ count: number }>("untag_tracks", { id, track_ids: trackIds }),
  createMyTag: (name: string, columnId: number | null) =>
    run<{ id: number }>("create_my_tag", columnId === null ? { name } : { name, column_id: columnId }),
  renameMyTag: (id: number, name: string) => run<{ tags: MyTag[] }>("rename_my_tag", { id, name }),
  moveMyTag: (id: number, columnId: number | null, position: number) =>
    run<{ tags: MyTag[] }>("move_my_tag", columnId === null ? { id, position } : { id, column_id: columnId, position }),
  deleteMyTag: (id: number) => run<{ count: number }>("delete_my_tag", { id }),
  listHistory: () => run<{ sessions: HistorySession[] }>("list_history").then((r) => r.sessions),
  /** Collection track IDs in play order; plays of tracks not in the collection are left out. */
  historyTrackIds: (id: number) =>
    run<{ plays: { track_id: number | null }[] }>("get_history", { id }).then((r) =>
      r.plays.flatMap((p) => (p.track_id === null ? [] : [p.track_id])),
    ),
  /** Brings a stick's changes home: history, new songs and playlists, tag and cue edits. */
  importUsbChanges: (path: string) => run<UsbChanges>("import_usb_changes", { path }),
  importUsbLibrary: (path: string) =>
    run<{ home: UsbChanges; folder_id: number; playlists: number; folders: number; skipped_entries: number }>(
      "import_usb_library",
      { path },
    ),
  listTrash: () => run<{ tracks: (Track & { trashed_at: number })[] }>("list_trash").then((r) => r.tracks),
  restoreFromTrash: (ids: number[]) => run<{ count: number }>("restore_from_trash", { ids }),
  emptyTrash: (ids?: number[]) => run<{ count: number }>("empty_trash", ids ? { ids } : {}),
  setAnalysisLock: (ids: number[], locked: boolean) =>
    run<{ count: number }>("set_analysis_lock", { ids, locked }),
  audioDevices: () => run<AudioDevices>("list_audio_devices"),
  setAudioDevice: (choice: OutputChoice) => run<OutputChoice>("set_audio_device", choice),
  updateTracks: (ids: number[], changes: object) =>
    run<{ updated: number }>("update_tracks", { ids, ...changes }),
  /** Writes stick tracks' cues, grid and tags to their stick, where they differ. */
  saveToStick: (ids: number[]) =>
    run<{ analysis: number; tags: number; sticks: string[] }>("save_to_stick", { track_ids: ids }),
  analyzeTracks: (ids?: number[]) => run<{ count: number }>("analyze_tracks", ids ? { ids } : {}),
  analysisStatus: (since: number) => run<AnalysisStatus>("analysis_status", { since }),
  cancelAnalysis: () => run<{ count: number }>("cancel_analysis"),
  addFiles: (paths: string[]) => run<AddFilesReport>("add_files", { paths }),
  /** Copies tracks into ~/Music/TuneOx/Collection and points them at the copies. */
  replaceTrackFile: (trackId: number, path: string) =>
    run<{ path: string }>("replace_track_file", { track_id: trackId, path }),
  /** rekordbox's Convert File Format: new file beside the original, track repointed. */
  convertFiles: (trackIds: number[], format: "wav" | "aiff" | "mp3" | "aac") =>
    run<{ converted: { track_id: number; from: string; path: string }[]; failed: { track_id: number; error: string }[] }>(
      "convert_files",
      { track_ids: trackIds, format },
    ),
  trackEdit: (trackId: number) => run<TrackEdit>("get_track_edit", { track_id: trackId }),
  setTrackEdit: (trackId: number, segments: EditSegment[]) =>
    run<TrackEdit>("set_track_edit", { track_id: trackId, edit: { segments } }),
  clearTrackEdit: (trackId: number) => run<TrackEdit>("clear_track_edit", { track_id: trackId }),
  renderEdit: (trackId: number) =>
    run<{ path: string; duration_secs: number; beats: number; track_id: number | null }>("render_edit", {
      track_id: trackId,
    }),
  /** Split / normalize / import a finished recording, as its settings say. */
  processRecording: (path: string) =>
    run<{ files: string[]; track_ids: number[] }>("process_recording", { path }),
  consolidateTracks: (ids?: number[]) =>
    run<{ copied: number[]; already_inside: number; failed: { path: string; error: string }[]; failed_count: number }>(
      "consolidate_tracks",
      ids ? { ids } : {},
    ),
  summary: () => run<Summary>("library_summary"),
  playlists: () =>
    run<{ playlists: Playlist[] }>("list_playlists").then((r) => r.playlists),
  createPlaylist: (name: string, parentId: number | null, folder: boolean) =>
    run<Playlist>("create_playlist", { name, parent_id: parentId, folder }),
  renamePlaylist: (id: number, name: string) => run<Playlist>("rename_playlist", { id, name }),
  setPlaylistColor: (id: number, color: number | null) => run<Playlist>("set_playlist_color", { id, color }),
  playlistArtwork: (id: number) =>
    run<{ track_id: number | null; media_type: string | null; data_base64: string | null }>("get_playlist_artwork", {
      id,
    }),
  createSmartPlaylist: (name: string, parentId: number | null, rules: SmartRules) =>
    run<Playlist>("create_smart_playlist", { name, parent_id: parentId, rules }),
  updateSmartPlaylist: (id: number, rules: SmartRules) => run<Playlist>("update_smart_playlist", { id, rules }),
  smartPlaylist: (id: number) => run<{ rules: SmartRules | null }>("get_smart_playlist", { id }).then((r) => r.rules),
  movePlaylist: (id: number, parentId: number | null, position: number | null) =>
    run<Playlist>("move_playlist", { id, parent_id: parentId, position }),
  deletePlaylist: (id: number) => run<{ deleted: number }>("delete_playlist", { id }),
  addToPlaylist: (id: number, trackIds: number[], position: number | null = null) =>
    run<PlaylistTracks>("add_to_playlist", { id, track_ids: trackIds, position }),
  setPlaylistTracks: (id: number, trackIds: number[]) =>
    run<PlaylistTracks>("set_playlist_tracks", { id, track_ids: trackIds }),
  removeFromPlaylist: (id: number, positions: number[]) =>
    run<PlaylistTracks>("remove_from_playlist", { id, positions }),
  /** One playlist per value of `field`, in a top-level "By …" folder (replaced if there); on a stick with `path`. */
  /** On a stick (`path`), plain playlists; else a smart folder, `name`d in `parentId` if it's new. */
  groupIntoPlaylists: (field: GroupField, { path, name, parentId }: { path?: string; name?: string; parentId?: number | null } = {}) =>
    run<{ folder_id: number; playlists: number; existed: boolean }>("group_into_playlists", { field, path, name, parent_id: parentId }),
  mergePlaylists: (ids: number[], name: string) => run<PlaylistTracks>("merge_playlists", { ids, name }),
  reorderPlaylist: (id: number, positions: number[], to: number) =>
    run<PlaylistTracks>("reorder_playlist", { id, positions, to }),
  tagListIds: () => run<{ id: number }[]>("get_tag_list").then((r) => r.map((t) => t.id)),
  editTagList: (edit: { add?: number[]; remove?: number[] }) => run<{ id: number }[]>("set_tag_list", edit),
  playlistTrackIds: (id: number) =>
    run<{ track_ids: number[] }>("get_playlist", {
      id,
      include_tracks: false,
    }).then((r) => r.track_ids),
  tracksPage: (offset: number, limit: number) =>
    run<{ tracks: Track[]; total: number }>("list_tracks", { offset, limit }),
  track: (id: number) => run<TrackDetails>("get_track", { id }),
  importRekordbox: () => run<ImportReport>("import_rekordbox", {}),
  importRekordboxXml: (path: string) => run<ImportReport>("import_rekordbox_xml", { path }),
  importM3u: (path: string, parentId: number | null) =>
    run<{ playlist_id: number; name: string; tracks: number; added: number; missing: string[] }>("import_m3u", {
      path,
      parent_id: parentId,
    }),
  exportPlaylistFile: (playlistId: number, path: string) =>
    run<{ path: string; tracks: number }>("export_playlist_file", { playlist_id: playlistId, path }),
  exportRekordboxXml: (path: string) =>
    run<{ tracks: number; playlists: number; cues: number; beat_grids: number }>("export_rekordbox_xml", { path }),
  devices: () => run<{ devices: Device[] }>("list_devices").then((r) => r.devices),
  backupUsb: (path: string) => run<UsbBackup>("backup_usb", { path }),
  usbBackups: () => run<{ backups: UsbBackup[] }>("list_usb_backups").then((r) => r.backups),
  restoreUsb: (backup: string, path: string, force: boolean) =>
    run<{ files: number; bytes: number }>("restore_usb", { backup, path, force }),
  usbLibrary: (path: string) => run<UsbLibrary>("read_usb_library", { path }),
  /** Adds stick tracks to the library (audio stays on the stick); returns library ids. */
  importUsbTracks: (path: string, trackIds: number[]) =>
    run<{ track_ids: number[] }>("import_usb_tracks", { path, track_ids: trackIds }).then((r) => r.track_ids),
  // Stick playlist edits: patch the stick's export.pdb in place.
  createDevicePlaylist: (path: string, name: string, parentId: number | null, folder: boolean) =>
    run<{ id: number }>("create_device_playlist", { path, name, parent_id: parentId, folder }),
  renameDevicePlaylist: (path: string, id: number, name: string) =>
    run<null>("rename_device_playlist", { path, id, name }),
  deleteDevicePlaylist: (path: string, id: number, withTracks = false) =>
    run<DeletedTracks>("delete_device_playlist", { path, id, with_tracks: withTracks }),
  /** Deletes tracks from the stick, audio included. Can't be undone. */
  deleteDeviceTracks: (path: string, trackIds: number[]) =>
    run<DeletedTracks>("delete_device_tracks", { path, track_ids: trackIds }),
  /** Deletes every track and playlist from the stick. Can't be undone. */
  clearDevice: (path: string) => run<DeletedTracks>("clear_device", { path }),
  /** Library track ids; copies audio and analysis to the stick as needed. */
  addToDevicePlaylist: (path: string, id: number, trackIds: number[]) =>
    run<{ added: number; already_there?: number; audio_copied: number; filled_in?: number; missing: string[] }>("add_to_device_playlist", {
      path,
      id,
      track_ids: trackIds,
    }),
  removeFromDevicePlaylist: (path: string, id: number, positions: number[]) =>
    run<null>("remove_from_device_playlist", { path, id, positions }),
  moveDevicePlaylist: (path: string, id: number, parentId: number | null, position: number | null) =>
    run<null>("move_device_playlist", { path, id, parent_id: parentId, position }),
  /** Puts the stick's export.pdb back as it was before its last edit. */
  /** Recent library edits, newest first, from anyone (the app, CLI, MCP). */
  listEdits: (limit = 20) => run<{ edits: LibraryEdit[] }>("list_history_of_edits", { limit }).then((r) => r.edits),
  /** Undoes library edit `id`, if it's still the newest. */
  undoEdit: (id: number) => run<{ edit: LibraryEdit | null; file_errors: string[] }>("undo", { id }),
  undoDeviceEdit: (path: string) => run<{ undone: boolean }>("undo_device_edit", { path }),
  /** Copies stick tracks (library ids) to this Mac's collection; returns the copies' ids. */
  copyUsbTracks: (path: string, trackIds: number[]) =>
    run<{ track_ids: number[] }>("copy_usb_tracks", { path, track_ids: trackIds }).then((r) => r.track_ids),
  /** Writes playlists to a stick for older players; `playlistIds` null = all. */
  relatedTracks: (trackId: number, ruleSet: string | null) =>
    run<{ rule_set: RelatedRuleSet; rule_sets: RelatedRuleSet[]; tracks: { track_id: number; matched: number }[] }>(
      "related_tracks",
      { track_id: trackId, ...(ruleSet ? { rule_set: ruleSet } : {}) },
    ),
  saveRelatedTracksRule: (ruleSet: RelatedRuleSet) =>
    run<{ rule_sets: RelatedRuleSet[] }>("save_related_tracks_rule", { rule_set: ruleSet }),
  duplicateTracks: () =>
    run<{ groups: DuplicateGroup[] }>("find_duplicate_tracks", {}).then((r) => r.groups),
  duplicatePlaylists: () =>
    run<{ groups: number[][] }>("find_duplicate_playlists", {}).then((r) => r.groups),
  mergeDuplicateTracks: (groups: DuplicateGroup[]) => run<{ trashed: number }>("merge_duplicate_tracks", { groups }),
  missingFiles: () => run<{ missing: MissingFile[] }>("list_missing_files", {}).then((r) => r.missing),
  relocateTracks: (input: { moves?: { track_id: number; path: string }[]; from?: string; to?: string }) =>
    run<Relocated>("relocate_tracks", input),
  autoRelocate: (folders: string[]) => run<Relocated>("auto_relocate", { folders }),
  /** TuneOx's own, or with `path` the ones on that stick. */
  playerSettings: (path?: string) =>
    run<{ settings: PlayerSetting[] }>("get_player_settings", { path }).then((r) => r.settings),
  setPlayerSettings: (settings: Record<string, string>, path?: string) =>
    run<{ settings: PlayerSetting[] }>("set_player_settings", { settings, path }).then((r) => r.settings),
  /** `allTracks`: the whole collection goes too, as an "All tracks" playlist. */
  exportUsb: (
    path: string,
    playlistIds: number[] | null,
    replaceExisting: boolean,
    newerPlayers: boolean,
    allTracks = false,
    dryRun = false,
  ) =>
    run<ExportReport>("export_usb", {
      path,
      ...(dryRun ? { dry_run: true } : {}),
      ...(playlistIds ? { playlist_ids: playlistIds } : {}),
      all_tracks: allTracks,
      replace_existing: replaceExisting,
      newer_players: newerPlayers,
    }),
};

/** A device on the PRO DJ LINK network (`link_export_status`). */
export interface LinkPlayer {
  number: number;
  name: string;
  ip: string;
  kind: "player" | "mixer" | "computer" | "other";
}

export interface LinkExportStatus {
  running: boolean;
  interface: string | null;
  ip: string | null;
  device_number: number | null;
  players: LinkPlayer[];
  interfaces: { name: string; ip: string }[];
  warnings: string[];
}

export const linkExport = {
  start: (iface: string | null) =>
    run<LinkExportStatus>("link_export_start", iface ? { interface: iface } : {}),
  stop: () => run<LinkExportStatus>("link_export_stop"),
  status: () => run<LinkExportStatus>("link_export_status"),
};

export function onProgress(
  handler: (progress: Progress) => void,
): Promise<UnlistenFn> {
  return listen<Progress>("tuneox://progress", (event) =>
    handler(event.payload),
  );
}

/** A background job writing to a stick (an export, a sync). */
/** Copies of one song (`find_duplicate_tracks`): the one to keep and the rest. */
export interface DuplicateGroup {
  keep: number;
  others: number[];
}

/** A track whose file isn't where the library says (`list_missing_files`). */
export interface MissingFile {
  track_id: number;
  path: string;
  title: string;
  artist: string | null;
}

export interface Relocated {
  relocated: number[];
  not_found: number;
  ambiguous: number[];
}

/** A Related Tracks condition (`related_tracks`). */
export type RelatedRule =
  | { field: "key"; compatible: boolean }
  | { field: "bpm"; percent: number }
  | { field: "date_added"; days: number }
  | {
      field:
        | "artist"
        | "genre"
        | "label"
        | "color"
        | "comment"
        | "composer"
        | "remixer"
        | "year"
        | "format"
        | "rating"
        | "history"
        | "my_tag";
    };

export interface RelatedRuleSet {
  name: string;
  rules: RelatedRule[];
  /** Any rule rather than all. */
  any: boolean;
}

/** Which audio output to use; null follows the system default. */
export interface OutputChoice {
  device: string | null;
  buffer_frames: number | null;
  sample_rate: number | null;
  routing?: OutputRouting;
}
/** Which of the device's outputs each signal uses (pairs numbered from 1). */
export interface OutputRouting {
  mode: "internal" | "external";
  master: number;
  phones: number | null;
  split_cue: boolean;
  booth: number | null;
}
/** `list_audio_devices`. */
export interface AudioDevices {
  devices: { name: string; default: boolean; sample_rates: number[]; buffer_frames: [number, number] | null }[];
  choice: OutputChoice;
  output: OutputInfo | null;
}

/** A display, player or mixer setting (`get_player_settings`). */
export interface PlayerSetting {
  name: string;
  group: "display" | "player" | "mixer";
  value: string;
  options: string[];
}

export interface UsbChanges {
  history_plays: number;
  tracks_added: number;
  tags_updated: number;
  /** Tracks whose audio file had no artwork and now has the stick's. */
  artwork_added: number;
  cues_updated: number;
  /** Collection tracks whose analysis was only on this stick, now copied to this Mac. */
  analysis_kept: number;
}

export interface Busy {
  command: string;
  /** The stick's mount path, when the job is for one stick. */
  path: string | null;
  stage: string;
  done: number;
  total: number;
}

/** A background job started or moved on (`null`: it finished). */
export function onBusy(handler: (busy: Busy | null) => void): Promise<UnlistenFn> {
  return listen<Busy | null>("tuneox://busy", (event) => handler(event.payload));
}

/** A command from the CLI or an MCP client changed the library. */
export function onLibraryChanged(handler: (command: string) => void): Promise<UnlistenFn> {
  return listen<{ command: string }>("tuneox://library-changed", (event) => handler(event.payload.command));
}

/** Loads the whole library a page at a time, reporting each page as it lands. */
export async function loadAllTracks(
  onPage: (tracks: Track[], loaded: number, total: number) => void,
  pageSize = 5000,
): Promise<void> {
  let offset = 0;
  for (;;) {
    const page = await api.tracksPage(offset, pageSize);
    offset += page.tracks.length;
    onPage(page.tracks, offset, page.total);
    if (page.tracks.length < pageSize || offset >= page.total) return;
  }
}

/** Tokens and dollars spent in the AI panel's chat. */
export interface AgentCost {
  input_tokens: number;
  cached_tokens: number;
  output_tokens: number;
  web_searches: number;
  dollars: number;
}

export type AgentEvent =
  | { kind: "text"; text: string }
  | { kind: "tool"; name: string; input: unknown }
  | { kind: "tool_done"; name: string; ok: boolean; result: string }
  | { kind: "staged"; change_set: unknown }
  | { kind: "refused" }
  | { kind: "show_tracks"; title: string; track_ids: number[] }
  | { kind: "confirm"; name: string; input: unknown }
  | { kind: "cost"; cost: AgentCost };

/** The AI panel's chat, run in the core: status, set_key, send, answer, reset. */
export function agent<T = unknown>(action: string, input: object = {}): Promise<T> {
  return invoke<T>("agent", { action, input });
}

export function onAgent(handler: (event: AgentEvent) => void): Promise<UnlistenFn> {
  return listen<AgentEvent>("tuneox://agent", (event) => handler(event.payload));
}
