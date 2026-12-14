//! TuneOx's own phrase analysis, for tracks rekordbox never analysed: the
//! track in 4-bar spans from its first downbeat, each named by how loud its
//! low band is against the track's loud parts (high-mood names: Intro, Up,
//! Down, Chorus, Outro).
//!
//! On 147 rekordbox-analysed tracks (2026-12-11) it names 77% of beats as
//! rekordbox does, and finds 58% of its phrase changes (F1, within half a
//! bar). ponytail: loudness rules; rekordbox's learned model also hears
//! vocals and builds, so Up and Chorus are where it differs most.

use schemars::JsonSchema;
use serde::Deserialize;
use tuneox_core::{TrackId, WaveformResolution, WaveformStyle};
use tuneox_library::Library;
use tuneox_pioneer::anlz::{self, PhraseMood};

use crate::waveform::{GetPhrasesOutput, PhraseOut, load_waveform};
use crate::{Command, Context, Effect, Result};

/// Beats per span: 4 bars.
const SPAN_BEATS: usize = 16;
/// A span this close (dB) to the track's loud level is a Chorus …
const FULL_DB: f32 = 3.0;
/// … and one this far under it a Down; between, an Up.
const LOW_DB: f32 = 10.0;
/// Spans before a Chorus that build up to it (Up), at most.
const BUILD_SPANS: usize = 4;
/// The opening and closing runs (Intro, Outro) are at most this many beats.
const ENDS_BEATS: usize = 64;
/// A run of one name is cut into phrases of at most this many beats.
const PHRASE_BEATS: usize = 32;

/// Names spans by their low-band level (dB), for the high mood.
fn names(levels: &[f32]) -> Vec<&'static str> {
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    let loud = sorted[(sorted.len() * 9 / 10).min(sorted.len() - 1)];
    let mut out: Vec<&str> = levels
        .iter()
        .map(|&v| {
            if v < loud - LOW_DB {
                "Down"
            } else if v < loud - FULL_DB {
                "Up"
            } else {
                "Chorus"
            }
        })
        .collect();
    // A quieter stretch leading into a Chorus builds up to it.
    for k in 1..out.len() {
        if out[k] == "Chorus" && out[k - 1] != "Chorus" {
            for m in (k.saturating_sub(BUILD_SPANS)..k).rev() {
                if out[m] == "Chorus" {
                    break;
                }
                out[m] = "Up";
            }
        }
    }
    // The opening run is the Intro, the closing one the Outro.
    let spans = ENDS_BEATS / SPAN_BEATS;
    let first = out[0];
    let intro = out.iter().take(spans).take_while(|&&n| n == first).count();
    let last = out[out.len() - 1];
    let outro = out[intro..]
        .iter()
        .rev()
        .take(spans)
        .take_while(|&&n| n == last)
        .count();
    let n = out.len();
    out[..intro].fill("Intro");
    out[n - outro..].fill("Outro");
    out
}

/// A track's phrases from its beat grid and three-band waveform; None
/// without them.
pub(crate) fn detect(library: &Library, track_id: TrackId) -> Result<Option<GetPhrasesOutput>> {
    let Some(grid) = library.beat_grid(track_id)? else {
        return Ok(None);
    };
    let beats = grid.beats;
    let Ok(waveform) = load_waveform(
        library,
        track_id,
        WaveformStyle::ThreeBand,
        WaveformResolution::Detail,
    ) else {
        return Ok(None);
    };
    let Some(per_second) = waveform.columns_per_second else {
        return Ok(None);
    };
    let first = beats.iter().position(|b| b.bar_position == 1).unwrap_or(0);
    let column = |beat: usize| (beats[beat].time_us as f64 / 1e6 * per_second) as u32;
    let mut starts = Vec::new();
    let mut levels = Vec::new();
    for start in (first..beats.len().saturating_sub(1)).step_by(SPAN_BEATS) {
        let end = (start + SPAN_BEATS).min(beats.len() - 1);
        let lows: Vec<f64> = (column(start)..column(end).min(waveform.columns))
            .filter_map(|c| waveform.column(c).map(|r| r[0] as f64))
            .collect();
        if lows.is_empty() {
            break;
        }
        let power = lows.iter().map(|v| v * v).sum::<f64>() / lows.len() as f64;
        starts.push(start);
        levels.push((10.0 * (power + 1e-9).log10()) as f32);
    }
    if levels.is_empty() {
        return Ok(None);
    }
    let mut phrases: Vec<PhraseOut> = Vec::new();
    for (start, name) in starts.into_iter().zip(names(&levels)) {
        let beat = if phrases.is_empty() {
            1
        } else {
            start as u16 + 1
        };
        if let Some(last) = phrases.last()
            && last.label == name
            && usize::from(beat - last.beat) < PHRASE_BEATS
        {
            continue;
        }
        let kind = (1..=10)
            .find(|&k| anlz::phrase_label(PhraseMood::High, k) == name)
            .expect("a high-mood name");
        phrases.push(PhraseOut {
            beat,
            kind,
            label: name.to_string(),
            fill: false,
        });
    }
    Ok(Some(GetPhrasesOutput {
        track_id,
        mood: Some("high".into()),
        end_beat: Some(beats.len() as u16),
        phrases,
    }))
}

/// Detects and saves phrases for a track TuneOx analysed itself, unless it
/// has some (rekordbox's, or saved in TuneOx). Used by the analysis.
/// TuneOx's phrases for a track without any; `redo` replaces TuneOx's own.
/// Tracks rekordbox analysed keep its phrases.
pub(crate) fn detect_missing(library: &Library, track_id: TrackId, redo: bool) -> Result<()> {
    if (!redo && library.phrases(track_id)?.is_some()) || library.analysis_dir(track_id)?.is_some()
    {
        return Ok(());
    }
    if let Some(found) = detect(library, track_id)? {
        library.set_phrases(
            track_id,
            Some(&serde_json::to_string(&found).expect("JSON")),
        )?;
    }
    Ok(())
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DetectPhrasesInput {
    pub track_id: TrackId,
    /// Save them as the track's phrases (as set_phrases does); otherwise
    /// only report them.
    #[serde(default)]
    pub apply: bool,
}

pub struct DetectPhrases;

impl Command for DetectPhrases {
    const NAME: &'static str = "detect_phrases";
    const DESCRIPTION: &'static str = "TuneOx's own phrase analysis: Intro, Up, Down, Chorus and Outro (rekordbox's high-mood names) from where the bass is full, partial or gone, on 4-bar steps of the beat grid. Needs the track's grid and three-band waveform (analyze_tracks makes them). Analysis runs it for tracks without rekordbox's phrases. `apply` saves them in place of any others (set_phrases with reset goes back). Agrees with rekordbox on about 3 in 4 beats.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DetectPhrasesInput;
    type Output = GetPhrasesOutput;

    fn run(ctx: &mut Context, input: DetectPhrasesInput) -> Result<GetPhrasesOutput> {
        let id = input.track_id;
        let found = detect(&ctx.library, id)?.ok_or_else(|| {
            crate::Error::InvalidInput(format!(
                "track {id} has no beat grid or waveform: analyze it first"
            ))
        })?;
        if input.apply {
            ctx.library
                .set_phrases(id, Some(&serde_json::to_string(&found).expect("JSON")))?;
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::names;

    #[test]
    fn names_spans_by_their_bass() {
        // Quiet intro and build, the drop, a breakdown, the drop again, a quiet end.
        let levels = [
            30.0, 30.0, 40.0, 45.0, 46.0, 46.0, 33.0, 33.0, 33.0, 33.0, 33.0, 33.0, 46.0, 46.0,
            30.0, 30.0,
        ];
        assert_eq!(
            names(&levels),
            [
                "Intro", "Intro", "Intro", "Chorus", "Chorus", "Chorus", "Down", "Down", "Up",
                "Up", "Up", "Up", "Chorus", "Chorus", "Outro", "Outro"
            ]
        );
    }
}
