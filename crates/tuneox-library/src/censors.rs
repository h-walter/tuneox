//! Censor regions (rekordbox's Active Censor): stretches of a track the
//! decks play backwards or mute while the track runs on underneath.

use rusqlite::params;
use tuneox_core::TrackId;

use crate::{Error, Library, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Censor {
    pub id: i64,
    pub track_id: TrackId,
    pub start_us: i64,
    pub end_us: i64,
    /// Played backwards; otherwise muted.
    pub reverse: bool,
}

impl Library {
    /// A track's censor regions, in order.
    pub fn censors(&self, track: TrackId) -> Result<Vec<Censor>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, track_id, start_us, end_us, reverse FROM censor
             WHERE track_id = ?1 ORDER BY start_us",
        )?;
        let rows = stmt.query_map([track], |r| {
            Ok(Censor {
                id: r.get(0)?,
                track_id: r.get(1)?,
                start_us: r.get(2)?,
                end_us: r.get(3)?,
                reverse: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds a region; it may not overlap another one on the track.
    pub fn add_censor(
        &self,
        track: TrackId,
        start_us: i64,
        end_us: i64,
        reverse: bool,
    ) -> Result<i64> {
        if start_us < 0 || end_us <= start_us {
            return Err(Error::InvalidEdit(
                "a censor region needs 0 <= start_us < end_us".into(),
            ));
        }
        if self.track(track)?.is_none() {
            return Err(Error::NoTrack(track));
        }
        if self
            .censors(track)?
            .iter()
            .any(|c| c.start_us < end_us && start_us < c.end_us)
        {
            return Err(Error::InvalidEdit(
                "that range overlaps another censor region on the track".into(),
            ));
        }
        self.conn.execute(
            "INSERT INTO censor (track_id, start_us, end_us, reverse) VALUES (?1, ?2, ?3, ?4)",
            params![track, start_us, end_us, reverse],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Removes a region. False if there was none with that ID.
    pub fn remove_censor(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM censor WHERE id = ?1", [id])?
            > 0)
    }

    /// Replaces a track's regions imported from rekordbox with `regions`
    /// (`(rekordbox ID, start, end, reverse)`); ones made in TuneOx stay,
    /// and an imported one overlapping them is left out. Returns how many
    /// were written.
    pub fn import_censors(
        &self,
        track: TrackId,
        regions: &[(String, i64, i64, bool)],
    ) -> Result<usize> {
        self.conn.execute(
            "DELETE FROM censor WHERE track_id = ?1 AND source_id IS NOT NULL",
            [track],
        )?;
        let mut written = 0;
        for (source_id, start, end, reverse) in regions {
            if let Ok(id) = self.add_censor(track, *start, *end, *reverse) {
                self.conn.execute(
                    "UPDATE censor SET source_id = ?2 WHERE id = ?1",
                    params![id, source_id],
                )?;
                written += 1;
            }
        }
        Ok(written)
    }
}
