//! Adding audio files to the library without rekordbox: files and folders
//! dropped on the app or picked, with their tags as the track info.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{FileType, TrackId};

use crate::{Command, Context, Effect, Error, Progress, Result};

/// Files TuneOx doesn't add are listed up to this many; the rest are counted.
const MAX_LISTED_FAILURES: usize = 50;

#[derive(Debug, Default, Serialize, JsonSchema)]
pub struct AddFilesOutput {
    /// New tracks, in the order found.
    pub added: Vec<TrackId>,
    /// Every readable audio file's track, new or already in the library, in
    /// the order found (to add them all to a playlist).
    pub track_ids: Vec<TrackId>,
    /// Files whose path is already in the library; they're left as they are.
    pub already_in_library: u64,
    /// Audio files that couldn't be read, with why (first 50).
    pub failed: Vec<AddFailure>,
    pub failed_count: u64,
    /// Files skipped because they aren't a supported audio type.
    pub not_audio: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct AddFailure {
    pub path: String,
    pub error: String,
}

pub struct AddFiles;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddFilesInput {
    /// Audio files and folders (searched with their subfolders), as absolute paths.
    pub paths: Vec<String>,
}

impl Command for AddFiles {
    const NAME: &'static str = "add_files";
    const DESCRIPTION: &'static str = "Adds audio files to the collection, reading title, artist, album, genre, key, BPM and so on from their tags. Each file is copied into ~/Music/TuneOx/Collection (a clashing name gets \" (2)\" and so on) and the track points at the copy, so the original can be moved or deleted; files already under ~/Music/TuneOx are used where they are. Folders are searched with their subfolders. Files already in the library, or added and copied before, are left as they are.";
    const EFFECT: Effect = Effect::Edit;
    type Input = AddFilesInput;
    type Output = AddFilesOutput;

    fn run(ctx: &mut Context, input: AddFilesInput) -> Result<AddFilesOutput> {
        add(ctx, input.paths.iter().map(PathBuf::from).collect())
    }
}

pub struct AddFolder;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddFolderInput {
    /// A folder; its subfolders are searched too.
    pub path: String,
}

impl Command for AddFolder {
    const NAME: &'static str = "add_folder";
    const DESCRIPTION: &'static str =
        "Adds every audio file in a folder and its subfolders to the collection (see add_files).";
    const EFFECT: Effect = Effect::Edit;
    type Input = AddFolderInput;
    type Output = AddFilesOutput;

    fn run(ctx: &mut Context, input: AddFolderInput) -> Result<AddFilesOutput> {
        add(ctx, vec![PathBuf::from(input.path)])
    }
}

/// The settings.json key holding the watch folders.
const WATCH: &str = "watchFolders";

fn watch_folders(ctx: &Context) -> Result<Vec<String>> {
    Ok(crate::app_settings::read(ctx)?
        .get(WATCH)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default())
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetWatchFoldersInput {
    /// Folders to watch (absolute paths); empty stops watching.
    pub folders: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct WatchFoldersOutput {
    pub folders: Vec<String>,
}

pub struct SetWatchFolders;

impl Command for SetWatchFolders {
    const NAME: &'static str = "set_watch_folders";
    const DESCRIPTION: &'static str = "Sets the folders TuneOx watches (rekordbox's Auto Import): new audio files in them and their subfolders are added to the collection by scan_watch_folders, which the app runs at launch and every 30 seconds. Kept in settings.json.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetWatchFoldersInput;
    type Output = WatchFoldersOutput;

    fn run(ctx: &mut Context, input: SetWatchFoldersInput) -> Result<WatchFoldersOutput> {
        let mut folders = Vec::new();
        for f in input.folders {
            if !Path::new(&f).is_dir() {
                return Err(Error::NotFound(format!("folder {f}")));
            }
            if !folders.contains(&f) {
                folders.push(f);
            }
        }
        let mut change = serde_json::Map::new();
        change.insert(WATCH.into(), serde_json::json!(folders));
        crate::app_settings::write(ctx, change)?;
        Ok(WatchFoldersOutput { folders })
    }
}

pub struct ScanWatchFolders;

impl Command for ScanWatchFolders {
    const NAME: &'static str = "scan_watch_folders";
    const DESCRIPTION: &'static str = "Adds new audio files from the watch folders (set_watch_folders) to the collection, as add_files does; files added before are left alone. Folders that aren't there (an unplugged drive) are skipped.";
    const EFFECT: Effect = Effect::Edit;
    type Input = crate::NoInput;
    type Output = AddFilesOutput;

    fn run(ctx: &mut Context, _: crate::NoInput) -> Result<AddFilesOutput> {
        let folders: Vec<PathBuf> = watch_folders(ctx)?
            .into_iter()
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .collect();
        if folders.is_empty() {
            return Ok(AddFilesOutput::default());
        }
        add(ctx, folders)
    }
}

pub(crate) fn add(ctx: &mut Context, paths: Vec<PathBuf>) -> Result<AddFilesOutput> {
    let mut out = AddFilesOutput::default();
    let mut files = Vec::new();
    for path in paths {
        collect(&path, &mut files, &mut out.not_audio);
    }
    let total = files.len() as u64;

    let Context {
        library,
        progress,
        music_folder,
        ..
    } = ctx;
    let copies = music_folder.as_ref().map(|m| m.join("Collection"));
    let import = library.import("files", "local")?;
    let today = import.today()?;
    for (i, file) in files.iter().enumerate() {
        progress(&Progress {
            stage: "adding files",
            done: i as u64,
            total,
        });
        let text = file.to_string_lossy();
        // A file added before (where it is, or copied into the TuneOx folder
        // while the copy is still there) is left as it is. This also brings a
        // track that was only on a USB stick, or was removed to the trash,
        // back into the collection.
        let existing = match import.track_at(&text)? {
            Some(id) => Some(id),
            None => import
                .track_for_source(&text)?
                .filter(|(_, path)| Path::new(path).is_file())
                .map(|(id, _)| id),
        };
        if let Some(existing) = existing {
            import.link_source(&text, existing)?;
            import.untrash(existing)?;
            out.already_in_library += 1;
            out.track_ids.push(existing);
            continue;
        }
        let failed = |out: &mut AddFilesOutput, error: String| {
            out.failed_count += 1;
            if out.failed.len() < MAX_LISTED_FAILURES {
                out.failed.push(AddFailure {
                    path: text.to_string(),
                    error,
                });
            }
        };
        let Some(mut info) = tuneox_audio::read_tags(file) else {
            failed(
                &mut out,
                "not readable as audio (damaged, or an unsupported codec)".into(),
            );
            continue;
        };
        // Files already in the TuneOx folder (copied before, or from a USB
        // stick) are used where they are.
        let inside = music_folder.as_ref().is_some_and(|m| file.starts_with(m));
        if let Some(dir) = copies.as_ref().filter(|_| !inside) {
            match copy_into(file, dir) {
                Ok(copy) => info.path = copy.to_string_lossy().into_owned(),
                Err(e) => {
                    failed(
                        &mut out,
                        format!("couldn't copy it into {}: {e}", dir.display()),
                    );
                    continue;
                }
            }
        }
        info.date_added = Some(today.clone());
        let id = import.upsert_track(&text, &info, None)?.id;
        if !inside && copies.is_some() {
            // Also when re-copying for a track moved into the folder before,
            // whose path re-imports otherwise keep.
            import.set_path(id, &info.path)?;
        }
        out.added.push(id);
        out.track_ids.push(id);
    }
    import.commit()?;
    Ok(out)
}

pub struct ConsolidateTracks;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConsolidateTracksInput {
    /// Tracks to copy; default every track in the collection.
    #[serde(default)]
    pub ids: Option<Vec<TrackId>>,
}

#[derive(Debug, Default, Serialize, JsonSchema)]
pub struct ConsolidateTracksOutput {
    /// Tracks now pointing at a new copy in the TuneOx folder.
    pub copied: Vec<TrackId>,
    /// Tracks whose file was already in the TuneOx folder.
    pub already_inside: u64,
    /// Tracks that couldn't be copied (missing file, disk full…), with why (first 50).
    pub failed: Vec<AddFailure>,
    pub failed_count: u64,
}

impl Command for ConsolidateTracks {
    const NAME: &'static str = "consolidate_tracks";
    const DESCRIPTION: &'static str = "Copies tracks whose files live outside the TuneOx folder (rekordbox imports, music added before TuneOx copied it) into ~/Music/TuneOx/Collection and points them at the copy, so moving or deleting the originals loses nothing. The originals are left where they are. A rekordbox re-import keeps the new path. Without ids, every track in the collection.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ConsolidateTracksInput;
    type Output = ConsolidateTracksOutput;

    fn run(ctx: &mut Context, input: ConsolidateTracksInput) -> Result<ConsolidateTracksOutput> {
        let music = ctx
            .music_folder
            .clone()
            .ok_or_else(|| Error::InvalidInput("this library has no TuneOx music folder".into()))?;
        let dir = music.join("Collection");
        let tracks = match input.ids {
            Some(ids) => ids
                .into_iter()
                .map(|id| {
                    ctx.library
                        .track(id)?
                        .ok_or_else(|| Error::NotFound(format!("track {id}")))
                })
                .collect::<Result<Vec<_>>>()?,
            None => ctx.library.tracks(0, u32::MAX)?,
        };
        let mut out = ConsolidateTracksOutput::default();
        let mut moves = Vec::new();
        let total = tracks.len() as u64;
        for (i, t) in tracks.into_iter().enumerate() {
            ctx.progress("copying tracks", i as u64, total);
            let file = PathBuf::from(&t.info.path);
            if file.starts_with(&music) {
                out.already_inside += 1;
                continue;
            }
            let copied = if file.is_file() {
                copy_into(&file, &dir).map_err(|e| e.to_string())
            } else {
                Err(
                    "the file isn't there (moved, deleted, or on a drive that isn't plugged in)"
                        .into(),
                )
            };
            match copied {
                Ok(copy) => moves.push((t.id, t.info.path, copy)),
                Err(error) => {
                    out.failed_count += 1;
                    if out.failed.len() < MAX_LISTED_FAILURES {
                        out.failed.push(AddFailure {
                            path: t.info.path,
                            error,
                        });
                    }
                }
            }
        }
        let import = ctx.library.import("files", "local")?;
        for (id, original, copy) in moves {
            import.set_path(id, &copy.to_string_lossy())?;
            // Adding the original file later finds this track instead of
            // copying it again.
            import.link_source(&original, id)?;
            out.copied.push(id);
        }
        import.commit()?;
        Ok(out)
    }
}

/// Copies every collection track whose file lives outside the TuneOx folder
/// into it, as consolidate_tracks does. Importers call it so the collection
/// never depends on files somewhere else. Returns (copied, couldn't copy).
pub(crate) fn copy_outside_tracks_in(ctx: &mut Context) -> Result<(u64, u64)> {
    if ctx.music_folder.is_none() {
        return Ok((0, 0));
    }
    let out = ConsolidateTracks::run(ctx, ConsolidateTracksInput { ids: None })?;
    Ok((out.copied.len() as u64, out.failed_count))
}

pub struct ReplaceTrackFile;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplaceTrackFileInput {
    pub track_id: TrackId,
    /// The new audio file, as an absolute path.
    pub path: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ReplaceTrackFileOutput {
    /// Where the track's audio now is.
    pub path: String,
}

impl Command for ReplaceTrackFile {
    const NAME: &'static str = "replace_track_file";
    const DESCRIPTION: &'static str = "Swaps a track's audio for another file of the same song (a better download), keeping its title, artist and other tags, cues, beat grid, playlists and play count. The new file is copied into ~/Music/TuneOx/Collection and the track points at the copy; the old file is left where it is (a USB stick is never written). The file type, sample rate, bitrate, size and length come from the new file, and its sound quality is checked again. Cues stay at the same times, so a copy that starts earlier or later than the old one needs them moved.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ReplaceTrackFileInput;
    type Output = ReplaceTrackFileOutput;

    fn run(ctx: &mut Context, input: ReplaceTrackFileInput) -> Result<ReplaceTrackFileOutput> {
        ctx.library
            .track(input.track_id)?
            .ok_or_else(|| Error::NotFound(format!("track {}", input.track_id)))?;
        let file = PathBuf::from(&input.path);
        let mut info = tuneox_audio::read_tags(&file).ok_or_else(|| {
            Error::InvalidInput(format!(
                "{} isn't readable as audio (damaged, or an unsupported codec)",
                input.path
            ))
        })?;
        if let Some(music) = &ctx.music_folder {
            let copy = copy_into(&file, &music.join("Collection"))?;
            info.path = copy.to_string_lossy().into_owned();
        }
        let import = ctx.library.import("files", "local")?;
        import.replace_file(input.track_id, &info)?;
        import.commit()?;
        Ok(ReplaceTrackFileOutput { path: info.path })
    }
}

/// Copies `file` into `dir` under its own name, or `name (2).ext` and so on
/// if that's taken: never over another file. The copy is written to a hidden
/// temporary file first and renamed, so a failed copy leaves nothing behind.
pub(crate) fn copy_into(file: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let ext = file
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let dest = (1..)
        .map(|n| match n {
            1 => dir.join(format!("{stem}{ext}")),
            n => dir.join(format!("{stem} ({n}){ext}")),
        })
        .find(|p| !p.exists())
        .expect("some name is free");
    copy_atomic(file, &dest)?;
    Ok(dest)
}

/// Copies `from` to `to` through a hidden temporary file beside it.
pub(crate) fn copy_atomic(from: &Path, to: &Path) -> std::io::Result<()> {
    let dir = to.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let part = dir.join(format!(".{name}.part"));
    let copied = std::fs::copy(from, &part).and_then(|_| std::fs::rename(&part, to));
    if copied.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    copied
}

/// Audio files at `path` (a file, or a folder searched recursively), in name
/// order. Hidden files inside folders (macOS `._` resource forks, `.DS_Store`
/// and the like) are skipped.
pub(crate) fn collect(path: &Path, files: &mut Vec<PathBuf>, not_audio: &mut u64) {
    if path.is_dir() {
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        let mut entries: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| e.path())
            .collect();
        entries.sort();
        for entry in entries {
            collect(&entry, files, not_audio);
        }
    } else if FileType::from_extension(&path.to_string_lossy()).is_some() {
        files.push(path.to_path_buf());
    } else {
        *not_audio += 1;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;

    use serde_json::{Value, json};
    use tuneox_library::Library;

    use crate::{Context, run_json};

    /// One second of 16-bit mono silence. No tags.
    pub(crate) fn write_wav(path: &Path) {
        let rate = 44_100u32;
        let data = vec![0u8; rate as usize * 2];
        let mut body = b"WAVE".to_vec();
        body.extend(b"fmt ");
        body.extend(16u32.to_le_bytes());
        body.extend(1u16.to_le_bytes()); // PCM
        body.extend(1u16.to_le_bytes()); // mono
        body.extend(rate.to_le_bytes());
        body.extend((rate * 2).to_le_bytes());
        body.extend(2u16.to_le_bytes());
        body.extend(16u16.to_le_bytes());
        body.extend(b"data");
        body.extend((data.len() as u32).to_le_bytes());
        body.extend(data);
        let mut file = b"RIFF".to_vec();
        file.extend((body.len() as u32).to_le_bytes());
        file.extend(body);
        std::fs::write(path, file).unwrap();
    }

    /// An ID3v2.3 title and artist, then a few silent MPEG-1 Layer III frames.
    pub(crate) fn write_tagged_mp3(path: &Path, title: &str, artist: &str) {
        write_mp3(path, &[(b"TIT2", title), (b"TPE1", artist)]);
    }

    fn write_mp3(path: &Path, tags: &[(&[u8; 4], &str)]) {
        let mut frames = Vec::new();
        for (id, text) in tags {
            frames.extend_from_slice(*id);
            frames.extend((text.len() as u32 + 1).to_be_bytes());
            frames.extend([0, 0, 0]); // flags, then ISO-8859-1
            frames.extend(text.as_bytes());
        }
        let size = frames.len() as u32;
        let mut file = b"ID3\x03\x00\x00".to_vec();
        file.extend([size >> 21, size >> 14, size >> 7, size].map(|b| (b & 0x7f) as u8));
        file.extend(frames);
        for _ in 0..40 {
            // 128 kbps, 44.1 kHz, joint stereo: 417-byte frames.
            file.extend([0xff, 0xfb, 0x90, 0x64]);
            file.extend(vec![0u8; 413]);
        }
        std::fs::write(path, file).unwrap();
    }

    fn run(ctx: &mut Context, name: &str, input: Value) -> Value {
        run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    #[test]
    fn a_year_is_read_from_a_full_date() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp3");
        write_mp3(&path, &[(b"TDRC", "1987-05-01")]);
        assert_eq!(tuneox_audio::read_tags(&path).unwrap().year, Some(1987));
    }

    #[test]
    fn a_wav_s_info_tags_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spotiget.com_Someone_Song.wav");
        write_wav(&path);
        // As ffmpeg writes them: a LIST INFO chunk of NUL-terminated strings.
        let mut info = b"INFO".to_vec();
        for (id, text) in [(b"IART", "Someone"), (b"INAM", "A Song"), (b"ICRD", "2016")] {
            let mut text = format!("{text}\0").into_bytes();
            info.extend(id);
            info.extend((text.len() as u32).to_le_bytes());
            text.resize(text.len().next_multiple_of(2), 0);
            info.extend(text);
        }
        let mut wav = std::fs::read(&path).unwrap();
        let mut list = b"LIST".to_vec();
        list.extend((info.len() as u32).to_le_bytes());
        list.extend(info);
        wav.splice(36..36, list); // Between "fmt " and "data".
        let size = (wav.len() as u32 - 8).to_le_bytes();
        wav[4..8].copy_from_slice(&size);
        std::fs::write(&path, wav).unwrap();

        let tags = tuneox_audio::read_tags(&path).unwrap();
        assert_eq!(tags.title, "A Song");
        assert_eq!(tags.artist.as_deref(), Some("Someone"));
        assert_eq!(tags.year, Some(2016));
        // Reload Tag reads them too.
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        run(&mut ctx, "add_files", json!({ "paths": [path] }));
        let edit = tuneox_library::TrackEdit {
            title: Some("Wrong".into()),
            artist: Some(None),
            year: Some(None),
            ..Default::default()
        };
        ctx.library.update_tracks(&[1], &edit).unwrap();
        run(&mut ctx, "reload_tags", json!({ "ids": [1] }));
        let info = ctx.library.track(1).unwrap().unwrap().info;
        assert_eq!(info.title, "A Song");
        assert_eq!(
            (info.artist.as_deref(), info.year),
            (Some("Someone"), Some(2016))
        );
        assert!((tags.duration_secs.unwrap() - 1.0).abs() < 0.01);
    }

    #[test]
    fn folders_are_added_with_their_tags_once() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("Techno");
        std::fs::create_dir(&sub).unwrap();
        write_tagged_mp3(&dir.path().join("one.mp3"), "First", "Someone");
        write_wav(&sub.join("two.wav"));
        std::fs::write(sub.join("cover.jpg"), b"not audio").unwrap();
        std::fs::write(sub.join("._two.wav"), b"macOS resource fork").unwrap();
        std::fs::write(sub.join("broken.mp3"), b"not really an mp3").unwrap();

        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let folder = dir.path().display().to_string();
        let out = run(&mut ctx, "add_folder", json!({ "path": folder }));
        assert_eq!(out["added"].as_array().unwrap().len(), 2, "{out}");
        assert_eq!(out["not_audio"], 1, "cover.jpg; the hidden file is skipped");
        assert_eq!(out["failed_count"], 1, "broken.mp3");

        let track = |ctx: &mut Context, i: usize| {
            let id = out["added"][i].as_i64().unwrap();
            run(ctx, "get_track", json!({ "id": id }))["track"].clone()
        };
        // Name order: "Techno/" sorts before "one.mp3".
        let wav = track(&mut ctx, 0);
        assert_eq!(wav["title"], "two", "falls back to the file name: {wav}");
        assert!((wav["duration_secs"].as_f64().unwrap() - 1.0).abs() < 0.01);
        assert_eq!(wav["sample_rate"], 44_100);
        assert!(wav["date_added"].is_string());
        let mp3 = track(&mut ctx, 1);
        assert_eq!(mp3["title"], "First", "{mp3}");
        assert_eq!(mp3["artist"], "Someone");

        let again = run(&mut ctx, "add_files", json!({ "paths": [folder] }));
        assert_eq!(again["added"].as_array().unwrap().len(), 0);
        assert_eq!(again["already_in_library"], 2);
        assert_eq!(again["track_ids"].as_array().unwrap().len(), 2);
        assert_eq!(
            run(&mut ctx, "library_summary", json!({}))["tracks"],
            2,
            "no duplicates"
        );
    }

    #[test]
    fn added_files_are_copied_into_the_tuneox_folder() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("TuneOx");
        let copies = music.join("Collection");
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        write_wav(&a.join("song.wav"));
        write_wav(&b.join("song.wav"));
        std::fs::write(a.join("broken.mp3"), b"not really an mp3").unwrap();
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        ctx.music_folder = Some(music.clone());
        let path_of = |ctx: &mut Context, id: &Value| {
            run(ctx, "get_track", json!({ "id": id }))["track"]["path"]
                .as_str()
                .unwrap()
                .to_owned()
        };

        // Two files with one name: the second gets a new name, nothing is
        // overwritten, and the unreadable file isn't copied.
        let out = run(&mut ctx, "add_files", json!({ "paths": [a, b] }));
        assert_eq!(out["added"].as_array().unwrap().len(), 2, "{out}");
        assert_eq!(out["failed_count"], 1);
        let first = path_of(&mut ctx, &out["added"][0]);
        assert_eq!(first, copies.join("song.wav").display().to_string());
        let second = path_of(&mut ctx, &out["added"][1]);
        assert_eq!(second, copies.join("song (2).wav").display().to_string());
        let mut names: Vec<_> = std::fs::read_dir(&copies)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["song (2).wav", "song.wav"],
            "no temporary files left"
        );

        // The original can go: the track still plays from the copy.
        std::fs::remove_file(a.join("song.wav")).unwrap();
        assert!(Path::new(&first).is_file());

        // The same file again isn't copied twice; if its copy is gone, it is.
        let again = run(
            &mut ctx,
            "add_files",
            json!({ "paths": [b.join("song.wav")] }),
        );
        assert_eq!(again["already_in_library"], 1, "{again}");
        std::fs::remove_file(&second).unwrap();
        let again = run(
            &mut ctx,
            "add_files",
            json!({ "paths": [b.join("song.wav")] }),
        );
        assert_eq!(again["added"][0], out["added"][1], "same track");
        assert!(Path::new(&path_of(&mut ctx, &again["added"][0])).is_file());

        // Files already in the TuneOx folder are used where they are.
        let stick = music.join("Imported from STICK");
        std::fs::create_dir_all(&stick).unwrap();
        write_wav(&stick.join("kept.wav"));
        let kept = run(
            &mut ctx,
            "add_files",
            json!({ "paths": [stick.join("kept.wav")] }),
        );
        assert_eq!(
            path_of(&mut ctx, &kept["added"][0]),
            stick.join("kept.wav").display().to_string()
        );
        assert_eq!(run(&mut ctx, "library_summary", json!({}))["tracks"], 3);
    }

    #[test]
    fn consolidate_copies_outside_tracks_and_reimports_keep_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("TuneOx");
        let rb = dir.path().join("rekordbox");
        std::fs::create_dir_all(&rb).unwrap();
        write_wav(&rb.join("a.wav"));
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);

        // A rekordbox import, and a file added while files stayed in place.
        let rekordbox_track = |ctx: &mut Context| {
            let import = ctx.library.import("rekordbox", "test").unwrap();
            let mut info = tuneox_audio::read_tags(&rb.join("a.wav")).unwrap();
            info.path = rb.join("a.wav").display().to_string();
            let id = import.upsert_track("1", &info, None).unwrap().id;
            import.commit().unwrap();
            id
        };
        let a = rekordbox_track(&mut ctx);
        write_wav(&dir.path().join("b.wav"));
        let b = run(
            &mut ctx,
            "add_files",
            json!({ "paths": [dir.path().join("b.wav")] }),
        )["added"][0]
            .clone();
        write_wav(&dir.path().join("gone.wav"));
        let gone = run(
            &mut ctx,
            "add_files",
            json!({ "paths": [dir.path().join("gone.wav")] }),
        )["added"][0]
            .clone();
        std::fs::remove_file(dir.path().join("gone.wav")).unwrap();

        assert!(
            run_json(&mut ctx, "consolidate_tracks", json!({})).is_err(),
            "no folder"
        );
        ctx.music_folder = Some(music.clone());
        let out = run(&mut ctx, "consolidate_tracks", json!({}));
        assert_eq!(out["copied"], json!([a, b]), "{out}");
        assert_eq!(out["failed_count"], 1, "gone.wav");
        assert_eq!(
            out["failed"][0]["path"],
            dir.path().join("gone.wav").display().to_string()
        );
        let path = |ctx: &mut Context, id: &Value| {
            run(ctx, "get_track", json!({ "id": id }))["track"]["path"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let copy = music.join("Collection").join("a.wav").display().to_string();
        assert_eq!(path(&mut ctx, &json!(a)), copy);
        assert!(rb.join("a.wav").is_file(), "originals stay");
        assert!(Path::new(&path(&mut ctx, &b)).starts_with(&music));
        assert_eq!(
            path(&mut ctx, &gone),
            dir.path().join("gone.wav").display().to_string()
        );

        // A rekordbox re-import doesn't point it back; adding the original
        // file finds the track instead of copying it again.
        assert_eq!(rekordbox_track(&mut ctx), a);
        assert_eq!(path(&mut ctx, &json!(a)), copy);
        let again = run(
            &mut ctx,
            "add_files",
            json!({ "paths": [rb.join("a.wav")] }),
        );
        assert_eq!(again["already_in_library"], 1, "{again}");

        // Running it again copies nothing.
        let out = run(&mut ctx, "consolidate_tracks", json!({}));
        assert_eq!(out["copied"], json!([]));
        assert_eq!(out["already_inside"], 2);
    }

    #[test]
    fn a_track_gets_a_better_file_and_keeps_its_cues_tags_and_playlists() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("TuneOx");
        write_tagged_mp3(&dir.path().join("rip.mp3"), "Rip", "Nobody");
        write_wav(&dir.path().join("better.wav"));
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        ctx.music_folder = Some(music.clone());
        let out = run(
            &mut ctx,
            "add_files",
            json!({ "paths": [dir.path().join("rip.mp3")] }),
        );
        let id = out["added"][0].as_i64().unwrap();
        let cue = tuneox_core::Cue {
            hot_cue: Some(0),
            start_us: 500_000,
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
        ctx.library
            .save_quality_check(&tuneox_library::QualityCheck {
                track: id,
                cutoff_hz: Some(16_000),
                file_size: Some(1),
            })
            .unwrap();

        let better = dir.path().join("better.wav");
        let out = run(
            &mut ctx,
            "replace_track_file",
            json!({ "track_id": id, "path": better }),
        );
        let copy = music.join("Collection").join("better.wav");
        assert_eq!(out["path"], copy.display().to_string());
        assert!(better.is_file(), "the original is left alone");
        let track = |ctx: &mut Context| run(ctx, "get_track", json!({ "id": id }))["track"].clone();
        let t = track(&mut ctx);
        assert_eq!(
            (t["title"].clone(), t["artist"].clone()),
            (json!("Rip"), json!("Nobody"))
        );
        assert_eq!(t["file_type"], "wav", "{t}");
        assert_eq!(t["sample_rate"], 44_100);
        assert!((t["duration_secs"].as_f64().unwrap() - 1.0).abs() < 0.01);
        assert_eq!(ctx.library.cues(id).unwrap(), vec![cue]);
        assert_eq!(
            ctx.library.playlist_tracks(list.as_i64().unwrap()).unwrap(),
            vec![id]
        );
        assert!(
            ctx.library.quality_checks().unwrap().is_empty(),
            "checked again"
        );

        // Re-importing the old file's source keeps the new file and its details.
        let old = tuneox_audio::read_tags(&dir.path().join("rip.mp3")).unwrap();
        let import = ctx.library.import("files", "local").unwrap();
        import
            .upsert_track(&dir.path().join("rip.mp3").to_string_lossy(), &old, None)
            .unwrap();
        import.commit().unwrap();
        let t = track(&mut ctx);
        assert_eq!(
            (t["path"].clone(), t["file_type"].clone()),
            (json!(copy.display().to_string()), json!("wav"))
        );

        let bad = dir.path().join("bad.mp3");
        std::fs::write(&bad, b"not audio").unwrap();
        let err = run_json(
            &mut ctx,
            "replace_track_file",
            json!({ "track_id": id, "path": bad }),
        )
        .unwrap_err();
        assert!(err.to_string().contains("isn't readable"), "{err}");
    }
}

#[cfg(test)]
mod watch_tests {
    use super::*;
    use crate::run_json;
    use serde_json::json;

    #[test]
    fn watch_folders_add_new_files_once() {
        let tmp = tempfile::tempdir().unwrap();
        let (watched, lib) = (
            tmp.path().join("Downloads"),
            tmp.path().join("lib/library.db"),
        );
        std::fs::create_dir_all(watched.join("sub")).unwrap();
        std::fs::create_dir_all(lib.parent().unwrap()).unwrap();
        let mut ctx = Context::new(
            tuneox_library::Library::open(&lib).unwrap(),
            Some(lib.clone()),
        );
        ctx.music_folder = Some(tmp.path().join("TuneOx"));
        assert!(
            run_json(
                &mut ctx,
                "set_watch_folders",
                json!({ "folders": ["/nowhere"] })
            )
            .is_err()
        );
        run_json(
            &mut ctx,
            "set_watch_folders",
            json!({ "folders": [watched] }),
        )
        .unwrap();
        assert_eq!(
            run_json(&mut ctx, "scan_watch_folders", json!({})).unwrap()["added"],
            json!([])
        );

        super::tests::write_wav(&watched.join("sub/new.wav"));
        let first = run_json(&mut ctx, "scan_watch_folders", json!({})).unwrap();
        assert_eq!(first["added"].as_array().unwrap().len(), 1);
        let again = run_json(&mut ctx, "scan_watch_folders", json!({})).unwrap();
        assert_eq!(
            (
                again["added"].as_array().unwrap().len(),
                again["already_in_library"].as_u64()
            ),
            (0, Some(1))
        );
    }
}
