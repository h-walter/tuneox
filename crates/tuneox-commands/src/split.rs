//! rekordbox's recording Auto Split, Auto Normalize and Auto Import: split
//! a file into pieces wherever it's silent long enough, peak-normalize, and
//! add the results to the collection. Each also works on any file.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_audio::Audio;
use tuneox_core::TrackId;

use crate::convert::{AudioFormat, free_path, write_audio};
use crate::{Command, Context, Effect, Error, Result};

const DEFAULT_SILENCE_SECS: f64 = 2.0;
const DEFAULT_THRESHOLD_DB: f64 = -50.0;
const DEFAULT_TARGET_DB: f64 = -0.3;
/// Level is measured in windows this long.
const WINDOW_SECS: f64 = 0.01;

/// The frame ranges of `audio` between silences of at least `min_secs`
/// (every sample below `threshold_db` dBFS). Silence before the first and
/// after the last piece is left out.
pub(crate) fn sound_spans(audio: &Audio, min_secs: f64, threshold_db: f64) -> Vec<(usize, usize)> {
    let threshold = 10f64.powf(threshold_db / 20.0) as f32;
    let window = ((audio.sample_rate as f64 * WINDOW_SECS) as usize).max(1);
    let min_windows = ((min_secs / WINDOW_SECS).ceil() as usize).max(1);
    let loud: Vec<bool> = audio
        .samples
        .chunks(window * 2)
        .map(|w| w.iter().any(|x| x.abs() >= threshold))
        .collect();
    let mut spans = Vec::new();
    let mut start: Option<usize> = None;
    let mut quiet = 0;
    for (i, &is_loud) in loud.iter().enumerate() {
        if is_loud {
            start.get_or_insert(i);
            quiet = 0;
        } else if let Some(s) = start {
            quiet += 1;
            if quiet >= min_windows {
                spans.push((s, i + 1 - quiet));
                start = None;
            }
        }
    }
    if let Some(s) = start {
        spans.push((s, loud.len() - quiet));
    }
    spans
        .into_iter()
        .map(|(a, b)| (a * window, (b * window).min(audio.frames())))
        .collect()
}

/// Scales `audio` so its loudest sample is at `target_db` dBFS. Returns the
/// gain applied, in dB (0 for silence).
pub(crate) fn normalize(audio: &mut Audio, target_db: f64) -> f64 {
    let peak = audio.samples.iter().fold(0f32, |m, x| m.max(x.abs()));
    if peak == 0.0 {
        return 0.0;
    }
    let gain = 10f64.powf(target_db / 20.0) / peak as f64;
    for x in &mut audio.samples {
        *x = (*x as f64 * gain) as f32;
    }
    20.0 * gain.log10()
}

fn decode(path: &Path) -> Result<Audio> {
    tuneox_audio::decode_file(path)
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", path.display())))
}

/// The format pieces of `path` are written in: its own if WAV or AIFF,
/// else WAV. Always 24-bit, which holds a recording exactly.
fn piece_format(path: &Path) -> AudioFormat {
    match path.extension().map(|e| e.to_string_lossy().to_lowercase()) {
        Some(e) if e == "aif" || e == "aiff" => AudioFormat::Aiff,
        _ => AudioFormat::Wav,
    }
}

fn write_piece(path: &Path, suffix: &str, audio: &Audio) -> Result<PathBuf> {
    let format = piece_format(path);
    let ext = if format == AudioFormat::Aiff {
        "aiff"
    } else {
        "wav"
    };
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let dir = path.parent().unwrap_or(Path::new("."));
    let dest = free_path(dir, &format!("{stem}{suffix}"), ext);
    write_audio(&dest, audio, format, 24, None)?;
    Ok(dest)
}

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct ProcessOptions {
    /// Split wherever it's silent long enough. process_recording's default:
    /// the recordingAutoSplit setting; split_audio_file always splits.
    #[serde(default)]
    pub split: Option<bool>,
    /// Seconds of silence that end a piece (default 2, or recordingSplitSilenceSecs).
    #[serde(default)]
    pub min_silence_secs: Option<f64>,
    /// Below this many dBFS counts as silence (default −50, or recordingSplitThresholdDb).
    #[serde(default)]
    pub threshold_db: Option<f64>,
    /// Peak-normalize each piece (default: recordingAutoNormalize, else off).
    #[serde(default)]
    pub normalize: Option<bool>,
    /// The peak level normalizing aims for, dBFS (default −0.3, or recordingNormalizeDb).
    #[serde(default)]
    pub target_db: Option<f64>,
    /// Add the new files to the collection (default: recordingAutoImport, else off).
    #[serde(default)]
    pub import: Option<bool>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ProcessOutput {
    /// The files written, in order. Empty when there was nothing to do.
    pub files: Vec<String>,
    /// The tracks they became, if imported.
    pub track_ids: Vec<TrackId>,
}

/// Splits and/or normalizes `path` into new files beside it, then imports
/// them (or, with nothing written, the file itself).
fn process(ctx: &mut Context, path: &Path, o: &ProcessOptions) -> Result<ProcessOutput> {
    let split = o.split.unwrap_or(false);
    let normalize_to = o
        .normalize
        .unwrap_or(false)
        .then_some(o.target_db.unwrap_or(DEFAULT_TARGET_DB));
    if !(-60.0..=0.0).contains(&normalize_to.unwrap_or(0.0)) {
        return Err(Error::InvalidInput("target_db must be −60 to 0".into()));
    }
    let mut files = Vec::new();
    if split || normalize_to.is_some() {
        let audio = decode(path)?;
        let spans = if split {
            sound_spans(
                &audio,
                o.min_silence_secs.unwrap_or(DEFAULT_SILENCE_SECS),
                o.threshold_db.unwrap_or(DEFAULT_THRESHOLD_DB),
            )
        } else {
            vec![(0, audio.frames())]
        };
        for (n, &(a, b)) in spans.iter().enumerate() {
            ctx.progress("Writing", n as u64, spans.len() as u64);
            let mut piece = Audio {
                sample_rate: audio.sample_rate,
                samples: audio.samples[a * 2..b * 2].to_vec(),
            };
            if let Some(target) = normalize_to {
                normalize(&mut piece, target);
            }
            let suffix = if split {
                format!(" - {:02}", n + 1)
            } else {
                " (normalized)".to_string()
            };
            files.push(write_piece(path, &suffix, &piece)?);
        }
    }
    let mut track_ids = Vec::new();
    if o.import.unwrap_or(false) {
        let to_add = if files.is_empty() {
            vec![path.to_path_buf()]
        } else {
            files.clone()
        };
        track_ids = crate::add_files::add(ctx, to_add)?.track_ids;
    }
    Ok(ProcessOutput {
        files: files
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        track_ids,
    })
}

// No deny_unknown_fields: serde can't combine it with flatten.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct FileProcessInput {
    /// An audio file, as an absolute path.
    pub path: String,
    #[serde(flatten)]
    pub options: ProcessOptions,
}

pub struct SplitAudioFile;

impl Command for SplitAudioFile {
    const NAME: &'static str = "split_audio_file";
    const DESCRIPTION: &'static str = "Splits an audio file into pieces wherever it stays below threshold_db (default −50 dBFS) for min_silence_secs (default 2 s), dropping the silences. Pieces are written beside it as '<name> - 01.wav' and so on (AIFF for an AIFF, 24-bit, never over an existing file), optionally peak-normalized (normalize, target_db) and added to the collection (import). The original is left as it is.";
    const EFFECT: Effect = Effect::Edit;
    type Input = FileProcessInput;
    type Output = ProcessOutput;

    fn run(ctx: &mut Context, input: FileProcessInput) -> Result<ProcessOutput> {
        let options = ProcessOptions {
            split: Some(true),
            ..input.options
        };
        process(ctx, Path::new(&input.path), &options)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NormalizeAudioFileInput {
    /// An audio file, as an absolute path.
    pub path: String,
    /// The peak level to aim for, dBFS (default −0.3).
    #[serde(default)]
    pub target_db: Option<f64>,
    /// Add the normalized copy to the collection.
    #[serde(default)]
    pub import: bool,
}

pub struct NormalizeAudioFile;

impl Command for NormalizeAudioFile {
    const NAME: &'static str = "normalize_audio_file";
    const DESCRIPTION: &'static str = "Peak-normalizes an audio file: writes '<name> (normalized).wav' beside it (AIFF for an AIFF, 24-bit) with its loudest sample at target_db (default −0.3 dBFS), and optionally adds it to the collection. The original is left as it is.";
    const EFFECT: Effect = Effect::Edit;
    type Input = NormalizeAudioFileInput;
    type Output = ProcessOutput;

    fn run(ctx: &mut Context, input: NormalizeAudioFileInput) -> Result<ProcessOutput> {
        let options = ProcessOptions {
            normalize: Some(true),
            target_db: input.target_db,
            import: Some(input.import),
            ..Default::default()
        };
        process(ctx, Path::new(&input.path), &options)
    }
}

pub struct ProcessRecording;

impl Command for ProcessRecording {
    const NAME: &'static str = "process_recording";
    const DESCRIPTION: &'static str = "What happens to a finished recording (rekordbox's Auto Split, Auto Normalize, Auto Import): split it on silence, peak-normalize the pieces and add them to the collection. Each option not given comes from settings (recordingAutoSplit, recordingSplitSilenceSecs, recordingSplitThresholdDb, recordingAutoNormalize, recordingNormalizeDb, recordingAutoImport; set with set_settings), all off by default. The desktop runs it after record_stop. New files go beside the recording; the recording itself is kept.";
    const EFFECT: Effect = Effect::Edit;
    type Input = FileProcessInput;
    type Output = ProcessOutput;

    fn run(ctx: &mut Context, input: FileProcessInput) -> Result<ProcessOutput> {
        let settings = crate::app_settings::read(ctx)?;
        let flag = |k: &str| settings.get(k).and_then(|v| v.as_bool());
        let num = |k: &str| settings.get(k).and_then(|v| v.as_f64());
        let o = input.options;
        let options = ProcessOptions {
            split: o.split.or(flag("recordingAutoSplit")),
            min_silence_secs: o.min_silence_secs.or(num("recordingSplitSilenceSecs")),
            threshold_db: o.threshold_db.or(num("recordingSplitThresholdDb")),
            normalize: o.normalize.or(flag("recordingAutoNormalize")),
            target_db: o.target_db.or(num("recordingNormalizeDb")),
            import: o.import.or(flag("recordingAutoImport")),
        };
        process(ctx, Path::new(&input.path), &options)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tuneox_library::Library;

    use super::*;
    use crate::convert::tests::sine;
    use crate::run_json;

    /// Tone 3 s, silence 3 s, tone 2 s, silence 1 s (too short to split),
    /// tone 2 s, at different levels.
    fn set_with_gaps() -> Audio {
        let mut audio = sine(3.0, 0.5);
        for (secs, amp) in [(3.0, 0.0), (2.0, 0.1), (1.0, 0.0), (2.0, 0.2)] {
            audio.samples.extend(sine(secs, amp).samples);
        }
        audio
    }

    fn peak(audio: &Audio) -> f32 {
        audio.samples.iter().fold(0f32, |m, x| m.max(x.abs()))
    }

    #[test]
    fn a_recording_is_split_on_silence_normalized_and_imported() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&library).unwrap(), Some(library));
        ctx.music_folder = Some(dir.path().join("Music"));
        let recordings = dir.path().join("Music").join("Recordings");
        std::fs::create_dir_all(&recordings).unwrap();
        let recording = recordings.join("Recording 1.wav");
        tuneox_audio::write_pcm(&recording, &set_with_gaps(), 24, false).unwrap();

        // Everything off by default: nothing happens.
        let out = run_json(&mut ctx, "process_recording", json!({ "path": recording })).unwrap();
        assert_eq!(out["files"], json!([]));

        run_json(
            &mut ctx,
            "set_settings",
            json!({ "settings": {
                "recordingAutoSplit": true,
                "recordingAutoNormalize": true,
                "recordingAutoImport": true,
            }}),
        )
        .unwrap();
        let out = run_json(&mut ctx, "process_recording", json!({ "path": recording })).unwrap();
        let files: Vec<String> = serde_json::from_value(out["files"].clone()).unwrap();
        assert_eq!(files.len(), 2, "{out}");
        assert!(files[0].ends_with("Recording 1 - 01.wav"), "{files:?}");
        let pieces: Vec<Audio> = files
            .iter()
            .map(|f| tuneox_audio::decode_file(Path::new(f)).unwrap())
            .collect();
        assert!((pieces[0].duration_secs() - 3.0).abs() < 0.05);
        // The 1 s gap is kept inside the second piece.
        assert!((pieces[1].duration_secs() - 5.0).abs() < 0.05);
        let target = 10f32.powf(-0.3 / 20.0);
        for p in &pieces {
            assert!((peak(p) - target).abs() < 0.001, "{}", peak(p));
        }
        assert_eq!(out["track_ids"].as_array().unwrap().len(), 2);
        assert!(recording.is_file(), "the recording is kept");

        // Inputs win over settings.
        let out = run_json(
            &mut ctx,
            "process_recording",
            json!({ "path": recording, "split": false, "import": false }),
        )
        .unwrap();
        let files = out["files"].as_array().unwrap();
        assert!(
            files[0]
                .as_str()
                .unwrap()
                .ends_with("Recording 1 (normalized).wav")
        );
        assert_eq!(out["track_ids"], json!([]));
    }

    #[test]
    fn any_file_splits_and_normalizes_on_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.aiff");
        tuneox_audio::write_pcm(&path, &set_with_gaps(), 16, true).unwrap();
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let out = run_json(
            &mut ctx,
            "split_audio_file",
            json!({ "path": path, "min_silence_secs": 0.5 }),
        )
        .unwrap();
        let files = out["files"].as_array().unwrap();
        assert_eq!(files.len(), 3, "the 1 s gap splits too: {out}");
        assert!(files[2].as_str().unwrap().ends_with("mix - 03.aiff"));
        let third = tuneox_audio::decode_file(Path::new(files[2].as_str().unwrap())).unwrap();
        assert!(
            (peak(&third) - 0.2).abs() < 0.001,
            "not normalized unless asked"
        );

        let out = run_json(
            &mut ctx,
            "normalize_audio_file",
            json!({ "path": path, "target_db": -6.0 }),
        )
        .unwrap();
        let file = out["files"][0].as_str().unwrap();
        let normalized = tuneox_audio::decode_file(Path::new(file)).unwrap();
        assert!((peak(&normalized) - 0.501).abs() < 0.002);
        assert!((normalized.duration_secs() - 11.0).abs() < 0.01);
    }
}
