//! rekordbox's EDIT mode: rearrange a track by beats without touching its
//! file, then render the arrangement to a new file (paid in rekordbox).
//!
//! An edit is an ordered list of source beat ranges on the track's beat
//! grid. Cut, copy, paste, delete and insert are all edits of that list, so
//! the app does them and stores the result with `set_track_edit`.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_audio::Audio;
use tuneox_core::{Beat, BeatGrid, TrackId};

use crate::convert::{AudioFormat, free_path, write_audio};
use crate::{Command, Context, Effect, Error, Result};

/// One piece of an edit: `beats` beats of the original from grid beat
/// `start_beat` (0 is the grid's first beat; before it or past the last,
/// the grid's tempo carries on).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditSegment {
    pub start_beat: i64,
    pub beats: u32,
    /// Volume change for this piece, dB (default 0).
    #[serde(default)]
    pub gain_db: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TrackEdit {
    /// The arrangement, played in this order.
    pub segments: Vec<EditSegment>,
}

/// Where beat `i` of `grid` falls, µs; the tempo at either end carries on
/// past it.
fn beat_time(grid: &BeatGrid, i: i64) -> i64 {
    let beats = &grid.beats;
    let last = beats.len() as i64 - 1;
    let edge = |b: &Beat| 60e6 * 100.0 / b.bpm_centi.max(1) as f64;
    if i < 0 {
        beats[0].time_us - (-i as f64 * edge(&beats[0])).round() as i64
    } else if i > last {
        let end = &beats[last as usize];
        end.time_us + ((i - last) as f64 * edge(end)).round() as i64
    } else {
        beats[i as usize].time_us
    }
}

fn bar_position(grid: &BeatGrid, i: i64) -> u8 {
    let n = grid.beats.len() as i64;
    match i {
        i if (0..n).contains(&i) => grid.beats[i as usize].bar_position,
        _ => {
            let anchor = grid.beats[0].bar_position as i64 - 1;
            ((anchor + i).rem_euclid(4) + 1) as u8
        }
    }
}

fn bpm_centi(grid: &BeatGrid, i: i64) -> u16 {
    grid.beats[i.clamp(0, grid.beats.len() as i64 - 1) as usize].bpm_centi
}

/// Renders `edit` of `audio` on `grid`, with the beat grid of the result.
pub(crate) fn render(audio: &Audio, grid: &BeatGrid, edit: &TrackEdit) -> (Audio, BeatGrid) {
    let rate = audio.sample_rate as f64;
    let frame = |us: i64| (us as f64 * rate / 1e6).round() as i64;
    let mut out = Audio {
        sample_rate: audio.sample_rate,
        samples: Vec::new(),
    };
    let mut beats = Vec::new();
    for seg in &edit.segments {
        let start_us = beat_time(grid, seg.start_beat);
        let out_start_us = (out.frames() as f64 * 1e6 / rate).round() as i64;
        for k in 0..seg.beats as i64 {
            let i = seg.start_beat + k;
            beats.push(Beat {
                time_us: out_start_us + beat_time(grid, i) - start_us,
                bar_position: bar_position(grid, i),
                bpm_centi: bpm_centi(grid, i),
            });
        }
        let gain = 10f32.powf(seg.gain_db / 20.0);
        let (a, b) = (
            frame(start_us),
            frame(beat_time(grid, seg.start_beat + seg.beats as i64)),
        );
        // ponytail: hard cuts, no crossfade at the joins; cut on beats (where
        // the transients are) and they're rarely heard. Add short fades if they are.
        for f in a..b {
            let (l, r) = if f >= 0 && (f as usize) < audio.frames() {
                let f = f as usize;
                (audio.samples[f * 2], audio.samples[f * 2 + 1])
            } else {
                (0.0, 0.0)
            };
            out.samples.extend([l * gain, r * gain]);
        }
    }
    (out, BeatGrid { beats })
}

fn track_grid(ctx: &Context, id: TrackId) -> Result<BeatGrid> {
    ctx.library
        .beat_grid(id)?
        .filter(|g| !g.beats.is_empty())
        .ok_or_else(|| {
            Error::InvalidInput(format!("track {id} has no beat grid; analyze it first"))
        })
}

fn load(ctx: &Context, id: TrackId) -> Result<Option<TrackEdit>> {
    Ok(match ctx.library.track_edit(id)? {
        Some(json) => Some(
            serde_json::from_str(&json)
                .map_err(|e| Error::InvalidInput(format!("track {id}'s edit is damaged: {e}")))?,
        ),
        None => None,
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrackEditInput {
    pub track_id: TrackId,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TrackEditOutput {
    pub track_id: TrackId,
    /// The stored edit; without one, the whole track as a single segment.
    pub edit: TrackEdit,
    /// Whether an edit is stored.
    pub saved: bool,
    /// The track's beat grid, for laying out bars.
    pub beats: Vec<Beat>,
    /// How long the edit plays, µs.
    pub length_us: i64,
}

fn output(ctx: &Context, id: TrackId) -> Result<TrackEditOutput> {
    let grid = track_grid(ctx, id)?;
    let stored = load(ctx, id)?;
    let saved = stored.is_some();
    let edit = stored.unwrap_or(TrackEdit {
        segments: vec![EditSegment {
            start_beat: 0,
            beats: grid.beats.len() as u32,
            gain_db: 0.0,
        }],
    });
    let length_us = edit
        .segments
        .iter()
        .map(|s| beat_time(&grid, s.start_beat + s.beats as i64) - beat_time(&grid, s.start_beat))
        .sum();
    Ok(TrackEditOutput {
        track_id: id,
        edit,
        saved,
        beats: grid.beats,
        length_us,
    })
}

pub struct GetTrackEdit;

impl Command for GetTrackEdit {
    const NAME: &'static str = "get_track_edit";
    const DESCRIPTION: &'static str = "A track's EDIT mode arrangement: the ordered beat ranges of the original it plays (start_beat on the beat grid, beats, gain_db), with the grid and the edit's length. A track never edited gives one segment covering every beat.";
    const EFFECT: Effect = Effect::Read;
    type Input = TrackEditInput;
    type Output = TrackEditOutput;

    fn run(ctx: &mut Context, input: TrackEditInput) -> Result<TrackEditOutput> {
        output(ctx, input.track_id)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetTrackEditInput {
    pub track_id: TrackId,
    pub edit: TrackEdit,
}

pub struct SetTrackEdit;

impl Command for SetTrackEdit {
    const NAME: &'static str = "set_track_edit";
    const DESCRIPTION: &'static str = "Creates or replaces a track's EDIT mode arrangement: an ordered list of segments, each beats beats of the original from grid beat start_beat, with an optional gain_db. Cutting, copying, pasting, deleting, inserting and moving bars are all changes to this list. The audio file isn't touched; render_edit writes the result to a new file.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetTrackEditInput;
    type Output = TrackEditOutput;

    fn run(ctx: &mut Context, input: SetTrackEditInput) -> Result<TrackEditOutput> {
        let id = input.track_id;
        track_grid(ctx, id)?;
        let segments = &input.edit.segments;
        if segments.is_empty() || segments.iter().all(|s| s.beats == 0) {
            return Err(Error::InvalidInput(
                "an edit needs at least one beat; clear_track_edit removes it".into(),
            ));
        }
        if segments
            .iter()
            .any(|s| !(-60.0..=12.0).contains(&s.gain_db))
        {
            return Err(Error::InvalidInput("gain_db must be −60 to +12".into()));
        }
        let json = serde_json::to_string(&input.edit).expect("JSON");
        ctx.library.set_track_edit(id, Some(&json))?;
        output(ctx, id)
    }
}

pub struct ClearTrackEdit;

impl Command for ClearTrackEdit {
    const NAME: &'static str = "clear_track_edit";
    const DESCRIPTION: &'static str =
        "Removes a track's EDIT mode arrangement, back to the whole track.";
    const EFFECT: Effect = Effect::Edit;
    type Input = TrackEditInput;
    type Output = TrackEditOutput;

    fn run(ctx: &mut Context, input: TrackEditInput) -> Result<TrackEditOutput> {
        ctx.library.set_track_edit(input.track_id, None)?;
        output(ctx, input.track_id)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderEditInput {
    pub track_id: TrackId,
    /// wav (default) or aiff.
    #[serde(default)]
    pub format: Option<AudioFormat>,
    /// 16 or 24 (default).
    #[serde(default)]
    pub bit_depth: Option<u16>,
    /// Add the rendered file to the collection as a new track, titled
    /// "<title> (Edit)", with a beat grid made from the edit. Default true.
    #[serde(default)]
    pub import: Option<bool>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RenderEditOutput {
    pub path: String,
    pub duration_secs: f64,
    pub beats: u64,
    /// The new track, if imported.
    pub track_id: Option<TrackId>,
}

pub struct RenderEdit;

impl Command for RenderEdit {
    const NAME: &'static str = "render_edit";
    const DESCRIPTION: &'static str = "Renders a track's EDIT mode arrangement (set_track_edit) to a new WAV or AIFF file at the original sample rate, in ~/Music/TuneOx/Collection as '<name> (Edit).wav' (never over an existing file), with the original's tags. By default it's added to the collection as a new track titled '<title> (Edit)' whose beat grid follows the edit. The original track and file are untouched.";
    const EFFECT: Effect = Effect::Edit;
    type Input = RenderEditInput;
    type Output = RenderEditOutput;

    fn run(ctx: &mut Context, input: RenderEditInput) -> Result<RenderEditOutput> {
        let id = input.track_id;
        let track = ctx
            .library
            .track(id)?
            .ok_or_else(|| Error::NotFound(format!("track {id}")))?;
        let grid = track_grid(ctx, id)?;
        let edit = load(ctx, id)?.ok_or_else(|| {
            Error::InvalidInput(format!(
                "track {id} has no edit; make one with set_track_edit"
            ))
        })?;
        let format = input.format.unwrap_or(AudioFormat::Wav);
        if !matches!(format, AudioFormat::Wav | AudioFormat::Aiff) {
            return Err(Error::InvalidInput("render to wav or aiff".into()));
        }
        let bits = input.bit_depth.unwrap_or(24);
        let source = PathBuf::from(&track.info.path);
        ctx.progress("Rendering", 0, 2);
        let audio = tuneox_audio::decode_file(&source)
            .map_err(|e| Error::InvalidInput(format!("{}: {e}", source.display())))?;
        let (rendered, new_grid) = render(&audio, &grid, &edit);
        let dir = match &ctx.music_folder {
            Some(music) => music.join("Collection"),
            None => source.parent().unwrap_or(Path::new(".")).to_path_buf(),
        };
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let ext = if format == AudioFormat::Aiff {
            "aiff"
        } else {
            "wav"
        };
        let dest = free_path(&dir, &format!("{stem} (Edit)"), ext);
        write_audio(&dest, &rendered, format, bits, None)?;
        ctx.progress("Rendering", 1, 2);
        let mut track_id = None;
        if input.import.unwrap_or(true) {
            let mut values = crate::file_tags::library_values(&track.info, &crate::file_tags::ALL);
            values.insert(
                crate::file_tags::Field::Title,
                Some(format!("{} (Edit)", track.info.title)),
            );
            values.retain(|_, v| v.is_some());
            crate::file_tags::write(&dest, &values)?;
            let added = crate::add_files::add(ctx, vec![dest.clone()])?;
            let new = *added.track_ids.first().ok_or_else(|| {
                Error::InvalidInput(format!("{} couldn't be added", dest.display()))
            })?;
            ctx.library.edit_beat_grid(new, Some(&new_grid))?;
            track_id = Some(new);
        }
        ctx.progress("Rendering", 2, 2);
        Ok(RenderEditOutput {
            path: dest.to_string_lossy().into_owned(),
            duration_secs: rendered.duration_secs(),
            beats: new_grid.beats.len() as u64,
            track_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tuneox_library::Library;

    use super::*;
    use crate::run_json;

    const RATE: usize = 44_100;
    /// 120 BPM: a beat every half second.
    const BEAT: usize = RATE / 2;

    /// Eight beats, each a one-sample click as loud as (beat + 1) / 10.
    fn click_track() -> Audio {
        let mut samples = vec![0f32; BEAT * 8 * 2];
        for beat in 0..8 {
            let x = (beat + 1) as f32 / 10.0;
            samples[beat * BEAT * 2] = x;
            samples[beat * BEAT * 2 + 1] = x;
        }
        Audio {
            sample_rate: RATE as u32,
            samples,
        }
    }

    #[test]
    fn a_rendered_edit_plays_the_beats_in_the_edited_order() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("clicks.wav");
        tuneox_audio::write_pcm(&original, &click_track(), 24, false).unwrap();
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let id = run_json(&mut ctx, "add_files", json!({ "paths": [original] })).unwrap()["added"]
            [0]
        .as_i64()
        .unwrap();
        ctx.library
            .edit_beat_grid(id, Some(&BeatGrid::steady(120.0, 0, 1, 3_999_999)))
            .unwrap();

        let fresh = run_json(&mut ctx, "get_track_edit", json!({ "track_id": id })).unwrap();
        assert_eq!(fresh["saved"], false);
        assert_eq!(fresh["edit"]["segments"][0]["beats"], 8);

        // Beats 5–6, then 1–2, then beat 3 at −6 dB, then beat 7 twice.
        let edit = json!({ "segments": [
            { "start_beat": 4, "beats": 2 },
            { "start_beat": 0, "beats": 2 },
            { "start_beat": 2, "beats": 1, "gain_db": -6.0206 },
            { "start_beat": 6, "beats": 1 },
            { "start_beat": 6, "beats": 1 },
        ]});
        let set = run_json(
            &mut ctx,
            "set_track_edit",
            json!({ "track_id": id, "edit": edit }),
        )
        .unwrap();
        assert_eq!(set["length_us"], 3_500_000);
        assert!(original.is_file());

        let out = run_json(&mut ctx, "render_edit", json!({ "track_id": id })).unwrap();
        assert_eq!(out["beats"], 7);
        let rendered = tuneox_audio::decode_file(Path::new(out["path"].as_str().unwrap())).unwrap();
        assert_eq!(rendered.frames(), BEAT * 7);
        let clicks: Vec<f32> = (0..7)
            .map(|b| (rendered.samples[b * BEAT * 2] * 100.0).round() / 100.0)
            .collect();
        assert_eq!(clicks, [0.5, 0.6, 0.1, 0.2, 0.15, 0.7, 0.7]);
        // Nothing else between the clicks.
        let loud = rendered.samples.iter().filter(|x| x.abs() > 0.01).count();
        assert_eq!(loud, 7 * 2);

        // The new track has a grid that follows the edit and its own title.
        let new = out["track_id"].as_i64().unwrap();
        assert_ne!(new, id);
        let grid = ctx.library.beat_grid(new).unwrap().unwrap();
        let times: Vec<i64> = grid.beats.iter().map(|b| b.time_us).collect();
        assert_eq!(times, (0..7).map(|b| b * 500_000).collect::<Vec<_>>());
        let bars: Vec<u8> = grid.beats.iter().map(|b| b.bar_position).collect();
        assert_eq!(bars, [1, 2, 1, 2, 3, 3, 3]);
        let t = run_json(&mut ctx, "get_track", json!({ "id": new })).unwrap();
        assert!(
            t["track"]["title"].as_str().unwrap().ends_with("(Edit)"),
            "{t}"
        );

        run_json(&mut ctx, "clear_track_edit", json!({ "track_id": id })).unwrap();
        assert!(run_json(&mut ctx, "render_edit", json!({ "track_id": id })).is_err());
    }
}
