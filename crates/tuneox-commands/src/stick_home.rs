//! Bringing a stick's changes home before TuneOx writes to it: play history,
//! songs and playlists put on it from elsewhere (rekordbox, another
//! computer), tag changes made in rekordbox (when a track changed both on
//! the stick and in TuneOx, the newer change wins) and cue changes made on
//! players (`stick_cues`).

use std::collections::HashMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use schemars::JsonSchema;
use serde::Serialize;
use tuneox_core::{MusicalKey, PlaylistId, PlaylistKind, TrackColor, TrackId};
use tuneox_library::TrackEdit;
use tuneox_pioneer::pdb::{DeviceLibrary, PdbTrack};

use crate::devices::{
    CopyUsbTracks, CopyUsbTracksInput, DeviceInput, ImportUsbTracks, ImportUsbTracksInput,
    read_stick,
};
use crate::export_usb::pdb_track;
use crate::{Command, Context, Effect, Result, stick_manifest};

/// What came home from a stick.
#[derive(Debug, Default, Clone, Serialize, JsonSchema)]
pub struct Home {
    /// New plays from the players' history.
    pub history_plays: u32,
    /// Songs that weren't in the collection, now copied to this Mac.
    pub tracks_added: usize,
    /// Tracks whose tags changed on the stick, more recently than here.
    pub tags_updated: usize,
    /// Cue changes made on players: tracks whose cues the player's
    /// replaced, plus player cues added as memory cues (`import_usb_cues`).
    pub cues_updated: usize,
    /// Collection tracks whose analysis files were only on this stick, now
    /// copied to this Mac.
    pub analysis_kept: usize,
}

/// Copies the analysis files of collection tracks that only have them on
/// this stick (tracks brought in from a stick, whose audio is now on the
/// Mac) next to the library, so waveforms, grids and cues stay when the
/// stick is unplugged and exports to other sticks have them.
pub(crate) fn keep_analysis(ctx: &mut Context, root: &Path) -> Result<usize> {
    let mut kept = 0;
    for (track, dir) in ctx.library.analysis_under(&root.display().to_string())? {
        kept += keep_analysis_of(ctx, track, Path::new(&dir))? as usize;
    }
    Ok(kept)
}

/// Copies one track's analysis files from `dir` to `analysis/<track>` next
/// to the library and points the track there. False when there's no
/// library folder (an in-memory library) or no `.DAT` to copy.
pub(crate) fn keep_analysis_of(ctx: &Context, track: TrackId, dir: &Path) -> Result<bool> {
    let Some(home) = ctx.library_path.as_ref().and_then(|p| p.parent()) else {
        return Ok(false);
    };
    if !dir.join("ANLZ0000.DAT").is_file() {
        return Ok(false);
    }
    let to = home.join("analysis").join(track.to_string());
    std::fs::create_dir_all(&to)?;
    for ext in ["DAT", "EXT", "2EX"] {
        let from = dir.join(format!("ANLZ0000.{ext}"));
        if from.is_file() {
            crate::add_files::copy_atomic(&from, &to.join(format!("ANLZ0000.{ext}")))?;
        }
    }
    ctx.library
        .set_analysis_dir(track, &to.display().to_string())?;
    Ok(true)
}

/// The stick's library counts as rewritten since the export when it was
/// modified this long after it.
const SLACK_MS: i64 = 10_000;

/// `lib` is the stick's library, from `read_stick`.
pub(crate) fn bring_home(ctx: &mut Context, root: &Path, lib: &DeviceLibrary) -> Result<Home> {
    bring_home_mapped(ctx, root, lib, false).map(|(home, _)| home)
}

/// [`bring_home`], also returning each stick track's collection track.
/// `everything` also brings in songs TuneOx put on the stick from tracks
/// no longer in the collection (removed here, or from another library).
fn bring_home_mapped(
    ctx: &mut Context,
    root: &Path,
    lib: &DeviceLibrary,
    everything: bool,
) -> Result<(Home, HashMap<u32, TrackId>)> {
    let manifest = stick_manifest::read(root);
    let path = root.display().to_string();
    let mut home = Home {
        history_plays: crate::history::import(ctx, root).unwrap_or_else(|e| {
            eprintln!("couldn't bring the history home from {path}: {e}");
            0
        }),
        analysis_kept: keep_analysis(ctx, root).unwrap_or_else(|e| {
            eprintln!("couldn't copy analysis files from {path}: {e}");
            0
        }),
        ..Home::default()
    };

    // Each stick track's library track: the one TuneOx copied it from, or
    // for a track from elsewhere the same song already in the collection.
    let from = |t: &PdbTrack| {
        manifest
            .as_ref()
            .and_then(|m| m.files.get(&t.path))
            .and_then(|w| w.from.as_ref())
    };
    let mut library_of: HashMap<u32, TrackId> = HashMap::new();
    let mut new = Vec::new();
    for t in &lib.tracks {
        let same_song = |ctx: &Context| {
            ctx.library.same_song(
                &t.title,
                t.artist.as_deref(),
                (t.duration_secs > 0).then_some(t.duration_secs as f64),
            )
        };
        let id = match from(t) {
            Some(source) => match ctx.library.track_by_path(&source.path)? {
                None if everything => same_song(ctx)?,
                id => id,
            },
            None => same_song(ctx)?,
        };
        match id {
            Some(id) => {
                library_of.insert(t.id, id);
            }
            // Copied by TuneOx from a track since removed: not brought back.
            None if from(t).is_some() && !everything => {}
            None => new.push(t.id),
        }
    }
    if !new.is_empty() {
        let on_stick = ImportUsbTracks::run(
            ctx,
            ImportUsbTracksInput {
                path: path.clone(),
                track_ids: new.clone(),
            },
        )?
        .track_ids;
        let copies = CopyUsbTracks::run(
            ctx,
            CopyUsbTracksInput {
                path: path.clone(),
                track_ids: on_stick,
                folder: None,
            },
        )?
        .track_ids;
        library_of.extend(new.iter().copied().zip(copies));
        home.tracks_added = new.len();
    }

    // Tag changes, only on tracks TuneOx wrote: it knows what it wrote, so
    // it can tell which side changed.
    let Some(manifest) = &manifest else {
        return Ok((home, library_of));
    };
    let exported = manifest.exported_at.parse::<i64>().unwrap_or(i64::MAX / 2) * 1000;
    let pdb_modified = modified(&root.join("PIONEER/rekordbox/export.pdb"));
    for t in &lib.tracks {
        let Some(&id) = library_of.get(&t.id) else {
            continue;
        };
        if from(t).is_none() {
            continue;
        }
        let mac_time = ctx.library.updated_at(id)?.unwrap_or(0);

        // Tags: the stick's library was rewritten after the export, and this
        // track's tags differ from what was written.
        if let (Some(&was), Some(pdb_time)) = (manifest.tags.get(&t.path), pdb_modified)
            && pdb_time > exported + SLACK_MS
            && let stick = stick_manifest::tag_hash(t)
            && stick != was
            && let Some(track) = ctx.library.track(id)?
            && let mac = stick_manifest::tag_hash(&pdb_track(0, &track, String::new(), None))
            && mac != stick
            && (mac == was || pdb_time > mac_time)
        {
            let text = |s: &Option<String>| Some(s.clone().filter(|s| !s.trim().is_empty()));
            ctx.library.update_tracks(
                &[id],
                &TrackEdit {
                    title: Some(t.title.clone()).filter(|s| !s.trim().is_empty()),
                    artist: text(&t.artist),
                    album: text(&t.album),
                    genre: text(&t.genre),
                    label: text(&t.label),
                    remixer: text(&t.remixer),
                    comment: text(&t.comment),
                    year: Some((t.year > 0).then_some(t.year)),
                    track_number: Some((t.track_number > 0).then_some(t.track_number)),
                    rating: Some(t.rating.min(5)),
                    color: Some(
                        (1..=8)
                            .contains(&t.color)
                            .then(|| TrackColor::ALL[t.color as usize - 1]),
                    ),
                    key: Some(t.key.as_deref().and_then(MusicalKey::parse)),
                    bpm: None,
                },
            )?;
            home.tags_updated += 1;
        }
    }

    // Cues set on a player: what export recorded in cues.json tells which
    // side changed.
    let cues = crate::stick_cues::import(ctx, root)?;
    home.cues_updated = (cues.replaced + cues.added) as usize;
    Ok((home, library_of))
}

fn modified(path: &Path) -> Option<i64> {
    let time = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(time.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64)
}

pub struct ImportUsbChanges;

impl Command for ImportUsbChanges {
    const NAME: &'static str = "import_usb_changes";
    const DESCRIPTION: &'static str = "Brings a USB stick's changes into the library: play history; songs that aren't in the collection (copied to this Mac; the stick's playlists aren't copied); tag changes made in rekordbox, where the newer of the stick's and the library's change wins; and cue changes made on players, as import_usb_cues does. The stick isn't changed. The app runs this when a stick is plugged in, and every export runs it first.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeviceInput;
    type Output = Home;

    fn run(ctx: &mut Context, input: DeviceInput) -> Result<Home> {
        let root = Path::new(&input.path);
        bring_home(ctx, root, &read_stick(root)?)
    }
}

pub struct ImportUsbLibrary;

#[derive(Debug, Serialize, JsonSchema)]
pub struct ImportUsbLibraryOutput {
    /// What import_usb_changes brings home (songs, plays, tags, cues).
    pub home: Home,
    /// The top-level folder holding the stick's playlists, named after the stick.
    pub folder_id: PlaylistId,
    pub playlists: usize,
    pub folders: usize,
    /// Playlist entries whose song couldn't be brought into the collection.
    pub skipped_entries: usize,
}

impl Command for ImportUsbLibrary {
    const NAME: &'static str = "import_usb_library";
    const DESCRIPTION: &'static str = "Imports a USB stick's whole library (Device Library and OneLibrary) into the collection: everything import_usb_changes brings home (songs not in the collection copied to this Mac, including ones TuneOx exported from tracks since removed or from another library with their grids and cues, plays, tag and cue edits), plus the stick's playlists and folders (their songs come back from the trash if they're there), rebuilt inside a top-level folder named after the stick. Importing the same stick again replaces that folder. The stick isn't changed.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeviceInput;
    type Output = ImportUsbLibraryOutput;

    fn run(ctx: &mut Context, input: DeviceInput) -> Result<ImportUsbLibraryOutput> {
        let root = Path::new(&input.path);
        let lib = read_stick(root)?;
        let (home, library_of) = bring_home_mapped(ctx, root, &lib, true)?;
        // Songs in the stick's playlists come back from the trash.
        let mut ids: Vec<_> = library_of.values().copied().collect();
        ids.sort();
        ids.dedup();
        ctx.library.restore_tracks(&ids)?;
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "USB".into());
        // ponytail: replaces a top-level folder with the stick's name, even one made by hand.
        for p in ctx.library.playlists()? {
            if p.parent_id.is_none() && p.kind == PlaylistKind::Folder && p.name == name {
                ctx.library.delete_playlist(p.id)?;
            }
        }
        let folder_id = ctx
            .library
            .create_playlist(None, &name, PlaylistKind::Folder)?;
        let mut out = ImportUsbLibraryOutput {
            home,
            folder_id,
            playlists: 0,
            folders: 0,
            skipped_entries: 0,
        };
        let mut lists: Vec<_> = lib.playlists.iter().collect();
        lists.sort_by_key(|p| p.sort_order);
        let mut todo = vec![(0u32, folder_id)];
        while let Some((stick_parent, parent)) = todo.pop() {
            for p in lists.iter().filter(|p| p.parent_id == stick_parent) {
                let kind = if p.is_folder {
                    PlaylistKind::Folder
                } else {
                    PlaylistKind::Playlist
                };
                let id = ctx.library.create_playlist(Some(parent), &p.name, kind)?;
                if p.is_folder {
                    out.folders += 1;
                    todo.push((p.id, id));
                } else {
                    let tracks: Vec<_> = p
                        .track_ids
                        .iter()
                        .filter_map(|t| library_of.get(t).copied())
                        .collect();
                    out.skipped_entries += p.track_ids.len() - tracks.len();
                    ctx.library.set_playlist_tracks(id, &tracks)?;
                    out.playlists += 1;
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cues as players see them: slot and times to the millisecond.
    fn cue_key(cues: &[tuneox_core::Cue]) -> Vec<(Option<u8>, i64, Option<i64>)> {
        let mut key: Vec<_> = cues
            .iter()
            .map(|c| (c.hot_cue, c.start_us / 1000, c.end_us.map(|e| e / 1000)))
            .collect();
        key.sort();
        key
    }
    use crate::devices::cues_at;
    use crate::export_usb::on_stick;
    use crate::export_usb::tests::setup;
    use crate::export_usb::{ExportUsb, ExportUsbInput, analysis_dir};
    use tuneox_pioneer::{pdb, pdb_write};

    /// A `.EXT` analysis file holding one hot cue (A) at `ms`.
    fn ext_with_cue(ms: u32) -> Vec<u8> {
        let mut entry = b"PCP2".to_vec();
        entry.extend(16u32.to_be_bytes());
        entry.extend(0u32.to_be_bytes());
        entry.extend(1u32.to_be_bytes()); // hot cue A
        entry.extend([1, 0, 0, 0]); // a cue point, not a loop
        entry.extend(ms.to_be_bytes());
        entry.extend(u32::MAX.to_be_bytes());
        entry.extend([0; 12]);
        entry.extend(2u32.to_be_bytes()); // comment: just the terminator
        entry.extend([0; 2 + 4]);
        let len = entry.len() as u32;
        entry[8..12].copy_from_slice(&len.to_be_bytes());
        let mut section = b"PCO2".to_vec();
        section.extend(20u32.to_be_bytes());
        section.extend((20 + entry.len() as u32).to_be_bytes());
        section.extend(1u32.to_be_bytes()); // hot cues
        section.extend(1u16.to_be_bytes());
        section.extend([0; 2]);
        section.extend(entry);
        let mut file = b"PMAI".to_vec();
        file.extend(28u32.to_be_bytes());
        file.extend((28 + section.len() as u32).to_be_bytes());
        file.extend([0; 16]);
        file.extend(section);
        file
    }

    #[test]
    fn analysis_only_on_a_stick_is_copied_to_the_mac() {
        let tmp = tempfile::tempdir().unwrap();
        let stick = tmp.path().join("WALTER");
        let dir = stick.join("PIONEER/USBANLZ/P001/0000ABCD");
        std::fs::create_dir_all(&dir).unwrap();
        for ext in ["DAT", "EXT"] {
            std::fs::write(dir.join(format!("ANLZ0000.{ext}")), ext).unwrap();
        }
        let lib_path = tmp.path().join("lib/library.db");
        std::fs::create_dir_all(lib_path.parent().unwrap()).unwrap();
        let mut ctx = Context::new(
            tuneox_library::Library::open(&lib_path).unwrap(),
            Some(lib_path.clone()),
        );
        let import = ctx.library.import("files", "local").unwrap();
        let info = tuneox_core::TrackInfo {
            path: tmp.path().join("song.wav").display().to_string(),
            title: "Song".into(),
            ..Default::default()
        };
        let id = import
            .upsert_track("1", &info, Some(dir.to_str().unwrap()))
            .unwrap()
            .id;
        import.commit().unwrap();

        assert_eq!(keep_analysis(&mut ctx, &stick).unwrap(), 1);
        let kept = lib_path
            .parent()
            .unwrap()
            .join("analysis")
            .join(id.to_string());
        assert_eq!(
            ctx.library.analysis_dir(id).unwrap().as_deref(),
            Some(kept.to_str().unwrap())
        );
        assert_eq!(std::fs::read(kept.join("ANLZ0000.EXT")).unwrap(), b"EXT");
        assert_eq!(
            keep_analysis(&mut ctx, &stick).unwrap(),
            0,
            "once is enough"
        );
    }

    #[test]
    fn changes_made_elsewhere_come_home_and_stay_on_the_stick() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let mut ctx = setup(&music);
        ctx.music_folder = Some(tmp.path().join("TuneOx"));
        let id = |ctx: &Context, name: &str| {
            let all = ctx.library.playlists().unwrap();
            all.into_iter().find(|p| p.name == name).map(|p| p.id)
        };
        let gigs = id(&ctx, "Gigs").unwrap();
        let export = |ctx: &mut Context| {
            ExportUsb::run(
                ctx,
                ExportUsbInput {
                    path: stick.display().to_string(),
                    playlist_ids: Some(vec![gigs]),
                    all_tracks: false,
                    replace_existing: false,
                    newer_players: Some(false),
                    dry_run: false,
                },
            )
            .unwrap()
        };
        export(&mut ctx);

        // Elsewhere (rekordbox, a player): A is retitled and gets a hot cue,
        // a new song goes into Friday and into a new playlist.
        let pdb_file = stick.join("PIONEER/rekordbox/export.pdb");
        let mut lib = pdb::read(&pdb_file).unwrap();
        let a = lib.tracks.iter_mut().find(|t| t.title == "A").unwrap();
        a.title = "A (Extended Mix)".into();
        (a.rating, a.color, a.key) = (4, 2, Some("11B".into()));
        let dat = a.analysis_path.clone().unwrap();
        let mut n = lib.tracks[0].clone();
        n.id = 99;
        n.title = "New".into();
        n.artist = Some("Someone".into());
        n.path = "/Contents/new/n.mp3".into();
        n.analysis_path = None;
        std::fs::create_dir_all(stick.join("Contents/new")).unwrap();
        std::fs::write(stick.join("Contents/new/n.mp3"), "nnnnn").unwrap();
        lib.tracks.push(n);
        let friday = lib
            .playlists
            .iter_mut()
            .find(|p| p.name == "Friday")
            .unwrap();
        friday.track_ids.push(99);
        lib.playlists.push(pdb::PdbPlaylist {
            id: 50,
            parent_id: 0,
            sort_order: 9,
            name: "From rekordbox".into(),
            is_folder: false,
            track_ids: vec![99],
        });
        std::fs::write(&pdb_file, pdb_write::write_export(&lib)).unwrap();
        std::fs::write(
            on_stick(&stick, &dat.replace(".DAT", ".EXT")),
            ext_with_cue(1500),
        )
        .unwrap();
        // ...after the export, which was a while ago.
        let mut m = stick_manifest::read(&stick).unwrap();
        m.exported_at = (m.exported_at.parse::<i64>().unwrap() - 100).to_string();
        stick_manifest::write(&stick, &m).unwrap();
        // Meanwhile B was retitled here; the stick still has the old title.
        let b = ctx
            .library
            .track_by_path(&music.join("b:c.mp3").display().to_string());
        let b = b.unwrap().unwrap();
        let retitle = TrackEdit {
            title: Some("B (here)".into()),
            ..Default::default()
        };
        ctx.library.update_tracks(&[b], &retitle).unwrap();

        let home = ImportUsbChanges::run(
            &mut ctx,
            DeviceInput {
                path: stick.display().to_string(),
            },
        )
        .unwrap();
        assert_eq!(
            (home.tracks_added, home.tags_updated, home.cues_updated),
            (1, 1, 1)
        );
        let a_id = ctx
            .library
            .track_by_path(&music.join("a.mp3").display().to_string())
            .unwrap()
            .unwrap();
        let a = ctx.library.track(a_id).unwrap().unwrap();
        assert_eq!(
            a.info.title, "A (Extended Mix)",
            "changed only on the stick"
        );
        assert_eq!(
            (a.info.rating, a.info.color, a.info.key),
            (4, Some(TrackColor::ALL[1]), MusicalKey::parse("11B"))
        );
        assert_eq!(
            ctx.library.track(b).unwrap().unwrap().info.title,
            "B (here)",
            "changed only here"
        );
        assert_eq!(
            cue_key(&ctx.library.cues(a_id).unwrap()),
            [(Some(0), 1500, None)]
        );
        let new = ctx
            .library
            .same_song("New", Some("Someone"), None)
            .unwrap()
            .unwrap();
        let copy = ctx.library.track(new).unwrap().unwrap().info.path;
        assert!(
            copy.starts_with(
                &tmp.path()
                    .join("TuneOx/Imported from STICK")
                    .display()
                    .to_string()
            )
        );
        // Only the tracks come home: the stick's playlists stay the stick's.
        let names: Vec<_> = ctx
            .library
            .playlists()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert!(!names.contains(&"From rekordbox".to_string()), "{names:?}");
        assert!(
            !ctx.library
                .playlist_tracks(id(&ctx, "Friday").unwrap())
                .unwrap()
                .contains(&new)
        );

        // Bringing it home again changes nothing.
        let again = ImportUsbChanges::run(
            &mut ctx,
            DeviceInput {
                path: stick.display().to_string(),
            },
        )
        .unwrap();
        assert_eq!(
            (again.tracks_added, again.tags_updated, again.cues_updated),
            (0, 0, 0)
        );

        // The next export keeps the edits. It rewrites TuneOx's playlists
        // from the library and keeps the stick's own, with their songs.
        let out = export(&mut ctx);
        assert_eq!((out.home.tracks_added, out.kept_playlists), (0, 1));
        let lib = pdb::read(&pdb_file).unwrap();
        let titles: Vec<&str> = lib.tracks.iter().map(|t| t.title.as_str()).collect();
        for t in ["A (Extended Mix)", "B (here)", "New"] {
            assert!(titles.contains(&t), "{t} in {titles:?}");
        }
        let list = |name: &str| lib.playlists.iter().find(|p| p.name == name).unwrap();
        let new_id = lib.tracks.iter().find(|t| t.title == "New").unwrap().id;
        assert_eq!(list("From rekordbox").track_ids, [new_id]);
        assert!(!list("Friday").track_ids.contains(&new_id));
        assert!(stick.join("Contents/new/n.mp3").is_file());
        // And again: still kept, once.
        assert_eq!(export(&mut ctx).kept_playlists, 1);
        let lib = pdb::read(&pdb_file).unwrap();
        assert_eq!(
            lib.playlists
                .iter()
                .filter(|p| p.name == "From rekordbox")
                .count(),
            1
        );
        let a = lib
            .tracks
            .iter()
            .find(|t| t.title.starts_with('A'))
            .unwrap();
        let dat = on_stick(&stick, a.analysis_path.as_deref().unwrap());
        assert_eq!(
            cue_key(&cues_at(&dat)),
            [(Some(0), 1500, None)],
            "the player's cue stays"
        );
        assert!(dat.starts_with(stick.join(&analysis_dir(&a.path)[1..])));
    }
}

#[cfg(test)]
mod import_library_tests {
    use super::*;
    use crate::export_usb::tests::setup;
    use crate::export_usb::{ExportUsb, ExportUsbInput};
    use tuneox_pioneer::{pdb, pdb_write};

    #[test]
    fn a_sticks_playlists_come_into_the_collection() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let mut ctx = setup(&music);
        ctx.music_folder = Some(tmp.path().join("TuneOx"));
        let gigs = ctx
            .library
            .playlists()
            .unwrap()
            .into_iter()
            .find(|p| p.name == "Gigs")
            .unwrap()
            .id;
        ExportUsb::run(
            &mut ctx,
            ExportUsbInput {
                path: stick.display().to_string(),
                playlist_ids: Some(vec![gigs]),
                all_tracks: false,
                replace_existing: false,
                newer_players: Some(false),
                dry_run: false,
            },
        )
        .unwrap();
        // A song and a playlist added to the stick elsewhere.
        let pdb_file = stick.join("PIONEER/rekordbox/export.pdb");
        let mut lib = pdb::read(&pdb_file).unwrap();
        let mut n = lib.tracks[0].clone();
        (n.id, n.title, n.path, n.analysis_path) =
            (99, "New".into(), "/Contents/new/n.mp3".into(), None);
        n.artist = Some("Someone".into());
        std::fs::create_dir_all(stick.join("Contents/new")).unwrap();
        std::fs::write(stick.join("Contents/new/n.mp3"), "nnnnn").unwrap();
        let first = lib.tracks[0].id;
        lib.tracks.push(n);
        lib.playlists.push(pdb::PdbPlaylist {
            id: 50,
            parent_id: 0,
            sort_order: 9,
            name: "From rekordbox".into(),
            is_folder: false,
            track_ids: vec![99, first],
        });
        std::fs::write(&pdb_file, pdb_write::write_export(&lib)).unwrap();

        let input = || DeviceInput {
            path: stick.display().to_string(),
        };
        let out = ImportUsbLibrary::run(&mut ctx, input()).unwrap();
        assert_eq!(out.home.tracks_added, 1, "the new song is copied in");
        assert_eq!(out.skipped_entries, 0);
        let all = ctx.library.playlists().unwrap();
        let under = |parent: PlaylistId| -> Vec<(String, PlaylistKind)> {
            all.iter()
                .filter(|p| p.parent_id == Some(parent))
                .map(|p| (p.name.clone(), p.kind))
                .collect()
        };
        assert_eq!(
            all.iter().find(|p| p.id == out.folder_id).unwrap().name,
            "STICK"
        );
        let top = under(out.folder_id);
        assert_eq!(
            top.last().unwrap(),
            &("From rekordbox".to_string(), PlaylistKind::Playlist)
        );
        assert!(
            top.contains(&("Gigs".to_string(), PlaylistKind::Folder)),
            "{top:?}"
        );
        // Each stick playlist has as many songs inside the imported folder.
        let mut inside = vec![out.folder_id];
        for p in &all {
            if p.parent_id.is_some_and(|q| inside.contains(&q)) {
                inside.push(p.id);
            }
        }
        for p in lib.playlists.iter().filter(|p| !p.is_folder) {
            let made = all
                .iter()
                .find(|m| m.name == p.name && inside.contains(&m.id))
                .unwrap();
            assert_eq!(made.track_count as usize, p.track_ids.len(), "{}", p.name);
        }
        let rb = all.iter().find(|p| p.name == "From rekordbox").unwrap().id;
        let titles: Vec<_> = ctx
            .library
            .playlist_tracks(rb)
            .unwrap()
            .iter()
            .map(|&t| ctx.library.track(t).unwrap().unwrap().info.title)
            .collect();
        assert_eq!(titles[0], "New");

        // Again: the folder is replaced, not doubled, and nothing new is copied.
        let again = ImportUsbLibrary::run(&mut ctx, input()).unwrap();
        assert_eq!(again.home.tracks_added, 0);
        let folders = ctx
            .library
            .playlists()
            .unwrap()
            .into_iter()
            .filter(|p| p.name == "STICK")
            .count();
        assert_eq!(folders, 1);
        assert_eq!(
            (again.playlists, again.folders),
            (out.playlists, out.folders)
        );
    }
}
