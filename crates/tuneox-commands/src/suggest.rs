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

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GenerateCuesInput {
    pub track_id: TrackId,
    /// Save the suggestions, named after them, on the free hot cue pads
    /// A–H (what every player shows), then as memory cues (up to 10).
    /// Cues generated before are replaced; places with another cue are
    /// skipped.
    #[serde(default)]
    pub apply: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CueSuggestion {
    pub start_us: i64,
    /// "Intro", "Chorus" … from phrases; "Start", "Drop", "Break" from the
    /// bass; "Vocal" (or "… + Vocal") where the vocals come in.
    pub label: String,
    pub why: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct GenerateCuesOutput {
    pub track_id: TrackId,
    /// "phrases" (the track's phrase analysis) or "bass" (where the bass
    /// comes and goes, every 8 bars).
    pub from: String,
    pub suggestions: Vec<CueSuggestion>,
    /// Cues saved with `apply`, hot and memory.
    pub added: usize,
    /// Cues generated before that `apply` replaced.
    pub removed: usize,
}

pub struct GenerateCues;

/// A cue this close to another is the same cue.
const SAME_US: i64 = 100_000;
const MEMORY_CUES: usize = 10;

/// Whether a cue's name is one generate_cues gives: a phrase, Start, Drop,
/// Break or Vocal (or "… + Vocal").
fn generated(name: &str) -> bool {
    let name = name.strip_suffix(" + Vocal").unwrap_or(name);
    matches!(
        name,
        "Intro"
            | "Up"
            | "Down"
            | "Chorus"
            | "Bridge"
            | "Outro"
            | "Start"
            | "Drop"
            | "Break"
            | "Vocal"
    ) || name
        .strip_prefix("Verse ")
        .is_some_and(|n| n.parse::<u8>().is_ok())
}
/// Hot cue pads A–H: the ones every player shows.
const HOT_CUES: u8 = 8;

impl Command for GenerateCues {
    const NAME: &'static str = "generate_cues";
    const DESCRIPTION: &'static str = "Generates cues for a track, rule-based and local: at each change of phrase (from rekordbox's phrase analysis or set_phrases), or without phrases, where the bass comes in or drops out on 8-bar boundaries of the beat grid (Start, Drop, Break), plus where the vocals come in (Vocal, from get_vocal_regions). Needs a beat grid. `apply` saves them, named after the suggestion, on the free hot cue pads A–H and then as memory cues, replacing cues it generated before (by name) and leaving others alone.";
    const EFFECT: Effect = Effect::Edit;
    type Input = GenerateCuesInput;
    type Output = GenerateCuesOutput;

    fn run(ctx: &mut Context, input: GenerateCuesInput) -> Result<GenerateCuesOutput> {
        generate_cues(&ctx.library, input)
    }
}

/// Cue suggestions for a track, saved when `input.apply` (see
/// generate_cues).
pub(crate) fn generate_cues(
    library: &tuneox_library::Library,
    input: GenerateCuesInput,
) -> Result<GenerateCuesOutput> {
    let id = input.track_id;
    let track = library
        .track(id)?
        .ok_or_else(|| Error::NotFound(format!("track {id}")))?;
    let beats = match library.beat_grid(id)? {
        Some(grid) if grid.beats.len() > 1 => grid.beats,
        _ => {
            return Err(Error::InvalidInput(format!(
                "track {id} has no beat grid: analyze it first"
            )));
        }
    };
    let beat_us = |b: usize| beats[b.min(beats.len() - 1)].time_us;
    let phrases =
        crate::waveform::phrases_of(library, crate::waveform::GetPhrasesInput { track_id: id })?;
    let (from, suggestions) = if !phrases.phrases.is_empty() {
        let mut out: Vec<CueSuggestion> = Vec::new();
        let mut last = "";
        for p in &phrases.phrases {
            if p.label != last {
                out.push(CueSuggestion {
                    start_us: beat_us(p.beat as usize - 1),
                    label: p.label.clone(),
                    why: format!("{} phrase from beat {}", p.label, p.beat),
                });
            }
            last = &p.label;
        }
        ("phrases", out)
    } else {
        // 8-bar spans from the first downbeat; the bass level of each.
        let first = beats.iter().position(|b| b.bar_position == 1).unwrap_or(0);
        let mut bounds: Vec<i64> = (first..beats.len()).step_by(32).map(beat_us).collect();
        let period = beat_us(beats.len() - 1) - beat_us(beats.len() - 2);
        bounds.push(beat_us(beats.len() - 1) + period);
        let levels = tuneox_audio::bass_levels(std::path::Path::new(&track.info.path), &bounds)
            .map_err(|e| Error::InvalidInput(format!("couldn't read track {id}: {e}")))?;
        let mut out = vec![CueSuggestion {
            start_us: bounds[0],
            label: "Start".into(),
            why: "first downbeat".into(),
        }];
        // ponytail: a fixed 6 dB step on 8-bar spans; a learned model
        // (rekordbox's) also finds vocals and builds.
        for (i, pair) in levels.windows(2).enumerate() {
            let change = pair[1] - pair[0];
            let label = if change > 0.0 { "Drop" } else { "Break" };
            // A second drop (or break) in a row only goes further.
            if change.abs() >= 6.0 && out.last().is_none_or(|l| l.label != label) {
                out.push(CueSuggestion {
                    start_us: bounds[i + 1],
                    label: label.into(),
                    why: format!("bass {change:+.0} dB at bar {}", (i + 1) * 8 + 1),
                });
            }
        }
        ("bass", out)
    };
    let mut suggestions = suggestions;
    // Where the vocals come in: a cue on the nearest bar line, or on the
    // cue already there.
    let vocals = crate::vocals::vocal_regions_of(
        library,
        crate::vocals::GetVocalRegionsInput { track_id: id },
    )?;
    let bar_us = 4 * (beat_us(beats.len() - 1) - beat_us(0)) / (beats.len() as i64 - 1);
    let mut last_end: Option<i64> = None;
    for r in &vocals.regions {
        // Short bits (ad-libs, a shout) neither count nor hide the
        // next entrance; a line back within 4 bars isn't a new one.
        if r.end_us - r.start_us < 2 * bar_us {
            continue;
        }
        let new = last_end.is_none_or(|end| r.start_us - end >= 4 * bar_us);
        last_end = Some(r.end_us);
        if !new {
            continue;
        }
        let Some(bar) = beats
            .iter()
            .filter(|b| b.bar_position == 1)
            .min_by_key(|b| (b.time_us - r.start_us).abs())
        else {
            continue;
        };
        match suggestions
            .iter_mut()
            .find(|s| (s.start_us - bar.time_us).abs() < bar_us)
        {
            Some(s) if !s.label.ends_with("Vocal") => {
                s.label += " + Vocal";
                s.why += ", vocals come in";
            }
            Some(_) => {}
            None => suggestions.push(CueSuggestion {
                start_us: bar.time_us,
                label: "Vocal".into(),
                why: format!(
                    "vocals come in ({})",
                    vocals.source.as_deref().unwrap_or("detected")
                ),
            }),
        }
    }
    suggestions.sort_by_key(|s| s.start_us);
    let (mut added, mut removed) = (0, 0);
    if input.apply {
        // Cues generated before (named as generated ones are) make way;
        // cues set by hand stay.
        let (old, existing): (Vec<_>, Vec<_>) = library
            .cues(id)?
            .into_iter()
            .partition(|c| c.comment.as_deref().is_some_and(generated));
        if !old.is_empty() {
            library.set_cues(id, &existing)?;
        }
        removed = old.len();
        let mut memory = existing.iter().filter(|c| c.hot_cue.is_none()).count();
        let mut free = (0..HOT_CUES).filter(|p| existing.iter().all(|c| c.hot_cue != Some(*p)));
        let new: Vec<&CueSuggestion> = suggestions
            .iter()
            .filter(|s| {
                existing
                    .iter()
                    .all(|c| (c.start_us - s.start_us).abs() >= SAME_US)
            })
            .collect();
        // More than the free pads: the pads go to the first cue, then
        // drops, choruses and vocals, then the rest; still in time order.
        let rank = |i: usize, s: &CueSuggestion| match s.label.as_str() {
            _ if i == 0 => 0,
            l if l.contains("Vocal") || l.starts_with("Drop") || l.starts_with("Chorus") => 1,
            _ => 2,
        };
        let mut by_rank: Vec<usize> = (0..new.len()).collect();
        by_rank.sort_by_key(|&i| (rank(i, new[i]), i));
        let pads = free.clone().count();
        let on_pads: Vec<usize> = by_rank.into_iter().take(pads).collect();
        for (i, s) in new.into_iter().enumerate() {
            let hot_cue = if on_pads.contains(&i) {
                free.next()
            } else if memory < MEMORY_CUES {
                memory += 1;
                None
            } else {
                continue;
            };
            let cue = tuneox_core::Cue {
                hot_cue,
                start_us: s.start_us,
                end_us: None,
                color: None,
                comment: Some(s.label.clone()),
                active_loop: false,
            };
            library.add_cue(id, &cue)?;
            added += 1;
        }
    }
    Ok(GenerateCuesOutput {
        track_id: id,
        from: from.into(),
        suggestions,
        added,
        removed,
    })
}
