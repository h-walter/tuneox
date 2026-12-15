//! My Tags: rekordbox's tag columns and tags, brought in by
//! `import_rekordbox`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::TrackId;

use crate::{Command, Context, CountOutput, Effect, Error, NoInput, Result};

#[derive(Debug, Serialize, JsonSchema)]
pub struct MyTagInfo {
    pub id: i64,
    /// The column this tag is in; null for a column.
    pub parent_id: Option<i64>,
    pub name: String,
    /// Collection tracks with this tag.
    pub tracks: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ListMyTagsOutput {
    /// Columns first, then the tags in each, in rekordbox's order.
    pub tags: Vec<MyTagInfo>,
}

pub struct ListMyTags;

impl Command for ListMyTags {
    const NAME: &'static str = "list_my_tags";
    const DESCRIPTION: &'static str = "Lists My Tags: the columns (Genre, Situation, ...) and the tags in each, with how many collection tracks have each tag.";
    const EFFECT: Effect = Effect::Read;
    type Input = NoInput;
    type Output = ListMyTagsOutput;

    fn run(ctx: &mut Context, _: NoInput) -> Result<ListMyTagsOutput> {
        list(ctx)
    }
}

/// The `myTagsInComment` setting: My Tags kept at the front of comments.
pub(crate) const IN_COMMENT: &str = "myTagsInComment";

/// After an edit that changes which tags tracks have, or their names or
/// order: rewrites the comments' My Tag blocks when the setting is on.
pub(crate) fn sync_comments(ctx: &Context) -> Result<()> {
    if crate::app_settings::read(ctx)?
        .get(IN_COMMENT)
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        ctx.library.sync_my_tag_comments(true)?;
    }
    Ok(())
}

/// Every column and tag, as `list_my_tags` gives them.
fn list(ctx: &Context) -> Result<ListMyTagsOutput> {
    {
        Ok(ListMyTagsOutput {
            tags: ctx
                .library
                .my_tags()?
                .into_iter()
                .map(|t| MyTagInfo {
                    id: t.id,
                    parent_id: t.parent_id,
                    name: t.name,
                    tracks: t.tracks,
                })
                .collect(),
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetMyTagTracksInput {
    /// A tag's ID, from `list_my_tags`.
    pub id: i64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct GetMyTagTracksOutput {
    pub track_ids: Vec<TrackId>,
}

pub struct GetMyTagTracks;

impl Command for GetMyTagTracks {
    const NAME: &'static str = "get_my_tag_tracks";
    const DESCRIPTION: &'static str = "The collection tracks that have a My Tag.";
    const EFFECT: Effect = Effect::Read;
    type Input = GetMyTagTracksInput;
    type Output = GetMyTagTracksOutput;

    fn run(ctx: &mut Context, input: GetMyTagTracksInput) -> Result<GetMyTagTracksOutput> {
        if !ctx.library.my_tags()?.iter().any(|t| t.id == input.id) {
            return Err(Error::NotFound(format!("My Tag {}", input.id)));
        }
        Ok(GetMyTagTracksOutput {
            track_ids: ctx.library.my_tag_tracks(input.id)?,
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateMyTagInput {
    pub name: String,
    /// The column to add the tag to; omit to add a column.
    #[serde(default)]
    pub column_id: Option<i64>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CreateMyTagOutput {
    pub id: i64,
}

pub struct CreateMyTag;

impl Command for CreateMyTag {
    const NAME: &'static str = "create_my_tag";
    const DESCRIPTION: &'static str = "Adds a My Tag at the end of a column (column_id), or a new column when column_id is omitted.";
    const EFFECT: Effect = Effect::Edit;
    type Input = CreateMyTagInput;
    type Output = CreateMyTagOutput;

    fn run(ctx: &mut Context, input: CreateMyTagInput) -> Result<CreateMyTagOutput> {
        Ok(CreateMyTagOutput {
            id: ctx.library.create_my_tag(input.column_id, &input.name)?,
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameMyTagInput {
    pub id: i64,
    pub name: String,
}

pub struct RenameMyTag;

impl Command for RenameMyTag {
    const NAME: &'static str = "rename_my_tag";
    const DESCRIPTION: &'static str = "Renames a My Tag or column. Returns every column and tag.";
    const EFFECT: Effect = Effect::Edit;
    type Input = RenameMyTagInput;
    type Output = ListMyTagsOutput;

    fn run(ctx: &mut Context, input: RenameMyTagInput) -> Result<ListMyTagsOutput> {
        ctx.library.rename_my_tag(input.id, &input.name)?;
        sync_comments(ctx)?;
        list(ctx)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveMyTagInput {
    pub id: i64,
    /// Where it goes among its siblings, from 0; past the end means last.
    pub position: u32,
    /// For a tag: the column to move it to (default: its own).
    #[serde(default)]
    pub column_id: Option<i64>,
}

pub struct MoveMyTag;

impl Command for MoveMyTag {
    const NAME: &'static str = "move_my_tag";
    const DESCRIPTION: &'static str =
        "Reorders a My Tag column, or moves a tag within its column or to another column.";
    const EFFECT: Effect = Effect::Edit;
    type Input = MoveMyTagInput;
    type Output = ListMyTagsOutput;

    fn run(ctx: &mut Context, input: MoveMyTagInput) -> Result<ListMyTagsOutput> {
        ctx.library
            .move_my_tag(input.id, input.column_id, input.position)?;
        sync_comments(ctx)?;
        list(ctx)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MyTagIdInput {
    pub id: i64,
}

pub struct DeleteMyTag;

impl Command for DeleteMyTag {
    const NAME: &'static str = "delete_my_tag";
    const DESCRIPTION: &'static str = "Deletes a My Tag (taking it off its tracks), or a column with all its tags. Re-imports from rekordbox don't bring it back. Returns how many tags and columns went.";
    const EFFECT: Effect = Effect::Edit;
    type Input = MyTagIdInput;
    type Output = CountOutput;

    fn run(ctx: &mut Context, input: MyTagIdInput) -> Result<CountOutput> {
        let count = ctx.library.delete_my_tag(input.id)?;
        sync_comments(ctx)?;
        Ok(CountOutput { count })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TagTracksInput {
    /// A tag (not a column), from `list_my_tags`.
    pub id: i64,
    pub track_ids: Vec<TrackId>,
}

pub struct TagTracks;

impl Command for TagTracks {
    const NAME: &'static str = "tag_tracks";
    const DESCRIPTION: &'static str =
        "Puts a My Tag on tracks. Returns how many didn't have it yet.";
    const EFFECT: Effect = Effect::Edit;
    type Input = TagTracksInput;
    type Output = CountOutput;

    fn run(ctx: &mut Context, input: TagTracksInput) -> Result<CountOutput> {
        let count = ctx.library.tag_tracks(input.id, &input.track_ids)?;
        sync_comments(ctx)?;
        Ok(CountOutput { count })
    }
}

pub struct UntagTracks;

impl Command for UntagTracks {
    const NAME: &'static str = "untag_tracks";
    const DESCRIPTION: &'static str = "Takes a My Tag off tracks. Returns how many had it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = TagTracksInput;
    type Output = CountOutput;

    fn run(ctx: &mut Context, input: TagTracksInput) -> Result<CountOutput> {
        let count = ctx.library.untag_tracks(input.id, &input.track_ids)?;
        sync_comments(ctx)?;
        Ok(CountOutput { count })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TracksMyTagsInput {
    pub track_ids: Vec<TrackId>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TrackMyTag {
    pub track_id: TrackId,
    pub my_tag_id: i64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TracksMyTagsOutput {
    pub tags: Vec<TrackMyTag>,
}

pub struct GetTracksMyTags;

impl Command for GetTracksMyTags {
    const NAME: &'static str = "get_tracks_my_tags";
    const DESCRIPTION: &'static str = "Which My Tags each of these tracks has.";
    const EFFECT: Effect = Effect::Read;
    type Input = TracksMyTagsInput;
    type Output = TracksMyTagsOutput;

    fn run(ctx: &mut Context, input: TracksMyTagsInput) -> Result<TracksMyTagsOutput> {
        Ok(TracksMyTagsOutput {
            tags: ctx
                .library
                .tags_of(&input.track_ids)?
                .into_iter()
                .map(|(track_id, my_tag_id)| TrackMyTag {
                    track_id,
                    my_tag_id,
                })
                .collect(),
        })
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

    fn names(ctx: &mut Context) -> Vec<String> {
        run(ctx, "list_my_tags", json!({}))["tags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| format!("{}:{}", t["name"].as_str().unwrap(), t["tracks"]))
            .collect()
    }

    #[test]
    fn my_tags_are_made_edited_and_put_on_tracks() {
        let mut lib = Library::open_in_memory().unwrap();
        let import = lib.import("files", "test").unwrap();
        let info = |p: &str| tuneox_core::TrackInfo {
            path: p.into(),
            title: p.into(),
            ..Default::default()
        };
        let a = import
            .upsert_track("a", &info("/m/a.mp3"), None)
            .unwrap()
            .id;
        let b = import
            .upsert_track("b", &info("/m/b.mp3"), None)
            .unwrap()
            .id;
        import.commit().unwrap();
        let mut ctx = Context::new(lib, None);

        let mood = run(&mut ctx, "create_my_tag", json!({ "name": "Mood" }))["id"].clone();
        let dark = run(
            &mut ctx,
            "create_my_tag",
            json!({ "name": "Dark", "column_id": mood }),
        )["id"]
            .clone();
        let warm = run(
            &mut ctx,
            "create_my_tag",
            json!({ "name": " Warm ", "column_id": mood }),
        )["id"]
            .clone();
        assert!(
            run_json(
                &mut ctx,
                "create_my_tag",
                json!({ "name": "x", "column_id": dark })
            )
            .is_err(),
            "tags don't nest"
        );
        assert!(run_json(&mut ctx, "create_my_tag", json!({ "name": "  " })).is_err());
        assert!(
            run_json(
                &mut ctx,
                "create_my_tag",
                json!({ "name": "dark", "column_id": mood })
            )
            .is_err(),
            "two tags in a column can't share a name"
        );
        assert!(run_json(&mut ctx, "create_my_tag", json!({ "name": "MOOD" })).is_err());
        assert!(
            run_json(
                &mut ctx,
                "rename_my_tag",
                json!({ "id": warm, "name": "Dark" })
            )
            .is_err()
        );
        let other = run(&mut ctx, "create_my_tag", json!({ "name": "Other" }))["id"].clone();
        let dark2 = run(
            &mut ctx,
            "create_my_tag",
            json!({ "name": "Dark", "column_id": other }),
        )["id"]
            .clone();
        assert!(
            run_json(
                &mut ctx,
                "move_my_tag",
                json!({ "id": dark2, "column_id": mood, "position": 0 })
            )
            .is_err(),
            "nor by moving one in"
        );
        run(&mut ctx, "delete_my_tag", json!({ "id": other }));

        let tagged = run(
            &mut ctx,
            "tag_tracks",
            json!({ "id": dark, "track_ids": [a, b] }),
        );
        assert_eq!(tagged["count"], 2);
        assert_eq!(
            run(
                &mut ctx,
                "tag_tracks",
                json!({ "id": dark, "track_ids": [a] })
            )["count"],
            0
        );
        assert!(
            run_json(
                &mut ctx,
                "tag_tracks",
                json!({ "id": mood, "track_ids": [a] })
            )
            .is_err(),
            "not a column"
        );
        run(
            &mut ctx,
            "tag_tracks",
            json!({ "id": warm, "track_ids": [a] }),
        );
        assert_eq!(names(&mut ctx), ["Mood:0", "Dark:2", "Warm:1"]);
        let of_a = run(&mut ctx, "get_tracks_my_tags", json!({ "track_ids": [a] }));
        assert_eq!(of_a["tags"].as_array().unwrap().len(), 2);

        assert_eq!(
            run(
                &mut ctx,
                "untag_tracks",
                json!({ "id": dark, "track_ids": [b] })
            )["count"],
            1
        );
        run(
            &mut ctx,
            "rename_my_tag",
            json!({ "id": dark, "name": "Moody" }),
        );
        run(
            &mut ctx,
            "move_my_tag",
            json!({ "id": warm, "position": 0 }),
        );
        assert_eq!(names(&mut ctx), ["Mood:0", "Warm:1", "Moody:1"]);

        // Every edit can be undone.
        run(&mut ctx, "undo", json!({}));
        assert_eq!(names(&mut ctx), ["Mood:0", "Moody:1", "Warm:1"]);

        // Deleting a column takes its tags with it.
        assert_eq!(
            run(&mut ctx, "delete_my_tag", json!({ "id": mood }))["count"],
            3
        );
        assert!(names(&mut ctx).is_empty());
        run(&mut ctx, "undo", json!({}));
        assert_eq!(names(&mut ctx).len(), 3);
    }

    #[test]
    fn my_tags_go_into_comments_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        let mut lib = Library::open(&db).unwrap();
        let import = lib.import("files", "test").unwrap();
        let a = import
            .upsert_track(
                "a",
                &tuneox_core::TrackInfo {
                    path: "/m/a.mp3".into(),
                    title: "a".into(),
                    comment: Some("great intro".into()),
                    ..Default::default()
                },
                None,
            )
            .unwrap()
            .id;
        import.commit().unwrap();
        let mut ctx = Context::new(lib, Some(db));
        let comment = |ctx: &mut Context| {
            run(ctx, "get_track", json!({ "id": a }))["track"]["comment"].clone()
        };

        let genre = run(&mut ctx, "create_my_tag", json!({ "name": "Genre" }))["id"].clone();
        let mood = run(&mut ctx, "create_my_tag", json!({ "name": "Mood" }))["id"].clone();
        let techno = run(
            &mut ctx,
            "create_my_tag",
            json!({ "name": "Techno", "column_id": genre }),
        )["id"]
            .clone();
        let dark = run(
            &mut ctx,
            "create_my_tag",
            json!({ "name": "Dark", "column_id": mood }),
        )["id"]
            .clone();
        run(
            &mut ctx,
            "tag_tracks",
            json!({ "id": dark, "track_ids": [a] }),
        );
        run(
            &mut ctx,
            "tag_tracks",
            json!({ "id": techno, "track_ids": [a] }),
        );
        assert_eq!(comment(&mut ctx), "great intro", "off by default");

        run(
            &mut ctx,
            "set_settings",
            json!({ "settings": { "myTagsInComment": true } }),
        );
        assert_eq!(
            comment(&mut ctx),
            "/* Techno / Dark */ great intro",
            "column order"
        );
        run(
            &mut ctx,
            "untag_tracks",
            json!({ "id": techno, "track_ids": [a] }),
        );
        assert_eq!(comment(&mut ctx), "/* Dark */ great intro");
        run(&mut ctx, "undo", json!({}));
        assert_eq!(
            comment(&mut ctx),
            "/* Techno / Dark */ great intro",
            "undo puts it back"
        );
        run(
            &mut ctx,
            "rename_my_tag",
            json!({ "id": dark, "name": "Moody" }),
        );
        assert_eq!(comment(&mut ctx), "/* Techno / Moody */ great intro");

        run(
            &mut ctx,
            "set_settings",
            json!({ "settings": { "myTagsInComment": false } }),
        );
        assert_eq!(comment(&mut ctx), "great intro");
    }
}
