//! Play history. Players record what they played on the stick; it comes
//! home when the stick is plugged in, and before an export replaces the
//! stick's library (which leaves its histories out).

use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::TrackId;
use tuneox_library::Played;

use crate::devices::{DeviceInput, read_stick};
use crate::{Command, Context, Effect, Error, NoInput, Result};

#[derive(Debug, Serialize, JsonSchema)]
pub struct ImportUsbHistoryOutput {
    /// Plays that weren't in TuneOx's history yet.
    pub plays: u32,
}

pub struct ImportUsbHistory;

impl Command for ImportUsbHistory {
    const NAME: &'static str = "import_usb_history";
    const DESCRIPTION: &'static str = "Brings the play history players recorded on a USB stick into TuneOx's history, matching plays to collection tracks and adding to their play counts. Only new plays are added, so it's safe to run every time a stick is plugged in. The stick isn't changed.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeviceInput;
    type Output = ImportUsbHistoryOutput;

    fn run(ctx: &mut Context, input: DeviceInput) -> Result<ImportUsbHistoryOutput> {
        Ok(ImportUsbHistoryOutput {
            plays: import(ctx, Path::new(&input.path))?,
        })
    }
}

/// Brings a stick's histories home; returns the number of new plays.
pub(crate) fn import(ctx: &mut Context, root: &Path) -> Result<u32> {
    let lib = read_stick(root)?;
    let source = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut plays = 0;
    for h in &lib.histories {
        let played: Vec<Played> = h
            .track_ids
            .iter()
            .filter_map(|id| lib.tracks.iter().find(|t| t.id == *id))
            .map(|t| Played {
                title: t.title.clone(),
                artist: t.artist.clone().unwrap_or_default(),
                file_size: t.file_size.into(),
            })
            .collect();
        plays += ctx.library.add_history(&source, &h.name, &played)?;
    }
    Ok(plays)
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct HistorySession {
    pub id: i64,
    /// As the player named it, e.g. "HISTORY 001".
    pub name: String,
    /// The stick it came from.
    pub source: String,
    /// When it came home, ms since the Unix epoch.
    pub imported_at: i64,
    pub plays: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ListHistoryOutput {
    /// Newest first.
    pub sessions: Vec<HistorySession>,
}

pub struct ListHistory;

impl Command for ListHistory {
    const NAME: &'static str = "list_history";
    const DESCRIPTION: &'static str =
        "Lists play history sessions, newest first, as brought home from USB sticks.";
    const EFFECT: Effect = Effect::Read;
    type Input = NoInput;
    type Output = ListHistoryOutput;

    fn run(ctx: &mut Context, _: NoInput) -> Result<ListHistoryOutput> {
        Ok(ListHistoryOutput {
            sessions: ctx
                .library
                .histories()?
                .into_iter()
                .map(|h| HistorySession {
                    id: h.id,
                    name: h.name,
                    source: h.source,
                    imported_at: h.imported_at,
                    plays: h.plays,
                })
                .collect(),
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetHistoryInput {
    /// From `list_history`.
    pub id: i64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct HistoryPlay {
    /// The collection track, or null if it isn't in the collection.
    pub track_id: Option<TrackId>,
    pub title: String,
    pub artist: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct GetHistoryOutput {
    /// In the order they were played.
    pub plays: Vec<HistoryPlay>,
}

pub struct GetHistory;

impl Command for GetHistory {
    const NAME: &'static str = "get_history";
    const DESCRIPTION: &'static str = "The tracks played in a history session, in order.";
    const EFFECT: Effect = Effect::Read;
    type Input = GetHistoryInput;
    type Output = GetHistoryOutput;

    fn run(ctx: &mut Context, input: GetHistoryInput) -> Result<GetHistoryOutput> {
        if !ctx.library.histories()?.iter().any(|h| h.id == input.id) {
            return Err(Error::NotFound(format!("history {}", input.id)));
        }
        Ok(GetHistoryOutput {
            plays: ctx
                .library
                .history_entries(input.id)?
                .into_iter()
                .map(|e| HistoryPlay {
                    track_id: e.track_id,
                    title: e.title,
                    artist: e.artist,
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export_usb::{ExportUsb, ExportUsbInput, onelibrary_writable, tests::setup};
    use tuneox_pioneer::{onelibrary, pdb};

    #[test]
    fn a_players_history_comes_home_before_export_replaces_it() {
        if !onelibrary_writable() {
            return; // the player's history goes into OneLibrary, which needs the key
        }
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let mut ctx = setup(&music);
        let export = |ctx: &mut Context| {
            ExportUsb::run(
                ctx,
                ExportUsbInput {
                    path: stick.display().to_string(),
                    playlist_ids: None,
                    all_tracks: false,
                    replace_existing: false,
                    newer_players: Some(true),
                    dry_run: false,
                },
            )
            .unwrap()
        };
        assert_eq!(export(&mut ctx).history_plays, 0);

        // A player plays B then A and records it.
        let db = stick.join("PIONEER/rekordbox");
        let mut lib = pdb::read(db.join("export.pdb")).unwrap();
        let id = |title: &str| lib.tracks.iter().find(|t| t.title == title).unwrap().id;
        let played = pdb::PdbPlaylist {
            id: 1,
            parent_id: 0,
            sort_order: 0,
            name: "HISTORY 001".into(),
            is_folder: false,
            track_ids: vec![id("B"), id("A")],
        };
        lib.histories.push(played);
        onelibrary::write(db.join("exportLibrary.db"), &lib).unwrap();

        let path = DeviceInput {
            path: stick.display().to_string(),
        };
        assert_eq!(ImportUsbHistory::run(&mut ctx, path).unwrap().plays, 2);
        // Exporting brings home only what's new, then leaves the stick without it.
        assert_eq!(export(&mut ctx).history_plays, 0);
        assert!(read_stick(&stick).unwrap().histories.is_empty());

        let sessions = ListHistory::run(&mut ctx, NoInput {}).unwrap().sessions;
        assert_eq!(
            (
                sessions.len(),
                sessions[0].name.as_str(),
                sessions[0].source.as_str()
            ),
            (1, "HISTORY 001", "STICK")
        );
        let plays = GetHistory::run(&mut ctx, GetHistoryInput { id: sessions[0].id })
            .unwrap()
            .plays;
        let titles: Vec<_> = plays
            .iter()
            .map(|p| {
                ctx.library
                    .track(p.track_id.unwrap())
                    .unwrap()
                    .unwrap()
                    .info
                    .title
            })
            .collect();
        assert_eq!(titles, ["B", "A"], "matched to the collection's tracks");
    }
}
