//! Vocal regions (rekordbox's vocal position detection): rekordbox's own
//! from the `PVDI` section of its `.2EX` analysis file, else TuneOx's
//! (tuneox_audio::vocal), found during analysis and kept in the library.
//! research/vocal-detection.md has the format and the measurements.

use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_audio::VocalFrames;
use tuneox_core::TrackId;
use tuneox_library::Library;
use tuneox_pioneer::anlz::AnlzFile;

use crate::{Command, Context, Effect, Error, Result};

/// rekordbox's levels run 0–4; a frame at this level or more is vocal.
// ponytail: rekordbox's own display threshold isn't known.
const PVDI_VOCAL_LEVEL: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VocalRegion {
    pub start_us: i64,
    pub end_us: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VocalRegionsOutput {
    pub track_id: TrackId,
    /// "rekordbox", "tuneox", or none when the track has no vocal analysis.
    pub source: Option<String>,
    pub regions: Vec<VocalRegion>,
}

/// rekordbox's per-frame vocal levels for a track, if its analysis has them.
pub(crate) fn rekordbox_levels(
    library: &Library,
    track_id: TrackId,
) -> Result<Option<tuneox_pioneer::anlz::VocalDetect>> {
    let Some(dir) = library.analysis_dir(track_id)? else {
        return Ok(None);
    };
    let Ok(bytes) = std::fs::read(Path::new(&dir).join("ANLZ0000.2EX")) else {
        return Ok(None);
    };
    Ok(AnlzFile::parse(bytes)
        .and_then(|a| a.vocal_detect())
        .ok()
        .flatten())
}

/// Runs of vocal frames as regions.
fn frame_regions(frame_secs: f64, vocal: impl Iterator<Item = bool>) -> Vec<VocalRegion> {
    let flags: Vec<bool> = vocal.collect();
    let us = |i: usize| (i as f64 * frame_secs * 1e6).round() as i64;
    tuneox_audio::vocal_runs(&flags)
        .into_iter()
        .map(|(a, b)| VocalRegion {
            start_us: us(a),
            end_us: us(b),
        })
        .collect()
}

/// TuneOx's regions from vocal scores, beat by beat on the track's grid.
fn detect(
    library: &Library,
    track_id: TrackId,
    frames: &VocalFrames,
) -> Result<Option<Vec<VocalRegion>>> {
    let Some(grid) = library.beat_grid(track_id)? else {
        return Ok(None);
    };
    let beats: Vec<i64> = grid.beats.iter().map(|b| b.time_us).collect();
    if beats.is_empty() {
        return Ok(None);
    }
    let end_us = (frames.features.len() as f64 * frames.frame_secs * 1e6) as i64;
    let vocal = tuneox_audio::detect_vocal_beats(frames, &beats);
    Ok(Some(
        tuneox_audio::vocal_runs(&vocal)
            .into_iter()
            .map(|(a, b)| VocalRegion {
                start_us: beats[a],
                end_us: beats.get(b).copied().unwrap_or(end_us),
            })
            .collect(),
    ))
}

/// Stores TuneOx's vocal regions for a track the analysis just scored,
/// unless rekordbox has its own or TuneOx has some already.
pub(crate) fn detect_missing(
    library: &Library,
    track_id: TrackId,
    frames: &VocalFrames,
    redo: bool,
) -> Result<()> {
    if (!redo && library.vocals(track_id)?.is_some())
        || rekordbox_levels(library, track_id)?.is_some()
    {
        return Ok(());
    }
    if let Some(regions) = detect(library, track_id, frames)? {
        library.set_vocals(
            track_id,
            Some(&serde_json::to_string(&regions).expect("JSON")),
        )?;
    }
    Ok(())
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetVocalRegionsInput {
    pub track_id: TrackId,
}

pub struct GetVocalRegions;

impl Command for GetVocalRegions {
    const NAME: &'static str = "get_vocal_regions";
    const DESCRIPTION: &'static str = "Where a track has vocals, as time regions: rekordbox's vocal position detection when its analysis has it, else TuneOx's own (found during analysis, or by detect_vocals). `source` says which; empty when neither has run.";
    const EFFECT: Effect = Effect::Read;
    type Input = GetVocalRegionsInput;
    type Output = VocalRegionsOutput;

    fn run(ctx: &mut Context, input: GetVocalRegionsInput) -> Result<VocalRegionsOutput> {
        vocal_regions_of(&ctx.library, input)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DetectVocalsInput {
    pub track_id: TrackId,
    /// Save them as the track's TuneOx vocal regions; otherwise only report them.
    #[serde(default)]
    pub apply: bool,
}

pub struct DetectVocals;

impl Command for DetectVocals {
    const NAME: &'static str = "detect_vocals";
    const DESCRIPTION: &'static str = "TuneOx's own vocal detection: decodes the track and marks the beats where a pitched, moving voice is heard (no ML model), smoothed over a bar. Needs the track's beat grid. Analysis runs it for tracks without rekordbox's vocal data; `apply` saves the result (get_vocal_regions still prefers rekordbox's). A heuristic: synth leads with vibrato can count as vocals.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DetectVocalsInput;
    type Output = VocalRegionsOutput;

    fn run(ctx: &mut Context, input: DetectVocalsInput) -> Result<VocalRegionsOutput> {
        let id = input.track_id;
        let track = ctx
            .library
            .track(id)?
            .ok_or_else(|| Error::NotFound(format!("track {id}")))?;
        let frames = tuneox_audio::vocal_frames(Path::new(&track.info.path))
            .map_err(|e| Error::InvalidInput(format!("can't decode track {id}: {e}")))?;
        let regions = detect(&ctx.library, id, &frames)?.ok_or_else(|| {
            Error::InvalidInput(format!("track {id} has no beat grid: analyze it first"))
        })?;
        if input.apply {
            ctx.library
                .set_vocals(id, Some(&serde_json::to_string(&regions).expect("JSON")))?;
        }
        Ok(VocalRegionsOutput {
            track_id: id,
            source: Some("tuneox".into()),
            regions,
        })
    }
}

/// Where a track has vocals: rekordbox's detection, else TuneOx's.
pub(crate) fn vocal_regions_of(
    library: &Library,
    input: GetVocalRegionsInput,
) -> Result<VocalRegionsOutput> {
    let track_id = input.track_id;
    if library.track(track_id)?.is_none() {
        return Err(Error::NotFound(format!("track {track_id}")));
    }
    if let Some(v) = rekordbox_levels(library, track_id)? {
        return Ok(VocalRegionsOutput {
            track_id,
            source: Some("rekordbox".into()),
            regions: frame_regions(
                v.frame_secs(),
                v.levels.iter().map(|&l| l >= PVDI_VOCAL_LEVEL),
            ),
        });
    }
    let regions: Option<Vec<VocalRegion>> = library
        .vocals(track_id)?
        .and_then(|json| serde_json::from_str(&json).ok());
    Ok(VocalRegionsOutput {
        track_id,
        source: regions.as_ref().map(|_| "tuneox".into()),
        regions: regions.unwrap_or_default(),
    })
}
