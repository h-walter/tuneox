//! End-to-end import from a synthetic rekordbox library: a SQLCipher
//! `master.db` with the rekordbox table and column names we read, encrypted
//! with a made-up key, plus a hand-built analysis file.

use std::path::Path;

use rusqlite::Connection;
use tuneox_core::{MusicalKey, PlaylistKind};
use tuneox_library::Library;
use tuneox_pioneer::masterdb::MasterDb;

use super::import;
use crate::Context;

const KEY: &str = "tuneox-test-key";

const SCHEMA: &str = "
CREATE TABLE djmdProperty (DBID VARCHAR);
CREATE TABLE djmdContent (ID VARCHAR, FolderPath VARCHAR, Title VARCHAR, ArtistID VARCHAR,
    AlbumID VARCHAR, GenreID VARCHAR, LabelID VARCHAR, RemixerID VARCHAR, Commnt VARCHAR,
    KeyID VARCHAR, BPM INTEGER, Length INTEGER, Rating INTEGER, ColorID INTEGER,
    FileType INTEGER, SampleRate INTEGER, BitDepth INTEGER, BitRate INTEGER, FileSize INTEGER,
    DJPlayCount VARCHAR, ReleaseYear INTEGER, TrackNo INTEGER, StockDate VARCHAR,
    AnalysisDataPath VARCHAR, rb_local_deleted INTEGER);
CREATE TABLE djmdArtist (ID VARCHAR, Name VARCHAR);
CREATE TABLE djmdAlbum (ID VARCHAR, Name VARCHAR);
CREATE TABLE djmdGenre (ID VARCHAR, Name VARCHAR);
CREATE TABLE djmdLabel (ID VARCHAR, Name VARCHAR);
CREATE TABLE djmdKey (ID VARCHAR, ScaleName VARCHAR);
CREATE TABLE djmdPlaylist (ID VARCHAR, ParentID VARCHAR, Name VARCHAR, Attribute INTEGER,
    Seq INTEGER, SmartList TEXT, rb_local_deleted INTEGER);
CREATE TABLE djmdSongPlaylist (PlaylistID VARCHAR, ContentID VARCHAR, TrackNo INTEGER,
    rb_local_deleted INTEGER);
CREATE TABLE djmdCue (ContentID VARCHAR, Kind INTEGER, InMsec INTEGER, OutMsec INTEGER,
    ColorTableIndex INTEGER, Comment VARCHAR, rb_local_deleted INTEGER, ActiveLoop INTEGER);
CREATE TABLE djmdMixerParam (ContentID VARCHAR, GainHigh INTEGER, GainLow INTEGER,
    rb_local_deleted INTEGER);
CREATE TABLE djmdMyTag (ID VARCHAR, Seq INTEGER, Name VARCHAR, Attribute INTEGER,
    ParentID VARCHAR, rb_local_deleted INTEGER);
CREATE TABLE djmdSongMyTag (MyTagID VARCHAR, ContentID VARCHAR, TrackNo INTEGER,
    rb_local_deleted INTEGER);
";

/// Builds the fake rekordbox folder and returns the path of its master.db.
fn rekordbox_dir(root: &Path) -> std::path::PathBuf {
    let audio = root.join("music/bulletproof.aiff");
    std::fs::create_dir_all(audio.parent().unwrap()).unwrap();
    std::fs::write(&audio, b"not really audio").unwrap();
    let audio = audio.display().to_string();

    let anlz = root.join("share/PIONEER/USBANLZ/abc/def/ANLZ0000.DAT");
    std::fs::create_dir_all(anlz.parent().unwrap()).unwrap();
    std::fs::write(
        &anlz,
        anlz_with_grid(&[(1, 12600, 24), (2, 12600, 500), (3, 12600, 976)]),
    )
    .unwrap();

    let path = root.join("master.db");
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "key", KEY).unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO djmdProperty VALUES ('2411086669');
         INSERT INTO djmdArtist VALUES ('a1', 'La Roux');
         INSERT INTO djmdGenre VALUES ('g1', 'Dance / Pop');
         INSERT INTO djmdKey VALUES ('k1', '2A'), ('k2', 'Amin'), ('k3', 'All');
         INSERT INTO djmdContent VALUES
           ('1', '{audio}', 'Bulletproof', 'a1', NULL, 'g1', NULL, NULL, NULL, 'k1', 12600, 306,
            4, 5, 12, 44100, 16, 1411, 54000000, '7', 2009, 1, '2026-10-09',
            '/PIONEER/USBANLZ/abc/def/ANLZ0000.DAT', 0),
           ('2', '/nowhere/missing.mp3', 'Missing', NULL, NULL, NULL, NULL, NULL, NULL, 'k2',
            12200, 247, 0, 0, 1, 44100, 0, 320, 0, '0', 0, 0, NULL, NULL, 0),
           ('3', '/nowhere/deleted.mp3', 'Deleted', NULL, NULL, NULL, NULL, NULL, NULL, NULL,
            0, 0, 0, 0, 1, 0, 0, 0, 0, '0', 0, 0, NULL, NULL, 1),
           ('4', '{audio}', 'Bulletproof (duplicate)', NULL, NULL, NULL, NULL, NULL, NULL, 'k3',
            0, 0, 0, 0, 12, 0, 0, 0, 0, '0', 0, 0, NULL, NULL, 0);
         INSERT INTO djmdPlaylist VALUES
           ('f', 'root', 'Gigs', 1, 1, NULL, 0),
           ('p', 'f', '10-9-26', 0, 1, NULL, 0),
           ('s', 'root', 'Recent', 4, 2, '<NODE/>', 0),
           ('x', 'root', 'Gone', 0, 3, NULL, 1);
         INSERT INTO djmdSongPlaylist VALUES
           ('p', '2', 1, 0), ('p', '1', 2, 0), ('p', '3', 3, 0), ('p', '4', 4, 0);
         INSERT INTO djmdCue (ContentID, Kind, InMsec, OutMsec, ColorTableIndex, Comment,
           rb_local_deleted) VALUES
           ('1', 1, 24, -1, 0, NULL, 0),
           ('1', 5, 45739, -1, 3, 'Drop', 0),
           ('1', 4, 280000, 287619, 0, NULL, 0),
           ('1', 0, 16, -1, 0, NULL, 0),
           ('1', 2, 15263, -1, 0, NULL, 1),
           ('1', 10, 60000, -1, 0, 'Build', 0),
           ('1', 17, 90000, 94000, 0, NULL, 0),
           ('4', 1, 999, -1, 0, NULL, 0);
         UPDATE djmdCue SET ActiveLoop = 1 WHERE Kind = 4;
         -- Track 1's Auto Gain: 0.5 as float32 (0x3F000000) split in halves.
         INSERT INTO djmdMixerParam VALUES ('1', 16128, 0, 0);
         INSERT INTO djmdMyTag VALUES
           ('1', 2, 'Situation', 1, 'root', 0),
           ('2', 1, 'Genre', 1, 'root', 0),
           ('t1', 2, 'Peak Time', 0, '1', 0),
           ('t2', 1, 'Warm Up', 0, '1', 0),
           ('t3', 1, 'Acid', 0, '2', 0),
           ('t4', 3, 'Gone', 0, '1', 1),
           ('t5', 1, 'Lost', 0, '9', 0);
         INSERT INTO djmdSongMyTag VALUES
           ('t1', '1', 1, 0), ('t1', '2', 2, 0), ('t1', '3', 3, 0), ('t3', '4', 1, 0),
           ('t3', '1', 2, 1);"
    ))
    .unwrap();
    path
}

/// A minimal analysis file: PMAI header plus one PQTZ beat grid section.
fn anlz_with_grid(beats: &[(u16, u16, u32)]) -> Vec<u8> {
    let mut pqtz = b"PQTZ".to_vec();
    pqtz.extend(24u32.to_be_bytes());
    pqtz.extend((24 + 8 * beats.len() as u32).to_be_bytes());
    pqtz.extend(0u32.to_be_bytes());
    pqtz.extend(0x80000u32.to_be_bytes());
    pqtz.extend((beats.len() as u32).to_be_bytes());
    for &(bar, bpm, ms) in beats {
        pqtz.extend(bar.to_be_bytes());
        pqtz.extend(bpm.to_be_bytes());
        pqtz.extend(ms.to_be_bytes());
    }
    let mut file = b"PMAI".to_vec();
    file.extend(28u32.to_be_bytes());
    file.extend((28 + pqtz.len() as u32).to_be_bytes());
    file.extend([0; 16]);
    file.extend(pqtz);
    file
}

fn run(ctx: &mut Context, root: &Path, master: &Path, dry_run: bool) -> super::ImportReport {
    let master = MasterDb::open_with_key(master, KEY).unwrap();
    import(ctx, &master, &root.join("share"), dry_run).unwrap()
}

#[test]
fn imports_a_rekordbox_library() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir(root.path());
    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);

    let report = run(&mut ctx, root.path(), &master, false);
    assert_eq!(report.rekordbox_library_id, "2411086669");
    assert_eq!(report.tracks.found, 3, "soft-deleted tracks are skipped");
    assert_eq!(report.tracks.created, 2);
    assert_eq!(report.merged_duplicates, 1);
    assert_eq!(report.missing_audio_files, 1);
    assert_eq!(report.beat_grids, 1);
    assert_eq!(
        report.cues,
        5 + 1,
        "deleted cues skipped; the duplicate's cue dropped"
    );
    assert!(
        report.cues_with_unmapped_kind.is_empty(),
        "kind 4 is a known memory loop"
    );
    assert_eq!(report.playlists.found, 3);
    assert_eq!(report.smart_playlists, 1);
    assert_eq!(report.skipped_playlist_entries, 1);

    let lib = &ctx.library;
    let playlists = lib.playlists().unwrap();
    let names: Vec<(&str, PlaylistKind)> = playlists
        .iter()
        .map(|p| (p.name.as_str(), p.kind))
        .collect();
    assert_eq!(
        names,
        [
            ("Gigs", PlaylistKind::Folder),
            ("10-9-26", PlaylistKind::Playlist),
            ("Recent", PlaylistKind::Smart)
        ]
    );
    let titles: Vec<String> = lib
        .playlist_tracks(playlists[1].id)
        .unwrap()
        .into_iter()
        .map(|id| lib.track(id).unwrap().unwrap().info.title)
        .collect();
    assert_eq!(
        titles,
        ["Missing", "Bulletproof", "Bulletproof"],
        "the duplicate's entry points at the track it was merged into"
    );

    let bulletproof = lib.playlist_tracks(playlists[1].id).unwrap()[1];
    let track = lib.track(bulletproof).unwrap().unwrap().info;
    assert_eq!(
        track.title, "Bulletproof",
        "the first entry for a file wins"
    );
    assert_eq!(track.key, MusicalKey::parse("Ebm"));
    assert_eq!(track.bpm, Some(126.0));
    assert_eq!(track.genre.as_deref(), Some("Dance / Pop"));
    assert_eq!(track.play_count, 7, "numbers stored as text still import");
    assert_eq!(track.color, Some(tuneox_core::TrackColor::Green));
    let gain = track.auto_gain_db.unwrap();
    assert!((gain - -6.02).abs() < 0.01, "auto gain {gain}");

    let cues = lib.cues(bulletproof).unwrap();
    let summary: Vec<(Option<char>, i64, Option<i64>)> = cues
        .iter()
        .map(|c| {
            (
                c.hot_cue_letter(),
                c.start_us / 1000,
                c.end_us.map(|e| e / 1000),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (None, 16, None),
            (None, 280_000, Some(287_619)),
            (Some('A'), 24, None),
            (Some('D'), 45_739, None),
            (Some('I'), 60_000, None),
            (Some('P'), 90_000, Some(94_000)),
        ]
    );
    assert_eq!(
        cues[4].comment.as_deref(),
        Some("Build"),
        "rekordbox 7.3's I–P"
    );
    assert!(cues[1].active_loop, "rekordbox's active loop flag");
    assert!(!cues[0].active_loop);
    assert_eq!(cues[3].comment.as_deref(), Some("Drop"));
    assert_eq!(cues[3].color, Some(3));

    let grid = lib.beat_grid(bulletproof).unwrap().unwrap();
    assert_eq!(grid.beats.len(), 3);
    assert_eq!(grid.beats[0].time_us, 24_000);
    assert_eq!(
        lib.analysis_dir(bulletproof).unwrap().unwrap(),
        root.path()
            .join("share/PIONEER/USBANLZ/abc/def")
            .display()
            .to_string()
    );
}

#[test]
fn reimport_updates_and_dry_run_changes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir(root.path());
    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);

    let preview = run(&mut ctx, root.path(), &master, true);
    assert_eq!(preview.tracks.created, 2);
    assert_eq!(
        ctx.library.summary().unwrap().tracks,
        0,
        "dry run writes nothing"
    );

    run(&mut ctx, root.path(), &master, false);
    let again = run(&mut ctx, root.path(), &master, false);
    assert_eq!((again.tracks.created, again.tracks.updated), (0, 2));
    assert_eq!((again.playlists.created, again.playlists.updated), (0, 3));
    let summary = ctx.library.summary().unwrap();
    assert_eq!((summary.tracks, summary.cues), (2, 6));
}

#[test]
fn import_sees_committed_wal_changes() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir(root.path());
    // rekordbox while running: WAL mode, with a commit not yet checkpointed
    // into master.db. The connection stays open so the log stays put.
    let rekordbox = Connection::open(&master).unwrap();
    rekordbox.pragma_update(None, "key", KEY).unwrap();
    rekordbox
        .pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))
        .unwrap();
    rekordbox
        .pragma_update(None, "wal_autocheckpoint", 0)
        .unwrap();
    rekordbox
        .execute_batch(
            "INSERT INTO djmdContent (ID, FolderPath, Title, rb_local_deleted)
             VALUES ('5', '/nowhere/new.mp3', 'Added a moment ago', 0)",
        )
        .unwrap();

    let titles = |master: &MasterDb| -> Vec<String> {
        let rb = master.read_library().unwrap();
        rb.tracks.into_iter().map(|t| t.info.title).collect()
    };
    // Copying master.db alone, as import used to, misses the new track.
    let main_only = root.path().join("main-only.db");
    std::fs::copy(&master, &main_only).unwrap();
    assert!(
        !titles(&MasterDb::open_copy_with_key(&main_only, KEY).unwrap())
            .contains(&"Added a moment ago".to_string())
    );

    let copy = super::snapshot(&master).unwrap();
    let snapshot = MasterDb::open_copy_with_key(copy.path().join("master.db"), KEY).unwrap();
    assert!(titles(&snapshot).contains(&"Added a moment ago".to_string()));

    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
    let report = import(&mut ctx, &snapshot, &root.path().join("share"), false).unwrap();
    assert_eq!(report.tracks.created, 3);
    // rekordbox's own files are untouched: the log is still there, uncheckpointed.
    assert!(root.path().join("master.db-wal").metadata().unwrap().len() > 0);
}

#[test]
fn import_reports_playlist_cycles() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir(root.path());
    // A folder inside itself, two folders inside each other with a playlist
    // under them, and a playlist whose parent is gone.
    let rekordbox = Connection::open(&master).unwrap();
    rekordbox.pragma_update(None, "key", KEY).unwrap();
    rekordbox
        .execute_batch(
            "INSERT INTO djmdPlaylist VALUES
               ('self', 'self', 'Self', 1, 0, NULL, 0),
               ('lx', 'ly', 'X', 1, 0, NULL, 0),
               ('ly', 'lx', 'Y', 1, 0, NULL, 0),
               ('uy', 'ly', 'Under Y', 0, 0, NULL, 0),
               ('orphan', 'gone', 'Orphan', 0, 0, NULL, 0)",
        )
        .unwrap();
    drop(rekordbox);

    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
    let report = run(&mut ctx, root.path(), &master, false);
    assert_eq!(report.playlists.found, 8);
    assert_eq!(report.playlists.created, 8, "nothing disappears");
    for name in ["Self", "X", "Orphan"] {
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains(&format!("\"{name}\""))),
            "{name} is reported: {:?}",
            report.warnings
        );
    }
    let lib = ctx.library.playlists().unwrap();
    let parent_of = |name: &str| {
        let p = lib.iter().find(|p| p.name == name).unwrap();
        p.parent_id
            .map(|id| lib.iter().find(|q| q.id == id).unwrap().name.clone())
    };
    // Each loop is broken at its lowest ID: X goes to the top, Y stays in it.
    assert_eq!(parent_of("Self"), None);
    assert_eq!(parent_of("X"), None);
    assert_eq!(parent_of("Y").as_deref(), Some("X"));
    assert_eq!(parent_of("Under Y").as_deref(), Some("Y"));
    assert_eq!(parent_of("Orphan"), None);

    // The same again: re-import is stable.
    let again = run(&mut ctx, root.path(), &master, false);
    assert_eq!((again.playlists.created, again.playlists.updated), (0, 8));
}

#[test]
fn reimport_skips_a_folder_deleted_in_tuneox_with_everything_in_it() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir(root.path());
    // Gigs (a folder) holds 10-9-26 and a folder Sub, which holds Deep.
    let rekordbox = Connection::open(&master).unwrap();
    rekordbox.pragma_update(None, "key", KEY).unwrap();
    rekordbox
        .execute_batch(
            "INSERT INTO djmdPlaylist VALUES
               ('sub', 'f', 'Sub', 1, 2, NULL, 0),
               ('deep', 'sub', 'Deep', 0, 1, NULL, 0)",
        )
        .unwrap();
    drop(rekordbox);
    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
    run(&mut ctx, root.path(), &master, false);
    let names = |ctx: &Context| {
        let mut names: Vec<String> = ctx
            .library
            .playlists()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(&ctx), ["10-9-26", "Deep", "Gigs", "Recent", "Sub"]);

    let gigs = ctx
        .library
        .playlists()
        .unwrap()
        .into_iter()
        .find(|p| p.name == "Gigs")
        .unwrap()
        .id;
    ctx.library.delete_playlist(gigs).unwrap();
    // This used to panic: the folder's children were never reached, so they
    // looked like a folder loop with no parent to follow.
    let again = run(&mut ctx, root.path(), &master, false);
    assert_eq!(names(&ctx), ["Recent"]);
    assert_eq!(again.playlists.created, 0, "nothing deleted comes back");
}

#[test]
fn reimport_without_analysis_marks_grid_stale() {
    use crate::{Command, GetBeatGrid, GetBeatGridInput};
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir(root.path());
    let anlz = root
        .path()
        .join("share/PIONEER/USBANLZ/abc/def/ANLZ0000.DAT");
    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
    assert_eq!(run(&mut ctx, root.path(), &master, false).beat_grids, 1);
    let track = ctx
        .library
        .tracks(0, 10)
        .unwrap()
        .into_iter()
        .find(|t| ctx.library.beat_grid(t.id).unwrap().is_some())
        .unwrap()
        .id;
    let grid = |ctx: &mut Context| {
        let g = GetBeatGrid::run(ctx, GetBeatGridInput { track_id: track }).unwrap();
        (g.beats.len(), g.stale)
    };
    assert_eq!(grid(&mut ctx), (3, false));

    // Analysis gone, then empty, then corrupt: the old grid stays, flagged
    // once and reported; nothing else changes.
    std::fs::remove_file(&anlz).unwrap();
    let report = run(&mut ctx, root.path(), &master, false);
    assert_eq!(report.stale_beat_grids, 1);
    assert!(report.warnings.iter().any(|w| w.contains("marked stale")));
    assert_eq!(grid(&mut ctx), (3, true));
    std::fs::write(&anlz, anlz_with_grid(&[])).unwrap();
    assert_eq!(
        run(&mut ctx, root.path(), &master, false).stale_beat_grids,
        0,
        "already flagged"
    );
    std::fs::write(&anlz, b"not an analysis file").unwrap();
    run(&mut ctx, root.path(), &master, false);
    assert_eq!(grid(&mut ctx), (3, true));

    // Fresh analysis replaces it and clears the flag.
    std::fs::write(&anlz, anlz_with_grid(&[(1, 14000, 24), (2, 14000, 452)])).unwrap();
    assert_eq!(run(&mut ctx, root.path(), &master, false).beat_grids, 1);
    assert_eq!(grid(&mut ctx), (2, false));
}

#[test]
fn imports_hot_cues_i_to_p() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir(root.path());
    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
    let report = run(&mut ctx, root.path(), &master, false);
    assert!(report.cues_with_unmapped_kind.is_empty());
    let id = ctx
        .library
        .tracks(0, 10)
        .unwrap()
        .into_iter()
        .find(|t| t.info.title == "Bulletproof")
        .unwrap()
        .id;
    let pads: Vec<_> = ctx
        .library
        .cues(id)
        .unwrap()
        .iter()
        .filter_map(|c| c.hot_cue)
        .collect();
    assert_eq!(pads, [0, 3, 8, 15], "kinds 10 and 17 are pads I and P");
}

#[test]
fn imports_my_tags() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir(root.path());
    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
    let report = run(&mut ctx, root.path(), &master, false);
    assert_eq!(
        report.my_tags, 5,
        "deleted tags and ones in a missing column are skipped"
    );
    assert!(report.warnings.iter().any(|w| w.contains("Lost")));

    let tags = ctx.library.my_tags().unwrap();
    let names: Vec<_> = tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        ["Genre", "Situation", "Acid", "Warm Up", "Peak Time"]
    );
    let id = |name: &str| tags.iter().find(|t| t.name == name).unwrap().id;
    assert_eq!(tags[3].parent_id, Some(id("Situation")));
    let bulletproof = ctx
        .library
        .tracks(0, 10)
        .unwrap()
        .into_iter()
        .find(|t| t.info.title == "Bulletproof")
        .unwrap()
        .id;
    let peak = ctx.library.my_tag_tracks(id("Peak Time")).unwrap();
    assert!(peak.contains(&bulletproof));
    assert_eq!(peak.len(), 2, "a deleted track isn't tagged");
    assert_eq!(
        ctx.library.my_tag_tracks(id("Acid")).unwrap(),
        [bulletproof],
        "a merged duplicate's tag lands on the track it was merged into"
    );

    // Importing again changes nothing.
    run(&mut ctx, root.path(), &master, false);
    assert_eq!(ctx.library.my_tags().unwrap(), tags);

    // And the commands show them.
    let listed = crate::run_json(&mut ctx, "list_my_tags", serde_json::json!({})).unwrap();
    assert_eq!(listed["tags"].as_array().unwrap().len(), 5);
    let acid = serde_json::json!({ "id": id("Acid") });
    let got = crate::run_json(&mut ctx, "get_my_tag_tracks", acid).unwrap();
    assert_eq!(got["track_ids"], serde_json::json!([bulletproof]));
    let missing = serde_json::json!({ "id": 999 });
    assert!(crate::run_json(&mut ctx, "get_my_tag_tracks", missing).is_err());
}

#[test]
fn reimport_keeps_my_tags_edited_or_deleted_in_tuneox() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir(root.path());
    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
    run(&mut ctx, root.path(), &master, false);
    let tags = ctx.library.my_tags().unwrap();
    let id = |name: &str| tags.iter().find(|t| t.name == name).unwrap().id;
    // Peak Time loses its tracks and is renamed; Genre (with Acid) is deleted.
    let peak = id("Peak Time");
    let on_peak = ctx.library.my_tag_tracks(peak).unwrap();
    ctx.library.untag_tracks(peak, &on_peak).unwrap();
    ctx.library.rename_my_tag(peak, "Peak").unwrap();
    ctx.library.delete_my_tag(id("Genre")).unwrap();

    let report = run(&mut ctx, root.path(), &master, false);
    assert_eq!(
        report.kept_tuneox_my_tags, 2,
        "Peak and Genre (Acid went with it)"
    );
    assert!(!report.warnings.iter().any(|w| w.contains("Acid")));
    let names: Vec<_> = ctx
        .library
        .my_tags()
        .unwrap()
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(names, ["Situation", "Warm Up", "Peak"]);
    assert!(ctx.library.my_tag_tracks(peak).unwrap().is_empty());
}

#[test]
fn imports_a_rekordbox_xml_collection() {
    use serde_json::json;
    let tmp = tempfile::tempdir().unwrap();
    let xml = tmp.path().join("collection.xml");
    std::fs::write(
        &xml,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<DJ_PLAYLISTS Version="1.0.0">
  <COLLECTION Entries="2">
    <TRACK TrackID="1" Name="One" Artist="A" TotalTime="10" AverageBpm="120" Location="file://localhost/music/one.mp3">
      <TEMPO Inizio="0" Bpm="120" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="in" Type="0" Start="2" Num="0"/>
      <POSITION_MARK Type="0" Start="4" Num="-1"/>
    </TRACK>
    <TRACK TrackID="2" Name="Two" Location="file://localhost/music/two%20b.mp3"/>
  </COLLECTION>
  <PLAYLISTS>
    <NODE Type="0" Name="ROOT"><NODE Type="0" Name="Sets"><NODE Type="1" Name="Set" KeyType="0">
      <TRACK Key="2"/><TRACK Key="1"/>
    </NODE></NODE></NODE>
  </PLAYLISTS>
</DJ_PLAYLISTS>"#,
    )
    .unwrap();
    let mut ctx = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
    let report = crate::run_json(&mut ctx, "import_rekordbox_xml", json!({ "path": xml })).unwrap();
    assert_eq!(report["tracks"]["created"], 2, "{report}");
    assert_eq!(
        (
            report["cues"].as_u64(),
            report["beat_grids"].as_u64(),
            report["playlists"]["created"].as_u64()
        ),
        (Some(2), Some(1), Some(2))
    );
    assert_eq!(report["stale_beat_grids"], 0);

    let one = ctx
        .library
        .track_by_path("/music/one.mp3")
        .unwrap()
        .unwrap();
    let two = ctx
        .library
        .track_by_path("/music/two b.mp3")
        .unwrap()
        .unwrap();
    assert_eq!(ctx.library.beat_grid(one).unwrap().unwrap().beats.len(), 20);
    let set = ctx
        .library
        .playlists()
        .unwrap()
        .into_iter()
        .find(|p| p.name == "Set")
        .unwrap();
    assert!(set.parent_id.is_some());
    assert_eq!(ctx.library.playlist_tracks(set.id).unwrap(), [two, one]);

    // Again: updated, not duplicated.
    let again = crate::run_json(&mut ctx, "import_rekordbox_xml", json!({ "path": xml })).unwrap();
    assert_eq!(
        (
            again["tracks"]["created"].as_u64(),
            again["tracks"]["updated"].as_u64()
        ),
        (Some(0), Some(2))
    );
    assert_eq!(ctx.library.playlists().unwrap().len(), 2);
    assert!(
        crate::run_json(
            &mut ctx,
            "import_rekordbox_xml",
            json!({ "path": tmp.path().join("nope.xml") })
        )
        .is_err()
    );

    // Exported and imported into a new library, it comes back the same.
    let out = tmp.path().join("out.xml");
    let exported =
        crate::run_json(&mut ctx, "export_rekordbox_xml", json!({ "path": out })).unwrap();
    assert_eq!(
        exported,
        json!({ "tracks": 2, "playlists": 1, "cues": 2, "beat_grids": 1 })
    );
    let mut fresh = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
    crate::run_json(&mut fresh, "import_rekordbox_xml", json!({ "path": out })).unwrap();
    let one2 = fresh
        .library
        .track_by_path("/music/one.mp3")
        .unwrap()
        .unwrap();
    assert_eq!(
        fresh.library.cues(one2).unwrap(),
        ctx.library.cues(one).unwrap()
    );
    assert_eq!(
        fresh.library.beat_grid(one2).unwrap(),
        ctx.library.beat_grid(one).unwrap()
    );
    let set2 = fresh
        .library
        .playlists()
        .unwrap()
        .into_iter()
        .find(|p| p.name == "Set")
        .unwrap();
    assert_eq!(fresh.library.playlist_tracks(set2.id).unwrap().len(), 2);
}

/// Adds rekordbox 7.3 tables to the fixture.
fn add_73_tables(master: &Path, sql: &str) {
    let conn = Connection::open(master).unwrap();
    conn.pragma_update(None, "key", KEY).unwrap();
    conn.execute_batch(sql).unwrap();
}

#[test]
fn skips_trashed_tracks_and_playlists() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir(root.path());
    // rekordbox moves trashed rows into these; one left in both isn't imported.
    add_73_tables(
        &master,
        "CREATE TABLE djmdTrashContent (ID VARCHAR PRIMARY KEY, FolderPath VARCHAR, Title VARCHAR);
         CREATE TABLE djmdTrashPlaylist (ID VARCHAR PRIMARY KEY, Name VARCHAR);
         INSERT INTO djmdTrashContent VALUES ('2', '/nowhere/missing.mp3', 'Missing');
         INSERT INTO djmdTrashPlaylist VALUES ('s', 'Recent');",
    );
    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
    let report = run(&mut ctx, root.path(), &master, false);
    assert_eq!(report.tracks.found, 2, "the trashed track is skipped");
    let titles: Vec<_> = ctx
        .library
        .tracks(0, 10)
        .unwrap()
        .into_iter()
        .map(|t| t.info.title)
        .collect();
    assert!(!titles.contains(&"Missing".to_string()), "{titles:?}");
    let names: Vec<_> = ctx
        .library
        .playlists()
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert!(!names.contains(&"Recent".to_string()), "{names:?}");
    assert!(names.contains(&"10-9-26".to_string()));
    assert_eq!(
        report.skipped_playlist_entries, 1,
        "only the soft-deleted track's entry is broken; the trashed one's isn't counted"
    );
}

#[test]
fn imports_related_track_rules() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir(root.path());
    // Criteria as rekordbox 7.3 writes them (from a real library).
    let crit = |on: &str| {
        let mut c: serde_json::Value = serde_json::from_str(
            r#"{"Ver": 1, "Hist": {"Diff": 3}, "Matc": {}, "BPM": {"Type": 1, "Diff": {"Diff": 5, "HaDo": 1},
            "Rang": {"Type": 1, "Min": 10000, "Max": 12000}}, "Key": {"Typ1": 1, "Typ2": 2}, "DAdd": {"Days": 30},
            "Genr": {}, "Comp": {}, "Remi": {}, "Labe": {}, "Colo": {}, "Rate": {"Rate": 0}, "MTag": {"Type": 0},
            "Arti": {"Titl": 1}, "Comm": {"Type": 1, "Word": []}, "Year": {"Type": 1, "Diff": {"Diff": 0}},
            "Form": {"Form": 32767, "BitR": -1}}"#,
        )
        .unwrap();
        for key in on.split(',').filter(|k| !k.is_empty()) {
            c[key]["True"] = 1.into();
        }
        c.to_string().replace('\'', "''")
    };
    add_73_tables(
        &master,
        &format!(
            "CREATE TABLE djmdRelatedTracks (ID VARCHAR, Seq INTEGER, Name VARCHAR, Attribute INTEGER,
               ParentID VARCHAR, Criteria TEXT, rb_local_deleted INTEGER);
             INSERT INTO djmdRelatedTracks VALUES
               ('1', 1, 'Related Tracks Root', 10, 'root', '{root}', 0),
               ('2', 1, 'BPM + KEY', 11, '1', '{bpm_key}', 0),
               ('3', 2, 'Same Genre in 30day', 11, '1', '{genre}', 0),
               ('4', 3, 'Same artist', 11, '1', '{artist}', 0),
               ('5', 4, 'Only new', 11, '1', '{added}', 0),
               ('6', 5, 'Deleted', 11, '1', '{artist}', 1);",
            root = crit("BPM"),
            bpm_key = crit("BPM,Key"),
            genre = crit("DAdd,Genr"),
            artist = crit("Arti"),
            added = crit("DAdd"),
        ),
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let mut ctx = Context::new(Library::open(&path).unwrap(), Some(path.clone()));
    let report = run(&mut ctx, root.path(), &master, false);

    // "Same artist" is one of TuneOx's own sets: kept as it is.
    assert_eq!(report.related_rule_sets, 2);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("Same Genre in 30day") && w.contains("date added"))
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("Only new") && w.contains("not imported"))
    );
    let sets = crate::run_json(
        &mut ctx,
        "save_related_tracks_rule",
        serde_json::json!({
            "rule_set": { "name": "probe", "rules": [] }
        }),
    )
    .unwrap();
    let find = |name: &str| {
        sets["rule_sets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name)
            .cloned()
    };
    assert_eq!(
        find("BPM + KEY").unwrap()["rules"],
        serde_json::json!([{ "field": "bpm", "percent": 5.0 }, { "field": "key", "compatible": true }])
    );
    assert_eq!(
        find("Same Genre in 30day").unwrap()["rules"],
        serde_json::json!([{ "field": "genre" }])
    );
    assert!(find("Related Tracks Root").is_none() && find("Deleted").is_none());

    // A re-import adds nothing again.
    assert_eq!(
        run(&mut ctx, root.path(), &master, false).related_rule_sets,
        0
    );
}

#[test]
fn imports_history_sessions() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir(root.path());
    // As rekordbox 7.3 keeps them: year and month folders, sessions inside.
    add_73_tables(
        &master,
        "CREATE TABLE djmdHistory (ID VARCHAR, Seq INTEGER, Name VARCHAR, Attribute INTEGER,
           ParentID VARCHAR, DateCreated VARCHAR, rb_local_deleted INTEGER);
         CREATE TABLE djmdSongHistory (ID VARCHAR, HistoryID VARCHAR, ContentID VARCHAR,
           TrackNo INTEGER, rb_local_deleted INTEGER);
         INSERT INTO djmdHistory VALUES
           ('2026', 1, '2026', 1, 'root', '2026-12-07 21:00:00', 0),
           ('202612', 1, '12', 1, '2026', '2026-12-07 21:00:00', 0),
           ('h2', 2, 'HISTORY 2026-12-07 (1)', 0, '202612', '2026-12-07 23:00:00', 0),
           ('h1', 1, 'HISTORY 2026-12-07', 0, '202612', '2026-12-07 21:00:00', 0),
           ('h3', 3, 'Deleted', 0, '202612', '2026-12-07 23:30:00', 1);
         INSERT INTO djmdSongHistory VALUES
           ('e1', 'h1', '1', 1, 0), ('e2', 'h1', '2', 2, 0), ('e3', 'h1', '2', 3, 1),
           ('e4', 'h2', '2', 1, 0), ('e5', 'h3', '1', 1, 0);",
    );
    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
    let report = run(&mut ctx, root.path(), &master, false);
    assert_eq!((report.history_sessions, report.history_plays), (2, 3));

    let histories = ctx.library.histories().unwrap();
    // Newest first, as TuneOx lists them.
    let names: Vec<_> = histories
        .iter()
        .map(|h| (h.name.as_str(), h.source.as_str(), h.plays))
        .collect();
    assert_eq!(
        names,
        [
            ("HISTORY 2026-12-07 (1)", "rekordbox", 1),
            ("HISTORY 2026-12-07", "rekordbox", 2)
        ]
    );
    let first = ctx.library.history_entries(histories[1].id).unwrap();
    let titles: Vec<_> = first.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(titles, ["Bulletproof", "Missing"]);
    assert!(
        first.iter().all(|e| e.track_id.is_some()),
        "plays match the imported tracks"
    );
    // Bulletproof's play count is rekordbox's DJPlayCount, not raised again.
    let bulletproof = ctx
        .library
        .track(first[0].track_id.unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(bulletproof.info.play_count, 7);

    // A re-import adds nothing; a session rekordbox kept adding to gains only the new play.
    assert_eq!(run(&mut ctx, root.path(), &master, false).history_plays, 0);
    add_73_tables(
        &master,
        "INSERT INTO djmdSongHistory VALUES ('e6', 'h2', '1', 2, 0);",
    );
    let again = run(&mut ctx, root.path(), &master, false);
    assert_eq!((again.history_sessions, again.history_plays), (1, 1));
    assert_eq!(ctx.library.histories().unwrap().len(), 2);
}

/// The fake library plus rekordbox 7's other tables, with rows in each.
/// Columns of djmdPlaylistIconColor and djmdStemCue aren't in any real
/// library seen yet (see research/rekordbox-masterdb.md): these are the
/// names the importer looks for.
fn rekordbox_dir_with_extras(root: &Path) -> std::path::PathBuf {
    let path = rekordbox_dir(root);
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "key", KEY).unwrap();
    conn.execute_batch(
        "CREATE TABLE djmdActiveCensor (ID VARCHAR, ContentID VARCHAR, InMsec INTEGER,
             OutMsec INTEGER, Info INTEGER, ParameterList TEXT, rb_local_deleted INTEGER);
         CREATE TABLE djmdPlaylistIconColor (ID VARCHAR, PlaylistID VARCHAR, ColorID INTEGER,
             rb_local_deleted INTEGER);
         CREATE TABLE djmdHotCueBanklist (ID VARCHAR, Seq INTEGER, Name VARCHAR,
             Attribute INTEGER, ParentID VARCHAR, rb_local_deleted INTEGER);
         CREATE TABLE djmdSongHotCueBanklist (ID VARCHAR, HotCueBanklistID VARCHAR,
             ContentID VARCHAR, TrackNo INTEGER, InMsec INTEGER, OutMsec INTEGER,
             ColorTableIndex INTEGER, Comment VARCHAR, rb_local_deleted INTEGER);
         CREATE TABLE djmdSampler (ID VARCHAR, Seq INTEGER, Name VARCHAR, Attribute INTEGER,
             ParentID VARCHAR, rb_local_deleted INTEGER);
         CREATE TABLE djmdSongSampler (ID VARCHAR, SamplerID VARCHAR, ContentID VARCHAR,
             TrackNo INTEGER, rb_local_deleted INTEGER);
         CREATE TABLE djmdSongTagList (ID VARCHAR, ContentID VARCHAR, TrackNo INTEGER,
             rb_local_deleted INTEGER);
         CREATE TABLE djmdStemCue (ID VARCHAR, CueID VARCHAR, MuteVocalFlag INTEGER,
             MuteInstFlag INTEGER, MuteBassFlag INTEGER, MuteDrumsFlag INTEGER,
             ActiveStemCue INTEGER, rb_local_deleted INTEGER);
         ALTER TABLE djmdCue ADD COLUMN ID VARCHAR;
         UPDATE djmdCue SET ID = 'cue-drop' WHERE Kind = 5;
         CREATE TABLE djmdMenuItems (ID VARCHAR, Class INTEGER, Name VARCHAR);
         CREATE TABLE djmdCategory (ID VARCHAR, MenuItemID VARCHAR, Seq INTEGER,
             Disable INTEGER, InfoOrder INTEGER, rb_local_deleted INTEGER);
         CREATE TABLE djmdSort (ID VARCHAR, MenuItemID VARCHAR, Seq INTEGER, Disable INTEGER,
             rb_local_deleted INTEGER);

         INSERT INTO djmdActiveCensor VALUES
           ('c1', '1', 30000, 32000, 0, NULL, 0),
           ('c2', '1', 40000, 41000, 1, NULL, 0),
           ('c3', '1', 50000, 51000, 0, NULL, 1),
           ('c4', '99', 1000, 2000, 0, NULL, 0);
         INSERT INTO djmdPlaylistIconColor VALUES ('i1', 'p', 7, 0), ('i2', 'f', 1, 0),
           ('i3', 'nope', 2, 0);
         INSERT INTO djmdHotCueBanklist VALUES
           ('b0', 0, 'Bank Root', 1, 'root', 0),
           ('b1', 1, 'Vocals', 0, 'b0', 0);
         INSERT INTO djmdSongHotCueBanklist VALUES
           ('h1', 'b1', '1', 1, 45739, -1, 3, 'Drop', 0),
           ('h2', 'b1', '1', 3, 280000, 287619, 0, NULL, 0),
           ('h3', 'b1', '1', 2, 1000, -1, 0, NULL, 1);
         INSERT INTO djmdSampler VALUES
           ('1', 1, 'Sampler Root', 3, 'root', 0),
           ('2', 1, 'All Samples', 5, '1', 0),
           ('3', 2, 'Capture', 6, '1', 0),
           ('k', 3, 'My Kits', 3, '1', 0),
           ('o', 1, 'One Shots', 2, 'k', 0);
         INSERT INTO djmdSongSampler VALUES ('s1', 'o', '2', 1, 0), ('s2', 'o', '1', 2, 0);
         INSERT INTO djmdSongTagList VALUES ('g1', '2', 1, 0), ('g2', '1', 2, 0);
         INSERT INTO djmdStemCue VALUES ('st1', 'cue-drop', 1, 0, 0, 1, 1, 0);
         INSERT INTO djmdMenuItems VALUES ('1', -128, 'GENRE'), ('2', -127, 'ARTIST'),
           ('25', -95, 'DEFAULT');
         INSERT INTO djmdCategory VALUES ('c1', '1', 0, 1, 99, 0), ('c2', '2', 1, 0, 2, 0);
         INSERT INTO djmdSort VALUES ('s1', '25', 1, 0, 0);",
    )
    .unwrap();
    path
}

#[test]
fn imports_censor_regions() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir_with_extras(root.path());
    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
    let report = run(&mut ctx, root.path(), &master, true);
    assert_eq!(report.censor_regions, 2, "dry run counts them");
    assert!(ctx.library.tracks(0, 10).unwrap().is_empty());

    let report = run(&mut ctx, root.path(), &master, false);
    assert_eq!(
        report.censor_regions, 2,
        "deleted rows and unknown tracks skipped"
    );
    let track = ctx.library.tracks(0, 10).unwrap()[0].id;
    // One made in TuneOx stays through a re-import.
    ctx.library
        .add_censor(track, 10_000_000, 11_000_000, false)
        .unwrap();
    run(&mut ctx, root.path(), &master, false);
    let censors: Vec<(i64, i64, bool)> = ctx
        .library
        .censors(track)
        .unwrap()
        .iter()
        .map(|c| (c.start_us, c.end_us, c.reverse))
        .collect();
    assert_eq!(
        censors,
        [
            (10_000_000, 11_000_000, false),
            (30_000_000, 32_000_000, true),
            (40_000_000, 41_000_000, false)
        ]
    );
}

#[test]
fn imports_hot_cue_bank_lists() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir_with_extras(root.path());
    let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
    let report = run(&mut ctx, root.path(), &master, false);
    assert_eq!(
        (report.hot_cue_bank_lists, report.hot_cue_bank_pads),
        (1, 2)
    );
    run(&mut ctx, root.path(), &master, false);
    let banks = ctx.library.hot_cue_banks().unwrap();
    assert_eq!(banks.len(), 1, "a re-import updates the bank it made");
    assert_eq!(banks[0].name, "Vocals");
    let pads: Vec<_> = banks[0]
        .cues
        .iter()
        .map(|c| (c.slot, c.start_us, c.end_us, c.color, c.comment.as_deref()))
        .collect();
    assert_eq!(
        pads,
        [
            (0, 45_739_000, None, Some(3), Some("Drop")),
            (2, 280_000_000, Some(287_619_000), None, None)
        ]
    );
}

#[test]
fn imports_the_other_rekordbox_7_tables() {
    let root = tempfile::tempdir().unwrap();
    let master = rekordbox_dir_with_extras(root.path());
    let library_path = root.path().join("tuneox/library.db");
    std::fs::create_dir_all(library_path.parent().unwrap()).unwrap();
    let mut ctx = Context::new(
        Library::open(&library_path).unwrap(),
        Some(library_path.clone()),
    );
    let report = run(&mut ctx, root.path(), &master, false);
    assert_eq!(report.playlist_colors, 2);
    assert_eq!(report.sampler_lists, 1);
    assert_eq!(report.tag_list_tracks, 2);
    assert_eq!(report.stem_cues, 1);
    assert!(report.browser_menus);

    let lib = &ctx.library;
    let playlists = lib.playlists().unwrap();
    let find = |name: &str| playlists.iter().find(|p| p.name == name).unwrap();
    assert_eq!(find("Gigs").color, Some(1));
    assert_eq!(find("10-9-26").color, Some(7));
    assert_eq!(find("Recent").color, None);
    // The sampler's lists, in a Sampler folder at the end.
    let sampler = find("Sampler");
    assert_eq!(sampler.kind, PlaylistKind::Folder);
    assert_eq!(sampler.parent_id, None);
    assert_eq!(find("My Kits").parent_id, Some(sampler.id));
    let one_shots = find("One Shots");
    assert_eq!(one_shots.parent_id, Some(find("My Kits").id));
    assert_eq!(lib.playlist_tracks(one_shots.id).unwrap().len(), 2);
    assert!(
        playlists
            .iter()
            .all(|p| p.name != "Capture" && p.name != "All Samples")
    );

    let titles: Vec<String> = lib
        .tag_list()
        .unwrap()
        .into_iter()
        .map(|id| lib.track(id).unwrap().unwrap().info.title)
        .collect();
    assert_eq!(titles, ["Missing", "Bulletproof"]);

    let bulletproof = lib
        .tracks(0, 10)
        .unwrap()
        .into_iter()
        .find(|t| t.info.title == "Bulletproof")
        .unwrap()
        .id;
    // Hot cue D (kind 5) mutes vocals and drums: vocals, drums, bass, other.
    assert_eq!(
        lib.stem_cue(bulletproof, 3).unwrap(),
        Some([0.0, 0.0, 1.0, 1.0])
    );

    let settings = crate::app_settings::read(&ctx).unwrap();
    assert_eq!(
        settings["rekordboxBrowser"],
        serde_json::json!({
            "categories": [{ "name": "ARTIST", "shown": true }, { "name": "GENRE", "shown": false }],
            "sort": [{ "name": "DEFAULT", "shown": true }]
        })
    );

    // Re-importing doesn't add the Tag List's tracks again.
    let report = run(&mut ctx, root.path(), &master, false);
    assert_eq!(report.tag_list_tracks, 0);
    assert_eq!(ctx.library.tag_list().unwrap().len(), 2);
}

#[test]
fn xml_import_copies_files_into_the_tuneox_folder() {
    use serde_json::json;
    let tmp = tempfile::tempdir().unwrap();
    let song = tmp.path().join("one.mp3");
    std::fs::write(&song, b"not really audio").unwrap();
    let xml = tmp.path().join("collection.xml");
    std::fs::write(
        &xml,
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<DJ_PLAYLISTS Version="1.0.0"><COLLECTION Entries="1">
  <TRACK TrackID="1" Name="One" Location="file://localhost{}"/>
</COLLECTION></DJ_PLAYLISTS>"#,
            song.display()
        ),
    )
    .unwrap();
    let music = tmp.path().join("TuneOx");
    let mut ctx = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
    ctx.music_folder = Some(music.clone());

    let report = crate::run_json(&mut ctx, "import_rekordbox_xml", json!({ "path": xml })).unwrap();
    assert_eq!(report["copied_into_tuneox"], 1, "{report}");
    let tracks = ctx.library.tracks(0, u32::MAX).unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(
        tracks[0].info.path,
        music
            .join("Collection")
            .join("one.mp3")
            .display()
            .to_string()
    );
    assert!(song.is_file(), "the original stays");

    // Again: nothing new to copy, no duplicate, and the track keeps its copy.
    let again = crate::run_json(&mut ctx, "import_rekordbox_xml", json!({ "path": xml })).unwrap();
    assert_eq!(again["copied_into_tuneox"], 0, "{again}");
    let tracks = ctx.library.tracks(0, u32::MAX).unwrap();
    assert_eq!(tracks.len(), 1);
    assert!(tracks[0].info.path.starts_with(&*music.to_string_lossy()));
}
