//! Duplicates: tracks that are the same song (same artist and title, about
//! the same length), merging them into one, and playlists with the same
//! tracks.

use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{FileType, PlaylistId, PlaylistKind, Track, TrackId};

use crate::{Command, Context, Effect, Error, Result};

/// Lengths further apart than this are different edits, not duplicates.
const LENGTH_SLACK_SECS: f64 = 3.0;

fn norm(s: Option<&str>) -> String {
    s.unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Which copy to keep: lossless first, then the highest bitrate, then the
/// most played, then the oldest.
fn rank(t: &Track) -> (bool, u32, u32, std::cmp::Reverse<TrackId>) {
    let lossless = matches!(
        t.info.file_type,
        Some(FileType::Flac | FileType::Wav | FileType::Aiff)
    );
    (
        lossless,
        t.info.bitrate.unwrap_or(0),
        t.info.play_count,
        std::cmp::Reverse(t.id),
    )
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FindDuplicateTracksInput {}

#[derive(Debug, Serialize, JsonSchema)]
pub struct DuplicateGroup {
    /// The copy to keep: lossless, then highest bitrate, most played, oldest.
    pub keep: TrackId,
    pub others: Vec<TrackId>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FindDuplicateTracksOutput {
    pub groups: Vec<DuplicateGroup>,
}

pub struct FindDuplicateTracks;

impl Command for FindDuplicateTracks {
    const NAME: &'static str = "find_duplicate_tracks";
    const DESCRIPTION: &'static str = "Groups collection tracks that are the same song: same artist and title (ignoring case and spacing) and lengths within 3 seconds. Each group names the copy to keep (lossless, then highest bitrate, most played, oldest).";
    const EFFECT: Effect = Effect::Read;
    type Input = FindDuplicateTracksInput;
    type Output = FindDuplicateTracksOutput;

    fn run(ctx: &mut Context, _: Self::Input) -> Result<FindDuplicateTracksOutput> {
        let mut by_song: HashMap<(String, String), Vec<Track>> = HashMap::new();
        for t in ctx.library.tracks(0, u32::MAX)? {
            let title = norm(Some(&t.info.title));
            if !title.is_empty() {
                by_song
                    .entry((norm(t.info.artist.as_deref()), title))
                    .or_default()
                    .push(t);
            }
        }
        let mut groups = Vec::new();
        for mut same in by_song.into_values().filter(|v| v.len() > 1) {
            // Split by length: sorted, a gap over the slack starts a new group.
            same.sort_by(|a, b| {
                a.info
                    .duration_secs
                    .unwrap_or(0.0)
                    .total_cmp(&b.info.duration_secs.unwrap_or(0.0))
            });
            let mut runs: Vec<Vec<Track>> = Vec::new();
            for t in same {
                let near = runs.last().and_then(|r| r.last()).is_some_and(|last| {
                    match (last.info.duration_secs, t.info.duration_secs) {
                        (Some(a), Some(b)) => (b - a).abs() <= LENGTH_SLACK_SECS,
                        _ => true,
                    }
                });
                match runs.last_mut() {
                    Some(run) if near => run.push(t),
                    _ => runs.push(vec![t]),
                }
            }
            for mut run in runs.into_iter().filter(|r| r.len() > 1) {
                run.sort_by_key(|t| std::cmp::Reverse(rank(t)));
                let keep = run[0].id;
                let mut others: Vec<_> = run[1..].iter().map(|t| t.id).collect();
                others.sort();
                groups.push(DuplicateGroup { keep, others });
            }
        }
        groups.sort_by_key(|g| g.keep);
        Ok(FindDuplicateTracksOutput { groups })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeDuplicateTracksInput {
    /// Each group's track to keep and the duplicates to fold into it (as
    /// find_duplicate_tracks gives them). All merge as one edit.
    pub groups: Vec<MergeGroup>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeGroup {
    pub keep: TrackId,
    pub others: Vec<TrackId>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct MergeDuplicateTracksOutput {
    /// Tracks moved to the trash.
    pub trashed: usize,
}

pub struct MergeDuplicateTracks;

impl Command for MergeDuplicateTracks {
    const NAME: &'static str = "merge_duplicate_tracks";
    const DESCRIPTION: &'static str = "Merges duplicates into the track to keep: their playlist entries, history plays and My Tags move to it and their play counts add to its; cues, beat grid and analysis come from a duplicate when the kept track has none. The duplicates go to the trash; their files aren't deleted.";
    const EFFECT: Effect = Effect::Edit;
    type Input = MergeDuplicateTracksInput;
    type Output = MergeDuplicateTracksOutput;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<MergeDuplicateTracksOutput> {
        if i.groups.iter().all(|g| g.others.is_empty()) {
            return Err(Error::InvalidInput("no duplicates to merge".into()));
        }
        for g in &i.groups {
            ctx.library.merge_tracks(g.keep, &g.others)?;
        }
        Ok(MergeDuplicateTracksOutput {
            trashed: i.groups.iter().map(|g| g.others.len()).sum(),
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FindDuplicatePlaylistsInput {}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FindDuplicatePlaylistsOutput {
    /// Playlists with the same tracks in the same order, oldest first.
    pub groups: Vec<Vec<PlaylistId>>,
}

pub struct FindDuplicatePlaylists;

impl Command for FindDuplicatePlaylists {
    const NAME: &'static str = "find_duplicate_playlists";
    const DESCRIPTION: &'static str = "Groups playlists that hold the same tracks in the same order (empty playlists aren't counted).";
    const EFFECT: Effect = Effect::Read;
    type Input = FindDuplicatePlaylistsInput;
    type Output = FindDuplicatePlaylistsOutput;

    fn run(ctx: &mut Context, _: Self::Input) -> Result<FindDuplicatePlaylistsOutput> {
        let mut by_tracks: HashMap<Vec<TrackId>, Vec<PlaylistId>> = HashMap::new();
        for p in ctx.library.playlists()? {
            if p.kind == PlaylistKind::Playlist && p.track_count > 0 {
                by_tracks
                    .entry(ctx.library.playlist_tracks(p.id)?)
                    .or_default()
                    .push(p.id);
            }
        }
        let mut groups: Vec<_> = by_tracks.into_values().filter(|g| g.len() > 1).collect();
        groups.iter_mut().for_each(|g| g.sort());
        groups.sort();
        Ok(FindDuplicatePlaylistsOutput { groups })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tuneox_core::TrackInfo;

    #[test]
    fn duplicates_are_found_and_merged() {
        let mut ctx = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
        let import = ctx.library.import("files", "local").unwrap();
        let add = |n: &str, artist: &str, title: &str, secs: f64, bitrate: u32| {
            let info = TrackInfo {
                path: format!("/music/{n}.mp3"),
                title: title.into(),
                artist: Some(artist.into()),
                duration_secs: Some(secs),
                bitrate: Some(bitrate),
                ..Default::default()
            };
            import.upsert_track(n, &info, None).unwrap().id
        };
        let low = add("low", "Roll Dann", "Ceathair", 300.0, 128);
        let high = add("high", "roll  dann", "CEATHAIR", 301.5, 320);
        let edit = add("edit", "Roll Dann", "Ceathair", 200.0, 320); // a radio edit
        let other = add("other", "Someone", "Else", 300.0, 320);
        import.commit().unwrap();
        let run = |ctx: &mut Context, name: &str, input: serde_json::Value| {
            crate::run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
        };
        let found = run(&mut ctx, "find_duplicate_tracks", json!({}));
        assert_eq!(found["groups"], json!([{ "keep": high, "others": [low] }]));

        // Both playlists of the low copy end up with the kept one.
        for name in ["A", "B"] {
            let list = run(&mut ctx, "create_playlist", json!({ "name": name }))["id"].clone();
            run(
                &mut ctx,
                "add_to_playlist",
                json!({ "id": list, "track_ids": [low, other] }),
            );
        }
        assert_eq!(
            run(&mut ctx, "find_duplicate_playlists", json!({}))["groups"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        run(
            &mut ctx,
            "merge_duplicate_tracks",
            json!({ "groups": [{ "keep": high, "others": [low] }] }),
        );
        for p in ctx.library.playlists().unwrap() {
            assert_eq!(ctx.library.playlist_tracks(p.id).unwrap(), [high, other]);
        }
        assert!(
            run(&mut ctx, "find_duplicate_tracks", json!({}))["groups"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(ctx.library.track(edit).unwrap().is_some());
        // Merged copies are in the trash, not gone.
        let trash = run(&mut ctx, "list_trash", json!({}));
        assert!(
            trash.to_string().contains(&format!("\"id\":{low}")),
            "{trash}"
        );
        // Undo puts both copies back where they were.
        run(&mut ctx, "undo", json!({}));
        for p in ctx.library.playlists().unwrap() {
            assert_eq!(ctx.library.playlist_tracks(p.id).unwrap(), [low, other]);
        }
        assert!(
            crate::run_json(
                &mut ctx,
                "merge_duplicate_tracks",
                json!({ "groups": [{ "keep": high, "others": [high] }] })
            )
            .is_err()
        );
    }
}
