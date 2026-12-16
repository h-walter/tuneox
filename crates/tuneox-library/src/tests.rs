use tuneox_core::{Beat, BeatGrid, Cue, MusicalKey, PlaylistKind, TrackId, TrackInfo};

use crate::{Library, SearchQuery, TrackEdit};

fn track(path: &str, title: &str, artist: &str, bpm: f64, key: &str) -> TrackInfo {
    TrackInfo {
        path: path.to_string(),
        title: title.to_string(),
        artist: Some(artist.to_string()),
        bpm: Some(bpm),
        key: MusicalKey::parse(key),
        ..TrackInfo::default()
    }
}

fn cue(hot_cue: Option<u8>, start_ms: i64) -> Cue {
    Cue {
        hot_cue,
        start_us: start_ms * 1000,
        end_us: None,
        color: None,
        comment: None,
        active_loop: false,
    }
}

fn seeded() -> Library {
    let mut lib = Library::open_in_memory().unwrap();
    seed(&mut lib);
    lib
}

fn seed(lib: &mut Library) {
    let import = lib.import("rekordbox", "db1").unwrap();
    let a = import
        .upsert_track(
            "10",
            &track("/m/cinema.aiff", "Cinema", "Benny Benassi", 125.0, "Am"),
            Some("/anlz/a"),
        )
        .unwrap();
    let b = import
        .upsert_track(
            "11",
            &track("/m/cheque.aiff", "Cheque", "Don Diablo", 122.0, "Em"),
            None,
        )
        .unwrap();
    let c = import
        .upsert_track(
            "12",
            &track(
                "/m/bulletproof.aiff",
                "Bulletproof",
                "La Roux",
                126.0,
                "C#m",
            ),
            None,
        )
        .unwrap();
    import
        .replace_cues(
            a.id,
            &[(cue(Some(0), 16), Some(1)), (cue(None, 16), Some(0))],
        )
        .unwrap();
    import
        .set_beat_grid(
            a.id,
            &BeatGrid {
                beats: vec![Beat {
                    time_us: 16_000,
                    bar_position: 1,
                    bpm_centi: 12_500,
                }],
            },
        )
        .unwrap();
    let folder = import
        .upsert_playlist("100", None, "Gigs", PlaylistKind::Folder, 0, None)
        .unwrap()
        .written()
        .unwrap();
    let set = import
        .upsert_playlist(
            "101",
            Some(folder.id),
            "10-9-26",
            PlaylistKind::Playlist,
            0,
            None,
        )
        .unwrap()
        .written()
        .unwrap();
    import
        .replace_playlist_tracks(set.id, &[c.id, a.id, b.id])
        .unwrap();
    import.commit().unwrap();
}

#[test]
fn imports_tracks_cues_grids_and_playlists() {
    let lib = seeded();
    let summary = lib.summary().unwrap();
    assert_eq!(
        (
            summary.tracks,
            summary.playlists,
            summary.folders,
            summary.cues,
            summary.beat_grids
        ),
        (3, 1, 1, 2, 1)
    );

    let playlists = lib.playlists().unwrap();
    assert_eq!(playlists[0].name, "Gigs");
    assert_eq!(playlists[1].parent_id, Some(playlists[0].id));
    assert_eq!(playlists[1].track_count, 3);

    let order: Vec<String> = lib
        .playlist_tracks(playlists[1].id)
        .unwrap()
        .into_iter()
        .map(|id| lib.track(id).unwrap().unwrap().info.title)
        .collect();
    assert_eq!(order, ["Bulletproof", "Cinema", "Cheque"]);

    let cinema = lib.search(&query("cinema")).unwrap().remove(0);
    assert_eq!(cinema.info.key, MusicalKey::parse("Am"));
    let cues = lib.cues(cinema.id).unwrap();
    assert_eq!(cues[0].hot_cue, None, "memory cues sort first");
    assert_eq!(cues[1].hot_cue_letter(), Some('A'));
    assert_eq!(
        lib.beat_grid(cinema.id).unwrap().unwrap().constant_bpm(),
        Some(125.0)
    );
    assert_eq!(
        lib.analysis_dir(cinema.id).unwrap().as_deref(),
        Some("/anlz/a")
    );
}

#[test]
fn reimport_updates_instead_of_duplicating() {
    let mut lib = seeded();
    let import = lib.import("rekordbox", "db1").unwrap();
    let updated = import
        .upsert_track(
            "10",
            &track(
                "/m/cinema.aiff",
                "Cinema (Galantis Remix)",
                "Benny Benassi",
                125.0,
                "Am",
            ),
            None,
        )
        .unwrap();
    assert!(!updated.created);
    // Same file under a different source ID merges into the existing track.
    let merged = import
        .upsert_track(
            "99",
            &track("/m/cheque.aiff", "Cheque", "Don Diablo", 122.0, "Em"),
            None,
        )
        .unwrap();
    assert!(!merged.created);
    let reparented = import
        .upsert_playlist("101", None, "10-9-26", PlaylistKind::Playlist, 1, None)
        .unwrap()
        .written()
        .unwrap();
    assert!(!reparented.created);
    import.commit().unwrap();

    assert_eq!(lib.summary().unwrap().tracks, 3);
    let track = lib.track(updated.id).unwrap().unwrap();
    assert_eq!(track.info.title, "Cinema (Galantis Remix)");
    assert_eq!(
        lib.analysis_dir(updated.id).unwrap().as_deref(),
        Some("/anlz/a"),
        "a missing analysis dir keeps the old one"
    );
    assert!(
        lib.playlists()
            .unwrap()
            .iter()
            .all(|p| p.parent_id.is_none())
    );
}

#[test]
fn dropped_import_rolls_back() {
    let mut lib = seeded();
    {
        let import = lib.import("rekordbox", "db1").unwrap();
        import
            .upsert_track(
                "50",
                &track("/m/new.mp3", "New", "Someone", 128.0, "8A"),
                None,
            )
            .unwrap();
    }
    assert_eq!(lib.summary().unwrap().tracks, 3);
}

#[test]
fn searches_by_text_bpm_and_key() {
    let lib = seeded();
    let titles = |q: SearchQuery| -> Vec<String> {
        lib.search(&q)
            .unwrap()
            .into_iter()
            .map(|t| t.info.title)
            .collect()
    };

    assert_eq!(titles(query("ben ben")), ["Cinema"]);
    assert_eq!(titles(query("diab")), ["Cheque"]);
    assert_eq!(
        titles(SearchQuery {
            bpm_min: Some(124.0),
            bpm_max: Some(128.0),
            limit: 10,
            ..SearchQuery::default()
        }),
        ["Cinema", "Bulletproof"]
    );
    assert_eq!(
        titles(SearchQuery {
            // 8A (Am) mixes with 9A (Em), 7A (Dm) and 8B (C).
            compatible_with: MusicalKey::parse("8A"),
            limit: 10,
            ..SearchQuery::default()
        }),
        ["Cinema", "Cheque"]
    );
    assert!(
        titles(query("\"")).len() == 3,
        "empty text means no text filter"
    );
}

fn query(text: &str) -> SearchQuery {
    SearchQuery {
        text: Some(text.to_string()),
        limit: 10,
        ..SearchQuery::default()
    }
}

#[test]
fn migrates_a_version_1_library() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    {
        // A version 1 library: no auto_gain_db column.
        let conn = rusqlite::Connection::open(&path).unwrap();
        let schema = include_str!("schema.sql");
        let tombstone = schema.find("-- Imported playlists deleted").unwrap();
        let tombstone_end = tombstone + schema[tombstone..].find(");").unwrap() + 2;
        let schema = format!("{}{}", &schema[..tombstone], &schema[tombstone_end..]);
        let trash = schema.find("-- Where trashed tracks").unwrap();
        let trash_end = trash + schema[trash..].find(");").unwrap() + 2;
        let schema = format!("{}{}", &schema[..trash], &schema[trash_end..]);
        let analysis = schema.find("-- TuneOx's own analysis").unwrap();
        let analysis_end = analysis + schema[analysis..].find(");").unwrap() + 2;
        let schema = format!("{}{}", &schema[..analysis], &schema[analysis_end..]);
        let history = schema.find("-- Play history").unwrap();
        let history_end = schema.find("CREATE VIRTUAL TABLE").unwrap();
        let schema = format!("{}{}", &schema[..history], &schema[history_end..]);
        let v1 = schema
            .lines()
            // Columns and tables added after version 1.
            .filter(|l| {
                !l.contains("auto_gain_db")
                    && !l.contains("trashed_at")
                    && !l.contains("stale ")
                    && !l.contains("_edited")
                    && !l.contains("active_loop")
                    && !l.contains("analysis_locked")
                    && !l.contains("composer")
                    && !l.contains("rekordbox's icon colours")
                    && !l.contains("djmdHotCueBanklist.ID")
                    && !l.trim_start().starts_with("edited ")
            })
            .collect::<Vec<_>>()
            .join("\n");
        conn.execute_batch(&v1).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn.execute(
            "INSERT INTO track (uuid, path, title, created_at, updated_at)
             VALUES ('u', '/m/old.mp3', 'Old', 0, 0)",
            [],
        )
        .unwrap();
    }
    let mut lib = Library::open(&path).unwrap();
    let old = lib.search(&query("old")).unwrap().remove(0);
    assert_eq!(old.info.auto_gain_db, None);
    let import = lib.import("rekordbox", "db1").unwrap();
    let gained = TrackInfo {
        auto_gain_db: Some(-1.5),
        ..track("/m/new.mp3", "New", "X", 120.0, "C")
    };
    let id = import.upsert_track("1", &gained, None).unwrap().id;
    import.commit().unwrap();
    assert_eq!(
        lib.track(id).unwrap().unwrap().info.auto_gain_db,
        Some(-1.5)
    );
}

#[test]
fn reopens_an_existing_library() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/library.db");
    {
        let mut lib = crate::Library::open(&path).unwrap();
        let import = lib.import("rekordbox", "db1").unwrap();
        import
            .upsert_track("1", &track("/m/a.mp3", "A", "X", 120.0, "C"), None)
            .unwrap();
        import.commit().unwrap();
    }
    let lib = crate::Library::open(&path).unwrap();
    assert_eq!(lib.summary().unwrap().tracks, 1);
}

#[test]
fn pages_through_tracks_and_finds_playlists() {
    let lib = seeded();
    let first = lib.tracks(0, 2).unwrap();
    let rest = lib.tracks(2, 2).unwrap();
    assert_eq!(first.len(), 2);
    assert_eq!(rest.len(), 1);
    assert!(
        first[0].id < first[1].id && first[1].id < rest[0].id,
        "ID order"
    );

    let playlists = lib.playlists().unwrap();
    let set = lib.playlist(playlists[1].id).unwrap().unwrap();
    assert_eq!((set.name.as_str(), set.track_count), ("10-9-26", 3));
    assert!(lib.playlist(9999).unwrap().is_none());
}

/// A library with one track and cues: hot cues A (coloured) and C, memory
/// cues at 1 s and 4 s, and a memory loop 4–6 s.
fn with_cues() -> (crate::Library, i64) {
    let mut lib = crate::Library::open_in_memory().unwrap();
    let import = lib.import("rekordbox", "db1").unwrap();
    let id = import
        .upsert_track("1", &track("/m/a.aiff", "A", "X", 128.0, "Am"), None)
        .unwrap()
        .id;
    let looped = |start_ms: i64, end_ms: i64| Cue {
        end_us: Some(end_ms * 1000),
        ..cue(None, start_ms)
    };
    let coloured = Cue {
        color: Some(22),
        comment: Some("drop".into()),
        ..cue(Some(0), 500)
    };
    import
        .replace_cues(
            id,
            &[
                (coloured, Some(1)),
                (cue(Some(2), 9_000), Some(3)),
                (cue(None, 1_000), Some(0)),
                (cue(None, 4_000), Some(0)),
                (looped(4_000, 6_000), Some(0)),
            ],
        )
        .unwrap();
    import.commit().unwrap();
    (lib, id)
}

type CueSummary = (Option<u8>, i64, Option<i64>);

/// (slot, start ms, end ms) of a track's cues, memory cues first.
fn cue_list(lib: &crate::Library, id: i64) -> Vec<CueSummary> {
    lib.cues(id)
        .unwrap()
        .into_iter()
        .map(|c| (c.hot_cue, c.start_us / 1000, c.end_us.map(|e| e / 1000)))
        .collect()
}

#[test]
fn single_cues_are_added_and_deleted_without_touching_the_rest() {
    let (lib, id) = with_cues();
    let before = lib.track(id).unwrap().unwrap();
    // A hot cue in an empty slot.
    lib.add_cue(id, &cue(Some(1), 3_000)).unwrap();
    // A hot cue replaces its slot's old one.
    lib.add_cue(id, &cue(Some(2), 12_000)).unwrap();
    // A memory loop.
    let memory_loop = Cue {
        end_us: Some(10_000_000),
        ..cue(None, 8_000)
    };
    lib.add_cue(id, &memory_loop).unwrap();
    assert_eq!(
        cue_list(&lib, id),
        [
            (None, 1_000, None),
            (None, 4_000, None),
            (None, 4_000, Some(6_000)),
            (None, 8_000, Some(10_000)),
            (Some(0), 500, None),
            (Some(1), 3_000, None),
            (Some(2), 12_000, None),
        ]
    );
    // The untouched hot cue keeps its colour and comment.
    let a = lib
        .cues(id)
        .unwrap()
        .into_iter()
        .find(|c| c.hot_cue == Some(0))
        .unwrap();
    assert_eq!((a.color, a.comment.as_deref()), (Some(22), Some("drop")));

    assert!(lib.delete_hot_cue(id, 1).unwrap());
    assert!(!lib.delete_hot_cue(id, 1).unwrap(), "already gone");
    // The memory loop at 4 s, not the cue at the same start.
    assert!(
        lib.delete_memory_cue(id, 4_000_000, Some(6_000_000))
            .unwrap()
    );
    // Then the cue at 4 s.
    assert!(lib.delete_memory_cue(id, 4_000_000, None).unwrap());
    assert!(!lib.delete_memory_cue(id, 4_000_000, None).unwrap());
    // Hot cues are never deleted as memory cues.
    assert!(!lib.delete_memory_cue(id, 500_000, None).unwrap());
    assert_eq!(
        cue_list(&lib, id),
        [
            (None, 1_000, None),
            (None, 8_000, Some(10_000)),
            (Some(0), 500, None),
            (Some(2), 12_000, None),
        ]
    );
    // A memory cue whose end doesn't match still goes by its start.
    assert!(lib.delete_memory_cue(id, 8_000_000, None).unwrap());
    // Edits leave the track's metadata alone.
    assert_eq!(lib.track(id).unwrap().unwrap().info, before.info);

    assert!(matches!(
        lib.add_cue(999, &cue(None, 1)),
        Err(crate::Error::NoTrack(999))
    ));
    assert!(matches!(
        lib.delete_hot_cue(999, 0),
        Err(crate::Error::NoTrack(999))
    ));
}

#[test]
fn auto_gain_trims_are_saved_with_the_track() {
    let (lib, id) = with_cues();
    let gain = |lib: &crate::Library| lib.track(id).unwrap().unwrap().info.auto_gain_db;
    assert_eq!(gain(&lib), None);
    assert!(lib.set_auto_gain(id, Some(-2.5)).unwrap());
    assert_eq!(gain(&lib), Some(-2.5));
    assert!(!lib.set_auto_gain(id, Some(-2.5)).unwrap(), "unchanged");
    assert!(lib.set_auto_gain(id, None).unwrap());
    assert_eq!(gain(&lib), None);
    assert!(matches!(
        lib.set_auto_gain(999, Some(1.0)),
        Err(crate::Error::NoTrack(999))
    ));
}

/// A re-import of the track `with_cues` made, carrying rekordbox's cues and gain.
fn reimport(lib: &mut Library, id: TrackId, cues: &[(Cue, Option<i64>)], gain: Option<f64>) {
    let mut info = lib.track(id).unwrap().unwrap().info;
    info.auto_gain_db = gain;
    let import = lib.import("rekordbox", "db1").unwrap();
    assert_eq!(import.upsert_track("1", &info, None).unwrap().id, id);
    import.replace_cues(id, cues).unwrap();
    import.commit().unwrap();
}

#[test]
fn reimport_replaces_cues_never_edited_in_tuneox() {
    let (mut lib, id) = with_cues();
    reimport(&mut lib, id, &[(cue(None, 1_000), Some(0))], None);
    assert_eq!(cue_list(&lib, id), [(None, 1_000, None)]);
}

#[test]
fn reimport_keeps_tuneox_cue_edits() {
    let (mut lib, id) = with_cues();
    lib.add_cue(id, &cue(Some(5), 20_000)).unwrap();
    let edited = cue_list(&lib, id);
    reimport(&mut lib, id, &[(cue(None, 1_000), Some(0))], None);
    assert_eq!(cue_list(&lib, id), edited);
}

#[test]
fn reimport_keeps_deleted_cues_deleted() {
    let (mut lib, id) = with_cues();
    let all = cue_list(&lib, id);
    let (slot, start_us) = all
        .iter()
        .find_map(|&(slot, start_ms, _)| slot.map(|s| (s, start_ms * 1_000)))
        .expect("with_cues has a hot cue");
    assert!(lib.delete_hot_cue(id, slot).unwrap());
    let after_delete = cue_list(&lib, id);
    // rekordbox still has the deleted cue; it must not come back.
    let from_rekordbox: Vec<_> = lib
        .cues(id)
        .unwrap()
        .into_iter()
        .chain([cue(Some(slot), start_us / 1_000)])
        .map(|c| (c, None))
        .collect();
    reimport(&mut lib, id, &from_rekordbox, None);
    assert_eq!(cue_list(&lib, id), after_delete);
}

#[test]
fn a_delete_that_matches_nothing_is_not_an_edit() {
    let (mut lib, id) = with_cues();
    assert!(!lib.delete_hot_cue(id, 7).unwrap());
    reimport(&mut lib, id, &[(cue(None, 1_000), Some(0))], None);
    assert_eq!(cue_list(&lib, id), [(None, 1_000, None)]);
}

#[test]
fn reimport_keeps_tuneox_gain() {
    let (mut lib, id) = with_cues();
    let gain = |lib: &Library| lib.track(id).unwrap().unwrap().info.auto_gain_db;
    reimport(&mut lib, id, &[], Some(-1.0));
    assert_eq!(
        gain(&lib),
        Some(-1.0),
        "not edited yet: rekordbox's gain applies"
    );
    lib.set_auto_gain(id, Some(3.5)).unwrap();
    reimport(&mut lib, id, &[], Some(-1.0));
    assert_eq!(gain(&lib), Some(3.5));
    // Clearing the trim in TuneOx is an edit too.
    lib.set_auto_gain(id, None).unwrap();
    reimport(&mut lib, id, &[], Some(-1.0));
    assert_eq!(gain(&lib), None);
}

#[test]
fn stick_only_tracks_stay_out_of_the_collection() {
    let mut lib = Library::open_in_memory().unwrap();
    let usb = lib.import("usb", "WALTER").unwrap();
    let stick = usb
        .upsert_track(
            "1",
            &track("/Volumes/WALTER/a.mp3", "A", "X", 120.0, "8A"),
            None,
        )
        .unwrap()
        .id;
    usb.upsert_track("2", &track("/m/b.mp3", "B", "X", 120.0, "8A"), None)
        .unwrap();
    usb.commit().unwrap();
    // The same file from rekordbox makes track B part of the collection.
    let rb = lib.import("rekordbox", "db").unwrap();
    rb.upsert_track("9", &track("/m/b.mp3", "B", "X", 120.0, "8A"), None)
        .unwrap();
    rb.commit().unwrap();
    let titles: Vec<_> = lib
        .tracks(0, 10)
        .unwrap()
        .into_iter()
        .map(|t| t.info.title)
        .collect();
    assert_eq!(titles, ["B"]);
    assert_eq!(lib.summary().unwrap().tracks, 1);
    let found = |q: SearchQuery| -> Vec<String> {
        lib.search(&q)
            .unwrap()
            .into_iter()
            .map(|t| t.info.title)
            .collect()
    };
    let everything = SearchQuery {
        limit: 10,
        ..SearchQuery::default()
    };
    assert_eq!(found(everything), ["B"], "search sees the collection too");
    assert!(found(query("A")).is_empty());
    assert!(lib.track(stick).unwrap().is_some(), "still loadable by id");

    // Copied to this Mac, it's in the collection.
    let usb = lib.import("usb", "WALTER").unwrap();
    usb.set_path(stick, "/Users/me/Music/TuneOx/a.mp3").unwrap();
    usb.commit().unwrap();
    assert_eq!(lib.summary().unwrap().tracks, 2);
}

#[test]
fn reimport_keeps_playlists_edited_or_deleted_in_tuneox() {
    let mut lib = Library::open_in_memory().unwrap();
    let rekordbox = |lib: &mut Library| {
        let import = lib.import("rekordbox", "db1").unwrap();
        let a = import
            .upsert_track("1", &track("/m/a.mp3", "A", "X", 120.0, "C"), None)
            .unwrap()
            .id;
        let folder = import
            .upsert_playlist("100", None, "Gigs", PlaylistKind::Folder, 0, None)
            .unwrap();
        let folder_id = match folder {
            crate::PlaylistUpsert::Written(u) => Some(u.id),
            crate::PlaylistUpsert::Kept(id) => Some(id),
            crate::PlaylistUpsert::Deleted => None,
        };
        let mut results = vec![folder];
        for (source, name) in [("101", "Edited"), ("102", "Untouched")] {
            let upserted = import
                .upsert_playlist(source, folder_id, name, PlaylistKind::Playlist, 0, None)
                .unwrap();
            if let crate::PlaylistUpsert::Written(u) = upserted {
                import.replace_playlist_tracks(u.id, &[a]).unwrap();
            }
            results.push(upserted);
        }
        let old = import
            .upsert_playlist("103", None, "Old", PlaylistKind::Playlist, 1, None)
            .unwrap();
        results.push(old);
        import.commit().unwrap();
        results
    };
    let first = rekordbox(&mut lib);
    let ids: Vec<i64> = first.iter().map(|u| u.written().unwrap().id).collect();
    let (edited, old) = (ids[1], ids[3]);

    lib.rename_playlist(edited, "Edited in TuneOx").unwrap();
    lib.set_playlist_tracks(edited, &[]).unwrap();
    lib.delete_playlist(old).unwrap();

    let again = rekordbox(&mut lib);
    assert_eq!(again[1], crate::PlaylistUpsert::Kept(edited));
    assert!(
        again[2].written().is_some(),
        "untouched playlists still update"
    );
    assert_eq!(again[3], crate::PlaylistUpsert::Deleted);
    let names: Vec<String> = lib
        .playlists()
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(names, ["Gigs", "Edited in TuneOx", "Untouched"]);
    assert!(lib.playlist_tracks(edited).unwrap().is_empty());

    // Deleting an imported folder keeps everything that was in it away too.
    lib.delete_playlist(ids[0]).unwrap();
    let third = rekordbox(&mut lib);
    assert_eq!(third[0], crate::PlaylistUpsert::Deleted);
    assert_eq!(lib.playlists().unwrap().len(), 0);
}

#[test]
fn reimport_keeps_tags_edited_in_tuneox() {
    let mut lib = Library::open_in_memory().unwrap();
    let import = lib.import("rekordbox", "db1").unwrap();
    let a = import
        .upsert_track("1", &track("/m/a.mp3", "A", "Old", 120.0, "C"), None)
        .unwrap()
        .id;
    let b = import
        .upsert_track("2", &track("/m/b.mp3", "B", "Old", 120.0, "C"), None)
        .unwrap()
        .id;
    import.commit().unwrap();

    let edit = crate::TrackEdit {
        artist: Some(Some(" New ".into())),
        genre: Some(Some("Techno".into())),
        year: Some(Some(2024)),
        ..Default::default()
    };
    assert_eq!(lib.update_tracks(&[a], &edit).unwrap(), 1);
    let cleared = crate::TrackEdit {
        artist: Some(None),
        ..Default::default()
    };
    lib.update_tracks(&[b], &cleared).unwrap();
    assert!(
        lib.update_tracks(
            &[a],
            &crate::TrackEdit {
                title: Some(" ".into()),
                ..Default::default()
            }
        )
        .is_err(),
        "a title can't be blank"
    );
    assert!(
        lib.update_tracks(&[a, 999], &edit).is_err(),
        "unknown track"
    );

    // rekordbox still has the old tags; the edits win.
    let import = lib.import("rekordbox", "db1").unwrap();
    import
        .upsert_track("1", &track("/m/a.mp3", "A2", "Old", 120.0, "C"), None)
        .unwrap();
    import
        .upsert_track("2", &track("/m/b.mp3", "B2", "Old", 120.0, "C"), None)
        .unwrap();
    import.commit().unwrap();
    let a = lib.track(a).unwrap().unwrap().info;
    assert_eq!((a.title.as_str(), a.artist.as_deref()), ("A", Some("New")));
    assert_eq!((a.genre.as_deref(), a.year), (Some("Techno"), Some(2024)));
    let b = lib.track(b).unwrap().unwrap().info;
    assert_eq!((b.title.as_str(), b.artist), ("B", None));
}

#[test]
fn trashed_tracks_leave_and_come_back_with_their_playlists() {
    let mut lib = Library::open_in_memory().unwrap();
    let import = lib.import("rekordbox", "db1").unwrap();
    let ids: Vec<TrackId> = ["a", "b", "c"]
        .iter()
        .map(|n| {
            import
                .upsert_track(n, &track(&format!("/m/{n}.mp3"), n, "X", 120.0, "C"), None)
                .unwrap()
                .id
        })
        .collect();
    let set = import
        .upsert_playlist("p1", None, "Set", PlaylistKind::Playlist, 0, None)
        .unwrap()
        .written()
        .unwrap()
        .id;
    import.replace_playlist_tracks(set, &ids).unwrap();
    import.commit().unwrap();

    assert_eq!(lib.trash_tracks(&[ids[1]]).unwrap(), 1);
    assert_eq!(lib.summary().unwrap().tracks, 2);
    assert_eq!(lib.playlist_tracks(set).unwrap(), [ids[0], ids[2]]);
    assert_eq!(lib.trash().unwrap()[0].0.id, ids[1]);
    assert!(
        lib.search(&query("b")).unwrap().is_empty(),
        "not searchable"
    );

    // A re-import doesn't put it back in rekordbox's playlist.
    let import = lib.import("rekordbox", "db1").unwrap();
    import.replace_playlist_tracks(set, &ids).unwrap();
    import.commit().unwrap();
    assert_eq!(lib.playlist_tracks(set).unwrap(), [ids[0], ids[2]]);

    assert_eq!(lib.restore_tracks(&[ids[1]]).unwrap(), 1);
    assert_eq!(
        lib.playlist_tracks(set).unwrap(),
        ids,
        "back in its old place"
    );
    assert_eq!(lib.summary().unwrap().tracks, 3);

    lib.trash_tracks(&[ids[2]]).unwrap();
    assert_eq!(lib.empty_trash(None).unwrap(), 1);
    assert!(lib.trash().unwrap().is_empty());
    assert_eq!(lib.summary().unwrap().tracks, 2);
    assert_eq!(
        lib.restore_tracks(&[ids[2]]).unwrap(),
        0,
        "emptied: gone for good"
    );
}

#[test]
fn analysis_fills_in_grid_bpm_gain_and_key_without_overwriting() {
    let mut lib = Library::open_in_memory().unwrap();
    let import = lib.import("files", "local").unwrap();
    let ids: Vec<TrackId> = ["a", "b"]
        .iter()
        .map(|n| {
            import
                .upsert_track(n, &track(&format!("/m/{n}.mp3"), n, "X", 0.0, ""), None)
                .unwrap()
                .id
        })
        .collect();
    import.commit().unwrap();
    let grid = |bpm_centi| BeatGrid {
        beats: vec![Beat {
            time_us: 10_000,
            bar_position: 1,
            bpm_centi,
        }],
    };
    let edit = crate::TrackEdit {
        title: Some("b, renamed".into()),
        ..Default::default()
    };
    lib.update_tracks(&[ids[1]], &edit).unwrap();
    for &id in &ids {
        lib.save_analysis(
            id,
            Some(-12.0),
            Some(2.0),
            &[],
            Some((128.0, &grid(12_800))),
            Some((MusicalKey::parse("Am").unwrap(), 0.4)),
            None,
            false,
        )
        .unwrap();
    }
    let key = |id| {
        lib.track(id)
            .unwrap()
            .unwrap()
            .info
            .key
            .map(|k| k.to_string())
    };
    assert_eq!(key(ids[0]).as_deref(), Some("Am"));
    assert_eq!(key(ids[1]), None, "tags edited by hand: key kept");
    let a = lib.track(ids[0]).unwrap().unwrap();
    assert_eq!((a.info.bpm, a.info.auto_gain_db), (Some(128.0), Some(2.0)));
    assert_eq!(lib.beat_grid(ids[0]).unwrap().unwrap(), grid(12_800));
    assert_eq!(
        lib.track(ids[1]).unwrap().unwrap().info.bpm,
        Some(0.0),
        "tags edited by hand: BPM kept"
    );
    assert!(lib.tracks_to_analyze().unwrap().is_empty());

    // A second analysis keeps the grid and gain the track already has.
    lib.save_analysis(
        ids[0],
        Some(-6.0),
        Some(-4.0),
        &[],
        Some((140.0, &grid(14_000))),
        Some((MusicalKey::parse("F").unwrap(), 0.1)),
        None,
        false,
    )
    .unwrap();
    let a = lib.track(ids[0]).unwrap().unwrap();
    assert_eq!((a.info.bpm, a.info.auto_gain_db), (Some(128.0), Some(2.0)));
    assert_eq!(a.info.key.map(|k| k.to_string()).as_deref(), Some("Am"));
    assert_eq!(lib.beat_grid(ids[0]).unwrap().unwrap(), grid(12_800));

    // Asked to redo the grid (Analyze on the track): replaced, with its BPM;
    // a grid edited by hand stays.
    let redo = |lib: &Library, bpm_centi| {
        lib.save_analysis(
            ids[0],
            None,
            None,
            &[],
            Some((bpm_centi as f64 / 100.0, &grid(bpm_centi))),
            None,
            None,
            true,
        )
        .unwrap()
    };
    redo(&lib, 14_000);
    assert_eq!(lib.beat_grid(ids[0]).unwrap().unwrap(), grid(14_000));
    assert_eq!(lib.track(ids[0]).unwrap().unwrap().info.bpm, Some(140.0));
    lib.edit_beat_grid(ids[0], Some(&grid(13_000))).unwrap();
    redo(&lib, 12_500);
    assert_eq!(lib.beat_grid(ids[0]).unwrap().unwrap(), grid(13_000));
}

#[test]
fn histories_come_home_once_and_count_plays() {
    use crate::Played;
    let mut lib = Library::open_in_memory().unwrap();
    let import = lib.import("files", "local").unwrap();
    let mut a = track("/m/a.mp3", "Alpha", "X", 120.0, "8A");
    a.file_size = Some(1000);
    let a = import.upsert_track("/m/a.mp3", &a, None).unwrap().id;
    import.commit().unwrap();
    let played = |title: &str, size| Played {
        title: title.into(),
        artist: "X".into(),
        file_size: size,
    };
    let first = [played("ALPHA", 1000), played("Not here", 5)];
    assert_eq!(lib.add_history("STICK", "HISTORY 001", &first).unwrap(), 2);
    // Plugged in again: nothing new.
    assert_eq!(lib.add_history("STICK", "HISTORY 001", &first).unwrap(), 0);
    // The player kept going: the session grows.
    let more = [first[0].clone(), first[1].clone(), played("Alpha", 1000)];
    assert_eq!(lib.add_history("STICK", "HISTORY 001", &more).unwrap(), 1);
    // After an export the player starts HISTORY 001 again: a new session.
    assert_eq!(
        lib.add_history("STICK", "HISTORY 001", &[played("Alpha", 1000)])
            .unwrap(),
        1
    );

    let h = lib.histories().unwrap();
    assert_eq!(h.iter().map(|h| h.plays).collect::<Vec<_>>(), [1, 3]);
    let entries = lib.history_entries(h[1].id).unwrap();
    let ids: Vec<_> = entries.iter().map(|e| e.track_id).collect();
    assert_eq!(ids, [Some(a), None, Some(a)]);
    assert_eq!(entries[1].title, "Not here");
    assert_eq!(lib.track(a).unwrap().unwrap().info.play_count, 3);
}

#[test]
fn reimport_keeps_beat_grids_edited_in_tuneox() {
    use tuneox_core::BeatGrid;
    let mut lib = Library::open_in_memory().unwrap();
    let rekordbox = BeatGrid::steady(125.0, 16_000, 1, 10_000_000);
    let reimport = |lib: &mut Library| {
        let import = lib.import("rekordbox", "db1").unwrap();
        let id = import
            .upsert_track(
                "10",
                &track("/m/a.aiff", "A", "X", 125.0, "Am"),
                Some("/anlz/a"),
            )
            .unwrap()
            .id;
        import.set_beat_grid(id, &rekordbox).unwrap();
        import.commit().unwrap();
        id
    };
    let id = reimport(&mut lib);
    let edited = rekordbox.with_bpm(126.0, 16_000, 10_000_000);
    lib.edit_beat_grid(id, Some(&edited)).unwrap();
    assert_eq!(
        lib.track(id).unwrap().unwrap().info.bpm,
        Some(126.0),
        "BPM follows the grid"
    );
    reimport(&mut lib);
    assert_eq!(lib.beat_grid(id).unwrap(), Some(edited));
    assert_eq!(lib.track(id).unwrap().unwrap().info.bpm, Some(126.0));
    lib.edit_beat_grid(id, None).unwrap();
    reimport(&mut lib);
    assert_eq!(
        lib.beat_grid(id).unwrap(),
        None,
        "removing it is an edit too"
    );
}

#[test]
fn edits_undo_and_redo_newest_first() {
    let lib = seeded();
    let record = |command: &str, edit: &dyn Fn(&Library)| {
        // SAFETY: finished before `lib` goes.
        let recording = unsafe { lib.record() }.unwrap();
        edit(&lib);
        lib.finish(recording, command).unwrap()
    };
    let titles = |text: &str| -> Vec<String> {
        lib.search(&query(text))
            .unwrap()
            .into_iter()
            .map(|t| t.info.title)
            .collect()
    };
    let set = lib.playlists().unwrap()[1].id;
    let cinema = lib.playlist_tracks(set).unwrap()[1];

    // Three edits: a tag, a track to the trash, the playlist deleted.
    let renamed = record("edit_tracks", &|lib| {
        let edit = TrackEdit {
            title: Some("Cinema (Skrillex Remix)".into()),
            ..Default::default()
        };
        lib.update_tracks(&[cinema], &edit).unwrap();
    })
    .unwrap();
    assert_eq!(renamed.rows, 1);
    record("remove_tracks", &|lib| {
        lib.trash_tracks(&[cinema]).unwrap();
    });
    record("delete_playlist", &|lib| {
        lib.delete_playlist(set).unwrap();
    });
    assert!(record("dry_run", &|_| {}).is_none(), "no change, no edit");
    assert_eq!(lib.edits(10).unwrap().len(), 3);

    // Undo the delete: the playlist comes back with its tracks in order.
    assert_eq!(lib.undo(None).unwrap().unwrap().command, "delete_playlist");
    assert_eq!(lib.playlists().unwrap().len(), 2);
    assert_eq!(lib.playlist_tracks(set).unwrap().len(), 2);
    // Only the newest can be undone by id.
    let err = lib.undo(Some(renamed.id)).unwrap_err().to_string();
    assert!(err.contains("remove_tracks first"), "{err}");
    lib.undo(None).unwrap();
    assert_eq!(lib.playlist_tracks(set).unwrap()[1], cinema);
    lib.undo(Some(renamed.id)).unwrap();
    assert_eq!(
        titles("skrillex"),
        Vec::<String>::new(),
        "search index follows"
    );
    assert_eq!(titles("cinema"), ["Cinema"]);
    assert!(lib.undo(None).unwrap().is_none());

    // Redo oldest first; a new edit drops what's left to redo.
    assert_eq!(lib.redo(None).unwrap().unwrap().command, "edit_tracks");
    assert_eq!(titles("skrillex"), ["Cinema (Skrillex Remix)"]);
    record("rename_playlist", &|lib| {
        lib.rename_playlist(set, "Ibiza").unwrap()
    });
    assert!(lib.redo(None).unwrap().is_none());
    assert_eq!(lib.edits(10).unwrap().len(), 2);

    // A change made outside the log to the same value stops the undo.
    lib.conn
        .execute(
            "UPDATE playlist SET name = 'Elsewhere' WHERE id = ?1",
            [set],
        )
        .unwrap();
    let err = lib.undo(None).unwrap_err().to_string();
    assert!(err.contains("changed since"), "{err}");
    assert_eq!(lib.playlists().unwrap()[1].name, "Elsewhere");
}

#[test]
fn undo_passes_background_edits_and_changes_that_dont_matter() {
    let lib = seeded();
    let record = |command: &str, edit: &dyn Fn(&Library)| {
        // SAFETY: finished before `lib` goes.
        let recording = unsafe { lib.record() }.unwrap();
        edit(&lib);
        lib.finish(recording, command).unwrap()
    };
    let set = lib.playlists().unwrap()[1].id;
    let track = lib.playlist_tracks(set).unwrap()[0];
    let retitle = |lib: &Library, title: &str| {
        let edit = TrackEdit {
            title: Some(title.into()),
            ..Default::default()
        };
        lib.update_tracks(&[track], &edit).unwrap();
    };
    let title = |lib: &Library| lib.track(track).unwrap().unwrap().info.title;
    let before = title(&lib);

    let edit = record("update_tracks", &|lib| retitle(lib, "New")).unwrap();
    // TuneOx reads a stick, and a gain trim (unrecorded) touches the row.
    record("import_usb_changes", &|lib| {
        lib.rename_playlist(set, "From the stick").unwrap()
    });
    std::thread::sleep(std::time::Duration::from_millis(2));
    lib.set_auto_gain(track, Some(-3.0)).unwrap();
    lib.undo(Some(edit.id)).unwrap();
    assert_eq!(title(&lib), before);
    assert_eq!(lib.playlists().unwrap()[1].name, "From the stick");
    assert_eq!(
        lib.track(track).unwrap().unwrap().info.auto_gain_db,
        Some(-3.0)
    );

    // The same title changed outside the record still stops it.
    let edit = record("update_tracks", &|lib| retitle(lib, "Newer")).unwrap();
    retitle(&lib, "Elsewhere");
    assert!(lib.undo(Some(edit.id)).is_err());
    assert_eq!(title(&lib), "Elsewhere");
}

#[test]
fn an_import_analysed_since_can_still_be_undone() {
    let mut lib = Library::open_in_memory().unwrap();
    // SAFETY: finished before `lib` goes.
    let recording = unsafe { lib.record() }.unwrap();
    seed(&mut lib);
    let edit = lib.finish(recording, "add_files").unwrap().unwrap();
    lib.conn
        .execute("UPDATE track SET bpm = 111.1, musical_key = 'Am'", [])
        .unwrap();
    lib.undo(Some(edit.id)).unwrap().unwrap();
    let left: i64 = lib
        .conn
        .query_row("SELECT count(*) FROM track", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn undoing_an_import_takes_cues_grids_and_entries_with_its_tracks() {
    let mut lib = Library::open_in_memory().unwrap();
    // SAFETY: finished before `lib` goes.
    let recording = unsafe { lib.record() }.unwrap();
    seed(&mut lib);
    lib.finish(recording, "import_rekordbox").unwrap().unwrap();
    let counts = |lib: &Library| -> (i64, i64, i64) {
        lib.conn
            .query_row(
                "SELECT (SELECT count(*) FROM track), (SELECT count(*) FROM cue),
                        (SELECT count(*) FROM playlist_track)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
    };
    assert_eq!(counts(&lib), (3, 2, 3));
    lib.undo(None).unwrap().unwrap();
    assert_eq!(counts(&lib), (0, 0, 0));
    assert!(lib.playlists().unwrap().is_empty());
    lib.redo(None).unwrap().unwrap();
    assert_eq!(counts(&lib), (3, 2, 3));
    assert_eq!(lib.search(&query("diablo")).unwrap().len(), 1);
}

#[test]
fn migration_turns_imported_kinds_10_to_17_into_hot_cues_i_to_p() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let id = {
        let mut lib = Library::open(&path).unwrap();
        let import = lib.import("rekordbox", "db1").unwrap();
        let id = import
            .upsert_track("1", &track("/m/a.mp3", "A", "X", 120.0, "C"), None)
            .unwrap()
            .id;
        import.commit().unwrap();
        id
    };
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(&format!(
            "INSERT INTO cue (track_id, hot_cue, start_us, source_kind) VALUES
               ({id}, NULL, 1, 10), ({id}, NULL, 2, 17), ({id}, NULL, 3, 0), ({id}, NULL, 4, 4);
             ALTER TABLE cue DROP COLUMN active_loop;
             ALTER TABLE change_set_step DROP COLUMN note;
             ALTER TABLE change_set_step DROP COLUMN unsure;
             ALTER TABLE track DROP COLUMN path_edited;
             ALTER TABLE my_tag DROP COLUMN edited;
             ALTER TABLE track DROP COLUMN analysis_locked;
             ALTER TABLE track DROP COLUMN composer;
             DROP TABLE track_embedding;
             DROP TABLE track_phrase;
             DROP TABLE stem_cue;
             DROP TABLE tag_list;
             ALTER TABLE playlist DROP COLUMN color;
             ALTER TABLE hot_cue_bank DROP COLUMN source_id;
             DROP TABLE censor;
             PRAGMA user_version = 14;"
        ))
        .unwrap();
    }
    let lib = Library::open(&path).unwrap();
    let pads: Vec<_> = lib
        .cues(id)
        .unwrap()
        .iter()
        .map(|c| (c.start_us, c.hot_cue))
        .collect();
    assert_eq!(pads, [(3, None), (4, None), (1, Some(8)), (2, Some(15))]);
}

#[test]
fn writes_wait_for_another_connections_write_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let mut lib = Library::open(&path).unwrap();
    let import = lib.import("rekordbox", "db1").unwrap();
    let id = import
        .upsert_track("1", &track("/m/a.mp3", "A", "X", 120.0, "C"), None)
        .unwrap()
        .id;
    import.commit().unwrap();
    // A connection that hasn't written yet, like the desktop's saver.
    let mut lib = Library::open(&path).unwrap();
    lib.set_lock_wait(std::time::Duration::from_secs(10))
        .unwrap();

    // Another connection holds the write lock, as an import does. Under WAL
    // a deferred transaction failed at once here instead of waiting.
    let other = rusqlite::Connection::open(&path).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        other.execute_batch("ROLLBACK").unwrap();
    });
    let cue = Cue {
        hot_cue: Some(0),
        start_us: 5,
        end_us: None,
        color: None,
        comment: None,
        active_loop: false,
    };
    lib.add_cue(id, &cue).unwrap();
    release.join().unwrap();
    assert_eq!(lib.cues(id).unwrap().len(), 1);
}
