//! Library-wide undo: every edit command is recorded (see `run_typed`), and
//! these commands step back and forth through the record.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Command, Context, Effect, Result};

/// Edit commands that aren't recorded: undo and redo move through the
/// record, and analysis only adds what it can make again (waveforms are
/// hundreds of KB a track).
pub(crate) const UNRECORDED: &[&str] = &[
    Undo::NAME,
    Redo::NAME,
    crate::analysis::AnalyzeTracks::NAME,
    // Settings live in their own file; setting them back undoes a change.
    crate::SetPlayerSettings::NAME,
    crate::SetSettings::NAME,
    crate::SetAudioDevice::NAME,
    crate::SaveRelatedTracksRule::NAME,
    // Replaces the record itself; it saves the library first instead.
    crate::RestoreLibrary::NAME,
    // A measurement, not an edit.
    crate::CheckAudioQuality::NAME,
    // Staging isn't a library edit; applying records itself as one.
    crate::StageChanges::NAME,
    crate::DiscardChangeSet::NAME,
    crate::ApplyChangeSet::NAME,
    // Opening a stick mirrors its tracks so they play; the app does it on
    // every visit and stick change, and undoing it would pull them out from
    // under the open stick.
    crate::ImportUsbTracks::NAME,
    // Copies library edits out to the stick; the library isn't changed.
    crate::SaveToStick::NAME,
];

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Edit {
    pub id: i64,
    /// The command that made it, e.g. `update_tracks`.
    pub command: String,
    /// When, in ms since the Unix epoch.
    pub made_at: i64,
    /// How many rows of the library it changed.
    pub rows: u32,
    /// How many audio files it wrote tags into.
    pub files: u32,
    /// Undone, and waiting to be redone.
    pub undone: bool,
    /// TuneOx made it by itself (a stick plugged in, a watched folder).
    pub background: bool,
}

impl From<tuneox_library::Edit> for Edit {
    fn from(e: tuneox_library::Edit) -> Self {
        Self {
            id: e.id,
            background: tuneox_library::BACKGROUND.contains(&e.command.as_str()),
            command: e.command,
            made_at: e.made_at,
            rows: e.rows,
            files: e.files,
            undone: e.undone,
        }
    }
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StepInput {
    /// Only step if the next edit is this one (from list_history_of_edits),
    /// so a change made meanwhile isn't undone by mistake.
    pub id: Option<i64>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct StepOutput {
    /// The edit undone or redone; absent if there was nothing to do.
    pub edit: Option<Edit>,
    /// Audio files whose tags couldn't be put back (moved, deleted, locked).
    /// The library itself was still undone or redone.
    pub file_errors: Vec<String>,
}

/// Undoes (or redoes) an edit's writes into audio files: their tags go back
/// to the values before (or after) it.
pub(crate) fn step_files(
    ctx: &Context,
    edit: Option<tuneox_library::Edit>,
    undo: bool,
) -> Result<StepOutput> {
    let mut file_errors = Vec::new();
    if let Some(edit) = &edit {
        let mut writes = ctx.library.file_writes(edit.id)?;
        if undo {
            writes.reverse();
        }
        for w in writes {
            let values = if undo { &w.before } else { &w.after };
            if let Err(e) = crate::file_tags::restore(&w.path, values) {
                file_errors.push(e);
            }
        }
    }
    Ok(StepOutput {
        edit: edit.map(Edit::from),
        file_errors,
    })
}

pub struct Undo;

impl Command for Undo {
    const NAME: &'static str = "undo";
    const DESCRIPTION: &'static str = "Undoes the newest library edit not yet undone, whoever made it (the app, the CLI or an MCP client): tags, playlists, trash, cues (the decks' too), grids, imports, and tags it wrote into audio files. Edits undo newest first; pass id to undo only that edit (it may be under edits marked background). Fails, changing nothing, if the same values were changed since outside the record. Doesn't touch USB sticks (see undo_device_edit).";
    const EFFECT: Effect = Effect::Edit;
    type Input = StepInput;
    type Output = StepOutput;

    fn run(ctx: &mut Context, input: StepInput) -> Result<StepOutput> {
        let edit = ctx.library.undo(input.id)?;
        ctx.library.refresh_smart_folders(true)?;
        step_files(ctx, edit, true)
    }
}

pub struct Redo;

impl Command for Redo {
    const NAME: &'static str = "redo";
    const DESCRIPTION: &'static str = "Redoes the oldest undone library edit. Any new edit after an undo ends what can be redone. Pass id to redo only that edit.";
    const EFFECT: Effect = Effect::Edit;
    type Input = StepInput;
    type Output = StepOutput;

    fn run(ctx: &mut Context, input: StepInput) -> Result<StepOutput> {
        let edit = ctx.library.redo(input.id)?;
        ctx.library.refresh_smart_folders(true)?;
        step_files(ctx, edit, false)
    }
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListEditsInput {
    /// At most this many, default 20. The last 100 are kept.
    pub limit: Option<u32>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ListEditsOutput {
    /// Newest first.
    pub edits: Vec<Edit>,
}

pub struct ListHistoryOfEdits;

impl Command for ListHistoryOfEdits {
    const NAME: &'static str = "list_history_of_edits";
    const DESCRIPTION: &'static str = "Lists recent library edits, newest first: which command, when, how many rows, and whether it's undone. Use before undo to check what it will reverse.";
    const EFFECT: Effect = Effect::Read;
    type Input = ListEditsInput;
    type Output = ListEditsOutput;

    fn run(ctx: &mut Context, input: ListEditsInput) -> Result<ListEditsOutput> {
        Ok(ListEditsOutput {
            edits: ctx
                .library
                .edits(input.limit.unwrap_or(20))?
                .into_iter()
                .map(Edit::from)
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tuneox_library::Library;

    use crate::{Context, run_json};

    #[test]
    fn the_tag_list_is_edited_and_undone() {
        let mut library = Library::open_in_memory().unwrap();
        let import = library.import("test", "lib").unwrap();
        for id in ["1", "2", "3"] {
            let info = tuneox_core::TrackInfo {
                path: format!("/{id}.mp3"),
                title: id.into(),
                ..Default::default()
            };
            import.upsert_track(id, &info, None).unwrap();
        }
        import.commit().unwrap();
        let mut ctx = Context::new(library, None);
        let titles = |v: serde_json::Value| -> Vec<String> {
            v.as_array()
                .unwrap()
                .iter()
                .map(|t| t["title"].as_str().unwrap().to_string())
                .collect()
        };
        let ids: Vec<i64> = run_json(&mut ctx, "list_tracks", json!({})).unwrap()["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_i64().unwrap())
            .collect();
        let list = run_json(
            &mut ctx,
            "set_tag_list",
            json!({ "track_ids": [ids[2], ids[0]] }),
        )
        .unwrap();
        assert_eq!(titles(list), ["3", "1"]);
        let list = run_json(
            &mut ctx,
            "set_tag_list",
            json!({ "add": [ids[0], ids[1]], "remove": [ids[2]] }),
        )
        .unwrap();
        assert_eq!(titles(list), ["1", "2"], "a track is on it once");
        run_json(&mut ctx, "undo", json!({})).unwrap();
        assert_eq!(
            titles(run_json(&mut ctx, "get_tag_list", json!({})).unwrap()),
            ["3", "1"]
        );
        assert!(run_json(&mut ctx, "set_tag_list", json!({ "add": [999] })).is_err());
    }

    #[test]
    fn any_edit_command_can_be_undone() {
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let made = run_json(&mut ctx, "create_playlist", json!({ "name": "Warm-up" })).unwrap();
        run_json(
            &mut ctx,
            "rename_playlist",
            json!({ "id": made["id"], "name": "Peak" }),
        )
        .unwrap();
        run_json(&mut ctx, "list_playlists", json!({})).unwrap();

        let edits = run_json(&mut ctx, "list_history_of_edits", json!({})).unwrap();
        let commands: Vec<_> = edits["edits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["command"].clone())
            .collect();
        assert_eq!(
            commands,
            [json!("rename_playlist"), json!("create_playlist")],
            "reads aren't recorded"
        );

        let undone = run_json(&mut ctx, "undo", json!({})).unwrap();
        assert_eq!(undone["edit"]["command"], "rename_playlist");
        assert_eq!(ctx.library.playlists().unwrap()[0].name, "Warm-up");
        run_json(&mut ctx, "undo", json!({})).unwrap();
        assert!(ctx.library.playlists().unwrap().is_empty());
        assert_eq!(
            run_json(&mut ctx, "undo", json!({})).unwrap()["edit"],
            json!(null)
        );
        run_json(&mut ctx, "redo", json!({})).unwrap();
        assert_eq!(ctx.library.playlists().unwrap()[0].name, "Warm-up");
        let edits = run_json(&mut ctx, "list_history_of_edits", json!({})).unwrap();
        assert_eq!(
            edits["edits"].as_array().unwrap().len(),
            2,
            "undo and redo aren't edits"
        );
    }
}
