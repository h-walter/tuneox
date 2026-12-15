//! Bringing a stick's changes home before TuneOx writes to it: play history,
//! songs and playlists put on it from elsewhere (rekordbox, another
//! computer), tag changes made in rekordbox (when a track changed both on
//! the stick and in TuneOx, the newer change wins), tags and artwork the
//! collection's copy lacks, and cue changes made on players (`stick_cues`).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::UNIX_EPOCH;

use schemars::JsonSchema;
use serde::Serialize;
use tuneox_core::{MusicalKey, PlaylistId, PlaylistKind, TrackColor, TrackId};
use tuneox_library::TrackEdit;
use tuneox_pioneer::pdb::{DeviceLibrary, PdbTrack};

use crate::devices::{
    CopyUsbTracks, CopyUsbTracksInput, DeviceInput, ImportUsbTracks, ImportUsbTracksInput,
    on_stick, read_stick,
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
    /// Tracks whose tags came from the stick: changed there more recently
    /// than here, or filling fields empty here.
    pub tags_updated: usize,
    /// Tracks whose audio file had no artwork and now has the stick's.
    pub artwork_added: usize,
    /// Cue and beat grid changes made on the stick: tracks whose cues or
    /// grid the stick's replaced, plus its cues added as memory cues
    /// (`import_usb_cues`).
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
    // Stick tracks matched to the very file TuneOx copied them from.
    let mut copied = HashSet::new();
    let mut new = Vec::new();
    for t in &lib.tracks {
        let same_song = |ctx: &Context| {
            ctx.library.same_song(
                &t.title,
                t.artist.as_deref(),
                (t.duration_secs > 0).then_some(t.duration_secs as f64),
            )
        };
        // A source that moved, or is in another library (a stick another
        // Mac exported), is found as the same song.
        let id = match from(t) {
            Some(source) => match ctx.library.track_by_path(&source.path)? {
                Some(id) => {
                    copied.insert(t.id);
                    Some(id)
                }
                None => same_song(ctx)?,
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

    // Tags and artwork. On a track TuneOx copied here, the tag hash it
    // recorded tells which side changed; anywhere else (a stick rekordbox
    // wrote, another library's export) only fields empty here are filled:
    // export.pdb has no per-track edit time, so a conflict keeps the
    // collection's value.
    let exported = manifest
        .as_ref()
        .map(|m| m.exported_at.parse::<i64>().unwrap_or(i64::MAX / 2) * 1000);
    let pdb_modified = modified(&root.join("PIONEER/rekordbox/export.pdb"));
    for t in &lib.tracks {
        let Some(&id) = library_of.get(&t.id) else {
            continue;
        };
        let Some(track) = ctx.library.track(id)? else {
            continue;
        };
        let stick = stick_manifest::tag_hash(t);
        let was = manifest
            .as_ref()
            .filter(|_| copied.contains(&t.id))
            .and_then(|m| m.tags.get(&t.path).copied());
        if let Some(was) = was {
            // Unchanged on the stick since TuneOx wrote it: whatever is
            // empty here was emptied here.
            if stick == was {
                continue;
            }
            let mac = stick_manifest::tag_hash(&pdb_track(0, &track, String::new(), None));
            let mac_time = ctx.library.updated_at(id)?.unwrap_or(0);
            if let (Some(exported), Some(pdb_time)) = (exported, pdb_modified)
                && pdb_time > exported + SLACK_MS
                && mac != stick
                && (mac == was || pdb_time > mac_time)
            {
                ctx.library.update_tracks(&[id], &stick_tags(t))?;
                home.tags_updated += 1;
                home.artwork_added += bring_artwork(ctx, root, t, id, &track.info.path) as usize;
                continue;
            }
        }
        let edit = empty_here(&track.info, t);
        if edit != TrackEdit::default() {
            ctx.library.update_tracks(&[id], &edit)?;
            home.tags_updated += 1;
        }
        home.artwork_added += bring_artwork(ctx, root, t, id, &track.info.path) as usize;
    }

    // Cues set on a player: what export recorded in cues.json tells which
    // side changed.
    let cues = crate::stick_cues::import(ctx, root)?;
    home.cues_updated = (cues.replaced + cues.added + cues.grids) as usize;
    Ok((home, library_of))
}

/// All of the stick's tags, as an edit.
pub(crate) fn stick_tags(t: &PdbTrack) -> TrackEdit {
    let text = |s: &Option<String>| Some(s.clone().filter(|s| !s.trim().is_empty()));
    TrackEdit {
        title: Some(t.title.clone()).filter(|s| !s.trim().is_empty()),
        artist: text(&t.artist),
        album: text(&t.album),
        genre: text(&t.genre),
        label: text(&t.label),
        remixer: text(&t.remixer),
        // The stick reader doesn't read composers: keep the library's.
        composer: None,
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
    }
}

/// The stick's tags for the fields that are empty here and set there.
fn empty_here(here: &tuneox_core::TrackInfo, t: &PdbTrack) -> TrackEdit {
    let all = stick_tags(t);
    let text = |here: &Option<String>, there: Option<Option<String>>| {
        there.filter(|v| v.is_some() && here.as_deref().is_none_or(|s| s.trim().is_empty()))
    };
    fn fill<T>(empty: bool, there: Option<Option<T>>) -> Option<Option<T>> {
        there.filter(|v| empty && v.is_some())
    }
    TrackEdit {
        artist: text(&here.artist, all.artist),
        album: text(&here.album, all.album),
        genre: text(&here.genre, all.genre),
        label: text(&here.label, all.label),
        remixer: text(&here.remixer, all.remixer),
        comment: text(&here.comment, all.comment),
        year: fill(here.year.is_none(), all.year),
        track_number: fill(here.track_number.is_none(), all.track_number),
        rating: all.rating.filter(|&r| here.rating == 0 && r > 0),
        color: fill(here.color.is_none(), all.color),
        key: fill(here.key.is_none(), all.key),
        ..TrackEdit::default()
    }
}

/// Embeds the stick's artwork in the collection's audio file when that has
/// none: the cover in the stick's copy of the audio, else rekordbox's
/// 240 px one. Undo takes it out again. False when nothing was added;
/// a file that can't be tagged is reported and skipped.
fn bring_artwork(ctx: &Context, root: &Path, t: &PdbTrack, id: TrackId, path: &str) -> bool {
    use crate::file_tags::{Field, read, write};
    let Some(art) = &t.artwork_path else {
        return false;
    };
    let here = Path::new(path);
    if !matches!(read(here, &[Field::Artwork]), Ok(v) if v[&Field::Artwork].is_none()) {
        return false;
    }
    let small = on_stick(root, art);
    let large = small.with_file_name(format!(
        "{}_m.{}",
        small.file_stem().unwrap_or_default().to_string_lossy(),
        small.extension().unwrap_or_default().to_string_lossy()
    ));
    let Some(data) = tuneox_audio::embedded_artwork(&on_stick(root, &t.path))
        .map(|(_, d)| d)
        .or_else(|| std::fs::read(&large).ok())
        .or_else(|| std::fs::read(&small).ok())
    else {
        return false;
    };
    let result = (|| -> Result<()> {
        let kind = crate::file_tags::image_kind(&data)?;
        let kept = crate::artwork::keep_image(ctx, &data, &kind)?;
        let after: crate::file_tags::Values =
            [(Field::Artwork, Some(format!("file:{kept}")))].into();
        let before = write(here, &after)?;
        ctx.library.note_file_write(
            id,
            path,
            &serde_json::to_string(&before).expect("values serialize"),
            &serde_json::to_string(&after).expect("values serialize"),
        )?;
        Ok(())
    })();
    if let Err(e) = &result {
        eprintln!("couldn't add the stick's artwork to {path}: {e}");
    }
    result.is_ok()
}

fn modified(path: &Path) -> Option<i64> {
    let time = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(time.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64)
}

pub struct ImportUsbChanges;

impl Command for ImportUsbChanges {
    const NAME: &'static str = "import_usb_changes";
    const DESCRIPTION: &'static str = "Brings a USB stick's changes into the library: play history; songs that aren't in the collection (copied to this Mac; the stick's playlists aren't copied); tag changes made in rekordbox, where the newer of the stick's and the library's change wins; tags and artwork (embedded in the audio file) the collection's copy lacks; and cue changes made on players, as import_usb_cues does. The stick isn't changed. The app runs this when a stick is plugged in, and every export runs it first.";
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

#[cfg(test)]
mod fill_tests {
    use super::*;
    use crate::add_files::tests::write_tagged_mp3;
    use crate::file_tags::{Field, read};
    use crate::run_json;
    use serde_json::{Value, json};
    use tuneox_pioneer::pdb_write;

    fn run(ctx: &mut Context, name: &str, input: Value) -> Value {
        run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    /// PNG header bytes for a `w`×`h` image: enough to embed it.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        data.extend(w.to_be_bytes());
        data.extend(h.to_be_bytes());
        data.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
        data.extend(b"\0\0\0\0IEND\xaeB`\x82");
        data
    }

    #[test]
    fn a_rekordbox_stick_fills_in_what_the_collection_lacks_and_undo_takes_it_back() {
        let tmp = tempfile::tempdir().unwrap();
        let song = tmp.path().join("one.mp3");
        write_tagged_mp3(&song, "First", "Someone");
        let library = tmp.path().join("lib/library.db");
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        let mut ctx = Context::new(
            tuneox_library::Library::open(&library).unwrap(),
            Some(library),
        );
        ctx.music_folder = None;
        let id: TrackId = serde_json::from_value(
            run(&mut ctx, "add_files", json!({ "paths": [song] }))["added"][0].clone(),
        )
        .unwrap();
        let genre = TrackEdit {
            genre: Some(Some("House".into())),
            ..Default::default()
        };
        ctx.library.update_tracks(&[id], &genre).unwrap();

        // A stick rekordbox wrote (no stick.json): the same song with an
        // album, a year, another genre and a cover.
        let stick = tmp.path().join("STICK");
        std::fs::create_dir_all(stick.join("PIONEER/rekordbox")).unwrap();
        std::fs::create_dir_all(stick.join("PIONEER/Artwork/00001")).unwrap();
        std::fs::write(stick.join("PIONEER/Artwork/00001/a1_m.jpg"), png(240, 240)).unwrap();
        let lib = DeviceLibrary {
            tracks: vec![PdbTrack {
                id: 1,
                title: "FIRST".into(),
                artist: Some("Someone".into()),
                album: Some("The LP".into()),
                genre: Some("Techno".into()),
                year: 2024,
                path: "/Contents/Someone/one.mp3".into(),
                artwork_path: Some("/PIONEER/Artwork/00001/a1.jpg".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        std::fs::write(
            stick.join("PIONEER/rekordbox/export.pdb"),
            pdb_write::write_export(&lib),
        )
        .unwrap();

        let input = json!({ "path": stick });
        let home = run(&mut ctx, "import_usb_changes", input.clone());
        assert_eq!(
            (
                &home["tracks_added"],
                &home["tags_updated"],
                &home["artwork_added"]
            ),
            (&json!(0), &json!(1), &json!(1))
        );
        let info = ctx.library.track(id).unwrap().unwrap().info;
        assert_eq!(
            (info.title.as_str(), info.album.as_deref(), info.year),
            ("First", Some("The LP"), Some(2024)),
            "empty fields filled"
        );
        assert_eq!(
            info.genre.as_deref(),
            Some("House"),
            "a conflict keeps ours"
        );
        let cover = || read(&song, &[Field::Artwork]).unwrap()[&Field::Artwork].clone();
        assert!(cover().unwrap().starts_with("data:image/png"));

        let again = run(&mut ctx, "import_usb_changes", input);
        assert_eq!(
            (&again["tags_updated"], &again["artwork_added"]),
            (&json!(0), &json!(0))
        );

        // The second import changed nothing; undo takes back the first:
        // the album and the cover go again.
        run(&mut ctx, "undo", json!({}));
        assert_eq!(ctx.library.track(id).unwrap().unwrap().info.album, None);
        assert_eq!(cover(), None);
    }
}
