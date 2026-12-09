//! Per-track checks the track list warns about: the audio quality measured
//! from each file, and the warnings the user has dismissed.

use rusqlite::params;
use tuneox_core::TrackId;

use crate::{Library, Result, now_ms};

/// A file's measured quality: where its sound stops.
#[derive(Debug, Clone, PartialEq)]
pub struct QualityCheck {
    pub track: TrackId,
    /// `None`: nothing above 11 kHz to judge by.
    pub cutoff_hz: Option<u32>,
    /// The size of the file that was measured.
    pub file_size: Option<u64>,
}

impl Library {
    pub fn save_quality_check(&self, check: &QualityCheck) -> Result<()> {
        self.conn
            .prepare_cached(
                "INSERT INTO track_check (track_id, cutoff_hz, file_size, checked_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (track_id) DO UPDATE SET
                     cutoff_hz = excluded.cutoff_hz, file_size = excluded.file_size,
                     checked_at = excluded.checked_at",
            )?
            .execute(params![
                check.track,
                check.cutoff_hz,
                check.file_size,
                now_ms()
            ])?;
        Ok(())
    }

    pub fn quality_checks(&self) -> Result<Vec<QualityCheck>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT track_id, cutoff_hz, file_size FROM track_check")?;
        let rows = stmt.query_map([], |r| {
            Ok(QualityCheck {
                track: r.get(0)?,
                cutoff_hz: r.get(1)?,
                file_size: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Dismisses (or restores) warnings on tracks. A dismissed warning stays
    /// listed on the track, quietly.
    pub fn set_issues_dismissed(
        &self,
        tracks: &[TrackId],
        issues: &[String],
        dismissed: bool,
    ) -> Result<()> {
        let sql = if dismissed {
            "INSERT OR IGNORE INTO track_issue_dismissed (track_id, issue) VALUES (?1, ?2)"
        } else {
            "DELETE FROM track_issue_dismissed WHERE track_id = ?1 AND issue = ?2"
        };
        let mut stmt = self.conn.prepare_cached(sql)?;
        for track in tracks {
            for issue in issues {
                stmt.execute(params![track, issue])?;
            }
        }
        Ok(())
    }

    pub fn dismissed_issues(&self) -> Result<Vec<(TrackId, String)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT track_id, issue FROM track_issue_dismissed ORDER BY track_id, issue",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
