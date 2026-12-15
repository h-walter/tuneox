//! Import a rekordbox 6/7 library.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{BeatGrid, PlaylistKind, TrackId, TrackInfo};
use tuneox_library::{MyTagUpsert, Played, PlaylistUpsert};
use tuneox_pioneer::anlz::AnlzFile;
use tuneox_pioneer::masterdb::{self, MasterDb, RbPlaylist};

use crate::{Command, Context, Effect, Error, Result};

pub struct ImportRekordbox;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportRekordboxInput {
    /// rekordbox's data folder, holding `master.db` and `share/`. Defaults to
    /// `~/Library/Pioneer/rekordbox` on macOS and `%APPDATA%\Pioneer\rekordbox`
    /// on Windows.
    pub rekordbox_dir: Option<String>,
    /// Read the library from this `master.db` instead (for example a backup).
    /// Analysis files are still read from `rekordbox_dir/share`.
    pub master_db: Option<String>,
    /// Report what would be imported without changing the TuneOx library.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ImportCounts {
    pub found: u64,
    pub created: u64,
    pub updated: u64,
}

#[derive(Debug, Default, Serialize, JsonSchema)]
pub struct ImportReport {
    pub dry_run: bool,
    /// rekordbox's ID for the imported library (`djmdProperty.DBID`).
    pub rekordbox_library_id: String,
    pub tracks: ImportCounts,
    /// Playlists, folders and smart playlists.
    pub playlists: ImportCounts,
    /// Smart playlists are imported with their rules, but TuneOx doesn't
    /// evaluate rekordbox's rules yet, so they're empty for now.
    pub smart_playlists: u64,
    pub cues: u64,
    /// Tracks whose cues were edited in TuneOx. Their TuneOx cues are kept and
    /// rekordbox's cues for them aren't imported (and aren't counted in `cues`).
    pub kept_tuneox_cues: u64,
    /// rekordbox playlists and folders edited or deleted in TuneOx, left as
    /// TuneOx has them (a deleted one, and what was under it, isn't brought
    /// back).
    pub kept_tuneox_playlists: u64,
    /// rekordbox cue kinds TuneOx doesn't map to a hot cue slot, with counts.
    /// They import as memory cues/loops and keep their raw kind.
    pub cues_with_unmapped_kind: BTreeMap<String, u64>,
    pub beat_grids: u64,
    /// Tracks whose rekordbox analysis is now missing, unreadable or empty
    /// but which still have a grid from before. The old grid is kept and
    /// flagged stale (`get_beat_grid` says so) until a fresh one replaces it.
    pub stale_beat_grids: u64,
    /// Tracks whose audio file wasn't found on disk. They're still imported.
    pub missing_audio_files: u64,
    /// Audio files copied into ~/Music/TuneOx/Collection, so the collection
    /// doesn't depend on rekordbox's folders. rekordbox's files are left as
    /// they are.
    pub copied_into_tuneox: u64,
    /// Tracks whose file couldn't be copied in (missing, or on a drive that
    /// isn't plugged in). They point at the original until it's back.
    pub not_copied: u64,
    /// Tracks whose analysis file wasn't found, so no beat grid was imported.
    pub missing_analysis_files: u64,
    pub unreadable_analysis_files: u64,
    /// rekordbox tracks that point at the same audio file as another one and
    /// were merged into a single TuneOx track.
    pub merged_duplicates: u64,
    /// Playlist entries pointing at tracks that no longer exist.
    pub skipped_playlist_entries: u64,
    /// My Tag columns and tags.
    pub my_tags: u64,
    /// Tags put on tracks.
    pub my_tag_assignments: u64,
    /// My Tag columns and tags edited or deleted in TuneOx, left as TuneOx
    /// has them (with their tracks).
    pub kept_tuneox_my_tags: u64,
    /// Related Tracks rule sets added (one already saved under the same
    /// name is kept as it is).
    pub related_rule_sets: u64,
    /// History sessions with plays not imported before, and those plays.
    /// Play counts aren't raised: rekordbox's already include them.
    pub history_sessions: u64,
    pub history_plays: u64,
    /// Active Censor regions (on tracks whose regions weren't made in
    /// TuneOx over the same range).
    pub censor_regions: u64,
    /// Playlist and folder icon colours.
    pub playlist_colors: u64,
    /// Hot cue bank lists, and their pads.
    pub hot_cue_bank_lists: u64,
    pub hot_cue_bank_pads: u64,
    /// Sampler folders and lists, imported as playlists in a "Sampler"
    /// folder (sampler_load takes one).
    pub sampler_lists: u64,
    /// Tracks added to the Tag List (ones already on it stay where they are).
    pub tag_list_tracks: u64,
    /// Hot cues with stem mutes.
    pub stem_cues: u64,
    /// The browser's category and sort menus were saved (settings.json,
    /// `rekordboxBrowser`).
    pub browser_menus: bool,
    pub elapsed_ms: u64,
    /// The first few problems worth a human look.
    pub warnings: Vec<String>,
}

const MAX_WARNINGS: usize = 25;

impl ImportReport {
    fn warn(&mut self, message: String) {
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(message);
        }
    }
}

impl Command for ImportRekordbox {
    const NAME: &'static str = "import_rekordbox";
    const DESCRIPTION: &'static str = "Imports tracks, playlists, cues and beat grids from a rekordbox 6/7 library. rekordbox's files are only read, never changed; the audio files are copied into ~/Music/TuneOx/Collection and the tracks point at the copies. Re-running it updates previously imported tracks instead of duplicating them; rekordbox's data wins, except cues and gain trims edited in TuneOx, which are kept. Use dry_run to preview.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ImportRekordboxInput;
    type Output = ImportReport;

    fn run(ctx: &mut Context, input: ImportRekordboxInput) -> Result<ImportReport> {
        let rekordbox_dir = match input.rekordbox_dir {
            Some(dir) => PathBuf::from(dir),
            None => default_rekordbox_dir().ok_or_else(|| {
                Error::InvalidInput(
                    "no default rekordbox folder on this OS; pass rekordbox_dir".into(),
                )
            })?,
        };
        let master_path = input
            .master_db
            .map(PathBuf::from)
            .unwrap_or_else(|| rekordbox_dir.join("master.db"));
        if !master_path.is_file() {
            return Err(Error::NotFound(master_path.display().to_string()));
        }
        // Work on a copy so a running rekordbox is never locked out.
        let copy = snapshot(&master_path)?;
        let master = MasterDb::open_copy(copy.path().join("master.db"))?;
        let report = import(ctx, &master, &rekordbox_dir.join("share"), input.dry_run)?;
        copied_in(ctx, report)
    }
}

/// After an import, copies the imported files into the TuneOx folder.
fn copied_in(ctx: &mut Context, mut report: ImportReport) -> Result<ImportReport> {
    if !report.dry_run {
        (report.copied_into_tuneox, report.not_copied) =
            crate::add_files::copy_outside_tracks_in(ctx)?;
        // Imported comments come in without TuneOx's My Tag block.
        crate::my_tags::sync_comments(ctx)?;
    }
    Ok(report)
}

pub struct ImportRekordboxXml;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportRekordboxXmlInput {
    /// A rekordbox XML collection (File > Export Collection in xml format).
    pub path: PathBuf,
    /// Report what would be imported without changing the TuneOx library.
    #[serde(default)]
    pub dry_run: bool,
}

impl Command for ImportRekordboxXml {
    const NAME: &'static str = "import_rekordbox_xml";
    const DESCRIPTION: &'static str = "Imports a rekordbox XML collection (File > Export Collection in xml format, or one converted from Traktor or Serato): tracks with their tags, hot cues, memory cues and loops, beat grids from the tempo markers, and the playlist tree. Each audio file is copied into ~/Music/TuneOx/Collection and the track points at the copy. Tracks already in TuneOx (by file path) are updated, not duplicated; cues edited in TuneOx are kept. Use dry_run to preview.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ImportRekordboxXmlInput;
    type Output = ImportReport;

    fn run(ctx: &mut Context, input: ImportRekordboxXmlInput) -> Result<ImportReport> {
        let started = Instant::now();
        ctx.progress("reading rekordbox XML", 0, 1);
        let text = std::fs::read_to_string(&input.path)
            .map_err(|e| Error::InvalidInput(format!("{}: {e}", input.path.display())))?;
        let xml = tuneox_pioneer::xml::read(&text)
            .map_err(|e| Error::InvalidInput(format!("{}: {e}", input.path.display())))?;
        let report = import_library(
            ctx,
            xml.library,
            Analysis::Grids(xml.grids),
            input.dry_run,
            started,
        )?;
        copied_in(ctx, report)
    }
}

pub struct ExportRekordboxXml;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportRekordboxXmlInput {
    /// Where to write the XML file.
    pub path: PathBuf,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ExportRekordboxXmlOutput {
    pub tracks: usize,
    pub playlists: usize,
    pub cues: usize,
    pub beat_grids: usize,
}

impl Command for ExportRekordboxXml {
    const NAME: &'static str = "export_rekordbox_xml";
    const DESCRIPTION: &'static str = "Writes the collection as a rekordbox XML file (what rekordbox's File > Export Collection in xml format writes, and its Imported Library reads): tracks with their tags, rating and colour, hot cues, memory cues and loops, beat grids as tempo markers, and the playlist tree (smart playlists left out). Other DJ apps and converters read it too.";
    const EFFECT: Effect = Effect::Read;
    type Input = ExportRekordboxXmlInput;
    type Output = ExportRekordboxXmlOutput;

    fn run(ctx: &mut Context, input: ExportRekordboxXmlInput) -> Result<ExportRekordboxXmlOutput> {
        let mut library = masterdb::RekordboxLibrary {
            library_id: "tuneox".into(),
            ..Default::default()
        };
        let mut grids = HashMap::new();
        let tracks = ctx.library.tracks(0, u32::MAX)?;
        let total = tracks.len() as u64;
        for (n, t) in tracks.into_iter().enumerate() {
            if n % 500 == 0 {
                ctx.progress("writing rekordbox XML", n as u64, total);
            }
            let id = t.id.to_string();
            for cue in ctx.library.cues(t.id)? {
                let kind = match cue.hot_cue {
                    None => 0,
                    Some(s @ 0..=2) => s as i64 + 1,
                    Some(s) => s as i64 + 2,
                };
                library.cues.push(masterdb::RbCue {
                    track_id: id.clone(),
                    cue,
                    kind,
                });
            }
            if let Some(grid) = ctx.library.beat_grid(t.id)?.filter(|g| !g.beats.is_empty()) {
                grids.insert(id.clone(), grid);
            }
            library.tracks.push(masterdb::RbTrack {
                id,
                info: t.info,
                analysis_path: None,
            });
        }
        for p in ctx.library.playlists()? {
            let track_ids = match p.kind {
                PlaylistKind::Playlist => ctx
                    .library
                    .playlist_tracks(p.id)?
                    .iter()
                    .map(|t| t.to_string())
                    .collect(),
                _ => Vec::new(),
            };
            library.playlists.push(RbPlaylist {
                id: p.id.to_string(),
                parent_id: p.parent_id.map(|p| p.to_string()),
                name: p.name,
                kind: p.kind,
                attribute: 0,
                seq: p.position as i64,
                smart_rules: None,
                track_ids,
            });
        }
        let out = ExportRekordboxXmlOutput {
            tracks: library.tracks.len(),
            playlists: library
                .playlists
                .iter()
                .filter(|p| p.kind == PlaylistKind::Playlist)
                .count(),
            cues: library.cues.len(),
            beat_grids: grids.len(),
        };
        let xml = tuneox_pioneer::xml::write(
            &tuneox_pioneer::xml::XmlLibrary { library, grids },
            env!("CARGO_PKG_VERSION"),
        );
        crate::export_usb::write_atomic(&input.path, xml.as_bytes())?;
        Ok(out)
    }
}

/// Copies `master.db` and its write-ahead log into a new temporary folder.
/// rekordbox keeps the database in WAL mode while it runs, so recent changes
/// may be only in `master.db-wal`; copying the main file alone misses them.
/// A checkpoint during the copy rewrites the main file, so a copy that saw the
/// main file change is retried. A commit still being appended to the log is
/// left out: SQLite ignores frames that fail their checksum.
pub(crate) fn snapshot(master: &Path) -> Result<tempfile::TempDir> {
    let stamp = |p: &Path| -> std::io::Result<_> {
        let meta = std::fs::metadata(p)?;
        Ok((meta.len(), meta.modified()?))
    };
    let wal = |p: &Path| {
        let mut name = p.as_os_str().to_owned();
        name.push("-wal");
        PathBuf::from(name)
    };
    let dir = tempfile::tempdir()?;
    let copy = dir.path().join("master.db");
    for _ in 0..5 {
        let before = stamp(master)?;
        std::fs::copy(master, &copy)?;
        let _ = std::fs::remove_file(wal(&copy));
        match std::fs::copy(wal(master), wal(&copy)) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        if stamp(master)? == before {
            return Ok(dir);
        }
    }
    Err(Error::InvalidInput(
        "rekordbox kept changing master.db while it was being read; try again".into(),
    ))
}

/// The import itself, separate from file discovery so tests can supply their
/// own `master.db`.
pub(crate) fn import(
    ctx: &mut Context,
    master: &MasterDb,
    share_dir: &Path,
    dry_run: bool,
) -> Result<ImportReport> {
    let started = Instant::now();
    ctx.progress("reading rekordbox library", 0, 1);
    let rb = master.read_library()?;
    import_library(ctx, rb, Analysis::Share(share_dir), dry_run, started)
}

/// Where tracks' beat grids come from.
pub(crate) enum Analysis<'a> {
    /// rekordbox's analysis files, under its `share` folder.
    Share(&'a Path),
    /// Already read, by rekordbox track ID (an XML collection's tempo markers).
    Grids(HashMap<String, BeatGrid>),
}

/// rekordbox's sampler lists join the playlist tree in a "Sampler" folder at
/// the end, so `sampler_load` can take them.
const SAMPLER_FOLDER: &str = "sampler";

pub(crate) fn import_library(
    ctx: &mut Context,
    mut rb: masterdb::RekordboxLibrary,
    mut source: Analysis,
    dry_run: bool,
    started: Instant,
) -> Result<ImportReport> {
    if !rb.sampler.is_empty() {
        let last = rb
            .playlists
            .iter()
            .filter(|p| p.parent_id.is_none())
            .map(|p| p.seq)
            .max();
        rb.playlists.push(RbPlaylist {
            id: SAMPLER_FOLDER.into(),
            parent_id: None,
            name: "Sampler".into(),
            kind: PlaylistKind::Folder,
            attribute: 0,
            seq: last.unwrap_or(0) + 1,
            smart_rules: None,
            track_ids: vec![],
        });
        for mut list in std::mem::take(&mut rb.sampler) {
            list.id = format!("{SAMPLER_FOLDER}:{}", list.id);
            list.parent_id = Some(match list.parent_id {
                Some(p) => format!("{SAMPLER_FOLDER}:{p}"),
                None => SAMPLER_FOLDER.into(),
            });
            rb.playlists.push(list);
        }
    }
    let mut report = ImportReport {
        dry_run,
        rekordbox_library_id: rb.library_id.clone(),
        ..ImportReport::default()
    };

    // Analysis files: beat grids, and where each track's files live.
    let total = rb.tracks.len() as u64;
    let mut analysis: Vec<(Option<String>, Option<BeatGrid>)> = Vec::with_capacity(rb.tracks.len());
    for (i, track) in rb.tracks.iter().enumerate() {
        if i % 500 == 0 {
            ctx.progress("reading analysis files", i as u64, total);
        }
        if !Path::new(&track.info.path).exists() {
            report.missing_audio_files += 1;
        }
        let share_dir = match &mut source {
            Analysis::Share(dir) => *dir,
            Analysis::Grids(grids) => {
                analysis.push((None, grids.remove(&track.id)));
                continue;
            }
        };
        let Some(relative) = &track.analysis_path else {
            analysis.push((None, None));
            continue;
        };
        let file = share_dir.join(relative.trim_start_matches(['/', '\\']));
        let dir = file.parent().map(|d| d.display().to_string());
        match std::fs::read(&file) {
            Err(_) => {
                report.missing_analysis_files += 1;
                analysis.push((None, None));
            }
            Ok(bytes) => match AnlzFile::parse(bytes).and_then(|a| a.beat_grid()) {
                Ok(grid) => analysis.push((dir, grid.filter(|g| !g.beats.is_empty()))),
                Err(e) => {
                    report.unreadable_analysis_files += 1;
                    report.warn(format!("{}: {e}", file.display()));
                    analysis.push((dir, None));
                }
            },
        }
    }

    let mut cues_by_track: HashMap<&str, Vec<_>> = HashMap::new();
    for rb_cue in &rb.cues {
        if !masterdb::is_known_cue_kind(rb_cue.kind) {
            *report
                .cues_with_unmapped_kind
                .entry(rb_cue.kind.to_string())
                .or_default() += 1;
        }
        cues_by_track
            .entry(rb_cue.track_id.as_str())
            .or_default()
            .push((rb_cue.cue.clone(), Some(rb_cue.kind)));
    }

    // Split the context so progress can be reported while the import holds
    // the library.
    let Context {
        library, progress, ..
    } = ctx;
    let mut progress =
        |stage: &str, done: u64, total: u64| progress(&crate::Progress { stage, done, total });
    let import = library.import("rekordbox", &rb.library_id)?;
    let mut track_ids: HashMap<&str, TrackId> = HashMap::with_capacity(rb.tracks.len());
    let mut seen: HashMap<&str, TrackId> = HashMap::with_capacity(rb.tracks.len());
    report.tracks.found = total;
    for (i, (track, (dir, grid))) in rb.tracks.iter().zip(&analysis).enumerate() {
        if i % 500 == 0 {
            progress("writing tracks", i as u64, total);
        }
        // The first rekordbox entry for a file wins; later ones are linked to
        // it so re-imports and playlists still find it.
        if let Some(&existing) = seen.get(track.info.path.as_str()) {
            import.link_source(&track.id, existing)?;
            track_ids.insert(&track.id, existing);
            report.merged_duplicates += 1;
            report.warn(format!(
                "rekordbox track {} points at the same file as another track; kept the first one: {}",
                track.id, track.info.path
            ));
            continue;
        }
        let upserted = import.upsert_track(&track.id, &track.info, dir.as_deref())?;
        if upserted.created {
            report.tracks.created += 1;
        } else {
            report.tracks.updated += 1;
        }
        seen.insert(&track.info.path, upserted.id);
        track_ids.insert(&track.id, upserted.id);

        let cues = cues_by_track.remove(track.id.as_str()).unwrap_or_default();
        if import.replace_cues(upserted.id, &cues)? {
            report.cues += cues.len() as u64;
        } else {
            report.kept_tuneox_cues += 1;
        }
        if let Some(grid) = grid {
            import.set_beat_grid(upserted.id, grid)?;
            report.beat_grids += 1;
        } else if !upserted.created
            && matches!(source, Analysis::Share(_))
            && import.mark_grid_stale(upserted.id)?
        {
            report.stale_beat_grids += 1;
            report.warn(format!(
                "\"{}\": rekordbox's analysis is gone, so its old beat grid is kept but marked stale; re-analyse it in rekordbox",
                track.info.title
            ));
        }
    }

    // Playlists, parents before children, with positions renumbered from 0.
    report.playlists.found = rb.playlists.len() as u64;
    let known: HashSet<&str> = rb.playlists.iter().map(|p| p.id.as_str()).collect();
    let mut children: BTreeMap<Option<&str>, Vec<&RbPlaylist>> = BTreeMap::new();
    for playlist in &rb.playlists {
        let parent = playlist.parent_id.as_deref().filter(|p| known.contains(p));
        if playlist.parent_id.is_some() && parent.is_none() {
            report.warn(format!(
                "playlist \"{}\" has a missing parent; imported at the top level",
                playlist.name
            ));
        }
        children.entry(parent).or_default().push(playlist);
    }
    for siblings in children.values_mut() {
        siblings.sort_by(|a, b| a.seq.cmp(&b.seq).then_with(|| a.name.cmp(&b.name)));
    }
    // Walk down from the top level. Playlists in a folder loop (a folder
    // inside itself, directly or not) are never reached that way: each loop
    // is broken at its member with the lowest ID, which goes to the top level.
    let mut stack: Vec<(&RbPlaylist, Option<i64>, u32)> = Vec::new();
    let push_children = |stack: &mut Vec<_>, rb_parent: Option<&str>, parent: Option<i64>| {
        let kids = children.get(&rb_parent).map_or(&[][..], |k| k.as_slice());
        for (position, playlist) in kids.iter().enumerate().rev() {
            stack.push((*playlist, parent, position as u32));
        }
    };
    push_children(&mut stack, None, None);
    let mut top = children.get(&None).map_or(0, |c| c.len()) as u32;
    let mut visited: HashSet<&str> = HashSet::new();
    // Deleted in TuneOx, with everything inside: walked but not imported.
    let mut deleted: HashSet<&str> = HashSet::new();
    let mut playlist_ids: HashMap<&str, i64> = HashMap::new();
    loop {
        let Some((playlist, parent, position)) = stack.pop() else {
            let Some(start) = rb
                .playlists
                .iter()
                .filter(|p| !visited.contains(p.id.as_str()))
                .min_by(|a, b| a.id.cmp(&b.id))
            else {
                break;
            };
            // Follow parents from an unreached playlist until one repeats: that's the loop.
            let by_id: HashMap<&str, &RbPlaylist> =
                rb.playlists.iter().map(|p| (p.id.as_str(), p)).collect();
            let mut seen = Vec::new();
            let mut at = start;
            while !seen.contains(&at.id.as_str()) {
                seen.push(at.id.as_str());
                at = by_id[at
                    .parent_id
                    .as_deref()
                    .expect("unreached playlists have parents")];
            }
            let first = seen
                .iter()
                .position(|&id| id == at.id)
                .expect("the repeat is in seen");
            let breaker = seen[first..]
                .iter()
                .min()
                .map(|id| by_id[id])
                .expect("a loop has members");
            report.warn(format!(
                "playlist \"{}\" is inside itself (a folder loop in rekordbox); imported at the top level",
                breaker.name
            ));
            stack.push((breaker, None, top));
            top += 1;
            continue;
        };
        if !visited.insert(playlist.id.as_str()) {
            continue;
        }
        if playlist
            .parent_id
            .as_deref()
            .is_some_and(|p| deleted.contains(p))
        {
            deleted.insert(playlist.id.as_str());
            push_children(&mut stack, Some(playlist.id.as_str()), None);
            continue;
        }
        let upserted = import.upsert_playlist(
            &playlist.id,
            parent,
            &playlist.name,
            playlist.kind,
            position,
            playlist.smart_rules.as_deref(),
        )?;
        let (id, keep_tracks) = match upserted {
            PlaylistUpsert::Written(u) => {
                if u.created {
                    report.playlists.created += 1;
                } else {
                    report.playlists.updated += 1;
                }
                (u.id, false)
            }
            PlaylistUpsert::Kept(id) => {
                report.kept_tuneox_playlists += 1;
                (id, true)
            }
            PlaylistUpsert::Deleted => {
                report.kept_tuneox_playlists += 1;
                // Its children must still be walked (as deleted), or they'd
                // look like a folder loop below.
                deleted.insert(playlist.id.as_str());
                push_children(&mut stack, Some(playlist.id.as_str()), None);
                continue;
            }
        };
        playlist_ids.insert(playlist.id.as_str(), id);
        if playlist.id.starts_with(SAMPLER_FOLDER) && playlist.kind == PlaylistKind::Playlist {
            report.sampler_lists += 1;
        }
        match playlist.kind {
            PlaylistKind::Smart => report.smart_playlists += 1,
            PlaylistKind::Folder => {}
            PlaylistKind::Playlist => {
                if playlist.attribute != 0 {
                    report.warn(format!(
                        "playlist \"{}\" has unknown rekordbox attribute {}; imported as a playlist",
                        playlist.name, playlist.attribute
                    ));
                }
            }
        }
        let mut entries = Vec::with_capacity(playlist.track_ids.len());
        for rb_track in &playlist.track_ids {
            match track_ids.get(rb_track.as_str()) {
                Some(&id) => entries.push(id),
                None => report.skipped_playlist_entries += 1,
            }
        }
        if !keep_tracks {
            import.replace_playlist_tracks(id, &entries)?;
        }
        push_children(&mut stack, Some(playlist.id.as_str()), Some(id));
    }

    // My Tags: columns first, so tags can point at them.
    let mut columns = HashMap::new();
    let mut deleted_columns = HashSet::new();
    let mut tags: Vec<_> = rb.my_tags.iter().collect();
    tags.sort_by_key(|t| (t.parent_id.is_some(), t.seq));
    for tag in tags {
        let parent = match &tag.parent_id {
            None => None,
            Some(p) => match columns.get(p.as_str()) {
                Some(&id) => Some(id),
                None if deleted_columns.contains(p.as_str()) => continue,
                None => {
                    report.warn(format!(
                        "My Tag \"{}\" is in a column that doesn't exist; skipped",
                        tag.name
                    ));
                    continue;
                }
            },
        };
        let position = tag.seq.max(0) as u32;
        let (id, kept) = match import.upsert_my_tag(&tag.id, parent, &tag.name, position)? {
            None => {
                report.kept_tuneox_my_tags += 1;
                if parent.is_none() {
                    deleted_columns.insert(tag.id.as_str());
                }
                continue;
            }
            Some(MyTagUpsert::Kept(id)) => {
                report.kept_tuneox_my_tags += 1;
                (id, true)
            }
            Some(MyTagUpsert::Written(id)) => {
                report.my_tags += 1;
                (id, false)
            }
        };
        if parent.is_none() {
            columns.insert(tag.id.as_str(), id);
            continue;
        }
        if kept {
            continue;
        }
        let tracks: Vec<_> = tag
            .track_ids
            .iter()
            .filter_map(|t| track_ids.get(t.as_str()).copied())
            .collect();
        report.my_tag_assignments += tracks.len() as u64;
        import.set_my_tag_tracks(id, &tracks)?;
    }

    for (kind, count) in &report.cues_with_unmapped_kind.clone() {
        report.warn(format!(
            "{count} cues use rekordbox cue kind {kind}, which has no hot cue slot; imported as memory cues/loops"
        ));
    }

    let mut rule_sets = Vec::new();
    for rules in &rb.related_rules {
        match crate::related::from_rekordbox(&rules.name, &rules.criteria) {
            Some((set, dropped)) => {
                if !dropped.is_empty() {
                    report.warn(format!(
                        "Related Tracks \"{}\": TuneOx has no {} condition; imported without it",
                        set.name,
                        dropped.join(" or ")
                    ));
                }
                rule_sets.push(set);
            }
            None => report.warn(format!(
                "Related Tracks \"{}\": no condition TuneOx can apply; not imported",
                rules.name
            )),
        }
    }

    // History sessions, as the plays rekordbox recorded: matched to the
    // imported tracks by title and file size.
    let by_id: HashMap<&str, &TrackInfo> =
        rb.tracks.iter().map(|t| (t.id.as_str(), &t.info)).collect();
    let histories: Vec<(&str, Vec<Played>)> = rb
        .histories
        .iter()
        .map(|h| {
            let plays = h
                .track_ids
                .iter()
                .filter_map(|id| by_id.get(id.as_str()))
                .map(|t| Played {
                    title: t.title.clone(),
                    artist: t.artist.clone().unwrap_or_default(),
                    file_size: t.file_size.unwrap_or(0),
                })
                .collect();
            (h.name.as_str(), plays)
        })
        .collect();

    let extras = Extras::gather(&rb, &track_ids, &playlist_ids, &mut report);

    if dry_run {
        drop(import);
        report.related_rule_sets = rule_sets.len() as u64;
        report.history_sessions = histories.len() as u64;
        report.history_plays = histories.iter().map(|(_, p)| p.len() as u64).sum();
    } else {
        progress("saving", 0, 1);
        import.commit()?;
        report.related_rule_sets = crate::related::add_imported(ctx, rule_sets)?;
        for (name, plays) in &histories {
            let new = ctx.library.import_history("rekordbox", name, plays)?;
            if new > 0 {
                report.history_sessions += 1;
                report.history_plays += new as u64;
            }
        }
        extras.write(ctx, &mut report)?;
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

/// rekordbox data with TuneOx IDs, written after the main import commits:
/// Active Censor regions, playlist colours, hot cue bank lists, the Tag
/// List, stem cues and the browser's menus.
/// `(rekordbox ID, start_us, end_us, reverse)`.
type CensorRow = (String, i64, i64, bool);

struct Extras {
    censors: Vec<(TrackId, Vec<CensorRow>)>,
    colors: Vec<(i64, u8)>,
    banks: Vec<(String, String, Vec<tuneox_library::BankCue>)>,
    tag_list: Vec<TrackId>,
    stem_cues: Vec<(TrackId, u8, [f32; 4])>,
    browser: Option<serde_json::Value>,
}

impl Extras {
    fn gather(
        rb: &masterdb::RekordboxLibrary,
        tracks: &HashMap<&str, TrackId>,
        playlists: &HashMap<&str, i64>,
        report: &mut ImportReport,
    ) -> Self {
        let track = |id: &str| tracks.get(id).copied();
        let mut censors: BTreeMap<TrackId, Vec<_>> = BTreeMap::new();
        for c in &rb.censors {
            let Some(t) = track(&c.track_id) else {
                continue;
            };
            if c.end_us <= c.start_us {
                continue;
            }
            // ponytail: rekordbox's Info picks the censor's effect; 0 (its
            // default) is taken as reverse and anything else as mute until a
            // library with other effects shows what they are.
            censors
                .entry(t)
                .or_default()
                .push((c.id.clone(), c.start_us, c.end_us, c.info == 0));
        }
        report.censor_regions = censors.values().map(|r| r.len() as u64).sum();
        let colors: Vec<(i64, u8)> = rb
            .playlist_colors
            .iter()
            .filter_map(|(p, c)| Some((*playlists.get(p.as_str())?, *c)))
            .collect();
        report.playlist_colors = colors.len() as u64;
        let mut banks = Vec::new();
        let mut ordered: Vec<_> = rb.hot_cue_banks.iter().collect();
        ordered.sort_by_key(|b| b.seq);
        for bank in ordered {
            let pads: Vec<_> = bank
                .pads
                .iter()
                .filter_map(|p| {
                    Some(tuneox_library::BankCue {
                        slot: p.slot,
                        track_id: track(&p.track_id)?,
                        start_us: p.start_us,
                        end_us: p.end_us,
                        color: p.color,
                        comment: p.comment.clone(),
                    })
                })
                .filter(|p| p.slot < tuneox_library::BANK_PADS)
                .collect();
            report.hot_cue_bank_pads += pads.len() as u64;
            banks.push((bank.id.clone(), bank.name.clone(), pads));
        }
        report.hot_cue_bank_lists = banks.len() as u64;
        let tag_list: Vec<TrackId> = rb.tag_list.iter().filter_map(|t| track(t)).collect();
        report.tag_list_tracks = tag_list.len() as u64;
        let stem_cues: Vec<_> = rb
            .stem_cues
            .iter()
            .filter_map(|s| {
                let level = |muted: bool| if muted { 0.0 } else { 1.0 };
                Some((track(&s.track_id)?, s.hot_cue, s.muted.map(level)))
            })
            .collect();
        report.stem_cues = stem_cues.len() as u64;
        let names = |menu: &[(String, bool)]| -> Vec<serde_json::Value> {
            menu.iter()
                .map(|(name, shown)| serde_json::json!({ "name": name, "shown": shown }))
                .collect()
        };
        let browser = (!rb.categories.is_empty() || !rb.sorts.is_empty()).then(
            || serde_json::json!({ "categories": names(&rb.categories), "sort": names(&rb.sorts) }),
        );
        report.browser_menus = browser.is_some();
        Extras {
            censors: censors.into_iter().collect(),
            colors,
            banks,
            tag_list,
            stem_cues,
            browser,
        }
    }

    fn write(self, ctx: &mut Context, report: &mut ImportReport) -> Result<()> {
        let library = &mut ctx.library;
        report.censor_regions = 0;
        for (track, regions) in &self.censors {
            report.censor_regions += library.import_censors(*track, regions)? as u64;
        }
        for (playlist, color) in &self.colors {
            library.set_playlist_color(*playlist, Some(*color))?;
        }
        for (source_id, name, pads) in &self.banks {
            library.import_hot_cue_bank(source_id, name, pads)?;
        }
        let mut tag_list = library.tag_list()?;
        let before = tag_list.len();
        for t in self.tag_list {
            if !tag_list.contains(&t) {
                tag_list.push(t);
            }
        }
        report.tag_list_tracks = (tag_list.len() - before) as u64;
        if tag_list.len() > before {
            library.set_tag_list(&tag_list)?;
        }
        for (track, hot_cue, levels) in &self.stem_cues {
            library.set_stem_cue(*track, *hot_cue, Some(*levels))?;
        }
        if let Some(browser) = self.browser {
            // Kept for when TuneOx's browser has these menus; an in-memory
            // library has no settings file to keep them in.
            report.browser_menus = ctx.library_path.is_some()
                && crate::app_settings::write(
                    ctx,
                    serde_json::Map::from_iter([("rekordboxBrowser".to_string(), browser)]),
                )
                .is_ok();
        }
        Ok(())
    }
}

fn default_rekordbox_dir() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        dirs::home_dir().map(|home| home.join("Library/Pioneer/rekordbox"))
    } else if cfg!(windows) {
        dirs::config_dir().map(|appdata| appdata.join("Pioneer").join("rekordbox"))
    } else {
        None
    }
}

#[cfg(test)]
mod tests;
