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
