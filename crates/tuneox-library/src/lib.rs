//! The TuneOx library: tracks, cues, beat grids and playlists in SQLite.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{
    Connection, OptionalExtension, Row, ToSql, Transaction, TransactionBehavior, params,
};
use tuneox_core::{
    BeatGrid, Cue, FileType, MusicalKey, Playlist, PlaylistId, PlaylistKind, SmartFolder, Track,
    TrackColor, TrackId, TrackInfo,
};

const SCHEMA: &str = include_str!("schema.sql");
const SCHEMA_VERSION: i64 = 30;

/// Upgrades from each older schema version: `MIGRATIONS[n]` takes a library
/// from version n + 1 to n + 2. New libraries get `schema.sql` directly.
const MIGRATIONS: &[&str] = &[
    // 1 → 2: rekordbox Auto Gain.
    "ALTER TABLE track ADD COLUMN auto_gain_db REAL;",
    // 2 → 3: remember cue and gain edits made in TuneOx, so re-imports keep them.
    "ALTER TABLE track ADD COLUMN cues_edited INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE track ADD COLUMN gain_edited INTEGER NOT NULL DEFAULT 0;",
    // 3 → 4: playlist editing; re-imports keep edited playlists and don't
    // bring back deleted ones.
    "ALTER TABLE playlist ADD COLUMN edited INTEGER NOT NULL DEFAULT 0;
     CREATE TABLE playlist_tombstone (
         source         TEXT NOT NULL,
         source_library TEXT NOT NULL,
         source_id      TEXT NOT NULL,
         PRIMARY KEY (source, source_library, source_id)
     );",
    // 4 → 5: track tag editing; re-imports keep tags edited in TuneOx.
    "ALTER TABLE track ADD COLUMN meta_edited INTEGER NOT NULL DEFAULT 0;",
    // 5 → 6: the trash.
    "ALTER TABLE track ADD COLUMN trashed_at INTEGER;
     CREATE TABLE trash_entry (
         track_id    INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
         playlist_id INTEGER NOT NULL REFERENCES playlist (id) ON DELETE CASCADE,
         position    INTEGER NOT NULL
     );",
    // 6 → 7: TuneOx's own analysis.
    "CREATE TABLE analysis (
         track_id           INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
         analyzed_at        INTEGER NOT NULL,
         error              TEXT,
         loudness_lufs      REAL,
         three_band_preview BLOB,
         three_band_detail  BLOB,
         rgb_detail         BLOB,
         blue_detail        BLOB
     );",
    // 7 → 8: a beat grid whose rekordbox analysis went away on re-import.
    "ALTER TABLE beat_grid ADD COLUMN stale INTEGER NOT NULL DEFAULT 0;",
    // 8 → 9: play history.
    "CREATE TABLE history (
         id          INTEGER PRIMARY KEY,
         source      TEXT NOT NULL,
         name        TEXT NOT NULL,
         imported_at INTEGER NOT NULL
     );

     CREATE TABLE history_entry (
         history_id INTEGER NOT NULL REFERENCES history (id) ON DELETE CASCADE,
         position   INTEGER NOT NULL,
         track_id   INTEGER REFERENCES track (id) ON DELETE SET NULL,
         title      TEXT NOT NULL,
         artist     TEXT NOT NULL,
         PRIMARY KEY (history_id, position)
     );",
    // 9 → 10: TuneOx's waveforms now match rekordbox's (analyze.rs), so
    // earlier analyses are redone; auto gain and beat grids are kept.
    "DELETE FROM analysis;",
    // 10 → 11: beat grids edited in TuneOx, which re-imports keep.
    "ALTER TABLE track ADD COLUMN grid_edited INTEGER NOT NULL DEFAULT 0;",
    // 11 → 12: library undo. Undo records only tables with a primary key.
    "CREATE TABLE trash_entry_new (
         id          INTEGER PRIMARY KEY,
         track_id    INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
         playlist_id INTEGER NOT NULL REFERENCES playlist (id) ON DELETE CASCADE,
         position    INTEGER NOT NULL
     );
     INSERT INTO trash_entry_new (track_id, playlist_id, position)
         SELECT track_id, playlist_id, position FROM trash_entry;
     DROP TABLE trash_entry;
     ALTER TABLE trash_entry_new RENAME TO trash_entry;
     CREATE TABLE edit_log (
         id      INTEGER PRIMARY KEY,
         command TEXT NOT NULL,
         made_at INTEGER NOT NULL,
         rows    INTEGER NOT NULL,
         undone  INTEGER NOT NULL DEFAULT 0,
         changes BLOB NOT NULL
     );",
    // 12 → 13: keys detected by TuneOx's analysis. Analysed tracks without
    // a key are analysed again to get one.
    "ALTER TABLE analysis ADD COLUMN musical_key TEXT;
     ALTER TABLE analysis ADD COLUMN key_confidence REAL;
     DELETE FROM analysis
     WHERE track_id IN (SELECT id FROM track WHERE coalesce(musical_key, '') = '');",
    // 13 → 14: tags written into audio files, for undo.
    "CREATE TABLE file_write (
         id       INTEGER PRIMARY KEY,
         edit_id  INTEGER,         -- edit_log.id; null while its command runs
         track_id INTEGER NOT NULL,
         path     TEXT NOT NULL,
         before   TEXT NOT NULL,   -- JSON: the tag values it replaced
         after    TEXT NOT NULL    -- JSON: the values it wrote
     );
     CREATE INDEX file_write_edit ON file_write (edit_id);",
    // 14 → 15: rekordbox hot cues I–P (kinds 10–17) were imported as memory
    // cues; they become hot cues I–P.
    "UPDATE cue SET hot_cue = source_kind - 2
     WHERE hot_cue IS NULL AND source_kind BETWEEN 10 AND 17;",
    // 15 → 16: change sets.
    "CREATE TABLE IF NOT EXISTS change_set (
         id         INTEGER PRIMARY KEY,
         title      TEXT NOT NULL,
         created_at INTEGER NOT NULL,
         status     TEXT NOT NULL,   -- staged, applied, discarded, failed
         edit_id    INTEGER,         -- edit_log.id once applied
         error      TEXT
     );
     CREATE TABLE IF NOT EXISTS change_set_step (
         change_set_id INTEGER NOT NULL REFERENCES change_set (id) ON DELETE CASCADE,
         position      INTEGER NOT NULL,
         command       TEXT NOT NULL,
         input         TEXT NOT NULL,   -- JSON
         PRIMARY KEY (change_set_id, position)
     );",
    // 16 → 17: active loops.
    "ALTER TABLE cue ADD COLUMN active_loop INTEGER NOT NULL DEFAULT 0;",
    // 17 → 18: a change set step's note and doubt, for the person reviewing.
    "ALTER TABLE change_set_step ADD COLUMN note TEXT;
     ALTER TABLE change_set_step ADD COLUMN unsure INTEGER NOT NULL DEFAULT 0;",
    // 18 → 19: tracks moved into the TuneOx folder keep their new path on re-import.
    "ALTER TABLE track ADD COLUMN path_edited INTEGER NOT NULL DEFAULT 0;",
    // 19 → 20: audio quality checks and dismissed track warnings.
    "CREATE TABLE IF NOT EXISTS track_check (
         track_id   INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
         cutoff_hz  INTEGER,   -- where the sound stops; NULL: nothing above 11 kHz
         file_size  INTEGER,   -- the file measured; another size is checked again
         checked_at INTEGER NOT NULL
     );
     CREATE TABLE IF NOT EXISTS track_issue_dismissed (
         track_id INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
         issue    TEXT NOT NULL,
         PRIMARY KEY (track_id, issue)
     );",
    // 20 → 21: My Tags.
    "CREATE TABLE IF NOT EXISTS my_tag (
         id             INTEGER PRIMARY KEY,
         parent_id      INTEGER REFERENCES my_tag (id) ON DELETE CASCADE, -- NULL: a column
         position       INTEGER NOT NULL,
         name           TEXT NOT NULL,
         source         TEXT,
         source_library TEXT,
         source_id      TEXT,
         UNIQUE (source, source_library, source_id)
     );
     CREATE TABLE IF NOT EXISTS track_my_tag (
         track_id  INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
         my_tag_id INTEGER NOT NULL REFERENCES my_tag (id) ON DELETE CASCADE,
         PRIMARY KEY (my_tag_id, track_id)
     );",
    // 21 → 22: My Tags edited in TuneOx; re-imports keep them.
    "ALTER TABLE my_tag ADD COLUMN edited INTEGER NOT NULL DEFAULT 0;
     CREATE TABLE IF NOT EXISTS my_tag_tombstone (
         source         TEXT NOT NULL,
         source_library TEXT NOT NULL,
         source_id      TEXT NOT NULL,
         PRIMARY KEY (source, source_library, source_id)
     );",
    // 22 → 23: analysis lock.
    "ALTER TABLE track ADD COLUMN analysis_locked INTEGER NOT NULL DEFAULT 0;",
    // 23 → 24: hot cue bank lists.
    "CREATE TABLE IF NOT EXISTS hot_cue_bank (
    id       INTEGER PRIMARY KEY,
    name     TEXT NOT NULL,
    position INTEGER NOT NULL
);
-- A bank's pads (0 = A … 15 = P), each a spot in a track.
CREATE TABLE IF NOT EXISTS hot_cue_bank_cue (
    bank_id  INTEGER NOT NULL REFERENCES hot_cue_bank (id) ON DELETE CASCADE,
    slot     INTEGER NOT NULL,
    track_id INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
    start_us INTEGER NOT NULL,
    end_us   INTEGER,
    color    INTEGER,
    comment  TEXT,
    PRIMARY KEY (bank_id, slot)
);
",
    // 24 → 25: audio embeddings for similar tracks.
    "CREATE TABLE IF NOT EXISTS track_embedding (
         track_id INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
         vector   BLOB NOT NULL
     );
     CREATE TABLE IF NOT EXISTS track_phrase (
         track_id INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
         phrases  TEXT NOT NULL
     );",
    // 25 → 26: stem cues and the Tag List.
    "CREATE TABLE IF NOT EXISTS stem_cue (
         track_id INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
         hot_cue  INTEGER NOT NULL,
         vocals   REAL NOT NULL,
         drums    REAL NOT NULL,
         bass     REAL NOT NULL,
         other    REAL NOT NULL,
         PRIMARY KEY (track_id, hot_cue)
     );
     CREATE TABLE IF NOT EXISTS tag_list (
         position INTEGER PRIMARY KEY,
         track_id INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE
     );",
    // 26 → 27: EDIT mode's arrangements.
    "CREATE TABLE IF NOT EXISTS track_edit (
         track_id INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
         edit     TEXT NOT NULL
     );",
    // 27 → 28: playlist colours, censor regions, imported hot cue banks.
    "ALTER TABLE playlist ADD COLUMN color INTEGER;
     CREATE TABLE IF NOT EXISTS censor (
         id        INTEGER PRIMARY KEY,
         track_id  INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
         start_us  INTEGER NOT NULL,
         end_us    INTEGER NOT NULL,
         reverse   INTEGER NOT NULL,
         source_id TEXT
     );
     CREATE INDEX IF NOT EXISTS censor_track ON censor (track_id);
     ALTER TABLE hot_cue_bank ADD COLUMN source_id TEXT;",
    // 28 → 29: saved sampler sequencer patterns; detected vocal regions.
    "CREATE TABLE IF NOT EXISTS sequencer_pattern (
         id      INTEGER PRIMARY KEY,
         name    TEXT NOT NULL UNIQUE,
         pattern TEXT NOT NULL
     );
     CREATE TABLE IF NOT EXISTS track_vocal (
         track_id INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
         regions  TEXT NOT NULL
     );",
    // 29 → 30: composer.
    "ALTER TABLE track ADD COLUMN composer TEXT;",
];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("library was created by a newer TuneOx (schema {0}); update TuneOx to open it")]
    NewerSchema(i64),
    #[error("there's no track {0} in the library")]
    NoTrack(TrackId),
    #[error("there's no playlist or folder {0} in the library")]
    NoPlaylist(PlaylistId),
    #[error("{0}")]
    InvalidEdit(String),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct Library {
    conn: Connection,
    /// What smart playlists pick from, kept until the library changes.
    smart: std::cell::RefCell<Option<smart::Index>>,
}

/// In the collection: not trashed, and not a track that's only on a stick
/// (known only from a stick, at its path there). A stick track copied to
/// this Mac (`set_path`, which marks `path_edited`) counts.
const IN_COLLECTION: &str = "trashed_at IS NULL AND (path_edited
    OR id NOT IN (SELECT track_id FROM track_source
    GROUP BY track_id HAVING min(source = 'usb') = 1))";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub tracks: u64,
    pub playlists: u64,
    pub folders: u64,
    pub cues: u64,
    pub beat_grids: u64,
}

/// Filters for [`Library::search`]. Everything is optional and combined with AND.
#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    /// Words matched against title, artist, album, genre, label, remixer and
    /// comment, as prefixes ("ben ben" finds "Benny Benassi").
    pub text: Option<String>,
    pub bpm_min: Option<f64>,
    pub bpm_max: Option<f64>,
    pub key: Option<MusicalKey>,
    /// Only keys that mix harmonically with this one.
    pub compatible_with: Option<MusicalKey>,
    pub genre: Option<String>,
    pub playlist: Option<PlaylistId>,
    pub limit: u32,
}

/// What an import did with a rekordbox playlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistUpsert {
    Written(Upserted),
    /// Edited in TuneOx: left as it is. Its tracks shouldn't be replaced.
    Kept(PlaylistId),
    /// Deleted in TuneOx: not brought back, nor anything under it.
    Deleted,
}

impl PlaylistUpsert {
    /// The row written, unless the playlist was kept or deleted in TuneOx.
    pub fn written(self) -> Option<Upserted> {
        match self {
            Self::Written(u) => Some(u),
            _ => None,
        }
    }
}

/// Result of inserting or updating a row during an import.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Upserted {
    pub id: i64,
    pub created: bool,
}

impl Library {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        if let Some(dir) = path.as_ref().parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::init(Connection::open(path)?)
    }

    /// Where the library lives unless told otherwise: `$TUNEOX_LIBRARY`, else
    /// `TuneOx/library.db` in the OS data folder
    /// (`~/Library/Application Support` on macOS).
    pub fn default_path() -> Option<PathBuf> {
        std::env::var_os("TUNEOX_LIBRARY")
            .map(PathBuf::from)
            .or_else(|| dirs::data_dir().map(|d| d.join("TuneOx").join("library.db")))
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        // Under WAL, a deferred transaction that meets another connection's
        // write lock on its first write fails at once with "database is
        // locked", ignoring the lock wait; an immediate one waits for it.
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        match version {
            0 => {
                let tx = conn.transaction()?;
                tx.execute_batch(SCHEMA)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                tx.commit()?;
            }
            SCHEMA_VERSION => {}
            older if older < SCHEMA_VERSION => {
                let tx = conn.transaction()?;
                for migration in &MIGRATIONS[older as usize - 1..] {
                    tx.execute_batch(migration)?;
                }
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                tx.commit()?;
            }
            newer => return Err(Error::NewerSchema(newer)),
        }
        Ok(Self {
            conn,
            smart: Default::default(),
        })
    }

    /// How long a write waits for another connection's lock (e.g. an import
    /// holding the write lock) before failing. Writes then begin IMMEDIATE:
    /// a deferred transaction can get "database is locked" at once instead
    /// of waiting.
    pub fn set_lock_wait(&mut self, wait: std::time::Duration) -> Result<()> {
        self.conn.busy_timeout(wait)?;
        self.conn
            .set_transaction_behavior(rusqlite::TransactionBehavior::Immediate);
        Ok(())
    }

    /// Starts an import from `source` (e.g. `rekordbox`) library
    /// `source_library`. Nothing is written until [`Import::commit`];
    /// dropping the import rolls it back, which is how dry runs work.
    pub fn import(&mut self, source: &str, source_library: &str) -> Result<Import<'_>> {
        Ok(Import {
            tx: self.conn.transaction()?,
            source: source.to_string(),
            source_library: source_library.to_string(),
            now: now_ms(),
        })
    }

    /// Tracks and the track count leave out tracks that only came from a USB
    /// stick: browsing a stick imports it so its tracks can be previewed and
    /// loaded, but they are the stick's, not part of the collection.
    pub fn summary(&self) -> Result<Summary> {
        Ok(self.conn.query_row(
            &format!(
                "SELECT (SELECT count(*) FROM track WHERE {IN_COLLECTION}),
                    (SELECT count(*) FROM playlist WHERE kind != 'folder'),
                    (SELECT count(*) FROM playlist WHERE kind = 'folder'),
                    (SELECT count(*) FROM cue),
                    (SELECT count(*) FROM beat_grid)"
            ),
            [],
            |r| {
                Ok(Summary {
                    tracks: r.get(0)?,
                    playlists: r.get(1)?,
                    folders: r.get(2)?,
                    cues: r.get(3)?,
                    beat_grids: r.get(4)?,
                })
            },
        )?)
    }

    /// The whole playlist tree, parents before children, siblings in order.
    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        let mut stmt = self.conn.prepare(
            "WITH RECURSIVE tree (id, sort) AS (
                 SELECT id, printf('%08d', position) FROM playlist WHERE parent_id IS NULL
                 UNION ALL
                 SELECT p.id, tree.sort || '/' || printf('%08d', p.position)
                 FROM playlist p JOIN tree ON p.parent_id = tree.id
             )
             SELECT p.id, p.parent_id, p.name, p.kind, p.position,
                    (SELECT count(*) FROM playlist_track pt WHERE pt.playlist_id = p.id), p.color,
                    CASE p.kind WHEN 'folder' THEN p.smart_rules END
             FROM playlist p JOIN tree ON tree.id = p.id
             ORDER BY tree.sort",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Playlist {
                id: r.get(0)?,
                parent_id: r.get(1)?,
                name: r.get(2)?,
                kind: PlaylistKind::parse(&r.get::<_, String>(3)?)
                    .unwrap_or(PlaylistKind::Playlist),
                position: r.get(4)?,
                track_count: r.get(5)?,
                color: r.get(6)?,
                group_by: r
                    .get::<_, Option<String>>(7)?
                    .and_then(|f| SmartFolder::parse(&f))
                    .map(|f| f.group_by),
            })
        })?;
        let mut lists: Vec<Playlist> = rows.collect::<rusqlite::Result<_>>()?;
        for p in lists.iter_mut().filter(|p| p.kind == PlaylistKind::Smart) {
            p.track_count = self.playlist_tracks(p.id)?.len() as u32;
        }
        self.order_groups(&mut lists)?;
        Ok(lists)
    }

    pub fn track(&self, id: TrackId) -> Result<Option<Track>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {TRACK_COLUMNS} FROM track WHERE id = ?1"),
                [id],
                track_from_row,
            )
            .optional()?)
    }

    pub fn cues(&self, track: TrackId) -> Result<Vec<Cue>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT hot_cue, start_us, end_us, color, comment, active_loop FROM cue
             WHERE track_id = ?1 ORDER BY hot_cue IS NOT NULL, hot_cue, start_us",
        )?;
        let rows = stmt.query_map([track], cue_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The collection track whose audio file is `path`, if any.
    pub fn track_by_path(&self, path: &str) -> Result<Option<TrackId>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT id FROM track WHERE path = ?1 AND {IN_COLLECTION}"
            ))?
            .query_row([path], |r| r.get(0))
            .optional()?)
    }

    /// The collection track a file on this computer is: the one using it, or
    /// the one `add_files` made from it, whose copy has another path.
    pub fn track_from_file(&self, path: &str) -> Result<Option<(TrackId, String)>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT id, path FROM track WHERE {IN_COLLECTION} AND (path = ?1 OR id IN (
                     SELECT track_id FROM track_source
                     WHERE source = 'files' AND source_library = 'local' AND source_id = ?1))
                 ORDER BY path = ?1 DESC LIMIT 1"
            ))?
            .query_row([path], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    /// A collection track that looks like the same recording: the same title
    /// and artist (ignoring case) and, when both are known, a length within
    /// two seconds.
    // ponytail: matched by tags, not audio; compare audio if different
    // recordings with the same tags get merged.
    pub fn same_song(
        &self,
        title: &str,
        artist: Option<&str>,
        duration_secs: Option<f64>,
    ) -> Result<Option<TrackId>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT id FROM track WHERE title = ?1 COLLATE NOCASE
                   AND coalesce(artist, '') = coalesce(?2, '') COLLATE NOCASE
                   AND (?3 IS NULL OR duration_secs IS NULL OR abs(duration_secs - ?3) <= 2)
                   AND {IN_COLLECTION}
                 ORDER BY id LIMIT 1"
            ))?
            .query_row(params![title, artist, duration_secs], |r| r.get(0))
            .optional()?)
    }

    /// When the track last changed in TuneOx, in ms since 1970.
    pub fn updated_at(&self, track: TrackId) -> Result<Option<i64>> {
        Ok(self
            .conn
            .prepare_cached("SELECT updated_at FROM track WHERE id = ?1")?
            .query_row([track], |r| r.get(0))
            .optional()?)
    }

    /// Tracks whose beat grid is stale (see `Import::mark_grid_stale`).
    pub fn stale_grids(&self) -> Result<Vec<TrackId>> {
        Ok(self
            .conn
            .prepare("SELECT track_id FROM beat_grid WHERE stale")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Whether the track's beat grid is stale (see `Import::mark_grid_stale`).
    pub fn grid_stale(&self, track: TrackId) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT stale FROM beat_grid WHERE track_id = ?1",
                [track],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub fn beat_grid(&self, track: TrackId) -> Result<Option<BeatGrid>> {
        let bytes: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT beats FROM beat_grid WHERE track_id = ?1",
                [track],
                |r| r.get(0),
            )
            .optional()?;
        Ok(bytes.and_then(|b| BeatGrid::from_bytes(&b)))
    }

    /// A beat grid edited in TuneOx (`None` removes it). Re-imports keep it,
    /// and the track's BPM follows it.
    pub fn edit_beat_grid(&self, track: TrackId, grid: Option<&BeatGrid>) -> Result<()> {
        if self.analysis_locked(track)? {
            return Err(Error::InvalidEdit(
                "this track's analysis is locked; unlock it to edit the beat grid".into(),
            ));
        }
        let tx = self.conn.unchecked_transaction()?;
        touch(&tx, track)?;
        match grid {
            Some(grid) => {
                tx.execute(
                    "INSERT OR REPLACE INTO beat_grid (track_id, beats) VALUES (?1, ?2)",
                    params![track, grid.to_bytes()],
                )?;
                if let Some(bpm) = grid.average_bpm() {
                    tx.execute(
                        "UPDATE track SET bpm = ?2 WHERE id = ?1",
                        params![track, (bpm * 100.0).round() / 100.0],
                    )?;
                }
            }
            None => {
                tx.execute("DELETE FROM beat_grid WHERE track_id = ?1", [track])?;
            }
        }
        tx.execute("UPDATE track SET grid_edited = 1 WHERE id = ?1", [track])?;
        tx.commit()?;
        Ok(())
    }

    pub fn search(&self, query: &SearchQuery) -> Result<Vec<Track>> {
        let mut from = "track".to_string();
        // The collection only: not trashed, and not a stick track kept just
        // so a deck can load it.
        let mut conditions = vec![format!(
            "track.id IN (SELECT id FROM track WHERE {IN_COLLECTION})"
        )];
        let mut args: Vec<Box<dyn ToSql>> = Vec::new();
        let mut order = "track.artist COLLATE NOCASE, track.title COLLATE NOCASE";

        if let Some(fts) = query.text.as_deref().and_then(fts_query) {
            from = "track JOIN track_search ON track_search.rowid = track.id".to_string();
            conditions.push("track_search MATCH ?".to_string());
            args.push(Box::new(fts));
            order = "bm25(track_search)";
        }
        if let Some(min) = query.bpm_min {
            conditions.push("track.bpm >= ?".to_string());
            args.push(Box::new(min));
        }
        if let Some(max) = query.bpm_max {
            conditions.push("track.bpm <= ?".to_string());
            args.push(Box::new(max));
        }
        if let Some(key) = query.key {
            conditions.push("track.musical_key = ?".to_string());
            args.push(Box::new(key.to_string()));
        }
        if let Some(key) = query.compatible_with {
            conditions.push("track.musical_key IN (?, ?, ?, ?)".to_string());
            for k in key.compatible_keys() {
                args.push(Box::new(k.to_string()));
            }
        }
        if let Some(genre) = &query.genre {
            conditions.push("track.genre = ? COLLATE NOCASE".to_string());
            args.push(Box::new(genre.clone()));
        }
        if let Some(playlist) = query.playlist {
            // Through `playlist_tracks`: a smart playlist has no stored rows.
            conditions.push("track.id IN (SELECT value FROM json_each(?))".to_string());
            let ids: Vec<String> = self
                .playlist_tracks(playlist)?
                .iter()
                .map(TrackId::to_string)
                .collect();
            args.push(Box::new(format!("[{}]", ids.join(","))));
        }
        let filter = format!("WHERE {}", conditions.join(" AND "));
        let columns = TRACK_COLUMNS
            .split(", ")
            .map(|c| format!("track.{c}"))
            .collect::<Vec<_>>()
            .join(", ");
        args.push(Box::new(query.limit.max(1)));
        let sql = format!("SELECT {columns} FROM {from} {filter} ORDER BY {order} LIMIT ?");
        let mut stmt = self.conn.prepare(&sql)?;
        let params: Vec<&dyn ToSql> = args.iter().map(|a| a.as_ref()).collect();
        let rows = stmt.query_map(params.as_slice(), track_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn playlist(&self, id: PlaylistId) -> Result<Option<Playlist>> {
        Ok(self
            .playlists()?
            .into_iter()
            .find(|playlist| playlist.id == id))
    }

    /// Tracks in ID order, a page at a time.
    pub fn tracks(&self, offset: u32, limit: u32) -> Result<Vec<Track>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {TRACK_COLUMNS} FROM track WHERE {IN_COLLECTION} ORDER BY id LIMIT ?1 OFFSET ?2"
        ))?;
        let rows = stmt.query_map([limit, offset], track_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Track IDs of a playlist, in order.
    /// A smart playlist's come from its rules.
    pub fn playlist_tracks(&self, playlist: PlaylistId) -> Result<Vec<TrackId>> {
        if let Some(rules) = self.smart_rules(playlist)? {
            return self.smart_tracks(&rules);
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT track_id FROM playlist_track WHERE playlist_id = ?1 ORDER BY position",
        )?;
        let rows = stmt.query_map([playlist], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // Edits ------------------------------------------------------------------
    //
    // Single changes made in TuneOx (the decks, later the editor). Each one
    // touches only what it names, bumps the track's `updated_at` and marks
    // the track's cues or gain as edited, so a re-import keeps them.

    /// Adds one cue to a track, leaving its other cues alone. A hot cue
    /// replaces whatever was in its slot.
    pub fn add_cue(&self, track: TrackId, cue: &Cue) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        touch(&tx, track)?;
        mark_cues_edited(&tx, track)?;
        if let Some(slot) = cue.hot_cue {
            tx.prepare_cached("DELETE FROM cue WHERE track_id = ?1 AND hot_cue = ?2")?
                .execute(params![track, slot])?;
        }
        tx.prepare_cached(
            "INSERT INTO cue (track_id, hot_cue, start_us, end_us, color, comment, source_kind, active_loop)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7)",
        )?
        .execute(params![
            track,
            cue.hot_cue,
            cue.start_us,
            cue.end_us,
            cue.color,
            cue.comment,
            cue.active_loop
        ])?;
        tx.commit()?;
        Ok(())
    }

    /// Changes a cue's colour (`Some(None)`: the slot's default), comment
    /// (`Some(None)`: none) and/or active-loop flag. `hot_cue` picks a hot cue; without it,
    /// the memory cues and loops starting at `start_us`. Returns the cues as
    /// they were, empty if there was no such cue.
    pub fn edit_cue(
        &self,
        track: TrackId,
        hot_cue: Option<u8>,
        start_us: i64,
        color: Option<Option<u8>>,
        comment: Option<Option<&str>>,
        active_loop: Option<bool>,
    ) -> Result<Vec<Cue>> {
        let tx = self.conn.unchecked_transaction()?;
        touch(&tx, track)?;
        let matches = "track_id = ?1 AND (hot_cue = ?2 OR (?2 IS NULL AND hot_cue IS NULL AND start_us = ?3))";
        let before: Vec<Cue> = tx
            .prepare(&format!(
                "SELECT hot_cue, start_us, end_us, color, comment, active_loop FROM cue WHERE {matches}"
            ))?
            .query_map(params![track, hot_cue, start_us], cue_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        if !before.is_empty() {
            tx.execute(
                &format!(
                    "UPDATE cue SET color = CASE WHEN ?4 THEN ?5 ELSE color END,
                         comment = CASE WHEN ?6 THEN ?7 ELSE comment END,
                         active_loop = coalesce(?8, active_loop)
                     WHERE {matches}"
                ),
                params![
                    track,
                    hot_cue,
                    start_us,
                    color.is_some(),
                    color.flatten(),
                    comment.is_some(),
                    comment.flatten().filter(|c| !c.is_empty()),
                    active_loop,
                ],
            )?;
            mark_cues_edited(&tx, track)?;
        }
        tx.commit()?;
        Ok(before)
    }

    /// Replaces all of a track's cues, as an edit (a re-import keeps them).
    pub fn set_cues(&self, track: TrackId, cues: &[Cue]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        touch(&tx, track)?;
        mark_cues_edited(&tx, track)?;
        tx.prepare_cached("DELETE FROM cue WHERE track_id = ?1")?
            .execute([track])?;
        let mut insert = tx.prepare_cached(
            "INSERT INTO cue (track_id, hot_cue, start_us, end_us, color, comment, active_loop, source_kind)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL)",
        )?;
        for cue in cues {
            insert.execute(params![
                track,
                cue.hot_cue,
                cue.start_us,
                cue.end_us,
                cue.color,
                cue.comment,
                cue.active_loop
            ])?;
        }
        drop(insert);
        tx.commit()?;
        Ok(())
    }

    /// Deletes a track's hot cue in `slot` (0 = A … 15 = P). Returns whether
    /// there was one.
    pub fn delete_hot_cue(&self, track: TrackId, slot: u8) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        touch(&tx, track)?;
        let deleted = tx
            .prepare_cached("DELETE FROM cue WHERE track_id = ?1 AND hot_cue = ?2")?
            .execute(params![track, slot])?;
        if deleted > 0 {
            mark_cues_edited(&tx, track)?;
        }
        tx.commit()?;
        Ok(deleted > 0)
    }

    /// Deletes one of a track's memory cues or loops: the one starting at
    /// `start_us`, preferring one that also ends at `end_us`. Returns
    /// whether one matched.
    pub fn delete_memory_cue(
        &self,
        track: TrackId,
        start_us: i64,
        end_us: Option<i64>,
    ) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        touch(&tx, track)?;
        let deleted = tx
            .prepare_cached(
                "DELETE FROM cue WHERE id = (
                     SELECT id FROM cue
                     WHERE track_id = ?1 AND hot_cue IS NULL AND start_us = ?2
                     ORDER BY end_us IS ?3 DESC, id LIMIT 1)",
            )?
            .execute(params![track, start_us, end_us])?;
        if deleted > 0 {
            mark_cues_edited(&tx, track)?;
        }
        tx.commit()?;
        Ok(deleted > 0)
    }

    /// Sets a track's auto gain in dB (rekordbox saves a manual A-GAIN
    /// trim the same way: it becomes the track's gain). Returns whether it
    /// changed.
    pub fn set_auto_gain(&self, track: TrackId, db: Option<f64>) -> Result<bool> {
        let changed = self
            .conn
            .prepare_cached(
                "UPDATE track SET auto_gain_db = ?2, gain_edited = 1, updated_at = ?3
                 WHERE id = ?1 AND auto_gain_db IS NOT ?2",
            )?
            .execute(params![track, db, now_ms()])?;
        if changed == 0 && self.track(track)?.is_none() {
            return Err(Error::NoTrack(track));
        }
        Ok(changed > 0)
    }

    /// Whether the track's gain was set in TuneOx (A-GAIN) rather than
    /// imported. False for a track that isn't there.
    pub fn gain_edited(&self, track: TrackId) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT gain_edited FROM track WHERE id = ?1",
                [track],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Folder holding a track's analysis files, if it has any.
    pub fn analysis_dir(&self, track: TrackId) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT analysis_dir FROM track WHERE id = ?1",
                [track],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Collection tracks whose analysis files are under `folder` (a stick):
    /// they'd lose their waveforms, grid and cues when it's unplugged.
    pub fn analysis_under(&self, folder: &str) -> Result<Vec<(TrackId, String)>> {
        let prefix = format!("{}/", folder.trim_end_matches('/'));
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, analysis_dir FROM track WHERE {IN_COLLECTION}
             AND substr(analysis_dir, 1, length(?1)) = ?1"
        ))?;
        let rows = stmt.query_map([prefix], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Points a track at the folder now holding its analysis files.
    pub fn set_analysis_dir(&self, track: TrackId, dir: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE track SET analysis_dir = ?2 WHERE id = ?1",
            params![track, dir],
        )?;
        Ok(())
    }
}

/// An import in progress. See [`Library::import`].
pub struct Import<'a> {
    tx: Transaction<'a>,
    source: String,
    source_library: String,
    now: i64,
}

impl Import<'_> {
    /// The track with this file path, if the library has one.
    pub fn track_at(&self, path: &str) -> Result<Option<TrackId>> {
        Ok(self
            .tx
            .prepare_cached("SELECT id FROM track WHERE path = ?1")?
            .query_row([path], |r| r.get(0))
            .optional()?)
    }

    /// The track this import's `source_id` was last recorded for, with its
    /// file path, if any.
    pub fn track_for_source(&self, source_id: &str) -> Result<Option<(TrackId, String)>> {
        Ok(self
            .tx
            .prepare_cached(
                "SELECT s.track_id, t.path FROM track_source s JOIN track t ON t.id = s.track_id
                 WHERE s.source = ?1 AND s.source_library = ?2 AND s.source_id = ?3",
            )?
            .query_row(params![self.source, self.source_library, source_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?)
    }

    /// Points a track at a new file (a copy in the TuneOx folder). Re-imports
    /// keep the new path.
    pub fn set_path(&self, id: TrackId, path: &str) -> Result<()> {
        let changed = self.tx.execute(
            "UPDATE track SET path = ?2, path_edited = 1, updated_at = ?3 WHERE id = ?1",
            params![id, path, self.now],
        )?;
        if changed == 0 {
            return Err(Error::NoTrack(id));
        }
        Ok(())
    }

    /// Points a track at a different file of the same song (a better copy):
    /// the path and the file's own details (type, sample rate, bit depth,
    /// bitrate, size, length) come from `file`; tags, cues, beat grid and
    /// playlists stay. Its quality check is dropped so the new file is checked.
    pub fn replace_file(&self, id: TrackId, file: &TrackInfo) -> Result<()> {
        let changed = self.tx.execute(
            "UPDATE track SET path = ?2, path_edited = 1, file_type = ?3, sample_rate = ?4,
                bit_depth = ?5, bitrate = ?6, file_size = ?7,
                duration_secs = coalesce(?8, duration_secs), updated_at = ?9
             WHERE id = ?1",
            params![
                id,
                file.path,
                file.file_type.map(FileType::as_str),
                file.sample_rate,
                file.bit_depth,
                file.bitrate,
                file.file_size,
                file.duration_secs,
                self.now
            ],
        )?;
        if changed == 0 {
            return Err(Error::NoTrack(id));
        }
        self.tx
            .execute("DELETE FROM track_check WHERE track_id = ?1", [id])?;
        Ok(())
    }

    /// Brings a track back into the collection, whether it's in the trash or
    /// the trash was emptied (used when its file is added again).
    pub fn untrash(&self, id: TrackId) -> Result<()> {
        self.tx
            .execute("UPDATE track SET trashed_at = NULL WHERE id = ?1", [id])?;
        self.tx
            .execute("DELETE FROM trash_entry WHERE track_id = ?1", [id])?;
        Ok(())
    }

    /// Today's local date, `YYYY-MM-DD`.
    pub fn today(&self) -> Result<String> {
        Ok(self
            .tx
            .query_row("SELECT date('now', 'localtime')", [], |r| r.get(0))?)
    }

    /// Inserts or updates a track by its source ID. A track whose file path
    /// is already in the library is merged with it rather than duplicated.
    pub fn upsert_track(
        &self,
        source_id: &str,
        info: &TrackInfo,
        analysis_dir: Option<&str>,
    ) -> Result<Upserted> {
        let by_source = self.track_for_source(source_id)?.map(|(id, _)| id);
        let by_path: Option<TrackId> = self
            .tx
            .prepare_cached("SELECT id FROM track WHERE path = ?1")?
            .query_row([&info.path], |r| r.get(0))
            .optional()?;

        let upserted = match by_path.or(by_source) {
            Some(id) => {
                self.tx
                    .prepare_cached(
                        "UPDATE track SET path = CASE WHEN path_edited THEN path ELSE ?2 END,
                            title = CASE WHEN meta_edited THEN title ELSE ?3 END,
                            artist = CASE WHEN meta_edited THEN artist ELSE ?4 END,
                            album = CASE WHEN meta_edited THEN album ELSE ?5 END,
                            genre = CASE WHEN meta_edited THEN genre ELSE ?6 END,
                            label = CASE WHEN meta_edited THEN label ELSE ?7 END,
                            remixer = CASE WHEN meta_edited THEN remixer ELSE ?8 END,
                            comment = CASE WHEN meta_edited THEN comment ELSE ?9 END,
                            musical_key = CASE WHEN analysis_locked THEN musical_key ELSE ?10 END,
                            bpm = CASE WHEN grid_edited OR analysis_locked THEN bpm ELSE ?11 END,
                            duration_secs = CASE WHEN path_edited THEN duration_secs ELSE ?12 END, rating = ?13,
                            color = ?14,
                            -- A track pointed at another file keeps that file's details.
                            file_type = CASE WHEN path_edited THEN file_type ELSE ?15 END,
                            sample_rate = CASE WHEN path_edited THEN sample_rate ELSE ?16 END,
                            bit_depth = CASE WHEN path_edited THEN bit_depth ELSE ?17 END,
                            bitrate = CASE WHEN path_edited THEN bitrate ELSE ?18 END,
                            file_size = CASE WHEN path_edited THEN file_size ELSE ?19 END, play_count = ?20,
                            year = CASE WHEN meta_edited THEN year ELSE ?21 END,
                            track_number = CASE WHEN meta_edited THEN track_number ELSE ?22 END,
                            date_added = ?23,
                            analysis_dir = coalesce(?24, analysis_dir), updated_at = ?25,
                            auto_gain_db = CASE WHEN gain_edited THEN auto_gain_db ELSE ?26 END,
                            composer = CASE WHEN meta_edited THEN composer ELSE ?27 END
                         WHERE id = ?1",
                    )?
                    .execute(params![
                        id,
                        info.path,
                        info.title,
                        info.artist,
                        info.album,
                        info.genre,
                        info.label,
                        info.remixer,
                        info.comment,
                        info.key.map(|k| k.to_string()),
                        info.bpm,
                        info.duration_secs,
                        info.rating,
                        info.color.map(TrackColor::as_str),
                        info.file_type.map(FileType::as_str),
                        info.sample_rate,
                        info.bit_depth,
                        info.bitrate,
                        info.file_size,
                        info.play_count,
                        info.year,
                        info.track_number,
                        info.date_added,
                        analysis_dir,
                        self.now,
                        info.auto_gain_db,
                        info.composer,
                    ])?;
                Upserted { id, created: false }
            }
            None => {
                self.tx
                    .prepare_cached(
                        "INSERT INTO track (uuid, path, title, artist, album, genre, label,
                            remixer, comment, musical_key, bpm, duration_secs, rating, color,
                            file_type, sample_rate, bit_depth, bitrate, file_size, play_count,
                            year, track_number, date_added, analysis_dir, created_at, updated_at,
                            auto_gain_db, composer)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                            ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?25, ?26, ?27)",
                    )?
                    .execute(params![
                        uuid::Uuid::now_v7().to_string(),
                        info.path,
                        info.title,
                        info.artist,
                        info.album,
                        info.genre,
                        info.label,
                        info.remixer,
                        info.comment,
                        info.key.map(|k| k.to_string()),
                        info.bpm,
                        info.duration_secs,
                        info.rating,
                        info.color.map(TrackColor::as_str),
                        info.file_type.map(FileType::as_str),
                        info.sample_rate,
                        info.bit_depth,
                        info.bitrate,
                        info.file_size,
                        info.play_count,
                        info.year,
                        info.track_number,
                        info.date_added,
                        analysis_dir,
                        self.now,
                        info.auto_gain_db,
                        info.composer,
                    ])?;
                Upserted {
                    id: self.tx.last_insert_rowid(),
                    created: true,
                }
            }
        };
        self.tx
            .prepare_cached(
                "INSERT OR REPLACE INTO track_source (source, source_library, source_id, track_id)
                 VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![
                self.source,
                self.source_library,
                source_id,
                upserted.id
            ])?;
        Ok(upserted)
    }

    /// Records that `source_id` refers to an existing track, without
    /// changing the track.
    pub fn link_source(&self, source_id: &str, track: TrackId) -> Result<()> {
        self.tx
            .prepare_cached(
                "INSERT OR REPLACE INTO track_source (source, source_library, source_id, track_id)
                 VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![self.source, self.source_library, source_id, track])?;
        Ok(())
    }

    /// Replaces all of a track's cues, unless they were edited in TuneOx: then
    /// they're kept as they are and this returns `false`. `source_kind` is the
    /// raw cue type from the import source, kept so mappings can be corrected
    /// later.
    // ponytail: whole-track ownership; once TuneOx edits a track's cues, later
    // rekordbox cue changes to it are ignored. Per-cue three-way merge if that bites.
    pub fn replace_cues(&self, track: TrackId, cues: &[(Cue, Option<i64>)]) -> Result<bool> {
        let edited: bool = self
            .tx
            .prepare_cached("SELECT cues_edited FROM track WHERE id = ?1")?
            .query_row([track], |r| r.get(0))
            .optional()?
            .unwrap_or(false);
        if edited {
            return Ok(false);
        }
        self.tx
            .prepare_cached("DELETE FROM cue WHERE track_id = ?1")?
            .execute([track])?;
        let mut insert = self.tx.prepare_cached(
            "INSERT INTO cue (track_id, hot_cue, start_us, end_us, color, comment, source_kind, active_loop)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        for (cue, source_kind) in cues {
            insert.execute(params![
                track,
                cue.hot_cue,
                cue.start_us,
                cue.end_us,
                cue.color,
                cue.comment,
                source_kind,
                cue.active_loop
            ])?;
        }
        Ok(true)
    }

    /// Flags the track's beat grid as stale: it came from rekordbox analysis
    /// that is now missing, unreadable or empty. The grid is kept (it's
    /// usually still close) until a fresh one replaces it. Returns whether a
    /// grid was newly flagged.
    pub fn mark_grid_stale(&self, track: TrackId) -> Result<bool> {
        Ok(self
            .tx
            .prepare_cached(
                "UPDATE beat_grid SET stale = 1 WHERE track_id = ?1 AND NOT stale
                 AND (SELECT analysis_dir FROM track WHERE id = ?1) IS NOT NULL
                 AND NOT (SELECT grid_edited OR analysis_locked FROM track WHERE id = ?1)",
            )?
            .execute([track])?
            > 0)
    }

    /// Sets the track's beat grid, unless it was edited in TuneOx.
    pub fn set_beat_grid(&self, track: TrackId, grid: &BeatGrid) -> Result<()> {
        self.tx
            .prepare_cached(
                "INSERT OR REPLACE INTO beat_grid (track_id, beats)
                 SELECT ?1, ?2 WHERE NOT (SELECT grid_edited OR analysis_locked FROM track WHERE id = ?1)",
            )?
            .execute(params![track, grid.to_bytes()])?;
        Ok(())
    }

    pub fn upsert_playlist(
        &self,
        source_id: &str,
        parent: Option<PlaylistId>,
        name: &str,
        kind: PlaylistKind,
        position: u32,
        smart_rules: Option<&str>,
    ) -> Result<PlaylistUpsert> {
        let deleted = self
            .tx
            .prepare_cached(
                "SELECT 1 FROM playlist_tombstone
                 WHERE source = ?1 AND source_library = ?2 AND source_id = ?3",
            )?
            .exists(params![self.source, self.source_library, source_id])?;
        if deleted {
            return Ok(PlaylistUpsert::Deleted);
        }
        let existing: Option<(PlaylistId, bool)> = self
            .tx
            .prepare_cached(
                "SELECT id, edited FROM playlist
                 WHERE source = ?1 AND source_library = ?2 AND source_id = ?3",
            )?
            .query_row(params![self.source, self.source_library, source_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        Ok(PlaylistUpsert::Written(match existing {
            Some((id, true)) => return Ok(PlaylistUpsert::Kept(id)),
            Some((id, false)) => {
                self.tx
                    .prepare_cached(
                        "UPDATE playlist SET parent_id = ?2, name = ?3, kind = ?4,
                            position = ?5, smart_rules = ?6
                         WHERE id = ?1",
                    )?
                    .execute(params![
                        id,
                        parent,
                        name,
                        kind.as_str(),
                        position,
                        smart_rules
                    ])?;
                Upserted { id, created: false }
            }
            None => {
                self.tx
                    .prepare_cached(
                        "INSERT INTO playlist (uuid, parent_id, position, name, kind, smart_rules,
                            source, source_library, source_id)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    )?
                    .execute(params![
                        uuid::Uuid::now_v7().to_string(),
                        parent,
                        position,
                        name,
                        kind.as_str(),
                        smart_rules,
                        self.source,
                        self.source_library,
                        source_id
                    ])?;
                Upserted {
                    id: self.tx.last_insert_rowid(),
                    created: true,
                }
            }
        }))
    }

    pub fn replace_playlist_tracks(&self, playlist: PlaylistId, tracks: &[TrackId]) -> Result<()> {
        self.tx
            .prepare_cached("DELETE FROM playlist_track WHERE playlist_id = ?1")?
            .execute([playlist])?;
        // Tracks removed in TuneOx stay out of re-imported playlists.
        let mut trashed = self
            .tx
            .prepare_cached("SELECT trashed_at IS NOT NULL FROM track WHERE id = ?1")?;
        let mut insert = self.tx.prepare_cached(
            "INSERT INTO playlist_track (playlist_id, position, track_id) VALUES (?1, ?2, ?3)",
        )?;
        let mut position = 0i64;
        for track in tracks {
            if trashed
                .query_row([track], |r| r.get::<_, bool>(0))
                .optional()?
                == Some(true)
            {
                continue;
            }
            insert.execute(params![playlist, position, track])?;
            position += 1;
        }
        Ok(())
    }

    pub fn commit(self) -> Result<()> {
        self.tx.commit()?;
        Ok(())
    }
}

const TRACK_COLUMNS: &str = "id, path, title, artist, album, genre, label, remixer, comment, \
    musical_key, bpm, duration_secs, rating, color, file_type, sample_rate, bit_depth, bitrate, \
    file_size, play_count, year, track_number, date_added, auto_gain_db, analysis_locked, composer";

fn track_from_row(r: &Row) -> rusqlite::Result<Track> {
    Ok(Track {
        id: r.get(0)?,
        info: TrackInfo {
            path: r.get(1)?,
            title: r.get(2)?,
            artist: r.get(3)?,
            album: r.get(4)?,
            genre: r.get(5)?,
            label: r.get(6)?,
            remixer: r.get(7)?,
            comment: r.get(8)?,
            key: r
                .get::<_, Option<String>>(9)?
                .and_then(|k| MusicalKey::parse(&k)),
            bpm: r.get(10)?,
            duration_secs: r.get(11)?,
            rating: r.get(12)?,
            color: r
                .get::<_, Option<String>>(13)?
                .and_then(|c| TrackColor::parse(&c)),
            file_type: r
                .get::<_, Option<String>>(14)?
                .and_then(|t| FileType::parse(&t)),
            sample_rate: r.get(15)?,
            bit_depth: r.get(16)?,
            bitrate: r.get(17)?,
            file_size: r.get(18)?,
            play_count: r.get(19)?,
            year: r.get(20)?,
            track_number: r.get(21)?,
            date_added: r.get(22)?,
            auto_gain_db: r.get(23)?,
            analysis_locked: r.get(24)?,
            composer: r.get(25)?,
        },
    })
}

/// Turns free text into an FTS5 query: every word must match as a prefix.
fn fts_query(text: &str) -> Option<String> {
    let terms: Vec<String> = text
        .split_whitespace()
        .map(|word| word.replace('"', ""))
        .filter(|word| !word.is_empty())
        .map(|word| format!("\"{word}\"*"))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Bumps a track's `updated_at`, failing if there's no such track.
fn touch(tx: &Transaction, track: TrackId) -> Result<()> {
    let found = tx
        .prepare_cached("UPDATE track SET updated_at = ?2 WHERE id = ?1")?
        .execute(params![track, now_ms()])?;
    if found == 0 {
        return Err(Error::NoTrack(track));
    }
    Ok(())
}

fn cue_from_row(r: &rusqlite::Row) -> rusqlite::Result<Cue> {
    Ok(Cue {
        hot_cue: r.get(0)?,
        start_us: r.get(1)?,
        end_us: r.get(2)?,
        color: r.get(3)?,
        comment: r.get(4)?,
        active_loop: r.get(5)?,
    })
}

fn mark_cues_edited(tx: &Transaction, track: TrackId) -> Result<()> {
    tx.prepare_cached("UPDATE track SET cues_edited = 1 WHERE id = ?1")?
        .execute([track])?;
    Ok(())
}

mod analysis;
mod backup;
mod banks;
mod censors;
mod change_sets;
mod checks;
mod history;
mod merge;
mod my_tags;
mod playlists;
mod smart;
mod tracks;
mod trash;
mod undo;

pub use backup::BackupFile;
pub use banks::{BANK_PADS, BankCue, HotCueBank};
pub use censors::Censor;
pub use change_sets::{ChangeSet, RowChange, StagedStep};
pub use checks::QualityCheck;
pub use history::{History, HistoryEntry, Played};
pub use my_tags::{MyTag, MyTagUpsert};
pub use tracks::TrackEdit;
pub use undo::{BACKGROUND, Edit, FileWrite, Recording};
#[cfg(test)]
mod tests;
