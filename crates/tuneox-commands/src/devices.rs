//! USB sticks exported by rekordbox: find them, browse them, and bring a
//! track into the library so a deck can play it.
//!
//! Sticks are only read here. Browsing reads both libraries a stick can
//! hold and shows them as one: the Device Library
//! (`PIONEER/rekordbox/export.pdb`, rekordbox 5 to 7) and OneLibrary
//! (`PIONEER/rekordbox/exportLibrary.db`, encrypted, for newer players).

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{Cue, FileType, MusicalKey, Track, TrackColor, TrackId, TrackInfo};
use tuneox_pioneer::anlz::{AnlzCue, AnlzFile};
use tuneox_pioneer::onelibrary;
use tuneox_pioneer::pdb::{self, PdbTrack};

use crate::{Command, Context, Effect, Error, NoInput, Result};

pub(crate) const DEVICE_LIBRARY: &str = "PIONEER/rekordbox/export.pdb";
const ONELIBRARY: &str = "PIONEER/rekordbox/exportLibrary.db";

#[derive(Debug, Serialize, JsonSchema)]
pub struct Device {
    /// The volume's name, e.g. `WALTER`.
    pub name: String,
    /// Where it's mounted.
    pub path: String,
    /// Has a Device Library (`export.pdb`), which TuneOx can browse.
    pub device_library: bool,
    /// Has a OneLibrary (`exportLibrary.db`).
    pub onelibrary: bool,
    /// Last written by TuneOx's export (has `PIONEER/TuneOx/stick.json`).
    pub tuneox: bool,
    /// This build of TuneOx can write OneLibrary (for newer players).
    pub onelibrary_writable: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ListDevicesOutput {
    pub devices: Vec<Device>,
}

pub struct ListDevices;

impl Command for ListDevices {
    const NAME: &'static str = "list_devices";
    const DESCRIPTION: &'static str = "Lists mounted drives such as USB sticks for CDJs and XDJs, saying which already hold a library (Device Library, OneLibrary) and which TuneOx last exported to. Drives without a library can be exported to with export_usb.";
    const EFFECT: Effect = Effect::Read;
    type Input = NoInput;
    type Output = ListDevicesOutput;

    fn run(_: &mut Context, _: NoInput) -> Result<ListDevicesOutput> {
        let mut devices: Vec<Device> = mount_points()
            .into_iter()
            // Skip links such as macOS's `/Volumes/Macintosh HD` → `/`.
            .filter(|p| p.is_dir() && !p.is_symlink())
            .map(|p| Device {
                name: p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.display().to_string()),
                device_library: p.join(DEVICE_LIBRARY).is_file(),
                onelibrary: p.join(ONELIBRARY).is_file(),
                tuneox: p.join("PIONEER/TuneOx/stick.json").is_file(),
                onelibrary_writable: crate::export_usb::onelibrary_writable(),
                path: p.display().to_string(),
            })
            .collect();
        devices.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(ListDevicesOutput { devices })
    }
}

/// Where removable drives get mounted.
pub(crate) fn mount_points() -> Vec<PathBuf> {
    let roots: Vec<PathBuf> = if cfg!(target_os = "macos") {
        vec!["/Volumes".into()]
    } else if cfg!(windows) {
        return ('D'..='Z')
            .map(|d| PathBuf::from(format!("{d}:\\")))
            .filter(|p| p.exists())
            .collect();
    } else {
        let user = std::env::var("USER").unwrap_or_default();
        vec![
            format!("/media/{user}").into(),
            format!("/run/media/{user}").into(),
            "/media".into(),
            "/mnt".into(),
        ]
    };
    roots
        .iter()
        .filter_map(|r| std::fs::read_dir(r).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect()
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeviceInput {
    /// The stick's mount path, from `list_devices`.
    pub path: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct UsbPlaylist {
    /// The playlist's ID on the stick.
    pub id: u32,
    /// `None` at the top level.
    pub parent_id: Option<u32>,
    pub name: String,
    pub is_folder: bool,
    /// Stick track IDs, in playlist order.
    pub track_ids: Vec<u32>,
    pub format: UsbFormat,
}

/// Which of the stick's two libraries something is in. Only playlists in
/// the Device Library can be edited for now.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UsbFormat {
    /// Both libraries, the same.
    Both,
    /// Only `export.pdb` (older players).
    DeviceLibrary,
    /// Only `exportLibrary.db` (newer players: CDJ-3000 3.30+, XDJ-AZ,
    /// OPUS-QUAD, OMNIS-DUO).
    OneLibrary,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ReadUsbLibraryOutput {
    pub name: String,
    /// Tracks on the stick. `id` is the stick's own track ID, not a library
    /// ID; use `import_usb_tracks` to get library IDs for the decks.
    pub tracks: Vec<Track>,
    pub playlists: Vec<UsbPlaylist>,
    /// Play history the players recorded on the stick, oldest first.
    pub histories: Vec<UsbHistory>,
    /// Stick track IDs that have a cover in the stick's library, the one
    /// players show. The rest show none, whatever their audio files hold.
    pub with_artwork: Vec<u32>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct UsbHistory {
    pub id: u32,
    /// As the player named it, e.g. "HISTORY 001".
    pub name: String,
    /// Stick track IDs, in play order.
    pub track_ids: Vec<u32>,
    pub format: UsbFormat,
}

pub struct ReadUsbLibrary;

impl Command for ReadUsbLibrary {
    const NAME: &'static str = "read_usb_library";
    const DESCRIPTION: &'static str = "Reads the tracks, playlists and play history on a rekordbox USB stick (its Device Library) without changing the stick or the TuneOx library. with_artwork lists the tracks whose cover players show.";
    const EFFECT: Effect = Effect::Read;
    type Input = DeviceInput;
    type Output = ReadUsbLibraryOutput;

    fn run(_: &mut Context, input: DeviceInput) -> Result<ReadUsbLibraryOutput> {
        let root = Path::new(&input.path);
        let onelibrary::Merged {
            library: lib,
            playlists: in_pl,
            histories: in_h,
        } = read_both(root)?;
        let format = |m: &std::collections::HashMap<u32, onelibrary::Found>, id| match m.get(&id) {
            Some(onelibrary::Found::OneLibrary) => UsbFormat::OneLibrary,
            Some(onelibrary::Found::DeviceLibrary) => UsbFormat::DeviceLibrary,
            _ => UsbFormat::Both,
        };
        Ok(ReadUsbLibraryOutput {
            name: root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            tracks: lib
                .tracks
                .iter()
                .map(|t| Track {
                    id: t.id as TrackId,
                    info: track_info(root, t),
                })
                .collect(),
            with_artwork: lib
                .tracks
                .iter()
                .filter(|t| t.artwork_path.is_some())
                .map(|t| t.id)
                .collect(),
            playlists: lib
                .playlists
                .into_iter()
                .map(|p| UsbPlaylist {
                    format: format(&in_pl, p.id),
                    id: p.id,
                    parent_id: (p.parent_id != 0).then_some(p.parent_id),
                    name: p.name,
                    is_folder: p.is_folder,
                    track_ids: p.track_ids,
                })
                .collect(),
            histories: lib
                .histories
                .into_iter()
                .map(|h| UsbHistory {
                    format: format(&in_h, h.id),
                    id: h.id,
                    name: h.name,
                    track_ids: h.track_ids,
                })
                .collect(),
        })
    }
}

fn read_anlz(path: &Path) -> Option<AnlzFile> {
    std::fs::read(path)
        .ok()
        .and_then(|b| AnlzFile::parse(b).ok())
}

/// The cues in a track's analysis files, given the path of its `.DAT`:
/// `.EXT` has all hot cues with comments, `.DAT` only A–C.
pub(crate) fn cues_at(dat: &Path) -> Vec<Cue> {
    read_anlz(&dat.with_extension("EXT"))
        .and_then(|a| a.cues().ok())
        .filter(|c| !c.is_empty())
        .or_else(|| read_anlz(dat).and_then(|a| a.cues().ok()))
        .unwrap_or_default()
        .into_iter()
        .map(|c| Cue {
            hot_cue: (1..=8).contains(&c.hot_cue).then(|| c.hot_cue as u8 - 1),
            start_us: c.time_ms as i64 * 1000,
            end_us: c.loop_end_ms.map(|e| e as i64 * 1000),
            color: c.color,
            comment: c.comment,
            active_loop: false,
        })
        .collect()
}

/// A library cue as an analysis file stores it; `None` for hot cues past H,
/// which players don't have.
pub(crate) fn anlz_cue(c: &Cue) -> Option<AnlzCue> {
    Some(AnlzCue {
        hot_cue: match c.hot_cue {
            Some(h @ 0..=7) => h as u32 + 1,
            Some(_) => return None,
            None => 0,
        },
        time_ms: (c.start_us / 1000).max(0) as u32,
        loop_end_ms: c.end_us.map(|e| (e / 1000).max(0) as u32),
        comment: c.comment.clone(),
        color: c.color,
    })
}

pub(crate) fn read_stick(root: &Path) -> Result<pdb::DeviceLibrary> {
    read_both(root).map(|m| m.library)
}

/// Reads both libraries on a stick and merges them into one view: the
/// Device Library (`export.pdb`, older players) and OneLibrary
/// (`exportLibrary.db`, newer players). Either may be missing; OneLibrary is
/// skipped (with a log line) when this build has no key for it or it won't
/// open, as long as there's a Device Library to show.
pub(crate) fn read_both(root: &Path) -> Result<onelibrary::Merged> {
    let pdb_file = root.join(DEVICE_LIBRARY);
    let one_file = root.join(ONELIBRARY);
    let device = pdb_file
        .is_file()
        .then(|| pdb::read(&pdb_file))
        .transpose()
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", pdb_file.display())))?;
    let one = match one_file.is_file().then(|| onelibrary::read(&one_file)) {
        Some(Ok(lib)) => Some(lib),
        Some(Err(e)) if device.is_some() => {
            eprintln!(
                "{}: {e}; showing the Device Library only",
                one_file.display()
            );
            None
        }
        Some(Err(e)) => return Err(Error::InvalidInput(format!("{}: {e}", one_file.display()))),
        None => None,
    };
    if device.is_none() && one.is_none() {
        return Err(Error::NotFound(format!(
            "{} (no rekordbox library on this drive)",
            root.display()
        )));
    }
    Ok(onelibrary::merge(
        device.unwrap_or_default(),
        one.unwrap_or_default(),
    ))
}

/// A path stored on the stick (`/Contents/…`) as a path on this computer.
pub(crate) fn on_stick(root: &Path, stored: &str) -> PathBuf {
    root.join(stored.trim_start_matches('/'))
}

pub(crate) fn track_info(root: &Path, t: &PdbTrack) -> TrackInfo {
    let path = on_stick(root, &t.path).display().to_string();
    TrackInfo {
        file_type: FileType::from_extension(&path),
        path,
        title: t.title.clone(),
        artist: t.artist.clone(),
        album: t.album.clone(),
        genre: t.genre.clone(),
        label: t.label.clone(),
        remixer: t.remixer.clone(),
        // ponytail: the stick reader skips export.pdb's composer column; read it if stick composers matter.
        composer: None,
        comment: t.comment.clone(),
        key: t.key.as_deref().and_then(MusicalKey::parse),
        bpm: t.bpm,
        duration_secs: (t.duration_secs > 0).then_some(t.duration_secs as f64),
        rating: t.rating.min(5),
        color: (1..=8)
            .contains(&t.color)
            .then(|| TrackColor::ALL[t.color as usize - 1]),
        sample_rate: (t.sample_rate > 0).then_some(t.sample_rate),
        bit_depth: (t.bit_depth > 0).then_some(t.bit_depth),
        bitrate: (t.bitrate > 0).then_some(t.bitrate),
        file_size: (t.file_size > 0).then_some(t.file_size as u64),
        play_count: t.play_count as u32,
        year: (t.year > 0).then_some(t.year),
        track_number: (t.track_number > 0).then_some(t.track_number),
        date_added: t.date_added.clone(),
        auto_gain_db: None,
        analysis_locked: false,
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportUsbTracksInput {
    /// The stick's mount path, from `list_devices`.
    pub path: String,
    /// Stick track IDs, from `read_usb_library`.
    pub track_ids: Vec<u32>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ImportUsbTracksOutput {
    /// Library track IDs, in the order asked for.
    pub track_ids: Vec<TrackId>,
}

pub struct ImportUsbTracks;

impl Command for ImportUsbTracks {
    const NAME: &'static str = "import_usb_tracks";
    const DESCRIPTION: &'static str = "Adds tracks from a rekordbox USB stick to the TuneOx library, with their beat grids, cues and waveforms from the stick's analysis files, and returns their library IDs (for deck_load). The audio stays on the stick; the stick is never written. Importing a track again updates it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ImportUsbTracksInput;
    type Output = ImportUsbTracksOutput;

    fn run(ctx: &mut Context, input: ImportUsbTracksInput) -> Result<ImportUsbTracksOutput> {
        let root = Path::new(&input.path);
        let lib = read_stick(root)?;
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let import = ctx.library.import("usb", &name)?;
        let mut ids = Vec::with_capacity(input.track_ids.len());
        let mut tracks = Vec::with_capacity(input.track_ids.len());
        for id in input.track_ids {
            let t = lib
                .tracks
                .iter()
                .find(|t| t.id == id)
                .ok_or_else(|| Error::NotFound(format!("track {id} on {name}")))?;
            let dat = t.analysis_path.as_deref().map(|p| on_stick(root, p));
            let dir = dat
                .as_ref()
                .and_then(|p| p.parent())
                .map(|d| d.display().to_string());
            // Keyed by the file's path on the stick: track IDs are renumbered
            // by every export, so an ID can name another song next time.
            let track = import
                .upsert_track(&t.path, &track_info(root, t), dir.as_deref())?
                .id;
            if let Some(dat) = dat {
                if let Some(grid) = read_anlz(&dat)
                    .and_then(|a| a.beat_grid().ok().flatten())
                    .filter(|g| !g.beats.is_empty())
                {
                    import.set_beat_grid(track, &grid)?;
                }
                let cues: Vec<_> = cues_at(&dat).into_iter().map(|c| (c, None)).collect();
                import.replace_cues(track, &cues)?;
            }
            ids.push(track);
            tracks.push((t, track));
        }
        import.commit()?;
        crate::stick_edits::take_player_changes(ctx, root, &tracks)?;
        Ok(ImportUsbTracksOutput { track_ids: ids })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CopyUsbTracksInput {
    /// The stick's mount path, from `list_devices`.
    pub path: String,
    /// Library IDs of tracks on that stick (from `import_usb_tracks`).
    pub track_ids: Vec<TrackId>,
    /// Where the copies go; default `Imported from <stick>` in TuneOx's music folder (`~/Music/TuneOx`).
    #[serde(default)]
    pub folder: Option<String>,
}

pub struct CopyUsbTracks;

impl Command for CopyUsbTracks {
    const NAME: &'static str = "copy_usb_tracks";
    const DESCRIPTION: &'static str = "Copies tracks from a USB stick to this Mac and adds them to the collection with their beat grids and cues, so they stay after the stick is unplugged. Returns their collection IDs, in order. A track copied before is reused.";
    const EFFECT: Effect = Effect::Edit;
    type Input = CopyUsbTracksInput;
    type Output = ImportUsbTracksOutput;

    fn run(ctx: &mut Context, input: CopyUsbTracksInput) -> Result<ImportUsbTracksOutput> {
        let root = Path::new(&input.path);
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let folder = input
            .folder
            .map(PathBuf::from)
            .or_else(|| {
                let music = ctx.music_folder.as_ref()?;
                Some(music.join(format!("Imported from {name}")))
            })
            .ok_or_else(|| Error::InvalidInput("there's no Music folder to copy to".into()))?;
        let mut copies = Vec::new();
        for (n, &id) in input.track_ids.iter().enumerate() {
            ctx.progress("copying tracks", n as u64, input.track_ids.len() as u64);
            let t = ctx
                .library
                .track(id)?
                .ok_or_else(|| Error::NotFound(format!("track {id}")))?;
            let dest = match Path::new(&t.info.path).strip_prefix(root) {
                Ok(rel) => {
                    let dest = folder.join(rel);
                    if !dest.is_file() {
                        crate::add_files::copy_atomic(Path::new(&t.info.path), &dest)?;
                    }
                    dest
                }
                // Copied off the stick before (the stick track's library
                // track points at the copy): used where it is.
                Err(_) if Path::new(&t.info.path).is_file() => PathBuf::from(&t.info.path),
                Err(_) => {
                    return Err(Error::InvalidInput(format!(
                        "{} isn't on {name}",
                        t.info.path
                    )));
                }
            };
            let analysis = ctx.library.analysis_dir(id)?;
            copies.push((
                t,
                dest,
                ctx.library.cues(id)?,
                ctx.library.beat_grid(id)?,
                analysis,
            ));
        }
        let import = ctx.library.import("files", "local")?;
        let today = import.today()?;
        let mut ids = Vec::with_capacity(copies.len());
        let mut analysed = Vec::new();
        for (t, dest, cues, grid, analysis) in copies {
            let path = dest.display().to_string();
            let info = TrackInfo {
                path: path.clone(),
                date_added: Some(today.clone()),
                ..t.info
            };
            let id = import.upsert_track(&path, &info, None)?.id;
            if let Some(grid) = grid {
                import.set_beat_grid(id, &grid)?;
            }
            let cues: Vec<_> = cues.into_iter().map(|c| (c, None)).collect();
            import.replace_cues(id, &cues)?;
            analysed.extend(analysis.map(|a| (id, a)));
            ids.push(id);
        }
        import.commit()?;
        // The stick's analysis comes too, so the copy keeps its waveforms
        // once the stick is gone.
        for (id, dir) in analysed {
            crate::stick_home::keep_analysis_of(ctx, id, Path::new(&dir))?;
        }
        Ok(ImportUsbTracksOutput { track_ids: ids })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real stick copied to `.re/fixtures/` (never committed); skipped when absent.
    #[test]
    fn real_sticks_show_both_libraries_as_one() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.re/fixtures");
        let Ok(dir) = std::fs::read_dir(&root) else {
            return;
        };
        let mut ctx = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
        for stick in dir.flatten().map(|e| e.path()) {
            let Ok(out) = ReadUsbLibrary::run(
                &mut ctx,
                DeviceInput {
                    path: stick.display().to_string(),
                },
            ) else {
                continue;
            };
            let ids: std::collections::HashSet<_> =
                out.tracks.iter().map(|t| t.id as u32).collect();
            let paths: std::collections::HashSet<_> =
                out.tracks.iter().map(|t| &t.info.path).collect();
            assert_eq!(ids.len(), out.tracks.len(), "{}", stick.display());
            assert_eq!(
                paths.len(),
                out.tracks.len(),
                "one track per file: {}",
                stick.display()
            );
            for l in out
                .playlists
                .iter()
                .map(|p| &p.track_ids)
                .chain(out.histories.iter().map(|h| &h.track_ids))
            {
                assert!(l.iter().all(|t| ids.contains(t)), "{}", stick.display());
            }
            let count =
                |f: fn(&UsbFormat) -> bool| out.playlists.iter().filter(|p| f(&p.format)).count();
            eprintln!(
                "{}: {} tracks, playlists both/old-only/new-only {}/{}/{}, {} histories",
                out.name,
                out.tracks.len(),
                count(|f| matches!(f, UsbFormat::Both)),
                count(|f| matches!(f, UsbFormat::DeviceLibrary)),
                count(|f| matches!(f, UsbFormat::OneLibrary)),
                out.histories.len()
            );
        }
    }

    #[test]
    fn browses_and_imports_a_real_stick_if_present() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.re/fixtures");
        let Some(stick) = std::fs::read_dir(&root).ok().and_then(|d| {
            d.flatten()
                .map(|e| e.path())
                .find(|p| p.join(DEVICE_LIBRARY).is_file())
        }) else {
            return;
        };
        let mut ctx = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
        let path = stick.display().to_string();
        let out = ReadUsbLibrary::run(&mut ctx, DeviceInput { path: path.clone() }).unwrap();
        assert!(!out.tracks.is_empty());
        assert!(out.tracks[0].info.path.starts_with(&path));
        let first = out.tracks[0].id as u32;
        let ids: Vec<TrackId> = serde_json::from_value(
            crate::run_json(
                &mut ctx,
                "import_usb_tracks",
                serde_json::json!({ "path": path, "track_ids": [first, first] }),
            )
            .unwrap()["track_ids"]
                .clone(),
        )
        .unwrap();
        assert!(
            ctx.library.edits(20).unwrap().is_empty(),
            "opening a stick isn't an edit to undo"
        );
        assert_eq!(
            ids[0], ids[1],
            "importing twice updates instead of duplicating"
        );
        let track = ctx.library.track(ids[0]).unwrap().unwrap();
        assert_eq!(track.info.title, out.tracks[0].info.title);
        assert!(
            ImportUsbTracks::run(
                &mut ctx,
                ImportUsbTracksInput {
                    path,
                    track_ids: vec![u32::MAX],
                },
            )
            .is_err()
        );
    }

    #[test]
    fn a_drive_without_an_export_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
        let err = ReadUsbLibrary::run(
            &mut ctx,
            DeviceInput {
                path: dir.path().display().to_string(),
            },
        )
        .unwrap_err();
        assert!(matches!(err, Error::NotFound(_)));
    }
}
