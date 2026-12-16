//! Editing tracks' tags (title, artist, …) in TuneOx.

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter};
use tuneox_core::{MusicalKey, TrackColor, TrackId};

use crate::{Error, Library, Result};

/// Tempos a beat grid can have.
const GRID_BPM: std::ops::RangeInclusive<f64> = 20.0..=999.0;

/// Tag changes for one or more tracks. `None` leaves a field as it is;
/// `Some(None)` clears it (the title can't be cleared).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackEdit {
    pub title: Option<String>,
    pub artist: Option<Option<String>>,
    pub album: Option<Option<String>>,
    pub genre: Option<Option<String>>,
    pub label: Option<Option<String>>,
    pub remixer: Option<Option<String>>,
    pub composer: Option<Option<String>>,
    pub comment: Option<Option<String>>,
    pub year: Option<Option<u16>>,
    pub track_number: Option<Option<u32>>,
    /// 0–5 stars.
    pub rating: Option<u8>,
    pub color: Option<Option<TrackColor>>,
    pub key: Option<Option<MusicalKey>>,
    /// A steady beat grid follows it, unless the analysis is locked.
    pub bpm: Option<Option<f64>>,
}

impl Library {
    /// Applies `edit` to every track in `ids`, in one transaction, and marks
    /// them edited so a re-import keeps their tags. Returns how many changed.
    pub fn update_tracks(&self, ids: &[TrackId], edit: &TrackEdit) -> Result<u64> {
        let text = |v: &Option<Option<String>>| {
            v.as_ref().map(|v| match v.as_deref().map(str::trim) {
                Some(s) if !s.is_empty() => Value::Text(s.to_string()),
                _ => Value::Null,
            })
        };
        let title = match edit.title.as_deref().map(str::trim) {
            Some("") => return Err(Error::InvalidEdit("a track needs a title".into())),
            other => other.map(|s| Value::Text(s.to_string())),
        };
        let sets: Vec<(&str, Value)> = [
            ("title", title),
            ("artist", text(&edit.artist)),
            ("album", text(&edit.album)),
            ("genre", text(&edit.genre)),
            ("label", text(&edit.label)),
            ("remixer", text(&edit.remixer)),
            ("composer", text(&edit.composer)),
            ("comment", text(&edit.comment)),
            (
                "year",
                edit.year
                    .map(|y| y.map_or(Value::Null, |y| Value::Integer(y.into()))),
            ),
            (
                "track_number",
                edit.track_number
                    .map(|n| n.map_or(Value::Null, |n| Value::Integer(n.into()))),
            ),
            (
                "rating",
                edit.rating.map(|r| Value::Integer(r.min(5).into())),
            ),
            (
                "color",
                edit.color
                    .map(|c| c.map_or(Value::Null, |c| Value::Text(c.as_str().into()))),
            ),
            (
                "musical_key",
                edit.key
                    .map(|k| k.map_or(Value::Null, |k| Value::Text(k.to_string()))),
            ),
            (
                "bpm",
                edit.bpm.map(|b| {
                    b.filter(|b| *b > 0.0)
                        .map_or(Value::Null, |b| Value::Real((b * 100.0).round() / 100.0))
                }),
            ),
        ]
        .into_iter()
        .filter_map(|(column, value)| value.map(|v| (column, v)))
        .collect();
        if sets.is_empty() || ids.is_empty() {
            return Ok(0);
        }

        let tx = self.conn.unchecked_transaction()?;
        let assignments: String = sets
            .iter()
            .enumerate()
            .map(|(i, (column, _))| format!("{column} = ?{}, ", i + 2))
            .collect();
        let sql = format!(
            "UPDATE track SET {assignments}meta_edited = 1, updated_at = ?1 WHERE id = ?{}",
            sets.len() + 2
        );
        let mut statement = tx.prepare(&sql)?;
        let now = crate::now_ms();
        for &id in ids {
            let values = std::iter::once(Value::Integer(now))
                .chain(sets.iter().map(|(_, v)| v.clone()))
                .chain(std::iter::once(Value::Integer(id)));
            if statement.execute(params_from_iter(values))? == 0 {
                return Err(Error::NoTrack(id));
            }
        }
        drop(statement);
        if let Some(bpm) = edit.bpm.flatten().filter(|b| GRID_BPM.contains(b)) {
            for &id in ids {
                self.follow_bpm(&tx, id, (bpm * 100.0).round() / 100.0)?;
            }
        }
        tx.commit()?;
        Ok(ids.len() as u64)
    }

    /// Gives a steady beat grid the track's new BPM, its first downbeat
    /// staying put. A grid that changes tempo, or a locked one, is left.
    fn follow_bpm(&self, tx: &rusqlite::Transaction, id: TrackId, bpm: f64) -> Result<()> {
        let Some(grid) = self.beat_grid(id)? else {
            return Ok(());
        };
        let (Some(was), Some(last)) = (grid.constant_bpm(), grid.beats.last()) else {
            return Ok(());
        };
        if was == bpm || self.analysis_locked(id)? {
            return Ok(());
        }
        let first = grid.beats.iter().find(|b| b.bar_position == 1);
        let anchor = first.unwrap_or(&grid.beats[0]).time_us;
        let length = self
            .track(id)?
            .and_then(|t| t.info.duration_secs)
            .map_or(last.time_us, |s| (s * 1e6) as i64);
        tx.execute(
            "UPDATE beat_grid SET beats = ?2, stale = 0 WHERE track_id = ?1",
            params![id, grid.with_bpm(bpm, anchor, length).to_bytes()],
        )?;
        tx.execute("UPDATE track SET grid_edited = 1 WHERE id = ?1", [id])?;
        Ok(())
    }
}
