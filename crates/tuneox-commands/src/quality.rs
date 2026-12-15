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
    /// Skip library tracks already checked whose file hasn't changed size.
    #[serde(default)]
    pub only_unchecked: bool,
}

#[derive(Debug, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    /// Sound stops at 15 kHz or lower: worse than a 128 kbps stream.
    Low,
    /// Stops at 16–19 kHz: a 128–320 kbps MP3 or stream. 16 kHz is
    /// SoundCloud's quality, what most DJs' downloads have, so it isn't
    /// flagged.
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
        Some(hz) if hz < 16_000 => Quality::Low,
        Some(hz) if hz < 20_000 => Quality::Medium,
        Some(_) => Quality::Full,
    }
}

impl Command for CheckAudioQuality {
    const NAME: &'static str = "check_audio_quality";
    const DESCRIPTION: &'static str = "Measures how high each file's sound goes, from 60 seconds in the middle of the track. Lossy encoders cut the top off, so this finds files made from 128 kbps MP3s or streams (SoundCloud rips saved as WAV, for example) whatever their format says: low = stops at 15 kHz or lower (worse than a 128 kbps stream), medium = 16–19 kHz (128–320 kbps; 16 kHz is SoundCloud's quality), full = 20 kHz or more. Checks library tracks, a playlist, or files and folders (such as a download folder or a USB stick). Only reads the files; results for library tracks are kept, and the app's track list warns about low quality ones.";
    const EFFECT: Effect = Effect::Edit;
    type Input = CheckAudioQualityInput;
    type Output = CheckAudioQualityOutput;

    fn run(ctx: &mut Context, input: CheckAudioQualityInput) -> Result<CheckAudioQualityOutput> {
        if input.track_ids.is_empty() && input.playlist_id.is_none() && input.paths.is_empty() {
            return Err(Error::InvalidInput(
                "give track_ids, playlist_id or paths".into(),
            ));
        }
        let checked: std::collections::HashMap<TrackId, Option<u64>> = if input.only_unchecked {
            ctx.library
                .quality_checks()?
                .into_iter()
                .map(|c| (c.track, c.file_size))
                .collect()
        } else {
            Default::default()
        };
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
            let path = PathBuf::from(track.info.path);
            let size = std::fs::metadata(&path).ok().map(|m| m.len());
            if checked.get(&id).is_some_and(|&was| was == size) {
                continue;
            }
            files.push((path, Some(id)));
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
        std::thread::scope(|s| -> Result<()> {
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
                        if let Some(track) = track_id {
                            ctx.library
                                .save_quality_check(&tuneox_library::QualityCheck {
                                    track,
                                    cutoff_hz: b.cutoff_hz,
                                    file_size: std::fs::metadata(&path).ok().map(|m| m.len()),
                                })?;
                        }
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
            Ok(())
        })?;
        out.files
            .sort_by(|a, b| (a.cutoff_hz, &a.path).cmp(&(b.cutoff_hz, &b.path)));
        out.unreadable.sort();
        Ok(out)
    }
}

pub struct ListTrackIssues;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListTrackIssuesInput {}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TrackQuality {
    pub track_id: TrackId,
    pub quality: Quality,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cutoff_hz: Option<u32>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct DismissedIssue {
    pub track_id: TrackId,
    pub issue: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ListTrackIssuesOutput {
    /// Every library track check_audio_quality has measured.
    pub quality: Vec<TrackQuality>,
    /// Warnings the user dismissed, by issue id.
    pub dismissed: Vec<DismissedIssue>,
    /// Tracks whose beat grid is stale: rekordbox's analysis went missing on
    /// a re-import and the old grid was kept (issue id stale_grid).
    pub stale_grids: Vec<TrackId>,
}

impl Command for ListTrackIssues {
    const NAME: &'static str = "list_track_issues";
    const DESCRIPTION: &'static str = "What the track list warns about that isn't in the tracks' own fields: each measured track's audio quality (from check_audio_quality) and the warnings the user dismissed. Issue ids: low_quality, stale_grid, no_artist, artist_in_title, title_junk, no_genre, odd_characters.";
    const EFFECT: Effect = Effect::Read;
    type Input = ListTrackIssuesInput;
    type Output = ListTrackIssuesOutput;

    fn run(ctx: &mut Context, _: ListTrackIssuesInput) -> Result<ListTrackIssuesOutput> {
        Ok(ListTrackIssuesOutput {
            quality: ctx
                .library
                .quality_checks()?
                .into_iter()
                .map(|c| TrackQuality {
                    track_id: c.track,
                    quality: quality(c.cutoff_hz),
                    cutoff_hz: c.cutoff_hz,
                })
                .collect(),
            dismissed: ctx
                .library
                .dismissed_issues()?
                .into_iter()
                .map(|(track_id, issue)| DismissedIssue { track_id, issue })
                .collect(),
            stale_grids: ctx.library.stale_grids()?,
        })
    }
}

pub struct DismissTrackIssues;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DismissTrackIssuesInput {
    pub track_ids: Vec<TrackId>,
    /// Issue ids, as list_track_issues names them.
    pub issues: Vec<String>,
    /// Bring dismissed warnings back instead.
    #[serde(default)]
    pub restore: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct DismissTrackIssuesOutput {}

impl Command for DismissTrackIssues {
    const NAME: &'static str = "dismiss_track_issues";
    const DESCRIPTION: &'static str = "Dismisses track list warnings (or brings them back with restore). A dismissed warning stays on the track, shown quietly; warnings of other kinds still show.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DismissTrackIssuesInput;
    type Output = DismissTrackIssuesOutput;

    fn run(ctx: &mut Context, input: DismissTrackIssuesInput) -> Result<DismissTrackIssuesOutput> {
        ctx.library
            .set_issues_dismissed(&input.track_ids, &input.issues, !input.restore)?;
        Ok(DismissTrackIssuesOutput {})
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tuneox_library::Library;

    use super::{Quality, quality};
    use crate::{Context, run_json};

    #[test]
    fn only_worse_than_a_128_kbps_stream_is_low() {
        assert_eq!(quality(Some(15_000)), Quality::Low);
        assert_eq!(
            quality(Some(16_000)),
            Quality::Medium,
            "SoundCloud's 128 kbps"
        );
        assert_eq!(quality(Some(19_000)), Quality::Medium);
        assert_eq!(quality(Some(20_000)), Quality::Full);
        assert_eq!(quality(None), Quality::Unclear);
    }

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

    #[test]
    fn dismissed_warnings_are_kept_and_can_be_restored_or_undone() {
        let mut lib = Library::open_in_memory().unwrap();
        let import = lib.import("usb", "WALTER").unwrap();
        let info = tuneox_core::TrackInfo {
            path: "/Volumes/WALTER/a.wav".into(),
            title: "A".into(),
            ..Default::default()
        };
        let id = import.upsert_track("1", &info, None).unwrap().id;
        import.commit().unwrap();
        let mut ctx = Context::new(lib, None);
        let dismissed = |ctx: &mut Context| {
            run_json(ctx, "list_track_issues", json!({})).unwrap()["dismissed"].clone()
        };
        let issues = json!({ "track_ids": [id], "issues": ["low_quality", "no_artist"] });
        run_json(&mut ctx, "dismiss_track_issues", issues).unwrap();
        assert_eq!(dismissed(&mut ctx).as_array().unwrap().len(), 2);
        let restore = json!({ "track_ids": [id], "issues": ["no_artist"], "restore": true });
        run_json(&mut ctx, "dismiss_track_issues", restore).unwrap();
        assert_eq!(
            dismissed(&mut ctx),
            json!([{ "track_id": id, "issue": "low_quality" }])
        );
        run_json(&mut ctx, "undo", json!({})).unwrap();
        assert_eq!(
            dismissed(&mut ctx).as_array().unwrap().len(),
            2,
            "undo brings no_artist's dismissal back"
        );
    }
}
