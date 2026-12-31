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

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::flac::FlacFile;
use lofty::id3::v2::{Id3v2Tag, Id3v2Version};
use lofty::iff::aiff::AiffFile;
use lofty::iff::wav::WavFile;
use lofty::mp4::Mp4File;
use lofty::mpeg::MpegFile;
use lofty::ogg::OggPictureStorage;
use lofty::ogg::tag::VorbisComments;
use lofty::picture::{MimeType, Picture, PictureType};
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
    Composer,
    Comment,
    Year,
    TrackNumber,
    /// Whole beats per minute, as most tags store it.
    Bpm,
    /// Classic notation, e.g. `Am`.
    Key,
    /// The front cover. Set with set_artwork, not write_file_tags. Values
    /// are `data:<mime>;base64,…`, or `file:<path>` for an image TuneOx keeps.
    Artwork,
}

pub(crate) const ALL: [Field; 12] = [
    Field::Title,
    Field::Artist,
    Field::Album,
    Field::Genre,
    Field::Label,
    Field::Remixer,
    Field::Composer,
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
        Field::Composer => ItemKey::Composer,
        Field::Comment => ItemKey::Comment,
        Field::Year => ItemKey::RecordingDate,
        Field::TrackNumber => ItemKey::TrackNumber,
        // Vorbis comments have only the free-form BPM.
        Field::Bpm if tag == TagType::VorbisComments => ItemKey::Bpm,
        Field::Bpm => ItemKey::IntegerBpm,
        Field::Key => ItemKey::InitialKey,
        // Pictures aren't items: `get` and `write` handle artwork first.
        Field::Artwork => unreachable!("artwork isn't a tag item"),
    }
}

/// The picture apps show as the cover: the front cover, or else the first
/// picture, whatever its type.
fn cover_of(tag: &Tag) -> Option<&Picture> {
    let pictures = tag.pictures();
    pictures
        .iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or(pictures.first())
}

/// The tag's cover as a data URI.
// ponytail: undo puts a replaced cover back as a front cover even if it was
// typed Other; store the type too if that ever matters.
fn front_cover(tag: &Tag) -> Option<String> {
    let cover = cover_of(tag)?;
    let mime = cover.mime_type().map_or("image/jpeg", |m| m.as_str());
    Some(format!(
        "data:{mime};base64,{}",
        STANDARD.encode(cover.data())
    ))
}

/// The front cover picture an artwork value describes.
fn cover_picture(value: &str) -> Result<Picture> {
    let data = if let Some(path) = value.strip_prefix("file:") {
        std::fs::read(path)?
    } else {
        let encoded = value
            .split_once(";base64,")
            .map(|(_, d)| d)
            .ok_or_else(|| Error::InvalidInput("artwork isn't a data URI or file".into()))?;
        STANDARD
            .decode(encoded)
            .map_err(|e| Error::InvalidInput(format!("artwork: {e}")))?
    };
    let mime = image_kind(&data)?;
    Ok(Picture::unchecked(data)
        .pic_type(PictureType::CoverFront)
        .mime_type(mime)
        .build())
}

/// JPEG or PNG, from the bytes themselves.
pub(crate) fn image_kind(data: &[u8]) -> Result<MimeType> {
    match data {
        [0xff, 0xd8, ..] => Ok(MimeType::Jpeg),
        [0x89, b'P', b'N', b'G', ..] => Ok(MimeType::Png),
        _ => Err(Error::InvalidInput(
            "artwork must be a JPEG or PNG image".into(),
        )),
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
                Field::Composer => track.composer.clone(),
                Field::Comment => track.comment.clone(),
                Field::Year => track.year.map(|y| y.to_string()),
                Field::TrackNumber => track.track_number.map(|n| n.to_string()),
                Field::Bpm => track.bpm.map(|b| format!("{}", b.round() as i64)),
                Field::Key => track.key.map(|k| k.to_string()),
                // The library doesn't keep artwork; it's only ever set.
                Field::Artwork => None,
            };
            (f, value)
        })
        .collect()
}

fn get(tag: &Tag, tag_type: TagType, fields: &[Field]) -> Values {
    let mut values = get_raw(tag, tag_type, fields);
    // A year is often stored as a full date.
    if let Some(Some(date)) = values.get_mut(&Field::Year) {
        *date = date.chars().take(4).collect();
    }
    values
}

/// As stored: a full date stays whole, so undo puts it back as it was.
fn get_raw(tag: &Tag, tag_type: TagType, fields: &[Field]) -> Values {
    fields
        .iter()
        .map(|&f| {
            if f == Field::Artwork {
                return (f, front_cover(tag));
            }
            let value = item_keys(f, tag_type)
                .into_iter()
                .find_map(|k| tag.get_string(k).map(str::to_string));
            (f, value.filter(|v| !v.is_empty()))
        })
        .collect()
}

/// A WAV cut short (an interrupted download) still says how long it was
/// meant to be, so the tag reader refuses it, and a tag added after its
/// audio would be read as more audio. Sets the sizes to the audio that's
/// there, in whole frames; the audio isn't touched. Returns whether it did.
fn mend_short_wav(file: &mut std::fs::File) -> Result<bool> {
    use std::io::{Read, Write};
    let len = file.metadata()?.len();
    let mut head = [0u8; 12];
    file.seek(SeekFrom::Start(0))?;
    if file.read_exact(&mut head).is_err() || &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Ok(false);
    }
    let (mut at, mut frame) = (12u64, 1u64);
    while at + 8 <= len {
        let mut chunk = [0u8; 8];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut chunk)?;
        let size = u32::from_le_bytes(chunk[4..8].try_into().unwrap()) as u64;
        if &chunk[0..4] == b"fmt " && size >= 16 {
            let mut fmt = [0u8; 16];
            file.read_exact(&mut fmt)?;
            frame = u16::from_le_bytes([fmt[12], fmt[13]]).max(1) as u64;
        }
        if at + 8 + size > len {
            if &chunk[0..4] != b"data" {
                return Ok(false);
            }
            let there = (len - at - 8) / frame * frame;
            file.seek(SeekFrom::Start(at + 4))?;
            file.write_all(&(there as u32).to_le_bytes())?;
            // Anything after the whole frames goes, so the file ends there.
            file.set_len(at + 8 + there + (there & 1))?;
            let riff = at + 8 + there + (there & 1) - 8;
            file.seek(SeekFrom::Start(4))?;
            file.write_all(&(riff as u32).to_le_bytes())?;
            file.seek(SeekFrom::Start(0))?;
            return Ok(true);
        }
        at += 8 + size + (size & 1);
    }
    file.seek(SeekFrom::Start(0))?;
    Ok(false)
}

fn tag_error(path: &Path, e: impl std::fmt::Display) -> Error {
    Error::InvalidInput(format!("{}: {e}", path.display()))
}

/// Whether any tag in the file holds a picture.
pub(crate) fn has_artwork(path: &Path) -> Result<bool> {
    let file = lofty::probe::Probe::open(path)
        .map_err(|e| tag_error(path, e))?
        .options(ParseOptions::new().read_properties(false))
        .guess_file_type()?
        .read()
        .map_err(|e| tag_error(path, e))?;
    Ok(file.tags().iter().any(|t| !t.pictures().is_empty()))
}

/// Copies every tag TuneOx knows, and the cover, from one file to another
/// (a converted or rendered copy).
pub(crate) fn copy_tags(from: &Path, to: &Path) -> Result<()> {
    let fields: Vec<Field> = ALL.into_iter().chain([Field::Artwork]).collect();
    let values: Values = read(from, &fields)?
        .into_iter()
        .filter(|(_, v)| v.is_some())
        .collect();
    if !values.is_empty() {
        write(to, &values)?;
    }
    Ok(())
}

/// The file's values for `fields`.
pub fn read(path: &Path, fields: &[Field]) -> Result<Values> {
    let file = lofty::read_from_path(path).map_err(|e| tag_error(path, e))?;
    let primary = file.primary_tag_type();
    let mut values: Values = match file.tag(primary) {
        Some(tag) => get(tag, primary, fields),
        None => fields.iter().map(|&f| (f, None)).collect(),
    };
    // `write` keeps WAV and AIFF tags in ID3v2, not their primary RIFF INFO
    // or AIFF text chunks, so a value there wins.
    if primary != TagType::Id3v2
        && let Some(tag) = file.tag(TagType::Id3v2)
    {
        for (field, value) in get(tag, TagType::Id3v2, fields) {
            if value.is_some() {
                values.insert(field, value);
            }
        }
    }
    // A WAV's primary tag is ID3v2; many have only RIFF INFO.
    if let Some(tag) = file.tag(TagType::RiffInfo) {
        for (field, value) in get(tag, TagType::RiffInfo, fields) {
            if values.get(&field).is_none_or(|v| v.is_none()) {
                values.insert(field, value);
            }
        }
    }
    Ok(values)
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
    // Load a new cover first: a bad image fails before the file is opened.
    let cover = match values.get(&Field::Artwork) {
        Some(Some(value)) => Some(Some(cover_picture(value)?)),
        Some(None) => Some(None),
        None => None,
    };
    let mut before = Values::new();
    let mut edit = |tag: &mut Tag, tag_type: TagType| {
        before = get_raw(tag, tag_type, &fields);
        if let Some(cover) = &cover {
            if let Some(old) = cover_of(tag).map(Picture::pic_type) {
                tag.remove_picture_type(old);
            }
            if let Some(picture) = cover {
                tag.push_picture(picture.clone());
            }
        }
        for (&field, value) in values {
            if field == Field::Artwork {
                continue;
            }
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
        ($file:ty, $get:ident, $set:ident, $tag_type:expr, $options:expr) => {
            edit_as!($file, $get, $set, $tag_type, $options, |_, _| {})
        };
        ($file:ty, $get:ident, $set:ident, $tag_type:expr, $options:expr, $prepare:expr) => {{
            let mut audio = <$file as AudioFile>::read_from(&mut file, ParseOptions::new())
                .map_err(|e| tag_error(path, e))?;
            let mut own = audio.$get().map(std::mem::take).unwrap_or_default();
            let prepare: fn(&mut $file, &mut _) = $prepare;
            prepare(&mut audio, &mut own);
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
        FileType::Wav => {
            mend_short_wav(&mut file)?;
            edit_as!(WavFile, id3v2_mut, set_id3v2, TagType::Id3v2, id3)
        }
        FileType::Flac => edit_as!(
            FlacFile,
            vorbis_comments_mut,
            set_vorbis_comments,
            TagType::VorbisComments,
            |_| WriteOptions::default(),
            // FLAC keeps pictures beside its comments; edit them together.
            |audio: &mut FlacFile, own: &mut VorbisComments| {
                let pictures = audio.pictures().to_vec();
                for (picture, _) in &pictures {
                    audio.remove_picture_type(picture.pic_type());
                }
                for (picture, info) in pictures {
                    let _ = own.insert_picture(picture, Some(info));
                }
            }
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
    const DESCRIPTION: &'static str = "Reads the tags inside a track's audio file (title, artist, album, genre, label, remixer, composer, comment, year, track number, BPM, key) next to the library's values, and lists where they differ.";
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

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReloadTagsInput {
    pub ids: Vec<TrackId>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ReloadTagsOutput {
    /// Tracks whose library tags changed to match their file.
    pub updated: u64,
    /// Tracks whose file couldn't be read, with why.
    pub failed: Vec<FileFailure>,
}

pub struct ReloadTags;

impl Command for ReloadTags {
    const NAME: &'static str = "reload_tags";
    const DESCRIPTION: &'static str = "rekordbox's Reload Tag: sets tracks' title, artist, album, genre, label, remixer, composer, comment, year and track number in the library from the tags in their audio files (after editing them in another app). A field the file doesn't have is left as the library has it; BPM and key stay as analysed. Undo reverses it like any edit.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ReloadTagsInput;
    type Output = ReloadTagsOutput;

    fn run(ctx: &mut Context, input: ReloadTagsInput) -> Result<ReloadTagsOutput> {
        let fields = &ALL[..10];
        let mut out = ReloadTagsOutput {
            updated: 0,
            failed: vec![],
        };
        for &id in &input.ids {
            let track = ctx
                .library
                .track(id)?
                .ok_or_else(|| Error::NotFound(format!("track {id}")))?;
            let file = match read(Path::new(&track.info.path), fields) {
                Ok(v) => v,
                Err(e) => {
                    out.failed.push(FileFailure {
                        track_id: id,
                        error: e.to_string(),
                    });
                    continue;
                }
            };
            if fields
                .iter()
                .all(|f| file[f].is_none() || file[f] == library_values(&track.info, fields)[f])
            {
                continue;
            }
            // Only fields the file has: Some(Some(v)) sets, None keeps.
            let text = |f: Field| file[&f].clone().map(Some);
            let edit = tuneox_library::TrackEdit {
                title: file[&Field::Title].clone(),
                artist: text(Field::Artist),
                album: text(Field::Album),
                genre: text(Field::Genre),
                label: text(Field::Label),
                remixer: text(Field::Remixer),
                composer: text(Field::Composer),
                comment: text(Field::Comment),
                year: file[&Field::Year]
                    .as_deref()
                    .and_then(|y| y.parse().ok())
                    .map(Some),
                track_number: file[&Field::TrackNumber]
                    .as_deref()
                    .and_then(|n| n.split('/').next()?.trim().parse().ok())
                    .map(Some),
                ..Default::default()
            };
            out.updated += ctx.library.update_tracks(&[id], &edit)?;
        }
        Ok(out)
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
    const DESCRIPTION: &'static str = "Writes the library's tags into tracks' audio files, so other apps and players see them: title, artist, album, genre, label, remixer, composer, comment, year, track number, BPM, key (or just `fields`). Only tags that differ are written; nothing else in the file changes, audio included. The old values are kept, so undo puts them back. Preview with dry_run.";
    const EFFECT: Effect = Effect::Edit;
    type Input = WriteFileTagsInput;
    type Output = WriteFileTagsOutput;

    fn run(ctx: &mut Context, input: WriteFileTagsInput) -> Result<WriteFileTagsOutput> {
        let fields = input.fields.unwrap_or_else(|| ALL.to_vec());
        if fields.contains(&Field::Artwork) {
            return Err(Error::InvalidInput("set artwork with set_artwork".into()));
        }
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
    fn a_full_date_comes_back_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.mp3");
        write_mp3(&path);
        let year = |v: &str| super::Values::from([(super::Field::Year, Some(v.to_string()))]);
        super::write(&path, &year("2022-11-15")).unwrap();
        assert_eq!(
            super::read(&path, &[super::Field::Year]).unwrap()[&super::Field::Year].as_deref(),
            Some("2022")
        );
        // What undo gets back is the date as it was, not just its year.
        let before = super::write(&path, &year("2020")).unwrap();
        assert_eq!(before[&super::Field::Year].as_deref(), Some("2022-11-15"));
    }

    #[test]
    fn reload_tags_takes_the_files_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.mp3");
        write_mp3(&path);
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let id = run(&mut ctx, "add_files", json!({ "paths": [path] }))["added"][0].clone();
        run(
            &mut ctx,
            "update_tracks",
            json!({ "ids": [id], "title": "New", "label": "Toolroom" }),
        );
        let out = run(&mut ctx, "reload_tags", json!({ "ids": [id] }));
        assert_eq!(out["updated"], 1);
        let tags = run(&mut ctx, "read_file_tags", json!({ "track_id": id }));
        assert_eq!(tags["library"]["title"], "Old", "from the file");
        assert_eq!(
            tags["library"]["label"], "Toolroom",
            "the file has none: kept"
        );
        assert_eq!(
            run(&mut ctx, "reload_tags", json!({ "ids": [id] }))["updated"],
            0
        );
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

    /// PNG header bytes for a `w`×`h` image: enough for TuneOx to check and
    /// embed it.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        data.extend(w.to_be_bytes());
        data.extend(h.to_be_bytes());
        data.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
        data.extend(b"\0\0\0\0IEND\xaeB`\x82");
        data
    }

    #[test]
    fn artwork_goes_into_the_file_and_undo_puts_the_old_one_back() {
        use super::{Field, read};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.mp3");
        write_mp3(&path);
        let cover = |p: &Path| read(p, &[Field::Artwork]).unwrap()[&Field::Artwork].clone();
        let library = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&library).unwrap(), Some(library));
        ctx.music_folder = None; // tags are checked in the original file
        let id = run(&mut ctx, "add_files", json!({ "paths": [path] }))["added"][0].clone();

        let found = run(&mut ctx, "find_tracks_without_artwork", json!({}));
        assert_eq!(found["groups"][0]["track_ids"], json!([id]));

        for (w, h, why) in [(200, 200, "at least 300"), (900, 400, "roughly square")] {
            let image = dir.path().join(format!("{w}x{h}.png"));
            std::fs::write(&image, png(w, h)).unwrap();
            let err = run_json(
                &mut ctx,
                "set_artwork",
                json!({ "ids": [id], "image_path": image }),
            );
            assert!(err.unwrap_err().to_string().contains(why));
        }
        let first = dir.path().join("first.png");
        std::fs::write(&first, png(400, 400)).unwrap();
        let out = run(
            &mut ctx,
            "set_artwork",
            json!({ "ids": [id], "image_path": first }),
        );
        assert_eq!(out["small"], true);
        let old = cover(&path).expect("embedded");
        assert!(old.starts_with("data:image/png;base64,"));

        let second = dir.path().join("second.png");
        std::fs::write(&second, png(800, 800)).unwrap();
        let dry = run(
            &mut ctx,
            "set_artwork",
            json!({ "ids": [id], "image_path": second, "dry_run": true }),
        );
        assert_eq!(dry["replaced"], json!([id]));
        assert_eq!(
            cover(&path).as_ref(),
            Some(&old),
            "a dry run writes nothing"
        );
        run(
            &mut ctx,
            "set_artwork",
            json!({ "ids": [id], "image_path": second }),
        );
        let new = cover(&path).unwrap();
        assert_ne!(new, old);
        let found = run(&mut ctx, "find_tracks_without_artwork", json!({}));
        assert_eq!(found["tracks_without"], 0);
        let tags = read(&path, &[Field::Title]).unwrap();
        assert_eq!(
            tags[&Field::Title].as_deref(),
            Some("Old"),
            "other tags stay"
        );
        assert!(
            std::fs::read(&path)
                .unwrap()
                .windows(PRIVATE.len())
                .any(|w| w == PRIVATE)
        );

        // The downloaded image can go: redo uses TuneOx's own copy.
        std::fs::remove_file(&second).unwrap();
        run(&mut ctx, "undo", json!({}));
        assert_eq!(cover(&path), Some(old.clone()));
        run(&mut ctx, "redo", json!({}));
        assert_eq!(cover(&path), Some(new));
        run(&mut ctx, "undo", json!({}));
        run(&mut ctx, "undo", json!({}));
        assert_eq!(cover(&path), None, "undoing the first puts back no artwork");

        // A new edit after undos doesn't take over the undone edits' files.
        run(
            &mut ctx,
            "set_artwork",
            json!({ "ids": [id], "image_path": first }),
        );
        run(&mut ctx, "undo", json!({}));
        assert_eq!(cover(&path), None);
    }

    /// A second of 16-bit mono silence with no tags.
    fn write_wav(path: &Path) {
        let data = vec![0u8; 88_200];
        let mut file = b"RIFF".to_vec();
        file.extend((36 + data.len() as u32).to_le_bytes());
        file.extend(b"WAVEfmt ");
        file.extend(16u32.to_le_bytes());
        file.extend(1u16.to_le_bytes()); // PCM
        file.extend(1u16.to_le_bytes()); // mono
        file.extend(44_100u32.to_le_bytes());
        file.extend(88_200u32.to_le_bytes());
        file.extend(2u16.to_le_bytes());
        file.extend(16u16.to_le_bytes());
        file.extend(b"data");
        file.extend((data.len() as u32).to_le_bytes());
        file.extend(data);
        std::fs::write(path, file).unwrap();
    }

    #[test]
    fn a_wav_cut_short_can_still_be_tagged() {
        // An interrupted download: the header says a second, the file
        // holds 0.6 s and half a frame. Tagging mends its sizes first.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("short.wav");
        write_wav(&path);
        let cut = 44 + 52_921;
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..cut]).unwrap();
        assert!(super::read(&path, &[super::Field::Title]).is_err());

        let title = super::Values::from([(super::Field::Title, Some("Short".to_string()))]);
        super::write(&path, &title).unwrap();
        assert_eq!(super::read(&path, &[super::Field::Title]).unwrap(), title);
        let after = std::fs::read(&path).unwrap();
        let data = u32::from_le_bytes(after[40..44].try_into().unwrap()) as usize;
        assert_eq!(data, 52_920, "whole frames only");
        assert_eq!(
            after[44..44 + data],
            bytes[44..44 + data],
            "the audio is untouched"
        );
        let riff = u32::from_le_bytes(after[4..8].try_into().unwrap()) as usize;
        assert_eq!(riff, after.len() - 8);
    }

    #[test]
    fn a_wavs_tags_and_artwork_read_back_after_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.wav");
        write_wav(&path);
        let library = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&library).unwrap(), Some(library));
        ctx.music_folder = None;
        let id = run(&mut ctx, "add_files", json!({ "paths": [path] }))["added"][0].clone();
        run(
            &mut ctx,
            "update_tracks",
            json!({ "ids": [id], "title": "New", "artist": "Someone" }),
        );
        run(&mut ctx, "write_file_tags", json!({ "ids": [id] }));
        let tags = run(&mut ctx, "read_file_tags", json!({ "track_id": id }));
        assert_eq!(tags["file"]["title"], "New", "{tags}");
        assert_eq!(tags["differs"], json!([]), "{tags}");

        let image = dir.path().join("cover.png");
        std::fs::write(&image, png(500, 500)).unwrap();
        run(
            &mut ctx,
            "set_artwork",
            json!({ "ids": [id], "image_path": image }),
        );
        let art = run(&mut ctx, "get_artwork", json!({ "track_id": id }));
        assert!(art["data_base64"].is_string(), "{art}");
    }
}
