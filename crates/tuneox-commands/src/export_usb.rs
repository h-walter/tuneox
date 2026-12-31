//! Export to a USB stick in both of Pioneer's formats, from one plan: the
//! Device Library (`export.pdb` + `exportExt.pdb`) older players read, such
//! as the XDJ-RX3, CDJ-3000 and CDJ-2000NXS2, and OneLibrary
//! (`exportLibrary.db`) newer ones read. Design: docs/specs/usb-export.md.
//!
//! The TuneOx library is the source of truth: each export rewrites the stick's
//! databases in full from it. Audio and analysis files are copied first and
//! the databases last, so a stick pulled mid-export never lists files that
//! aren't there. Anything replaced (a rekordbox-written library, or a
//! OneLibrary that would now be out of date) is moved to
//! `PIONEER/TuneOx/backup-<time>/`, never deleted.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{Cue, Playlist, PlaylistId, PlaylistKind, Track, TrackColor, TrackId};
use tuneox_pioneer::anlz::AnlzFile;
use tuneox_pioneer::pdb::{DeviceLibrary, PdbPlaylist, PdbTrack};
use tuneox_pioneer::{onelibrary, pdb_write};

use crate::stick_home::Home;
use crate::{Command, Context, Effect, Error, Result, stick_manifest};

pub(crate) const REKORDBOX_DIR: &str = "PIONEER/rekordbox";
pub(crate) const MARKER: &str = "PIONEER/TuneOx/stick.json";
/// Database files on a stick that an export replaces.
const DATABASES: [&str; 4] = [
    "export.pdb",
    "exportExt.pdb",
    "exportLibrary.db",
    "exportSyncCore.db",
];

/// rekordbox writes this next to a stick's export.pdb when it crashes while
/// writing the stick, and on its next start moves the stick's databases to
/// `Broken/` and starts afresh (rekordbox 7.3, `removeBrokenDBIfExist`).
pub(crate) const BROKEN_DB: &str = "brokendb";

/// Whether rekordbox marked the stick's library as broken.
pub(crate) fn marked_broken(root: &Path) -> bool {
    root.join(REKORDBOX_DIR).join(BROKEN_DB).is_file()
}

/// Does what rekordbox does with a stick marked broken: moves its databases
/// to `PIONEER/rekordbox/Broken/<name>_<date>.<ext>` and drops the marker.
/// Returns where they went.
fn set_aside_broken(root: &Path) -> Result<Vec<String>> {
    let dir = root.join(REKORDBOX_DIR);
    let broken = dir.join("Broken");
    // Today, local time, as rekordbox names them (`_%Y-%m-%d`).
    // SAFETY: plain libc calls on local values.
    let date = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        format!(
            "{:04}-{:02}-{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday
        )
    };
    let mut moved = Vec::new();
    for name in DATABASES.into_iter().filter(|f| dir.join(f).is_file()) {
        std::fs::create_dir_all(&broken)?;
        let (stem, ext) = name.split_once('.').unwrap_or((name, ""));
        let mut to = broken.join(format!("{stem}_{date}.{ext}"));
        let mut n = 2;
        while to.exists() {
            to = broken.join(format!("{stem}_{date} ({n}).{ext}"));
            n += 1;
        }
        std::fs::rename(dir.join(name), &to)?;
        moved.push(to.display().to_string());
    }
    std::fs::remove_file(dir.join(BROKEN_DB))?;
    Ok(moved)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportUsbInput {
    /// The stick's mount path (from `list_devices`), or any folder.
    pub path: String,
    /// Playlists (or folders, with everything in them) to put on the stick.
    /// Omit for every playlist.
    #[serde(default)]
    pub playlist_ids: Option<Vec<PlaylistId>>,
    /// Also put the whole collection on the stick, as an "All tracks"
    /// playlist at the top (tracks in no playlist included).
    #[serde(default)]
    pub all_tracks: bool,
    /// Replace a library on the stick that TuneOx didn't write (e.g. one from
    /// rekordbox). It's moved to `PIONEER/TuneOx/backup-<time>/` first.
    #[serde(default)]
    pub replace_existing: bool,
    /// Also write OneLibrary, for newer players (XDJ-AZ, OPUS-QUAD,
    /// OMNIS-DUO, CDJ-3000X). Defaults to yes when this build can
    /// (`list_devices` says so in `onelibrary_writable`).
    #[serde(default)]
    pub newer_players: Option<bool>,
    /// Only work out what the export would do: nothing is written, here or
    /// on the stick.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ExportUsbOutput {
    pub tracks: usize,
    /// Playlists written, not counting the folders they're in.
    pub playlists: usize,
    /// Audio files copied this time; the rest were already on the stick.
    pub audio_copied: usize,
    pub bytes_copied: u64,
    /// Tracks with analysis files (beat grid, waveform, cues) on the stick.
    pub analysed: usize,
    /// Tracks with artwork on the stick (from their files' embedded covers).
    pub with_artwork: usize,
    /// Tracks left out because their audio file is missing.
    pub missing: Vec<String>,
    /// Where replaced files were moved, if any were.
    pub backup: Option<String>,
    /// OneLibrary was written too, so newer players see the export.
    pub newer_players: bool,
    /// Plays from the stick's history brought home first (the new library
    /// on the stick starts with no history).
    pub history_plays: u32,
    /// Audio and analysis files only an earlier export needed, removed from
    /// the stick.
    pub removed: usize,
    /// Everything brought home from the stick first.
    pub home: Home,
    /// Cue changes made on players brought home first: tracks whose cues
    /// the player's replaced, plus player cues added as memory cues.
    pub cue_changes: u32,
    /// What a player couldn't take and was left off, e.g. tracks past a
    /// playlist's 10,000th.
    pub warnings: Vec<String>,
    /// Audio files this export copies (or, in a dry run, would copy) and
    /// their size, worked out before anything is written.
    pub audio_to_copy: usize,
    pub bytes_to_copy: u64,
    /// Playlists on the stick that TuneOx didn't write (made on a player, in
    /// rekordbox, or in TuneOx's stick view), kept with their tracks.
    pub kept_playlists: usize,
    /// Free space on the stick before the export, where the system says.
    pub free_bytes: Option<u64>,
}

/// Puts the stick's own playlists (ones the last export didn't write) back
/// after this export's, with their tracks: the stick is the source of
/// truth, so an export only replaces what TuneOx wrote. Files an earlier
/// export copied for those tracks stay on the stick. Returns how many.
fn keep_stick_playlists(
    root: &Path,
    old: &DeviceLibrary,
    before: &stick_manifest::Manifest,
    tracks: &mut Vec<PdbTrack>,
    playlists: &mut Vec<PdbPlaylist>,
    files: &mut BTreeMap<String, stick_manifest::Written>,
) -> usize {
    let own: Vec<&PdbPlaylist> = old
        .playlists
        .iter()
        .filter(|p| !before.playlists.contains_key(&p.id))
        .collect();
    let mut next = playlists.iter().map(|p| p.id).max().unwrap_or(0);
    let new_id: HashMap<u32, u32> = own
        .iter()
        .map(|p| {
            next += 1;
            (p.id, next)
        })
        .collect();
    let mut by_path: HashMap<String, u32> = tracks
        .iter()
        .map(|t| (t.path.to_lowercase(), t.id))
        .collect();
    for p in &own {
        let mut ids = Vec::new();
        for t in &p.track_ids {
            let Some(row) = old.tracks.iter().find(|r| r.id == *t) else {
                continue;
            };
            if !on_stick(root, &row.path).is_file() {
                continue;
            }
            let id = *by_path.entry(row.path.to_lowercase()).or_insert_with(|| {
                let mut row = row.clone();
                row.id = tracks.len() as u32 + 1;
                let analysis = row.analysis_path.iter().flat_map(|a| {
                    ["DAT", "EXT", "2EX"].map(|ext| a.replace(".DAT", &format!(".{ext}")))
                });
                let art = row
                    .artwork_path
                    .iter()
                    .flat_map(|a| [a.clone(), a.replace(".jpg", "_m.jpg")]);
                for f in std::iter::once(row.path.clone()).chain(analysis).chain(art) {
                    if let Some(w) = before.files.get(&f) {
                        files.insert(f, w.clone());
                    }
                }
                let id = row.id;
                tracks.push(row);
                id
            });
            ids.push(id);
        }
        playlists.push(PdbPlaylist {
            id: new_id[&p.id],
            parent_id: new_id.get(&p.parent_id).copied().unwrap_or(0),
            sort_order: p.sort_order,
            name: p.name.clone(),
            is_folder: p.is_folder,
            track_ids: ids,
        });
    }
    own.len()
}

/// What players and rekordbox allow on a stick.
const MAX_PLAYLIST_TRACKS: usize = 10_000;
const MAX_LISTS: usize = 1_000;
/// `ExportUsbInput::all_tracks`'s playlist, in place of a library ID.
const ALL_TRACKS: PlaylistId = -1;
/// Room kept free for the databases, analysis files and artwork.
const SPACE_MARGIN: u64 = 32 << 20;

pub struct ExportUsb;

impl Command for ExportUsb {
    const NAME: &'static str = "export_usb";
    const DESCRIPTION: &'static str = "Exports playlists to a USB stick (or folder) for every Pioneer player: audio under /Contents, analysis files under /PIONEER/USBANLZ, PIONEER/rekordbox/export.pdb (Device Library: XDJ-RX3, XDJ-XZ, CDJ-3000, CDJ-2000NXS2 and older) and, unless newer_players is false, PIONEER/rekordbox/exportLibrary.db (OneLibrary: XDJ-AZ, OPUS-QUAD, OMNIS-DUO, CDJ-3000X). Rewrites the stick's library from TuneOx's each time and copies only audio that isn't there yet. Refuses to replace a library TuneOx didn't write unless replace_existing is set; replaced files are backed up on the stick.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ExportUsbInput;
    type Output = ExportUsbOutput;

    fn run(ctx: &mut Context, input: ExportUsbInput) -> Result<ExportUsbOutput> {
        let root = PathBuf::from(&input.path);
        if !root.is_dir() {
            return Err(Error::NotFound(input.path));
        }
        if input.dry_run {
            return export(ctx, input);
        }
        // Audio goes on first and the databases last, each through a
        // temporary file, so a stopped export leaves the last one's library.
        let stick = root.canonicalize()?;
        lock(&CANCELLED).remove(&stick);
        lock(&RUNNING).insert(stick.clone());
        remove_partials(&root);
        let out = export(ctx, input);
        lock(&RUNNING).remove(&stick);
        lock(&CANCELLED).remove(&stick);
        match out {
            // Unplugged: the mount point goes (or, for a moment, stays
            // empty and every read fails with ENXIO / ENODEV / EIO).
            Err(Error::Io(e))
                if !root.is_dir()
                    || matches!(
                        e.raw_os_error(),
                        Some(libc::ENXIO | libc::ENODEV | libc::EIO)
                    ) =>
            {
                Err(Error::InvalidInput(format!(
                    "the stick went away during the export ({e}). It keeps the library from its last export; export again to finish (audio already copied isn't copied again)."
                )))
            }
            out => out,
        }
    }
}

/// Sticks being exported to, and those cancel_export asked to stop; an
/// export checks before each track.
static RUNNING: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
static CANCELLED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn lock(set: &Mutex<BTreeSet<PathBuf>>) -> std::sync::MutexGuard<'_, BTreeSet<PathBuf>> {
    set.lock().unwrap_or_else(|e| e.into_inner())
}

fn cancelled(root: &Path) -> bool {
    root.canonicalize()
        .is_ok_and(|r| lock(&CANCELLED).contains(&r))
}

/// Temporary copies a stopped or unplugged export left behind.
fn remove_partials(root: &Path) {
    fn walk(dir: &Path) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path);
            } else if path.extension().is_some_and(|e| e == "tuneox-partial") {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    for dir in ["Contents", "PIONEER"] {
        walk(&root.join(dir));
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CancelExportOutput {
    /// An export was running and stops before its next track.
    pub cancelled: bool,
}

pub struct CancelExport;

impl Command for CancelExport {
    const NAME: &'static str = "cancel_export";
    const DESCRIPTION: &'static str = "Stops the USB export that's running (export_usb, sync_usb_sticks, device playlist edits) before its next track. The stick keeps the library from its last export; audio already copied stays and isn't copied again next time.";
    const EFFECT: Effect = Effect::Read;
    type Input = crate::NoInput;
    type Output = CancelExportOutput;

    fn run(_: &mut Context, _: crate::NoInput) -> Result<CancelExportOutput> {
        let running = lock(&RUNNING).clone();
        lock(&CANCELLED).extend(running.iter().cloned());
        Ok(CancelExportOutput {
            cancelled: !running.is_empty(),
        })
    }
}

fn export(ctx: &mut Context, input: ExportUsbInput) -> Result<ExportUsbOutput> {
    let root = PathBuf::from(&input.path);
    {
        let newer = match input.newer_players {
            None => onelibrary_writable(),
            Some(true) if !onelibrary_writable() => {
                return Err(Error::InvalidInput(
                    "this build of TuneOx can't write OneLibrary (it was built without the key), so it can't export for newer players".into(),
                ));
            }
            Some(yes) => yes,
        };
        let ours = root.join(MARKER).is_file();
        // A library rekordbox marked broken isn't read or kept: it's set
        // aside as rekordbox would, and a new one written.
        let broken = marked_broken(&root);
        let set_aside = match broken && !input.dry_run {
            true => set_aside_broken(&root)?,
            false => Vec::new(),
        };
        let existing: Vec<&str> = DATABASES
            .into_iter()
            .filter(|f| !broken && root.join(REKORDBOX_DIR).join(f).is_file())
            .collect();
        // What TuneOx wrote here last time, so unchanged audio isn't copied
        // again and files no longer needed can go.
        let before = ours.then(|| stick_manifest::read(&root)).flatten();
        let mut files = BTreeMap::new();
        if !ours && !existing.is_empty() && !input.replace_existing {
            return Err(Error::InvalidInput(format!(
                "{} already has a library that TuneOx didn't write ({}). Export with replace_existing to replace it; it will be backed up on the stick first.",
                input.path,
                existing.join(", ")
            )));
        }

        // What changed on the stick goes home before its library is
        // replaced: history, songs and playlists from elsewhere, tag and cue
        // changes. If that fails the stick isn't written, so nothing on it
        // is lost.
        let mut old = None;
        let home = match existing.is_empty() || input.dry_run {
            true => Home::default(),
            false => match crate::devices::read_stick(&root) {
                Ok(lib) => {
                    let home = crate::stick_home::bring_home(ctx, &root, &lib)?;
                    old = Some(lib);
                    home
                }
                // Nothing can come home from a library that won't read.
                Err(e) => {
                    eprintln!("export_usb: {} won't read, replacing it: {e}", input.path);
                    Home::default()
                }
            },
        };

        // Which playlists: the chosen ones, everything inside them, and the
        // folders above them so the tree keeps its shape.
        let all = ctx.library.playlists()?;
        let chosen: HashSet<PlaylistId> = match &input.playlist_ids {
            None => all.iter().map(|p| p.id).collect(),
            Some(ids) => {
                // `all` lists parents before children, so one pass down
                // collects everything inside the chosen ones.
                let mut set: HashSet<_> = ids.iter().copied().collect();
                for p in &all {
                    if p.parent_id.is_some_and(|parent| set.contains(&parent)) {
                        set.insert(p.id);
                    }
                }
                let parent_of: HashMap<_, _> = all
                    .iter()
                    .filter_map(|p| Some((p.id, p.parent_id?)))
                    .collect();
                for id in ids {
                    let mut at = *id;
                    while let Some(&parent) = parent_of.get(&at) {
                        set.insert(parent);
                        at = parent;
                    }
                }
                set
            }
        };
        if let Some(ids) = &input.playlist_ids
            && let Some(id) = ids.iter().find(|id| !all.iter().any(|p| p.id == **id))
        {
            return Err(Error::NotFound(format!("playlist {id}")));
        }

        let mut out = ExportUsbOutput {
            tracks: 0,
            playlists: 0,
            audio_copied: 0,
            bytes_copied: 0,
            analysed: 0,
            with_artwork: 0,
            missing: Vec::new(),
            backup: None,
            newer_players: newer,
            history_plays: home.history_plays,
            removed: 0,
            cue_changes: home.cues_updated as u32,
            home,
            warnings: Vec::new(),
            audio_to_copy: 0,
            bytes_to_copy: 0,
            kept_playlists: 0,
            free_bytes: free_space(&root),
        };
        if broken {
            out.warnings.push(format!(
                "rekordbox marked this stick's library as broken (it stopped while writing it). {} PIONEER/rekordbox/Broken and a new library is written; history and edits made on players since can't be brought home from it.",
                match input.dry_run {
                    true => "Its database files will be moved to",
                    false => "Its database files were moved to",
                }
            ));
            if !set_aside.is_empty() {
                eprintln!("export_usb: set aside {}", set_aside.join(", "));
            }
        }
        // rekordbox's caps: past them a player may not load the stick. `all`
        // lists parents before children, so the first 1,000 keep every
        // folder above what's kept.
        let mut selected: Vec<&Playlist> = all.iter().filter(|p| chosen.contains(&p.id)).collect();
        if selected.len() > MAX_LISTS {
            out.warnings.push(format!(
                "A stick holds at most {MAX_LISTS} playlists and folders: {} were left off.",
                selected.len() - MAX_LISTS
            ));
            selected.truncate(MAX_LISTS);
        }
        // The collection as a playlist; its ID is no library playlist's.
        let all_list = Playlist {
            id: ALL_TRACKS,
            parent_id: None,
            name: "All tracks".into(),
            kind: PlaylistKind::Playlist,
            position: 0,
            track_count: 0,
            color: None,
            group_by: None,
        };
        if input.all_tracks {
            selected.insert(0, &all_list);
            selected.truncate(MAX_LISTS);
        }
        let mut playlist_tracks = HashMap::new();
        for p in selected.iter().filter(|p| p.kind != PlaylistKind::Folder) {
            let mut ids = if p.id == ALL_TRACKS {
                ctx.library
                    .tracks(0, u32::MAX)?
                    .into_iter()
                    .map(|t| t.id)
                    .collect()
            } else {
                ctx.library.playlist_tracks(p.id)?
            };
            if ids.len() > MAX_PLAYLIST_TRACKS {
                out.warnings.push(format!(
                    "\"{}\" has {} tracks; a stick's playlist holds {MAX_PLAYLIST_TRACKS}, so the rest were left off.",
                    p.name,
                    ids.len()
                ));
                ids.truncate(MAX_PLAYLIST_TRACKS);
            }
            playlist_tracks.insert(p.id, ids);
        }
        // How much audio has to be copied, before anything is: a stick that
        // fills up halfway is worse than one that wasn't touched.
        (out.audio_to_copy, out.bytes_to_copy) =
            to_copy(ctx, &root, &playlist_tracks, before.as_ref())?;
        if input.dry_run {
            let unique: HashSet<_> = playlist_tracks.values().flatten().collect();
            for id in unique {
                match ctx.library.track(*id)? {
                    Some(t) if Path::new(&t.info.path).is_file() => out.tracks += 1,
                    Some(t) => out.missing.push(t.info.path),
                    None => {}
                }
            }
            out.playlists = selected
                .iter()
                .filter(|p| p.kind != PlaylistKind::Folder)
                .count();
            return Ok(out);
        }
        if let Some(free) = out.free_bytes
            && out.bytes_to_copy + SPACE_MARGIN > free
        {
            return Err(Error::InvalidInput(format!(
                "the stick doesn't have room: this export copies {:.1} GB of audio and {:.1} GB is free. Nothing was written.",
                (out.bytes_to_copy + SPACE_MARGIN) as f64 / 1e9,
                free as f64 / 1e9
            )));
        }
        // Just added tracks would go without a waveform, BPM and key.
        let going = playlist_tracks.values().flatten().copied().collect();
        crate::analysis::finish_first(ctx, &going, || cancelled(&root))?;
        let mut stick_ids: HashMap<TrackId, u32> = HashMap::new();
        let mut tracks = Vec::new();
        let mut used_paths = HashSet::new();
        let mut covers = HashMap::new();
        let mut analysed = Vec::new();
        let mut playlists = Vec::new();
        let mut tags = BTreeMap::new();
        let before_files = before.as_ref();
        // Where each file went last time, to keep it there (a renamed artist
        // doesn't move the file), and the audio already on the stick, read
        // when a track needs a new place: a copy rekordbox or an earlier
        // export put there is used instead of copying it again.
        let placed: HashMap<&str, &str> = before
            .iter()
            .flat_map(|m| &m.files)
            .filter_map(|(stored, w)| Some((w.from.as_ref()?.path.as_str(), stored.as_str())))
            .collect();
        let mut on_stick_audio = None;
        let playlist_ids: HashMap<PlaylistId, u32> =
            selected.iter().zip(1..).map(|(p, n)| (p.id, n)).collect();

        let total = playlist_tracks.values().map(|t| t.len() as u64).sum();
        let mut done = 0;
        for p in &selected {
            let mut track_ids = Vec::new();
            if let Some(ids) = playlist_tracks.get(&p.id) {
                for &id in ids {
                    ctx.progress("copying tracks", done, total);
                    if cancelled(&root) {
                        return Err(Error::InvalidInput(format!(
                            "export cancelled after {done} of {total} tracks. The stick keeps the library from its last export; the audio copied so far stays and isn't copied again next time."
                        )));
                    }
                    done += 1;
                    if let Some(&stick) = stick_ids.get(&id) {
                        track_ids.push(stick);
                        continue;
                    }
                    let Some(track) = ctx.library.track(id)? else {
                        continue;
                    };
                    if !Path::new(&track.info.path).is_file() {
                        out.missing.push(track.info.path.clone());
                        stick_ids.insert(id, 0);
                        continue;
                    }
                    let stick_id = tracks.len() as u32 + 1;
                    let source = Path::new(&track.info.path);
                    let free = |s: &&str, used: &HashSet<String>| {
                        !used.contains(&s.to_lowercase())
                            && !used.contains(&analysis_dir(s))
                            && on_stick(&root, s).is_file()
                    };
                    let found = placed
                        .get(track.info.path.as_str())
                        .filter(|s| free(s, &used_paths))
                        .map(|s| s.to_string())
                        .or_else(|| {
                            let len = stick_manifest::audio_len(source)?;
                            let index = on_stick_audio
                                .get_or_insert_with(|| stick_manifest::audio_on_stick(&root));
                            let copies: &Vec<String> = index.get(&len)?;
                            copies
                                .iter()
                                .find(|s| {
                                    free(&s.as_str(), &used_paths)
                                        && stick_manifest::same_audio(source, &on_stick(&root, s))
                                })
                                .cloned()
                        });
                    let dest = match found {
                        Some(found) => {
                            claim(&found, &mut used_paths);
                            found
                        }
                        None => stick_path(&track, &mut used_paths),
                    };
                    let (copied, record) = stick_manifest::copy_audio(
                        Path::new(&track.info.path),
                        &root,
                        &dest,
                        before.as_ref().and_then(|m| m.files.get(&dest)),
                    )?;
                    files.insert(dest.clone(), record);
                    if let Some(bytes) = copied {
                        out.audio_copied += 1;
                        out.bytes_copied += bytes;
                    }
                    let mut written = Vec::new();
                    let cues = ctx.library.cues(id)?;
                    let analysis = match ctx.library.analysis_dir(id)? {
                        Some(dir) => copy_analysis(
                            Path::new(&dir),
                            &root,
                            &dest,
                            &cues,
                            ctx.library.beat_grid(id)?.as_ref(),
                            before.as_ref(),
                            &mut written,
                        )?,
                        None => None,
                    };
                    // No rekordbox analysis (or it's on a stick that isn't
                    // plugged in): TuneOx's own, if it made one.
                    let analysis = match analysis {
                        Some(a) => Some(a),
                        None => own_analysis(
                            ctx,
                            &track,
                            &root,
                            &dest,
                            &cues,
                            before.as_ref(),
                            &mut written,
                        )?,
                    };
                    out.analysed += analysis.is_some() as usize;
                    if let Some(a) = &analysis {
                        analysed.push((id, a.clone()));
                    }
                    files.extend(written);
                    let mut row = pdb_track(stick_id, &track, dest, analysis);
                    tags.insert(row.path.clone(), stick_manifest::tag_hash(&row));
                    row.artwork_path = stick_artwork(
                        &root,
                        Path::new(&track.info.path),
                        &mut covers,
                        &mut files,
                        before_files,
                    );
                    out.with_artwork += row.artwork_path.is_some() as usize;
                    tracks.push(row);
                    stick_ids.insert(id, stick_id);
                    track_ids.push(stick_id);
                }
                track_ids.retain(|&t| t != 0);
            }
            playlists.push(PdbPlaylist {
                id: playlist_ids[&p.id],
                parent_id: p
                    .parent_id
                    .and_then(|id| playlist_ids.get(&id).copied())
                    .unwrap_or(0),
                sort_order: p.position,
                name: p.name.clone(),
                is_folder: p.kind == PlaylistKind::Folder,
                track_ids,
            });
        }
        out.playlists = playlists.iter().filter(|p| !p.is_folder).count();
        let written_playlists = playlists.iter().map(|p| (p.id, p.name.clone())).collect();
        if let (Some(old), Some(before)) = (&old, &before) {
            out.kept_playlists =
                keep_stick_playlists(&root, old, before, &mut tracks, &mut playlists, &mut files);
        }
        out.tracks = tracks.len();

        ctx.progress("writing the stick's library", total, total);
        // Databases last. Move what's being replaced aside first.
        let db_dir = root.join(REKORDBOX_DIR);
        std::fs::create_dir_all(&db_dir)?;
        // ponytail: a stick TuneOx wrote is trusted as TuneOx's; if rekordbox
        // later re-exported to it, that's replaced without a backup. Compare
        // the databases with the marker's record once stick.json lists them.
        // Kept aside: everything on a stick TuneOx didn't write. On TuneOx's
        // own, what this export won't rewrite and would leave out of date: a
        // OneLibrary when it isn't written, and rekordbox 7.3's
        // exportSyncCore.db (its copy of OneLibrary as of its last sync).
        let aside: Vec<&str> = existing
            .iter()
            .copied()
            .filter(|f| !ours || *f == "exportSyncCore.db" || (*f == "exportLibrary.db" && !newer))
            .collect();
        if !aside.is_empty() {
            let backup = root.join(format!("PIONEER/TuneOx/backup-{}", timestamp()));
            std::fs::create_dir_all(&backup)?;
            for f in &aside {
                std::fs::rename(db_dir.join(f), backup.join(f))?;
                for side in ["-wal", "-shm"] {
                    let _ = std::fs::rename(
                        db_dir.join(format!("{f}{side}")),
                        backup.join(format!("{f}{side}")),
                    );
                }
            }
            out.backup = Some(backup.display().to_string());
        }
        let written: Vec<String> = tracks
            .iter()
            .flat_map(|t| [Some(t.path.clone()), t.analysis_path.clone()])
            .flatten()
            .collect();
        let lib = DeviceLibrary {
            tracks,
            playlists,
            histories: Vec::new(),
        };
        write_atomic(&db_dir.join("export.pdb"), &pdb_write::write_export(&lib))?;
        write_atomic(
            &db_dir.join("exportExt.pdb"),
            &pdb_write::write_export_ext(),
        )?;
        if newer {
            onelibrary::write(db_dir.join("exportLibrary.db"), &lib)
                .map_err(|e| Error::InvalidInput(e.to_string()))?;
        }
        // Player settings set in TuneOx; the stick's others are left alone.
        crate::player_settings::export_to_stick(ctx, &root)?;
        let manifest = stick_manifest::Manifest {
            written_by: format!("TuneOx {}", env!("CARGO_PKG_VERSION")),
            formats: ["device_library", "onelibrary"][..1 + newer as usize]
                .iter()
                .map(|f| f.to_string())
                .collect(),
            exported_at: timestamp(),
            stick_id: before
                .as_ref()
                .map(|m| m.stick_id.clone())
                .filter(|id| !id.is_empty())
                .unwrap_or_else(|| uuid::Uuid::now_v7().to_string()),
            files,
            playlists: written_playlists,
            tags,
            sync: Some(stick_manifest::Selection {
                library: library_id(ctx),
                playlist_ids: input.playlist_ids.clone(),
                all_tracks: input.all_tracks,
                newer_players: newer,
            }),
        };
        stick_manifest::write(&root, &manifest)?;
        // The databases no longer list them, so a pulled stick is fine.
        if let Some(before) = &before {
            out.removed = stick_manifest::remove_stale(&root, before, &manifest);
        }
        crate::stick_cues::record(ctx, &root, &analysed)?;
        for stored in written.iter().map(String::as_str).chain([
            "/PIONEER/rekordbox/export.pdb",
            "/PIONEER/rekordbox/exportExt.pdb",
            "/PIONEER/rekordbox/exportLibrary.db",
            "/PIONEER/TuneOx/stick.json",
            "/PIONEER/TuneOx/cues.json",
        ]) {
            remove_apple_double(&root, stored);
        }
        for ext in ["EXT", "2EX"] {
            for t in &written {
                if t.ends_with(".DAT") {
                    remove_apple_double(&root, &t.replace(".DAT", &format!(".{ext}")));
                }
            }
        }
        Ok(out)
    }
}

/// The audio files an export will copy, and their bytes: those not already
/// on the stick from an earlier export of the same file, or (on a stick
/// someone else wrote) with no file of the same audio length there.
fn to_copy(
    ctx: &Context,
    root: &Path,
    playlist_tracks: &HashMap<PlaylistId, Vec<TrackId>>,
    before: Option<&stick_manifest::Manifest>,
) -> Result<(usize, u64)> {
    let placed: HashMap<&str, (&str, &stick_manifest::Written)> = before
        .iter()
        .flat_map(|m| &m.files)
        .filter_map(|(stored, w)| Some((w.from.as_ref()?.path.as_str(), (stored.as_str(), w))))
        .collect();
    let mut on_stick_audio = None;
    let mut seen = HashSet::new();
    let (mut files, mut bytes) = (0, 0);
    for &id in playlist_tracks.values().flatten() {
        if !seen.insert(id) {
            continue;
        }
        let Some(track) = ctx.library.track(id)? else {
            continue;
        };
        let source = Path::new(&track.info.path);
        let Ok(meta) = std::fs::metadata(source) else {
            continue;
        };
        let current = placed
            .get(track.info.path.as_str())
            .is_some_and(|(stored, w)| {
                w.from.as_ref().is_some_and(|f| f.size == meta.len())
                    && std::fs::metadata(on_stick(root, stored)).is_ok_and(|m| m.len() == w.size)
            });
        // ponytail: matches by audio length only (no read), so it can
        // undercount; copy_audio still checks each file for real.
        let reused = !current
            && stick_manifest::audio_len(source).is_some_and(|len| {
                on_stick_audio
                    .get_or_insert_with(|| stick_manifest::audio_on_stick(root))
                    .contains_key(&len)
            });
        if !current && !reused {
            files += 1;
            bytes += meta.len();
        }
    }
    Ok((files, bytes))
}

/// Free bytes on the volume holding `path`, where the system says.
fn free_space(path: &Path) -> Option<u64> {
    #[cfg(test)]
    if let Some(free) = tests::FREE.get() {
        return Some(free);
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: a valid C string and a zeroed struct statvfs fills in.
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
            return None;
        }
        Some(st.f_bavail as u64 * st.f_frsize as u64)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Whether this build can write OneLibrary (it needs the key at build time).
pub(crate) fn onelibrary_writable() -> bool {
    tuneox_pioneer::keys::onelibrary().is_ok()
}

/// macOS tags files a program creates with extended attributes, which FAT32
/// and exFAT store as hidden `._name` files beside them. rekordbox's sticks
/// have none, and players browsing folders would list them, so remove the
/// ones this export caused: beside each file it wrote and each folder above.
/// Where rekordbox keeps stick artwork: `aN.jpg` (80 px) and `aN_m.jpg`
/// (240 px) for each image, which both stick libraries point at.
const ARTWORK_DIR: &str = "/PIONEER/Artwork/00001";

/// Puts a track's embedded cover on the stick, once per distinct image (an
/// album's tracks share one), and returns the path the libraries store. A
/// cover that won't decode is left out rather than failing the export.
fn stick_artwork(
    root: &Path,
    audio: &Path,
    covers: &mut HashMap<u64, Option<String>>,
    files: &mut BTreeMap<String, stick_manifest::Written>,
    before: Option<&stick_manifest::Manifest>,
) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let (_, data) = tuneox_audio::embedded_artwork(audio)?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut hasher);
    let key = hasher.finish();
    if let Some(stored) = covers.get(&key) {
        return stored.clone();
    }
    let n = covers.values().flatten().count() + 1;
    let stored = (|| {
        let image = image::load_from_memory(&data).ok()?;
        let small = format!("{ARTWORK_DIR}/a{n}.jpg");
        for (path, px) in [
            (format!("{ARTWORK_DIR}/a{n}_m.jpg"), 240),
            (small.clone(), 80),
        ] {
            let jpeg = crate::artwork::square_jpeg(&image, px)?;
            let written = stick_manifest::write_small(root, &path, &jpeg, before).ok()?;
            remove_apple_double(root, &path);
            files.insert(path, written);
        }
        Some(small)
    })();
    covers.insert(key, stored.clone());
    stored
}

pub(crate) fn remove_apple_double(root: &Path, stored: &str) {
    let mut path = on_stick(root, stored);
    while path.starts_with(root) && path != root {
        if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
            let _ = std::fs::remove_file(dir.join(format!("._{}", name.to_string_lossy())));
        }
        path.pop();
    }
}

/// A path stored on the stick (`/Contents/…`) as a path on this computer.
pub(crate) fn on_stick(root: &Path, stored: &str) -> PathBuf {
    root.join(stored.trim_start_matches('/'))
}

/// Where a track's audio goes: `/Contents/<artist>/<album>/<file>`, like
/// rekordbox, with characters FAT32 can't store replaced. Two different
/// tracks never get the same path.
pub(crate) fn stick_path(track: &Track, used: &mut HashSet<String>) -> String {
    let source = Path::new(&track.info.path);
    let part = |s: Option<&str>, fallback: &str| {
        let s = s.map(clean).filter(|s| !s.is_empty());
        s.unwrap_or_else(|| fallback.to_string())
    };
    // Short enough that the whole path stays under FAT32's 255 characters.
    let short = |s: String, n: usize| clean(&s.chars().take(n).collect::<String>());
    let artist = short(part(track.info.artist.as_deref(), "UnknownArtist"), 60);
    let album = short(part(track.info.album.as_deref(), "UnknownAlbum"), 60);
    let stem = short(
        part(source.file_stem().and_then(|s| s.to_str()), "Track"),
        100,
    );
    let ext = source.extension().and_then(|e| e.to_str()).unwrap_or("");
    for n in 1.. {
        let name = if n == 1 {
            stem.clone()
        } else {
            format!("{stem} ({n})")
        };
        let path = format!("/Contents/{artist}/{album}/{name}.{ext}");
        if claim(&path, used) {
            return path;
        }
    }
    unreachable!()
}

/// Takes an audio path on the stick and its analysis folder, unless either is
/// taken: two paths can hash to one folder, where the second track's analysis
/// would replace the first's.
pub(crate) fn claim(path: &str, used: &mut HashSet<String>) -> bool {
    let (file, dir) = (path.to_lowercase(), analysis_dir(path));
    if used.contains(&file) || used.contains(&dir) {
        return false;
    }
    used.extend([file, dir]);
    true
}

/// One path component, safe on FAT32 and exFAT.
fn clean(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(120)
        .collect();
    s.trim().trim_end_matches('.').trim().to_string()
}

/// Copies `from` to `to` unless `to` already has the same size. Returns the
/// bytes copied.
pub(crate) fn copy_if_changed(from: &Path, to: &Path) -> Result<Option<u64>> {
    let size = std::fs::metadata(from)?.len();
    if std::fs::metadata(to).is_ok_and(|m| m.len() == size) {
        return Ok(None);
    }
    std::fs::create_dir_all(to.parent().unwrap())?;
    let tmp = to.with_extension("tuneox-partial");
    std::fs::copy(from, &tmp)?;
    std::fs::rename(&tmp, to)?;
    Ok(Some(size))
}

/// Copies a track's analysis files to the stick with their audio path
/// rewritten and the library's `cues` (and `grid`, where it was edited) in
/// place of rekordbox's, returning the `.DAT` path as stored on the stick. `None` when
/// the track has no readable `.DAT`. Files the last export (`before`) wrote
/// with the same bytes are left alone; each file's record goes in `written`.
pub(crate) fn copy_analysis(
    dir: &Path,
    root: &Path,
    audio: &str,
    cues: &[Cue],
    grid: Option<&tuneox_core::BeatGrid>,
    before: Option<&stick_manifest::Manifest>,
    written: &mut Vec<(String, stick_manifest::Written)>,
) -> Result<Option<String>> {
    let stored_dir = analysis_dir(audio);
    let stored_dat = format!("{stored_dir}/ANLZ0000.DAT");
    // The library's cues, not rekordbox's: they're the ones the DJ edits.
    let cues: Vec<_> = cues.iter().filter_map(crate::devices::anlz_cue).collect();
    let dat = dir.join("ANLZ0000.DAT");
    let Ok(bytes) = std::fs::read(&dat) else {
        return Ok(None);
    };
    let Ok(file) = AnlzFile::parse(bytes) else {
        return Ok(None);
    };
    let there = file.beat_grid().ok().flatten();
    let grid = crate::stick_edits::changed_grid(grid, there.as_ref());
    let mut put = |ext: &str, f: &AnlzFile| -> Result<()> {
        let stored = format!("{stored_dir}/ANLZ0000.{ext}");
        let bytes = if ext == "2EX" {
            f.with_path(audio)
        } else {
            crate::stick_edits::rewritten(f, audio, &cues, grid)
        };
        let w = stick_manifest::write_small(root, &stored, &bytes, before)?;
        written.push((stored, w));
        Ok(())
    };
    put("DAT", &file)?;
    for ext in ["EXT", "2EX"] {
        if let Some(f) = std::fs::read(dir.join(format!("ANLZ0000.{ext}")))
            .ok()
            .and_then(|b| AnlzFile::parse(b).ok())
        {
            put(ext, &f)?;
        }
    }
    Ok(Some(stored_dat))
}

/// Writes analysis files built from TuneOx's own analysis (beat grid and
/// waveforms) for a track rekordbox never analysed, returning the `.DAT`
/// path as stored on the stick. `None` when TuneOx hasn't analysed it.
pub(crate) fn own_analysis(
    ctx: &Context,
    track: &Track,
    root: &Path,
    audio: &str,
    cues: &[Cue],
    before: Option<&stick_manifest::Manifest>,
    written: &mut Vec<(String, stick_manifest::Written)>,
) -> Result<Option<String>> {
    use tuneox_core::{WaveformResolution, WaveformStyle};
    let mut waveforms = Vec::new();
    for style in WaveformStyle::ALL {
        for res in WaveformResolution::ALL {
            waveforms.extend(ctx.library.generated_waveform(track.id, style, res)?);
        }
    }
    if waveforms.is_empty() {
        return Ok(None);
    }
    let grid = ctx.library.beat_grid(track.id)?;
    let cues: Vec<_> = cues.iter().filter_map(crate::devices::anlz_cue).collect();
    let i = &track.info;
    // ponytail: rekordbox stores the MP3's frame count × 1152; this rounds
    // the decoded length to whole frames, which can be a frame or two off.
    let mp3_samples = (i.file_type == Some(tuneox_core::FileType::Mp3))
        .then(|| Some((i.duration_secs? * i.sample_rate? as f64 / 1152.0).round() as u32 * 1152))
        .flatten();
    let stored_dir = analysis_dir(audio);
    let files = tuneox_pioneer::anlz::build(
        audio,
        &tuneox_pioneer::anlz::NewAnalysis {
            grid: grid.as_ref(),
            waveforms: &waveforms,
            cues: &cues,
            mp3_samples,
        },
    );
    let mut dat = None;
    for (ext, bytes) in files {
        let stored = format!("{stored_dir}/ANLZ0000.{ext}");
        written.push((
            stored.clone(),
            stick_manifest::write_small(root, &stored, &bytes, before)?,
        ));
        if ext == "DAT" {
            dat = Some(stored);
        }
    }
    Ok(dat)
}

/// Where players look for a track's analysis files: `/PIONEER/USBANLZ/
/// P<3 hex>/<8 hex>`, derived from the audio path on the stick. Players
/// compute this themselves and ignore the path stored in export.pdb, so it
/// must match rekordbox's naming exactly (checked against 465 rekordbox
/// exports; the RX3 shows no waveform, cues or grid otherwise).
pub(crate) fn analysis_dir(audio: &str) -> String {
    // A 32-bit hash over the path's UTF-16 code units, reduced mod 200003.
    let h = audio.encode_utf16().fold(0u32, |h, c| {
        let h = h.wrapping_mul(0x5bc9).wrapping_add(c as u32);
        h.wrapping_mul(0x93b5).wrapping_add(c as u32)
    }) % 200_003;
    // The first folder is 7 bits picked out of that number.
    let bits = [(0, 0), (2, 1), (6, 2), (7, 3), (9, 4), (13, 5), (16, 6)];
    let p = bits
        .iter()
        .fold(0, |p, &(from, to)| p | ((h >> from) & 1) << to);
    format!("/PIONEER/USBANLZ/P{p:03X}/{h:08X}")
}

pub(crate) fn pdb_track(id: u32, t: &Track, path: String, analysis: Option<String>) -> PdbTrack {
    let i = &t.info;
    PdbTrack {
        id,
        title: i.title.clone(),
        artist: i.artist.clone(),
        album: i.album.clone(),
        genre: i.genre.clone(),
        label: i.label.clone(),
        remixer: i.remixer.clone(),
        key: i.key.map(|k| k.to_string()),
        comment: i.comment.clone(),
        bpm: i.bpm,
        // Whole seconds, rounded down, as rekordbox writes them.
        duration_secs: i.duration_secs.map_or(0, |d| d as u32),
        rating: i.rating.min(5),
        color: i
            .color
            .and_then(|c| TrackColor::ALL.iter().position(|x| *x == c))
            .map_or(0, |n| n as u8 + 1),
        sample_rate: i.sample_rate.unwrap_or(0),
        // rekordbox writes 16 for lossy files, which have none.
        bit_depth: i.bit_depth.unwrap_or(16),
        bitrate: i.bitrate.unwrap_or(0),
        file_size: i.file_size.map_or(0, |s| s.min(u32::MAX as u64) as u32),
        year: i.year.unwrap_or(0),
        track_number: i.track_number.unwrap_or(0),
        play_count: i.play_count.min(u16::MAX as u32) as u16,
        // rekordbox stores dates as YYYY-MM-DD.
        date_added: i
            .date_added
            .as_deref()
            .map(|d| d.chars().take(10).collect()),
        path,
        analysis_path: analysis,
        artwork_path: None,
        unknown_14: 0,
    }
}

/// Writes next to the target, flushes, then renames over it, so a pulled
/// stick has either the old file or the new one.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tuneox-partial");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Which library exported, as stick.json records it.
/// ponytail: the library file's path, so two Macs with the same user and
/// path look alike; give libraries an ID if a stick moves between them.
pub(crate) fn library_id(ctx: &Context) -> String {
    ctx.library_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SyncUsbSticksInput {
    /// Only this stick (its mount path); omit for every stick plugged in.
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SyncedStick {
    pub path: String,
    /// What the export did, if the stick was synced.
    pub export: Option<ExportUsbOutput>,
    /// Why it wasn't, if it wasn't.
    pub skipped: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SyncUsbSticksOutput {
    pub sticks: Vec<SyncedStick>,
}

pub struct SyncUsbSticks;

impl Command for SyncUsbSticks {
    const NAME: &'static str = "sync_usb_sticks";
    const DESCRIPTION: &'static str = "Brings USB sticks up to date with the library: each stick this library exported to is exported to again, with the same playlists and players as last time, which rewrites its library and copies only audio it doesn't have yet. Sticks TuneOx didn't write, or another library exported to, are left alone. The app runs this by itself a few seconds after each edit.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SyncUsbSticksInput;
    type Output = SyncUsbSticksOutput;

    fn run(ctx: &mut Context, input: SyncUsbSticksInput) -> Result<SyncUsbSticksOutput> {
        let one = input.path.is_some();
        let roots = match input.path {
            Some(p) => vec![PathBuf::from(p)],
            None => crate::devices::mount_points(),
        };
        let mut sticks = Vec::new();
        for root in roots {
            let path = root.display().to_string();
            let selection = match stick_manifest::read(&root).and_then(|m| m.sync) {
                Some(s) if s.library == library_id(ctx) => s,
                other => {
                    // Asked about one stick: say why. Otherwise it's just
                    // not one of ours.
                    if one {
                        let why = if other.is_some() {
                            "another TuneOx library exported to it"
                        } else {
                            "this library hasn't exported to it yet (or not since TuneOx learned to sync sticks): export to it once"
                        };
                        sticks.push(SyncedStick {
                            path,
                            export: None,
                            skipped: Some(why.into()),
                        });
                    }
                    continue;
                }
            };
            // Playlists since deleted from the library are dropped; with none
            // left the stick is left as it is, not emptied.
            let all = ctx.library.playlists()?;
            let playlist_ids = selection.playlist_ids.map(|ids| {
                ids.into_iter()
                    .filter(|id| all.iter().any(|p| p.id == *id))
                    .collect::<Vec<_>>()
            });
            if !selection.all_tracks && playlist_ids.as_ref().is_some_and(|ids| ids.is_empty()) {
                sticks.push(SyncedStick {
                    path,
                    export: None,
                    skipped: Some(
                        "the playlists last exported to it are gone from the library: export to it to choose others".into(),
                    ),
                });
                continue;
            }
            let export = ExportUsb::run(
                ctx,
                ExportUsbInput {
                    path: path.clone(),
                    playlist_ids,
                    all_tracks: selection.all_tracks,
                    replace_existing: false,
                    newer_players: Some(selection.newer_players && onelibrary_writable()),
                    dry_run: false,
                },
            );
            sticks.push(match export {
                Ok(out) => SyncedStick {
                    path,
                    export: Some(out),
                    skipped: None,
                },
                Err(e) => SyncedStick {
                    path,
                    export: None,
                    skipped: Some(e.to_string()),
                },
            });
        }
        Ok(SyncUsbSticksOutput { sticks })
    }
}

fn timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    secs.to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Context;
    use tuneox_core::TrackInfo;
    use tuneox_library::Library;
    use tuneox_pioneer::pdb;

    thread_local! {
        /// Free space the export sees, in tests.
        pub(crate) static FREE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    }

    fn info(path: &Path, title: &str, artist: &str) -> TrackInfo {
        TrackInfo {
            path: path.display().to_string(),
            title: title.into(),
            artist: Some(artist.into()),
            bpm: Some(128.0),
            ..Default::default()
        }
    }

    /// A library with two playlists in a folder, sharing one track; one
    /// track has rekordbox analysis files, one audio file is missing.
    #[test]
    fn all_tracks_puts_the_whole_collection_on_the_stick() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let mut ctx = setup(&music);
        let collection = ctx.library.tracks(0, u32::MAX).unwrap().len();
        // No playlists chosen: only the collection goes.
        let out = ExportUsb::run(
            &mut ctx,
            ExportUsbInput {
                path: stick.display().to_string(),
                playlist_ids: Some(vec![]),
                all_tracks: true,
                replace_existing: false,
                newer_players: Some(false),
                dry_run: false,
            },
        )
        .unwrap();
        let lib = pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        assert_eq!(out.playlists, 1);
        assert_eq!(lib.playlists[0].name, "All tracks");
        assert_eq!(lib.playlists[0].parent_id, 0);
        let on_stick = lib.tracks.len();
        assert!(
            on_stick >= 2 && on_stick <= collection,
            "{on_stick} of {collection}"
        );
        assert_eq!(lib.playlists[0].track_ids.len(), on_stick);
        let sync = stick_manifest::read(&stick).unwrap().sync.unwrap();
        assert!(sync.all_tracks);
    }

    pub(crate) fn setup(music: &Path) -> Context {
        let mut lib = Library::open_in_memory().unwrap();
        let anlz = music.join("anlz");
        std::fs::create_dir_all(&anlz).unwrap();
        let ppth: Vec<u8> = "/old/a.mp3"
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_be_bytes)
            .collect();
        let mut dat = b"PMAI".to_vec();
        dat.extend(28u32.to_be_bytes());
        dat.extend((28 + 16 + ppth.len() as u32).to_be_bytes());
        dat.extend([0; 16]);
        dat.extend(b"PPTH");
        dat.extend(16u32.to_be_bytes());
        dat.extend((16 + ppth.len() as u32).to_be_bytes());
        dat.extend((ppth.len() as u32).to_be_bytes());
        dat.extend(&ppth);
        std::fs::write(anlz.join("ANLZ0000.DAT"), &dat).unwrap();
        // An .EXT with empty hot cue and memory cue lists, as rekordbox
        // writes for a track without cues.
        let mut ext = dat;
        for kind in [1u32, 0] {
            ext.extend(b"PCO2");
            ext.extend(20u32.to_be_bytes());
            ext.extend(20u32.to_be_bytes());
            ext.extend(kind.to_be_bytes());
            ext.extend([0; 4]);
        }
        let total = ext.len() as u32;
        ext[8..12].copy_from_slice(&total.to_be_bytes());
        std::fs::write(anlz.join("ANLZ0000.EXT"), ext).unwrap();
        for (name, body) in [("a.mp3", "aaaa".repeat(4)), ("b:c.mp3", "bbbbbb".repeat(4))] {
            std::fs::write(music.join(name), body).unwrap();
        }
        let import = lib.import("rekordbox", "db").unwrap();
        let a = import
            .upsert_track(
                "1",
                &info(&music.join("a.mp3"), "A", "Art/ist"),
                Some(anlz.to_str().unwrap()),
            )
            .unwrap()
            .id;
        let b = import
            .upsert_track("2", &info(&music.join("b:c.mp3"), "B", "Two"), None)
            .unwrap()
            .id;
        let gone = import
            .upsert_track("3", &info(&music.join("gone.mp3"), "Gone", "X"), None)
            .unwrap()
            .id;
        let folder = import
            .upsert_playlist("f", None, "Gigs", PlaylistKind::Folder, 0, None)
            .unwrap()
            .written()
            .unwrap()
            .id;
        let p1 = import
            .upsert_playlist(
                "p1",
                Some(folder),
                "Friday",
                PlaylistKind::Playlist,
                0,
                None,
            )
            .unwrap()
            .written()
            .unwrap()
            .id;
        let p2 = import
            .upsert_playlist(
                "p2",
                Some(folder),
                "Saturday",
                PlaylistKind::Playlist,
                1,
                None,
            )
            .unwrap()
            .written()
            .unwrap()
            .id;
        import.replace_playlist_tracks(p1, &[a, gone, b]).unwrap();
        import.replace_playlist_tracks(p2, &[b]).unwrap();
        import.commit().unwrap();
        Context::new(lib, None)
    }

    #[test]
    fn analysis_folders_match_rekordbox() {
        assert_eq!(
            analysis_dir("/Contents/Mea Inferno/UnknownAlbum/Artificial Manipulation.wav"),
            "/PIONEER/USBANLZ/P05E/00018EEE"
        );
    }

    #[test]
    fn exports_a_stick_the_reader_understands() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let mut ctx = setup(&music);
        let run = |ctx: &mut Context| {
            ExportUsb::run(
                ctx,
                ExportUsbInput {
                    path: stick.display().to_string(),
                    playlist_ids: None,
                    all_tracks: false,
                    replace_existing: false,
                    newer_players: None,
                    dry_run: false,
                },
            )
            .unwrap()
        };
        let out = run(&mut ctx);
        assert_eq!(
            (out.tracks, out.playlists, out.audio_copied, out.analysed),
            (2, 2, 2, 1)
        );
        assert_eq!(out.missing.len(), 1);

        let lib = pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        let names: Vec<_> = lib
            .playlists
            .iter()
            .map(|p| (p.name.as_str(), p.track_ids.len()))
            .collect();
        assert_eq!(names, [("Gigs", 0), ("Friday", 2), ("Saturday", 1)]);
        let a = &lib.tracks[0];
        assert_eq!(a.path, "/Contents/Art_ist/UnknownAlbum/a.mp3");
        assert_eq!(
            std::fs::read(on_stick(&stick, &a.path)).unwrap(),
            "aaaa".repeat(4).as_bytes()
        );
        assert_eq!(lib.tracks[1].path, "/Contents/Two/UnknownAlbum/b_c.mp3");
        let dat = AnlzFile::parse(
            std::fs::read(on_stick(&stick, a.analysis_path.as_ref().unwrap())).unwrap(),
        )
        .unwrap();
        assert_eq!(
            dat.path().as_deref(),
            Some(a.path.as_str()),
            "analysis points at the copy"
        );

        // Exporting again copies nothing new, needs no confirmation, and
        // doesn't back up TuneOx's own files.
        let again = run(&mut ctx);
        assert_eq!((again.audio_copied, again.backup), (0, None));
    }

    #[test]
    fn covers_go_on_the_stick_once_per_image_in_rekordbox_sizes() {
        use serde_json::json;
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let mut mp3 = b"ID3\x03\x00\x00\x00\x00\x00\x00".to_vec();
        for _ in 0..40 {
            mp3.extend([0xff, 0xfb, 0x90, 0x64]);
            mp3.extend(vec![0u8; 413]);
        }
        let paths: Vec<_> = ["one", "two", "bare"]
            .iter()
            .map(|n| {
                let p = music.join(format!("{n}.mp3"));
                std::fs::write(&p, &mp3).unwrap();
                p
            })
            .collect();
        // A wide image: the stick gets its centre, square.
        let cover = music.join("cover.png");
        image::RgbImage::from_pixel(500, 400, image::Rgb([200, 30, 30]))
            .save(&cover)
            .unwrap();
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let run = |ctx: &mut Context, name: &str, input: serde_json::Value| {
            crate::run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
        };
        let ids = run(&mut ctx, "add_files", json!({ "paths": paths }))["added"].clone();
        run(&mut ctx, "analyze_tracks", json!({}));
        run(
            &mut ctx,
            "set_artwork",
            json!({ "ids": [ids[0], ids[1]], "image_path": cover }),
        );
        let playlist = run(&mut ctx, "create_playlist", json!({ "name": "Set" }))["id"].clone();
        run(
            &mut ctx,
            "add_to_playlist",
            json!({ "id": playlist, "track_ids": ids }),
        );
        let out = run(&mut ctx, "export_usb", json!({ "path": stick }));
        assert_eq!(out["with_artwork"], 2);

        let lib = pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        let art: Vec<_> = lib
            .tracks
            .iter()
            .map(|t| t.artwork_path.as_deref())
            .collect();
        let one = Some("/PIONEER/Artwork/00001/a1.jpg");
        assert_eq!(
            art,
            [one, one, None],
            "one image for both, none for the bare track"
        );
        for (file, px) in [("a1.jpg", 80), ("a1_m.jpg", 240)] {
            let path = stick.join("PIONEER/Artwork/00001").join(file);
            assert_eq!(image::image_dimensions(&path).unwrap(), (px, px));
        }
        // Both libraries link it, and reading the stick says which tracks
        // players show a cover for.
        if onelibrary_writable() {
            let newer = onelibrary::read(stick.join("PIONEER/rekordbox/exportLibrary.db")).unwrap();
            let art: Vec<_> = newer
                .tracks
                .iter()
                .map(|t| t.artwork_path.as_deref())
                .collect();
            assert_eq!(art, [one, one, None]);
        }
        let read = run(&mut ctx, "read_usb_library", json!({ "path": stick }));
        let with: Vec<u32> = lib
            .tracks
            .iter()
            .filter(|t| t.artwork_path.is_some())
            .map(|t| t.id)
            .collect();
        assert_eq!(read["with_artwork"], json!(with));
        assert_eq!(with.len(), 2);

        // Without covers, the next export takes the images away.
        run(&mut ctx, "undo", json!({})); // add_to_playlist
        run(&mut ctx, "undo", json!({})); // create_playlist
        run(&mut ctx, "undo", json!({})); // set_artwork
        let playlist = run(&mut ctx, "create_playlist", json!({ "name": "Set" }))["id"].clone();
        run(
            &mut ctx,
            "add_to_playlist",
            json!({ "id": playlist, "track_ids": ids }),
        );
        let out = run(&mut ctx, "export_usb", json!({ "path": stick }));
        assert_eq!(out["with_artwork"], 0);
        assert!(!stick.join("PIONEER/Artwork/00001/a1.jpg").exists());
    }

    #[test]
    fn a_track_only_tuneox_analysed_gets_analysis_files() {
        use tuneox_core::{Beat, BeatGrid, Waveform, WaveformStyle};
        use tuneox_pioneer::anlz::AnlzFile;
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let mut ctx = setup(&music);
        let b = ctx
            .library
            .tracks(0, 10)
            .unwrap()
            .into_iter()
            .find(|t| t.info.title == "B")
            .unwrap()
            .id;
        // 300 detail columns (2 s) of loud, then quiet; values `widen` makes.
        let cols = |n: usize, col: &[u8]| col.repeat(n);
        let waves = [
            Waveform::new(
                WaveformStyle::Blue,
                Some(150.0),
                [cols(150, &[255, 36]), cols(150, &[0, 0])].concat(),
            ),
            Waveform::new(
                WaveformStyle::Rgb,
                Some(150.0),
                [cols(150, &[255, 146, 36, 255]), cols(150, &[0; 4])].concat(),
            ),
            Waveform::new(
                WaveformStyle::ThreeBand,
                Some(150.0),
                [cols(150, &[255, 129, 0]), cols(150, &[0; 3])].concat(),
            ),
            Waveform::new(WaveformStyle::ThreeBand, None, cols(1200, &[129, 0, 0])),
        ]
        .map(Option::unwrap);
        let grid = BeatGrid {
            beats: (0..4)
                .map(|i| Beat {
                    time_us: 100_000 + i * 500_000,
                    bar_position: i as u8 + 1,
                    bpm_centi: 12000,
                })
                .collect(),
        };
        ctx.library
            .save_analysis(
                b,
                None,
                None,
                &waves,
                Some((120.0, &grid)),
                None,
                None,
                true,
            )
            .unwrap();
        let hot = Cue {
            hot_cue: Some(0),
            start_us: 600_000,
            end_us: None,
            color: None,
            comment: None,
            active_loop: false,
        };
        ctx.library.add_cue(b, &hot).unwrap();

        ExportUsb::run(
            &mut ctx,
            ExportUsbInput {
                path: stick.display().to_string(),
                playlist_ids: None,
                all_tracks: false,
                replace_existing: false,
                newer_players: Some(false),
                dry_run: false,
            },
        )
        .unwrap();
        let lib = pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        let row = lib.tracks.iter().find(|t| t.title == "B").unwrap();
        let dat = on_stick(
            &stick,
            row.analysis_path.as_deref().expect("B has analysis now"),
        );
        let read =
            |ext: &str| AnlzFile::parse(std::fs::read(dat.with_extension(ext)).unwrap()).unwrap();
        let (d, e, x) = (read("DAT"), read("EXT"), read("2EX"));
        assert_eq!(
            d.path().unwrap(),
            row.path,
            "players match analysis to audio by this path"
        );
        let got = d.beat_grid().unwrap().unwrap();
        assert_eq!(
            got.beats.iter().map(|b| b.time_us).collect::<Vec<_>>(),
            [100_000, 600_000, 1_100_000, 1_600_000]
        );
        for (f, w) in [
            (&e, &waves[0]),
            (&e, &waves[1]),
            (&x, &waves[2]),
            (&x, &waves[3]),
        ] {
            let style = w.style;
            let res = w.resolution();
            assert_eq!(
                f.waveform(style, res).unwrap().unwrap().data,
                w.data,
                "{style:?} {res:?}"
            );
        }
        let blue = d
            .waveform(
                WaveformStyle::Blue,
                tuneox_core::WaveformResolution::Preview,
            )
            .unwrap()
            .unwrap();
        assert_eq!(blue.columns, 400);
        let rgb = e
            .waveform(WaveformStyle::Rgb, tuneox_core::WaveformResolution::Preview)
            .unwrap()
            .unwrap();
        assert_eq!(rgb.columns, 1200);
        assert_eq!(
            &rgb.data[..6],
            [127, 1, 127, 127, 64, 0],
            "first column: loud low band"
        );
        assert_eq!(
            crate::devices::cues_at(&dat)
                .iter()
                .map(|c| (c.hot_cue, c.start_us))
                .collect::<Vec<_>>(),
            [(Some(0), 600_000)]
        );
    }

    #[test]
    fn a_cancelled_export_keeps_the_last_library_and_finishes_next_time() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let input = || ExportUsbInput {
            path: stick.display().to_string(),
            playlist_ids: None,
            all_tracks: false,
            replace_existing: false,
            newer_players: Some(false),
            dry_run: false,
        };
        // Cancelled (as cancel_export does, from another thread) once the
        // first track is on. Only this stick: other tests export meanwhile.
        let me = stick.canonicalize().unwrap();
        let mut ctx = setup(&music).on_progress(move |p| {
            if p.stage == "copying tracks" && p.done == 1 {
                lock(&CANCELLED).insert(me.clone());
            }
        });
        let err = ExportUsb::run(&mut ctx, input()).unwrap_err().to_string();
        assert!(err.contains("cancelled after 1 of"), "{err}");
        assert!(
            !stick.join("PIONEER/rekordbox/export.pdb").exists(),
            "no library half-written"
        );

        // An unplug's leftover goes; the next export finishes.
        std::fs::write(stick.join("Contents/left.tuneox-partial"), "x").unwrap();
        let mut ctx = setup(&music);
        let out = ExportUsb::run(&mut ctx, input()).unwrap();
        assert_eq!(out.tracks, 2);
        assert!(stick.join("PIONEER/rekordbox/export.pdb").is_file());
        assert!(!stick.join("Contents/left.tuneox-partial").exists());
    }

    #[test]
    fn export_is_incremental() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let mut ctx = setup(&music);
        let saturday = ctx
            .library
            .playlists()
            .unwrap()
            .into_iter()
            .find(|p| p.name == "Saturday")
            .unwrap()
            .id;
        let run = |ctx: &mut Context, only: Option<Vec<PlaylistId>>| {
            ExportUsb::run(
                ctx,
                ExportUsbInput {
                    path: stick.display().to_string(),
                    playlist_ids: only,
                    all_tracks: false,
                    replace_existing: false,
                    newer_players: Some(false),
                    dry_run: false,
                },
            )
            .unwrap()
        };
        let first = run(&mut ctx, None);
        assert_eq!((first.audio_copied, first.removed), (2, 0));
        let m = stick_manifest::read(&stick).unwrap();
        let a = "/Contents/Art_ist/UnknownAlbum/a.mp3";
        assert!(!m.stick_id.is_empty());
        assert_eq!(m.files[a].size, 16);
        assert!(m.files.keys().any(|f| f.ends_with("ANLZ0000.DAT")));
        assert!(
            m.files
                .iter()
                .any(|(f, w)| f.ends_with("ANLZ0000.DAT") && w.hash.is_some()),
            "analysis is recorded by hash, so it needn't be read back"
        );
        assert_eq!(
            m.playlists.values().collect::<Vec<_>>(),
            ["Gigs", "Friday", "Saturday"]
        );

        // Nothing changed: nothing copied, same stick.
        let again = run(&mut ctx, None);
        assert_eq!((again.audio_copied, again.removed), (0, 0));
        assert_eq!(stick_manifest::read(&stick).unwrap().stick_id, m.stick_id);

        // The file changed but kept its size: it's copied again.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(music.join("a.mp3"), "AAAA").unwrap();
        assert_eq!(run(&mut ctx, None).audio_copied, 1);
        assert_eq!(std::fs::read(on_stick(&stick, a)).unwrap(), b"AAAA");

        // A track no longer exported goes, with its analysis and folders;
        // a file TuneOx didn't write stays.
        std::fs::write(stick.join("Contents/Art_ist/mine.txt"), "x").unwrap();
        let only_b = run(&mut ctx, Some(vec![saturday]));
        assert_eq!(only_b.removed, 3, "a.mp3 and its .DAT and .EXT");
        assert!(!stick.join("Contents/Art_ist/UnknownAlbum").exists());
        assert!(stick.join("Contents/Art_ist/mine.txt").exists());
        assert!(!stick.join(&analysis_dir(a)[1..]).exists());
        assert!(stick.join("Contents/Two/UnknownAlbum/b_c.mp3").exists());
    }

    #[test]
    fn a_stick_marked_broken_is_set_aside_and_rewritten() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        let db = stick.join("PIONEER/rekordbox");
        std::fs::create_dir_all(&db).unwrap();
        // rekordbox stopped while writing this (not TuneOx's) stick.
        for f in ["export.pdb", "exportExt.pdb"] {
            std::fs::write(db.join(f), "half written").unwrap();
        }
        std::fs::write(db.join(BROKEN_DB), " ").unwrap();
        let mut ctx = setup(&music);

        // Not edited in place.
        let err = crate::run_json(
            &mut ctx,
            "create_device_playlist",
            serde_json::json!({ "path": stick.display().to_string(), "name": "New" }),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("broken"), "{err}");

        let input = |dry_run| ExportUsbInput {
            path: stick.display().to_string(),
            playlist_ids: None,
            all_tracks: false,
            replace_existing: false,
            newer_players: None,
            dry_run,
        };
        let dry = ExportUsb::run(&mut ctx, input(true)).unwrap();
        assert!(
            dry.warnings.iter().any(|w| w.contains("will be moved")),
            "{:?}",
            dry.warnings
        );
        assert!(db.join(BROKEN_DB).is_file(), "a dry run moves nothing");

        // No replace_existing needed: rekordbox would discard it too.
        let out = ExportUsb::run(&mut ctx, input(false)).unwrap();
        assert!(
            out.warnings.iter().any(|w| w.contains("were moved")),
            "{:?}",
            out.warnings
        );
        assert!(!db.join(BROKEN_DB).exists());
        let aside: Vec<String> = std::fs::read_dir(db.join("Broken"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(aside.len(), 2, "{aside:?}");
        assert!(
            aside
                .iter()
                .all(|f| f.starts_with("export") && f.ends_with(".pdb") && f.contains('_'))
        );
        let lib = pdb::read(db.join("export.pdb")).unwrap();
        assert_eq!(lib.tracks.len(), out.tracks);
        assert!(out.tracks > 0);
    }

    #[test]
    fn a_rekordbox_stick_is_only_replaced_when_asked_and_is_backed_up() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(stick.join("PIONEER/rekordbox")).unwrap();
        for f in ["export.pdb", "exportLibrary.db"] {
            std::fs::write(stick.join("PIONEER/rekordbox").join(f), f).unwrap();
        }
        let mut ctx = setup(&music);
        let input = |replace| ExportUsbInput {
            path: stick.display().to_string(),
            playlist_ids: None,
            all_tracks: false,
            replace_existing: replace,
            newer_players: None,
            dry_run: false,
        };
        let err = ExportUsb::run(&mut ctx, input(false))
            .unwrap_err()
            .to_string();
        assert!(err.contains("didn't write"), "{err}");
        assert_eq!(
            std::fs::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap(),
            b"export.pdb"
        );

        let out = ExportUsb::run(&mut ctx, input(true)).unwrap();
        let backup = PathBuf::from(out.backup.unwrap());
        assert_eq!(
            std::fs::read(backup.join("exportLibrary.db")).unwrap(),
            b"exportLibrary.db"
        );
        let one = stick.join("PIONEER/rekordbox/exportLibrary.db");
        let device = pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        assert_eq!(out.newer_players, onelibrary_writable());
        if !onelibrary_writable() {
            assert!(!one.exists(), "stale OneLibrary moved aside");
            return;
        }
        // Both formats, from the same plan: same tracks and playlists.
        let written = onelibrary::read(&one).unwrap();
        assert_eq!(
            (written.tracks.len(), written.playlists.len()),
            (device.tracks.len(), device.playlists.len())
        );
        let m = onelibrary::merge(device, written);
        assert!(m.playlists.values().all(|f| *f == onelibrary::Found::Both));

        // Unticking newer players moves TuneOx's own OneLibrary aside too.
        let out = ExportUsb::run(
            &mut ctx,
            ExportUsbInput {
                newer_players: Some(false),
                dry_run: false,
                ..input(false)
            },
        )
        .unwrap();
        assert!(!one.exists() && !out.newer_players);
        assert!(
            PathBuf::from(out.backup.unwrap())
                .join("exportLibrary.db")
                .is_file()
        );
    }

    #[test]
    fn exporting_one_playlist_keeps_its_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let mut ctx = setup(&music);
        let saturday = ctx
            .library
            .playlists()
            .unwrap()
            .into_iter()
            .find(|p| p.name == "Saturday")
            .unwrap();
        let out = ExportUsb::run(
            &mut ctx,
            ExportUsbInput {
                path: stick.display().to_string(),
                playlist_ids: Some(vec![saturday.id]),
                all_tracks: false,
                replace_existing: false,
                newer_players: None,
                dry_run: false,
            },
        )
        .unwrap();
        assert_eq!((out.tracks, out.playlists), (1, 1)); // its folder isn't counted
        let lib = pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        assert_eq!(lib.playlists[1].parent_id, lib.playlists[0].id);
    }

    /// A WAV with `samples` as its audio and, if given, an ID3 chunk after it.
    fn wav(samples: &[u8], id3: Option<&[u8]>) -> Vec<u8> {
        let mut body = b"WAVEfmt ".to_vec();
        body.extend(16u32.to_le_bytes());
        body.extend([1, 0, 1, 0, 0x44, 0xac, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0]);
        body.extend(b"data");
        body.extend((samples.len() as u32).to_le_bytes());
        body.extend(samples);
        if let Some(tag) = id3 {
            body.extend(b"id3 ");
            body.extend((tag.len() as u32).to_le_bytes());
            body.extend(tag);
        }
        let mut out = b"RIFF".to_vec();
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        out
    }

    /// An ID3v2.3 tag holding one front cover.
    fn id3_with_cover(image: &[u8]) -> Vec<u8> {
        let mut frame = vec![0];
        frame.extend(b"image/png\0");
        frame.extend([3, 0]); // front cover, no description
        frame.extend(image);
        let mut body = b"APIC".to_vec();
        body.extend((frame.len() as u32).to_be_bytes());
        body.extend([0, 0]);
        body.extend(frame);
        let n = body.len() as u32;
        let mut tag = b"ID3\x03\x00\x00".to_vec();
        tag.extend(
            [
                (n >> 21) & 0x7f,
                (n >> 14) & 0x7f,
                (n >> 7) & 0x7f,
                n & 0x7f,
            ]
            .map(|b| b as u8),
        );
        tag.extend(body);
        tag
    }

    #[test]
    fn export_writes_artwork_thumbnails() {
        use serde_json::json;
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let mut png = Vec::new();
        image::RgbImage::from_pixel(300, 300, image::Rgb([200, 30, 30]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let samples: Vec<u8> = (0..20_000u32).map(|n| (n % 251) as u8).collect();
        // Two songs from one album share a cover; a third has none.
        for (name, cover) in [("A.wav", true), ("B.wav", true), ("C.wav", false)] {
            let mut s = samples.clone();
            s[0] = name.as_bytes()[0];
            let tag = cover.then(|| id3_with_cover(&png));
            std::fs::write(music.join(name), wav(&s, tag.as_deref())).unwrap();
        }
        let mut ctx = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
        let run = |ctx: &mut Context, name: &str, input: serde_json::Value| {
            crate::run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
        };
        let paths: Vec<_> = ["A.wav", "B.wav", "C.wav"].map(|n| music.join(n)).into();
        let ids = run(&mut ctx, "add_files", json!({ "paths": paths }))["added"].clone();
        let list = run(&mut ctx, "create_playlist", json!({ "name": "Set" }))["id"].clone();
        run(
            &mut ctx,
            "add_to_playlist",
            json!({ "id": list, "track_ids": ids }),
        );
        let out = export(&mut ctx, &stick, false).unwrap();
        assert_eq!(out.with_artwork, 2);
        let lib = pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        let art: Vec<_> = lib.tracks.iter().map(|t| t.artwork_path.clone()).collect();
        let shared = art.iter().flatten().next().unwrap().clone();
        assert_eq!(
            art.iter().filter(|a| a.as_ref() == Some(&shared)).count(),
            2,
            "{art:?}"
        );
        assert_eq!(art.iter().filter(|a| a.is_none()).count(), 1);
        // A small thumbnail and a larger one, as rekordbox writes them.
        for (path, px) in [
            (shared.clone(), 80),
            (shared.replace(".jpg", "_m.jpg"), 240),
        ] {
            let jpeg = image::open(on_stick(&stick, &path)).unwrap();
            assert_eq!((jpeg.width(), jpeg.height()), (px, px), "{path}");
        }
    }

    #[test]
    fn audio_already_on_a_stick_is_used_not_copied_again() {
        use serde_json::json;
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        let samples: Vec<u8> = (0..300_000u32).map(|n| (n * 7 % 251) as u8).collect();
        let other: Vec<u8> = samples.iter().map(|b| b ^ 1).collect();
        // rekordbox put the plain file on the stick; the Mac's copy has
        // since had its tags and cover written into it.
        let old = stick.join("Contents/UnknownArtist/UnknownAlbum/Song.wav");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, wav(&samples, None)).unwrap();
        std::fs::create_dir_all(stick.join("PIONEER/rekordbox")).unwrap();
        std::fs::write(stick.join("PIONEER/rekordbox/export.pdb"), "rekordbox").unwrap();
        let song = music.join("Song.wav");
        std::fs::write(&song, wav(&samples, Some(&[7; 5000]))).unwrap();
        // Same length, different audio: copied.
        let new = music.join("New.wav");
        std::fs::write(&new, wav(&other, None)).unwrap();
        std::fs::write(
            stick.join("Contents/UnknownArtist/UnknownAlbum/Look-alike.wav"),
            wav(&samples[..299_999], None),
        )
        .unwrap();

        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let run = |ctx: &mut Context, name: &str, input: serde_json::Value| {
            crate::run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
        };
        let ids = run(&mut ctx, "add_files", json!({ "paths": [song, new] }))["added"].clone();
        let list = run(&mut ctx, "create_playlist", json!({ "name": "Set" }))["id"].clone();
        run(
            &mut ctx,
            "add_to_playlist",
            json!({ "id": list, "track_ids": ids }),
        );
        run(
            &mut ctx,
            "update_tracks",
            json!({ "ids": [ids[0]], "artist": "Someone" }),
        );
        let export = |ctx: &mut Context| {
            run(
                ctx,
                "export_usb",
                json!({ "path": stick, "replace_existing": true, "newer_players": false }),
            )
        };
        let out = export(&mut ctx);
        assert_eq!(out["audio_copied"], 1, "only New.wav: {out}");
        let paths = || -> Vec<String> {
            pdb::read(stick.join("PIONEER/rekordbox/export.pdb"))
                .unwrap()
                .tracks
                .into_iter()
                .map(|t| t.path)
                .collect()
        };
        assert_eq!(paths()[0], "/Contents/UnknownArtist/UnknownAlbum/Song.wav");
        assert_eq!(paths()[1], "/Contents/UnknownArtist/UnknownAlbum/New.wav");

        // Renaming the artist, or writing tags into the Mac's file, moves
        // and copies nothing.
        run(
            &mut ctx,
            "update_tracks",
            json!({ "ids": [ids[1]], "artist": "Else" }),
        );
        std::fs::write(&song, wav(&samples, Some(&[9; 7000]))).unwrap();
        assert_eq!(export(&mut ctx)["audio_copied"], 0);
        assert_eq!(paths()[1], "/Contents/UnknownArtist/UnknownAlbum/New.wav");

        // A new recording at the same place is copied.
        std::fs::write(&new, wav(&samples[1..], None)).unwrap();
        assert_eq!(export(&mut ctx)["audio_copied"], 1);

        // Syncing exports the same playlists again; a stick nobody synced
        // is left alone and says why.
        run(
            &mut ctx,
            "update_tracks",
            json!({ "ids": [ids[0]], "title": "Renamed" }),
        );
        let synced = run(&mut ctx, "sync_usb_sticks", json!({ "path": stick }));
        assert_eq!(synced["sticks"][0]["export"]["audio_copied"], 0, "{synced}");
        let titles: Vec<_> = pdb::read(stick.join("PIONEER/rekordbox/export.pdb"))
            .unwrap()
            .tracks
            .into_iter()
            .map(|t| t.title)
            .collect();
        assert_eq!(titles[0], "Renamed");
        let blank = tmp.path().join("BLANK");
        std::fs::create_dir_all(&blank).unwrap();
        let skipped = run(&mut ctx, "sync_usb_sticks", json!({ "path": blank }));
        assert!(
            skipped["sticks"][0]["skipped"]
                .as_str()
                .unwrap()
                .contains("export to it once")
        );
    }

    fn export(ctx: &mut Context, stick: &Path, dry_run: bool) -> Result<ExportUsbOutput> {
        ExportUsb::run(
            ctx,
            ExportUsbInput {
                path: stick.display().to_string(),
                playlist_ids: None,
                all_tracks: false,
                replace_existing: false,
                newer_players: None,
                dry_run,
            },
        )
    }

    fn sticks(tmp: &Path) -> (PathBuf, PathBuf) {
        let (music, stick) = (tmp.join("music"), tmp.join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        (music, stick)
    }

    fn is_empty(dir: &Path) -> bool {
        std::fs::read_dir(dir).unwrap().next().is_none()
    }

    #[test]
    fn export_dry_run_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = sticks(tmp.path());
        let mut ctx = setup(&music);
        let out = export(&mut ctx, &stick, true).unwrap();
        assert_eq!((out.tracks, out.playlists, out.missing.len()), (2, 2, 1));
        assert_eq!((out.audio_to_copy, out.bytes_to_copy), (2, 40));
        assert!(is_empty(&stick));

        // After a real export, a dry run has nothing left to copy.
        export(&mut ctx, &stick, false).unwrap();
        let again = export(&mut ctx, &stick, true).unwrap();
        assert_eq!((again.audio_to_copy, again.bytes_to_copy), (0, 0));
    }

    #[test]
    fn export_checks_free_space_first() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = sticks(tmp.path());
        let mut ctx = setup(&music);
        FREE.set(Some(SPACE_MARGIN + 5));
        let refused = export(&mut ctx, &stick, false);
        FREE.set(None);
        assert!(
            matches!(&refused, Err(Error::InvalidInput(m)) if m.contains("room")),
            "{refused:?}"
        );
        assert!(is_empty(&stick), "nothing written to a stick without room");
    }

    #[test]
    fn export_trims_playlists_over_ten_thousand_tracks() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = sticks(tmp.path());
        let mut ctx = setup(&music);
        let friday = ctx
            .library
            .playlists()
            .unwrap()
            .into_iter()
            .find(|p| p.name == "Friday")
            .unwrap()
            .id;
        let a = ctx.library.playlist_tracks(friday).unwrap()[0];
        ctx.library
            .set_playlist_tracks(friday, &vec![a; MAX_PLAYLIST_TRACKS + 1])
            .unwrap();
        let out = export(&mut ctx, &stick, false).unwrap();
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
        assert!(out.warnings[0].contains("Friday"));
        let lib = pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        let friday = lib.playlists.iter().find(|p| p.name == "Friday").unwrap();
        assert_eq!(friday.track_ids.len(), MAX_PLAYLIST_TRACKS);
    }

    #[test]
    fn export_caps_lists_and_histories() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = sticks(tmp.path());
        let mut ctx = setup(&music);
        for n in 0..MAX_LISTS {
            ctx.library
                .create_playlist(None, &format!("Extra {n}"), PlaylistKind::Playlist)
                .unwrap();
        }
        let out = export(&mut ctx, &stick, false).unwrap();
        // The folder takes one of the 1,000 places.
        assert_eq!(out.playlists, MAX_LISTS - 1);
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
        let lib = pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        assert_eq!(lib.playlists.len(), MAX_LISTS);
        assert!(
            lib.playlists.iter().any(|p| p.name == "Friday"),
            "the first ones are kept, folders with what's in them"
        );
        // A new library on the stick starts with no history (they come home
        // first), so it's always under rekordbox's 999.
        assert!(lib.histories.is_empty());
    }

    #[test]
    fn tracks_never_share_an_analysis_folder() {
        // These two paths hash to the same folder.
        let track = |file: &str| Track {
            info: TrackInfo {
                path: format!("/music/{file}"),
                ..Default::default()
            },
            id: TrackId::from(1),
        };
        let mut used = HashSet::new();
        let a = stick_path(&track("Winona.mp3"), &mut used);
        let b = stick_path(
            &track("Stefan Meser - On My Mind Extended Mix.wav"),
            &mut used,
        );
        assert_eq!(
            analysis_dir(&a),
            analysis_dir(&b.replace(" (2)", "")),
            "the clash this test is about"
        );
        assert_ne!(analysis_dir(&a), analysis_dir(&b));
    }

    #[test]
    fn stick_paths_are_fat32_safe() {
        let long = "x".repeat(300);
        let track = Track {
            info: TrackInfo {
                path: format!("/music/{long}?.mp3"),
                artist: Some(format!("{long}:")),
                album: Some(format!("{long}*")),
                ..Default::default()
            },
            id: TrackId::from(1),
        };
        let path = stick_path(&track, &mut HashSet::new());
        assert!(path.chars().count() < 255, "{} characters", path.len());
        assert!(!path["/Contents/".len()..].contains(['<', '>', ':', '"', '\\', '|', '?', '*']));
    }

    #[test]
    fn export_leaves_no_wal_or_shm_files() {
        if !onelibrary_writable() {
            eprintln!("skipped: this build has no OneLibrary key");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = sticks(tmp.path());
        let mut ctx = setup(&music);
        export(&mut ctx, &stick, false).unwrap();
        let dir = stick.join("PIONEER/rekordbox");
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"exportLibrary.db".to_string()), "{names:?}");
        assert!(
            !names
                .iter()
                .any(|n| n.ends_with("-wal") || n.ends_with("-shm") || n.ends_with("-journal")),
            "a pulled stick must not depend on side files: {names:?}"
        );
    }
}
