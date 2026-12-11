use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One beat of a beat grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Beat {
    /// Microseconds from the start of the track.
    pub time_us: i64,
    /// Position in the bar, 1–4.
    pub bar_position: u8,
    /// Tempo at this beat, BPM × 100.
    pub bpm_centi: u16,
}

/// A beat grid: every beat in the track, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BeatGrid {
    pub beats: Vec<Beat>,
}

const PACKED_BEAT: usize = 12;

impl BeatGrid {
    /// Compact storage form: 12 bytes per beat (i64 time, u16 tempo, u8 bar
    /// position, one spare byte), little-endian.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.beats.len() * PACKED_BEAT);
        for beat in &self.beats {
            out.extend_from_slice(&beat.time_us.to_le_bytes());
            out.extend_from_slice(&beat.bpm_centi.to_le_bytes());
            out.push(beat.bar_position);
            out.push(0);
        }
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (chunks, rest) = bytes.as_chunks::<PACKED_BEAT>();
        if !rest.is_empty() {
            return None;
        }
        let beats = chunks
            .iter()
            .map(|b| Beat {
                time_us: i64::from_le_bytes(b[0..8].try_into().unwrap()),
                bpm_centi: u16::from_le_bytes(b[8..10].try_into().unwrap()),
                bar_position: b[10],
            })
            .collect();
        Some(Self { beats })
    }

    /// The tempo if every beat has the same one.
    pub fn constant_bpm(&self) -> Option<f64> {
        let first = self.beats.first()?.bpm_centi;
        self.beats
            .iter()
            .all(|b| b.bpm_centi == first)
            .then_some(first as f64 / 100.0)
    }

    /// Average tempo from the first beat to the last (the stated tempo for a
    /// single beat). `None` for an empty grid.
    pub fn average_bpm(&self) -> Option<f64> {
        if let Some(bpm) = self.constant_bpm() {
            return Some(bpm);
        }
        let (first, last) = (self.beats.first()?, self.beats.last()?);
        let span = (last.time_us - first.time_us) as f64;
        (span > 0.0).then(|| 60e6 * (self.beats.len() - 1) as f64 / span)
    }

    /// A steady grid at `bpm` covering 0…`duration_us`, with a beat at
    /// `anchor_us` that is beat `anchor_bar` (1–4) of its bar.
    pub fn steady(bpm: f64, anchor_us: i64, anchor_bar: u8, duration_us: i64) -> BeatGrid {
        let step = 60e6 / bpm;
        let before = (anchor_us as f64 / step).floor() as i64;
        let start = anchor_us as f64 - before as f64 * step;
        let bpm_centi = (bpm * 100.0).round() as u16;
        let mut beats = Vec::new();
        for i in 0.. {
            let time = start + i as f64 * step;
            if time > duration_us as f64 {
                break;
            }
            let bar = (anchor_bar as i64 - 1 + i - before).rem_euclid(4) as u8 + 1;
            beats.push(Beat {
                time_us: time.round() as i64,
                bar_position: bar,
                bpm_centi,
            });
        }
        BeatGrid { beats }
    }

    /// Index of the beat nearest `time_us`.
    fn nearest(&self, time_us: i64) -> Option<usize> {
        (0..self.beats.len()).min_by_key(|&i| (self.beats[i].time_us - time_us).abs())
    }

    /// Every beat `delta_us` later (earlier if negative). A steady grid is
    /// rebuilt so it still covers 0…`duration_us`.
    pub fn shifted(&self, delta_us: i64, duration_us: i64) -> BeatGrid {
        let Some(first) = self.beats.first() else {
            return self.clone();
        };
        if let Some(bpm) = self.constant_bpm().filter(|&b| b > 0.0) {
            return Self::steady(
                bpm,
                first.time_us + delta_us,
                first.bar_position,
                duration_us,
            );
        }
        let beats = self
            .beats
            .iter()
            .map(|b| Beat {
                time_us: b.time_us + delta_us,
                ..*b
            })
            .filter(|b| b.time_us >= 0)
            .collect();
        BeatGrid { beats }
    }

    /// Moves the beat nearest `time_us` there and makes it a downbeat (the
    /// first beat of a bar); the rest of the grid moves with it.
    pub fn with_downbeat_at(&self, time_us: i64, duration_us: i64) -> BeatGrid {
        let Some(i) = self.nearest(time_us) else {
            return self.clone();
        };
        let mut grid = self.shifted(time_us - self.beats[i].time_us, duration_us);
        if let Some(at) = grid.nearest(time_us) {
            for (j, beat) in grid.beats.iter_mut().enumerate() {
                beat.bar_position = (j as i64 - at as i64).rem_euclid(4) as u8 + 1;
            }
        }
        grid
    }

    /// Renumbers the bars so the beat nearest `time_us` is beat 1, without
    /// moving any beat (rekordbox's 1.1 Bars).
    pub fn with_bar_start_at(&self, time_us: i64) -> BeatGrid {
        let mut grid = self.clone();
        if let Some(at) = self.nearest(time_us) {
            for (j, beat) in grid.beats.iter_mut().enumerate() {
                beat.bar_position = (j as i64 - at as i64).rem_euclid(4) as u8 + 1;
            }
        }
        grid
    }

    /// A steady grid whose beats are `delta_us` further apart (negative:
    /// closer), keeping the beat nearest `anchor_us` where it is (rekordbox's
    /// widen/shrink beat interval). None without a tempo.
    pub fn stretched(&self, delta_us: f64, anchor_us: i64, duration_us: i64) -> Option<BeatGrid> {
        let interval = 60e6 / self.average_bpm()? + delta_us;
        (interval > 0.0).then(|| self.with_bpm(60e6 / interval, anchor_us, duration_us))
    }

    /// A steady grid at `bpm`, keeping the beat nearest `anchor_us` where it
    /// is and where it falls in its bar.
    pub fn with_bpm(&self, bpm: f64, anchor_us: i64, duration_us: i64) -> BeatGrid {
        match self.nearest(anchor_us) {
            Some(i) => {
                let b = self.beats[i];
                Self::steady(bpm, b.time_us, b.bar_position, duration_us)
            }
            None => Self::steady(bpm, anchor_us, 1, duration_us),
        }
    }

    /// Twice (`factor` 2.0) or half (0.5) the tempo, steady, keeping the
    /// first downbeat in place.
    pub fn scaled(&self, factor: f64, duration_us: i64) -> Option<BeatGrid> {
        let bpm = self.average_bpm()? * factor;
        let anchor = self
            .beats
            .iter()
            .find(|b| b.bar_position == 1)
            .or(self.beats.first())?;
        Some(Self::steady(bpm, anchor.time_us, 1, duration_us))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(bpm: f64) -> BeatGrid {
        BeatGrid::steady(bpm, 100_000, 1, 10_000_000)
    }

    #[test]
    fn steady_grids_cover_the_track_from_the_anchor() {
        // 120 BPM: a beat every 0.5 s; the anchor at 1.1 s is beat 3.
        let g = BeatGrid::steady(120.0, 1_100_000, 3, 3_000_000);
        let times: Vec<_> = g.beats.iter().map(|b| b.time_us).collect();
        assert_eq!(
            times,
            [100_000, 600_000, 1_100_000, 1_600_000, 2_100_000, 2_600_000]
        );
        let bars: Vec<_> = g.beats.iter().map(|b| b.bar_position).collect();
        assert_eq!(bars, [1, 2, 3, 4, 1, 2]);
        assert_eq!(g.constant_bpm(), Some(120.0));
    }

    #[test]
    fn shifting_keeps_the_track_covered() {
        let g = grid(120.0).shifted(450_000, 10_000_000);
        // Moved 0.45 s later: the first beat is now at 0.05 s, one bar
        // position earlier than the old first.
        assert_eq!(g.beats[0].time_us, 50_000);
        assert_eq!(g.beats[0].bar_position, 4);
        assert_eq!(g.beats[1].time_us, 550_000);
        assert_eq!(g.beats[1].bar_position, 1);
        let back = g.shifted(-450_000, 10_000_000);
        assert_eq!(back, grid(120.0));
    }

    #[test]
    fn setting_a_downbeat_moves_the_nearest_beat_and_renumbers_bars() {
        // Playhead 20 ms after the beat at 1.1 s (bar position 3).
        let g = grid(120.0).with_downbeat_at(1_120_000, 10_000_000);
        let at = g.beats.iter().find(|b| b.time_us == 1_120_000).unwrap();
        assert_eq!(at.bar_position, 1);
        assert_eq!(g.beats[0].time_us, 120_000);
        assert_eq!(g.beats[0].bar_position, 3);
    }

    #[test]
    fn bars_renumber_in_place_and_intervals_stretch_around_the_playhead() {
        let g = grid(120.0).with_bar_start_at(1_120_000);
        assert_eq!(
            g.beats.iter().map(|b| b.time_us).collect::<Vec<_>>(),
            grid(120.0)
                .beats
                .iter()
                .map(|b| b.time_us)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            g.beats
                .iter()
                .find(|b| b.time_us == 1_100_000)
                .unwrap()
                .bar_position,
            1
        );
        assert_eq!(g.beats[0].bar_position, 3);

        // 500 ms beats 1 ms wider: 60 / 0.501 BPM; the beat at 2.1 s stays.
        let w = grid(120.0)
            .stretched(1000.0, 2_090_000, 10_000_000)
            .unwrap();
        assert!((w.average_bpm().unwrap() - 60.0 / 0.501).abs() < 0.01);
        let at = w.beats.iter().find(|b| b.time_us == 2_100_000).unwrap();
        assert_eq!(at.bar_position, 1);
        assert!(grid(120.0).stretched(-600_000.0, 0, 10_000_000).is_none());
    }

    #[test]
    fn bpm_changes_keep_the_beat_at_the_playhead() {
        let g = grid(120.0).with_bpm(128.0, 2_090_000, 10_000_000);
        assert_eq!(g.constant_bpm(), Some(128.0));
        let kept = g.beats.iter().find(|b| b.time_us == 2_100_000).unwrap();
        assert_eq!(kept.bar_position, 1, "the beat at 2.1 s stays a downbeat");

        let double = grid(64.0).scaled(2.0, 10_000_000).unwrap();
        assert_eq!(double.constant_bpm(), Some(128.0));
        assert!(
            double
                .beats
                .iter()
                .any(|b| b.time_us == 100_000 && b.bar_position == 1)
        );
        let half = grid(128.0).scaled(0.5, 10_000_000).unwrap();
        assert_eq!(half.constant_bpm(), Some(64.0));
    }

    #[test]
    fn packs_and_unpacks() {
        let grid = BeatGrid {
            beats: vec![
                Beat {
                    time_us: 16_000,
                    bar_position: 1,
                    bpm_centi: 12_500,
                },
                Beat {
                    time_us: 496_000,
                    bar_position: 2,
                    bpm_centi: 12_500,
                },
            ],
        };
        let bytes = grid.to_bytes();
        assert_eq!(bytes.len(), 24);
        assert_eq!(BeatGrid::from_bytes(&bytes), Some(grid.clone()));
        assert_eq!(grid.constant_bpm(), Some(125.0));
        assert_eq!(BeatGrid::from_bytes(&bytes[..5]), None);
    }
}
