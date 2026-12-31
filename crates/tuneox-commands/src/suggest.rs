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
    /// Cues generated before are replaced; places within 2 bars of another
    /// cue are skipped.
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
    const DESCRIPTION: &'static str = "Generates cues for a track, rule-based and local, only on 2-bar lines from the first downbeat, or from the second where the bass shows the phrases start there (mostly the 4- and 8-bar ones): Intro at the first downbeat with sound, Drop and Break where the bass of the 4 bars after differs (in power) from the 4 bars before (by 3 dB, or 1.5 dB where a phrase starts, from rekordbox's phrase analysis or set_phrases) and one side is within 6 dB of the track's full bass, Outro at the outro phrase, and Vocal where the vocals come in after 8 bars without (from get_vocal_regions; pieces less than a bar apart joined; merged into a cue within 2 bars). A Break 4 bars or less before a Drop is left out, and nothing goes in the last 4 bars. Needs a beat grid. `apply` saves them, named after the suggestion, on the free hot cue pads A–H in time order (a Vocal on its own always as a memory cue) and then as memory cues, replacing cues it generated before (by name) and skipping places within 2 bars of other cues.";
    const EFFECT: Effect = Effect::Edit;
    type Input = GenerateCuesInput;
    type Output = GenerateCuesOutput;

    fn run(ctx: &mut Context, input: GenerateCuesInput) -> Result<GenerateCuesOutput> {
        generate_cues(&ctx.library, input)
    }
}

/// Whether a track's phrases start on its even bars (2, 4, 6…), as after a
/// one-bar lead-in, from its bass level per beat in dB (from a downbeat):
/// where the 8 biggest changes from one bar to the next fall. Averaging the
/// beats' dB keeps one loud kick from passing for a change.
fn starts_on_even_bars(beats: &[f32]) -> bool {
    const CHANGES: usize = 8;
    /// How much more of the changes (squared, 0–1) the even bars need.
    const CLEARLY: f32 = 0.3;
    if beats.len() < 4 * 2 * CHANGES {
        return false;
    }
    // Silence is only so far below the music, or it'd be the only change.
    let mut sorted = beats.to_vec();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[beats.len() / 2] - 26.0;
    let bars: Vec<f32> = beats
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bar| bar.iter().map(|l| l.max(floor)).sum::<f32>() / 4.0)
        .collect();
    // (the change into the bar, squared; the bar's index)
    let mut changes: Vec<(f32, usize)> = (1..bars.len())
        .map(|i| ((bars[i] - bars[i - 1]).powi(2), i))
        .collect();
    changes.sort_by(|a, b| b.0.total_cmp(&a.0));
    changes.truncate(CHANGES);
    let sum = |parity: usize| -> f32 {
        let on = changes.iter().filter(|c| c.1 % 2 == parity);
        on.map(|c| c.0).sum()
    };
    let (odd, even) = (sum(0), sum(1));
    even - odd > CLEARLY * (even + odd)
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
    // Cues only go on 2-bar lines from the first downbeat, or the second (so
    // on the 4- and 8-bar lines a DJ counts in), where the bass level of the 4 bars
    // after differs from the 4 bars before.
    let first = beats.iter().position(|b| b.bar_position == 1).unwrap_or(0);
    let mut bounds: Vec<i64> = (first..beats.len()).map(beat_us).collect();
    let period = beat_us(beats.len() - 1) - beat_us(beats.len() - 2);
    bounds.push(beat_us(beats.len() - 1) + period);
    let bass = tuneox_audio::bass_levels(std::path::Path::new(&track.info.path), &bounds)
        .map_err(|e| Error::InvalidInput(format!("couldn't read track {id}: {e}")))?;
    // Averaged as power, not dB: a 2-bar stop (near silence) would weigh
    // far too much and turn a breakdown into a "drop".
    let mean = |r: &[f32]| {
        10.0 * (r.iter().map(|l| 10f32.powf(l / 10.0)).sum::<f32>() / r.len().max(1) as f32).log10()
    };
    let lead_in = usize::from(starts_on_even_bars(&bass.levels));
    let from = first + 4 * lead_in;
    let lines: Vec<usize> = (from..beats.len()).step_by(8).collect();
    let bounds: Vec<i64> = lines.iter().map(|&b| beat_us(b)).collect();
    let levels: Vec<f32> = bass.levels[4 * lead_in..].chunks(8).map(mean).collect();
    // Where a phrase starts (within a bar), a smaller change counts:
    // phrase analysis alone puts cues mid-loop on some tracks.
    let phrase_near = |line: usize| {
        phrases
            .phrases
            .iter()
            .any(|p| (p.beat as i64 - 1 - lines[line] as i64).abs() <= 4)
    };
    let change: Vec<f32> = (0..levels.len())
        .map(|i| {
            if i == 0 {
                return 0.0;
            }
            mean(&levels[i..(i + 2).min(levels.len())]) - mean(&levels[i.saturating_sub(2)..i])
        })
        .collect();
    // The 8- and 4-bar lines win a close call with the 2-bar ones.
    let score = |i: usize| {
        let weight = match i % 4 {
            0 => 1.1,
            2 => 1.05,
            _ => 1.0,
        };
        change.get(i).map_or(0.0, |c| c.abs() * weight)
    };
    // The intro on the downbeat nearest the first sound: some grids run back
    // over seconds of silence.
    let sound = bass.first_sound_us.unwrap_or(0);
    let intro = beats
        .iter()
        .filter(|b| b.bar_position == 1)
        .min_by_key(|b| (b.time_us - sound).abs())
        .map_or(bounds[0], |b| b.time_us);
    let mut out = vec![CueSuggestion {
        start_us: intro,
        label: "Intro".into(),
        why: if intro == beat_us(first) {
            "first downbeat".into()
        } else {
            "first downbeat with sound".into()
        },
    }];
    let mut last_line = 0;
    // A drop comes up to the track's full bass and a break leaves it: a step
    // between two quiet parts is neither.
    let mut sorted = levels.clone();
    sorted.sort_by(f32::total_cmp);
    let full = sorted[sorted.len() * 9 / 10];
    let near_full = |i: usize| {
        let after = mean(&levels[i..(i + 2).min(levels.len())]);
        after.max(after - change[i]) >= full - 6.0
    };
    // ponytail: fixed dB steps on the bass; a learned model (rekordbox's)
    // also hears builds and melody changes.
    for i in 1..levels.len() {
        let enough = if phrase_near(i) { 1.5 } else { 3.0 };
        let peak = score(i) > score(i - 1) && score(i) >= score(i + 1);
        if change[i].abs() < enough || !peak || !near_full(i) {
            continue;
        }
        // Off the 4-bar lines, the 4-bar line next to it takes the cue
        // when the change there is nearly as big (a build or fill bar
        // runs into the real drop).
        let i = match i % 2 {
            1 => [i + 1, i - 1]
                .into_iter()
                .filter(|&j| j < levels.len() && change[j] * change[i] > 0.0)
                .max_by(|&a, &b| score(a).total_cmp(&score(b)))
                .filter(|&j| score(j) >= 0.6 * score(i) && change[j].abs() >= enough)
                .unwrap_or(i),
            _ => i,
        };
        let label = if change[i] > 0.0 { "Drop" } else { "Break" };
        // A break 4 bars or less before a drop is a fill or a stop into
        // it: the drop takes its place. Otherwise 4 bars at least between
        // cues, and a second drop (or break) in a row only goes further.
        let after_break = out.len() > 1 && out[out.len() - 1].label == "Break";
        if label == "Drop" && after_break && i <= last_line + 2 {
            out.pop();
        } else if i < last_line + 2 || (out.len() > 1 && out[out.len() - 1].label == label) {
            continue;
        }
        last_line = i;
        if out.len() > 1 && out[out.len() - 1].label == label {
            continue;
        }
        out.push(CueSuggestion {
            start_us: bounds[i],
            label: label.into(),
            why: format!(
                "bass {:+.0} dB at bar {}{}",
                change[i],
                i * 2 + 1 + lead_in,
                if phrase_near(i) {
                    ", a phrase starts"
                } else {
                    ""
                }
            ),
        });
    }
    // The outro phrase, on the nearest 2-bar line.
    if let Some(p) = phrases.phrases.iter().find(|p| p.label == "Outro") {
        let at = beat_us(p.beat as usize - 1);
        let line = (0..lines.len())
            .min_by_key(|&l| (bounds[l] - at).abs())
            .unwrap();
        if out
            .iter()
            .all(|s| (s.start_us - bounds[line]).abs() >= 4 * 4 * period)
        {
            out.push(CueSuggestion {
                start_us: bounds[line],
                label: "Outro".into(),
                why: format!("Outro phrase from beat {}", p.beat),
            });
        }
    }
    let from = if phrases.phrases.is_empty() {
        "bass"
    } else {
        "bass and phrases"
    };
    let suggestions = out;
    let mut suggestions = suggestions;
    // Where the vocals come in: a cue on the nearest 2-bar line, or on the
    // cue within 2 bars.
    let vocals = crate::vocals::vocal_regions_of(
        library,
        crate::vocals::GetVocalRegionsInput { track_id: id },
    )?;
    let bar_us = 4 * (beat_us(beats.len() - 1) - beat_us(0)) / (beats.len() as i64 - 1);
    // Pieces split by less than a bar (a breath) are one line.
    let mut sung: Vec<crate::vocals::VocalRegion> = Vec::new();
    for r in &vocals.regions {
        match sung.last_mut() {
            Some(last) if r.start_us - last.end_us < bar_us => {
                last.end_us = last.end_us.max(r.end_us)
            }
            _ => sung.push(*r),
        }
    }
    let mut last_end: Option<i64> = None;
    for r in &sung {
        // Short bits (ad-libs, a shout) neither count nor hide the
        // next entrance; a line back within 8 bars isn't a new one.
        if r.end_us - r.start_us < 2 * bar_us {
            continue;
        }
        let new = last_end.is_none_or(|end| r.start_us - end >= 8 * bar_us);
        last_end = Some(r.end_us);
        if !new {
            continue;
        }
        let Some(&line) = bounds[..lines.len()]
            .iter()
            .min_by_key(|&&b| (b - r.start_us).abs())
        else {
            continue;
        };
        match suggestions
            .iter_mut()
            .find(|s| (s.start_us - line).abs() <= 2 * bar_us + bar_us / 4)
        {
            Some(s) if !s.label.ends_with("Vocal") => {
                s.label += " + Vocal";
                s.why += ", vocals come in";
            }
            Some(_) => {}
            None => suggestions.push(CueSuggestion {
                start_us: line,
                label: "Vocal".into(),
                why: format!(
                    "vocals come in ({})",
                    vocals.source.as_deref().unwrap_or("detected")
                ),
            }),
        }
    }
    // Nothing in the last 4 bars: the track is ending.
    suggestions.retain(|s| s.label.starts_with("Intro") || s.start_us < bass.end_us - 4 * bar_us);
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
                    .all(|c| (c.start_us - s.start_us).abs() >= 2 * bar_us - bar_us / 4)
            })
            .collect();
        // The pads go to the cues in time order, but never a vocal on its
        // own: vocal analysis also hears voice-like synths, so those stay
        // memory cues. A vocal on a drop or break ("Drop + Vocal") keeps it.
        let pads = free.clone().count();
        let on_pads: Vec<usize> = (0..new.len())
            .filter(|&i| new[i].label != "Vocal")
            .take(pads)
            .collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 64 bars, by beat, whose bass comes and goes every 8 bars after
    /// `lead` bars.
    fn beats(lead: usize) -> Vec<f32> {
        (0..256)
            .map(|i| match (i / 4 + 8 - lead) / 8 % 2 {
                0 => -30.0,
                // A little unevenness, as in any track.
                _ => -10.0 + (i % 3) as f32,
            })
            .collect()
    }

    #[test]
    fn phrases_start_on_even_bars_only_after_an_odd_lead_in() {
        assert!(!starts_on_even_bars(&beats(0)));
        assert!(starts_on_even_bars(&beats(1)));
        assert!(!starts_on_even_bars(&beats(2)));
        // Nothing to go by: too short, all the same, silent.
        assert!(!starts_on_even_bars(&beats(1)[..48]));
        assert!(!starts_on_even_bars(&[-10.0; 256]));
        assert!(!starts_on_even_bars(&[-100.0; 256]));
    }
}
