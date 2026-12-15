//! Editing tracks' tags (title, artist, …) in TuneOx.

use rusqlite::params_from_iter;
use rusqlite::types::Value;
use tuneox_core::{MusicalKey, TrackColor, TrackId};

use crate::{Error, Library, Result};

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
        tx.commit()?;
        Ok(ids.len() as u64)
    }
}
