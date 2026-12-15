//! Reader for OneLibrary (`PIONEER/rekordbox/exportLibrary.db`, called
//! "Device Library Plus" inside rekordbox): the SQLCipher database newer
//! players read, beside the Device Library (`export.pdb`) older ones read.
//!
//! [`read`] gives the same [`DeviceLibrary`] shape as `pdb::read`;
//! [`merge`] folds both formats on one stick into one view, matching tracks by
//! their path on the stick (both formats point at the same `/Contents/…`).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::keys::{self, MissingKey};
use crate::pdb::{DeviceLibrary, PdbPlaylist, PdbTrack};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    MissingKey(#[from] MissingKey),
    #[error("could not read OneLibrary: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// IDs given to things only OneLibrary has start here, clear of the Device
/// Library's own IDs (which the stick edit commands use).
pub const ONLY_ONELIBRARY: u32 = 1 << 24;

/// Which format(s) a playlist or history was found in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Both,
    DeviceLibrary,
    OneLibrary,
}

/// Reads a stick's OneLibrary. The file is copied first (with a `-wal` a
/// player left beside it), so the stick is never written to and recent
/// player changes are seen.
pub fn read(path: impl AsRef<Path>) -> Result<DeviceLibrary> {
    let path = path.as_ref();
    let copy = tempfile::tempdir()?;
    let db = copy.path().join("exportLibrary.db");
    std::fs::copy(path, &db)?;
    for side in ["-wal", "-shm"] {
        let from = path.with_file_name(format!("exportLibrary.db{side}"));
        if from.is_file() {
            std::fs::copy(&from, copy.path().join(format!("exportLibrary.db{side}")))?;
        }
    }
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.pragma_update(None, "key", keys::onelibrary()?)?;
    read_conn(&conn)
}

fn read_conn(conn: &Connection) -> Result<DeviceLibrary> {
    let names = |table: &str| -> Result<HashMap<i64, String>> {
        let mut stmt = conn.prepare(&format!("SELECT {table}_id, name FROM {table}"))?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?)))?;
        Ok(rows
            .filter_map(|r| r.ok())
            .filter_map(|(id, name)| Some((id, name?)))
            .filter(|(_, name)| !name.is_empty())
            .collect())
    };
    let (artists, albums, genres, labels, keys) = (
        names("artist")?,
        names("album")?,
        names("genre")?,
        names("label")?,
        names("key")?,
    );
    let name =
        |map: &HashMap<i64, String>, id: Option<i64>| id.and_then(|id| map.get(&id).cloned());

    let mut stmt = conn.prepare(
        "SELECT content_id, title, artist_id_artist, album_id, genre_id, label_id,
                artist_id_remixer, key_id, djComment, bpmx100, length, rating, color_id,
                samplingRate, bitDepth, bitrate, fileSize, releaseYear, trackNo,
                djPlayCount, dateAdded, path, analysisDataFilePath,
                (SELECT path FROM image WHERE image.image_id = content.image_id)
         FROM content ORDER BY content_id",
    )?;
    let tracks = stmt
        .query_map([], |r| {
            Ok(PdbTrack {
                id: r.get(0)?,
                title: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                artist: name(&artists, r.get(2)?),
                album: name(&albums, r.get(3)?),
                genre: name(&genres, r.get(4)?),
                label: name(&labels, r.get(5)?),
                remixer: name(&artists, r.get(6)?),
                key: name(&keys, r.get(7)?),
                comment: r.get::<_, Option<String>>(8)?.filter(|c| !c.is_empty()),
                bpm: r
                    .get::<_, Option<i64>>(9)?
                    .filter(|&b| b > 0)
                    .map(|b| b as f64 / 100.0),
                duration_secs: r.get::<_, Option<u32>>(10)?.unwrap_or(0),
                rating: r.get::<_, Option<u8>>(11)?.unwrap_or(0),
                color: r.get::<_, Option<u8>>(12)?.unwrap_or(0),
                sample_rate: r.get::<_, Option<u32>>(13)?.unwrap_or(0),
                bit_depth: r.get::<_, Option<u16>>(14)?.unwrap_or(0),
                bitrate: r.get::<_, Option<u32>>(15)?.unwrap_or(0),
                file_size: r.get::<_, Option<u32>>(16)?.unwrap_or(0),
                year: r.get::<_, Option<u16>>(17)?.unwrap_or(0),
                track_number: r.get::<_, Option<u32>>(18)?.unwrap_or(0),
                play_count: r.get::<_, Option<u16>>(19)?.unwrap_or(0),
                date_added: r.get::<_, Option<String>>(20)?.filter(|d| !d.is_empty()),
                path: r.get::<_, Option<String>>(21)?.unwrap_or_default(),
                analysis_path: r.get::<_, Option<String>>(22)?.filter(|p| !p.is_empty()),
                artwork_path: r.get::<_, Option<String>>(23)?.filter(|p| !p.is_empty()),
                unknown_14: 0,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let lists = |list: &str, entries: &str| -> Result<Vec<PdbPlaylist>> {
        let mut members: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut stmt = conn.prepare(&format!(
            "SELECT {list}_id, content_id FROM {entries} ORDER BY {list}_id, sequenceNo"
        ))?;
        for row in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (list_id, track): (u32, u32) = row?;
            members.entry(list_id).or_default().push(track);
        }
        let mut stmt = conn.prepare(&format!(
            "SELECT {list}_id, {list}_id_parent, sequenceNo, name, attribute FROM {list}
             ORDER BY {list}_id_parent, sequenceNo"
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok(PdbPlaylist {
                id: r.get(0)?,
                parent_id: r.get::<_, Option<u32>>(1)?.unwrap_or(0),
                sort_order: r.get::<_, Option<u32>>(2)?.unwrap_or(0),
                name: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                // As in master.db: 1 is a folder.
                is_folder: r.get::<_, Option<i64>>(4)? == Some(1),
                track_ids: vec![],
            })
        })?;
        let mut out = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        for p in &mut out {
            p.track_ids = members.remove(&p.id).unwrap_or_default();
        }
        Ok(out)
    };
    Ok(DeviceLibrary {
        tracks,
        playlists: lists("playlist", "playlist_content")?,
        histories: lists("history", "history_content")?,
    })
}

/// The two formats on one stick as one library, plus where each playlist
/// and history was found.
pub struct Merged {
    pub library: DeviceLibrary,
    pub playlists: HashMap<u32, Found>,
    pub histories: HashMap<u32, Found>,
}

/// Folds `one` (OneLibrary) into `device` (Device Library). Tracks match by
/// path. A playlist matches by name under the same (matched) parent; one with
/// the same name but different tracks is shown twice, the OneLibrary copy
/// named "… (newer players)". Everything OneLibrary alone has gets an ID from
/// [`ONLY_ONELIBRARY`] up; Device Library IDs are unchanged.
pub fn merge(device: DeviceLibrary, one: DeviceLibrary) -> Merged {
    let mut library = device;
    let by_path: HashMap<String, u32> = library
        .tracks
        .iter()
        .map(|t| (t.path.to_lowercase(), t.id))
        .collect();
    // OneLibrary content ID → merged track ID.
    let mut track_id: HashMap<u32, u32> = HashMap::new();
    for mut t in one.tracks {
        let content = t.id;
        let id = match by_path.get(&t.path.to_lowercase()) {
            Some(&id) => id,
            None => {
                t.id = ONLY_ONELIBRARY + content;
                library.tracks.push(t);
                ONLY_ONELIBRARY + content
            }
        };
        track_id.insert(content, id);
    }
    let map_tracks = |ids: &[u32]| -> Vec<u32> {
        ids.iter()
            .filter_map(|id| track_id.get(id).copied())
            .collect()
    };

    let fold = |mine: &mut Vec<PdbPlaylist>, theirs: Vec<PdbPlaylist>| {
        let mut found: HashMap<u32, Found> =
            mine.iter().map(|p| (p.id, Found::DeviceLibrary)).collect();
        let taken: HashSet<u32> = mine.iter().map(|p| p.id).collect();
        let mut id_of: HashMap<u32, u32> = HashMap::from([(0, 0)]);
        let mut pending = theirs;
        loop {
            let (ready, rest): (Vec<_>, Vec<_>) = pending
                .into_iter()
                .partition(|p| id_of.contains_key(&p.parent_id));
            pending = rest;
            if ready.is_empty() {
                break;
            }
            for p in ready {
                let (theirs_id, parent) = (p.id, id_of[&p.parent_id]);
                let tracks = map_tracks(&p.track_ids);
                let same = mine.iter().find(|m| {
                    m.parent_id == parent && m.name == p.name && m.is_folder == p.is_folder
                });
                if let Some(m) = same.filter(|m| m.is_folder || m.track_ids == tracks) {
                    found.insert(m.id, Found::Both);
                    id_of.insert(theirs_id, m.id);
                    continue;
                }
                let id = ONLY_ONELIBRARY + theirs_id;
                debug_assert!(!taken.contains(&id));
                let name = match same {
                    Some(_) => format!("{} (newer players)", p.name),
                    None => p.name,
                };
                mine.push(PdbPlaylist {
                    id,
                    parent_id: parent,
                    name,
                    track_ids: tracks,
                    ..p
                });
                found.insert(id, Found::OneLibrary);
                id_of.insert(theirs_id, id);
            }
        }
        // Parents that never resolved (missing, or a loop): top level.
        for p in pending {
            let id = ONLY_ONELIBRARY + p.id;
            let track_ids = map_tracks(&p.track_ids);
            mine.push(PdbPlaylist {
                id,
                parent_id: 0,
                track_ids,
                ..p
            });
            found.insert(id, Found::OneLibrary);
        }
        found
    };
    let playlists = fold(&mut library.playlists, one.playlists);
    let histories = fold(&mut library.histories, one.histories);
    Merged {
        library,
        playlists,
        histories,
    }
}

// ---- Writing ----

/// The tables rekordbox 7.3 writes (`exportLibrary.db` from a 7.3 export).
const SCHEMA: &str = "
CREATE TABLE content(content_id integer primary key, title varchar, titleForSearch varchar, subtitle varchar, bpmx100 integer, length integer, trackNo integer, discNo integer, artist_id_artist integer, artist_id_remixer integer, artist_id_originalArtist integer, artist_id_composer integer, artist_id_lyricist integer, album_id integer, genre_id integer, label_id integer, key_id integer, color_id integer, image_id integer, djComment varchar, rating integer, releaseYear integer, releaseDate varchar, dateCreated varchar, dateAdded varchar, path varchar, fileName varchar, fileSize integer, fileType integer, bitrate integer, bitDepth integer, samplingRate integer, isrc varchar, djPlayCount integer, isHotCueAutoLoadOn integer, isKuvoDeliverStatusOn integer, kuvoDeliveryComment varchar, masterDbId integer, masterContentId integer, analysisDataFilePath varchar, analysedBits integer, contentLink integer, hasModified integer, cueUpdateCount integer, analysisDataUpdateCount integer, informationUpdateCount integer);
CREATE TABLE genre(genre_id integer primary key, name varchar);
CREATE TABLE artist(artist_id integer primary key, name varchar, nameForSearch varchar);
CREATE TABLE album(album_id integer primary key, name varchar, artist_id integer, image_id integer, isComplation integer, nameForSearch varchar);
CREATE TABLE label(label_id integer primary key, name varchar);
CREATE TABLE key(key_id integer primary key, name varchar);
CREATE TABLE color(color_id integer primary key, name varchar);
CREATE TABLE playlist(playlist_id integer primary key, sequenceNo integer, name varchar, image_id integer, attribute integer, playlist_id_parent integer);
CREATE TABLE playlist_content(playlist_id integer, content_id integer, sequenceNo integer);
CREATE TABLE hotCueBankList(hotCueBankList_id integer primary key, sequenceNo integer, name varchar, image_id integer, attribute integer, hotCueBankList_id_parent integer);
CREATE TABLE hotCueBankList_cue(hotCueBankList_id integer, cue_id integer, sequenceNo integer);
CREATE TABLE history(history_id integer primary key, sequenceNo integer, name varchar, attribute integer, history_id_parent integer);
CREATE TABLE history_content(history_id integer, content_id integer, sequenceNo integer);
CREATE TABLE image(image_id integer primary key, path varchar);
CREATE TABLE cue(cue_id integer primary key, content_id integer, kind integer, colorTableIndex integer, cueComment varchar, isActiveLoop integer, beatLoopNumerator integer, beatLoopDenominator integer, inUsec integer, outUsec integer, in150FramePerSec integer, out150FramePerSec integer, inMpegFrameNumber integer, outMpegFrameNumber integer, inMpegAbs integer, outMpegAbs integer, inDecodingStartFramePosition integer, outDecodingStartFramePosition integer, inFileOffsetInBlock integer, OutFileOffsetInBlock integer, inNumberOfSampleInBlock integer, outNumberOfSampleInBlock integer);
CREATE TABLE menuItem(menuItem_id integer primary key, kind integer, name varchar);
CREATE TABLE category(category_id integer primary key, menuItem_id integer, sequenceNo integer, isVisible integer);
CREATE TABLE sort(sort_id integer primary key, menuItem_id integer, sequenceNo integer, isVisible integer, isSelectedAsSubColumn integer);
CREATE TABLE property(deviceName varchar, dbVersion varchar, numberOfContents integer, createdDate varchar, backGroundColorType integer, myTagMasterDBID integer, appName varchar, appVersion varchar);
CREATE TABLE recommendedLike(content_id_1 integer, content_id_2 integer, rating integer, createdDate integer);
CREATE TABLE myTag(myTag_id integer primary key, sequenceNo integer, name varchar, attribute integer, myTag_id_parent integer);
CREATE TABLE myTag_content(myTag_id integer, content_id integer);
CREATE INDEX index_playlist_content_playlist_id on playlist_content(playlist_id);
CREATE INDEX index_myTag_content_myTag_id on myTag_content(myTag_id);
CREATE INDEX index_myTag_content_content_id on myTag_content(content_id);
CREATE INDEX index_hotCueBankList_cue_hotCueBankList_id on hotCueBankList_cue(hotCueBankList_id);
";

/// The players' browse menu, as rekordbox writes it: (id, kind, name).
/// Names are wrapped in U+FFFA … U+FFFB, which players translate.
const MENU: [(i64, i64, &str); 27] = [
    (1, 128, "GENRE"),
    (2, 129, "ARTIST"),
    (3, 130, "ALBUM"),
    (4, 131, "TRACK"),
    (5, 133, "BPM"),
    (6, 134, "RATING"),
    (7, 135, "YEAR"),
    (8, 136, "REMIXER"),
    (9, 137, "LABEL"),
    (10, 138, "ORIGINAL ARTIST"),
    (11, 139, "KEY"),
    (12, 141, "CUE"),
    (13, 142, "COLOR"),
    (14, 146, "TIME"),
    (15, 147, "BITRATE"),
    (16, 148, "FILE NAME"),
    (17, 132, "PLAYLIST"),
    (18, 152, "HOT CUE BANK"),
    (19, 149, "HISTORY"),
    (20, 145, "SEARCH"),
    (21, 150, "COMMENTS"),
    (22, 140, "DATE ADDED"),
    (23, 151, "DJ PLAY COUNT"),
    (24, 144, "FOLDER"),
    (25, 161, "DEFAULT"),
    (26, 162, "ALPHABET"),
    (27, 170, "MATCHING"),
];
/// Top-level categories: (id, menu item, order, visible).
const CATEGORY: [(i64, i64, i64, i64); 22] = [
    (1, 1, 0, 0),
    (2, 2, 1, 1),
    (3, 3, 2, 1),
    (4, 4, 3, 1),
    (5, 17, 5, 1),
    (6, 5, 0, 0),
    (7, 6, 0, 0),
    (8, 7, 0, 0),
    (9, 8, 0, 0),
    (10, 9, 0, 0),
    (11, 10, 0, 0),
    (12, 11, 4, 1),
    (15, 13, 0, 0),
    (17, 24, 9, 1),
    (18, 20, 7, 1),
    (19, 14, 0, 0),
    (20, 15, 0, 0),
    (21, 16, 0, 0),
    (22, 19, 6, 1),
    (23, 18, 0, 0),
    (26, 27, 8, 1),
    (27, 22, 10, 0),
];
/// Sort columns: (id, menu item, order, visible).
const SORT: [(i64, i64, i64, i64); 17] = [
    (0, 25, 1, 1),
    (1, 26, 2, 1),
    (2, 2, 3, 1),
    (3, 3, 4, 1),
    (4, 5, 5, 1),
    (5, 6, 6, 1),
    (6, 1, 0, 0),
    (7, 21, 0, 0),
    (8, 14, 0, 0),
    (9, 8, 0, 0),
    (10, 9, 0, 0),
    (11, 10, 0, 0),
    (12, 11, 7, 1),
    (13, 15, 0, 0),
    (15, 13, 0, 0),
    (16, 23, 0, 0),
    (17, 22, 0, 0),
];
const COLORS: [&str; 8] = [
    "Pink", "Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple",
];

/// Writes a fresh OneLibrary at `path` from `lib`, keeping its track and
/// playlist IDs (so it matches an `export.pdb` written from the same plan).
pub fn write(path: impl AsRef<Path>, lib: &DeviceLibrary) -> Result<()> {
    let key = keys::onelibrary()?;
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("exportLibrary.db");
    {
        let mut conn = Connection::open(&db)?;
        conn.pragma_update(None, "key", key)?;
        conn.pragma_update(None, "journal_mode", "DELETE")?;
        let tx = conn.transaction()?;
        tx.execute_batch(SCHEMA)?;
        for (id, kind, name) in MENU {
            tx.execute(
                "INSERT INTO menuItem VALUES (?1, ?2, ?3)",
                (id, kind, format!("\u{fffa}{name}\u{fffb}")),
            )?;
        }
        for row in CATEGORY {
            tx.execute("INSERT INTO category VALUES (?1, ?2, ?3, ?4)", row)?;
        }
        for (id, item, order, visible) in SORT {
            tx.execute(
                "INSERT INTO sort VALUES (?1, ?2, ?3, ?4, 0)",
                (id, item, order, visible),
            )?;
        }
        for (n, name) in COLORS.iter().enumerate() {
            tx.execute("INSERT INTO color VALUES (?1, ?2)", (n as i64 + 1, name))?;
        }
        tx.execute(
            "INSERT INTO property VALUES ('', '1000', ?1, ?2, 0, 0, 'TuneOx', ?3)",
            (
                lib.tracks.len() as i64,
                crate::pdb_write::today(),
                env!("CARGO_PKG_VERSION"),
            ),
        )?;
        for t in &lib.tracks {
            insert_track(&tx, t.id as i64, t)?;
        }
        for p in &lib.playlists {
            insert_list(&tx, "playlist", p, &p.track_ids)?;
        }
        for h in &lib.histories {
            insert_list(&tx, "history", h, &h.track_ids)?;
        }
        tx.commit()?;
    }
    put(&db, path.as_ref())
}

/// Copies a finished database onto the stick: beside the target first, then
/// renamed over it, so a pulled stick never has half a file. Any `-wal` or
/// `-shm` beside the old file is stale once it's replaced.
fn put(db: &Path, path: &Path) -> Result<()> {
    let tmp = path.with_extension("db.tuneox-tmp");
    std::fs::copy(db, &tmp)?;
    std::fs::rename(&tmp, path)?;
    for side in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(path.with_file_name(format!("exportLibrary.db{side}")));
    }
    Ok(())
}

/// The ID of `name` in a lookup table (genre, artist, …), adding it if new.
/// Empty or missing names are 0, as rekordbox writes them.
fn name_id(conn: &Connection, table: &str, name: Option<&str>) -> Result<i64> {
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return Ok(0);
    };
    let found = conn.query_row(
        &format!("SELECT {table}_id FROM {table} WHERE name = ?1"),
        [name],
        |r| r.get(0),
    );
    match found {
        Ok(id) => Ok(id),
        Err(rusqlite::Error::QueryReturnedNoRows) => {
            conn.execute(&format!("INSERT INTO {table} (name) VALUES (?1)"), [name])?;
            let id = conn.last_insert_rowid();
            if table == "artist" || table == "album" {
                conn.execute(
                    &format!("UPDATE {table} SET nameForSearch = '' WHERE {table}_id = ?1"),
                    [id],
                )?;
            }
            if table == "album" {
                conn.execute(
                    "UPDATE album SET artist_id = 0, image_id = 0, isComplation = 0 WHERE album_id = ?1",
                    [id],
                )?;
            }
            Ok(id)
        }
        Err(e) => Err(e.into()),
    }
}

fn insert_track(conn: &Connection, id: i64, t: &PdbTrack) -> Result<()> {
    let image = match &t.artwork_path {
        // One row per image, shared by its tracks, as rekordbox writes it.
        Some(p) => match conn
            .query_row("SELECT image_id FROM image WHERE path = ?1", [p], |r| {
                r.get(0)
            })
            .optional()?
        {
            Some(id) => id,
            None => {
                conn.execute("INSERT INTO image (path) VALUES (?1)", [p])?;
                conn.last_insert_rowid()
            }
        },
        None => 0,
    };
    let file_name = t.path.rsplit('/').next().unwrap_or_default();
    let date = t.date_added.clone().unwrap_or_default();
    conn.execute(
        "INSERT INTO content VALUES (
            ?1, ?2, '', '', ?3, ?4, ?5, 0, ?6, ?7, 0, 0, 0, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
            ?15, ?16, '', ?17, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, '', ?25, 1, 0, '',
            0, 0, ?26, ?27, 0, 0, 0, 0, 0)",
        rusqlite::params![
            id,
            t.title,
            t.bpm.map_or(0, |b| (b * 100.0).round() as i64),
            t.duration_secs,
            t.track_number,
            name_id(conn, "artist", t.artist.as_deref())?,
            name_id(conn, "artist", t.remixer.as_deref())?,
            name_id(conn, "album", t.album.as_deref())?,
            name_id(conn, "genre", t.genre.as_deref())?,
            name_id(conn, "label", t.label.as_deref())?,
            name_id(conn, "key", t.key.as_deref())?,
            t.color,
            image,
            t.comment.clone().unwrap_or_default(),
            t.rating,
            t.year,
            date,
            t.path,
            file_name,
            t.file_size,
            crate::pdb_write::file_type(&t.path),
            t.bitrate,
            t.bit_depth,
            t.sample_rate,
            t.play_count,
            t.analysis_path.clone().unwrap_or_default(),
            // ponytail: rekordbox's value for analysed tracks; its bits
            // aren't decoded. Check on a newer player.
            if t.analysis_path.is_some() { 41 } else { 0 },
        ],
    )?;
    Ok(())
}

/// Adds a playlist (or history) row and its tracks, which are content IDs.
fn insert_list(conn: &Connection, table: &str, p: &PdbPlaylist, content: &[u32]) -> Result<()> {
    let image = if table == "playlist" {
        ", image_id"
    } else {
        ""
    };
    let zero = if table == "playlist" { ", 0" } else { "" };
    conn.execute(
        &format!(
            "INSERT INTO {table} ({table}_id, sequenceNo, name{image}, attribute, {table}_id_parent)
             VALUES (?1, ?2, ?3{zero}, ?4, ?5)"
        ),
        (p.id, p.sort_order, &p.name, p.is_folder as i64, p.parent_id),
    )?;
    for (n, c) in content.iter().enumerate() {
        conn.execute(
            &format!("INSERT INTO {table}_content VALUES (?1, ?2, ?3)"),
            (p.id, c, n as i64 + 1),
        )?;
    }
    Ok(())
}

/// Carries a playlist edit made to `export.pdb` (`before` → `after`) over to
/// the stick's OneLibrary at `path`, in place (atomically).
///
/// Playlists that are the same in both formats (same ID, name, parent and
/// tracks; rekordbox and TuneOx give both formats the same playlist IDs) are
/// replaced by `after`'s, and playlists the edit created are added. The rest
/// stay as they are: playlists only in OneLibrary (e.g. made on a newer
/// player) are kept, renumbered if an edit now needs their ID, and ones only
/// in the Device Library stay there.
/// Tracks match by path; ones new to OneLibrary are added.
/// Removes the tracks with these stick paths (as the Device Library has
/// them) from the stick's OneLibrary at `path`, with their playlist
/// entries, cues and My Tags, in place.
pub fn remove_tracks(path: impl AsRef<Path>, paths: &[String]) -> Result<()> {
    edit_copy(path.as_ref(), |conn| {
        let tx = conn.transaction()?;
        for p in paths {
            let ids = "(SELECT content_id FROM content WHERE lower(path) = lower(?1))";
            for table in [
                "playlist_content",
                "history_content",
                "cue",
                "myTag_content",
            ] {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE content_id IN {ids}"),
                    [p],
                )?;
            }
            tx.execute("DELETE FROM content WHERE lower(path) = lower(?1)", [p])?;
        }
        tx.execute(
            "UPDATE property SET numberOfContents = (SELECT count(*) FROM content)",
            [],
        )?;
        tx.commit()?;
        Ok(())
    })
}

/// Carries changed tags, BPM and analysis paths (before, after) over to the
/// stick's OneLibrary at `path`, in place. Tracks match by path; only the
/// fields that differ are written, and tracks it doesn't have are skipped.
pub fn update_tracks(path: impl AsRef<Path>, changed: &[(PdbTrack, PdbTrack)]) -> Result<()> {
    use rusqlite::types::Value;
    edit_copy(path.as_ref(), |conn| {
        let tx = conn.transaction()?;
        for (old, t) in changed {
            let mut set: Vec<(&str, Value)> = Vec::new();
            for (column, table, was, now) in [
                ("artist_id_artist", "artist", &old.artist, &t.artist),
                ("artist_id_remixer", "artist", &old.remixer, &t.remixer),
                ("album_id", "album", &old.album, &t.album),
                ("genre_id", "genre", &old.genre, &t.genre),
                ("label_id", "label", &old.label, &t.label),
                ("key_id", "key", &old.key, &t.key),
            ] {
                if was != now {
                    set.push((column, name_id(&tx, table, now.as_deref())?.into()));
                }
            }
            for (column, was, now) in [
                ("title", Some(&old.title), Some(&t.title)),
                ("djComment", old.comment.as_ref(), t.comment.as_ref()),
                (
                    "analysisDataFilePath",
                    old.analysis_path.as_ref(),
                    t.analysis_path.as_ref(),
                ),
            ] {
                if was != now {
                    set.push((column, now.cloned().unwrap_or_default().into()));
                }
            }
            let centi = |b: Option<f64>| b.map_or(0, |b| (b * 100.0).round() as i64);
            for (column, was, now) in [
                ("bpmx100", centi(old.bpm), centi(t.bpm)),
                ("trackNo", old.track_number as i64, t.track_number as i64),
                ("releaseYear", old.year as i64, t.year as i64),
                ("rating", old.rating as i64, t.rating as i64),
                ("color_id", old.color as i64, t.color as i64),
                // See `insert_track`.
                (
                    "analysedBits",
                    if old.analysis_path.is_some() { 41 } else { 0 },
                    if t.analysis_path.is_some() { 41 } else { 0 },
                ),
            ] {
                if was != now {
                    set.push((column, now.into()));
                }
            }
            if set.is_empty() {
                continue;
            }
            let columns: Vec<String> = set.iter().map(|(c, _)| format!("{c} = ?")).collect();
            let values = set
                .into_iter()
                .map(|(_, v)| v)
                .chain([Value::from(t.path.clone())]);
            tx.execute(
                &format!(
                    "UPDATE content SET {} WHERE lower(path) = lower(?)",
                    columns.join(", ")
                ),
                rusqlite::params_from_iter(values),
            )?;
        }
        tx.commit()?;
        Ok(())
    })
}

/// Edits a copy of the stick's OneLibrary at `path` (keyed, with a player's
/// -wal folded in), then puts it back atomically.
fn edit_copy(path: &Path, f: impl FnOnce(&mut Connection) -> Result<()>) -> Result<()> {
    let key = keys::onelibrary()?;
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("exportLibrary.db");
    std::fs::copy(path, &db)?;
    let wal = path.with_file_name("exportLibrary.db-wal");
    if wal.is_file() {
        std::fs::copy(&wal, dir.path().join("exportLibrary.db-wal"))?;
    }
    // Copies keep the stick file's permissions, which may be read-only.
    for f in std::fs::read_dir(dir.path())?.flatten() {
        let mut perms = f.metadata()?.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(f.path(), perms)?;
    }
    {
        let mut conn = Connection::open(&db)?;
        conn.pragma_update(None, "key", key)?;
        // Folds a player's -wal in and writes one self-contained file.
        conn.pragma_update(None, "journal_mode", "DELETE")?;
        f(&mut conn)?;
    }
    put(&db, path)
}

pub fn sync_playlists(
    path: impl AsRef<Path>,
    before: &DeviceLibrary,
    after: &DeviceLibrary,
) -> Result<()> {
    edit_copy(path.as_ref(), |conn| {
        let one = read_conn(conn)?;
        let tx = conn.transaction()?;

        let path_of = |lib: &DeviceLibrary| -> HashMap<u32, String> {
            lib.tracks
                .iter()
                .map(|t| (t.id, t.path.to_lowercase()))
                .collect()
        };
        let (one_paths, before_paths) = (path_of(&one), path_of(before));
        let paths = |ids: &[u32], of: &HashMap<u32, String>| -> Vec<Option<String>> {
            ids.iter().map(|id| of.get(id).cloned()).collect()
        };
        let mirrored: HashSet<u32> = one
            .playlists
            .iter()
            .filter(|o| {
                before.playlists.iter().any(|b| {
                    b.id == o.id
                        && b.name == o.name
                        && b.parent_id == o.parent_id
                        && b.is_folder == o.is_folder
                        && paths(&b.track_ids, &before_paths) == paths(&o.track_ids, &one_paths)
                })
            })
            .map(|p| p.id)
            .collect();
        for id in &mirrored {
            tx.execute("DELETE FROM playlist WHERE playlist_id = ?1", [id])?;
            tx.execute("DELETE FROM playlist_content WHERE playlist_id = ?1", [id])?;
        }
        // What goes over: playlists that were the same in both, and new ones.
        let carried: Vec<&PdbPlaylist> = after
            .playlists
            .iter()
            .filter(|p| mirrored.contains(&p.id) || !before.playlists.iter().any(|b| b.id == p.id))
            .collect();
        // OneLibrary-only playlists in the way of an ID the edit uses.
        let mut next: u32 = one
            .playlists
            .iter()
            .chain(&after.playlists)
            .map(|p| p.id)
            .max()
            .unwrap_or(0)
            + 1;
        for p in &carried {
            if one.playlists.iter().any(|o| o.id == p.id) && !mirrored.contains(&p.id) {
                for sql in [
                    "UPDATE playlist SET playlist_id = ?2 WHERE playlist_id = ?1",
                    "UPDATE playlist SET playlist_id_parent = ?2 WHERE playlist_id_parent = ?1",
                    "UPDATE playlist_content SET playlist_id = ?2 WHERE playlist_id = ?1",
                ] {
                    tx.execute(sql, (p.id, next))?;
                }
                next += 1;
            }
        }
        // Content IDs for the carried tracks, adding the ones OneLibrary lacks.
        let mut content: HashMap<String, u32> =
            one_paths.into_iter().map(|(id, p)| (p, id)).collect();
        let mut next_content = one.tracks.iter().map(|t| t.id).max().unwrap_or(0) + 1;
        let mut added = false;
        let by_id: HashMap<u32, &PdbTrack> = after.tracks.iter().map(|t| (t.id, t)).collect();
        for p in &carried {
            let mut tracks = Vec::with_capacity(p.track_ids.len());
            for t in p.track_ids.iter().filter_map(|t| by_id.get(t)) {
                let key = t.path.to_lowercase();
                let id = match content.get(&key) {
                    Some(&id) => id,
                    None => {
                        insert_track(&tx, next_content as i64, t)?;
                        content.insert(key, next_content);
                        added = true;
                        next_content += 1;
                        next_content - 1
                    }
                };
                tracks.push(id);
            }
            insert_list(&tx, "playlist", p, &tracks)?;
        }
        // A OneLibrary-only playlist whose folder was deleted: top level.
        tx.execute(
            "UPDATE playlist SET playlist_id_parent = 0 WHERE playlist_id_parent != 0
             AND playlist_id_parent NOT IN (SELECT playlist_id FROM playlist)",
            [],
        )?;
        if added {
            tx.execute(
                "UPDATE property SET numberOfContents = (SELECT count(*) FROM content)",
                [],
            )?;
        }
        tx.commit()?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: u32, path: &str) -> PdbTrack {
        PdbTrack {
            id,
            title: path.into(),
            path: path.into(),
            ..Default::default()
        }
    }
    fn list(id: u32, parent_id: u32, name: &str, folder: bool, tracks: &[u32]) -> PdbPlaylist {
        PdbPlaylist {
            id,
            parent_id,
            sort_order: id,
            name: name.into(),
            is_folder: folder,
            track_ids: tracks.to_vec(),
        }
    }

    #[test]
    fn merges_both_formats_by_path_and_name() {
        // Device Library: tracks 1, 2; folder Sets > Warmup [1, 2]; Old [1].
        let device = DeviceLibrary {
            tracks: vec![track(1, "/Contents/a.mp3"), track(2, "/Contents/b.mp3")],
            playlists: vec![
                list(1, 0, "Sets", true, &[]),
                list(2, 1, "Warmup", false, &[1, 2]),
                list(3, 0, "Old", false, &[1]),
            ],
            histories: vec![list(1, 0, "HISTORY 001", false, &[2])],
        };
        // OneLibrary (its own IDs): same two tracks plus c; Sets > Warmup
        // matches; Old has other tracks; New and a history are only here.
        let one = DeviceLibrary {
            tracks: vec![
                track(10, "/Contents/B.mp3"),
                track(11, "/Contents/a.mp3"),
                track(12, "/Contents/c.mp3"),
            ],
            playlists: vec![
                list(5, 0, "Sets", true, &[]),
                list(6, 5, "Warmup", false, &[11, 10]),
                list(7, 0, "Old", false, &[12]),
                list(8, 0, "New", false, &[12, 10]),
            ],
            histories: vec![
                list(1, 0, "HISTORY 001", false, &[10]),
                list(2, 0, "HISTORY 002", false, &[12]),
            ],
        };
        let m = merge(device, one);
        let c = ONLY_ONELIBRARY + 12;
        assert_eq!(
            m.library.tracks.iter().map(|t| t.id).collect::<Vec<_>>(),
            [1, 2, c]
        );
        let names: Vec<_> = m
            .library
            .playlists
            .iter()
            .map(|p| {
                (
                    p.name.as_str(),
                    p.parent_id,
                    p.track_ids.clone(),
                    m.playlists[&p.id],
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                ("Sets", 0, vec![], Found::Both),
                ("Warmup", 1, vec![1, 2], Found::Both),
                ("Old", 0, vec![1], Found::DeviceLibrary),
                ("Old (newer players)", 0, vec![c], Found::OneLibrary),
                ("New", 0, vec![c, 2], Found::OneLibrary),
            ]
        );
        let histories: Vec<_> = m
            .library
            .histories
            .iter()
            .map(|h| (h.name.as_str(), h.track_ids.clone(), m.histories[&h.id]))
            .collect();
        assert_eq!(
            histories,
            [
                ("HISTORY 001", vec![2], Found::Both),
                ("HISTORY 002", vec![c], Found::OneLibrary),
            ]
        );
    }

    /// Real sticks copied to `.re/fixtures/` (never committed), read with
    /// the key from `.keys.env`; skipped when either is absent. Some have
    /// formats that drifted apart (different tracks and playlists in each);
    /// the merge keeps everything from both and adds nothing when they agree.
    #[test]
    fn real_sticks_merge_both_formats_if_present() {
        if keys::onelibrary().is_err() {
            return;
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.re/fixtures");
        let sticks = std::fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path());
        for dir in sticks.map(|s| s.join("PIONEER/rekordbox")) {
            if !dir.join("exportLibrary.db").is_file() || !dir.join("export.pdb").is_file() {
                continue;
            }
            let device = crate::pdb::read(dir.join("export.pdb")).unwrap();
            let one = read(dir.join("exportLibrary.db")).unwrap();
            let paths = |l: &DeviceLibrary| -> HashSet<String> {
                l.tracks.iter().map(|t| t.path.to_lowercase()).collect()
            };
            let all = &paths(&device) | &paths(&one);
            let same = (device.tracks.len(), device.playlists.len())
                == (one.tracks.len(), one.playlists.len())
                && paths(&device) == paths(&one);
            let (device_ids, device_lists): (Vec<u32>, Vec<u32>) = (
                device.tracks.iter().map(|t| t.id).collect(),
                device.playlists.iter().map(|p| p.id).collect(),
            );
            let one_lists = one.playlists.len();
            let m = merge(device, one);
            assert_eq!(paths(&m.library), all, "{}", dir.display());
            assert_eq!(
                m.library.tracks.len(),
                all.len(),
                "one track per file: {}",
                dir.display()
            );
            assert!(
                device_ids
                    .iter()
                    .all(|id| m.library.tracks.iter().any(|t| t.id == *id))
            );
            assert!(device_lists.iter().all(|id| m.playlists.contains_key(id)));
            assert!(m.library.playlists.len() >= device_lists.len().max(one_lists));
            if same {
                assert!(
                    m.playlists
                        .values()
                        .chain(m.histories.values())
                        .all(|f| *f == Found::Both),
                    "formats agree, so nothing is only in one: {}",
                    dir.display()
                );
            }
        }
    }

    #[test]
    fn written_onelibrary_round_trips_through_the_reader() {
        if keys::onelibrary().is_err() {
            return;
        }
        let mut a = track(1, "/Contents/x/a.mp3");
        a.artist = Some("Artist".into());
        a.album = Some("Album".into());
        a.key = Some("Am".into());
        a.bpm = Some(128.5);
        a.analysis_path = Some("/PIONEER/USBANLZ/P001/00000001/ANLZ0000.DAT".into());
        let mut b = track(2, "/Contents/y/b.wav");
        b.artist = Some("Artist".into());
        let lib = DeviceLibrary {
            tracks: vec![a, b],
            playlists: vec![
                list(1, 0, "Sets", true, &[]),
                list(2, 1, "Warmup", false, &[2, 1]),
            ],
            histories: vec![list(1, 0, "HISTORY 001", false, &[1])],
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("exportLibrary.db");
        write(&path, &lib).unwrap();
        let back = read(&path).unwrap();
        assert_eq!(back.tracks, lib.tracks);
        assert_eq!(back.playlists, lib.playlists);
        assert_eq!(back.histories, lib.histories);
        // Writing again replaces it.
        write(&path, &DeviceLibrary::default()).unwrap();
        assert!(read(&path).unwrap().tracks.is_empty());
    }

    /// A copy of a fixture stick's rekordbox folder, if it's there.
    fn stick(name: &str) -> Option<tempfile::TempDir> {
        let from = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.re/fixtures")
            .join(name)
            .join("PIONEER/rekordbox");
        if keys::onelibrary().is_err() || !from.join("exportLibrary.db").is_file() {
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        for f in ["export.pdb", "exportLibrary.db"] {
            std::fs::copy(from.join(f), dir.path().join(f)).unwrap();
        }
        Some(dir)
    }

    #[test]
    fn edits_reach_onelibrary_on_a_rekordbox_stick() {
        let Some(dir) = stick("stick-WALTER-7.3") else {
            return;
        };
        let db = dir.path().join("exportLibrary.db");
        let before = crate::pdb::read(dir.path().join("export.pdb")).unwrap();
        let mut after = before.clone();
        let house = after
            .playlists
            .iter_mut()
            .find(|p| p.name == "HOUSE")
            .unwrap();
        house.name = "HOUSE 2".into();
        house.track_ids.reverse();
        let (id, tracks) = (house.id, house.track_ids.clone());
        after.playlists.retain(|p| p.name != "temp");
        sync_playlists(&db, &before, &after).unwrap();

        let m = merge(after.clone(), read(&db).unwrap());
        assert!(
            m.playlists.values().all(|f| *f == Found::Both),
            "{:?}",
            m.playlists
        );
        let one = read(&db).unwrap();
        let h = one.playlists.iter().find(|p| p.id == id).unwrap();
        assert_eq!(h.name, "HOUSE 2");
        let path = |lib: &DeviceLibrary, t: u32| {
            lib.tracks.iter().find(|x| x.id == t).unwrap().path.clone()
        };
        assert_eq!(
            h.track_ids
                .iter()
                .map(|&t| path(&one, t))
                .collect::<Vec<_>>(),
            tracks.iter().map(|&t| path(&after, t)).collect::<Vec<_>>()
        );
        assert!(!one.playlists.iter().any(|p| p.name == "temp"));
    }

    #[test]
    fn edits_keep_playlists_only_in_onelibrary() {
        // stick-tracks: 8 playlists in OneLibrary only, none in export.pdb.
        let Some(dir) = stick("stick-tracks") else {
            return;
        };
        let db = dir.path().join("exportLibrary.db");
        let old = read(&db).unwrap();
        let before = crate::pdb::read(dir.path().join("export.pdb")).unwrap();
        assert!(before.playlists.is_empty());
        let mut after = before.clone();
        let first = after.tracks[0].clone();
        after
            .playlists
            .push(list(1, 0, "Made in TuneOx", false, &[first.id]));
        sync_playlists(&db, &before, &after).unwrap();

        let one = read(&db).unwrap();
        assert_eq!(one.playlists.len(), old.playlists.len() + 1);
        let new = one.playlists.iter().find(|p| p.id == 1).unwrap();
        assert_eq!(new.name, "Made in TuneOx");
        let t = one
            .tracks
            .iter()
            .find(|t| t.id == new.track_ids[0])
            .unwrap();
        assert_eq!(t.path, first.path);
        // The OneLibrary playlist that had ID 1 is still there, with its tracks.
        let was = old.playlists.iter().find(|p| p.id == 1).unwrap();
        let now = one
            .playlists
            .iter()
            .find(|p| p.name == was.name && p.id != 1)
            .unwrap();
        assert_eq!(now.track_ids, was.track_ids);
    }
}
