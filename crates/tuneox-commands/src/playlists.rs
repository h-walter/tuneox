//! Editing playlists and folders: the tree and each playlist's tracks.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{Playlist, PlaylistId, PlaylistKind, SmartRules, TrackId};

use crate::{Command, Context, Effect, Error, Result};

fn playlist(ctx: &Context, id: PlaylistId) -> Result<Playlist> {
    ctx.library
        .playlist(id)?
        .ok_or_else(|| Error::NotFound(format!("playlist {id}")))
}

/// A playlist after a change to its tracks.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlaylistTracks {
    pub playlist: Playlist,
    /// Track IDs in playlist order. A track can appear more than once.
    pub track_ids: Vec<TrackId>,
}

/// Applies `edit` to a playlist's track list and saves it.
fn edit_tracks(
    ctx: &mut Context,
    id: PlaylistId,
    edit: impl FnOnce(&mut Vec<TrackId>) -> Result<()>,
) -> Result<PlaylistTracks> {
    playlist(ctx, id)?;
    let mut tracks = ctx.library.playlist_tracks(id)?;
    edit(&mut tracks)?;
    ctx.library.set_playlist_tracks(id, &tracks)?;
    Ok(PlaylistTracks {
        playlist: playlist(ctx, id)?,
        track_ids: tracks,
    })
}

/// Takes the entries at `positions` out of `tracks`, in playlist order.
fn take(tracks: &mut Vec<TrackId>, positions: &[u32]) -> Result<Vec<TrackId>> {
    let mut sorted = positions.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    if let Some(&bad) = sorted.iter().find(|&&p| p as usize >= tracks.len()) {
        return Err(Error::InvalidInput(format!(
            "the playlist has {} tracks; there's no position {bad}",
            tracks.len()
        )));
    }
    let taken = sorted.iter().map(|&p| tracks[p as usize]).collect();
    for &p in sorted.iter().rev() {
        tracks.remove(p as usize);
    }
    Ok(taken)
}

pub struct CreatePlaylist;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreatePlaylistInput {
    pub name: String,
    /// The folder to create it in; omit for the top level.
    pub parent_id: Option<PlaylistId>,
    /// Create a folder instead of a playlist.
    #[serde(default)]
    pub folder: bool,
}

impl Command for CreatePlaylist {
    const NAME: &'static str = "create_playlist";
    const DESCRIPTION: &'static str = "Creates an empty playlist (or, with folder: true, a folder) at the end of a folder or of the top level. Returns it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = CreatePlaylistInput;
    type Output = Playlist;

    fn run(ctx: &mut Context, input: CreatePlaylistInput) -> Result<Playlist> {
        let kind = if input.folder {
            PlaylistKind::Folder
        } else {
            PlaylistKind::Playlist
        };
        let id = ctx
            .library
            .create_playlist(input.parent_id, &input.name, kind)?;
        playlist(ctx, id)
    }
}

/// Only smart folders make playlists that come and go.
fn by_hand(rules: SmartRules) -> SmartRules {
    SmartRules {
        auto: false,
        ..rules
    }
}

pub struct CreateSmartPlaylist;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateSmartPlaylistInput {
    pub name: String,
    /// The folder to create it in; omit for the top level.
    pub parent_id: Option<PlaylistId>,
    pub rules: SmartRules,
}

impl Command for CreateSmartPlaylist {
    const NAME: &'static str = "create_smart_playlist";
    const DESCRIPTION: &'static str = "Creates a smart playlist: its tracks are the collection tracks matching its rules, worked out whenever it's read (so it stays up to date). Each rule is a field (title, artist, album, genre, label, remixer, comment, key, bpm, rating, color, year, plays, added, format, my_tag), an op (is, is_not, contains, not_contains, at_least, at_most, less_than, between with value2, in_last_days, empty) and a value. For a playlist per genre, artist, key and so on, see group_into_playlists. All rules must match, or any with any: true; limit keeps the most recently added.";
    const EFFECT: Effect = Effect::Edit;
    type Input = CreateSmartPlaylistInput;
    type Output = Playlist;

    fn run(ctx: &mut Context, input: CreateSmartPlaylistInput) -> Result<Playlist> {
        let id = ctx.library.create_smart_playlist(
            input.parent_id,
            &input.name,
            &by_hand(input.rules),
        )?;
        playlist(ctx, id)
    }
}

pub struct UpdateSmartPlaylist;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateSmartPlaylistInput {
    pub id: PlaylistId,
    pub rules: SmartRules,
}

impl Command for UpdateSmartPlaylist {
    const NAME: &'static str = "update_smart_playlist";
    const DESCRIPTION: &'static str = "Replaces a smart playlist's rules (see create_smart_playlist). A smart playlist imported from rekordbox starts with rules TuneOx can't read, and holds nothing until they're set here.";
    const EFFECT: Effect = Effect::Edit;
    type Input = UpdateSmartPlaylistInput;
    type Output = Playlist;

    fn run(ctx: &mut Context, input: UpdateSmartPlaylistInput) -> Result<Playlist> {
        let mut rules = by_hand(input.rules);
        // Saved as they were (a new limit, say), its smart folder still has it.
        rules.auto = ctx
            .library
            .smart_rules(input.id)?
            .is_some_and(|r| r.auto && r.rules == rules.rules);
        ctx.library.set_smart_rules(input.id, &rules)?;
        playlist(ctx, input.id)
    }
}

pub struct GetSmartPlaylist;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetSmartPlaylistInput {
    pub id: PlaylistId,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct GetSmartPlaylistOutput {
    /// None for rules TuneOx can't read (imported from rekordbox).
    pub rules: Option<SmartRules>,
}

impl Command for GetSmartPlaylist {
    const NAME: &'static str = "get_smart_playlist";
    const DESCRIPTION: &'static str = "A smart playlist's rules (see create_smart_playlist).";
    const EFFECT: Effect = Effect::Read;
    type Input = GetSmartPlaylistInput;
    type Output = GetSmartPlaylistOutput;

    fn run(ctx: &mut Context, input: GetSmartPlaylistInput) -> Result<GetSmartPlaylistOutput> {
        Ok(GetSmartPlaylistOutput {
            rules: ctx.library.smart_rules(input.id)?,
        })
    }
}

pub struct RenamePlaylist;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenamePlaylistInput {
    pub id: PlaylistId,
    pub name: String,
}

impl Command for RenamePlaylist {
    const NAME: &'static str = "rename_playlist";
    const DESCRIPTION: &'static str = "Renames a playlist or folder.";
    const EFFECT: Effect = Effect::Edit;
    type Input = RenamePlaylistInput;
    type Output = Playlist;

    fn run(ctx: &mut Context, input: RenamePlaylistInput) -> Result<Playlist> {
        ctx.library.rename_playlist(input.id, &input.name)?;
        playlist(ctx, input.id)
    }
}

pub struct MovePlaylist;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MovePlaylistInput {
    pub id: PlaylistId,
    /// The folder to move it into; omit or null for the top level.
    pub parent_id: Option<PlaylistId>,
    /// Its position among the new siblings, from 0; omit to put it last.
    pub position: Option<u32>,
}

impl Command for MovePlaylist {
    const NAME: &'static str = "move_playlist";
    const DESCRIPTION: &'static str = "Moves a playlist or folder into another folder or the top level, at a position among its siblings (default: last). Also reorders within the same folder. A folder can't go inside itself.";
    const EFFECT: Effect = Effect::Edit;
    type Input = MovePlaylistInput;
    type Output = Playlist;

    fn run(ctx: &mut Context, input: MovePlaylistInput) -> Result<Playlist> {
        ctx.library
            .move_playlist(input.id, input.parent_id, input.position)?;
        playlist(ctx, input.id)
    }
}

pub struct DeletePlaylist;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeletePlaylistInput {
    pub id: PlaylistId,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct DeletePlaylistOutput {
    /// Playlists and folders deleted (a folder takes everything inside it).
    pub deleted: u64,
}

impl Command for DeletePlaylist {
    const NAME: &'static str = "delete_playlist";
    const DESCRIPTION: &'static str = "Deletes a playlist, or a folder with everything in it. The tracks stay in the collection. A deleted playlist that came from rekordbox isn't brought back by a re-import.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeletePlaylistInput;
    type Output = DeletePlaylistOutput;

    fn run(ctx: &mut Context, input: DeletePlaylistInput) -> Result<DeletePlaylistOutput> {
        Ok(DeletePlaylistOutput {
            deleted: ctx.library.delete_playlist(input.id)?,
        })
    }
}

pub struct AddToPlaylist;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddToPlaylistInput {
    pub id: PlaylistId,
    pub track_ids: Vec<TrackId>,
    /// Where to insert them, from 0; omit to add at the end.
    pub position: Option<u32>,
}

impl Command for AddToPlaylist {
    const NAME: &'static str = "add_to_playlist";
    const DESCRIPTION: &'static str = "Adds tracks to a playlist, at the end or at a position. A track already in the playlist is added again (as rekordbox allows).";
    const EFFECT: Effect = Effect::Edit;
    type Input = AddToPlaylistInput;
    type Output = PlaylistTracks;

    fn run(ctx: &mut Context, input: AddToPlaylistInput) -> Result<PlaylistTracks> {
        edit_tracks(ctx, input.id, |tracks| {
            let at = input
                .position
                .map_or(tracks.len(), |p| (p as usize).min(tracks.len()));
            tracks.splice(at..at, input.track_ids);
            Ok(())
        })
    }
}

pub struct SetPlaylistTracks;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetPlaylistTracksInput {
    pub id: PlaylistId,
    /// The playlist's whole new track list, in order.
    pub track_ids: Vec<TrackId>,
}

impl Command for SetPlaylistTracks {
    const NAME: &'static str = "set_playlist_tracks";
    const DESCRIPTION: &'static str =
        "Replaces a playlist's tracks with this list, in order (used to undo track edits).";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetPlaylistTracksInput;
    type Output = PlaylistTracks;

    fn run(ctx: &mut Context, input: SetPlaylistTracksInput) -> Result<PlaylistTracks> {
        edit_tracks(ctx, input.id, |tracks| {
            *tracks = input.track_ids;
            Ok(())
        })
    }
}

pub struct RemoveFromPlaylist;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveFromPlaylistInput {
    pub id: PlaylistId,
    /// Positions of the entries to remove, from 0 (a track can be in a
    /// playlist more than once, so entries go by position).
    pub positions: Vec<u32>,
}

impl Command for RemoveFromPlaylist {
    const NAME: &'static str = "remove_from_playlist";
    const DESCRIPTION: &'static str =
        "Removes entries from a playlist by position (from 0). The tracks stay in the collection.";
    const EFFECT: Effect = Effect::Edit;
    type Input = RemoveFromPlaylistInput;
    type Output = PlaylistTracks;

    fn run(ctx: &mut Context, input: RemoveFromPlaylistInput) -> Result<PlaylistTracks> {
        edit_tracks(ctx, input.id, |tracks| {
            take(tracks, &input.positions).map(drop)
        })
    }
}

pub struct ReorderPlaylist;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReorderPlaylistInput {
    pub id: PlaylistId,
    /// Positions of the entries to move, from 0. They keep their order.
    pub positions: Vec<u32>,
    /// Where the first of them lands in the resulting playlist, from 0.
    pub to: u32,
}

impl Command for ReorderPlaylist {
    const NAME: &'static str = "reorder_playlist";
    const DESCRIPTION: &'static str = "Moves entries within a playlist: the entries at `positions` (kept in their order) end up starting at `to` in the result.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ReorderPlaylistInput;
    type Output = PlaylistTracks;

    fn run(ctx: &mut Context, input: ReorderPlaylistInput) -> Result<PlaylistTracks> {
        edit_tracks(ctx, input.id, |tracks| {
            let moved = take(tracks, &input.positions)?;
            let at = (input.to as usize).min(tracks.len());
            tracks.splice(at..at, moved);
            Ok(())
        })
    }
}

pub struct MergePlaylists;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MergePlaylistsInput {
    /// The playlists to combine, in the order their tracks should appear.
    /// One ID duplicates that playlist.
    pub ids: Vec<PlaylistId>,
    /// The new playlist's name.
    pub name: String,
}

impl Command for MergePlaylists {
    const NAME: &'static str = "merge_playlists";
    const DESCRIPTION: &'static str = "Creates a playlist holding the tracks of `ids` one after another, placed just after the first of them. The originals are left as they are. With one ID it duplicates that playlist.";
    const EFFECT: Effect = Effect::Edit;
    type Input = MergePlaylistsInput;
    type Output = PlaylistTracks;

    fn run(ctx: &mut Context, input: MergePlaylistsInput) -> Result<PlaylistTracks> {
        let Some(&first) = input.ids.first() else {
            return Err(Error::InvalidInput("no playlists to merge".into()));
        };
        let mut tracks = Vec::new();
        for &id in &input.ids {
            let source = playlist(ctx, id)?;
            if source.kind != PlaylistKind::Playlist {
                return Err(Error::InvalidInput(format!(
                    "\"{}\" isn't a plain playlist; only plain playlists can be merged",
                    source.name
                )));
            }
            tracks.extend(ctx.library.playlist_tracks(id)?);
        }
        let first = playlist(ctx, first)?;
        let id =
            ctx.library
                .create_playlist(first.parent_id, &input.name, PlaylistKind::Playlist)?;
        ctx.library
            .move_playlist(id, first.parent_id, Some(first.position + 1))?;
        ctx.library.set_playlist_tracks(id, &tracks)?;
        Ok(PlaylistTracks {
            playlist: playlist(ctx, id)?,
            track_ids: tracks,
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

    fn fails(ctx: &mut Context, name: &str, input: Value) -> String {
        run_json(ctx, name, input)
            .err()
            .unwrap_or_else(|| panic!("{name} should fail"))
            .to_string()
    }

    /// A library with tracks 1, 2 and 3.
    fn context() -> (Context, Vec<i64>) {
        let mut library = Library::open_in_memory().unwrap();
        let import = library.import("test", "lib").unwrap();
        let ids = ["a", "b", "c"]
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
        (Context::new(library, None), ids)
    }

    /// (name, parent, position) for the whole tree, in tree order.
    fn tree(ctx: &mut Context) -> Vec<(String, Option<i64>, u64)> {
        run(ctx, "list_playlists", json!({}))["playlists"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["name"].as_str().unwrap().to_string(),
                    p["parent_id"].as_i64(),
                    p["position"].as_u64().unwrap(),
                )
            })
            .collect()
    }

    fn id(value: &Value) -> i64 {
        value["id"].as_i64().unwrap()
    }

    #[test]
    fn playlists_and_folders_are_created_renamed_moved_and_deleted() {
        let (mut ctx, _) = context();
        let ctx = &mut ctx;
        let gigs = id(&run(
            ctx,
            "create_playlist",
            json!({ "name": "Gigs", "folder": true }),
        ));
        let warmup = id(&run(
            ctx,
            "create_playlist",
            json!({ "name": " Warm-up ", "parent_id": gigs }),
        ));
        let peak = id(&run(
            ctx,
            "create_playlist",
            json!({ "name": "Peak", "parent_id": gigs }),
        ));
        let loose = id(&run(ctx, "create_playlist", json!({ "name": "Loose" })));
        assert_eq!(
            tree(ctx),
            [
                ("Gigs".into(), None, 0),
                ("Warm-up".into(), Some(gigs), 0),
                ("Peak".into(), Some(gigs), 1),
                ("Loose".into(), None, 1),
            ]
        );

        run(
            ctx,
            "rename_playlist",
            json!({ "id": peak, "name": "Peak time" }),
        );
        // Reorder within the folder, then move one out to the top.
        run(
            ctx,
            "move_playlist",
            json!({ "id": peak, "parent_id": gigs, "position": 0 }),
        );
        run(ctx, "move_playlist", json!({ "id": warmup, "position": 0 }));
        run(
            ctx,
            "move_playlist",
            json!({ "id": loose, "parent_id": gigs }),
        );
        assert_eq!(
            tree(ctx),
            [
                ("Warm-up".into(), None, 0),
                ("Gigs".into(), None, 1),
                ("Peak time".into(), Some(gigs), 0),
                ("Loose".into(), Some(gigs), 1),
            ]
        );

        assert!(fails(ctx, "create_playlist", json!({ "name": "  " })).contains("needs a name"));
        assert!(
            fails(
                ctx,
                "create_playlist",
                json!({ "name": "x", "parent_id": warmup })
            )
            .contains("not a folder")
        );
        let inner = id(&run(
            ctx,
            "create_playlist",
            json!({ "name": "Inner", "parent_id": gigs, "folder": true }),
        ));
        assert!(
            fails(
                ctx,
                "move_playlist",
                json!({ "id": gigs, "parent_id": inner })
            )
            .contains("into itself")
        );

        // A folder goes with everything in it; the rest close up.
        let out = run(ctx, "delete_playlist", json!({ "id": gigs }));
        assert_eq!(out["deleted"], 4);
        assert_eq!(tree(ctx), [("Warm-up".into(), None, 0)]);
        assert!(
            fails(ctx, "rename_playlist", json!({ "id": gigs, "name": "x" }))
                .contains("no playlist")
        );
    }

    #[test]
    fn tracks_are_added_removed_and_reordered() {
        let (mut ctx, t) = context();
        let ctx = &mut ctx;
        let list = id(&run(ctx, "create_playlist", json!({ "name": "Set" })));
        let ids = |v: Value| -> Vec<i64> {
            v["track_ids"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i.as_i64().unwrap())
                .collect()
        };

        let out = run(
            ctx,
            "add_to_playlist",
            json!({ "id": list, "track_ids": [t[0], t[1]] }),
        );
        assert_eq!(ids(out), [t[0], t[1]]);
        assert_eq!(
            ids(run(
                ctx,
                "add_to_playlist",
                json!({ "id": list, "track_ids": [t[2], t[0]], "position": 1 })
            )),
            [t[0], t[2], t[0], t[1]],
            "inserted at 1; a track can be in twice"
        );
        let out = run(
            ctx,
            "reorder_playlist",
            json!({ "id": list, "positions": [3, 0], "to": 0 }),
        );
        assert_eq!(out["playlist"]["track_count"], 4);
        assert_eq!(ids(out), [t[0], t[1], t[2], t[0]]);
        assert_eq!(
            ids(run(
                ctx,
                "reorder_playlist",
                json!({ "id": list, "positions": [0], "to": 9 })
            )),
            [t[1], t[2], t[0], t[0]],
            "past the end goes last"
        );
        assert_eq!(
            ids(run(
                ctx,
                "remove_from_playlist",
                json!({ "id": list, "positions": [3, 0] })
            )),
            [t[2], t[0]]
        );
        let saved = run(
            ctx,
            "get_playlist",
            json!({ "id": list, "include_tracks": false }),
        );
        assert_eq!(ids(saved), [t[2], t[0]]);

        assert!(
            fails(
                ctx,
                "remove_from_playlist",
                json!({ "id": list, "positions": [2] })
            )
            .contains("no position 2")
        );
        assert!(
            fails(
                ctx,
                "add_to_playlist",
                json!({ "id": list, "track_ids": [999] })
            )
            .contains("no track 999")
        );
        let folder = id(&run(
            ctx,
            "create_playlist",
            json!({ "name": "F", "folder": true }),
        ));
        assert!(
            fails(
                ctx,
                "add_to_playlist",
                json!({ "id": folder, "track_ids": [t[0]] })
            )
            .contains("folders hold playlists")
        );
    }

    #[test]
    fn playlists_are_merged_after_the_first_one() {
        let (mut ctx, t) = context();
        let ctx = &mut ctx;
        let a = id(&run(ctx, "create_playlist", json!({ "name": "A" })));
        let b = id(&run(ctx, "create_playlist", json!({ "name": "B" })));
        run(
            ctx,
            "add_to_playlist",
            json!({ "id": a, "track_ids": [t[0], t[1]] }),
        );
        run(
            ctx,
            "add_to_playlist",
            json!({ "id": b, "track_ids": [t[1], t[2]] }),
        );

        let out = run(
            ctx,
            "merge_playlists",
            json!({ "ids": [b, a], "name": "B+A" }),
        );
        assert_eq!(out["track_ids"], json!([t[1], t[2], t[0], t[1]]));
        assert_eq!(out["playlist"]["position"], 2, "just after B");

        let folder = id(&run(
            ctx,
            "create_playlist",
            json!({ "name": "F", "folder": true }),
        ));
        let err = fails(
            ctx,
            "merge_playlists",
            json!({ "ids": [a, folder], "name": "x" }),
        );
        assert!(err.contains("plain playlist"), "{err}");
    }
}

#[cfg(test)]
mod smart_tests {
    use crate::Context;
    use serde_json::json;
    use tuneox_core::TrackInfo;

    #[test]
    fn smart_playlists_evaluate_their_rules() {
        let mut ctx = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
        let import = ctx.library.import("files", "local").unwrap();
        let add = |n: &str, genre: &str, bpm: f64| {
            let info = TrackInfo {
                path: format!("/music/{n}.mp3"),
                title: n.into(),
                genre: Some(genre.into()),
                bpm: Some(bpm),
                ..Default::default()
            };
            import.upsert_track(n, &info, None).unwrap().id
        };
        let (a, _b, c) = (
            add("A", "Techno", 128.0),
            add("B", "House", 124.0),
            add("C", "techno", 140.0),
        );
        import.commit().unwrap();
        let run = |ctx: &mut crate::Context, name: &str, input: serde_json::Value| {
            crate::run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
        };
        let rules = json!({ "rules": [{ "field": "genre", "op": "is", "value": "Techno" }] });
        let list = run(
            &mut ctx,
            "create_smart_playlist",
            json!({ "name": "Techno", "rules": rules }),
        );
        assert_eq!(
            (list["kind"].as_str(), list["track_count"].as_u64()),
            (Some("smart"), Some(2))
        );
        let id = list["id"].as_i64().unwrap();
        assert_eq!(ctx.library.playlist_tracks(id).unwrap(), [a, c]);
        // Search looks inside it too.
        let found = run(
            &mut ctx,
            "search_tracks",
            json!({ "playlist_id": id, "bpm_min": 130 }),
        );
        assert_eq!(found["tracks"].as_array().unwrap().len(), 1);
        assert_eq!(found["tracks"][0]["id"], c);

        // Live: a new track that matches is in it at once.
        let import = ctx.library.import("files", "local").unwrap();
        let d = import
            .upsert_track(
                "D",
                &TrackInfo {
                    path: "/music/D.mp3".into(),
                    title: "D".into(),
                    genre: Some("Techno".into()),
                    bpm: Some(130.0),
                    ..Default::default()
                },
                None,
            )
            .unwrap()
            .id;
        import.commit().unwrap();
        assert_eq!(ctx.library.playlist_tracks(id).unwrap(), [a, c, d]);

        // Edited rules: techno between 125 and 135 BPM.
        let rules = json!({ "rules": [
            { "field": "genre", "op": "is", "value": "techno" },
            { "field": "bpm", "op": "between", "value": "125", "value2": "135" } ] });
        run(
            &mut ctx,
            "update_smart_playlist",
            json!({ "id": id, "rules": rules }),
        );
        assert_eq!(ctx.library.playlist_tracks(id).unwrap(), [a, d]);
        assert_eq!(
            run(&mut ctx, "get_smart_playlist", json!({ "id": id }))["rules"],
            rules
                .as_object()
                .map(|o| {
                    let mut o = o.clone();
                    o.insert("any".into(), json!(false));
                    serde_json::Value::Object(o)
                })
                .unwrap()
        );
        // Tracks can't be put in by hand; a plain playlist has no rules.
        assert!(
            crate::run_json(
                &mut ctx,
                "add_to_playlist",
                json!({ "id": id, "track_ids": [c] })
            )
            .is_err()
        );
        let plain = run(&mut ctx, "create_playlist", json!({ "name": "Plain" }))["id"].clone();
        assert!(
            crate::run_json(
                &mut ctx,
                "update_smart_playlist",
                json!({ "id": plain, "rules": rules })
            )
            .is_err()
        );
        // Undo takes the edit back.
        run(&mut ctx, "undo", json!({}));
        run(&mut ctx, "undo", json!({}));
        assert_eq!(ctx.library.playlist_tracks(id).unwrap(), [a, c, d]);
    }
}
