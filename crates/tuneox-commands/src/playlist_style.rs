//! How a playlist looks in the tree: its icon colour (rekordbox's
//! djmdPlaylistIconColor) and its artwork (rekordbox shows a playlist's
//! artwork from its tracks).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{Playlist, PlaylistId, TrackId};

use crate::artwork::{GetArtwork, GetArtworkInput};
use crate::{Command, Context, Effect, Error, Result};

/// Tracks looked at for a playlist's artwork: reading tags is slow, and a
/// playlist whose first tracks have none rarely has any.
const ARTWORK_TRACKS: usize = 20;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetPlaylistColorInput {
    /// A playlist or folder.
    pub id: PlaylistId,
    /// rekordbox's icon colours: 1 pink, 2 red, 3 orange, 4 yellow, 5 green,
    /// 6 aqua, 7 blue, 8 purple; null for the default.
    pub color: Option<u8>,
}

pub struct SetPlaylistColor;

impl Command for SetPlaylistColor {
    const NAME: &'static str = "set_playlist_color";
    const DESCRIPTION: &'static str = "Sets a playlist's or folder's icon colour in the tree, rekordbox's palette: 1 pink, 2 red, 3 orange, 4 yellow, 5 green, 6 aqua, 7 blue, 8 purple; null for none. Returns the playlist.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetPlaylistColorInput;
    type Output = Playlist;

    fn run(ctx: &mut Context, input: SetPlaylistColorInput) -> Result<Playlist> {
        ctx.library.set_playlist_color(input.id, input.color)?;
        ctx.library
            .playlist(input.id)?
            .ok_or_else(|| Error::NotFound(format!("playlist {}", input.id)))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetPlaylistArtworkInput {
    pub id: PlaylistId,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct GetPlaylistArtworkOutput {
    /// The track the picture comes from; null if none has artwork.
    pub track_id: Option<TrackId>,
    pub media_type: Option<String>,
    /// base64; null when there is none.
    pub data_base64: Option<String>,
}

pub struct GetPlaylistArtwork;

impl Command for GetPlaylistArtwork {
    const NAME: &'static str = "get_playlist_artwork";
    const DESCRIPTION: &'static str = "A playlist's artwork: that of its first track (of the first 20) that has some, as rekordbox shows a playlist's artwork. data_base64 is null when none has any.";
    const EFFECT: Effect = Effect::Read;
    type Input = GetPlaylistArtworkInput;
    type Output = GetPlaylistArtworkOutput;

    fn run(ctx: &mut Context, input: GetPlaylistArtworkInput) -> Result<GetPlaylistArtworkOutput> {
        for track_id in ctx
            .library
            .playlist_tracks(input.id)?
            .into_iter()
            .take(ARTWORK_TRACKS)
        {
            let Ok(art) = GetArtwork::run(ctx, GetArtworkInput { track_id }) else {
                continue;
            };
            if art.data_base64.is_some() {
                return Ok(GetPlaylistArtworkOutput {
                    track_id: Some(track_id),
                    media_type: art.media_type,
                    data_base64: art.data_base64,
                });
            }
        }
        Ok(GetPlaylistArtworkOutput {
            track_id: None,
            media_type: None,
            data_base64: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tuneox_library::Library;

    use crate::{Context, run_json};

    #[test]
    fn playlist_colours_are_set_listed_and_undone() {
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let p = run_json(&mut ctx, "create_playlist", json!({ "name": "Peak" })).unwrap();
        let id = p["id"].as_i64().unwrap();
        assert!(p.get("color").is_none());
        let p = run_json(
            &mut ctx,
            "set_playlist_color",
            json!({ "id": id, "color": 7 }),
        )
        .unwrap();
        assert_eq!(p["color"], 7);
        let list = run_json(&mut ctx, "list_playlists", json!({})).unwrap();
        assert_eq!(list["playlists"][0]["color"], 7);
        assert!(
            run_json(
                &mut ctx,
                "set_playlist_color",
                json!({ "id": id, "color": 9 })
            )
            .is_err()
        );
        assert!(
            run_json(
                &mut ctx,
                "set_playlist_color",
                json!({ "id": 999, "color": 1 })
            )
            .is_err()
        );
        run_json(&mut ctx, "undo", json!({})).unwrap();
        let list = run_json(&mut ctx, "list_playlists", json!({})).unwrap();
        assert!(list["playlists"][0].get("color").is_none());
        // Artwork of an empty playlist: none.
        let art = run_json(&mut ctx, "get_playlist_artwork", json!({ "id": id })).unwrap();
        assert!(art["data_base64"].is_null());
    }
}
