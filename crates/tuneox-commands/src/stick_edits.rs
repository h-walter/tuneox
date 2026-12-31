//! Edits to a stick's tracks, saved on the stick: cues, beat grid, tags and
//! BPM set in TuneOx on a track opened from a stick go into the stick's
//! analysis files and both its libraries, as edits made on a player do. The
//! next export brings them home to the collection's copy (`stick_home`,
//! `stick_cues`). The audio files aren't changed: players read tags from
//! the stick's library.
//!
//! `PIONEER/TuneOx/edits.json` records what each edited track was left as.
//! When the stick is opened again a track that still matches keeps TuneOx's
//! library copy; one that doesn't was changed on a player since, and the
//! stick's values win.
//! ponytail: one record per stick, so two Macs editing the same track keep
//! the one saved last; record the library's ID too if that happens.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{BeatGrid, Cue, TrackId};
use tuneox_pioneer::anlz::{AnlzCue, AnlzFile};
use tuneox_pioneer::pdb::PdbTrack;
use tuneox_pioneer::{onelibrary, pdb_patch};

use crate::devices::{anlz_cue, cues_at, read_stick, track_info};
use crate::export_usb::{
    REKORDBOX_DIR, marked_broken, on_stick, own_analysis, pdb_track, remove_apple_double,
    write_atomic,
};
use crate::stick_manifest::{self, fnv, tag_hash};
use crate::{Command, Context, Effect, Error, Result};

const RECORD: &str = "PIONEER/TuneOx/edits.json";

/// What a save left on the stick for one track, as hashes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Saved {
    cues: u64,
    grid: Option<u64>,
    tags: u64,
    /// A save has changed the track's beat grid.
    #[serde(default)]
    pub grid_changed: bool,
}

/// By the track's audio path on the stick.
pub(crate) fn saved(root: &Path) -> BTreeMap<String, Saved> {
    std::fs::read(root.join(RECORD))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn state(root: &Path, t: &PdbTrack) -> Saved {
    let dat = t.analysis_path.as_deref().map(|p| on_stick(root, p));
    Saved {
        cues: cue_hash(&dat.as_deref().map(cues_at).unwrap_or_default()),
        grid: dat.as_deref().and_then(grid_at).map(|g| grid_hash(&g)),
        tags: tag_hash(t),
        grid_changed: false,
    }
}

fn cue_hash(cues: &[Cue]) -> u64 {
    fnv(&serde_json::to_vec(cues).expect("cues serialize"))
}

/// A grid's hash at the milliseconds analysis files keep.
pub(crate) fn grid_hash(g: &BeatGrid) -> u64 {
    fnv(&in_ms(g).to_bytes())
}

fn in_ms(g: &BeatGrid) -> BeatGrid {
    let mut g = g.clone();
    for b in &mut g.beats {
        b.time_us = b.time_us.max(0) / 1000 * 1000;
    }
    g
}

/// The beat grid in a `.DAT`.
pub(crate) fn grid_at(dat: &Path) -> Option<BeatGrid> {
    let grid = parse(dat)?.beat_grid().ok()?;
    grid.filter(|g| !g.beats.is_empty())
}

fn parse(path: &Path) -> Option<AnlzFile> {
    AnlzFile::parse(std::fs::read(path).ok()?).ok()
}

/// The library's `grid` when it isn't the one in the `.DAT` already
/// (`there`), and whether beat numbers (which phrases count in) still mean
/// the same beats.
/// ponytail: phrases are dropped from the copy when they don't; renumber
/// them onto the new grid if players' phrase display is missed.
pub(crate) fn changed_grid<'a>(
    grid: Option<&'a BeatGrid>,
    there: Option<&BeatGrid>,
) -> Option<(&'a BeatGrid, bool)> {
    let grid = grid.filter(|g| !g.beats.is_empty())?;
    let Some(there) = there.filter(|g| !g.beats.is_empty()) else {
        return Some((grid, false));
    };
    if grid_hash(grid) == grid_hash(there) {
        return None;
    }
    let near = |a: &BeatGrid, b: &BeatGrid| {
        let close = |x: &tuneox_core::Beat, y: &tuneox_core::Beat| {
            let half_beat = 3_000_000_000 / y.bpm_centi.max(1) as i64;
            (x.time_us - y.time_us).abs() < half_beat
        };
        a.beats.len() == b.beats.len()
            && close(&a.beats[0], &b.beats[0])
            && close(a.beats.last().unwrap(), b.beats.last().unwrap())
    };
    Some((grid, near(grid, there)))
}

/// An analysis file's bytes with the library's cues, and its grid if that
/// changed.
pub(crate) fn rewritten(
    file: &AnlzFile,
    audio: &str,
    cues: &[AnlzCue],
    grid: Option<(&BeatGrid, bool)>,
) -> Vec<u8> {
    match grid {
        Some((g, same_beats)) => file.with_path_cues_and_grid(audio, cues, g, same_beats),
        None => file.with_path_and_cues(audio, cues),
    }
}

/// The stick a file is on: the nearest folder above it with a rekordbox
/// library.
fn stick_of(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .find(|d| {
            let dir = d.join(REKORDBOX_DIR);
            dir.join("export.pdb").is_file() || dir.join("exportLibrary.db").is_file()
        })
        .map(Path::to_path_buf)
}

/// `to` with `from`'s tags, BPM and analysis path: what a save changes.
pub(crate) fn carry_tags(to: &mut PdbTrack, from: &PdbTrack) {
    let PdbTrack {
        title,
        artist,
        album,
        genre,
        label,
        remixer,
        key,
        comment,
        bpm,
        rating,
        color,
        year,
        track_number,
        analysis_path,
        ..
    } = from.clone();
    *to = PdbTrack {
        title,
        artist,
        album,
        genre,
        label,
        remixer,
        key,
        comment,
        bpm,
        rating,
        color,
        year,
        track_number,
        analysis_path,
        ..to.clone()
    };
}

/// The stick's row with the tags the library has differently. Fields equal
/// on both sides keep the stick's own spelling (a key as `8A`, say).
fn edited_row(root: &Path, t: &PdbTrack, track: &tuneox_core::Track) -> PdbTrack {
    let (there, here) = (track_info(root, t), &track.info);
    let new = pdb_track(t.id, track, t.path.clone(), None);
    let blank = |s: &Option<String>| s.as_deref().unwrap_or("").trim().to_string();
    let mut row = t.clone();
    if here.title != there.title {
        row.title = new.title;
    }
    for (to, value, was, now) in [
        (&mut row.artist, new.artist, &there.artist, &here.artist),
        (&mut row.album, new.album, &there.album, &here.album),
        (&mut row.genre, new.genre, &there.genre, &here.genre),
        (&mut row.label, new.label, &there.label, &here.label),
        (&mut row.remixer, new.remixer, &there.remixer, &here.remixer),
        (&mut row.comment, new.comment, &there.comment, &here.comment),
    ] {
        if blank(was) != blank(now) {
            *to = value.filter(|v| !v.trim().is_empty());
        }
    }
    if here.key != there.key {
        row.key = new.key;
    }
    if here.bpm.map(|b| (b * 100.0).round()) != there.bpm.map(|b| (b * 100.0).round()) {
        row.bpm = new.bpm;
    }
    if here.rating.min(5) != there.rating {
        row.rating = new.rating;
    }
    if here.color != there.color {
        row.color = new.color;
    }
    if here.year != there.year {
        row.year = new.year;
    }
    if here.track_number != there.track_number {
        row.track_number = new.track_number;
    }
    row
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveToStickInput {
    /// Library IDs of tracks on a stick (from `import_usb_tracks`). Others
    /// are skipped.
    pub track_ids: Vec<TrackId>,
}

#[derive(Debug, Default, Serialize, JsonSchema)]
pub struct SaveToStickOutput {
    /// Tracks whose cues or beat grid were written to the stick.
    pub analysis: usize,
    /// Tracks whose tags or BPM were written to the stick's library.
    pub tags: usize,
    /// The sticks written to.
    pub sticks: Vec<String>,
}

pub struct SaveToStick;

impl Command for SaveToStick {
    const NAME: &'static str = "save_to_stick";
    const DESCRIPTION: &'static str = "Writes the cues, beat grid, tags and BPM TuneOx has for tracks opened from a USB stick to the stick itself, so players show them. Call it after editing stick tracks (import_usb_tracks IDs); tracks that aren't on a stick, and values the stick already has, are skipped. The audio files aren't changed, composer and My Tags aren't written, and the next export brings the changes to the collection's copies.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SaveToStickInput;
    type Output = SaveToStickOutput;

    fn run(ctx: &mut Context, input: SaveToStickInput) -> Result<SaveToStickOutput> {
        let mut sticks: BTreeMap<PathBuf, Vec<TrackId>> = BTreeMap::new();
        for id in input.track_ids {
            let Some(track) = ctx.library.track(id)? else {
                continue;
            };
            if let Some(root) = stick_of(Path::new(&track.info.path)) {
                sticks.entry(root).or_default().push(id);
            }
        }
        let mut out = SaveToStickOutput::default();
        for (root, ids) in sticks {
            let before = (out.analysis, out.tags);
            save(ctx, &root, &ids, &mut out)?;
            if before != (out.analysis, out.tags) {
                out.sticks.push(root.display().to_string());
            }
        }
        Ok(out)
    }
}

fn save(ctx: &Context, root: &Path, ids: &[TrackId], out: &mut SaveToStickOutput) -> Result<()> {
    if marked_broken(root) {
        return Err(Error::InvalidInput(format!(
            "rekordbox marked the library on {} as broken (it stopped while writing it), so edits aren't saved to it. Export to the stick again to write a new one.",
            root.display()
        )));
    }
    // Open while writing, so macOS won't eject the stick half way.
    let _hold = std::fs::File::open(root).ok();
    let lib = read_stick(root)?;
    let by_path: HashMap<String, &PdbTrack> =
        lib.tracks.iter().map(|t| (t.path.clone(), t)).collect();
    let mut record = saved(root);
    let mut rows: Vec<(PdbTrack, PdbTrack)> = Vec::new();
    let mut touched: Vec<(PdbTrack, bool)> = Vec::new();
    for &id in ids {
        let Some(track) = ctx.library.track(id)? else {
            continue;
        };
        let Some(t) = Path::new(&track.info.path)
            .strip_prefix(root)
            .ok()
            .and_then(|p| by_path.get(&format!("/{}", p.display())))
            .copied()
        else {
            continue;
        };
        let mut row = edited_row(root, t, &track);
        let tags = row != *t;
        let (analysis, grid) = save_analysis(ctx, root, &track, &mut row)?;
        out.analysis += analysis as usize;
        out.tags += tags as usize;
        if row != *t {
            rows.push((t.clone(), row.clone()));
        }
        if tags || analysis {
            touched.push((row, grid));
        }
    }
    if !rows.is_empty() {
        save_rows(root, &rows)?;
    }
    if !touched.is_empty() {
        forget_analysis(root, touched.iter().map(|(row, _)| row))?;
        for (row, grid) in touched {
            let grid_changed = grid || record.get(&row.path).is_some_and(|r| r.grid_changed);
            let now = state(root, &row);
            record.insert(
                row.path,
                Saved {
                    grid_changed,
                    ..now
                },
            );
        }
        let path = root.join(RECORD);
        std::fs::create_dir_all(path.parent().unwrap())?;
        let json = serde_json::to_vec(&record).map_err(std::io::Error::other)?;
        write_atomic(&path, &json)?;
        remove_apple_double(root, &format!("/{RECORD}"));
    }
    Ok(())
}

/// Gives tracks already on a stick what they lack there and the library has:
/// analysis files, BPM and key. Nothing the stick has is changed. `tracks`
/// are (library ID, path on the stick). Returns how many got something.
pub(crate) fn fill_in(ctx: &Context, root: &Path, tracks: &[(TrackId, String)]) -> Result<usize> {
    if tracks.is_empty() {
        return Ok(0);
    }
    let lib = read_stick(root)?;
    let mut rows = Vec::new();
    for (id, path) in tracks {
        let (Some(track), Some(t)) = (
            ctx.library.track(*id)?,
            lib.tracks.iter().find(|t| t.path == *path),
        ) else {
            continue;
        };
        let mut row = t.clone();
        let analysed = t.analysis_path.as_deref().map(|p| on_stick(root, p));
        if !analysed.is_some_and(|dat| dat.is_file()) {
            let put = crate::device_playlists::put_analysis(ctx, &track, root, path)?;
            row.analysis_path = put.or(row.analysis_path);
        }
        row.bpm = row.bpm.filter(|b| *b > 0.0).or(track.info.bpm);
        row.key = row.key.or(track.info.key.map(|k| k.to_string()));
        if row != *t {
            rows.push((t.clone(), row));
        }
    }
    if !rows.is_empty() {
        save_rows(root, &rows)?;
        forget_analysis(root, rows.iter().map(|(_, row)| row))?;
    }
    Ok(rows.len())
}

/// Drops the hashes the last export noted for these tracks' analysis files,
/// so the next one reads them rather than taking them for its own.
fn forget_analysis<'a>(root: &Path, rows: impl Iterator<Item = &'a PdbTrack>) -> Result<()> {
    let Some(mut manifest) = stick_manifest::read(root) else {
        return Ok(());
    };
    for dat in rows.filter_map(|r| r.analysis_path.as_deref()) {
        for ext in ["DAT", "EXT", "2EX"] {
            let stored = Path::new(dat).with_extension(ext).display().to_string();
            if let Some(w) = manifest.files.get_mut(&stored) {
                w.hash = None;
                if let Ok(m) = std::fs::metadata(on_stick(root, &stored)) {
                    w.size = m.len();
                }
            }
        }
    }
    stick_manifest::write(root, &manifest)
}

/// Writes a track's cues and grid into its analysis files on the stick
/// where they differ. Returns whether it wrote any, and whether the grid
/// was among it.
fn save_analysis(
    ctx: &Context,
    root: &Path,
    track: &tuneox_core::Track,
    row: &mut PdbTrack,
) -> Result<(bool, bool)> {
    let cues = ctx.library.cues(track.id)?;
    let dat = row.analysis_path.as_deref().map(|p| on_stick(root, p));
    let Some(dat) = dat.filter(|d| d.is_file()) else {
        // Never analysed on the stick: TuneOx's own analysis, if it has one.
        let mut written = Vec::new();
        let Some(new) = own_analysis(ctx, track, root, &row.path, &cues, None, &mut written)?
        else {
            return Ok((false, false));
        };
        for (stored, _) in &written {
            remove_apple_double(root, stored);
        }
        row.analysis_path = Some(new);
        return Ok((true, true));
    };
    let sorted = |mut c: Vec<AnlzCue>| {
        c.sort_by_key(|c| (c.hot_cue, c.time_ms));
        c
    };
    let there = sorted(cues_at(&dat).iter().filter_map(anlz_cue).collect());
    let cues = sorted(cues.iter().filter_map(anlz_cue).collect());
    let grid = ctx.library.beat_grid(track.id)?;
    let grid = changed_grid(grid.as_ref(), grid_at(&dat).as_ref());
    // Writing fills some fields in (a hot cue's default colour), so compare
    // with what these cues would read back as too.
    let as_written = || {
        let ext = [dat.with_extension("EXT"), dat.clone()];
        let file = ext.iter().find_map(|p| parse(p))?;
        let new = AnlzFile::parse(file.with_path_and_cues(&row.path, &cues)).ok()?;
        Some(sorted(new.cues().ok()?))
    };
    if grid.is_none() && (there == cues || as_written().as_ref() == Some(&there)) {
        return Ok((false, false));
    }
    // The .EXT last: it's the one cues are read back from.
    for ext in ["DAT", "EXT"] {
        let path = dat.with_extension(ext);
        let Some(file) = parse(&path) else {
            continue;
        };
        write_atomic(&path, &rewritten(&file, &row.path, &cues, grid))?;
        if let Ok(stored) = path.strip_prefix(root) {
            remove_apple_double(root, &format!("/{}", stored.display()));
        }
    }
    Ok((true, grid.is_some()))
}

/// Patches changed track rows (before, after) into both of the stick's
/// libraries.
pub(crate) fn save_rows(root: &Path, rows: &[(PdbTrack, PdbTrack)]) -> Result<()> {
    let dir = root.join(REKORDBOX_DIR);
    let file = dir.join("export.pdb");
    if file.is_file() {
        let after: HashMap<u32, &PdbTrack> = rows.iter().map(|(_, t)| (t.id, t)).collect();
        let patched = pdb_patch::edit(&std::fs::read(&file)?, |lib| {
            for t in &mut lib.tracks {
                if let Some(new) = after.get(&t.id) {
                    carry_tags(t, new);
                }
            }
        })
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", file.display())))?;
        write_atomic(&file, &patched)?;
        remove_apple_double(root, "/PIONEER/rekordbox/export.pdb");
    }
    let one = dir.join("exportLibrary.db");
    if one.is_file() {
        match onelibrary::update_tracks(&one, rows) {
            Ok(()) => remove_apple_double(root, "/PIONEER/rekordbox/exportLibrary.db"),
            // As playlist edits do: a OneLibrary this build has no key for
            // stays as it was.
            Err(e) if file.is_file() => {
                eprintln!("{}: {e}; newer players keep the old tags", one.display())
            }
            Err(e) => {
                return Err(Error::InvalidInput(format!("{}: {e}", one.display())));
            }
        }
    }
    Ok(())
}

/// Takes the stick's values for tracks saved from here and changed on a
/// player since; `tracks` are (stick track, its library ID), just imported.
pub(crate) fn take_player_changes(
    ctx: &Context,
    root: &Path,
    tracks: &[(&PdbTrack, TrackId)],
) -> Result<()> {
    let record = saved(root);
    if record.is_empty() {
        return Ok(());
    }
    for &(t, id) in tracks {
        let Some(was) = record.get(&t.path) else {
            continue;
        };
        let now = state(root, t);
        let dat = t.analysis_path.as_deref().map(|p| on_stick(root, p));
        let Some(track) = ctx.library.track(id)? else {
            continue;
        };
        if now.cues != was.cues {
            let cues = dat.as_deref().map(cues_at).unwrap_or_default();
            if ctx.library.cues(id)? != cues {
                ctx.library.set_cues(id, &cues)?;
            }
        }
        if now.grid != was.grid
            && !track.info.analysis_locked
            && let Some(grid) = dat.as_deref().and_then(grid_at)
            && ctx.library.beat_grid(id)?.as_ref().map(grid_hash) != now.grid
        {
            ctx.library.edit_beat_grid(id, Some(&grid))?;
        }
        if now.tags != was.tags && tag_hash(&pdb_track(0, &track, String::new(), None)) != now.tags
        {
            ctx.library
                .update_tracks(&[id], &crate::stick_home::stick_tags(t))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::DeviceInput;
    use crate::export_usb::tests::setup;
    use crate::export_usb::{ExportUsb, ExportUsbInput};
    use crate::stick_home::ImportUsbChanges;
    use crate::{ImportUsbTracks, ImportUsbTracksInput};
    use tuneox_library::TrackEdit;
    use tuneox_pioneer::{anlz, pdb};

    fn hot(slot: u8, ms: i64) -> Cue {
        Cue {
            hot_cue: Some(slot),
            start_us: ms * 1000,
            end_us: None,
            color: None,
            comment: None,
            active_loop: false,
        }
    }

    fn at(cues: &[Cue]) -> Vec<(Option<u8>, i64)> {
        cues.iter()
            .map(|c| (c.hot_cue, c.start_us / 1000))
            .collect()
    }

    /// A stick exported from a library whose track A has a 120 BPM grid,
    /// opened again as a stick: (context, stick, A in the collection, A on
    /// the stick).
    fn opened(tmp: &Path) -> (Context, PathBuf, TrackId, TrackId) {
        let (music, stick) = (tmp.join("music"), tmp.join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let mut ctx = setup(&music);
        ctx.music_folder = Some(tmp.join("TuneOx"));
        let grid = BeatGrid::steady(120.0, 0, 1, 20_000_000);
        for (ext, bytes) in anlz::build(
            "/old/a.mp3",
            &anlz::NewAnalysis {
                grid: Some(&grid),
                waveforms: &[],
                cues: &[],
                mp3_samples: None,
            },
        ) {
            std::fs::write(music.join(format!("anlz/ANLZ0000.{ext}")), bytes).unwrap();
        }
        let a = ctx
            .library
            .track_by_path(&music.join("a.mp3").display().to_string())
            .unwrap()
            .unwrap();
        ctx.library.edit_beat_grid(a, Some(&grid)).unwrap();
        export(&mut ctx, &stick);
        let on = open(&mut ctx, &stick, "A");
        (ctx, stick, a, on)
    }

    fn export(ctx: &mut Context, stick: &Path) {
        let input = ExportUsbInput {
            path: stick.display().to_string(),
            playlist_ids: None,
            all_tracks: false,
            replace_existing: false,
            newer_players: Some(tuneox_pioneer::keys::onelibrary().is_ok()),
            dry_run: false,
        };
        ExportUsb::run(ctx, input).unwrap();
    }

    fn open(ctx: &mut Context, stick: &Path, title: &str) -> TrackId {
        let t = row(stick, title);
        let input = ImportUsbTracksInput {
            path: stick.display().to_string(),
            track_ids: vec![t.id],
        };
        ImportUsbTracks::run(ctx, input).unwrap().track_ids[0]
    }

    fn row(stick: &Path, title: &str) -> PdbTrack {
        let lib = pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        lib.tracks.into_iter().find(|t| t.title == title).unwrap()
    }

    fn save_one(ctx: &mut Context, id: TrackId) -> (usize, usize) {
        let input = SaveToStickInput {
            track_ids: vec![id],
        };
        let out = SaveToStick::run(ctx, input).unwrap();
        (out.analysis, out.tags)
    }

    fn edit(ctx: &Context, on: TrackId) -> BeatGrid {
        let grid = BeatGrid::steady(126.0, 100_000, 1, 20_000_000);
        ctx.library.set_cues(on, &[hot(0, 1500)]).unwrap();
        ctx.library.edit_beat_grid(on, Some(&grid)).unwrap();
        let tags = TrackEdit {
            title: Some("A (Dub)".into()),
            genre: Some(Some("Dub Techno".into())),
            ..Default::default()
        };
        ctx.library.update_tracks(&[on], &tags).unwrap();
        grid
    }

    #[test]
    fn stick_track_edits_reach_the_stick_and_come_home() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut ctx, stick, a, on) = opened(tmp.path());
        let before = row(&stick, "A");
        assert_ne!(a, on);
        assert_eq!(save_one(&mut ctx, on), (0, 0), "nothing edited yet");
        assert!(!stick.join(RECORD).exists());

        let grid = edit(&ctx, on);
        assert_eq!(save_one(&mut ctx, on), (1, 1));
        let now = row(&stick, "A (Dub)");
        assert_eq!(
            now,
            PdbTrack {
                title: "A (Dub)".into(),
                genre: Some("Dub Techno".into()),
                bpm: Some(126.0),
                ..before
            }
        );
        let dat = on_stick(&stick, now.analysis_path.as_deref().unwrap());
        assert_eq!(at(&cues_at(&dat)), [(Some(0), 1500)]);
        assert_eq!(grid_hash(&grid_at(&dat).unwrap()), grid_hash(&grid));
        if tuneox_pioneer::keys::onelibrary().is_ok() {
            let one = onelibrary::read(stick.join("PIONEER/rekordbox/exportLibrary.db")).unwrap();
            let t = one.tracks.iter().find(|t| t.path == now.path).unwrap();
            assert_eq!(
                (&t.title, &t.genre, t.bpm),
                (&now.title, &now.genre, now.bpm)
            );
        }
        assert_eq!(save_one(&mut ctx, on), (0, 0), "saved already");

        // Opening the stick again keeps the edits.
        assert_eq!(open(&mut ctx, &stick, "A (Dub)"), on);
        assert_eq!(at(&ctx.library.cues(on).unwrap()), [(Some(0), 1500)]);

        // The collection's copy gets them, and the next export keeps them.
        let mut m = stick_manifest::read(&stick).unwrap();
        m.exported_at = (m.exported_at.parse::<i64>().unwrap() - 100).to_string();
        stick_manifest::write(&stick, &m).unwrap();
        let input = DeviceInput {
            path: stick.display().to_string(),
        };
        let home = ImportUsbChanges::run(&mut ctx, input).unwrap();
        assert_eq!((home.tracks_added, home.tags_updated), (0, 1));
        assert_eq!(ctx.library.track(a).unwrap().unwrap().info.title, "A (Dub)");
        assert_eq!(at(&ctx.library.cues(a).unwrap()), [(Some(0), 1500)]);
        let home_grid = ctx.library.beat_grid(a).unwrap().unwrap();
        assert_eq!(grid_hash(&home_grid), grid_hash(&grid));
        export(&mut ctx, &stick);
        let now = row(&stick, "A (Dub)");
        let dat = on_stick(&stick, now.analysis_path.as_deref().unwrap());
        assert_eq!(at(&cues_at(&dat)), [(Some(0), 1500)]);
        assert_eq!(grid_hash(&grid_at(&dat).unwrap()), grid_hash(&grid));
    }

    #[test]
    fn a_players_later_change_wins_over_a_saved_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut ctx, stick, _, on) = opened(tmp.path());
        edit(&ctx, on);
        save_one(&mut ctx, on);

        // A player moves the hot cue.
        let t = row(&stick, "A (Dub)");
        let dat = on_stick(&stick, t.analysis_path.as_deref().unwrap());
        let cue = anlz_cue(&hot(1, 4000)).unwrap();
        for ext in ["DAT", "EXT"] {
            let path = dat.with_extension(ext);
            let file = AnlzFile::parse(std::fs::read(&path).unwrap()).unwrap();
            std::fs::write(
                &path,
                file.with_path_and_cues(&t.path, std::slice::from_ref(&cue)),
            )
            .unwrap();
        }
        open(&mut ctx, &stick, "A (Dub)");
        assert_eq!(at(&ctx.library.cues(on).unwrap()), [(Some(1), 4000)]);
        assert_eq!(save_one(&mut ctx, on), (0, 0), "and isn't overwritten");
    }

    #[test]
    fn undoing_a_playlist_edit_keeps_tags_saved_since() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut ctx, stick, _, on) = opened(tmp.path());
        let path = stick.display().to_string();
        crate::run_json(
            &mut ctx,
            "create_device_playlist",
            serde_json::json!({ "path": path, "name": "New" }),
        )
        .unwrap();
        edit(&ctx, on);
        save_one(&mut ctx, on);
        crate::run_json(
            &mut ctx,
            "undo_device_edit",
            serde_json::json!({ "path": path }),
        )
        .unwrap();
        assert_eq!(row(&stick, "A (Dub)").genre.as_deref(), Some("Dub Techno"));
        let lib = pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        assert!(!lib.playlists.iter().any(|p| p.name == "New"));
    }
}
