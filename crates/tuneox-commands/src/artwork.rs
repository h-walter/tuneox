//! A track's artwork: the picture embedded in its audio file's tags, or for a
//! track on a USB stick, rekordbox's copy in the stick's `PIONEER/Artwork`.
//! Read on demand; nothing is stored in the library.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::TrackId;

use crate::{Command, Context, Effect, Error, Result, devices};

pub struct GetArtwork;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetArtworkInput {
    pub track_id: TrackId,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct GetArtworkOutput {
    /// e.g. `image/jpeg`; null if the tags don't say.
    pub media_type: Option<String>,
    /// The image bytes, base64 with padding; null if the file has no artwork.
    pub data_base64: Option<String>,
}

impl Command for GetArtwork {
    const NAME: &'static str = "get_artwork";
    const DESCRIPTION: &'static str = "A track's artwork: the picture embedded in its audio file (the front cover if there are several), or for a track on a USB stick, rekordbox's copy on the stick. data_base64 is null when there is none.";
    const EFFECT: Effect = Effect::Read;
    type Input = GetArtworkInput;
    type Output = GetArtworkOutput;

    fn run(ctx: &mut Context, input: GetArtworkInput) -> Result<GetArtworkOutput> {
        let track = ctx
            .library
            .track(input.track_id)?
            .ok_or_else(|| Error::NotFound(format!("track {}", input.track_id)))?;
        let art = tuneox_audio::embedded_artwork(Path::new(&track.info.path)).or_else(|| {
            let dir = ctx.library.analysis_dir(input.track_id).ok()??;
            stick_artwork(&dir, &track.info.path)
        });
        Ok(GetArtworkOutput {
            media_type: art.as_ref().and_then(|(t, _)| t.clone()),
            data_base64: art.map(|(_, data)| STANDARD.encode(data)),
        })
    }
}

/// rekordbox's artwork for a track on a stick, found through the stick's
/// Device Library. `analysis_dir` is under the stick's `PIONEER/USBANLZ`.
fn stick_artwork(analysis_dir: &str, audio: &str) -> Option<(Option<String>, Vec<u8>)> {
    let root = Path::new(analysis_dir.split_once("/PIONEER/")?.0);
    let stored = stick_artwork_paths(root).get(Path::new(audio))?.clone();
    let small = devices::on_stick(root, &stored);
    let large = small.with_file_name(format!(
        "{}_m.{}",
        small.file_stem()?.to_str()?,
        small.extension()?.to_str()?
    ));
    let data = std::fs::read(large)
        .or_else(|_| std::fs::read(&small))
        .ok()?;
    Some((Some("image/jpeg".into()), data))
}

/// Each stick's audio path → artwork path, read once per export: the table
/// asks for every visible row's artwork.
fn stick_artwork_paths(root: &Path) -> Arc<HashMap<PathBuf, String>> {
    type Cache = Mutex<HashMap<PathBuf, (Option<SystemTime>, Arc<HashMap<PathBuf, String>>)>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let modified = std::fs::metadata(root.join(devices::DEVICE_LIBRARY))
        .and_then(|m| m.modified())
        .ok();
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap();
    if let Some((at, paths)) = cache.get(root)
        && *at == modified
    {
        return paths.clone();
    }
    let paths: HashMap<_, _> = devices::read_stick(root)
        .map(|lib| {
            lib.tracks
                .into_iter()
                .filter_map(|t| Some((devices::on_stick(root, &t.path), t.artwork_path?)))
                .collect()
        })
        .unwrap_or_default();
    let paths = Arc::new(paths);
    cache.insert(root.to_path_buf(), (modified, paths.clone()));
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ImportUsbTracks, ImportUsbTracksInput, ReadUsbLibrary, devices::DeviceInput};

    /// A real stick's `PIONEER` folder copied to `.re/fixtures/` (never
    /// committed, no audio); skipped when absent.
    #[test]
    fn finds_rekordbox_artwork_on_a_real_stick_if_present() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.re/fixtures");
        let Some(stick) = std::fs::read_dir(&root).ok().and_then(|d| {
            d.flatten()
                .map(|e| e.path())
                .find(|p| p.join("PIONEER/Artwork").is_dir())
        }) else {
            return;
        };
        let mut ctx = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
        let path = stick.display().to_string();
        let lib = ReadUsbLibrary::run(&mut ctx, DeviceInput { path: path.clone() }).unwrap();
        let track_ids = lib.tracks.iter().map(|t| t.id as u32).collect();
        let ids = ImportUsbTracks::run(&mut ctx, ImportUsbTracksInput { path, track_ids })
            .unwrap()
            .track_ids;
        let found = ids
            .into_iter()
            .filter(|&track_id| {
                let art = GetArtwork::run(&mut ctx, GetArtworkInput { track_id }).unwrap();
                art.data_base64.is_some_and(|d| d.starts_with("/9j/")) // JPEG
            })
            .count();
        assert!(found > 0, "no artwork found on {}", stick.display());
        eprintln!("{found} tracks with artwork");
    }
}

pub struct FindTracksWithoutArtwork;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FindTracksWithoutArtworkInput {
    /// Only this playlist's tracks; default the whole collection.
    pub playlist_id: Option<i64>,
    /// At most this many groups, default 200.
    pub limit: Option<u32>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ArtworkGroup {
    pub artist: Option<String>,
    /// Null for tracks without an album: each is its own group.
    pub album: Option<String>,
    pub track_ids: Vec<TrackId>,
    pub titles: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FindTracksWithoutArtworkOutput {
    /// Tracks without artwork, an album's tracks together (one lookup each),
    /// biggest groups first.
    pub groups: Vec<ArtworkGroup>,
    /// Tracks without artwork in all, including groups past the limit.
    pub tracks_without: u32,
    pub scanned: u32,
    /// Tracks whose audio file couldn't be read.
    pub unreadable: Vec<TrackId>,
}

impl Command for FindTracksWithoutArtwork {
    const NAME: &'static str = "find_tracks_without_artwork";
    const DESCRIPTION: &'static str = "Finds tracks whose audio files have no artwork, by reading each file's tags, and groups them by album so one artwork lookup covers a whole album. Singles are their own group. Then find an image, download it to a file, and call set_artwork (or stage it with stage_changes for review).";
    const EFFECT: Effect = Effect::Read;
    type Input = FindTracksWithoutArtworkInput;
    type Output = FindTracksWithoutArtworkOutput;

    fn run(
        ctx: &mut Context,
        input: FindTracksWithoutArtworkInput,
    ) -> Result<FindTracksWithoutArtworkOutput> {
        let tracks: Vec<tuneox_core::Track> = match input.playlist_id {
            Some(id) => ctx
                .library
                .playlist_tracks(id)?
                .into_iter()
                .filter_map(|t| ctx.library.track(t).ok().flatten())
                .collect(),
            None => {
                let mut all = Vec::new();
                loop {
                    let page = ctx.library.tracks(all.len() as u32, 1000)?;
                    if page.is_empty() {
                        break;
                    }
                    all.extend(page);
                }
                all
            }
        };
        let total = tracks.len() as u64;
        // (album, artist, track for a single) → its group.
        type Release = (Option<String>, Option<String>, Option<TrackId>);
        let mut groups: HashMap<Release, ArtworkGroup> = HashMap::new();
        let mut out = FindTracksWithoutArtworkOutput {
            groups: Vec::new(),
            tracks_without: 0,
            scanned: 0,
            unreadable: Vec::new(),
        };
        for (i, track) in tracks.into_iter().enumerate() {
            ctx.progress("Checking artwork", i as u64, total);
            out.scanned += 1;
            match crate::file_tags::has_artwork(Path::new(&track.info.path)) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(_) => {
                    out.unreadable.push(track.id);
                    continue;
                }
            }
            out.tracks_without += 1;
            let album = track.info.album.clone().filter(|a| !a.trim().is_empty());
            // Same album and artist: one release. No album: the track alone.
            let key = (
                album.clone(),
                album.as_ref().and(track.info.artist.clone()),
                album.is_none().then_some(track.id),
            );
            let group = groups.entry(key).or_insert_with(|| ArtworkGroup {
                artist: track.info.artist.clone(),
                album,
                track_ids: Vec::new(),
                titles: Vec::new(),
            });
            group.track_ids.push(track.id);
            group.titles.push(track.info.title);
        }
        out.groups = groups.into_values().collect();
        out.groups.sort_by(|a, b| {
            b.track_ids
                .len()
                .cmp(&a.track_ids.len())
                .then(a.track_ids[0].cmp(&b.track_ids[0]))
        });
        out.groups.truncate(input.limit.unwrap_or(200) as usize);
        Ok(out)
    }
}

pub struct SetArtwork;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetArtworkInput {
    /// Tracks to give this artwork, e.g. every track on an album.
    pub ids: Vec<TrackId>,
    /// A JPEG or PNG on disk, at least 300 px and roughly square.
    pub image_path: String,
    /// Check the image and report what would change, touching no file.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SetArtworkOutput {
    pub dry_run: bool,
    pub width: u32,
    pub height: u32,
    /// Below 500 px: players show it, but it's soft on big screens.
    pub small: bool,
    /// With dry_run: the image, 200 px, as a data URI, for a reviewer.
    pub preview: Option<String>,
    /// Tracks given the artwork (or that would be).
    pub track_ids: Vec<TrackId>,
    /// Of those, tracks whose own front cover it replaced; undo puts it back.
    pub replaced: Vec<TrackId>,
    pub failed: Vec<crate::file_tags::FileFailure>,
}

/// The smallest artwork accepted, and the size below which it's flagged.
const MIN_SIDE: u32 = 300;
const GOOD_SIDE: u32 = 500;

impl Command for SetArtwork {
    const NAME: &'static str = "set_artwork";
    const DESCRIPTION: &'static str = "Embeds an image file as the front cover of tracks' audio files, so TuneOx, other apps and (after export) players show it. The image must be a JPEG or PNG, at least 300 px on its short side and roughly square; under 500 px is flagged as small. Any front cover it replaces is kept, so undo puts it back. Nothing else in the files changes. Preview with dry_run.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetArtworkInput;
    type Output = SetArtworkOutput;

    fn run(ctx: &mut Context, input: SetArtworkInput) -> Result<SetArtworkOutput> {
        let data = std::fs::read(&input.image_path)
            .map_err(|e| Error::InvalidInput(format!("{}: {e}", input.image_path)))?;
        let kind = crate::file_tags::image_kind(&data)?;
        let info = match kind {
            lofty::picture::MimeType::Png => lofty::picture::PictureInformation::from_png(&data),
            _ => lofty::picture::PictureInformation::from_jpeg(&data),
        }
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", input.image_path)))?;
        let (short, long) = (info.width.min(info.height), info.width.max(info.height));
        if short < MIN_SIDE {
            return Err(Error::InvalidInput(format!(
                "the image is {}×{}; artwork needs at least {MIN_SIDE} px on each side",
                info.width, info.height
            )));
        }
        if long * 4 > short * 5 {
            return Err(Error::InvalidInput(format!(
                "the image is {}×{}; artwork should be roughly square",
                info.width, info.height
            )));
        }
        // Kept by TuneOx, so redo still works after the download is deleted.
        let kept = if input.dry_run {
            input.image_path.clone()
        } else {
            keep_image(ctx, &data, &kind)?
        };
        let mut out = SetArtworkOutput {
            dry_run: input.dry_run,
            width: info.width,
            height: info.height,
            small: short < GOOD_SIDE,
            preview: input
                .dry_run
                .then(|| image::load_from_memory(&data).ok())
                .flatten()
                .and_then(|i| square_jpeg(&i, 200))
                .map(|j| format!("data:image/jpeg;base64,{}", STANDARD.encode(j))),
            track_ids: Vec::new(),
            replaced: Vec::new(),
            failed: Vec::new(),
        };
        let total = input.ids.len() as u64;
        for (i, &id) in input.ids.iter().enumerate() {
            ctx.progress("Setting artwork", i as u64, total);
            let outcome = (|| -> Result<bool> {
                let track = ctx
                    .library
                    .track(id)?
                    .ok_or_else(|| Error::NotFound(format!("track {id}")))?;
                let path = Path::new(&track.info.path);
                use crate::file_tags::{Field, Values, read, write};
                if input.dry_run {
                    return Ok(read(path, &[Field::Artwork])?[&Field::Artwork].is_some());
                }
                let after: Values = [(Field::Artwork, Some(format!("file:{kept}")))].into();
                let before = write(path, &after)?;
                ctx.library.note_file_write(
                    id,
                    &track.info.path,
                    &serde_json::to_string(&before).expect("values serialize"),
                    &serde_json::to_string(&after).expect("values serialize"),
                )?;
                Ok(before[&Field::Artwork].is_some())
            })();
            match outcome {
                Ok(replaced) => {
                    out.track_ids.push(id);
                    if replaced {
                        out.replaced.push(id);
                    }
                }
                Err(e) => out.failed.push(crate::file_tags::FileFailure {
                    track_id: id,
                    error: e.to_string(),
                }),
            }
        }
        Ok(out)
    }
}

/// The image's centre, square, `px` wide, as a JPEG.
pub(crate) fn square_jpeg(image: &image::DynamicImage, px: u32) -> Option<Vec<u8>> {
    let side = image.width().min(image.height());
    let square = image.crop_imm(
        (image.width() - side) / 2,
        (image.height() - side) / 2,
        side,
        side,
    );
    let rgb = square
        .resize_exact(px, px, image::imageops::FilterType::Lanczos3)
        .to_rgb8();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&rgb)
        .ok()?;
    Some(jpeg)
}

/// Copies artwork into TuneOx's `artwork` folder beside the library, named
/// by its content so an album's tracks share one copy. Returns its path.
pub(crate) fn keep_image(
    ctx: &Context,
    data: &[u8],
    kind: &lofty::picture::MimeType,
) -> Result<String> {
    use std::hash::{Hash, Hasher};
    let Some(dir) = ctx.library_path.as_ref().and_then(|p| p.parent()) else {
        // A library in memory (tests): keep nothing, use a temporary copy.
        let path = std::env::temp_dir().join(format!("tuneox-artwork-{}", std::process::id()));
        std::fs::write(&path, data)?;
        return Ok(path.display().to_string());
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut hasher);
    let ext = if *kind == lofty::picture::MimeType::Png {
        "png"
    } else {
        "jpg"
    };
    let dir = dir.join("artwork");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{:016x}-{}.{ext}", hasher.finish(), data.len()));
    if !path.exists() {
        std::fs::write(&path, data)?;
    }
    Ok(path.display().to_string())
}
