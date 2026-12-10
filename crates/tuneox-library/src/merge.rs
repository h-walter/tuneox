//! Merging duplicate tracks into one.

use rusqlite::params;
use tuneox_core::TrackId;

use crate::{Error, Library, Result};

impl Library {
    /// Folds `others` into `keep`: their playlist entries, history plays and
    /// My Tags move to `keep`, their play counts add to its, and cues, beat
    /// grid and analysis come from the first of them that has some when
    /// `keep` has none. Then `others` go to the trash (from where they can
    /// come back, without the moved playlist entries).
    pub fn merge_tracks(&self, keep: TrackId, others: &[TrackId]) -> Result<()> {
        if others.contains(&keep) {
            return Err(Error::InvalidEdit(
                "a track can't be merged into itself".into(),
            ));
        }
        let tx = self.conn.unchecked_transaction()?;
        let has = |table: &str, id: TrackId| -> rusqlite::Result<bool> {
            tx.query_row(
                &format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE track_id = ?1)"),
                [id],
                |r| r.get(0),
            )
        };
        for &other in others {
            for sql in [
                "UPDATE playlist_track SET track_id = ?1 WHERE track_id = ?2",
                "UPDATE history_entry SET track_id = ?1 WHERE track_id = ?2",
                "INSERT OR IGNORE INTO track_my_tag (track_id, my_tag_id)
                 SELECT ?1, my_tag_id FROM track_my_tag WHERE track_id = ?2",
                "UPDATE track SET play_count = play_count + (SELECT play_count FROM track WHERE id = ?2) WHERE id = ?1",
            ] {
                tx.execute(sql, params![keep, other])?;
            }
            for table in ["cue", "beat_grid", "analysis"] {
                if !has(table, keep)? && has(table, other)? {
                    tx.execute(
                        &format!("UPDATE {table} SET track_id = ?1 WHERE track_id = ?2"),
                        params![keep, other],
                    )?;
                }
            }
        }
        tx.commit()?;
        self.trash_tracks(others)?;
        Ok(())
    }
}
