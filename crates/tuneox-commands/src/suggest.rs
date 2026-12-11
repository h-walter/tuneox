//! Track Suggestion: tracks that would mix well after one, from TuneOx's
//! own audio embeddings (local, no cloud), tempo and key.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::TrackId;

use crate::{Command, Context, Effect, Error, Result};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SuggestTracksInput {
    pub track_id: TrackId,
    /// How many (default 10, at most 100).
    #[serde(default)]
    pub limit: Option<usize>,
    /// Tempo window in percent (default 6): further away scores no tempo points.
    #[serde(default)]
    pub bpm_range: Option<f64>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Suggestion {
    pub track_id: TrackId,
    pub title: String,
    pub artist: Option<String>,
    pub bpm: Option<f64>,
    pub key: Option<String>,
    /// 0–1, higher fits better: sound 60 %, tempo 25 %, key 15 %.
    pub score: f64,
    /// How alike they sound, 0–1 (none without embeddings).
    pub sound: Option<f64>,
    /// Tempo fit, 0–1 (half and double time count).
    pub tempo: f64,
    /// Same key or a neighbour on the Camelot wheel.
    pub key_match: bool,
}

/// Each dimension's mean and spread over the library.
fn standardiser(all: &[(TrackId, Vec<f32>)]) -> Vec<(f64, f64)> {
    let dims = all.iter().map(|(_, e)| e.len()).min().unwrap_or(0);
    (0..dims)
        .map(|d| {
            let n = all.len() as f64;
            let mean = all.iter().map(|(_, e)| e[d] as f64).sum::<f64>() / n;
            let var = all
                .iter()
                .map(|(_, e)| (e[d] as f64 - mean).powi(2))
                .sum::<f64>()
                / n;
            (mean, var.sqrt().max(1e-6))
        })
        .collect()
}

/// Tempo fit: 1 at the same BPM (or half/double), 0 at `range` % away.
fn tempo_fit(a: Option<f64>, b: Option<f64>, range: f64) -> f64 {
    let (Some(a), Some(b)) = (a, b) else {
        return 0.0;
    };
    [0.5, 1.0, 2.0]
        .iter()
        .map(|m| 1.0 - (b * m / a - 1.0).abs() * 100.0 / range)
        .fold(0.0, f64::max)
}

pub struct SuggestTracks;

impl Command for SuggestTracks {
    const NAME: &'static str = "suggest_tracks";
    const DESCRIPTION: &'static str = "Track Suggestion: tracks to play after one, best first, scored on how alike they sound (TuneOx's audio embeddings from analyze_tracks, compared across the library; local, no cloud), tempo (within `bpm_range` %, default 6, half/double time counting) and key (same or a Camelot neighbour). Tracks not yet analysed are scored on tempo and key only.";
    const EFFECT: Effect = Effect::Read;
    type Input = SuggestTracksInput;
    type Output = Vec<Suggestion>;

    fn run(ctx: &mut Context, input: SuggestTracksInput) -> Result<Vec<Suggestion>> {
        let seed = ctx
            .library
            .track(input.track_id)?
            .ok_or_else(|| Error::NotFound(format!("track {}", input.track_id)))?;
        let range = input.bpm_range.unwrap_or(6.0).clamp(0.5, 50.0);
        let all = ctx.library.embeddings()?;
        let scale = standardiser(&all);
        let z = |e: &[f32]| -> Vec<f64> {
            scale
                .iter()
                .zip(e)
                .map(|((m, s), v)| (*v as f64 - m) / s)
                .collect()
        };
        let seed_z = all
            .iter()
            .find(|(id, _)| *id == input.track_id)
            .map(|(_, e)| z(e));
        let by_id: std::collections::HashMap<TrackId, Vec<f64>> =
            all.iter().map(|(id, e)| (*id, z(e))).collect();
        let neighbours = seed.info.key.map(|k| k.compatible_keys());
        let mut out = Vec::new();
        let mut offset = 0;
        loop {
            let page = ctx.library.tracks(offset, 1000)?;
            if page.is_empty() {
                break;
            }
            offset += page.len() as u32;
            for track in page {
                if track.id == input.track_id {
                    continue;
                }
                let sound = seed_z.as_ref().zip(by_id.get(&track.id)).map(|(a, b)| {
                    let d2: f64 = a.iter().zip(b).map(|(x, y)| (x - y).powi(2)).sum();
                    1.0 / (1.0 + (d2 / a.len().max(1) as f64).sqrt())
                });
                let tempo = tempo_fit(seed.info.bpm, track.info.bpm, range);
                let key_match = match (neighbours, track.info.key) {
                    (Some(n), Some(k)) => n.contains(&k),
                    _ => false,
                };
                let score =
                    0.6 * sound.unwrap_or(0.0) + 0.25 * tempo + 0.15 * key_match as u8 as f64;
                out.push(Suggestion {
                    track_id: track.id,
                    title: track.info.title,
                    artist: track.info.artist,
                    bpm: track.info.bpm,
                    key: track.info.key.map(|k| k.camelot()),
                    score,
                    sound,
                    tempo,
                    key_match,
                });
            }
        }
        out.sort_by(|a, b| b.score.total_cmp(&a.score));
        out.truncate(input.limit.unwrap_or(10).clamp(1, 100));
        Ok(out)
    }
}
