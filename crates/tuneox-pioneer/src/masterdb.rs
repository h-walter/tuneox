//! The local rekordbox 6/7 library database, `master.db`.
//!
//! `master.db` is a SQLCipher database. TuneOx only imports from it, so it is
//! always opened read-only. Field meanings are documented in
//! `research/rekordbox-masterdb.md`.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, Row};
use tuneox_core::{Cue, FileType, MusicalKey, PlaylistKind, TrackColor, TrackInfo};

use crate::keys::{self, MissingKey};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    MissingKey(#[from] MissingKey),
    #[error("could not unlock master.db: wrong key, or not a rekordbox database")]
    Locked,
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct MasterDb {
    conn: Connection,
}

/// Everything TuneOx imports from a rekordbox library.
#[derive(Debug, Default)]
pub struct RekordboxLibrary {
    /// `djmdProperty.DBID`, which identifies this rekordbox library. Exports
    /// carry it as `masterDbId`.
    pub library_id: String,
    pub tracks: Vec<RbTrack>,
    pub playlists: Vec<RbPlaylist>,
    pub cues: Vec<RbCue>,
    /// My Tag columns and tags.
    pub my_tags: Vec<RbMyTag>,
    /// Saved Related Tracks rule sets (`djmdRelatedTracks`, rekordbox 7).
    pub related_rules: Vec<RbRelatedRules>,
    /// Play history sessions, oldest first.
    pub histories: Vec<RbHistory>,
    /// Active Censor regions (`djmdActiveCensor`).
    pub censors: Vec<RbCensor>,
    /// Playlist ID → icon colour (`djmdPlaylistIconColor.ColorID`, 1–8).
    pub playlist_colors: Vec<(String, u8)>,
    /// Hot cue bank lists (`djmdHotCueBanklist`, `djmdSongHotCueBanklist`).
    pub hot_cue_banks: Vec<RbHotCueBank>,
    /// The sampler's folders and lists (`djmdSampler`, `djmdSongSampler`),
    /// as playlists; rekordbox's built-in root, All Samples and Capture
    /// aren't included.
    pub sampler: Vec<RbPlaylist>,
    /// The Tag List's track IDs, in order (`djmdSongTagList`).
    pub tag_list: Vec<String>,
    /// Stem cues: which stems a hot cue mutes (`djmdStemCue`).
    pub stem_cues: Vec<RbStemCue>,
    /// The browser's category menu and sort menu (`djmdCategory`,
    /// `djmdSort`, named by `djmdMenuItems`), in order, with whether each
    /// is shown.
    pub categories: Vec<(String, bool)>,
    pub sorts: Vec<(String, bool)>,
}

/// An Active Censor region.
#[derive(Debug, Clone)]
pub struct RbCensor {
    pub id: String,
    pub track_id: String,
    pub start_us: i64,
    pub end_us: i64,
    /// The raw `Info`: which effect rekordbox applies (see
    /// research/rekordbox-masterdb.md).
    pub info: i64,
}

#[derive(Debug, Clone)]
pub struct RbHotCueBank {
    pub id: String,
    pub name: String,
    pub seq: i64,
    pub pads: Vec<RbBankPad>,
}

#[derive(Debug, Clone)]
pub struct RbBankPad {
    /// 0 = A.
    pub slot: u8,
    pub track_id: String,
    pub start_us: i64,
    pub end_us: Option<i64>,
    pub color: Option<u8>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RbStemCue {
    pub track_id: String,
    /// The hot cue (0 = A) it belongs to.
    pub hot_cue: u8,
    /// Muted: vocals, drums, bass, inst (the rest).
    pub muted: [bool; 4],
}

/// A history session (`djmdHistory`, Attribute 0; the year and month
/// folders above them aren't kept).
#[derive(Debug, Clone)]
pub struct RbHistory {
    /// e.g. `HISTORY 2026-12-07 (3)`.
    pub name: String,
    /// rekordbox track IDs, in the order played.
    pub track_ids: Vec<String>,
}

/// A saved Related Tracks rule set: its name and rekordbox's criteria JSON.
#[derive(Debug, Clone)]
pub struct RbRelatedRules {
    pub name: String,
    pub criteria: String,
}

/// A My Tag column (`parent_id` `None`) or a tag in one.
#[derive(Debug, Clone)]
pub struct RbMyTag {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    /// Order among siblings.
    pub seq: i64,
    /// Track IDs with this tag.
    pub track_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RbTrack {
    /// `djmdContent.ID`.
    pub id: String,
    pub info: TrackInfo,
    /// Path of the track's `ANLZ0000.DAT`, relative to rekordbox's `share`
    /// folder (e.g. `/PIONEER/USBANLZ/a6f/…/ANLZ0000.DAT`).
    pub analysis_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RbPlaylist {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub kind: PlaylistKind,
    /// The raw `Attribute`, kept so unknown values can be reported.
    pub attribute: i64,
    /// Order among siblings.
    pub seq: i64,
    /// rekordbox's smart playlist rules (XML), for smart playlists.
    pub smart_rules: Option<String>,
    /// Track IDs in playlist order.
    pub track_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RbCue {
    pub track_id: String,
    pub cue: Cue,
    /// The raw `djmdCue.Kind`.
    pub kind: i64,
}

impl MasterDb {
    /// Opens `master.db` with the built-in key.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_key(path, keys::masterdb()?)
    }

    pub fn open_with_key(path: impl AsRef<Path>, key: &str) -> Result<Self> {
        Self::open_flags(path, key, OpenFlags::SQLITE_OPEN_READ_ONLY)
    }

    /// Opens a private copy of `master.db` (never rekordbox's own file) with
    /// the built-in key. It's opened read-write so SQLite can apply a copied
    /// `master.db-wal` next to it.
    pub fn open_copy(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_copy_with_key(path, keys::masterdb()?)
    }

    pub fn open_copy_with_key(path: impl AsRef<Path>, key: &str) -> Result<Self> {
        Self::open_flags(path, key, OpenFlags::SQLITE_OPEN_READ_WRITE)
    }

    fn open_flags(path: impl AsRef<Path>, key: &str, flags: OpenFlags) -> Result<Self> {
        let conn = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        conn.pragma_update(None, "key", key)?;
        // SQLCipher doesn't check the key until the first read.
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
            .map_err(|_| Error::Locked)?;
        Ok(Self { conn })
    }

    /// Reads tracks, playlists and cues, skipping soft-deleted rows.
    pub fn read_library(&self) -> Result<RekordboxLibrary> {
        Ok(RekordboxLibrary {
            library_id: self
                .conn
                .query_row("SELECT DBID FROM djmdProperty LIMIT 1", [], |r| {
                    Ok(text(r, 0))
                })?
                .unwrap_or_default(),
            tracks: self.tracks()?,
            playlists: self.playlists()?,
            cues: self.cues()?,
            my_tags: self.my_tags()?,
            related_rules: self.related_rules()?,
            histories: self.histories()?,
            censors: self.censors()?,
            playlist_colors: self.playlist_colors()?,
            hot_cue_banks: self.hot_cue_banks()?,
            sampler: self.sampler()?,
            tag_list: self.tag_list()?,
            stem_cues: self.stem_cues()?,
            categories: self.menu("djmdCategory")?,
            sorts: self.menu("djmdSort")?,
        })
    }

    fn columns(&self, table: &str) -> Vec<String> {
        let Ok(mut stmt) = self
            .conn
            .prepare(&format!("PRAGMA table_info(\"{table}\")"))
        else {
            return vec![];
        };
        stmt.query_map([], |r| r.get::<_, String>(1))
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
            .unwrap_or_default()
    }

    fn censors(&self) -> Result<Vec<RbCensor>> {
        if !self.has_table("djmdActiveCensor") {
            return Ok(vec![]);
        }
        let mut stmt = self.conn.prepare(
            "SELECT ID, ContentID, InMsec, OutMsec, Info FROM djmdActiveCensor
             WHERE rb_local_deleted = 0 ORDER BY ContentID, InMsec",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(RbCensor {
                id: text(r, 0).unwrap_or_default(),
                track_id: text(r, 1).unwrap_or_default(),
                start_us: int(r, 2).unwrap_or(0) * 1000,
                end_us: int(r, 3).unwrap_or(0) * 1000,
                info: int(r, 4).unwrap_or(0),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// rekordbox 7.3 only. Its columns aren't in any library we've seen: the
    /// binary names `ColorID`; the playlist is taken from `PlaylistID` if
    /// there is one, else the row's `ID` (one row per playlist).
    fn playlist_colors(&self) -> Result<Vec<(String, u8)>> {
        if !self.has_table("djmdPlaylistIconColor") {
            return Ok(vec![]);
        }
        let columns = self.columns("djmdPlaylistIconColor");
        if !columns.iter().any(|c| c == "ColorID") {
            return Ok(vec![]);
        }
        let playlist = if columns.iter().any(|c| c == "PlaylistID") {
            "PlaylistID"
        } else {
            "ID"
        };
        let deleted = if columns.iter().any(|c| c == "rb_local_deleted") {
            " WHERE rb_local_deleted = 0"
        } else {
            ""
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {playlist}, ColorID FROM djmdPlaylistIconColor{deleted}"
        ))?;
        let rows = stmt.query_map([], |r| Ok((text(r, 0), int(r, 1))))?;
        let mut out = Vec::new();
        for row in rows {
            if let (Some(id), Some(color @ 1..=8)) = row? {
                out.push((id, color as u8));
            }
        }
        Ok(out)
    }

    fn hot_cue_banks(&self) -> Result<Vec<RbHotCueBank>> {
        if !self.has_table("djmdHotCueBanklist") || !self.has_table("djmdSongHotCueBanklist") {
            return Ok(vec![]);
        }
        let mut pads: HashMap<String, Vec<RbBankPad>> = HashMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT HotCueBanklistID, ContentID, TrackNo, InMsec, OutMsec, ColorTableIndex, Comment
             FROM djmdSongHotCueBanklist WHERE rb_local_deleted = 0 ORDER BY HotCueBanklistID, TrackNo",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let (Some(bank), Some(track), Some(no)) = (text(r, 0), text(r, 1), int(r, 2)) else {
                continue;
            };
            pads.entry(bank).or_default().push(RbBankPad {
                slot: (no - 1).clamp(0, 255) as u8,
                track_id: track,
                start_us: int(r, 3).unwrap_or(0) * 1000,
                end_us: int(r, 4).filter(|&ms| ms > 0).map(|ms| ms * 1000),
                color: int(r, 5).filter(|&c| c > 0).map(|c| c as u8),
                comment: text(r, 6),
            });
        }
        // Attribute 1 is a folder, as in djmdPlaylist; banks are imported flat.
        let mut stmt = self.conn.prepare(
            "SELECT ID, Name, Seq FROM djmdHotCueBanklist
             WHERE rb_local_deleted = 0 AND coalesce(Attribute, 0) != 1 ORDER BY Seq",
        )?;
        let rows = stmt.query_map([], |r| {
            let id = text(r, 0).unwrap_or_default();
            Ok(RbHotCueBank {
                pads: pads.remove(&id).unwrap_or_default(),
                name: text(r, 1).unwrap_or_default(),
                seq: int(r, 2).unwrap_or(0),
                id,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The sampler root (under `root`), All Samples (Attribute 5) and
    /// Capture (6) are left out; 3 is a folder and 2 a list of samples.
    fn sampler(&self) -> Result<Vec<RbPlaylist>> {
        if !self.has_table("djmdSampler") || !self.has_table("djmdSongSampler") {
            return Ok(vec![]);
        }
        let mut members: HashMap<String, Vec<String>> = HashMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT SamplerID, ContentID FROM djmdSongSampler
             WHERE rb_local_deleted = 0 ORDER BY SamplerID, TrackNo",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            if let (Some(list), Some(track)) = (text(r, 0), text(r, 1)) {
                members.entry(list).or_default().push(track);
            }
        }
        let mut stmt = self.conn.prepare(
            "SELECT ID, ParentID, Name, Attribute, Seq FROM djmdSampler
             WHERE rb_local_deleted = 0 AND Attribute IN (2, 3) AND ParentID != 'root'",
        )?;
        let rows = stmt.query_map([], |r| {
            let id = text(r, 0).unwrap_or_default();
            let attribute = int(r, 3).unwrap_or(0);
            Ok(RbPlaylist {
                track_ids: members.remove(&id).unwrap_or_default(),
                parent_id: text(r, 1),
                name: text(r, 2).unwrap_or_default(),
                kind: if attribute == 3 {
                    PlaylistKind::Folder
                } else {
                    PlaylistKind::Playlist
                },
                attribute: 0,
                seq: int(r, 4).unwrap_or(0),
                smart_rules: None,
                id,
            })
        })?;
        let mut lists: Vec<RbPlaylist> = rows.collect::<rusqlite::Result<_>>()?;
        // Under the root (or anything left out): the top of the sampler.
        let ids: Vec<String> = lists.iter().map(|l| l.id.clone()).collect();
        for list in &mut lists {
            if list.parent_id.as_ref().is_some_and(|p| !ids.contains(p)) {
                list.parent_id = None;
            }
        }
        Ok(lists)
    }

    fn tag_list(&self) -> Result<Vec<String>> {
        if !self.has_table("djmdSongTagList") {
            return Ok(vec![]);
        }
        let mut stmt = self.conn.prepare(
            "SELECT ContentID FROM djmdSongTagList WHERE rb_local_deleted = 0 ORDER BY TrackNo",
        )?;
        let rows = stmt.query_map([], |r| Ok(text(r, 0)))?;
        Ok(rows
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect())
    }

    /// rekordbox 7.3 only, and not in any library we've seen: the binary
    /// names the `Mute*Flag` columns. The cue is found through `CueID`
    /// (a `djmdCue` row) if there is one, else `ContentID` and `Kind`.
    fn stem_cues(&self) -> Result<Vec<RbStemCue>> {
        if !self.has_table("djmdStemCue") {
            return Ok(vec![]);
        }
        let columns = self.columns("djmdStemCue");
        let has = |c: &str| columns.iter().any(|x| x == c);
        let flags = [
            "MuteVocalFlag",
            "MuteDrumsFlag",
            "MuteBassFlag",
            "MuteInstFlag",
        ];
        if !flags.iter().all(|f| has(f)) {
            return Ok(vec![]);
        }
        let cue = if has("CueID") {
            "(SELECT ContentID FROM djmdCue WHERE ID = s.CueID), (SELECT Kind FROM djmdCue WHERE ID = s.CueID)"
        } else if has("ContentID") && has("Kind") {
            "s.ContentID, s.Kind"
        } else {
            return Ok(vec![]);
        };
        let deleted = if has("rb_local_deleted") {
            " WHERE s.rb_local_deleted = 0"
        } else {
            ""
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {cue}, s.MuteVocalFlag, s.MuteDrumsFlag, s.MuteBassFlag, s.MuteInstFlag
             FROM djmdStemCue s{deleted}"
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok((
                text(r, 0),
                int(r, 1).and_then(hot_cue_slot),
                [2, 3, 4, 5].map(|i| int(r, i).unwrap_or(0) != 0),
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            if let (Some(track_id), Some(hot_cue), muted) = row? {
                out.push(RbStemCue {
                    track_id,
                    hot_cue,
                    muted,
                });
            }
        }
        Ok(out)
    }

    /// A browser menu table: its items' names in order, and whether each is
    /// shown (`Disable` 0).
    fn menu(&self, table: &str) -> Result<Vec<(String, bool)>> {
        if !self.has_table(table) || !self.has_table("djmdMenuItems") {
            return Ok(vec![]);
        }
        let mut stmt = self.conn.prepare(&format!(
            "SELECT m.Name, t.Disable FROM {table} t JOIN djmdMenuItems m ON m.ID = t.MenuItemID
             WHERE t.rb_local_deleted = 0 ORDER BY t.Disable != 0, t.Seq, t.ID"
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok((text(r, 0).unwrap_or_default(), int(r, 1).unwrap_or(0) == 0))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn histories(&self) -> Result<Vec<RbHistory>> {
        if !self.has_table("djmdHistory") || !self.has_table("djmdSongHistory") {
            return Ok(vec![]);
        }
        let mut plays: HashMap<String, Vec<String>> = HashMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT HistoryID, ContentID FROM djmdSongHistory
             WHERE rb_local_deleted = 0 ORDER BY HistoryID, TrackNo",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            if let (Some(history), Some(track)) = (text(r, 0), text(r, 1)) {
                plays.entry(history).or_default().push(track);
            }
        }
        let mut stmt = self.conn.prepare(
            "SELECT ID, Name FROM djmdHistory
             WHERE rb_local_deleted = 0 AND Attribute = 0 ORDER BY DateCreated, Seq",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                text(r, 0).unwrap_or_default(),
                text(r, 1).unwrap_or_default(),
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name) = row?;
            if let Some(track_ids) = plays.remove(&id) {
                out.push(RbHistory { name, track_ids });
            }
        }
        Ok(out)
    }

    fn has_table(&self, name: &str) -> bool {
        self.conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [name],
                |_| Ok(()),
            )
            .is_ok()
    }

    /// `AND column NOT IN (trash)` when rekordbox 7.3's trash table exists.
    /// rekordbox moves a trashed row there, so this only guards against one
    /// left in both.
    fn not_in_trash(&self, column: &str, trash: &str) -> String {
        if self.has_table(trash) {
            format!(" AND {column} NOT IN (SELECT ID FROM {trash})")
        } else {
            String::new()
        }
    }

    fn related_rules(&self) -> Result<Vec<RbRelatedRules>> {
        if !self.has_table("djmdRelatedTracks") {
            return Ok(vec![]);
        }
        // Attribute 11 is a rule set; 10 the root folder above them.
        let mut stmt = self.conn.prepare(
            "SELECT Name, Criteria FROM djmdRelatedTracks
             WHERE rb_local_deleted = 0 AND Attribute = 11 AND Criteria IS NOT NULL ORDER BY Seq",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(RbRelatedRules {
                name: text(r, 0).unwrap_or_default(),
                criteria: text(r, 1).unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn tracks(&self) -> Result<Vec<RbTrack>> {
        // ponytail: older or partial databases may lack ComposerID; imported as none.
        let composer = match self
            .columns("djmdContent")
            .iter()
            .any(|c| c == "ComposerID")
        {
            true => "composer.Name",
            false => "NULL",
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT c.ID, c.FolderPath, c.Title, artist.Name, album.Name, genre.Name,
                    label.Name, remixer.Name, c.Commnt, key.ScaleName, c.BPM, c.Length,
                    c.Rating, c.ColorID, c.FileType, c.SampleRate, c.BitDepth, c.BitRate,
                    c.FileSize, c.DJPlayCount, c.ReleaseYear, c.TrackNo, c.StockDate,
                    c.AnalysisDataPath,
                    (SELECT GainHigh FROM djmdMixerParam
                     WHERE ContentID = c.ID AND rb_local_deleted = 0 LIMIT 1),
                    (SELECT GainLow FROM djmdMixerParam
                     WHERE ContentID = c.ID AND rb_local_deleted = 0 LIMIT 1),
                    {composer}
             FROM djmdContent c
             LEFT JOIN djmdArtist artist ON artist.ID = c.ArtistID
             LEFT JOIN djmdAlbum album ON album.ID = c.AlbumID
             LEFT JOIN djmdGenre genre ON genre.ID = c.GenreID
             LEFT JOIN djmdLabel label ON label.ID = c.LabelID
             LEFT JOIN djmdArtist remixer ON remixer.ID = c.RemixerID
             {}
             LEFT JOIN djmdKey key ON key.ID = c.KeyID
             WHERE c.rb_local_deleted = 0{}",
            if composer == "NULL" {
                ""
            } else {
                "LEFT JOIN djmdArtist composer ON composer.ID = c.ComposerID"
            },
            self.not_in_trash("c.ID", "djmdTrashContent")
        ))?;
        let rows = stmt.query_map([], |r| {
            let path = text(r, 1).unwrap_or_default();
            let info = TrackInfo {
                title: text(r, 2).unwrap_or_default(),
                artist: text(r, 3),
                album: text(r, 4),
                genre: text(r, 5),
                label: text(r, 6),
                remixer: text(r, 7),
                composer: text(r, 26),
                comment: text(r, 8),
                key: text(r, 9).and_then(|k| MusicalKey::parse(&k)),
                bpm: int(r, 10).filter(|&b| b > 0).map(|b| b as f64 / 100.0),
                duration_secs: int(r, 11).filter(|&s| s > 0).map(|s| s as f64),
                rating: int(r, 12).unwrap_or(0).clamp(0, 5) as u8,
                color: int(r, 13).and_then(track_color),
                file_type: int(r, 14)
                    .and_then(file_type)
                    .or_else(|| FileType::from_extension(&path)),
                sample_rate: int(r, 15).filter(|&v| v > 0).map(|v| v as u32),
                bit_depth: int(r, 16).filter(|&v| v > 0).map(|v| v as u16),
                bitrate: int(r, 17).filter(|&v| v > 0).map(|v| v as u32),
                file_size: int(r, 18).filter(|&v| v > 0).map(|v| v as u64),
                play_count: int(r, 19).unwrap_or(0).max(0) as u32,
                year: int(r, 20).filter(|&v| v > 0).map(|v| v as u16),
                track_number: int(r, 21).filter(|&v| v > 0).map(|v| v as u32),
                date_added: text(r, 22),
                auto_gain_db: mixer_gain_db(int(r, 24), int(r, 25)),
                path,
                analysis_locked: false,
            };
            Ok(RbTrack {
                id: text(r, 0).unwrap_or_default(),
                info,
                analysis_path: text(r, 23),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// `djmdMyTag` (Attribute 1 is a column, under `root`) and
    /// `djmdSongMyTag`.
    fn my_tags(&self) -> Result<Vec<RbMyTag>> {
        let mut members: HashMap<String, Vec<String>> = HashMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT MyTagID, ContentID FROM djmdSongMyTag
             WHERE rb_local_deleted = 0 ORDER BY MyTagID, TrackNo",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            if let (Some(tag), Some(track)) = (text(r, 0), text(r, 1)) {
                members.entry(tag).or_default().push(track);
            }
        }
        let mut stmt = self.conn.prepare(
            "SELECT ID, ParentID, Name, Seq, Attribute FROM djmdMyTag WHERE rb_local_deleted = 0",
        )?;
        let rows = stmt.query_map([], |r| {
            let id = text(r, 0).unwrap_or_default();
            Ok(RbMyTag {
                track_ids: members.remove(&id).unwrap_or_default(),
                parent_id: text(r, 1).filter(|p| p != "root" && int(r, 4) != Some(1)),
                name: text(r, 2).unwrap_or_default(),
                seq: int(r, 3).unwrap_or(0),
                id,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn playlists(&self) -> Result<Vec<RbPlaylist>> {
        let mut members: HashMap<String, Vec<String>> = HashMap::new();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT PlaylistID, ContentID FROM djmdSongPlaylist
             WHERE rb_local_deleted = 0{}
             ORDER BY PlaylistID, TrackNo",
            self.not_in_trash("ContentID", "djmdTrashContent")
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            if let (Some(playlist), Some(track)) = (text(r, 0), text(r, 1)) {
                members.entry(playlist).or_default().push(track);
            }
        }

        let mut stmt = self.conn.prepare(&format!(
            "SELECT ID, ParentID, Name, Attribute, Seq, SmartList FROM djmdPlaylist
             WHERE rb_local_deleted = 0{}",
            self.not_in_trash("ID", "djmdTrashPlaylist")
        ))?;
        let rows = stmt.query_map([], |r| {
            let id = text(r, 0).unwrap_or_default();
            let attribute = int(r, 3).unwrap_or(0);
            Ok(RbPlaylist {
                track_ids: members.remove(&id).unwrap_or_default(),
                parent_id: text(r, 1).filter(|p| p != "root"),
                name: text(r, 2).unwrap_or_default(),
                kind: match attribute {
                    1 => PlaylistKind::Folder,
                    4 => PlaylistKind::Smart,
                    _ => PlaylistKind::Playlist,
                },
                attribute,
                seq: int(r, 4).unwrap_or(0),
                smart_rules: text(r, 5),
                id,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn cues(&self) -> Result<Vec<RbCue>> {
        let mut stmt = self.conn.prepare(
            "SELECT ContentID, Kind, InMsec, OutMsec, ColorTableIndex, Comment, ActiveLoop FROM djmdCue
             WHERE rb_local_deleted = 0
             ORDER BY ContentID, InMsec",
        )?;
        let rows = stmt.query_map([], |r| {
            let kind = int(r, 1).unwrap_or(0);
            Ok(RbCue {
                track_id: text(r, 0).unwrap_or_default(),
                cue: Cue {
                    hot_cue: hot_cue_slot(kind),
                    start_us: int(r, 2).unwrap_or(0) * 1000,
                    end_us: int(r, 3).filter(|&ms| ms > 0).map(|ms| ms * 1000),
                    color: int(r, 4).filter(|&c| c > 0).map(|c| c as u8),
                    comment: text(r, 5),
                    active_loop: int(r, 6) == Some(1),
                },
                kind,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every table in the database with its row count, for schema research.
    pub fn table_row_counts(&self) -> Result<Vec<(String, i64)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?;
        let names = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        names
            .into_iter()
            .map(|name| {
                let count = self.conn.query_row(
                    &format!("SELECT count(*) FROM \"{name}\""),
                    [],
                    |row| row.get(0),
                )?;
                Ok((name, count))
            })
            .collect()
    }
}

/// `djmdCue.Kind` to a hot cue slot (0 = A). 0 is a memory cue; hot cues
/// A–C are 1–3 and D–P are 5–17. Kind 4 is a loop without a hot cue slot,
/// which rekordbox exports as a memory loop (see
/// `research/rekordbox-masterdb.md`; I–P from rekordbox 7.3's index→kind
/// conversion in `research/rekordbox-7.3-cue-audit.md`).
pub fn hot_cue_slot(kind: i64) -> Option<u8> {
    match kind {
        1..=3 => Some(kind as u8 - 1),
        5..=17 => Some(kind as u8 - 2),
        _ => None,
    }
}

/// Whether TuneOx knows what a `djmdCue.Kind` value means.
pub fn is_known_cue_kind(kind: i64) -> bool {
    (0..=17).contains(&kind)
}

/// `djmdMixerParam.GainHigh`/`GainLow` hold the two 16-bit halves of a
/// float32 linear gain (high half first). Returns it in dB.
fn mixer_gain_db(high: Option<i64>, low: Option<i64>) -> Option<f64> {
    let bits = ((high? as u32 & 0xffff) << 16) | (low? as u32 & 0xffff);
    let gain = f32::from_bits(bits) as f64;
    (gain.is_finite() && gain > 0.0).then(|| 20.0 * gain.log10())
}

fn track_color(id: i64) -> Option<TrackColor> {
    TrackColor::ALL
        .get(usize::try_from(id).ok()?.checked_sub(1)?)
        .copied()
}

fn file_type(code: i64) -> Option<FileType> {
    match code {
        1 => Some(FileType::Mp3),
        4 => Some(FileType::M4a),
        5 => Some(FileType::Flac),
        11 => Some(FileType::Wav),
        12 => Some(FileType::Aiff),
        _ => None,
    }
}

/// A column as non-empty text, whatever type rekordbox stored it as.
fn text(row: &Row, idx: usize) -> Option<String> {
    match row.get_ref(idx).ok()? {
        ValueRef::Text(t) => Some(String::from_utf8_lossy(t).trim().to_string()),
        ValueRef::Integer(i) => Some(i.to_string()),
        ValueRef::Real(f) => Some(f.to_string()),
        _ => None,
    }
    .filter(|s| !s.is_empty())
}

/// A column as an integer, whatever type rekordbox stored it as.
fn int(row: &Row, idx: usize) -> Option<i64> {
    match row.get_ref(idx).ok()? {
        ValueRef::Integer(i) => Some(i),
        ValueRef::Real(f) => Some(f as i64),
        ValueRef::Text(t) => std::str::from_utf8(t).ok()?.trim().parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_cue_kinds_to_slots() {
        let slots: Vec<_> = (0..=18).map(hot_cue_slot).collect();
        let expected: Vec<Option<u8>> = [None, Some(0), Some(1), Some(2), None]
            .into_iter()
            .chain((3..=15).map(Some))
            .chain([None])
            .collect();
        assert_eq!(slots, expected, "A–C = 1–3, D–P = 5–17");
        assert!(is_known_cue_kind(4));
        assert!(is_known_cue_kind(17));
        assert!(!is_known_cue_kind(18));
        assert!(!is_known_cue_kind(101));
    }

    #[test]
    fn decodes_mixer_gain() {
        // 0.5 as float32 is 0x3F000000.
        let db = mixer_gain_db(Some(0x3F00), Some(0)).unwrap();
        assert!((db - -6.0206).abs() < 1e-3, "{db}");
        // Bulletproof in the sample library: 0x3F58C124 ≈ 0.8467.
        let db = mixer_gain_db(Some(16216), Some(49444)).unwrap();
        assert!((db - -1.445).abs() < 1e-2, "{db}");
        assert_eq!(mixer_gain_db(Some(0), Some(0)), None);
        assert_eq!(mixer_gain_db(None, Some(1)), None);
    }

    #[test]
    fn maps_track_colors() {
        assert_eq!(track_color(0), None);
        assert_eq!(track_color(1), Some(TrackColor::Pink));
        assert_eq!(track_color(8), Some(TrackColor::Purple));
        assert_eq!(track_color(9), None);
    }
}
