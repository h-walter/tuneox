//! Sorting a collection or a stick into playlists by a field: one playlist
//! per genre, artist, label, key or BPM band, in a top-level "By …" folder.

use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{MusicalKey, PlaylistKind};
use tuneox_pioneer::pdb::PdbPlaylist;

use crate::device_playlists::{drop_playlist, edit, place};
use crate::{Command, Context, Effect, Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GroupField {
    Genre,
    Artist,
    Label,
    Key,
    Bpm,
}

impl GroupField {
    fn label(self) -> &'static str {
        match self {
            Self::Genre => "Genre",
            Self::Artist => "Artist",
            Self::Label => "Label",
            Self::Key => "Key",
            Self::Bpm => "BPM",
        }
    }
}

/// What a track offers to group on.
struct Fields<'a> {
    genre: Option<&'a str>,
    artist: Option<&'a str>,
    label: Option<&'a str>,
    key: Option<MusicalKey>,
    bpm: Option<f64>,
}

/// Splits `tracks` (in order) into named groups, sorted: names A–Z, keys
/// round the Camelot wheel, BPM bands upwards; tracks without a value last.
fn groups<'a, I>(
    tracks: impl IntoIterator<Item = (I, Fields<'a>)>,
    field: GroupField,
    bpm_step: u32,
) -> Vec<(String, Vec<I>)> {
    // (sort key, name) -> tracks; text is grouped ignoring case, first spelling wins.
    let mut by: HashMap<(u32, String), (String, Vec<I>)> = HashMap::new();
    let mut none = Vec::new();
    for (id, f) in tracks {
        let text = |s: Option<&str>| {
            let s = s.map(str::trim).filter(|s| !s.is_empty())?;
            Some(((0, s.to_lowercase()), s.to_string()))
        };
        let slot = match field {
            GroupField::Genre => text(f.genre),
            GroupField::Artist => text(f.artist),
            GroupField::Label => text(f.label),
            GroupField::Key => f.key.map(|k| {
                let c = k.camelot();
                let (n, letter) = c.split_at(c.len() - 1);
                let n: u32 = n.parse().unwrap_or(0);
                ((n * 2 + u32::from(letter == "B"), String::new()), c)
            }),
            GroupField::Bpm => f.bpm.filter(|b| *b > 0.0).map(|b| {
                let lo = (b as u32 / bpm_step) * bpm_step;
                ((lo, String::new()), format!("{lo}–{}", lo + bpm_step))
            }),
        };
        match slot {
            Some((k, name)) => by.entry(k).or_insert_with(|| (name, vec![])).1.push(id),
            None => none.push(id),
        }
    }
    let mut out: Vec<_> = by.into_iter().collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out: Vec<_> = out.into_iter().map(|(_, g)| g).collect();
    if !none.is_empty() {
        out.push((format!("No {}", field.label().to_lowercase()), none));
    }
    out
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupIntoPlaylistsInput {
    pub field: GroupField,
    /// Width of each BPM band (default 4: 120–124, 124–128…). Only for `bpm`.
    #[serde(default)]
    pub bpm_step: Option<u32>,
    /// A USB stick's mount path (from `list_devices`) to sort that stick's
    /// tracks into playlists on the stick; omit for the collection.
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct GroupIntoPlaylistsOutput {
    /// The "By …" folder's id (a library playlist id, or a stick playlist id with `path`).
    pub folder_id: i64,
    pub playlists: u32,
}

pub struct GroupIntoPlaylists;

impl Command for GroupIntoPlaylists {
    const NAME: &'static str = "group_into_playlists";
    const DESCRIPTION: &'static str = "Sorts every track of the collection (or, with `path`, of a USB stick) into playlists by genre, artist, label, key (Camelot) or BPM band: one playlist per value, in a top-level \"By Genre\" (etc.) folder, plus one for tracks without a value. Running it again replaces that folder. On a stick it is one edit, undone by undo_device_edit.";
    const EFFECT: Effect = Effect::Edit;
    type Input = GroupIntoPlaylistsInput;
    type Output = GroupIntoPlaylistsOutput;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<Self::Output> {
        let step = i.bpm_step.unwrap_or(4);
        if step == 0 {
            return Err(Error::InvalidInput("bpm_step must be at least 1".into()));
        }
        let folder = format!("By {}", i.field.label());
        if let Some(path) = &i.path {
            return edit(path, |_, lib| {
                let tracks: Vec<_> = lib
                    .tracks
                    .iter()
                    .map(|t| {
                        let f = Fields {
                            genre: t.genre.as_deref(),
                            artist: t.artist.as_deref(),
                            label: t.label.as_deref(),
                            key: t.key.as_deref().and_then(MusicalKey::parse),
                            bpm: t.bpm,
                        };
                        (t.id, f)
                    })
                    .collect();
                let groups = groups(tracks, i.field, step);
                let old: Vec<u32> = lib
                    .playlists
                    .iter()
                    .filter(|p| p.parent_id == 0 && p.is_folder && p.name == folder)
                    .map(|p| p.id)
                    .collect();
                for id in old {
                    drop_playlist(lib, id)?;
                }
                let mut next = lib.playlists.iter().map(|p| p.id).max().unwrap_or(0) + 1;
                let folder_id = next;
                lib.playlists.push(PdbPlaylist {
                    id: folder_id,
                    parent_id: 0,
                    sort_order: 0,
                    name: folder,
                    is_folder: true,
                    track_ids: vec![],
                });
                place(lib, folder_id, 0, None)?;
                let playlists = groups.len() as u32;
                for (n, (name, track_ids)) in groups.into_iter().enumerate() {
                    next += 1;
                    lib.playlists.push(PdbPlaylist {
                        id: next,
                        parent_id: folder_id,
                        sort_order: n as u32,
                        name,
                        is_folder: false,
                        track_ids,
                    });
                }
                Ok(GroupIntoPlaylistsOutput {
                    folder_id: folder_id.into(),
                    playlists,
                })
            });
        }

        let mut tracks = Vec::new();
        loop {
            let page = ctx.library.tracks(tracks.len() as u32, 5000)?;
            let done = page.len() < 5000;
            tracks.extend(page);
            if done {
                break;
            }
        }
        let groups = groups(
            tracks.iter().map(|t| {
                let f = Fields {
                    genre: t.info.genre.as_deref(),
                    artist: t.info.artist.as_deref(),
                    label: t.info.label.as_deref(),
                    key: t.info.key,
                    bpm: t.info.bpm,
                };
                (t.id, f)
            }),
            i.field,
            step,
        );
        for p in ctx.library.playlists()? {
            if p.parent_id.is_none() && p.kind == PlaylistKind::Folder && p.name == folder {
                ctx.library.delete_playlist(p.id)?;
            }
        }
        let folder_id = ctx
            .library
            .create_playlist(None, &folder, PlaylistKind::Folder)?;
        let playlists = groups.len() as u32;
        for (name, ids) in groups {
            let id = ctx
                .library
                .create_playlist(Some(folder_id), &name, PlaylistKind::Playlist)?;
            ctx.library.set_playlist_tracks(id, &ids)?;
        }
        Ok(GroupIntoPlaylistsOutput {
            folder_id,
            playlists,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tuneox_core::TrackInfo;
    use tuneox_library::Library;

    use super::*;
    use crate::run_json;

    fn f(genre: &'static str, key: &str, bpm: f64) -> Fields<'static> {
        Fields {
            genre: Some(genre),
            artist: None,
            label: None,
            key: MusicalKey::parse(key),
            bpm: Some(bpm),
        }
    }

    #[test]
    fn groups_sort_by_name_wheel_and_band() {
        let t = || {
            vec![
                (1, f("Techno", "8A", 127.6)),
                (2, f("house", "12B", 124.0)),
                (3, f(" ", "1A", 0.0)),
                (4, f("techno", "Am", 131.9)),
            ]
        };
        let names = |g: Vec<(String, Vec<i32>)>| g.into_iter().collect::<Vec<_>>();
        assert_eq!(
            names(groups(t(), GroupField::Genre, 4)),
            [
                ("house".into(), vec![2]),
                ("Techno".into(), vec![1, 4]),
                ("No genre".into(), vec![3])
            ]
        );
        assert_eq!(
            names(groups(t(), GroupField::Key, 4)),
            [
                ("1A".into(), vec![3]),
                ("8A".into(), vec![1, 4]),
                ("12B".into(), vec![2])
            ]
        );
        assert_eq!(
            names(groups(t(), GroupField::Bpm, 4)),
            [
                ("124–128".into(), vec![1, 2]),
                ("128–132".into(), vec![4]),
                ("No bpm".into(), vec![3])
            ]
        );
    }

    #[test]
    fn collection_is_grouped_and_regrouping_replaces_the_folder() {
        let mut library = Library::open_in_memory().unwrap();
        let import = library.import("test", "lib").unwrap();
        for (n, genre) in [("a", "Techno"), ("b", "House"), ("c", "Techno")] {
            let info = TrackInfo {
                path: format!("/m/{n}.mp3"),
                title: n.into(),
                genre: Some(genre.into()),
                ..Default::default()
            };
            import.upsert_track(n, &info, None).unwrap();
        }
        import.commit().unwrap();
        let mut ctx = Context::new(library, None);
        for _ in 0..2 {
            let out = run_json(&mut ctx, "group_into_playlists", json!({"field": "genre"})).unwrap();
            assert_eq!(out["playlists"], 2);
        }
        let all = ctx.library.playlists().unwrap();
        assert_eq!(all.iter().filter(|p| p.name == "By Genre").count(), 1);
        let techno = all.iter().find(|p| p.name == "Techno").unwrap();
        assert_eq!(techno.track_count, 2);
    }
}
