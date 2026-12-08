//! Reader for OneLibrary (`PIONEER/rekordbox/exportLibrary.db`, called
//! "Device Library Plus" inside rekordbox): the SQLCipher database newer
//! players read, beside the Device Library (`export.pdb`) older ones read.
//!
//! [`read`] gives the same [`DeviceLibrary`] shape as `pdb::read`;
//! [`merge`] folds both formats on one stick into one view, matching tracks by
//! their path on the stick (both formats point at the same `/Contents/…`).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, OpenFlags};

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
                djPlayCount, dateAdded, path, analysisDataFilePath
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
                artwork_path: None,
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
}
