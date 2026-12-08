//! Removing tracks from the collection to a trash, restoring them, and
//! emptying it. Audio files are never deleted.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{Track, TrackId};

use crate::{Command, Context, Effect, NoInput, Result};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrackIdsInput {
    pub ids: Vec<TrackId>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CountOutput {
    pub count: u64,
}

pub struct RemoveTracks;

impl Command for RemoveTracks {
    const NAME: &'static str = "remove_tracks";
    const DESCRIPTION: &'static str = "Moves tracks to the trash: out of the collection and their playlists. restore_from_trash brings them back where they were. Their audio files aren't touched.";
    const EFFECT: Effect = Effect::Edit;
    type Input = TrackIdsInput;
    type Output = CountOutput;

    fn run(ctx: &mut Context, input: TrackIdsInput) -> Result<CountOutput> {
        Ok(CountOutput {
            count: ctx.library.trash_tracks(&input.ids)?,
        })
    }
}

pub struct ListTrash;

#[derive(Debug, Serialize, JsonSchema)]
pub struct TrashedTrack {
    #[serde(flatten)]
    pub track: Track,
    /// When it was removed, ms since the Unix epoch.
    pub trashed_at: i64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ListTrashOutput {
    /// Most recently removed first.
    pub tracks: Vec<TrashedTrack>,
}

impl Command for ListTrash {
    const NAME: &'static str = "list_trash";
    const DESCRIPTION: &'static str = "Lists the tracks in the trash, most recently removed first.";
    const EFFECT: Effect = Effect::Read;
    type Input = NoInput;
    type Output = ListTrashOutput;

    fn run(ctx: &mut Context, _: NoInput) -> Result<ListTrashOutput> {
        let tracks = ctx
            .library
            .trash()?
            .into_iter()
            .map(|(track, trashed_at)| TrashedTrack { track, trashed_at })
            .collect();
        Ok(ListTrashOutput { tracks })
    }
}

pub struct RestoreFromTrash;

impl Command for RestoreFromTrash {
    const NAME: &'static str = "restore_from_trash";
    const DESCRIPTION: &'static str =
        "Puts tracks from the trash back in the collection and in the playlists they were in.";
    const EFFECT: Effect = Effect::Edit;
    type Input = TrackIdsInput;
    type Output = CountOutput;

    fn run(ctx: &mut Context, input: TrackIdsInput) -> Result<CountOutput> {
        Ok(CountOutput {
            count: ctx.library.restore_tracks(&input.ids)?,
        })
    }
}

pub struct EmptyTrash;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmptyTrashInput {
    /// Only these tracks; omit to empty the whole trash.
    pub ids: Option<Vec<TrackId>>,
}

impl Command for EmptyTrash {
    const NAME: &'static str = "empty_trash";
    const DESCRIPTION: &'static str = "Removes tracks in the trash from TuneOx for good (all of them, or just `ids`). Their audio files stay on disk; adding a file again brings its track back.";
    const EFFECT: Effect = Effect::Edit;
    type Input = EmptyTrashInput;
    type Output = CountOutput;

    fn run(ctx: &mut Context, input: EmptyTrashInput) -> Result<CountOutput> {
        Ok(CountOutput {
            count: ctx.library.empty_trash(input.ids.as_deref())?,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use tuneox_core::TrackInfo;
    use tuneox_library::Library;

    use crate::{Context, run_json};

    fn run(ctx: &mut Context, name: &str, input: Value) -> Value {
        run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    #[test]
    fn tracks_go_to_the_trash_and_back() {
        let mut library = Library::open_in_memory().unwrap();
        let import = library.import("test", "lib").unwrap();
        let ids: Vec<i64> = ["a", "b"]
            .iter()
            .map(|n| {
                let info = TrackInfo {
                    path: format!("/m/{n}.mp3"),
                    title: n.to_string(),
                    ..Default::default()
                };
                import.upsert_track(n, &info, None).unwrap().id
            })
            .collect();
        import.commit().unwrap();
        let mut ctx = Context::new(library, None);
        let tracks = |ctx: &mut Context| run(ctx, "library_summary", json!({}))["tracks"].clone();

        assert_eq!(
            run(&mut ctx, "remove_tracks", json!({ "ids": ids }))["count"],
            2
        );
        assert_eq!(tracks(&mut ctx), 0);
        let trash = run(&mut ctx, "list_trash", json!({}));
        assert_eq!(trash["tracks"].as_array().unwrap().len(), 2);
        assert!(trash["tracks"][0]["trashed_at"].as_i64().unwrap() > 0);
        assert!(
            trash["tracks"][0]["title"].is_string(),
            "track fields inline"
        );

        run(&mut ctx, "restore_from_trash", json!({ "ids": [ids[0]] }));
        assert_eq!(tracks(&mut ctx), 1);
        assert_eq!(run(&mut ctx, "empty_trash", json!({}))["count"], 1);
        assert_eq!(run(&mut ctx, "list_trash", json!({}))["tracks"], json!([]));
        assert_eq!(tracks(&mut ctx), 1);

        // Adding the emptied track's file again brings it back.
        let again = run(&mut ctx, "add_files", json!({ "paths": ["/m/b.mp3"] }));
        assert_eq!(again["already_in_library"], 1);
        assert_eq!(tracks(&mut ctx), 2);
    }
}
