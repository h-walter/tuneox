//! rekordbox's Convert File Format: re-encode tracks as WAV, AIFF, MP3 or
//! AAC and point them at the new file, keeping cues, grid and playlists.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_audio::Audio;
use tuneox_core::TrackId;

use crate::{Command, Context, Effect, Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AudioFormat {
    Wav,
    Aiff,
    Mp3,
    Aac,
}

impl AudioFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Aiff => "aiff",
            Self::Mp3 => "mp3",
            Self::Aac => "m4a",
        }
    }
}

/// Writes `audio` to `path` as `format`. `bits` is for WAV/AIFF (16 or 24),
/// `kbps` for MP3 (default 320) and AAC (default 256).
pub(crate) fn write_audio(
    path: &Path,
    audio: &Audio,
    format: AudioFormat,
    bits: u16,
    kbps: Option<u32>,
) -> Result<()> {
    let failed = |e: String| Error::InvalidInput(format!("{}: {e}", path.display()));
    match format {
        AudioFormat::Wav => tuneox_audio::write_pcm(path, audio, bits, false)?,
        AudioFormat::Aiff => tuneox_audio::write_pcm(path, audio, bits, true)?,
        AudioFormat::Mp3 => {
            tuneox_audio::write_mp3(path, audio, kbps.unwrap_or(320)).map_err(failed)?
        }
        AudioFormat::Aac => {
            tuneox_audio::write_aac(path, audio, kbps.unwrap_or(256)).map_err(failed)?
        }
    }
    Ok(())
}

/// `dir/stem.ext`, or `stem (2).ext` and so on: never an existing file.
pub(crate) fn free_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    (1..)
        .map(|n| match n {
            1 => dir.join(format!("{stem}.{ext}")),
            n => dir.join(format!("{stem} ({n}).{ext}")),
        })
        .find(|p| !p.exists())
        .expect("some name is free")
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Destination {
    /// The same folder as the original.
    #[default]
    Beside,
    /// TuneOx's Collection folder (~/Music/TuneOx/Collection).
    Collection,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConvertFilesInput {
    pub track_ids: Vec<TrackId>,
    pub format: AudioFormat,
    /// WAV/AIFF bit depth, 16 or 24. Default: 24 if the original is
    /// 24-bit or more, else 16.
    #[serde(default)]
    pub bit_depth: Option<u16>,
    /// MP3 (128–320, default 320, constant bitrate) or AAC (default 256) bitrate in kbps.
    #[serde(default)]
    pub kbps: Option<u32>,
    #[serde(default)]
    pub destination: Destination,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Converted {
    pub track_id: TrackId,
    /// The original, left where it was.
    pub from: String,
    /// The new file the track now plays.
    pub path: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ConvertFailure {
    pub track_id: TrackId,
    pub error: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ConvertFilesOutput {
    pub converted: Vec<Converted>,
    pub failed: Vec<ConvertFailure>,
}

pub struct ConvertFiles;

impl Command for ConvertFiles {
    const NAME: &'static str = "convert_files";
    const DESCRIPTION: &'static str = "rekordbox's Convert File Format: re-encodes tracks as WAV or AIFF (16/24-bit), MP3 (LAME, constant 320 kbps by default) or AAC (.m4a, 256 kbps by default; macOS only), at the original sample rate, with their tags and cover. The new file goes beside the original (or in ~/Music/TuneOx/Collection) under a name that never overwrites anything, and the track points at it, keeping its cues, beat grid, analysis, playlists and play count; encoder delay is compensated so cues stay in time. The original file is never changed or deleted. Undo points the tracks back at their originals.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ConvertFilesInput;
    type Output = ConvertFilesOutput;

    fn run(ctx: &mut Context, input: ConvertFilesInput) -> Result<ConvertFilesOutput> {
        if let Some(bits) = input.bit_depth.filter(|b| *b != 16 && *b != 24) {
            return Err(Error::InvalidInput(format!(
                "bit depth {bits}: use 16 or 24"
            )));
        }
        let mut out = ConvertFilesOutput {
            converted: vec![],
            failed: vec![],
        };
        let mut replaced = Vec::new();
        let total = input.track_ids.len() as u64;
        for (done, &id) in input.track_ids.iter().enumerate() {
            ctx.progress("Converting", done as u64, total);
            match convert_one(ctx, id, &input) {
                Ok((from, info)) => replaced.push((id, from, info)),
                Err(e) => out.failed.push(ConvertFailure {
                    track_id: id,
                    error: e.to_string(),
                }),
            }
        }
        ctx.progress("Converting", total, total);
        let import = ctx.library.import("files", "local")?;
        for (id, from, info) in replaced {
            import.replace_file(id, &info)?;
            out.converted.push(Converted {
                track_id: id,
                from,
                path: info.path,
            });
        }
        import.commit()?;
        Ok(out)
    }
}

fn convert_one(
    ctx: &Context,
    id: TrackId,
    input: &ConvertFilesInput,
) -> Result<(String, tuneox_core::TrackInfo)> {
    let track = ctx
        .library
        .track(id)?
        .ok_or_else(|| Error::NotFound(format!("track {id}")))?;
    let source = PathBuf::from(&track.info.path);
    let audio = tuneox_audio::decode_file(&source)
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", source.display())))?;
    let dir = match (input.destination, &ctx.music_folder) {
        (Destination::Collection, Some(music)) => music.join("Collection"),
        _ => source.parent().unwrap_or(Path::new(".")).to_path_buf(),
    };
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let dest = free_path(&dir, &stem, input.format.extension());
    let bits = input
        .bit_depth
        .unwrap_or(if track.info.bit_depth.unwrap_or(16) >= 24 {
            24
        } else {
            16
        });
    write_audio(&dest, &audio, input.format, bits, input.kbps)?;
    let tagged = crate::file_tags::copy_tags(&source, &dest);
    let info = tuneox_audio::read_tags(&dest);
    let (Ok(()), Some(mut info)) = (tagged, info) else {
        let _ = std::fs::remove_file(&dest);
        return Err(Error::InvalidInput(format!(
            "{}: the converted file couldn't be tagged or read back",
            dest.display()
        )));
    };
    info.path = dest.to_string_lossy().into_owned();
    Ok((track.info.path, info))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;

    use base64::Engine as _;
    use serde_json::{Value, json};
    use tuneox_audio::Audio;
    use tuneox_library::Library;

    use crate::file_tags::{Field, Values};
    use crate::{Context, run_json};

    /// `secs` of a 440 Hz sine at `amp`, 44.1 kHz stereo.
    pub(crate) fn sine(secs: f64, amp: f32) -> Audio {
        let rate = 44_100;
        let samples = (0..(secs * rate as f64) as usize)
            .flat_map(|i| {
                let x = amp * (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin();
                [x, x]
            })
            .collect();
        Audio {
            sample_rate: rate,
            samples,
        }
    }

    fn run(ctx: &mut Context, name: &str, input: Value) -> Value {
        run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn peak(audio: &Audio) -> f32 {
        audio.samples.iter().fold(0f32, |m, x| m.max(x.abs()))
    }

    #[test]
    fn converted_tracks_keep_tags_cover_cues_and_playlists() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("song.wav");
        tuneox_audio::write_pcm(&original, &sine(3.0, 0.5), 24, false).unwrap();
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(300, 300, image::Rgb([200, 30, 30]))
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let cover = format!(
            "data:image/jpeg;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&jpeg)
        );
        let tags: Values = [
            (Field::Title, Some("Song".to_string())),
            (Field::Artist, Some("Someone".to_string())),
            (Field::Artwork, Some(cover)),
        ]
        .into();
        crate::file_tags::write(&original, &tags).unwrap();

        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let id = run(&mut ctx, "add_files", json!({ "paths": [original] }))["added"][0]
            .as_i64()
            .unwrap();
        let cue = tuneox_core::Cue {
            hot_cue: Some(0),
            start_us: 1_000_000,
            end_us: None,
            color: None,
            comment: Some("drop".into()),
            active_loop: false,
        };
        ctx.library.add_cue(id, &cue).unwrap();
        let list = run(&mut ctx, "create_playlist", json!({ "name": "Set" }))["id"].clone();
        run(
            &mut ctx,
            "add_to_playlist",
            json!({ "id": list, "track_ids": [id] }),
        );

        let before = run(&mut ctx, "get_track", json!({ "id": id }))["track"].clone();
        let mut formats = vec![("wav", "wav"), ("aiff", "aiff"), ("mp3", "mp3")];
        if cfg!(target_os = "macos") {
            formats.push(("aac", "m4a"));
        }
        for (format, ext) in formats {
            let out = run(
                &mut ctx,
                "convert_files",
                json!({ "track_ids": [id], "format": format }),
            );
            assert!(out["failed"].as_array().unwrap().is_empty(), "{out}");
            let path = out["converted"][0]["path"].as_str().unwrap().to_string();
            assert!(path.ends_with(&format!(".{ext}")), "{path}");
            assert_ne!(Path::new(&path), original, "never in place");
            assert!(original.is_file(), "the original is kept");

            let t = run(&mut ctx, "get_track", json!({ "id": id }))["track"].clone();
            assert_eq!(t["path"], path, "the track plays the new file");
            assert_eq!(t["title"], before["title"], "library tags stay");
            let back = tuneox_audio::decode_file(Path::new(&path)).unwrap();
            assert_eq!(back.sample_rate, 44_100, "{format}");
            assert!((back.duration_secs() - 3.0).abs() < 0.1, "{format}");
            assert!(
                (peak(&back) - 0.5).abs() < 0.03,
                "{format}: {}",
                peak(&back)
            );
            let file = crate::file_tags::read(
                Path::new(&path),
                &[Field::Title, Field::Artist, Field::Artwork],
            )
            .unwrap();
            assert_eq!(file[&Field::Title].as_deref(), Some("Song"), "{format}");
            assert_eq!(file[&Field::Artist].as_deref(), Some("Someone"), "{format}");
            assert!(file[&Field::Artwork].is_some(), "{format}: cover kept");
            assert_eq!(ctx.library.cues(id).unwrap(), vec![cue.clone()]);
            assert_eq!(
                ctx.library.playlist_tracks(list.as_i64().unwrap()).unwrap(),
                vec![id]
            );
        }
        // From "song (2).m4a" to WAV: "song (2).wav" is taken by the first conversion.
        let again = run(
            &mut ctx,
            "convert_files",
            json!({ "track_ids": [id], "format": "wav", "bit_depth": 16 }),
        );
        assert!(
            again["converted"][0]["path"]
                .as_str()
                .unwrap()
                .ends_with("song (2) (2).wav"),
            "{again}"
        );
    }
}
