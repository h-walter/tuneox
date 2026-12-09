//! Finds files made from lossy streams: a WAV ripped from a 128 kbps stream
//! looks lossless but sounds like the stream.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::TrackId;

use crate::{Command, Context, Effect, Error, Result};

pub struct CheckAudioQuality;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckAudioQualityInput {
    /// Library tracks to check.
    #[serde(default)]
    pub track_ids: Vec<TrackId>,
    /// A playlist's tracks to check.
    pub playlist_id: Option<i64>,
    /// Audio files, or folders searched recursively (a download folder, a
    /// stick's Contents folder).
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    /// Sound stops at 16 kHz or lower: a 128 kbps MP3 or stream, or worse.
    Low,
    /// Stops at 17–19 kHz: a 192–320 kbps MP3 or stream.
    Medium,
    /// Goes up to 20 kHz or more: lossless, or as good as.
    Full,
    /// Nothing above 11 kHz to judge by.
    Unclear,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FileQuality {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_id: Option<TrackId>,
    pub quality: Quality,
    /// The highest 1 kHz band with sound in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cutoff_hz: Option<u32>,
    pub sample_rate: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CheckAudioQualityOutput {
    /// Worst first.
    pub files: Vec<FileQuality>,
    pub low: u32,
    pub medium: u32,
    pub full: u32,
    pub unclear: u32,
    /// Files that couldn't be decoded, with why.
    pub unreadable: Vec<(String, String)>,
}

fn quality(cutoff_hz: Option<u32>) -> Quality {
    match cutoff_hz {
        None => Quality::Unclear,
        Some(hz) if hz <= 16_000 => Quality::Low,
        Some(hz) if hz < 20_000 => Quality::Medium,
        Some(_) => Quality::Full,
    }
}

impl Command for CheckAudioQuality {
    const NAME: &'static str = "check_audio_quality";
    const DESCRIPTION: &'static str = "Measures how high each file's sound goes, from 60 seconds in the middle of the track. Lossy encoders cut the top off, so this finds files made from 128 kbps MP3s or streams (SoundCloud rips saved as WAV, for example) whatever their format says: low = stops at 16 kHz or lower, medium = 17–19 kHz (192–320 kbps), full = 20 kHz or more. Checks library tracks, a playlist, or files and folders (such as a download folder or a USB stick). Only reads the files.";
    const EFFECT: Effect = Effect::Read;
    type Input = CheckAudioQualityInput;
    type Output = CheckAudioQualityOutput;

    fn run(ctx: &mut Context, input: CheckAudioQualityInput) -> Result<CheckAudioQualityOutput> {
        let mut ids = input.track_ids;
        if let Some(id) = input.playlist_id {
            ids.extend(ctx.library.playlist_tracks(id)?);
        }
        let mut files: Vec<(PathBuf, Option<TrackId>)> = Vec::new();
        for id in ids {
            let track = ctx
                .library
                .track(id)?
                .ok_or_else(|| Error::NotFound(format!("track {id}")))?;
            files.push((PathBuf::from(track.info.path), Some(id)));
        }
        for path in &input.paths {
            let path = Path::new(path);
            if !path.exists() {
                return Err(Error::NotFound(path.display().to_string()));
            }
            let (mut found, mut _not_audio) = (Vec::new(), 0);
            crate::add_files::collect(path, &mut found, &mut _not_audio);
            files.extend(found.into_iter().map(|p| (p, None)));
        }
        if files.is_empty() {
            return Err(Error::InvalidInput(
                "give track_ids, playlist_id or paths".into(),
            ));
        }

        // Decoding is the slow part: one file per core.
        let total = files.len();
        let next = AtomicUsize::new(0);
        let (tx, rx) = mpsc::channel();
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
        let mut out = CheckAudioQualityOutput {
            files: Vec::new(),
            low: 0,
            medium: 0,
            full: 0,
            unclear: 0,
            unreadable: Vec::new(),
        };
        std::thread::scope(|s| {
            for _ in 0..workers {
                let (tx, files, next) = (tx.clone(), &files, &next);
                s.spawn(move || {
                    while let Some((path, id)) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let _ = tx.send((path, *id, tuneox_audio::bandwidth(path)));
                    }
                });
            }
            drop(tx);
            for (done, (path, track_id, result)) in rx.into_iter().enumerate() {
                ctx.progress("Checking audio quality", done as u64, total as u64);
                let path = path.display().to_string();
                match result {
                    Ok(b) => {
                        let quality = quality(b.cutoff_hz);
                        *match quality {
                            Quality::Low => &mut out.low,
                            Quality::Medium => &mut out.medium,
                            Quality::Full => &mut out.full,
                            Quality::Unclear => &mut out.unclear,
                        } += 1;
                        out.files.push(FileQuality {
                            path,
                            track_id,
                            quality,
                            cutoff_hz: b.cutoff_hz,
                            sample_rate: b.sample_rate,
                        });
                    }
                    Err(e) => out.unreadable.push((path, e)),
                }
            }
        });
        out.files
            .sort_by(|a, b| (a.cutoff_hz, &a.path).cmp(&(b.cutoff_hz, &b.path)));
        out.unreadable.sort();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tuneox_library::Library;

    use crate::{Context, run_json};

    #[test]
    fn checks_folders_and_reports_unreadable_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("broken.wav"), b"not audio").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"skip me").unwrap();
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let out = run_json(
            &mut ctx,
            "check_audio_quality",
            json!({ "paths": [dir.path()] }),
        )
        .unwrap();
        assert_eq!(out["files"], json!([]));
        assert_eq!(out["unreadable"].as_array().unwrap().len(), 1);
        assert!(run_json(&mut ctx, "check_audio_quality", json!({})).is_err());
    }
}
