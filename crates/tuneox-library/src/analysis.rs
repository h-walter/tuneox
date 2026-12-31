//! TuneOx's own analysis results, for tracks rekordbox never analysed.

use rusqlite::{OptionalExtension, params};
use tuneox_core::{BeatGrid, MusicalKey, TrackId, Waveform, WaveformResolution, WaveformStyle};

use crate::{IN_COLLECTION, Library, Result};

/// The waveforms TuneOx makes, by column.
const COLUMNS: [&str; 4] = [
    "three_band_preview",
    "three_band_detail",
    "rgb_detail",
    "blue_detail",
];

fn column(style: WaveformStyle, resolution: WaveformResolution) -> Option<&'static str> {
    let name = format!("{}_{}", style.as_str(), resolution.as_str());
    COLUMNS.into_iter().find(|c| *c == name)
}

impl Library {
    /// Collection tracks with no rekordbox analysis that TuneOx hasn't
    /// analysed (or tried to) yet.
    pub fn tracks_to_analyze(&self) -> Result<Vec<TrackId>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id FROM track WHERE {IN_COLLECTION} AND analysis_dir IS NULL AND NOT analysis_locked
             AND id NOT IN (SELECT track_id FROM analysis) ORDER BY id"
        ))?;
        let ids = stmt.query_map([], |r| r.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    pub fn analysis_locked(&self, track: TrackId) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT analysis_locked FROM track WHERE id = ?1",
                [track],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Locks or unlocks tracks' analysis. Returns how many changed.
    pub fn set_analysis_lock(&self, tracks: &[TrackId], locked: bool) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let mut n = 0;
        for &t in tracks {
            n += tx.execute(
                "UPDATE track SET analysis_locked = ?2 WHERE id = ?1 AND analysis_locked != ?2",
                params![t, locked],
            )?;
        }
        tx.commit()?;
        Ok(n)
    }

    /// Saves an analysis (or why it failed), replacing any earlier one. The
    /// track's auto gain becomes `gain_db` unless it already has one; a
    /// detected tempo becomes its beat grid unless it has one, and its BPM
    /// unless its tags were edited in TuneOx; a detected key (with its
    /// confidence) becomes its key the same way.
    /// Stores a track's audio embedding.
    pub fn save_embedding(&self, track: TrackId, embedding: &[f32]) -> Result<()> {
        let bytes: Vec<u8> = embedding.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.conn.execute(
            "INSERT OR REPLACE INTO track_embedding (track_id, vector) VALUES (?1, ?2)",
            params![track, bytes],
        )?;
        Ok(())
    }

    /// The stem levels (vocals, drums, bass, other) a track's hot cue sets.
    pub fn stem_cue(&self, track: TrackId, hot_cue: u8) -> Result<Option<[f32; 4]>> {
        Ok(self
            .conn
            .query_row(
                "SELECT vocals, drums, bass, other FROM stem_cue WHERE track_id = ?1 AND hot_cue = ?2",
                params![track, hot_cue],
                |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?]),
            )
            .optional()?)
    }

    /// Every hot cue of a track that sets stem levels.
    pub fn stem_cues(&self, track: TrackId) -> Result<Vec<(u8, [f32; 4])>> {
        let mut stmt = self.conn.prepare(
            "SELECT hot_cue, vocals, drums, bass, other FROM stem_cue WHERE track_id = ?1 ORDER BY hot_cue",
        )?;
        let rows = stmt.query_map([track], |r| {
            Ok((r.get(0)?, [r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?]))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Makes a hot cue set stem levels when pressed, or with `None` stops it.
    pub fn set_stem_cue(
        &self,
        track: TrackId,
        hot_cue: u8,
        levels: Option<[f32; 4]>,
    ) -> Result<()> {
        match levels {
            Some([v, d, b, o]) => self.conn.execute(
                "INSERT OR REPLACE INTO stem_cue (track_id, hot_cue, vocals, drums, bass, other)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![track, hot_cue, v, d, b, o],
            )?,
            None => self.conn.execute(
                "DELETE FROM stem_cue WHERE track_id = ?1 AND hot_cue = ?2",
                params![track, hot_cue],
            )?,
        };
        Ok(())
    }

    /// The Tag List: tracks put aside for the set, in order.
    pub fn tag_list(&self) -> Result<Vec<TrackId>> {
        let mut stmt = self
            .conn
            .prepare("SELECT track_id FROM tag_list ORDER BY position")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Replaces the Tag List (a track once, at its first place).
    pub fn set_tag_list(&mut self, tracks: &[TrackId]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM tag_list", [])?;
        let mut seen = std::collections::HashSet::new();
        for &id in tracks.iter().filter(|id| seen.insert(**id)) {
            tx.execute("INSERT INTO tag_list (track_id) VALUES (?1)", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// A track's phrases as edited in TuneOx (JSON), if they were.
    pub fn phrases(&self, track: TrackId) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT phrases FROM track_phrase WHERE track_id = ?1",
                [track],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Stores edited phrases (JSON), or with `None` goes back to rekordbox's.
    pub fn set_phrases(&self, track: TrackId, phrases: Option<&str>) -> Result<()> {
        match phrases {
            Some(p) => self.conn.execute(
                "INSERT OR REPLACE INTO track_phrase (track_id, phrases) VALUES (?1, ?2)",
                params![track, p],
            )?,
            None => self
                .conn
                .execute("DELETE FROM track_phrase WHERE track_id = ?1", [track])?,
        };
        Ok(())
    }

    /// A track's EDIT mode arrangement (JSON), if it has one.
    pub fn track_edit(&self, track: TrackId) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT edit FROM track_edit WHERE track_id = ?1",
                [track],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// A track's detected vocal regions (JSON), if detected.
    pub fn vocals(&self, track: TrackId) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT regions FROM track_vocal WHERE track_id = ?1",
                [track],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Stores a track's arrangement (JSON), or with `None` clears it.
    pub fn set_track_edit(&self, track: TrackId, edit: Option<&str>) -> Result<()> {
        match edit {
            Some(e) => self.conn.execute(
                "INSERT OR REPLACE INTO track_edit (track_id, edit) VALUES (?1, ?2)",
                params![track, e],
            )?,
            None => self
                .conn
                .execute("DELETE FROM track_edit WHERE track_id = ?1", [track])?,
        };
        Ok(())
    }

    /// Stores detected vocal regions (JSON), or with `None` forgets them.
    pub fn set_vocals(&self, track: TrackId, regions: Option<&str>) -> Result<()> {
        match regions {
            Some(v) => self.conn.execute(
                "INSERT OR REPLACE INTO track_vocal (track_id, regions) VALUES (?1, ?2)",
                params![track, v],
            )?,
            None => self
                .conn
                .execute("DELETE FROM track_vocal WHERE track_id = ?1", [track])?,
        };
        Ok(())
    }

    /// Every track's audio embedding.
    pub fn embeddings(&self) -> Result<Vec<(TrackId, Vec<f32>)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT track_id, vector FROM track_embedding")?;
        let rows = stmt.query_map([], |r| {
            let bytes: Vec<u8> = r.get(1)?;
            let values = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect();
            Ok((r.get(0)?, values))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_analysis(
        &self,
        track: TrackId,
        loudness_lufs: Option<f64>,
        gain_db: Option<f64>,
        waveforms: &[Waveform],
        tempo: Option<(f64, &BeatGrid)>,
        key: Option<(MusicalKey, f64)>,
        error: Option<&str>,
        redo: bool,
    ) -> Result<()> {
        let blob = |c: &str| {
            waveforms
                .iter()
                .find(|w| column(w.style, w.resolution()) == Some(c))
                .map(|w| w.data.as_slice())
        };
        let tx = self.conn.unchecked_transaction()?;
        let now = crate::now_ms();
        tx.execute(
            "INSERT OR REPLACE INTO analysis (track_id, analyzed_at, error, loudness_lufs,
                 three_band_preview, three_band_detail, rgb_detail, blue_detail,
                 musical_key, key_confidence)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                track,
                now,
                error,
                loudness_lufs,
                blob(COLUMNS[0]),
                blob(COLUMNS[1]),
                blob(COLUMNS[2]),
                blob(COLUMNS[3]),
                key.map(|k| k.0.to_string()),
                key.map(|k| k.1),
            ],
        )?;
        if let Some((key, _)) = key {
            tx.execute(
                "UPDATE track SET musical_key = ?2, updated_at = ?3
                 WHERE id = ?1 AND (coalesce(musical_key, '') = '' OR ?4) AND NOT meta_edited AND NOT analysis_locked",
                params![track, key.to_string(), now, redo],
            )?;
        }
        if gain_db.is_some() {
            tx.execute(
                "UPDATE track SET auto_gain_db = ?2, updated_at = ?3
                 WHERE id = ?1 AND auto_gain_db IS NULL AND NOT gain_edited",
                params![track, gain_db, now],
            )?;
        }
        let locked: bool = tx.query_row(
            "SELECT analysis_locked FROM track WHERE id = ?1",
            [track],
            |r| r.get(0),
        )?;
        if let Some((bpm, grid)) = tempo.filter(|_| !locked) {
            let added = tx.execute(
                // A stale rekordbox grid gives way to TuneOx's own, and so
                // does any grid when asked to redo it, unless edited by hand.
                "INSERT INTO beat_grid (track_id, beats) VALUES (?1, ?2)
                 ON CONFLICT (track_id) DO UPDATE SET beats = excluded.beats, stale = 0
                 WHERE stale OR (?3 AND NOT (SELECT grid_edited FROM track WHERE id = ?1))",
                params![track, grid.to_bytes(), redo],
            )?;
            if added > 0 {
                tx.execute(
                    // Redone, the BPM goes with the new grid, even on a track
                    // whose tags were edited.
                    "UPDATE track SET bpm = ?2, updated_at = ?3
                     WHERE id = ?1 AND (NOT meta_edited OR ?4)",
                    params![track, bpm, now, redo],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// A waveform from TuneOx's own analysis, if it made one.
    pub fn generated_waveform(
        &self,
        track: TrackId,
        style: WaveformStyle,
        resolution: WaveformResolution,
    ) -> Result<Option<Waveform>> {
        let Some(column) = column(style, resolution) else {
            return Ok(None);
        };
        let data: Option<Vec<u8>> = self
            .conn
            .query_row(
                &format!("SELECT {column} FROM analysis WHERE track_id = ?1"),
                [track],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let rate = (resolution == WaveformResolution::Detail).then_some(150.0);
        Ok(data.and_then(|d| Waveform::new(style, rate, d)))
    }
}
