//! Play history: what was played, session by session. Sessions come home
//! from the players' histories on USB sticks. Each play is matched to a
//! collection track by title and file size (export copies audio byte for
//! byte), or title and artist when a size is unknown, and keeps its title
//! and artist when nothing matches.

use rusqlite::{OptionalExtension, params};
use tuneox_core::TrackId;

use crate::{IN_COLLECTION, Library, Result};

/// A track a player played, as the stick describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Played {
    pub title: String,
    pub artist: String,
    pub file_size: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct History {
    pub id: i64,
    /// As the player named it, e.g. "HISTORY 001".
    pub name: String,
    /// Where it came from, e.g. the stick's name.
    pub source: String,
    /// When it came home, in milliseconds since 1970.
    pub imported_at: i64,
    pub plays: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    /// The collection track, if one matched.
    pub track_id: Option<TrackId>,
    pub title: String,
    pub artist: String,
}

impl Library {
    /// Brings a player's history home. A player keeps adding to a session
    /// until the stick is next exported, so when the newest history from
    /// `source` with this name is the start of `plays`, it's extended rather
    /// than added again. Matched tracks' play counts go up by the new plays.
    /// Returns how many plays were new.
    pub fn add_history(&self, source: &str, name: &str, plays: &[Played]) -> Result<u32> {
        self.history_plays(source, name, plays, true)
    }

    /// Like [`Library::add_history`] but leaves play counts alone: for
    /// histories imported with the play counts they're already part of
    /// (rekordbox's `DJPlayCount`).
    pub fn import_history(&self, source: &str, name: &str, plays: &[Played]) -> Result<u32> {
        self.history_plays(source, name, plays, false)
    }

    fn history_plays(
        &self,
        source: &str,
        name: &str,
        plays: &[Played],
        count: bool,
    ) -> Result<u32> {
        let tx = self.conn.unchecked_transaction()?;
        let last: Option<i64> = tx
            .query_row(
                "SELECT id FROM history WHERE source = ?1 AND name = ?2 ORDER BY id DESC LIMIT 1",
                params![source, name],
                |r| r.get(0),
            )
            .optional()?;
        let old: Vec<(String, String)> = match last {
            Some(id) => tx
                .prepare("SELECT title, artist FROM history_entry WHERE history_id = ?1 ORDER BY position")?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?,
            None => Vec::new(),
        };
        let continues = last.is_some()
            && old.len() <= plays.len()
            && old
                .iter()
                .zip(plays)
                .all(|((t, a), p)| *t == p.title && *a == p.artist);
        let (id, start) = match last {
            Some(id) if continues => (id, old.len()),
            _ if plays.is_empty() => return Ok(0),
            _ => {
                tx.execute(
                    "INSERT INTO history (source, name, imported_at) VALUES (?1, ?2, ?3)",
                    params![source, name, crate::now_ms()],
                )?;
                (tx.last_insert_rowid(), 0)
            }
        };
        // Same title, and the same file size; or, when either side doesn't
        // know its size, the same artist.
        let mut find = tx.prepare(&format!(
            "SELECT id FROM track WHERE {IN_COLLECTION} AND title = ?2 COLLATE NOCASE
               AND CASE WHEN ?1 > 0 AND file_size > 0 THEN file_size = ?1
                        ELSE coalesce(artist, '') = ?3 COLLATE NOCASE END
             ORDER BY id LIMIT 1"
        ))?;
        for (position, p) in plays.iter().enumerate().skip(start) {
            let track: Option<TrackId> = find
                .query_row(params![p.file_size as i64, p.title, p.artist], |r| r.get(0))
                .optional()?;
            tx.execute(
                "INSERT INTO history_entry (history_id, position, track_id, title, artist)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, position as i64, track, p.title, p.artist],
            )?;
            if let Some(track) = track.filter(|_| count) {
                tx.execute(
                    "UPDATE track SET play_count = play_count + 1 WHERE id = ?1",
                    [track],
                )?;
            }
        }
        drop(find);
        tx.commit()?;
        Ok((plays.len() - start) as u32)
    }

    /// All sessions, newest first.
    pub fn histories(&self) -> Result<Vec<History>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, source, imported_at,
                    (SELECT count(*) FROM history_entry WHERE history_id = history.id)
             FROM history ORDER BY imported_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(History {
                id: r.get(0)?,
                name: r.get(1)?,
                source: r.get(2)?,
                imported_at: r.get(3)?,
                plays: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A session's plays, in order. Empty if there's no such session.
    /// Tracks played in the same history as `track`.
    pub fn played_alongside(&self, track: TrackId) -> Result<Vec<TrackId>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT b.track_id FROM history_entry a
             JOIN history_entry b ON b.history_id = a.history_id
             WHERE a.track_id = ?1 AND b.track_id IS NOT NULL AND b.track_id != ?1",
        )?;
        let rows = stmt.query_map([track], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn history_entries(&self, id: i64) -> Result<Vec<HistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT track_id, title, artist FROM history_entry WHERE history_id = ?1 ORDER BY position",
        )?;
        let rows = stmt.query_map([id], |r| {
            Ok(HistoryEntry {
                track_id: r.get(0)?,
                title: r.get(1)?,
                artist: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
