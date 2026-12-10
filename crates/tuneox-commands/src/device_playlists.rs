//! Editing playlists directly on a USB stick: create, rename,
//! move, delete, add and remove tracks. Each command reads the stick's
//! `export.pdb`, changes it, copies any audio and analysis files newly
//! needed, and writes the database back (atomically, last).
//!
//! Works on sticks TuneOx or rekordbox wrote: only the tables an edit touches
//! are rewritten, so history, artwork and the rest survive. When the stick
//! also has OneLibrary (`exportLibrary.db`, read by CDJ-3000 FW 3.30+,
//! XDJ-AZ and other newer players), the same playlist change is made there
//! (`onelibrary::sync_playlists`), so both kinds of player see it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{PlaylistKind, TrackId};
use tuneox_pioneer::pdb::{DeviceLibrary, PdbPlaylist};
use tuneox_pioneer::{onelibrary, pdb, pdb_patch};

use crate::export_usb::{
    REKORDBOX_DIR, copy_analysis, copy_if_changed, on_stick, own_analysis, pdb_track,
    remove_apple_double, stick_path, write_atomic,
};
use crate::stick_manifest::{self, Manifest};
use crate::{Command, Context, Effect, Error, Result};

/// The stick's manifest when this library syncs it. Its playlists are
/// rewritten from the library at each sync, so an edit to one of them is
/// made to the library's playlist too, or the sync would undo it.
fn synced(ctx: &Context, path: &str) -> Option<Manifest> {
    stick_manifest::read(Path::new(path)).filter(|m| {
        m.sync
            .as_ref()
            .is_some_and(|s| s.library == crate::export_usb::library_id(ctx))
    })
}

/// Reads the stick's library, lets `f` change it, patches `export.pdb` in
/// place (tables the edit didn't touch keep their bytes) and writes it back.
fn edit<T>(path: &str, f: impl FnOnce(&Path, &mut DeviceLibrary) -> Result<T>) -> Result<T> {
    let root = PathBuf::from(path);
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
    crate::stick_manifest::note_playlists(&root, &data, &patched);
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
fn place(lib: &mut DeviceLibrary, id: u32, parent: u32, position: Option<u32>) -> Result<()> {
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

    fn run(ctx: &mut Context, i: Self::Input) -> Result<Self::Output> {
        let (name, folder, parent) = (i.name.clone(), i.folder, i.parent_id);
        let out = edit(&i.path, |_, lib| {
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
        })?;
        if let Some(mut m) = synced(ctx, &i.path) {
            let parent = parent.and_then(|p| m.from_library.get(&p).copied());
            let kind = if folder {
                PlaylistKind::Folder
            } else {
                PlaylistKind::Playlist
            };
            let made = ctx.library.create_playlist(parent, &name, kind)?;
            m.from_library.insert(out.id, made);
            if let Some(s) = m.sync.as_mut()
                && let Some(ids) = s.playlist_ids.as_mut()
            {
                ids.push(made);
            }
            stick_manifest::write(Path::new(&i.path), &m)?;
        }
        Ok(out)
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

    fn run(ctx: &mut Context, i: Self::Input) -> Result<()> {
        edit(&i.path, |_, lib| {
            find(lib, i.id)?.name = i.name.clone();
            Ok(())
        })?;
        if let Some(pid) = synced(ctx, &i.path).and_then(|m| m.from_library.get(&i.id).copied()) {
            ctx.library.rename_playlist(pid, &i.name)?;
        }
        Ok(())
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
}

pub struct DeleteDevicePlaylist;

impl Command for DeleteDevicePlaylist {
    const NAME: &'static str = "delete_device_playlist";
    const DESCRIPTION: &'static str = "Deletes a playlist, or a folder and everything in it, from a USB stick (TuneOx or rekordbox export). Tracks stay on the stick.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeleteDevicePlaylistInput;
    type Output = ();

    fn run(ctx: &mut Context, i: Self::Input) -> Result<()> {
        let gone = edit(&i.path, |_, lib| {
            find(lib, i.id)?;
            let mut gone = HashSet::from([i.id]);
            // Children can be listed before parents, so repeat until stable.
            while let Some(p) = lib
                .playlists
                .iter()
                .find(|p| gone.contains(&p.parent_id) && !gone.contains(&p.id))
            {
                gone.insert(p.id);
            }
            lib.playlists.retain(|p| !gone.contains(&p.id));
            Ok(gone)
        })?;
        // The library keeps its playlist; the stick's sync leaves it off.
        if let Some(mut m) = synced(ctx, &i.path) {
            let off: Vec<_> = gone
                .iter()
                .filter_map(|id| m.from_library.get(id).copied())
                .collect();
            if let Some(s) = m.sync.as_mut() {
                // Chosen by the sync itself would bring them back.
                if let Some(ids) = s.playlist_ids.as_mut() {
                    ids.retain(|id| !off.contains(id));
                }
                s.excluded.extend(off);
            }
            stick_manifest::write(Path::new(&i.path), &m)?;
        }
        Ok(())
    }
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
    /// Audio files copied this time.
    pub audio_copied: usize,
    /// Tracks left out because their audio file is missing.
    pub missing: Vec<String>,
}

pub struct AddToDevicePlaylist;

impl Command for AddToDevicePlaylist {
    const NAME: &'static str = "add_to_device_playlist";
    const DESCRIPTION: &'static str = "Adds library tracks to a playlist on a USB stick (TuneOx or rekordbox export), copying their audio and analysis files there if needed.";
    const EFFECT: Effect = Effect::Edit;
    type Input = AddToDevicePlaylistInput;
    type Output = AddToDevicePlaylistOutput;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<Self::Output> {
        let mut added = Vec::new();
        let out = edit(&i.path, |root, lib| {
            if find(lib, i.id)?.is_folder {
                return Err(Error::InvalidInput("can't add tracks to a folder".into()));
            }
            let mut out = AddToDevicePlaylistOutput {
                added: 0,
                audio_copied: 0,
                missing: vec![],
            };
            let mut used: HashSet<String> =
                lib.tracks.iter().map(|t| t.path.to_lowercase()).collect();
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
                // Already on the stick: same place it would be copied to, same size.
                let natural = stick_path(&track, &mut HashSet::new());
                let size = std::fs::metadata(source)?.len();
                if let Some(t) = lib.tracks.iter().find(|t| {
                    t.path == natural
                        && std::fs::metadata(on_stick(root, &t.path)).is_ok_and(|m| m.len() == size)
                }) {
                    ids.push(t.id);
                    added.push(*id);
                    continue;
                }
                let dest = stick_path(&track, &mut used);
                out.audio_copied +=
                    copy_if_changed(source, &on_stick(root, &dest))?.is_some() as usize;
                let cues = ctx.library.cues(*id)?;
                let analysis = ctx
                    .library
                    .analysis_dir(*id)?
                    .and_then(|dir| {
                        copy_analysis(Path::new(&dir), root, &dest, &cues, None, &mut Vec::new())
                            .transpose()
                    })
                    .transpose()?;
                let analysis = match analysis {
                    Some(a) => Some(a),
                    None => own_analysis(ctx, &track, root, &dest, &cues, None, &mut Vec::new())?,
                };
                let stick_id = lib.tracks.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                remove_apple_double(root, &dest);
                if let Some(a) = &analysis {
                    for ext in ["DAT", "EXT", "2EX"] {
                        remove_apple_double(root, &a.replace(".DAT", &format!(".{ext}")));
                    }
                }
                lib.tracks.push(pdb_track(stick_id, &track, dest, analysis));
                ids.push(stick_id);
                added.push(*id);
            }
            out.added = ids.len();
            let p = find(lib, i.id)?;
            let at = i
                .position
                .map_or(p.track_ids.len(), |n| n.min(p.track_ids.len()));
            p.track_ids.splice(at..at, ids);
            Ok(out)
        })?;
        // A playlist this library syncs to the stick gets them too, or the
        // next sync would take them off the stick again.
        if let Some(pid) = synced(ctx, &i.path).and_then(|m| m.from_library.get(&i.id).copied()) {
            let mut tracks = ctx.library.playlist_tracks(pid)?;
            tracks.extend(added);
            ctx.library.set_playlist_tracks(pid, &tracks)?;
        }
        Ok(out)
    }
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

    fn run(ctx: &mut Context, i: Self::Input) -> Result<()> {
        let removed = edit(&i.path, |_, lib| {
            let drop: HashSet<usize> = i.positions.iter().copied().collect();
            let p = find(lib, i.id)?;
            // Each removed entry as (its audio on the stick, which time
            // that track appears in the playlist), to find it in the library's.
            let mut removed = Vec::new();
            for (n, &t) in p
                .track_ids
                .iter()
                .enumerate()
                .filter(|(n, _)| drop.contains(n))
            {
                let nth = p.track_ids[..n].iter().filter(|&&o| o == t).count();
                removed.push((t, nth));
            }
            let p = find(lib, i.id)?;
            p.track_ids = std::mem::take(&mut p.track_ids)
                .into_iter()
                .enumerate()
                .filter(|(n, _)| !drop.contains(n))
                .map(|(_, t)| t)
                .collect();
            let path = |t: u32| {
                lib.tracks
                    .iter()
                    .find(|x| x.id == t)
                    .map(|x| x.path.clone())
            };
            Ok(removed
                .into_iter()
                .filter_map(|(t, nth)| Some((path(t)?, nth)))
                .collect::<Vec<_>>())
        })?;
        let Some(m) = synced(ctx, &i.path) else {
            return Ok(());
        };
        let Some(&pid) = m.from_library.get(&i.id) else {
            return Ok(());
        };
        // ponytail: tracks added on the stick since the last sync aren't in
        // stick.json yet, so removing one before the sync leaves it in the library.
        let mut tracks = ctx.library.playlist_tracks(pid)?;
        let mut at = Vec::new();
        for (path, nth) in removed {
            let source = m.files.get(&path).and_then(|w| w.from.as_ref());
            let Some(id) = source
                .map(|s| ctx.library.track_by_path(&s.path))
                .transpose()?
                .flatten()
            else {
                continue;
            };
            at.extend(
                tracks
                    .iter()
                    .enumerate()
                    .filter(|&(_, &t)| t == id)
                    .nth(nth)
                    .map(|(n, _)| n),
            );
        }
        at.sort_unstable();
        for n in at.into_iter().rev() {
            tracks.remove(n);
        }
        ctx.library.set_playlist_tracks(pid, &tracks)?;
        Ok(())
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
    const DESCRIPTION: &'static str = "Undoes the last playlist edit on a USB stick by putting its previous export.pdb (and exportLibrary.db) back (up to 20 steps). Audio copied to the stick stays.";
    const EFFECT: Effect = Effect::Edit;
    type Input = crate::DeviceInput;
    type Output = UndoDeviceEditOutput;

    fn run(_: &mut Context, i: crate::DeviceInput) -> Result<UndoDeviceEditOutput> {
        let root = PathBuf::from(&i.path);
        let Some((_, last)) = undo_files(&root).pop() else {
            return Ok(UndoDeviceEditOutput { undone: false });
        };
        let file = root.join(REKORDBOX_DIR).join("export.pdb");
        let (now, restored) = (std::fs::read(&file)?, std::fs::read(&last)?);
        write_atomic(&file, &restored)?;
        crate::stick_manifest::note_playlists(&root, &now, &restored);
        let one = last.with_extension("db");
        if one.is_file() {
            let target = root.join(REKORDBOX_DIR).join("exportLibrary.db");
            write_atomic(&target, &std::fs::read(&one)?)?;
            for side in ["-wal", "-shm"] {
                let _ =
                    std::fs::remove_file(target.with_file_name(format!("exportLibrary.db{side}")));
            }
            std::fs::remove_file(one)?;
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
