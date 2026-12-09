//! Tags inside audio files: reading them, and writing the library's values
//! into them so every app (rekordbox, Apple Music, Finder, players) sees the
//! same. Only the tag section changes, never the audio.
//!
//! Writes are lossless: each format's own tag (ID3v2 in MP3, AIFF and WAV;
//! Vorbis comments in FLAC; the MP4 item list) is split into the fields
//! TuneOx knows and everything else (Serato's cue frames, pictures, other
//! apps' private data), only the fields are changed, and the two are merged
//! back. The values a write replaced are kept with the edit, so undo puts
//! them back (see undo.rs).

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom};
use std::path::Path;

use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::flac::FlacFile;
use lofty::id3::v2::{Id3v2Tag, Id3v2Version};
use lofty::iff::aiff::AiffFile;
use lofty::iff::wav::WavFile;
use lofty::mp4::Mp4File;
use lofty::mpeg::MpegFile;
use lofty::tag::{ItemKey, MergeTag, SplitTag, Tag, TagType};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{TrackId, TrackInfo};

use crate::{Command, Context, Effect, Error, Result};

/// A tag TuneOx can write.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Title,
    Artist,
    Album,
    Genre,
    Label,
    Remixer,
    Comment,
    Year,
    TrackNumber,
    /// Whole beats per minute, as most tags store it.
    Bpm,
    /// Classic notation, e.g. `Am`.
    Key,
}

const ALL: [Field; 11] = [
    Field::Title,
    Field::Artist,
    Field::Album,
    Field::Genre,
    Field::Label,
    Field::Remixer,
    Field::Comment,
    Field::Year,
    Field::TrackNumber,
    Field::Bpm,
    Field::Key,
];

/// Field values; `None` means the tag isn't there.
pub type Values = BTreeMap<Field, Option<String>>;

/// The keys a field is read from, first found wins; the first is the one
/// written, and all are cleared before writing.
fn item_keys(field: Field, tag: TagType) -> Vec<ItemKey> {
    match field {
        // ID3's TPUB reads back as Publisher.
        Field::Label if tag == TagType::Id3v2 => vec![ItemKey::Label, ItemKey::Publisher],
        // Vorbis comments may say YEAR instead of DATE.
        Field::Year => vec![ItemKey::RecordingDate, ItemKey::Year],
        other => vec![item_key(other, tag)],
    }
}

fn item_key(field: Field, tag: TagType) -> ItemKey {
    match field {
        Field::Title => ItemKey::TrackTitle,
        Field::Artist => ItemKey::TrackArtist,
        Field::Album => ItemKey::AlbumTitle,
        Field::Genre => ItemKey::Genre,
        Field::Label => ItemKey::Label,
        Field::Remixer => ItemKey::Remixer,
        Field::Comment => ItemKey::Comment,
        Field::Year => ItemKey::RecordingDate,
        Field::TrackNumber => ItemKey::TrackNumber,
        // Vorbis comments have only the free-form BPM.
        Field::Bpm if tag == TagType::VorbisComments => ItemKey::Bpm,
        Field::Bpm => ItemKey::IntegerBpm,
        Field::Key => ItemKey::InitialKey,
    }
}

/// The library's values for `fields`, as they'd be written.
pub fn library_values(track: &TrackInfo, fields: &[Field]) -> Values {
    fields
        .iter()
        .map(|&f| {
            let value = match f {
                Field::Title => Some(track.title.clone()),
                Field::Artist => track.artist.clone(),
                Field::Album => track.album.clone(),
                Field::Genre => track.genre.clone(),
                Field::Label => track.label.clone(),
                Field::Remixer => track.remixer.clone(),
                Field::Comment => track.comment.clone(),
                Field::Year => track.year.map(|y| y.to_string()),
                Field::TrackNumber => track.track_number.map(|n| n.to_string()),
                Field::Bpm => track.bpm.map(|b| format!("{}", b.round() as i64)),
                Field::Key => track.key.map(|k| k.to_string()),
            };
            (f, value)
        })
        .collect()
}

fn get(tag: &Tag, tag_type: TagType, fields: &[Field]) -> Values {
    fields
        .iter()
        .map(|&f| {
            let value = item_keys(f, tag_type)
                .into_iter()
                .find_map(|k| tag.get_string(k).map(str::to_string));
            // A year is often stored as a full date.
            let value = match (f, value) {
                (Field::Year, Some(date)) => Some(date.chars().take(4).collect()),
                (_, v) => v,
            };
            (f, value.filter(|v| !v.is_empty()))
        })
        .collect()
}

fn tag_error(path: &Path, e: impl std::fmt::Display) -> Error {
    Error::InvalidInput(format!("{}: {e}", path.display()))
}

/// The file's values for `fields`.
pub fn read(path: &Path, fields: &[Field]) -> Result<Values> {
    let file = lofty::read_from_path(path).map_err(|e| tag_error(path, e))?;
    let tag_type = file.primary_tag_type();
    Ok(match file.tag(tag_type) {
        Some(tag) => get(tag, tag_type, fields),
        None => fields.iter().map(|&f| (f, None)).collect(),
    })
}

/// Sets `values` in the file (`None` removes a tag), leaving everything else
/// in it as it was. Returns the values they replaced.
pub fn write(path: &Path, values: &Values) -> Result<Values> {
    // By content, not extension: some downloads are MP4 named .mp3.
    let file_type = lofty::probe::Probe::open(path)
        .and_then(|p| Ok(p.guess_file_type()?))
        .map_err(|e| tag_error(path, e))?
        .file_type()
        .ok_or_else(|| tag_error(path, "not an audio file TuneOx can tag"))?;
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let fields: Vec<Field> = values.keys().copied().collect();
    let mut before = Values::new();
    let mut edit = |tag: &mut Tag, tag_type: TagType| {
        before = get(tag, tag_type, &fields);
        for (&field, value) in values {
            let keys = item_keys(field, tag_type);
            for key in &keys {
                tag.remove_key(*key);
            }
            if let Some(value) = value {
                tag.insert_text(keys[0], value.clone());
            }
        }
    };
    macro_rules! edit_as {
        ($file:ty, $get:ident, $set:ident, $tag_type:expr, $options:expr) => {{
            let mut audio = <$file as AudioFile>::read_from(&mut file, ParseOptions::new())
                .map_err(|e| tag_error(path, e))?;
            let own = audio.$get().map(std::mem::take).unwrap_or_default();
            let options: fn(&_) -> WriteOptions = $options;
            let options = options(&own);
            let (rest, mut tag) = own.split_tag();
            edit(&mut tag, $tag_type);
            audio.$set(rest.merge_tag(tag));
            file.seek(SeekFrom::Start(0))?;
            audio
                .save_to(&mut file, options)
                .map_err(|e| tag_error(path, e))?;
        }};
    }
    // An ID3 tag keeps its version: 2.3 is still what many apps read.
    let id3 =
        |own: &Id3v2Tag| WriteOptions::new().use_id3v23(own.original_version() != Id3v2Version::V4);
    match file_type {
        FileType::Mpeg => edit_as!(MpegFile, id3v2_mut, set_id3v2, TagType::Id3v2, id3),
        FileType::Aiff => edit_as!(AiffFile, id3v2_mut, set_id3v2, TagType::Id3v2, id3),
        FileType::Wav => edit_as!(WavFile, id3v2_mut, set_id3v2, TagType::Id3v2, id3),
        FileType::Flac => edit_as!(
            FlacFile,
            vorbis_comments_mut,
            set_vorbis_comments,
            TagType::VorbisComments,
            |_| WriteOptions::default()
        ),
        FileType::Mp4 => edit_as!(Mp4File, ilst_mut, set_ilst, TagType::Mp4Ilst, |_| {
            WriteOptions::default()
        }),
        other => return Err(tag_error(path, format!("can't write {other:?} tags yet"))),
    }
    Ok(before)
}

pub struct ReadFileTags;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadFileTagsInput {
    pub track_id: TrackId,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ReadFileTagsOutput {
    pub path: String,
    /// What the audio file's tags say.
    pub file: Values,
    /// What the library says.
    pub library: Values,
    /// Fields where they disagree; write_file_tags makes the file match.
    pub differs: Vec<Field>,
}

impl Command for ReadFileTags {
    const NAME: &'static str = "read_file_tags";
    const DESCRIPTION: &'static str = "Reads the tags inside a track's audio file (title, artist, album, genre, label, remixer, comment, year, track number, BPM, key) next to the library's values, and lists where they differ.";
    const EFFECT: Effect = Effect::Read;
    type Input = ReadFileTagsInput;
    type Output = ReadFileTagsOutput;

    fn run(ctx: &mut Context, input: ReadFileTagsInput) -> Result<ReadFileTagsOutput> {
        let track = ctx
            .library
            .track(input.track_id)?
            .ok_or_else(|| Error::NotFound(format!("track {}", input.track_id)))?;
        let file = read(Path::new(&track.info.path), &ALL)?;
        let library = library_values(&track.info, &ALL);
        let differs = ALL.into_iter().filter(|f| file[f] != library[f]).collect();
        Ok(ReadFileTagsOutput {
            path: track.info.path,
            file,
            library,
            differs,
        })
    }
}

pub struct WriteFileTags;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WriteFileTagsInput {
    pub ids: Vec<TrackId>,
    /// Which tags to write; default all.
    pub fields: Option<Vec<Field>>,
    /// Report what would change without touching any file.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FileChange {
    pub track_id: TrackId,
    pub path: String,
    /// The changed tags as they were in the file.
    pub before: Values,
    /// As written (or, in a dry run, as they would be).
    pub after: Values,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FileFailure {
    pub track_id: TrackId,
    pub error: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct WriteFileTagsOutput {
    pub dry_run: bool,
    /// Files whose tags changed (or would).
    pub changes: Vec<FileChange>,
    /// Files that already matched the library.
    pub unchanged: u32,
    pub failed: Vec<FileFailure>,
}

impl Command for WriteFileTags {
    const NAME: &'static str = "write_file_tags";
    const DESCRIPTION: &'static str = "Writes the library's tags into tracks' audio files, so other apps and players see them: title, artist, album, genre, label, remixer, comment, year, track number, BPM, key (or just `fields`). Only tags that differ are written; nothing else in the file changes, audio included. The old values are kept, so undo puts them back. Preview with dry_run.";
    const EFFECT: Effect = Effect::Edit;
    type Input = WriteFileTagsInput;
    type Output = WriteFileTagsOutput;

    fn run(ctx: &mut Context, input: WriteFileTagsInput) -> Result<WriteFileTagsOutput> {
        let fields = input.fields.unwrap_or_else(|| ALL.to_vec());
        let mut out = WriteFileTagsOutput {
            dry_run: input.dry_run,
            changes: Vec::new(),
            unchanged: 0,
            failed: Vec::new(),
        };
        let total = input.ids.len() as u64;
        for (done, &id) in input.ids.iter().enumerate() {
            ctx.progress("Writing tags", done as u64, total);
            let outcome = (|| -> Result<Option<FileChange>> {
                let track = ctx
                    .library
                    .track(id)?
                    .ok_or_else(|| Error::NotFound(format!("track {id}")))?;
                let path = Path::new(&track.info.path);
                let wanted = library_values(&track.info, &fields);
                let have = read(path, &fields)?;
                let after: Values = wanted.into_iter().filter(|(f, v)| have[f] != *v).collect();
                if after.is_empty() {
                    return Ok(None);
                }
                let before = if input.dry_run {
                    after.keys().map(|f| (*f, have[f].clone())).collect()
                } else {
                    let before = write(path, &after)?;
                    ctx.library.note_file_write(
                        id,
                        &track.info.path,
                        &serde_json::to_string(&before).expect("values serialize"),
                        &serde_json::to_string(&after).expect("values serialize"),
                    )?;
                    before
                };
                Ok(Some(FileChange {
                    track_id: id,
                    path: track.info.path,
                    before,
                    after,
                }))
            })();
            match outcome {
                Ok(Some(change)) => out.changes.push(change),
                Ok(None) => out.unchanged += 1,
                Err(e) => out.failed.push(FileFailure {
                    track_id: id,
                    error: e.to_string(),
                }),
            }
        }
        Ok(out)
    }
}

/// Writes `values` (JSON from a file_write row) back into `path`, for undo
/// and redo.
pub(crate) fn restore(path: &str, values: &str) -> std::result::Result<(), String> {
    let values: Values = serde_json::from_str(values).map_err(|e| e.to_string())?;
    write(Path::new(path), &values)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};
    use tuneox_library::Library;

    use crate::{Context, run_json};

    const AUDIO: usize = 40 * 417;
    const PRIVATE: &[u8] = b"Serato Markers\0cue data that must survive";

    /// An ID3v2.3 title and another app's private frame, then silent MP3
    /// frames.
    fn write_mp3(path: &Path) {
        let mut frames = Vec::new();
        for (id, body) in [
            (b"TIT2", [b"\0".as_slice(), b"Old"].concat()),
            (b"PRIV", PRIVATE.to_vec()),
        ] {
            frames.extend_from_slice(id);
            frames.extend((body.len() as u32).to_be_bytes());
            frames.extend([0, 0]);
            frames.extend(body);
        }
        let size = frames.len() as u32;
        let mut file = b"ID3\x03\x00\x00".to_vec();
        file.extend([size >> 21, size >> 14, size >> 7, size].map(|b| (b & 0x7f) as u8));
        file.extend(frames);
        for _ in 0..40 {
            file.extend([0xff, 0xfb, 0x90, 0x64]);
            file.extend(vec![0u8; 413]);
        }
        std::fs::write(path, file).unwrap();
    }

    fn run(ctx: &mut Context, name: &str, input: Value) -> Value {
        run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    #[test]
    fn tags_go_into_the_file_and_undo_takes_them_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.mp3");
        write_mp3(&path);
        let original = std::fs::read(&path).unwrap();
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let added = run(&mut ctx, "add_files", json!({ "paths": [path] }));
        let id = added["added"][0].clone();
        run(
            &mut ctx,
            "update_tracks",
            json!({ "ids": [id], "title": "New", "label": "Toolroom", "year": 2021 }),
        );

        let tags = run(&mut ctx, "read_file_tags", json!({ "track_id": id }));
        assert_eq!(tags["file"]["title"], "Old");
        assert_eq!(tags["differs"], json!(["title", "label", "year"]));
        let dry = run(
            &mut ctx,
            "write_file_tags",
            json!({ "ids": [id], "dry_run": true }),
        );
        assert_eq!(dry["changes"][0]["after"]["label"], "Toolroom");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            original,
            "a dry run writes nothing"
        );

        let wrote = run(&mut ctx, "write_file_tags", json!({ "ids": [id] }));
        assert_eq!(wrote["changes"][0]["before"]["title"], "Old");
        let tags = run(&mut ctx, "read_file_tags", json!({ "track_id": id }));
        assert_eq!(tags["differs"], json!([]), "{tags}");
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[3], &3, "still ID3v2.3");
        assert!(
            bytes.windows(PRIVATE.len()).any(|w| w == PRIVATE),
            "the other app's frame stays"
        );
        assert_eq!(
            bytes[bytes.len() - AUDIO..],
            original[original.len() - AUDIO..],
            "audio untouched"
        );
        let edit = &run(&mut ctx, "list_history_of_edits", json!({}))["edits"][0];
        assert_eq!(
            (edit["command"].as_str(), edit["files"].as_u64()),
            (Some("write_file_tags"), Some(1))
        );

        // Undo puts the file's own values back; redo writes them again.
        let undone = run(&mut ctx, "undo", json!({}));
        assert_eq!(undone["file_errors"], json!([]));
        let file = &run(&mut ctx, "read_file_tags", json!({ "track_id": id }))["file"];
        assert_eq!(
            (file["title"].as_str(), &file["label"]),
            (Some("Old"), &Value::Null)
        );
        run(&mut ctx, "redo", json!({}));
        let file = &run(&mut ctx, "read_file_tags", json!({ "track_id": id }))["file"];
        assert_eq!(
            (file["title"].as_str(), file["year"].as_str()),
            (Some("New"), Some("2021"))
        );

        // A file that's gone since can't be put back; the library still is.
        run(
            &mut ctx,
            "update_tracks",
            json!({ "ids": [id], "title": "Newer" }),
        );
        run(&mut ctx, "write_file_tags", json!({ "ids": [id] }));
        std::fs::remove_file(&path).unwrap();
        let undone = run(&mut ctx, "undo", json!({}));
        assert_eq!(
            undone["file_errors"].as_array().unwrap().len(),
            1,
            "{undone}"
        );
    }
}
