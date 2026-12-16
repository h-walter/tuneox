//! Change sets: an agent stages edits, the user sees exactly what they'd
//! change, then applies them as one undo step or discards them. Any edit
//! command can be staged; the preview runs the steps on a copy of the
//! library (with dry_run where a command writes files) and lists every row
//! they'd change.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tuneox_core::TrackId;

use crate::undo::{Edit, step_files};
use crate::{Command, Context, Effect, Error, Result, catalog, run_json, validate_json};

/// Edit commands that can't be staged: they write to sticks or copy audio
/// files (no preview could show that), or manage undo and change sets.
pub const NOT_STAGEABLE: &[&str] = &[
    "export_usb",
    "create_device_playlist",
    "rename_device_playlist",
    "move_device_playlist",
    "delete_device_playlist",
    "add_to_device_playlist",
    "remove_from_device_playlist",
    "group_into_playlists",
    "undo_device_edit",
    "save_to_stick",
    "copy_usb_tracks",
    "analyze_tracks",
    "check_audio_quality",
    "undo",
    "redo",
    StageChanges::NAME,
    ApplyChangeSet::NAME,
    DiscardChangeSet::NAME,
];

/// Rows listed in a preview; the rest are only counted.
const PREVIEW_ROWS: usize = 500;

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// An edit command, e.g. update_tracks.
    pub command: String,
    /// Its input, as the command takes it.
    #[serde(default)]
    pub input: Value,
    /// For the reviewer, e.g. where an image came from and why it matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Not sure this one is right: the reviewer is asked to look closely.
    #[serde(default)]
    pub unsure: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ColumnChange {
    pub column: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RowChange {
    /// Library table, e.g. track, playlist_track, cue.
    pub table: String,
    /// insert, update or delete.
    pub op: String,
    /// The row's primary key.
    pub key: Vec<String>,
    /// For a track row, its title.
    pub track: Option<String>,
    pub columns: Vec<ColumnChange>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct StepPreview {
    pub command: String,
    /// What the command returned when tried (with dry_run if it has one).
    pub output: Option<Value>,
    /// Why it would fail.
    pub error: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Preview {
    pub steps: Vec<StepPreview>,
    /// Library rows the change set would change, up to 500.
    pub rows: Vec<RowChange>,
    pub total_rows: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ChangeSetOutput {
    pub id: i64,
    pub title: String,
    /// When staged, ms since the Unix epoch.
    pub created_at: i64,
    /// staged, applied, discarded or failed.
    pub status: String,
    pub steps: Vec<Step>,
    /// For a staged change set: what applying it would do now.
    pub preview: Option<Preview>,
    /// The edit that applied it (undo it with undo).
    pub edit_id: Option<i64>,
    pub error: Option<String>,
}

fn steps_of(set: &tuneox_library::ChangeSet) -> Vec<Step> {
    set.steps
        .iter()
        .map(|s| Step {
            command: s.command.clone(),
            input: serde_json::from_str(&s.input).unwrap_or(Value::Null),
            note: s.note.clone(),
            unsure: s.unsure,
        })
        .collect()
}

fn output(ctx: &Context, set: tuneox_library::ChangeSet) -> Result<ChangeSetOutput> {
    let steps = steps_of(&set);
    let preview = (set.status == "staged")
        .then(|| preview(ctx, &steps))
        .transpose()?;
    Ok(ChangeSetOutput {
        id: set.id,
        title: set.title,
        created_at: set.created_at,
        status: set.status,
        steps,
        preview,
        edit_id: set.edit_id,
        error: set.error,
    })
}

/// Runs `steps` on a copy of the library and describes what changed.
fn preview(ctx: &Context, steps: &[Step]) -> Result<Preview> {
    let dir = tempfile::tempdir()?;
    let copy = ctx.library.copy_to(&dir.path().join("preview.db"))?;
    let mut trial = Context::new(copy, None);
    trial.batch = true;
    let catalog = catalog();
    // SAFETY: ended below, while `trial` is alive.
    let recording = unsafe { trial.library.record() }?;
    let mut previews = Vec::new();
    for step in steps {
        let mut input = step.input.clone();
        let writes_files = catalog.iter().any(|c| {
            c.name == step.command && c.input_schema["properties"].get("dry_run").is_some()
        });
        if writes_files && let Value::Object(map) = &mut input {
            map.insert("dry_run".into(), json!(true));
        }
        let outcome = run_json(&mut trial, &step.command, input);
        previews.push(StepPreview {
            command: step.command.clone(),
            error: outcome.as_ref().err().map(|e| e.to_string()),
            output: outcome.ok(),
        });
    }
    let changes = recording.into_changes()?;
    let (rows, total_rows) = trial.library.describe(&changes, PREVIEW_ROWS)?;
    let title = |id: &str| -> Option<String> {
        let id: TrackId = id.parse().ok()?;
        let track = trial.library.track(id).ok().flatten();
        let track = track.or_else(|| ctx.library.track(id).ok().flatten())?;
        Some(track.info.title)
    };
    let rows = rows
        .into_iter()
        .map(|r| RowChange {
            track: (r.table == "track")
                .then(|| r.key.first().and_then(|k| title(k)))
                .flatten(),
            table: r.table,
            op: r.op.to_string(),
            key: r.key,
            columns: r
                .columns
                .into_iter()
                // Bookkeeping, not something to review.
                .filter(|(column, _, _)| column != "updated_at" && !column.ends_with("_edited"))
                .map(|(column, before, after)| ColumnChange {
                    column,
                    before,
                    after,
                })
                .collect(),
        })
        .collect();
    Ok(Preview {
        steps: previews,
        rows,
        total_rows,
    })
}

fn find(ctx: &Context, id: i64) -> Result<tuneox_library::ChangeSet> {
    ctx.library
        .change_set(id)?
        .ok_or_else(|| Error::NotFound(format!("change set {id}")))
}

pub struct StageChanges;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StageChangesInput {
    /// What it does, for the person reviewing it, e.g. "Fix artist names".
    pub title: String,
    /// Edit commands to run in order when it's applied.
    pub steps: Vec<Step>,
}

impl Command for StageChanges {
    const NAME: &'static str = "stage_changes";
    const DESCRIPTION: &'static str = "Stages edits for the user to review instead of making them now: a list of edit commands with their input (e.g. update_tracks, write_file_tags, create_playlist). Nothing changes until apply_change_set. Returns the change set with a preview: each step's result and every library row it would change, before and after. Use for bulk or uncertain edits. Stick writes can't be staged.";
    const EFFECT: Effect = Effect::Edit;
    type Input = StageChangesInput;
    type Output = ChangeSetOutput;

    fn run(ctx: &mut Context, input: StageChangesInput) -> Result<ChangeSetOutput> {
        if input.steps.is_empty() {
            return Err(Error::InvalidInput(
                "a change set needs at least one step".into(),
            ));
        }
        let catalog = catalog();
        let mut stored = Vec::new();
        for (i, step) in input.steps.iter().enumerate() {
            let info = catalog
                .iter()
                .find(|c| c.name == step.command)
                .ok_or_else(|| Error::UnknownCommand(step.command.clone()))?;
            if info.effect != Effect::Edit || info.player || NOT_STAGEABLE.contains(&info.name) {
                return Err(Error::InvalidInput(format!(
                    "step {}: {} can't be staged; only library edits can",
                    i + 1,
                    info.name
                )));
            }
            validate_json(&step.command, step.input.clone())
                .map_err(|e| Error::InvalidInput(format!("step {}: {e}", i + 1)))?;
            stored.push(tuneox_library::StagedStep {
                command: step.command.clone(),
                input: step.input.to_string(),
                note: step.note.clone(),
                unsure: step.unsure,
            });
        }
        let id = ctx.library.stage_change_set(&input.title, &stored)?;
        output(ctx, find(ctx, id)?)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangeSetIdInput {
    pub id: i64,
}

pub struct GetChangeSet;

impl Command for GetChangeSet {
    const NAME: &'static str = "get_change_set";
    const DESCRIPTION: &'static str = "One change set: its steps, status and, while it's staged, a fresh preview of what applying it would change.";
    const EFFECT: Effect = Effect::Read;
    type Input = ChangeSetIdInput;
    type Output = ChangeSetOutput;

    fn run(ctx: &mut Context, input: ChangeSetIdInput) -> Result<ChangeSetOutput> {
        output(ctx, find(ctx, input.id)?)
    }
}

pub struct ListChangeSets;

#[derive(Debug, Serialize, JsonSchema)]
pub struct ChangeSetSummary {
    pub id: i64,
    pub title: String,
    pub created_at: i64,
    pub status: String,
    pub steps: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ListChangeSetsOutput {
    /// Newest first.
    pub change_sets: Vec<ChangeSetSummary>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListChangeSetsInput {
    /// Only these: staged, applied, discarded or failed.
    pub status: Option<String>,
}

impl Command for ListChangeSets {
    const NAME: &'static str = "list_change_sets";
    const DESCRIPTION: &'static str = "Lists recent change sets, newest first, optionally only those with one status (e.g. staged, waiting for review).";
    const EFFECT: Effect = Effect::Read;
    type Input = ListChangeSetsInput;
    type Output = ListChangeSetsOutput;

    fn run(ctx: &mut Context, input: ListChangeSetsInput) -> Result<ListChangeSetsOutput> {
        Ok(ListChangeSetsOutput {
            change_sets: ctx
                .library
                .change_sets(100)?
                .into_iter()
                .filter(|s| input.status.as_ref().is_none_or(|st| *st == s.status))
                .map(|s| ChangeSetSummary {
                    steps: s.steps.len(),
                    id: s.id,
                    title: s.title,
                    created_at: s.created_at,
                    status: s.status,
                })
                .collect(),
        })
    }
}

pub struct ApplyChangeSet;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplyChangeSetInput {
    pub id: i64,
    /// Apply only these steps (1-based); default all.
    pub steps: Option<Vec<usize>>,
    /// Leave these tracks out of every step that lists track `ids` (a step
    /// left with none is skipped), e.g. artwork the reviewer unticked.
    #[serde(default)]
    pub exclude_track_ids: Vec<TrackId>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ApplyChangeSetOutput {
    /// applied, or failed (then nothing was changed).
    pub status: String,
    /// The one edit it made; undo reverses all of it.
    pub edit: Option<Edit>,
    /// Each applied step's output.
    pub outputs: Vec<Value>,
    pub error: Option<String>,
}

impl Command for ApplyChangeSet {
    const NAME: &'static str = "apply_change_set";
    const DESCRIPTION: &'static str = "Applies a staged change set, or only some of its steps, as one edit: a single undo reverses all of it. If any step fails, everything it did is reversed and the change set is marked failed.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ApplyChangeSetInput;
    type Output = ApplyChangeSetOutput;

    fn run(ctx: &mut Context, input: ApplyChangeSetInput) -> Result<ApplyChangeSetOutput> {
        let set = find(ctx, input.id)?;
        if set.status != "staged" {
            return Err(Error::InvalidInput(format!(
                "change set {} is {}, not staged",
                set.id, set.status
            )));
        }
        let steps = steps_of(&set);
        let chosen: Vec<&Step> = match &input.steps {
            None => steps.iter().collect(),
            Some(numbers) => numbers
                .iter()
                .map(|&n| {
                    n.checked_sub(1).and_then(|i| steps.get(i)).ok_or_else(|| {
                        Error::InvalidInput(format!("there's no step {n} in change set {}", set.id))
                    })
                })
                .collect::<Result<_>>()?,
        };

        ctx.batch = true;
        // SAFETY: finished below, while `ctx.library` is alive.
        let recording = unsafe { ctx.library.record() };
        let mut outputs = Vec::new();
        let mut failure = None;
        if recording.is_ok() {
            for (i, step) in chosen.iter().enumerate() {
                let mut step_input = step.input.clone();
                if let Some(Value::Array(ids)) = step_input.get_mut("ids") {
                    ids.retain(|id| {
                        !serde_json::from_value::<TrackId>(id.clone())
                            .is_ok_and(|id| input.exclude_track_ids.contains(&id))
                    });
                    if ids.is_empty() {
                        continue;
                    }
                }
                match run_json(ctx, &step.command, step_input) {
                    Ok(out) => outputs.push(out),
                    Err(e) => {
                        failure = Some(format!("step {} ({}): {e}", i + 1, step.command));
                        break;
                    }
                }
            }
        }
        ctx.batch = false;
        ctx.library.refresh_smart_folders(true)?;
        let edit = ctx.library.finish(recording?, ApplyChangeSet::NAME)?;

        if let Some(error) = failure {
            // Put back whatever the steps before the failure did.
            if let Some(edit) = &edit {
                ctx.library.undo(Some(edit.id))?;
                step_files(ctx, Some(edit.clone()), true)?;
            }
            ctx.library
                .close_change_set(set.id, "failed", None, Some(&error))?;
            return Ok(ApplyChangeSetOutput {
                status: "failed".into(),
                edit: None,
                outputs,
                error: Some(error),
            });
        }
        let edit_id = edit.as_ref().map(|e| e.id);
        ctx.library
            .close_change_set(set.id, "applied", edit_id, None)?;
        Ok(ApplyChangeSetOutput {
            status: "applied".into(),
            edit: edit.map(Edit::from),
            outputs,
            error: None,
        })
    }
}

pub struct DiscardChangeSet;

impl Command for DiscardChangeSet {
    const NAME: &'static str = "discard_change_set";
    const DESCRIPTION: &'static str = "Discards a staged change set without applying it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ChangeSetIdInput;
    type Output = ChangeSetOutput;

    fn run(ctx: &mut Context, input: ChangeSetIdInput) -> Result<ChangeSetOutput> {
        let set = find(ctx, input.id)?;
        if set.status != "staged" {
            return Err(Error::InvalidInput(format!(
                "change set {} is {}, not staged",
                set.id, set.status
            )));
        }
        ctx.library
            .close_change_set(set.id, "discarded", None, None)?;
        output(ctx, find(ctx, input.id)?)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use tuneox_library::Library;

    use crate::{Context, run_json};

    fn run(ctx: &mut Context, name: &str, input: Value) -> Value {
        run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn names(ctx: &Context) -> Vec<String> {
        ctx.library
            .playlists()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect()
    }

    #[test]
    fn staged_edits_change_nothing_until_applied_as_one_undo_step() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&path).unwrap(), Some(path));
        let warm = run(&mut ctx, "create_playlist", json!({ "name": "Warm-up" }))["id"].clone();

        let staged = run(
            &mut ctx,
            "stage_changes",
            json!({ "title": "Tidy playlists", "steps": [
                { "command": "rename_playlist", "input": { "id": warm, "name": "Opening" } },
                { "command": "create_playlist", "input": { "name": "Peak" } },
            ]}),
        );
        assert_eq!(names(&ctx), ["Warm-up"], "staging changes nothing");
        let rows = staged["preview"]["rows"].as_array().unwrap();
        let rename = rows
            .iter()
            .find(|r| r["op"] == "update" && r["table"] == "playlist")
            .unwrap();
        assert_eq!(rename["columns"][0]["column"], "name");
        assert_eq!(rename["columns"][0]["before"], "Warm-up");
        assert_eq!(rename["columns"][0]["after"], "Opening");
        assert!(
            rows.iter()
                .any(|r| r["op"] == "insert" && r["table"] == "playlist")
        );

        // Not every command can be staged, and bad input is caught up front.
        for (step, why) in [
            (
                json!({ "command": "export_usb", "input": {} }),
                "can't be staged",
            ),
            (
                json!({ "command": "deck_play", "input": {} }),
                "can't be staged",
            ),
            (
                json!({ "command": "rename_playlist", "input": { "nme": "x" } }),
                "step 1",
            ),
        ] {
            let err = run_json(
                &mut ctx,
                "stage_changes",
                json!({ "title": "x", "steps": [step] }),
            );
            assert!(err.unwrap_err().to_string().contains(why));
        }

        let applied = run(&mut ctx, "apply_change_set", json!({ "id": staged["id"] }));
        assert_eq!(applied["status"], "applied");
        assert_eq!(names(&ctx), ["Opening", "Peak"]);
        let edits = run(&mut ctx, "list_history_of_edits", json!({}));
        assert_eq!(
            edits["edits"][0]["command"], "apply_change_set",
            "one edit for the set"
        );
        assert_eq!(edits["edits"][1]["command"], "create_playlist");
        run(&mut ctx, "undo", json!({}));
        assert_eq!(names(&ctx), ["Warm-up"], "one undo reverses all of it");

        // A failing step reverses the ones before it.
        let staged = run(
            &mut ctx,
            "stage_changes",
            json!({ "title": "Breaks", "steps": [
                { "command": "rename_playlist", "input": { "id": warm, "name": "Gone soon" } },
                { "command": "rename_playlist", "input": { "id": 999, "name": "No such" } },
            ]}),
        );
        assert!(
            staged["preview"]["steps"][1]["error"].is_string(),
            "the preview shows it"
        );
        let failed = run(&mut ctx, "apply_change_set", json!({ "id": staged["id"] }));
        assert_eq!(failed["status"], "failed");
        assert_eq!(names(&ctx), ["Warm-up"]);
        let err = run_json(&mut ctx, "apply_change_set", json!({ "id": staged["id"] }));
        assert!(err.unwrap_err().to_string().contains("failed, not staged"));

        let listed = run(&mut ctx, "list_change_sets", json!({ "status": "failed" }));
        assert_eq!(listed["change_sets"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn reviewers_see_notes_and_can_leave_tracks_out() {
        let mut lib = Library::open_in_memory().unwrap();
        let import = lib.import("test", "db").unwrap();
        let ids: Vec<i64> = ["a", "b", "c"]
            .iter()
            .map(|n| {
                let info = tuneox_core::TrackInfo {
                    path: format!("/m/{n}.mp3"),
                    title: n.to_string(),
                    ..Default::default()
                };
                import.upsert_track(n, &info, None).unwrap().id
            })
            .collect();
        import.commit().unwrap();
        let mut ctx = Context::new(lib, None);
        let staged = run(
            &mut ctx,
            "stage_changes",
            json!({ "title": "Genres", "steps": [
                { "command": "update_tracks", "input": { "ids": ids, "genre": "House" },
                  "note": "from Discogs", "unsure": true },
                { "command": "update_tracks", "input": { "ids": [ids[2]], "genre": "Techno" } },
            ]}),
        );
        let got = run(&mut ctx, "get_change_set", json!({ "id": staged["id"] }));
        assert_eq!(got["steps"][0]["note"], "from Discogs");
        assert_eq!(got["steps"][0]["unsure"], true);
        assert_eq!(got["steps"][1]["unsure"], false);

        // Leaving track c out drops it from the first step and skips the
        // second, which only had c.
        run(
            &mut ctx,
            "apply_change_set",
            json!({ "id": staged["id"], "exclude_track_ids": [ids[2]] }),
        );
        let genres: Vec<_> = ids
            .iter()
            .map(|&id| ctx.library.track(id).unwrap().unwrap().info.genre)
            .collect();
        assert_eq!(genres, [Some("House".into()), Some("House".into()), None]);
    }
}
