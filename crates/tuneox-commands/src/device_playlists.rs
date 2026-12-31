//! Editing playlists directly on a USB stick: create, rename,
//! move, delete, add and remove tracks; and deleting tracks from the stick. Each command reads the stick's
//! `export.pdb`, changes it, copies any audio and analysis files newly
//! needed, and writes the database back (atomically, last).
//!
//! Works on sticks TuneOx or rekordbox wrote: only the tables an edit touches
//! are rewritten, so history, artwork and the rest survive. When the stick
//! also has OneLibrary (`exportLibrary.db`, read by CDJ-3000 FW 3.30+,
//! XDJ-AZ and other newer players), the same playlist change is made there
//! (`onelibrary::sync_playlists`), so both kinds of player see it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::TrackId;
use tuneox_pioneer::pdb::{DeviceLibrary, PdbPlaylist, PdbTrack};
use tuneox_pioneer::{onelibrary, pdb, pdb_patch};

use crate::export_usb::{
    REKORDBOX_DIR, claim, copy_analysis, copy_if_changed, on_stick, own_analysis, pdb_track,
    remove_apple_double, stick_path, write_atomic,
};
use crate::stick_edits::carry_tags;
use crate::{Command, Context, Effect, Error, Result};

/// Reads the stick's library, lets `f` change it, patches `export.pdb` in
/// place (tables the edit didn't touch keep their bytes) and writes it back.
pub(crate) fn edit<T>(
    path: &str,
    f: impl FnOnce(&Path, &mut DeviceLibrary) -> Result<T>,
) -> Result<T> {
    let root = PathBuf::from(path);
    if crate::export_usb::marked_broken(&root) {
        return Err(Error::InvalidInput(format!(
            "rekordbox marked the library on {path} as broken (it stopped while writing it), so it isn't edited in place. Export to the stick again (export_usb) to write a new one."
        )));
    }
    let file = root.join(REKORDBOX_DIR).join("export.pdb");
    let data = std::fs::read(&file).map_err(|_| {
        Error::InvalidInput(format!(
            "{path} has no rekordbox library. Export to it first (export_usb) to edit its playlists here."
        ))
    })?;
    let mut out = None;
    let patched = pdb_patch::edit(&data, |lib| out = Some(f(&root, lib)))
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", file.display())))?;
    let out = out.expect("the edit runs once the file parses")?;
    let one = root.join(REKORDBOX_DIR).join("exportLibrary.db");
    let one_data = one.is_file().then(|| std::fs::read(&one)).transpose()?;
    save_undo(&root, &data, one_data.as_deref())?;
    write_atomic(&file, &patched)?;
    remove_apple_double(&root, "/PIONEER/rekordbox/export.pdb");
    crate::stick_manifest::note_playlists(&root, &patched);
    if one_data.is_some() {
        let parse = |d: &[u8]| pdb::parse(d).map_err(|e| Error::InvalidInput(e.to_string()));
        // export.pdb is already written: a OneLibrary that can't follow
        // (no key in this build) is left as it was, and says so.
        if let Err(e) = onelibrary::sync_playlists(&one, &parse(&data)?, &parse(&patched)?) {
            eprintln!(
                "{}: {e}; newer players keep the old playlists",
                one.display()
            );
        } else {
            remove_apple_double(&root, "/PIONEER/rekordbox/exportLibrary.db");
        }
    }
    Ok(out)
}

/// Earlier versions of the stick's `export.pdb`, newest last, for `undo_device_edit`.
const UNDO_DIR: &str = "PIONEER/TuneOx/undo";
const UNDO_KEEP: u32 = 20;

/// The numbered snapshots in the undo folder, oldest first.
fn undo_files(root: &Path) -> Vec<(u32, PathBuf)> {
    let mut files: Vec<_> = std::fs::read_dir(root.join(UNDO_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_str()?.strip_suffix(".pdb")?.parse().ok()?;
            Some((n, e.path()))
        })
        .collect();
    files.sort();
    files
}

/// Saves the stick's `export.pdb` (and OneLibrary, `N.db`, if it has one)
/// as the next undo step.
fn save_undo(root: &Path, data: &[u8], one: Option<&[u8]>) -> Result<()> {
    let files = undo_files(root);
    let next = files.last().map_or(1, |(n, _)| n + 1);
    std::fs::create_dir_all(root.join(UNDO_DIR))?;
    if let Some(one) = one {
        std::fs::write(root.join(UNDO_DIR).join(format!("{next}.db")), one)?;
    }
    std::fs::write(root.join(UNDO_DIR).join(format!("{next}.pdb")), data)?;
    for ext in ["pdb", "db"] {
        remove_apple_double(root, &format!("/{UNDO_DIR}/{next}.{ext}"));
    }
    let excess = (files.len() + 1).saturating_sub(UNDO_KEEP as usize);
    for (_, old) in &files[..excess] {
        let _ = std::fs::remove_file(old);
        let _ = std::fs::remove_file(old.with_extension("db"));
    }
    Ok(())
}

fn find(lib: &mut DeviceLibrary, id: u32) -> Result<&mut PdbPlaylist> {
    if id >= tuneox_pioneer::onelibrary::ONLY_ONELIBRARY {
        return Err(Error::InvalidInput(
            "this playlist is only in the stick's OneLibrary (for newer players); TuneOx can't edit that yet".into(),
        ));
    }
    lib.playlists
        .iter_mut()
        .find(|p| p.id == id)
        .ok_or_else(|| Error::NotFound(format!("stick playlist {id}")))
}

/// Puts `id` under `parent` at `position` (end if `None`), renumbering its
/// siblings. A folder can't go inside itself.
pub(crate) fn place(
    lib: &mut DeviceLibrary,
    id: u32,
    parent: u32,
    position: Option<u32>,
) -> Result<()> {
    if parent != 0 {
        let mut at = parent;
        while at != 0 {
            if at == id {
                return Err(Error::InvalidInput(
                    "a folder can't go inside itself".into(),
                ));
            }
            let p = lib.playlists.iter().find(|p| p.id == at);
            let p = p.ok_or_else(|| Error::NotFound(format!("stick playlist {at}")))?;
            if at == parent && !p.is_folder {
                return Err(Error::InvalidInput(format!("{} isn't a folder", p.name)));
            }
            at = p.parent_id;
        }
    }
    let mut siblings: Vec<u32> = {
        let mut s: Vec<_> = lib
            .playlists
            .iter()
            .filter(|p| p.parent_id == parent && p.id != id)
            .collect();
        s.sort_by_key(|p| p.sort_order);
        s.into_iter().map(|p| p.id).collect()
    };
    let at = position.map_or(siblings.len(), |p| (p as usize).min(siblings.len()));
    siblings.insert(at, id);
    for p in &mut lib.playlists {
        if p.id == id {
            p.parent_id = parent;
        }
        if let Some(n) = siblings.iter().position(|&s| s == p.id) {
            p.sort_order = n as u32;
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateDevicePlaylistInput {
    /// The stick's mount path (from `list_devices`).
    pub path: String,
    pub name: String,
    /// Folder to create it in; omit for the top level.
    #[serde(default)]
    pub parent_id: Option<u32>,
    #[serde(default)]
    pub folder: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct DevicePlaylistCreated {
    /// The new playlist's id on the stick.
    pub id: u32,
}

pub struct CreateDevicePlaylist;

impl Command for CreateDevicePlaylist {
    const NAME: &'static str = "create_device_playlist";
    const DESCRIPTION: &'static str = "Creates a playlist or folder on a USB stick (TuneOx or rekordbox export), at the end of its parent.";
    const EFFECT: Effect = Effect::Edit;
    type Input = CreateDevicePlaylistInput;
    type Output = DevicePlaylistCreated;

    fn run(_: &mut Context, i: Self::Input) -> Result<Self::Output> {
        edit(&i.path, |_, lib| {
            let id = lib.playlists.iter().map(|p| p.id).max().unwrap_or(0) + 1;
            lib.playlists.push(PdbPlaylist {
                id,
                parent_id: 0,
                sort_order: 0,
                name: i.name,
                is_folder: i.folder,
                track_ids: vec![],
            });
            place(lib, id, i.parent_id.unwrap_or(0), None)?;
            Ok(DevicePlaylistCreated { id })
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameDevicePlaylistInput {
    pub path: String,
    pub id: u32,
    pub name: String,
}

pub struct RenameDevicePlaylist;

impl Command for RenameDevicePlaylist {
    const NAME: &'static str = "rename_device_playlist";
    const DESCRIPTION: &'static str =
        "Renames a playlist or folder on a USB stick (TuneOx or rekordbox export).";
    const EFFECT: Effect = Effect::Edit;
    type Input = RenameDevicePlaylistInput;
    type Output = ();

    fn run(_: &mut Context, i: Self::Input) -> Result<()> {
        edit(&i.path, |_, lib| {
            find(lib, i.id)?.name = i.name;
            Ok(())
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveDevicePlaylistInput {
    pub path: String,
    pub id: u32,
    /// Folder to move it into; omit for the top level.
    #[serde(default)]
    pub parent_id: Option<u32>,
    /// Position among its new siblings, from 0; omit for the end.
    #[serde(default)]
    pub position: Option<u32>,
}

pub struct MoveDevicePlaylist;

impl Command for MoveDevicePlaylist {
    const NAME: &'static str = "move_device_playlist";
    const DESCRIPTION: &'static str =
        "Moves or reorders a playlist or folder on a USB stick (TuneOx or rekordbox export).";
    const EFFECT: Effect = Effect::Edit;
    type Input = MoveDevicePlaylistInput;
    type Output = ();

    fn run(_: &mut Context, i: Self::Input) -> Result<()> {
        edit(&i.path, |_, lib| {
            find(lib, i.id)?;
            place(lib, i.id, i.parent_id.unwrap_or(0), i.position)
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteDevicePlaylistInput {
    pub path: String,
    pub id: u32,
    /// Also delete its tracks from the stick, audio included, except ones
    /// another playlist still has. Can't be undone.
    #[serde(default)]
    pub with_tracks: bool,
}

pub struct DeleteDevicePlaylist;

impl Command for DeleteDevicePlaylist {
    const NAME: &'static str = "delete_device_playlist";
    const DESCRIPTION: &'static str = "Deletes a playlist, or a folder and everything in it, from a USB stick (TuneOx or rekordbox export). Tracks stay on the stick unless `with_tracks`: then the ones no other playlist has are deleted too, audio and analysis included.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeleteDevicePlaylistInput;
    type Output = DeletedTracks;

    fn run(_: &mut Context, i: Self::Input) -> Result<DeletedTracks> {
        if !i.with_tracks {
            edit(&i.path, |_, lib| drop_playlist(lib, i.id))?;
            return Ok(DeletedTracks::default());
        }
        delete_tracks(&i.path, |lib| {
            let had = drop_playlist(lib, i.id)?;
            let still: HashSet<u32> = lib
                .playlists
                .iter()
                .flat_map(|p| p.track_ids.iter().copied())
                .collect();
            Ok(had.difference(&still).copied().collect())
        })
    }
}

/// Removes a playlist, or a folder and everything in it. Returns the
/// tracks they had.
pub(crate) fn drop_playlist(lib: &mut DeviceLibrary, id: u32) -> Result<HashSet<u32>> {
    find(lib, id)?;
    let mut gone = HashSet::from([id]);
    // Children can be listed before parents, so repeat until stable.
    while let Some(p) = lib
        .playlists
        .iter()
        .find(|p| gone.contains(&p.parent_id) && !gone.contains(&p.id))
    {
        gone.insert(p.id);
    }
    let had = lib
        .playlists
        .iter()
        .filter(|p| gone.contains(&p.id))
        .flat_map(|p| p.track_ids.iter().copied())
        .collect();
    lib.playlists.retain(|p| !gone.contains(&p.id));
    Ok(had)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteDeviceTracksInput {
    pub path: String,
    /// Stick track IDs (`read_usb_library`).
    pub track_ids: Vec<u32>,
}

#[derive(Debug, Default, Serialize, JsonSchema)]
pub struct DeletedTracks {
    /// Tracks deleted from the stick's library.
    pub tracks: usize,
    /// Audio and analysis files deleted.
    pub files: usize,
}

pub struct DeleteDeviceTracks;

impl Command for DeleteDeviceTracks {
    const NAME: &'static str = "delete_device_tracks";
    const DESCRIPTION: &'static str = "Deletes tracks from a USB stick: from its library and every playlist on it, and their audio and analysis files. Can't be undone (undo_device_edit has nothing to go back to afterwards).";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeleteDeviceTracksInput;
    type Output = DeletedTracks;

    fn run(_: &mut Context, i: Self::Input) -> Result<DeletedTracks> {
        delete_tracks(&i.path, |lib| {
            // Never a guess: library IDs sent here by mistake mean other songs.
            let there: HashSet<u32> = lib.tracks.iter().map(|t| t.id).collect();
            if let Some(id) = i.track_ids.iter().find(|id| !there.contains(id)) {
                return Err(if *id >= onelibrary::ONLY_ONELIBRARY {
                    Error::InvalidInput("a track is only in the stick's OneLibrary (for newer players); TuneOx can't delete those yet".into())
                } else {
                    Error::NotFound(format!("stick track {id}"))
                });
            }
            Ok(i.track_ids.into_iter().collect())
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClearDeviceInput {
    pub path: String,
}

pub struct ClearDevice;

impl Command for ClearDevice {
    const NAME: &'static str = "clear_device";
    const DESCRIPTION: &'static str = "Deletes every track and playlist from a USB stick (TuneOx or rekordbox export), audio and analysis included, leaving an empty library players still read. Play histories stay. Can't be undone.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ClearDeviceInput;
    type Output = DeletedTracks;

    fn run(_: &mut Context, i: Self::Input) -> Result<DeletedTracks> {
        delete_tracks(&i.path, |lib| {
            lib.playlists.clear();
            Ok(lib.tracks.iter().map(|t| t.id).collect())
        })
    }
}

/// Deletes the tracks `pick` returns (it may change playlists too) from the
/// stick's library, both formats, then their audio and analysis files where
/// no track left uses them. The stick's undo steps go too: they'd bring
/// back tracks without audio.
fn delete_tracks(
    path: &str,
    pick: impl FnOnce(&mut DeviceLibrary) -> Result<HashSet<u32>>,
) -> Result<DeletedTracks> {
    let root = PathBuf::from(path);
    let (gone, used) = edit(path, |_, lib| {
        let ids = pick(lib)?;
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut lib.tracks)
            .into_iter()
            .partition(|t| ids.contains(&t.id));
        for p in &mut lib.playlists {
            p.track_ids.retain(|id| !ids.contains(id));
        }
        let used: HashSet<String> = kept
            .iter()
            .flat_map(|t| [Some(&t.path), t.analysis_path.as_ref()])
            .flatten()
            .map(|p| p.to_lowercase())
            .collect();
        lib.tracks = kept;
        Ok((gone, used))
    })?;
    let one = root.join(REKORDBOX_DIR).join("exportLibrary.db");
    if one.is_file() && !gone.is_empty() {
        let paths: Vec<String> = gone.iter().map(|t| t.path.clone()).collect();
        match onelibrary::remove_tracks(&one, &paths) {
            Ok(()) => remove_apple_double(&root, "/PIONEER/rekordbox/exportLibrary.db"),
            Err(e) => eprintln!(
                "{}: {e}; newer players still list the deleted tracks",
                one.display()
            ),
        }
    }
    let _ = std::fs::remove_dir_all(root.join(UNDO_DIR));
    let mut files = 0;
    for t in &gone {
        let anlz = t
            .analysis_path
            .as_deref()
            .and_then(|a| a.strip_suffix(".DAT"));
        // A file another track still uses stays.
        let audio = Some(t.path.clone()).filter(|p| !used.contains(&p.to_lowercase()));
        let analysis = anlz
            .filter(|b| !used.contains(&format!("{b}.DAT").to_lowercase()))
            .into_iter()
            .flat_map(|b| ["DAT", "EXT", "2EX"].map(|ext| format!("{b}.{ext}")));
        for stored in audio.into_iter().chain(analysis) {
            // Only what an export puts there, never anything else on the stick.
            let ours = stored.starts_with("/Contents/") || stored.starts_with("/PIONEER/USBANLZ/");
            if ours
                && !stored.contains("/../")
                && crate::stick_manifest::remove_on_stick(&root, &stored)
            {
                files += 1;
            }
        }
    }
    Ok(DeletedTracks {
        tracks: gone.len(),
        files,
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddToDevicePlaylistInput {
    pub path: String,
    /// The stick playlist.
    pub id: u32,
    /// Library track ids, in order. Copied to the stick if not there yet.
    pub track_ids: Vec<TrackId>,
    /// Where to insert, from 0; omit to append.
    #[serde(default)]
    pub position: Option<usize>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct AddToDevicePlaylistOutput {
    pub added: usize,
    /// Tracks left out because they're in the stick's All tracks already.
    #[serde(default)]
    pub already_there: usize,
    /// Audio files copied this time.
    pub audio_copied: usize,
    /// Tracks already on the stick that got the waveform, beat grid, BPM or
    /// key they were missing there.
    #[serde(default)]
    pub filled_in: usize,
    /// Tracks left out because their audio file is missing.
    pub missing: Vec<String>,
}

pub struct AddToDevicePlaylist;

impl Command for AddToDevicePlaylist {
    const NAME: &'static str = "add_to_device_playlist";
    const DESCRIPTION: &'static str = "Adds library tracks to a playlist on a USB stick (TuneOx or rekordbox export), copying their audio and analysis files there if needed. Tracks not analysed yet are analysed first; ones already on the stick without a waveform, BPM or key get them.";
    const EFFECT: Effect = Effect::Edit;
    type Input = AddToDevicePlaylistInput;
    type Output = AddToDevicePlaylistOutput;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<Self::Output> {
        crate::analysis::finish_first(ctx, &i.track_ids.iter().copied().collect(), || false)?;
        // Tracks the stick has already: (library ID, path on the stick).
        let mut present = Vec::new();
        let mut out = edit(&i.path, |root, lib| {
            let target = find(lib, i.id)?;
            if target.is_folder {
                return Err(Error::InvalidInput("can't add tracks to a folder".into()));
            }
            // The stick's All tracks (the whole collection) lists each track
            // once: dropping tracks it has again mustn't add them twice, and
            // tracks new to the stick go into it too.
            let every: HashSet<u32> = lib.tracks.iter().map(|t| t.id).collect();
            let whole = lib
                .playlists
                .iter()
                .find(|p| {
                    p.parent_id == 0
                        && !p.is_folder
                        && p.name == "All tracks"
                        && p.track_ids.iter().copied().collect::<HashSet<_>>() == every
                })
                .map(|p| p.id);
            let all_tracks = whole == Some(i.id);
            let mut out = AddToDevicePlaylistOutput {
                added: 0,
                already_there: 0,
                audio_copied: 0,
                filled_in: 0,
                missing: vec![],
            };
            let mut used = HashSet::new();
            for t in &lib.tracks {
                claim(&t.path, &mut used);
            }
            let mut ids = Vec::new();
            for (n, id) in i.track_ids.iter().enumerate() {
                ctx.progress("copying tracks", n as u64, i.track_ids.len() as u64);
                let track = ctx
                    .library
                    .track(*id)?
                    .ok_or_else(|| Error::NotFound(format!("track {id}")))?;
                let source = Path::new(&track.info.path);
                if !source.is_file() {
                    out.missing.push(track.info.path.clone());
                    continue;
                }
                // Already on the stick: the same file name and audio, best where
                // it would be copied to, but its folder keeps the artist and
                // album it had then.
                let natural = stick_path(&track, &mut HashSet::new());
                let name = |p: &str| p.rsplit('/').next().map(str::to_lowercase);
                let there = lib.tracks.iter().filter(|t| {
                    name(&t.path) == name(&natural)
                        && crate::stick_manifest::same_audio(source, &on_stick(root, &t.path))
                });
                if let Some(t) = there.max_by_key(|t| t.path == natural) {
                    ids.push(t.id);
                    present.push((*id, t.path.clone()));
                    continue;
                }
                let dest = stick_path(&track, &mut used);
                out.audio_copied +=
                    copy_if_changed(source, &on_stick(root, &dest))?.is_some() as usize;
                let analysis = put_analysis(ctx, &track, root, &dest)?;
                let stick_id = lib.tracks.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                remove_apple_double(root, &dest);
                lib.tracks.push(pdb_track(stick_id, &track, dest, analysis));
                ids.push(stick_id);
            }
            let p = find(lib, i.id)?;
            if all_tracks {
                let mut seen: HashSet<u32> = p.track_ids.iter().copied().collect();
                let before = ids.len();
                ids.retain(|id| seen.insert(*id));
                out.already_there = before - ids.len();
            }
            out.added = ids.len();
            let at = i
                .position
                .map_or(p.track_ids.len(), |n| n.min(p.track_ids.len()));
            p.track_ids.splice(at..at, ids);
            if all_tracks {
                // Also mends one a repeat drop already doubled up.
                let mut seen = HashSet::new();
                p.track_ids.retain(|id| seen.insert(*id));
            } else if let Some(whole) = whole {
                let new: Vec<u32> = lib.tracks.iter().map(|t| t.id).collect();
                let new = new.into_iter().filter(|id| !every.contains(id));
                find(lib, whole)?.track_ids.extend(new);
            }
            Ok(out)
        })?;
        out.filled_in = crate::stick_edits::fill_in(ctx, Path::new(&i.path), &present)?;
        Ok(out)
    }
}

/// Writes a library track's analysis files for `audio` on the stick:
/// rekordbox's if it has them, else TuneOx's own. Returns the `.DAT`'s path
/// there; `None` when there's no analysis.
pub(crate) fn put_analysis(
    ctx: &Context,
    track: &tuneox_core::Track,
    root: &Path,
    audio: &str,
) -> Result<Option<String>> {
    let cues = ctx.library.cues(track.id)?;
    let mut dat = None;
    if let Some(dir) = ctx.library.analysis_dir(track.id)? {
        let grid = ctx.library.beat_grid(track.id)?;
        let (dir, grid) = (Path::new(&dir), grid.as_ref());
        dat = copy_analysis(dir, root, audio, &cues, grid, None, &mut Vec::new())?;
    }
    if dat.is_none() {
        dat = own_analysis(ctx, track, root, audio, &cues, None, &mut Vec::new())?;
    }
    if let Some(dat) = &dat {
        for ext in ["DAT", "EXT", "2EX"] {
            remove_apple_double(root, &dat.replace(".DAT", &format!(".{ext}")));
        }
    }
    Ok(dat)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveFromDevicePlaylistInput {
    pub path: String,
    pub id: u32,
    /// Positions in the playlist, from 0.
    pub positions: Vec<usize>,
}

pub struct RemoveFromDevicePlaylist;

impl Command for RemoveFromDevicePlaylist {
    const NAME: &'static str = "remove_from_device_playlist";
    const DESCRIPTION: &'static str = "Removes entries (by position) from a playlist on a USB stick (TuneOx or rekordbox export). The audio stays on the stick.";
    const EFFECT: Effect = Effect::Edit;
    type Input = RemoveFromDevicePlaylistInput;
    type Output = ();

    fn run(_: &mut Context, i: Self::Input) -> Result<()> {
        edit(&i.path, |_, lib| {
            let drop: HashSet<usize> = i.positions.into_iter().collect();
            let p = find(lib, i.id)?;
            p.track_ids = std::mem::take(&mut p.track_ids)
                .into_iter()
                .enumerate()
                .filter(|(n, _)| !drop.contains(n))
                .map(|(_, t)| t)
                .collect();
            Ok(())
        })
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct UndoDeviceEditOutput {
    /// False when there was nothing left to undo.
    pub undone: bool,
}

pub struct UndoDeviceEdit;

impl Command for UndoDeviceEdit {
    const NAME: &'static str = "undo_device_edit";
    const DESCRIPTION: &'static str = "Undoes the last playlist edit on a USB stick by putting its previous export.pdb (and exportLibrary.db) back (up to 20 steps). Tags saved since stay. Audio copied to the stick stays.";
    const EFFECT: Effect = Effect::Edit;
    type Input = crate::DeviceInput;
    type Output = UndoDeviceEditOutput;

    fn run(_: &mut Context, i: crate::DeviceInput) -> Result<UndoDeviceEditOutput> {
        let root = PathBuf::from(&i.path);
        let Some((_, last)) = undo_files(&root).pop() else {
            return Ok(UndoDeviceEditOutput { undone: false });
        };
        let file = root.join(REKORDBOX_DIR).join("export.pdb");
        // Tags saved since (save_to_stick) aren't what's being undone.
        let bad = |e: pdb::Error| Error::InvalidInput(format!("{}: {e}", file.display()));
        let now: HashMap<String, PdbTrack> = pdb::read(&file)
            .map_err(bad)?
            .tracks
            .into_iter()
            .map(|t| (t.path.clone(), t))
            .collect();
        let mut saved = Vec::new();
        let restored = pdb_patch::edit(&std::fs::read(&last)?, |lib| {
            for t in &mut lib.tracks {
                if let Some(now) = now.get(&t.path) {
                    let was = t.clone();
                    carry_tags(t, now);
                    if *t != was {
                        saved.push((was, t.clone()));
                    }
                }
            }
        })
        .map_err(bad)?;
        write_atomic(&file, &restored)?;
        crate::stick_manifest::note_playlists(&root, &restored);
        let one = last.with_extension("db");
        if one.is_file() {
            let target = root.join(REKORDBOX_DIR).join("exportLibrary.db");
            write_atomic(&target, &std::fs::read(&one)?)?;
            for side in ["-wal", "-shm"] {
                let _ =
                    std::fs::remove_file(target.with_file_name(format!("exportLibrary.db{side}")));
            }
            std::fs::remove_file(one)?;
            if !saved.is_empty()
                && let Err(e) = onelibrary::update_tracks(&target, &saved)
            {
                eprintln!("{}: {e}; newer players show older tags", target.display());
            }
            remove_apple_double(&root, "/PIONEER/rekordbox/exportLibrary.db");
        }
        std::fs::remove_file(last)?;
        remove_apple_double(&root, "/PIONEER/rekordbox/export.pdb");
        Ok(UndoDeviceEditOutput { undone: true })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export_usb::tests::setup;
    use crate::{ExportUsb, ExportUsbInput};
    use tuneox_pioneer::pdb;

    #[test]
    fn deletes_tracks_and_clears_a_stick() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let path = stick.display().to_string();
        let mut ctx = setup(&music);
        ExportUsb::run(
            &mut ctx,
            ExportUsbInput {
                path: path.clone(),
                playlist_ids: None,
                all_tracks: false,
                replace_existing: false,
                newer_players: None,
                dry_run: false,
            },
        )
        .unwrap();
        let read = || pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        let one = stick.join("PIONEER/rekordbox/exportLibrary.db");
        let one_tracks = || {
            one.is_file()
                .then(|| onelibrary::read(&one).unwrap().tracks.len())
        };
        let on_stick = |p: &str| crate::export_usb::on_stick(&stick, p).is_file();
        let before = read();
        assert!(before.tracks.len() >= 2);
        let t = before.tracks[0].clone();
        assert!(on_stick(&t.path));

        // An ID the stick doesn't have is refused, and nothing is deleted.
        let wrong = DeleteDeviceTracks::run(
            &mut ctx,
            DeleteDeviceTracksInput {
                path: path.clone(),
                track_ids: vec![t.id, 9999],
            },
        );
        assert!(matches!(wrong, Err(Error::NotFound(_))));
        assert_eq!(read().tracks.len(), before.tracks.len());

        let out = DeleteDeviceTracks::run(
            &mut ctx,
            DeleteDeviceTracksInput {
                path: path.clone(),
                track_ids: vec![t.id],
            },
        )
        .unwrap();
        let after = read();
        assert_eq!(out.tracks, 1);
        assert_eq!(after.tracks.len(), before.tracks.len() - 1);
        assert!(after.playlists.iter().all(|p| !p.track_ids.contains(&t.id)));
        assert!(!on_stick(&t.path));
        assert!(t.analysis_path.as_deref().is_none_or(|a| !on_stick(a)));
        assert!(on_stick(&after.tracks[0].path));
        if let Some(n) = one_tracks() {
            assert_eq!(n, after.tracks.len());
        }

        ClearDevice::run(&mut ctx, ClearDeviceInput { path: path.clone() }).unwrap();
        let cleared = read();
        assert!(cleared.tracks.is_empty() && cleared.playlists.is_empty());
        assert!(!on_stick(&after.tracks[0].path));
        assert_eq!(one_tracks().unwrap_or(0), 0);
    }

    #[test]
    fn all_tracks_lists_each_track_once() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let path = stick.display().to_string();
        let mut ctx = setup(&music);
        let export = ExportUsbInput {
            path: path.clone(),
            playlist_ids: None,
            all_tracks: true,
            replace_existing: false,
            newer_players: None,
            dry_run: false,
        };
        ExportUsb::run(&mut ctx, export).unwrap();
        let read = || pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        let all = |lib: &pdb::DeviceLibrary| {
            lib.playlists
                .iter()
                .find(|p| p.name == "All tracks")
                .unwrap()
                .clone()
        };
        let before = read();
        let id = all(&before).id;
        // A repeat drop on an older build doubled one up: it gets mended.
        let mut doubled = before.clone();
        let first = doubled.tracks[0].id;
        doubled
            .playlists
            .iter_mut()
            .find(|p| p.id == id)
            .unwrap()
            .track_ids
            .push(first);
        std::fs::write(
            stick.join("PIONEER/rekordbox/export.pdb"),
            tuneox_pioneer::pdb_write::write_export(&doubled),
        )
        .unwrap();

        let lib_ids: Vec<_> = ctx
            .library
            .tracks(0, 1000)
            .unwrap()
            .iter()
            .map(|t| t.id)
            .collect();
        let out = AddToDevicePlaylist::run(
            &mut ctx,
            AddToDevicePlaylistInput {
                path: path.clone(),
                id,
                track_ids: lib_ids.clone(),
                position: None,
            },
        )
        .unwrap();
        assert_eq!(out.added, 0);
        assert_eq!(out.already_there + out.missing.len(), lib_ids.len());
        assert!(out.already_there >= 2);
        let after = read();
        assert_eq!(all(&after).track_ids, all(&before).track_ids);
        assert_eq!(after.tracks.len(), before.tracks.len());

        // New to the stick by way of another playlist: in All tracks too.
        let file = music.join("new.mp3");
        std::fs::write(&file, b"new audio").unwrap();
        let import = ctx.library.import("test", "new").unwrap();
        let info = tuneox_core::TrackInfo {
            path: file.display().to_string(),
            title: "new".into(),
            ..Default::default()
        };
        let new = import.upsert_track("new", &info, None).unwrap().id;
        import.commit().unwrap();
        let other = after
            .playlists
            .iter()
            .find(|p| !p.is_folder && p.id != id)
            .unwrap();
        AddToDevicePlaylist::run(
            &mut ctx,
            AddToDevicePlaylistInput {
                path: path.clone(),
                id: other.id,
                track_ids: vec![new],
                position: None,
            },
        )
        .unwrap();
        let grown = read();
        assert_eq!(grown.tracks.len(), after.tracks.len() + 1);
        assert_eq!(all(&grown).track_ids.len(), grown.tracks.len());
    }

    /// Files dropped straight on a stick: copied only once they're analysed,
    /// so they have their waveform, BPM and key there. A copy that went
    /// without (an older TuneOx) gets them when it's dropped again.
    #[test]
    fn new_tracks_reach_a_stick_analysed() {
        use crate::analysis::tests::{groove, write_signal};
        let tmp = tempfile::tempdir().unwrap();
        let stick = tmp.path().join("STICK");
        std::fs::create_dir_all(&stick).unwrap();
        let path = stick.display().to_string();
        let db = tmp.path().join("library.db");
        // As in the desktop app: analysis runs on other threads.
        let analyzer = crate::Analyzer::start(&db, None).unwrap();
        let library = tuneox_library::Library::open(&db).unwrap();
        let mut ctx = Context::new(library, Some(db)).with_analyzer(analyzer);
        ctx.music_folder = Some(tmp.path().join("Music"));
        let add = |ctx: &mut Context, name: &str, bpm: f64| -> TrackId {
            let file = tmp.path().join(name);
            let (kick, tau) = (groove(bpm), std::f64::consts::TAU);
            write_signal(&file, 20.0, move |t, i| {
                kick(t, i) + 0.2 * (tau * 220.0 * t).sin() + 0.2 * (tau * 261.6 * t).sin()
            });
            let out = crate::run_json(ctx, "add_files", serde_json::json!({ "paths": [file] }));
            out.unwrap()["added"][0].as_i64().unwrap()
        };
        add(&mut ctx, "first.wav", 124.0);
        let export = ExportUsbInput {
            path: path.clone(),
            playlist_ids: None,
            all_tracks: true,
            replace_existing: false,
            newer_players: None,
            dry_run: false,
        };
        ExportUsb::run(&mut ctx, export).unwrap();
        let read = || crate::devices::read_stick(&stick).unwrap();
        // A full export waits for the analysis too.
        assert!(read().tracks[0].bpm.is_some());
        assert!(read().tracks[0].analysis_path.is_some());
        let all = read().playlists[0].id;

        let id = add(&mut ctx, "dropped.wav", 128.0);
        let drop = |ctx: &mut Context| {
            let input = AddToDevicePlaylistInput {
                path: path.clone(),
                id: all,
                track_ids: vec![id],
                position: None,
            };
            AddToDevicePlaylist::run(ctx, input).unwrap()
        };
        let out = drop(&mut ctx);
        assert_eq!((out.added, out.filled_in), (1, 0));
        let dropped = || {
            let lib = read();
            lib.tracks
                .into_iter()
                .find(|t| t.title == "dropped")
                .unwrap()
        };
        let there = dropped();
        let info = ctx.library.track(id).unwrap().unwrap().info;
        assert!(there.bpm.is_some() && there.key.is_some());
        assert_eq!(there.bpm, info.bpm);
        assert_eq!(there.key, info.key.map(|k| k.to_string()));
        let dat = on_stick(&stick, there.analysis_path.as_deref().unwrap());
        assert!(dat.is_file() && dat.with_extension("EXT").is_file());

        // Nothing missing: a repeat drop changes nothing.
        let out = drop(&mut ctx);
        assert_eq!((out.added, out.already_there, out.filled_in), (0, 1, 0));

        // Without its analysis, as it used to arrive.
        for ext in ["DAT", "EXT", "2EX"] {
            std::fs::remove_file(dat.with_extension(ext)).unwrap();
        }
        let mut bare = there.clone();
        (bare.bpm, bare.key, bare.analysis_path) = (None, None, None);
        bare.rating = 3; // Set on the stick: stays.
        crate::stick_edits::save_rows(&stick, &[(there.clone(), bare)]).unwrap();
        assert_eq!((dropped().bpm, dropped().analysis_path), (None, None));
        let out = drop(&mut ctx);
        assert_eq!((out.added, out.already_there, out.filled_in), (0, 1, 1));
        let filled = dropped();
        assert_eq!((filled.bpm, &filled.key), (there.bpm, &there.key));
        assert_eq!(filled.analysis_path, there.analysis_path);
        assert_eq!(filled.rating, 3);
        assert!(dat.is_file() && dat.with_extension("EXT").is_file());
        // Newer players read it from the other library.
        let one = stick.join(REKORDBOX_DIR).join("exportLibrary.db");
        if one.is_file() {
            let one = onelibrary::read(&one).unwrap();
            let t = one.tracks.iter().find(|t| t.title == "dropped").unwrap();
            assert_eq!(t.bpm, there.bpm);
        }
    }

    /// Its folder on the stick is named after the artist and album it had.
    #[test]
    fn a_track_renamed_since_isnt_copied_to_the_stick_again() {
        use crate::analysis::tests::{groove, write_signal};
        use serde_json::json;
        let tmp = tempfile::tempdir().unwrap();
        let stick = tmp.path().join("STICK");
        std::fs::create_dir_all(&stick).unwrap();
        let (file, other) = (tmp.path().join("a.wav"), tmp.path().join("b/a.wav"));
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        write_signal(&file, 4.0, groove(124.0));
        write_signal(&other, 4.0, groove(140.0));
        let mut ctx = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
        crate::run_json(&mut ctx, "add_files", json!({ "paths": [file] })).unwrap();
        let export = json!({ "path": stick, "all_tracks": true });
        crate::run_json(&mut ctx, "export_usb", export).unwrap();
        let edit = tuneox_library::TrackEdit {
            artist: Some(Some("Someone".into())),
            ..Default::default()
        };
        ctx.library.update_tracks(&[1], &edit).unwrap();
        crate::run_json(&mut ctx, "add_files", json!({ "paths": [other] })).unwrap();
        let read = || pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        let all = read().playlists[0].id;
        let mut drop = |id: i64| {
            let input = json!({ "path": stick, "id": all, "track_ids": [id] });
            crate::run_json(&mut ctx, "add_to_device_playlist", input).unwrap()
        };
        let out = drop(1);
        assert_eq!(
            (&out["already_there"], &out["audio_copied"]),
            (&json!(1), &json!(0)),
            "{out}"
        );
        assert_eq!(read().tracks.len(), 1);
        // Another song with the same file name is still added.
        assert_eq!(drop(2)["audio_copied"], 1);
        assert_eq!(read().tracks.len(), 2);
    }

    /// Without the app (the CLI), the export analyses by itself: not as part
    /// of the export's own edit, or undo would take the analysis away.
    #[test]
    fn analysing_for_a_stick_isnt_undone_with_it() {
        use crate::analysis::tests::{groove, write_signal};
        use serde_json::json;
        let tmp = tempfile::tempdir().unwrap();
        let (stick, file) = (tmp.path().join("STICK"), tmp.path().join("a.wav"));
        std::fs::create_dir_all(&stick).unwrap();
        write_signal(&file, 20.0, groove(124.0));
        let db = tmp.path().join("library.db");
        let library = tuneox_library::Library::open(&db).unwrap();
        let mut ctx = Context::new(library, Some(db));
        ctx.music_folder = Some(tmp.path().join("Music"));
        crate::run_json(&mut ctx, "add_files", json!({ "paths": [file] })).unwrap();
        let export = json!({ "path": stick, "all_tracks": true });
        crate::run_json(&mut ctx, "export_usb", export).unwrap();
        assert!(ctx.library.tracks(0, 1).unwrap()[0].info.bpm.is_some());
        let edits = ctx.library.edits(10).unwrap();
        assert_eq!(
            edits.iter().map(|e| &*e.command).collect::<Vec<_>>(),
            ["add_files"]
        );
    }

    #[test]
    fn edits_playlists_on_an_exported_stick() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let path = stick.display().to_string();
        let mut ctx = setup(&music);

        let not_ours = CreateDevicePlaylist::run(
            &mut ctx,
            CreateDevicePlaylistInput {
                path: path.clone(),
                name: "X".into(),
                parent_id: None,
                folder: false,
            },
        );
        assert!(
            not_ours
                .unwrap_err()
                .to_string()
                .contains("Export to it first")
        );

        // Export only Saturday (track B), so A is new to the stick.
        let all = ctx.library.playlists().unwrap();
        let saturday = all.iter().find(|p| p.name == "Saturday").unwrap().id;
        ExportUsb::run(
            &mut ctx,
            ExportUsbInput {
                path: path.clone(),
                playlist_ids: Some(vec![saturday]),
                all_tracks: false,
                replace_existing: false,
                newer_players: None,
                dry_run: false,
            },
        )
        .unwrap();
        // A stick rekordbox wrote has no TuneOx marker; edits still work.
        std::fs::remove_file(stick.join(crate::export_usb::MARKER)).unwrap();
        let read = || pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        // Newer players see what older ones do: OneLibrary matches export.pdb.
        let agree = || {
            let one = stick.join("PIONEER/rekordbox/exportLibrary.db");
            assert_eq!(one.is_file(), crate::export_usb::onelibrary_writable());
            if !one.is_file() {
                return;
            }
            let device = read();
            let m = onelibrary::merge(device.clone(), onelibrary::read(&one).unwrap());
            assert_eq!(m.library.tracks.len(), device.tracks.len());
            assert_eq!(m.library.playlists.len(), device.playlists.len());
            assert!(
                m.playlists.values().all(|f| *f == onelibrary::Found::Both),
                "{:?}",
                m.playlists
            );
        };
        agree();

        let create = |ctx: &mut Context, name: &str, parent_id, folder| {
            CreateDevicePlaylist::run(
                ctx,
                CreateDevicePlaylistInput {
                    path: path.clone(),
                    name: name.into(),
                    parent_id,
                    folder,
                },
            )
            .unwrap()
            .id
        };
        let sets = create(&mut ctx, "Sets", None, true);
        let warmup = create(&mut ctx, "Warmup", Some(sets), false);

        let friday = all.iter().find(|p| p.name == "Friday").unwrap().id;
        let lib_ids: Vec<TrackId> = ctx.library.playlist_tracks(friday).unwrap(); // A, Gone, B
        let out = AddToDevicePlaylist::run(
            &mut ctx,
            AddToDevicePlaylistInput {
                path: path.clone(),
                id: warmup,
                track_ids: lib_ids,
                position: None,
            },
        )
        .unwrap();
        assert_eq!(
            (out.added, out.audio_copied, out.missing.len()),
            (2, 1, 1),
            "B reused, A copied, Gone missing"
        );
        let lib = read();
        assert_eq!(lib.tracks.len(), 2);
        let w = lib.playlists.iter().find(|p| p.id == warmup).unwrap();
        assert_eq!((w.parent_id, w.track_ids.len()), (sets, 2));
        assert!(stick.join("Contents/Art_ist/UnknownAlbum/a.mp3").is_file());
        agree();

        RemoveFromDevicePlaylist::run(
            &mut ctx,
            RemoveFromDevicePlaylistInput {
                path: path.clone(),
                id: warmup,
                positions: vec![0],
            },
        )
        .unwrap();
        RenameDevicePlaylist::run(
            &mut ctx,
            RenameDevicePlaylistInput {
                path: path.clone(),
                id: warmup,
                name: "Opening".into(),
            },
        )
        .unwrap();
        MoveDevicePlaylist::run(
            &mut ctx,
            MoveDevicePlaylistInput {
                path: path.clone(),
                id: warmup,
                parent_id: None,
                position: Some(0),
            },
        )
        .unwrap();
        // Undo puts the move back, then the rename.
        let undo = |ctx: &mut Context| {
            UndoDeviceEdit::run(ctx, crate::DeviceInput { path: path.clone() })
                .unwrap()
                .undone
        };
        assert!(undo(&mut ctx));
        agree();
        assert_eq!(
            read()
                .playlists
                .iter()
                .find(|p| p.id == warmup)
                .unwrap()
                .parent_id,
            sets
        );
        assert!(undo(&mut ctx));
        let w = read()
            .playlists
            .into_iter()
            .find(|p| p.id == warmup)
            .unwrap();
        assert_eq!(w.name, "Warmup");
        agree();
        MoveDevicePlaylist::run(
            &mut ctx,
            MoveDevicePlaylistInput {
                path: path.clone(),
                id: warmup,
                parent_id: None,
                position: Some(0),
            },
        )
        .unwrap();
        RenameDevicePlaylist::run(
            &mut ctx,
            RenameDevicePlaylistInput {
                path: path.clone(),
                id: warmup,
                name: "Opening".into(),
            },
        )
        .unwrap();
        let lib = read();
        let w = lib.playlists.iter().find(|p| p.id == warmup).unwrap();
        assert_eq!(
            (
                w.name.as_str(),
                w.parent_id,
                w.sort_order,
                w.track_ids.len()
            ),
            ("Opening", 0, 0, 1)
        );

        let bad = MoveDevicePlaylist::run(
            &mut ctx,
            MoveDevicePlaylistInput {
                path: path.clone(),
                id: sets,
                parent_id: Some(sets),
                position: None,
            },
        );
        assert!(bad.is_err(), "a folder can't go inside itself");

        // Deleting the exported folder takes Saturday with it.
        let gigs = lib.playlists.iter().find(|p| p.name == "Gigs").unwrap().id;
        DeleteDevicePlaylist::run(
            &mut ctx,
            DeleteDevicePlaylistInput {
                path: path.clone(),
                id: gigs,
                with_tracks: false,
            },
        )
        .unwrap();
        let names: Vec<_> = read().playlists.into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["Opening", "Sets"]);
        agree();

        // Copying stick tracks to this Mac makes collection tracks with their own files.
        let on_stick: Vec<u32> = read().tracks.iter().map(|t| t.id).collect();
        let lib_ids = crate::ImportUsbTracks::run(
            &mut ctx,
            crate::ImportUsbTracksInput {
                path: path.clone(),
                track_ids: on_stick,
            },
        )
        .unwrap()
        .track_ids;
        let mac = tmp.path().join("mac");
        let copy = |ctx: &mut Context| {
            crate::CopyUsbTracks::run(
                ctx,
                crate::CopyUsbTracksInput {
                    path: path.clone(),
                    track_ids: lib_ids.clone(),
                    folder: Some(mac.display().to_string()),
                },
            )
            .unwrap()
            .track_ids
        };
        let copies = copy(&mut ctx);
        assert_eq!(copies.len(), 2);
        assert!(copies.iter().all(|id| !lib_ids.contains(id)));
        let t = ctx.library.track(copies[0]).unwrap().unwrap();
        assert!(
            t.info.path.starts_with(&mac.display().to_string())
                && Path::new(&t.info.path).is_file()
        );
        assert_eq!(copy(&mut ctx), copies, "copying again reuses them");
    }
}
