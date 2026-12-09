//! Bringing a stick's changes home before TuneOx writes to it: play history,
//! songs and playlists put on it from elsewhere (rekordbox, another
//! computer), and tag and cue changes made on a player or in rekordbox. When
//! a track changed both on the stick and in TuneOx, the newer change wins.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::UNIX_EPOCH;

use schemars::JsonSchema;
use serde::Serialize;
use tuneox_core::{Cue, PlaylistId, PlaylistKind, TrackId};
use tuneox_library::TrackEdit;
use tuneox_pioneer::pdb::{DeviceLibrary, PdbTrack};

use crate::devices::{
    CopyUsbTracks, CopyUsbTracksInput, DeviceInput, ImportUsbTracks, ImportUsbTracksInput,
    anlz_cues, read_stick,
};
use crate::export_usb::{library_id, on_stick, pdb_track};
use crate::{Command, Context, Effect, Result, stick_manifest};

/// What came home from a stick.
#[derive(Debug, Default, Clone, Serialize, JsonSchema)]
pub struct Home {
    /// New plays from the players' history.
    pub history_plays: u32,
    /// Songs that weren't in the collection, now copied to this Mac.
    pub tracks_added: usize,
    /// Playlists and folders from the stick made or updated in the library.
    pub playlists: usize,
    /// Tracks whose tags changed on the stick, more recently than here.
    pub tags_updated: usize,
    /// Tracks whose cues changed on the stick, more recently than here.
    pub cues_updated: usize,
}

/// A stick file written by TuneOx counts as changed since when it's a
/// different size or was modified this long after the export.
const SLACK_MS: i64 = 10_000;

/// `lib` is the stick's library, from `read_stick`.
pub(crate) fn bring_home(ctx: &mut Context, root: &Path, lib: &DeviceLibrary) -> Result<Home> {
    let manifest = stick_manifest::read(root);
    let path = root.display().to_string();
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut home = Home {
        history_plays: crate::history::import(ctx, root).unwrap_or_else(|e| {
            eprintln!("couldn't bring the history home from {path}: {e}");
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
        let id = match from(t) {
            Some(source) => ctx.library.track_by_path(&source.path)?,
            None => ctx.library.same_song(
                &t.title,
                t.artist.as_deref(),
                (t.duration_secs > 0).then_some(t.duration_secs as f64),
            )?,
        };
        match id {
            Some(id) => {
                library_of.insert(t.id, id);
            }
            // Copied by TuneOx from a track since removed: not brought back.
            None if from(t).is_some() => {}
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

    // Playlists from elsewhere go into the folder a synced stick follows, so
    // the next sync keeps them on the stick; otherwise into a folder named
    // after the stick.
    let all = ctx.library.playlists()?;
    let selection = manifest
        .as_ref()
        .and_then(|m| m.sync.clone())
        .filter(|s| s.library == library_id(ctx));
    let synced_folder = selection
        .as_ref()
        .and_then(|s| s.playlist_ids.as_ref())
        .and_then(|ids| {
            ids.iter().copied().find(|id| {
                all.iter()
                    .any(|p| p.id == *id && p.kind == PlaylistKind::Folder)
            })
        });
    let mut made: Vec<Made> = all
        .iter()
        .map(|p| (p.parent_id, p.name.clone(), p.kind, p.id))
        .collect();
    let mut target = None;
    let mut target_folder = |ctx: &mut Context, made: &mut Vec<Made>| -> Result<PlaylistId> {
        if let Some(t) = target {
            return Ok(t);
        }
        let t = match synced_folder {
            Some(f) => f,
            None => find_or_make(ctx, made, None, &name, PlaylistKind::Folder)?,
        };
        target = Some(t);
        Ok(t)
    };

    let written: HashSet<u32> = manifest
        .as_ref()
        .map(|m| m.playlists.keys().copied().collect())
        .unwrap_or_default();
    let new: HashSet<u32> = new.into_iter().collect();
    let mut placed = HashSet::new();
    // Parents before children: (stick folder, where its playlists from
    // elsewhere go; `None` for the target folder).
    let mut stack = vec![(0u32, None::<PlaylistId>)];
    while let Some((parent, into)) = stack.pop() {
        let mut kids: Vec<_> = lib
            .playlists
            .iter()
            .filter(|p| p.parent_id == parent)
            .collect();
        kids.sort_by_key(|p| p.sort_order);
        for p in kids {
            if written.contains(&p.id) {
                // TuneOx's own playlist: songs added to it elsewhere go into
                // the library playlist of the same name.
                let added: Vec<TrackId> = p
                    .track_ids
                    .iter()
                    .filter(|t| new.contains(t))
                    .filter_map(|t| library_of.get(t).copied())
                    .collect();
                if !p.is_folder
                    && !added.is_empty()
                    && let Some(own) = all.iter().find(|l| {
                        l.kind != PlaylistKind::Folder
                            && l.name == p.name
                            && synced_folder.is_none_or(|f| inside(&all, l.id, f))
                    })
                {
                    let mut tracks = ctx.library.playlist_tracks(own.id)?;
                    let have: HashSet<TrackId> = tracks.iter().copied().collect();
                    tracks.extend(added.iter().filter(|t| !have.contains(t)));
                    ctx.library.set_playlist_tracks(own.id, &tracks)?;
                    placed.extend(added);
                }
                stack.push((p.id, None));
                continue;
            }
            let folder = match into {
                Some(f) => f,
                None => target_folder(ctx, &mut made)?,
            };
            let kind = if p.is_folder {
                PlaylistKind::Folder
            } else {
                PlaylistKind::Playlist
            };
            let id = find_or_make(ctx, &mut made, Some(folder), &p.name, kind)?;
            if !p.is_folder {
                let tracks: Vec<TrackId> = p
                    .track_ids
                    .iter()
                    .filter_map(|t| library_of.get(t).copied())
                    .collect();
                ctx.library.set_playlist_tracks(id, &tracks)?;
                placed.extend(tracks);
            }
            home.playlists += 1;
            stack.push((p.id, Some(id)));
        }
    }
    // New songs in no playlist: a synced stick would drop them, so they get
    // a playlist in its folder.
    let loose: Vec<TrackId> = new
        .iter()
        .filter_map(|t| library_of.get(t).copied())
        .filter(|t| !placed.contains(t))
        .collect();
    if selection.is_some() && !loose.is_empty() {
        let folder = target_folder(ctx, &mut made)?;
        let id = find_or_make(
            ctx,
            &mut made,
            Some(folder),
            &format!("Added on {name}"),
            PlaylistKind::Playlist,
        )?;
        let mut tracks = ctx.library.playlist_tracks(id)?;
        tracks.extend(loose);
        ctx.library.set_playlist_tracks(id, &tracks)?;
    }

    // Tag and cue changes, only on tracks TuneOx wrote: it knows what it
    // wrote, so it can tell which side changed.
    let Some(manifest) = &manifest else {
        return Ok(home);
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
                },
            )?;
            home.tags_updated += 1;
        }

        // Cues: an analysis file that's not as TuneOx wrote it, holding cues
        // that are neither the library's nor the ones TuneOx copied there.
        let Some(dat) = t.analysis_path.as_deref() else {
            continue;
        };
        let mut stick_time = None;
        for stored in [dat.to_string(), dat.replace(".DAT", ".EXT")] {
            let Some(time) = modified(&on_stick(root, &stored)) else {
                continue;
            };
            // A file TuneOx didn't write here (a player added an .EXT) is new.
            let changed = manifest.files.get(&stored).is_none_or(|w| {
                std::fs::metadata(on_stick(root, &stored)).is_ok_and(|m| m.len() != w.size)
                    || time > exported + SLACK_MS
            });
            if changed {
                stick_time = stick_time.max(Some(time));
            }
        }
        let Some(stick_time) = stick_time else {
            continue;
        };
        let stick = anlz_cues(&on_stick(root, dat));
        let mac = ctx.library.cues(id)?;
        let copied = ctx
            .library
            .analysis_dir(id)?
            .map(|d| anlz_cues(&Path::new(&d).join("ANLZ0000.DAT")))
            .unwrap_or_default();
        let (s, m, c) = (cue_key(&stick), cue_key(&mac), cue_key(&copied));
        if s == m || s == c || (m != c && mac_time > stick_time) {
            continue;
        }
        ctx.library.set_cues(id, &stick)?;
        home.cues_updated += 1;
    }
    Ok(home)
}

/// A library playlist: parent, name, kind, ID.
type Made = (Option<PlaylistId>, String, PlaylistKind, PlaylistId);

/// The playlist or folder `name` in `parent`, made if there isn't one.
fn find_or_make(
    ctx: &mut Context,
    made: &mut Vec<Made>,
    parent: Option<PlaylistId>,
    name: &str,
    kind: PlaylistKind,
) -> Result<PlaylistId> {
    if let Some(m) = made
        .iter()
        .find(|m| m.0 == parent && m.1 == name && m.2 == kind)
    {
        return Ok(m.3);
    }
    let id = ctx.library.create_playlist(parent, name, kind)?;
    made.push((parent, name.to_string(), kind, id));
    Ok(id)
}

/// Cues as players see them: slot and times to the millisecond.
pub(crate) fn cue_key(cues: &[Cue]) -> Vec<(Option<u8>, i64, Option<i64>)> {
    let mut key: Vec<_> = cues
        .iter()
        .map(|c| (c.hot_cue, c.start_us / 1000, c.end_us.map(|e| e / 1000)))
        .collect();
    key.sort();
    key
}

fn inside(all: &[tuneox_core::Playlist], mut id: PlaylistId, folder: PlaylistId) -> bool {
    while let Some(p) = all.iter().find(|p| p.id == id) {
        if p.id == folder {
            return true;
        }
        match p.parent_id {
            Some(parent) => id = parent,
            None => return false,
        }
    }
    false
}

fn modified(path: &Path) -> Option<i64> {
    let time = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(time.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64)
}

pub struct ImportUsbChanges;

impl Command for ImportUsbChanges {
    const NAME: &'static str = "import_usb_changes";
    const DESCRIPTION: &'static str = "Brings a USB stick's changes into the library: play history; songs that aren't in the collection (copied to this Mac) with the stick's playlists (into the folder a synced stick follows, else a folder named after the stick); and tag and cue changes made on a player or in rekordbox, where the newer of the stick's and the library's change wins. The stick isn't changed. The app runs this when a stick is plugged in, and every export runs it first.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeviceInput;
    type Output = Home;

    fn run(ctx: &mut Context, input: DeviceInput) -> Result<Home> {
        let root = Path::new(&input.path);
        bring_home(ctx, root, &read_stick(root)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                    replace_existing: false,
                    newer_players: Some(false),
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
            (
                home.tracks_added,
                home.playlists,
                home.tags_updated,
                home.cues_updated
            ),
            (1, 1, 1, 1)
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
        // Into the synced folder, so the next sync keeps it on the stick.
        let made = ctx.library.playlists().unwrap();
        let from_rb = made.iter().find(|p| p.name == "From rekordbox").unwrap();
        assert_eq!(from_rb.parent_id, Some(gigs));
        assert!(
            ctx.library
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

        // The next export keeps all of it on the stick.
        let out = export(&mut ctx);
        assert_eq!(out.home.tracks_added, 0);
        let lib = pdb::read(&pdb_file).unwrap();
        let titles: Vec<&str> = lib.tracks.iter().map(|t| t.title.as_str()).collect();
        for t in ["A (Extended Mix)", "B (here)", "New"] {
            assert!(titles.contains(&t), "{t} in {titles:?}");
        }
        assert!(lib.playlists.iter().any(|p| p.name == "From rekordbox"));
        let a = lib
            .tracks
            .iter()
            .find(|t| t.title.starts_with('A'))
            .unwrap();
        let dat = on_stick(&stick, a.analysis_path.as_deref().unwrap());
        assert_eq!(
            cue_key(&anlz_cues(&dat)),
            [(Some(0), 1500, None)],
            "the player's cue stays"
        );
        assert!(dat.starts_with(stick.join(&analysis_dir(&a.path)[1..])));
    }
}
