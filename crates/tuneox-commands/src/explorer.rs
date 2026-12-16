//! The Explorer (rekordbox's Explorer node): browse folders on this computer
//! and its mounted volumes, and preview audio files without adding them to
//! the collection. Adding is `add_files`.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_audio::{PreviewRequest, PreviewState, Source};
use tuneox_core::{FileType, TrackId};

use crate::{Command, Context, Effect, Error, Result};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListDirectoryInput {
    /// A folder; omit for the starting places (Music, home, mounted volumes).
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Folder {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct AudioFile {
    pub path: String,
    /// The file name.
    pub name: String,
    /// From the file's tags (read_tags falls back to the file name).
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub bpm: Option<f64>,
    /// Classic notation, if tagged.
    pub key: Option<String>,
    pub duration_secs: Option<f64>,
    pub file_type: Option<FileType>,
    /// The collection track using this file, or added from it before.
    pub track_id: Option<TrackId>,
    /// False if it can't be read as audio (damaged, or an unsupported codec).
    pub readable: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ListDirectoryOutput {
    /// The folder listed; null for the starting places.
    pub path: Option<String>,
    /// Its parent folder, if any.
    pub parent: Option<String>,
    /// Sub-folders (or the starting places), by name.
    pub folders: Vec<Folder>,
    /// Audio files TuneOx can play, by name.
    pub files: Vec<AudioFile>,
}

pub struct ListDirectory;

impl Command for ListDirectory {
    const NAME: &'static str = "list_directory";
    const DESCRIPTION: &'static str = "The Explorer: lists a folder's sub-folders and the audio files in it TuneOx can play (MP3, M4A/AAC, FLAC, WAV, AIFF) with their basic tags and, if already in the collection, their track_id. Hidden files are skipped. Without a path, lists the places to start from: the Music folder, the home folder and mounted volumes. preview_file plays a file without adding it; add_files adds it.";
    const EFFECT: Effect = Effect::Read;
    type Input = ListDirectoryInput;
    type Output = ListDirectoryOutput;

    fn run(ctx: &mut Context, input: ListDirectoryInput) -> Result<ListDirectoryOutput> {
        let Some(path) = input.path else {
            return Ok(ListDirectoryOutput {
                path: None,
                parent: None,
                folders: places(),
                files: vec![],
            });
        };
        let dir = PathBuf::from(&path);
        let entries = std::fs::read_dir(&dir)
            .map_err(|e| Error::InvalidInput(format!("{}: {e}", dir.display())))?;
        let mut folders = Vec::new();
        let mut files = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            // Follows links, so a linked folder browses like a folder.
            if path.is_dir() {
                folders.push(Folder {
                    name,
                    path: path.display().to_string(),
                });
            } else if let Some(file_type) = FileType::from_extension(&name) {
                files.push(audio_file(ctx, &path, name, file_type)?);
            }
        }
        folders.sort_by_key(|f| f.name.to_lowercase());
        files.sort_by_key(|f| f.name.to_lowercase());
        Ok(ListDirectoryOutput {
            parent: dir.parent().map(|p| p.display().to_string()),
            path: Some(path),
            folders,
            files,
        })
    }
}

fn audio_file(ctx: &Context, path: &Path, name: String, file_type: FileType) -> Result<AudioFile> {
    let text = path.display().to_string();
    let tags = tuneox_audio::read_tags(path);
    let readable = tags.is_some();
    let tags = tags.unwrap_or_default();
    Ok(AudioFile {
        // As add_files sees it: a copy since deleted is added again.
        track_id: ctx
            .library
            .track_from_file(&text)?
            .filter(|(_, at)| *at == text || Path::new(at).is_file())
            .map(|(id, _)| id),
        readable,
        title: if tags.title.is_empty() {
            name.clone()
        } else {
            tags.title
        },
        artist: tags.artist,
        album: tags.album,
        genre: tags.genre,
        bpm: tags.bpm,
        key: tags.key.map(|k| k.to_string()),
        duration_secs: tags.duration_secs,
        file_type: Some(file_type),
        path: text,
        name,
    })
}

/// Music, home, and each mounted volume.
fn places() -> Vec<Folder> {
    let mut out = Vec::new();
    let mut push = |name: String, path: PathBuf| {
        if path.is_dir() {
            out.push(Folder {
                name,
                path: path.display().to_string(),
            });
        }
    };
    if let Some(music) = dirs::audio_dir() {
        push("Music".into(), music);
    }
    if let Some(home) = dirs::home_dir() {
        push("Home".into(), home);
    }
    let volumes = if cfg!(target_os = "macos") {
        Some(PathBuf::from("/Volumes"))
    } else if cfg!(target_os = "linux") {
        std::env::var_os("USER").map(|u| Path::new("/media").join(u))
    } else {
        None
    };
    let mut mounted: Vec<_> = volumes
        .and_then(|v| std::fs::read_dir(v).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    mounted.sort();
    for (name, path) in mounted {
        push(name, path);
    }
    if cfg!(windows) {
        for letter in b'C'..=b'Z' {
            push(
                format!("{}:", letter as char),
                PathBuf::from(format!("{}:\\", letter as char)),
            );
        }
    }
    out
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewFileInput {
    /// An audio file anywhere on this computer.
    pub path: String,
    /// Where to start, in microseconds (default 0).
    #[serde(default)]
    pub position_us: Option<i64>,
}

pub struct PreviewFile;

impl Command for PreviewFile {
    const NAME: &'static str = "preview_file";
    const DESCRIPTION: &'static str = "Plays an audio file in the browser's preview player without adding it to the collection (the Explorer's preview), pausing any playing deck. preview_stop stops it.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = PreviewFileInput;
    type Output = PreviewState;

    fn run(ctx: &mut Context, input: PreviewFileInput) -> Result<PreviewState> {
        let path = PathBuf::from(&input.path);
        if !path.is_file() || FileType::from_extension(&input.path).is_none() {
            return Err(Error::InvalidInput(format!(
                "not an audio file TuneOx plays: {}",
                input.path
            )));
        }
        let request = PreviewRequest {
            track_id: None,
            source: Source::File(path),
            position_us: input.position_us.unwrap_or(0).max(0),
            duration_secs: None,
            auto_gain_db: None,
        };
        Ok(ctx.engine()?.preview_play(request)?)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tuneox_audio::Engine;
    use tuneox_library::Library;

    use crate::{Context, run_json};

    #[test]
    fn explorer_lists_folders_and_audio_and_previews_without_adding() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("Sets")).unwrap();
        std::fs::create_dir(dir.path().join(".hidden")).unwrap();
        crate::add_files::tests::write_wav(&dir.path().join("b.wav"));
        std::fs::write(dir.path().join("broken.mp3"), "not audio").unwrap();
        crate::add_files::tests::write_wav(&dir.path().join(".a.wav"));
        std::fs::write(dir.path().join("notes.txt"), "x").unwrap();
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None)
            .with_engine(Engine::offline(48_000));
        // Added files are copied here, so the original's path isn't a track's.
        let music = tempfile::tempdir().unwrap();
        ctx.music_folder = Some(music.path().into());

        let root = dir.path().display().to_string();
        let out = run_json(&mut ctx, "list_directory", json!({ "path": root })).unwrap();
        assert_eq!(out["folders"].as_array().unwrap().len(), 1);
        assert_eq!(out["folders"][0]["name"], "Sets");
        let files = out["files"].as_array().unwrap();
        assert_eq!(files.len(), 2, "hidden and non-audio files skipped");
        assert_eq!(
            (&files[0]["readable"], &files[1]["readable"]),
            (&json!(true), &json!(false))
        );
        assert_eq!(files[0]["title"], "b", "untagged: the file name");
        assert!(files[0]["track_id"].is_null());
        assert_eq!(
            out["parent"],
            dir.path().parent().unwrap().display().to_string()
        );

        let wav = files[0]["path"].as_str().unwrap().to_string();
        let state = run_json(&mut ctx, "preview_file", json!({ "path": wav })).unwrap();
        assert!(state["track_id"].is_null());
        assert_eq!(
            run_json(&mut ctx, "library_summary", json!({})).unwrap()["tracks"],
            0,
            "previewing doesn't add it"
        );
        assert!(
            run_json(
                &mut ctx,
                "preview_file",
                json!({ "path": format!("{root}/notes.txt") })
            )
            .is_err()
        );

        // Added, it shows its track.
        run_json(&mut ctx, "add_files", json!({ "paths": [wav] })).unwrap();
        let out = run_json(&mut ctx, "list_directory", json!({ "path": root })).unwrap();
        assert!(out["files"][0]["track_id"].is_i64());

        // The starting places are folders that exist.
        let places = run_json(&mut ctx, "list_directory", json!({})).unwrap();
        for p in places["folders"].as_array().unwrap() {
            assert!(std::path::Path::new(p["path"].as_str().unwrap()).is_dir());
        }
        assert!(
            run_json(
                &mut ctx,
                "list_directory",
                json!({ "path": "/no/such/dir" })
            )
            .is_err()
        );
    }
}
