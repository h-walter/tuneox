//! My Tags: rekordbox's tag columns and tags, brought in by
//! `import_rekordbox`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::TrackId;

use crate::{Command, Context, Effect, Error, NoInput, Result};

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
