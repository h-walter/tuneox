//! The trash: tracks removed from the collection, which can be restored.
//! The audio files are never touched.

use rusqlite::{OptionalExtension, Transaction, params};
use tuneox_core::{Track, TrackId};

use crate::{Error, Library, Result, TRACK_COLUMNS, track_from_row};

/// `trashed_at` once the trash is emptied: hidden for good, but kept so a
/// re-import doesn't bring the track back.
const EMPTIED: i64 = -1;

impl Library {
    /// Moves tracks to the trash: out of the collection and out of their
    /// playlists, remembering where they were. Returns how many moved.
    pub fn trash_tracks(&self, ids: &[TrackId]) -> Result<u64> {
        let tx = self.conn.unchecked_transaction()?;
        let now = crate::now_ms();
        let mut moved = 0;
        for &id in ids {
            let state: Option<Option<i64>> = tx
                .query_row("SELECT trashed_at FROM track WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .optional()?;
            match state {
                None => return Err(Error::NoTrack(id)),
                Some(Some(_)) => continue, // already in the trash
                Some(None) => {}
            }
            tx.execute(
                "INSERT INTO trash_entry (track_id, playlist_id, position)
                 SELECT track_id, playlist_id, position FROM playlist_track WHERE track_id = ?1",
                [id],
            )?;
            let playlists: Vec<i64> = tx
                .prepare("SELECT DISTINCT playlist_id FROM playlist_track WHERE track_id = ?1")?
                .query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for playlist in playlists {
                let mut tracks = tracks_of(&tx, playlist)?;
                tracks.retain(|&t| t != id);
                rewrite(&tx, playlist, &tracks)?;
            }
            tx.execute(
                "UPDATE track SET trashed_at = ?2, updated_at = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            moved += 1;
        }
        tx.commit()?;
        Ok(moved)
    }

    /// Tracks in the trash, most recently removed first, with when (ms).
    pub fn trash(&self) -> Result<Vec<(Track, i64)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {TRACK_COLUMNS}, trashed_at FROM track WHERE trashed_at > 0
             ORDER BY trashed_at DESC, id"
        ))?;
        let columns = TRACK_COLUMNS.split(", ").count();
        let rows = stmt.query_map([], |r| Ok((track_from_row(r)?, r.get(columns)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Takes tracks out of the trash and puts them back in the playlists
    /// they were in (at their old place, or the end if the playlist is now
    /// shorter). Tracks not in the trash are skipped. Returns how many came back.
    pub fn restore_tracks(&self, ids: &[TrackId]) -> Result<u64> {
        let tx = self.conn.unchecked_transaction()?;
        let mut restored = 0;
        for &id in ids {
            let changed = tx.execute(
                "UPDATE track SET trashed_at = NULL, updated_at = ?2
                 WHERE id = ?1 AND trashed_at > 0",
                params![id, crate::now_ms()],
            )?;
            if changed == 0 {
                continue;
            }
            let entries: Vec<(i64, i64)> = tx
                .prepare(
                    "SELECT playlist_id, position FROM trash_entry
                     WHERE track_id = ?1 ORDER BY playlist_id, position",
                )?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (playlist, position) in entries {
                let mut tracks = tracks_of(&tx, playlist)?;
                tracks.insert((position as usize).min(tracks.len()), id);
                rewrite(&tx, playlist, &tracks)?;
            }
            tx.execute("DELETE FROM trash_entry WHERE track_id = ?1", [id])?;
            restored += 1;
        }
        tx.commit()?;
        Ok(restored)
    }

    /// Empties the trash, or just `ids` from it: those tracks leave TuneOx
    /// for good (their files stay on disk). Returns how many went.
    pub fn empty_trash(&self, ids: Option<&[TrackId]>) -> Result<u64> {
        let tx = self.conn.unchecked_transaction()?;
        let emptied = match ids {
            None => tx.execute(
                "UPDATE track SET trashed_at = ?1 WHERE trashed_at > 0",
                [EMPTIED],
            )?,
            Some(ids) => {
                let mut n = 0;
                for &id in ids {
                    n += tx.execute(
                        "UPDATE track SET trashed_at = ?2 WHERE id = ?1 AND trashed_at > 0",
                        params![id, EMPTIED],
                    )?;
                }
                n
            }
        };
        tx.execute(
            "DELETE FROM trash_entry WHERE track_id IN (SELECT id FROM track WHERE trashed_at = ?1)",
            [EMPTIED],
        )?;
        tx.commit()?;
        Ok(emptied as u64)
    }
}

fn tracks_of(tx: &Transaction, playlist: i64) -> Result<Vec<TrackId>> {
    Ok(tx
        .prepare("SELECT track_id FROM playlist_track WHERE playlist_id = ?1 ORDER BY position")?
        .query_map([playlist], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn rewrite(tx: &Transaction, playlist: i64, tracks: &[TrackId]) -> Result<()> {
    tx.execute(
        "DELETE FROM playlist_track WHERE playlist_id = ?1",
        [playlist],
    )?;
    let mut insert = tx.prepare(
        "INSERT INTO playlist_track (playlist_id, position, track_id) VALUES (?1, ?2, ?3)",
    )?;
    for (i, track) in tracks.iter().enumerate() {
        insert.execute(params![playlist, i as i64, track])?;
    }
    Ok(())
}
