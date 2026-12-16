//! A playlist per genre, artist, label, key, BPM band or year. In the
//! collection it's a smart folder, which keeps itself up to date; a stick
//! has no rules, so there it's plain playlists in a top-level "By …" folder.

use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{GroupField, GroupValues, MusicalKey, PlaylistId, PlaylistKind};
use tuneox_pioneer::pdb::PdbPlaylist;

use crate::device_playlists::{drop_playlist, edit, place};
use crate::{Command, Context, Effect, Error, Result};

/// Splits `tracks` (in order) into named groups, sorted: names A–Z, keys
/// round the Camelot wheel, numbers upwards; tracks without a value last.
fn groups<'a, I>(
    tracks: impl IntoIterator<Item = (I, GroupValues<'a>)>,
    field: GroupField,
    bpm_step: u32,
) -> Vec<(String, Vec<I>)> {
    // order -> tracks; the first spelling names the group.
    let mut by: HashMap<(u32, String), (String, Vec<I>)> = HashMap::new();
    for (id, values) in tracks {
        let (name, rules) = field.group(&values, bpm_step);
        by.entry(rules.group_order())
            .or_insert_with(|| (name, vec![]))
            .1
            .push(id);
    }
    let mut out: Vec<_> = by.into_iter().collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.into_iter().map(|(_, g)| g).collect()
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
    /// What to call the folder (default "By Genre" etc.) and the folder to
    /// put it in (default: the top level), when there's none for this field
    /// yet. Only for the collection.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub parent_id: Option<PlaylistId>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct GroupIntoPlaylistsOutput {
    /// The "By …" folder's id (a library playlist id, or a stick playlist id with `path`).
    pub folder_id: i64,
    pub playlists: u32,
    /// The collection already had a smart folder for this field; it was brought up to date.
    pub existed: bool,
}

pub struct GroupIntoPlaylists;

impl Command for GroupIntoPlaylists {
    const NAME: &'static str = "group_into_playlists";
    const DESCRIPTION: &'static str = "Sorts every track into playlists by genre, artist, label, key (Camelot), BPM band or year: one per value, plus one for tracks without a value. In the collection this makes a smart folder of smart playlists: they fill themselves as tracks are added, edited or analysed, and a new value gets its own playlist. There's one folder per field; running it again brings back playlists deleted from it. With `path` (a USB stick) they are plain playlists in a top-level \"By Genre\" (etc.) folder, as tracks are now: running it again replaces that folder, and it is one edit, undone by undo_device_edit.";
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
                        let f = GroupValues {
                            genre: t.genre.as_deref(),
                            artist: t.artist.as_deref(),
                            label: t.label.as_deref(),
                            key: t.key.as_deref().and_then(MusicalKey::parse),
                            bpm: t.bpm,
                            year: Some(t.year.into()),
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
                let folder_id = lib.playlists.iter().map(|p| p.id).max().unwrap_or(0) + 1;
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
                    lib.playlists.push(PdbPlaylist {
                        id: folder_id + 1 + n as u32,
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
                    existed: false,
                })
            });
        }

        // One folder per field: asking again brings back what was taken out
        // of it. A plain folder from before these kept up is replaced.
        let all = ctx.library.playlists()?;
        let kept = all.iter().find(|p| p.group_by == Some(i.field));
        let folder_id = match kept {
            Some(p) => p.id,
            None => {
                for p in &all {
                    if p.parent_id.is_none()
                        && p.kind == PlaylistKind::Folder
                        && p.group_by.is_none()
                        && p.name == folder
                    {
                        ctx.library.delete_playlist(p.id)?;
                    }
                }
                ctx.library.create_playlist(
                    i.parent_id,
                    i.name.as_deref().unwrap_or(&folder),
                    PlaylistKind::Folder,
                )?
            }
        };
        ctx.library.set_smart_folder(folder_id, i.field, step)?;
        let playlists = ctx
            .library
            .playlists()?
            .iter()
            .filter(|p| p.parent_id == Some(folder_id) && p.kind == PlaylistKind::Smart)
            .count() as u32;
        Ok(GroupIntoPlaylistsOutput {
            folder_id,
            playlists,
            existed: kept.is_some(),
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

    fn f(genre: &'static str, key: &str, bpm: f64) -> GroupValues<'static> {
        GroupValues {
            genre: Some(genre),
            artist: None,
            label: None,
            key: MusicalKey::parse(key),
            bpm: Some(bpm),
            year: None,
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
                ("No BPM".into(), vec![3])
            ]
        );
    }

    fn add(ctx: &mut Context, n: &str, genre: &str) -> i64 {
        // Through a command's recording, as add_files does it.
        let recording = unsafe { ctx.library.record() }.unwrap();
        let import = ctx.library.import("test", "lib").unwrap();
        let info = TrackInfo {
            path: format!("/m/{n}.mp3"),
            title: n.into(),
            genre: Some(genre.into()),
            ..Default::default()
        };
        let id = import.upsert_track(n, &info, None).unwrap().id;
        import.commit().unwrap();
        ctx.library.refresh_smart_folders(true).unwrap();
        ctx.library.finish(recording, "add_files").unwrap();
        id
    }

    /// The smart folder's playlists: name and track count, as listed.
    fn held(ctx: &Context) -> Vec<(String, u32)> {
        let all = ctx.library.playlists().unwrap();
        let folder = all.iter().find(|p| p.group_by.is_some()).unwrap().id;
        all.iter()
            .filter(|p| p.parent_id == Some(folder))
            .map(|p| (p.name.clone(), p.track_count))
            .collect()
    }

    fn list(want: &[(&str, u32)]) -> Vec<(String, u32)> {
        want.iter().map(|(n, c)| (n.to_string(), *c)).collect()
    }

    #[test]
    fn a_smart_folder_keeps_up_with_the_collection() {
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        // A folder from before they kept up is replaced.
        run_json(
            &mut ctx,
            "create_playlist",
            json!({"name": "By Genre", "folder": true}),
        )
        .unwrap();
        for (n, genre) in [("a", "Techno"), ("b", "House"), ("c", "techno ")] {
            add(&mut ctx, n, genre);
        }
        let group = |ctx: &mut Context| {
            run_json(ctx, "group_into_playlists", json!({"field": "genre"})).unwrap()
        };
        assert_eq!(group(&mut ctx)["playlists"], 2);
        assert_eq!(ctx.library.playlists().unwrap().len(), 3);
        assert_eq!(held(&ctx), list(&[("House", 1), ("Techno", 2)]));

        // A new track joins its genre's playlist; a new genre gets one, in
        // its place. Undoing the add takes both back.
        add(&mut ctx, "d", "House");
        let e = add(&mut ctx, "e", "Jungle");
        let four = list(&[("House", 2), ("Jungle", 1), ("Techno", 2)]);
        assert_eq!(held(&ctx), four);
        run_json(&mut ctx, "undo", json!({})).unwrap();
        assert_eq!(held(&ctx), list(&[("House", 2), ("Techno", 2)]));
        run_json(&mut ctx, "redo", json!({})).unwrap();
        assert_eq!(held(&ctx), four);

        // Retagged: it moves, and the playlist left empty goes.
        let tag = |ctx: &mut Context, genre: &str| {
            run_json(ctx, "update_tracks", json!({"ids": [e], "genre": genre})).unwrap()
        };
        tag(&mut ctx, "");
        assert_eq!(
            held(&ctx),
            list(&[("House", 2), ("Techno", 2), ("No genre", 1)])
        );
        tag(&mut ctx, "Jungle");
        assert_eq!(held(&ctx), four);

        // Deleted by the user: it stays gone until asked for. A renamed one
        // is still its genre's, and stays when it empties.
        let id = |ctx: &Context, name: &str| {
            let all = ctx.library.playlists().unwrap();
            all.iter().find(|p| p.name == name).unwrap().id
        };
        let (house, jungle) = (id(&ctx, "House"), id(&ctx, "Jungle"));
        run_json(&mut ctx, "delete_playlist", json!({"id": house})).unwrap();
        run_json(
            &mut ctx,
            "rename_playlist",
            json!({"id": jungle, "name": "Jungle heat"}),
        )
        .unwrap();
        tag(&mut ctx, "House");
        assert_eq!(held(&ctx), list(&[("Jungle heat", 0), ("Techno", 2)]));
        let again = group(&mut ctx);
        assert_eq!(
            (&again["existed"], &again["playlists"]),
            (&json!(true), &json!(3))
        );
        assert_eq!(
            held(&ctx),
            list(&[("House", 3), ("Jungle heat", 0), ("Techno", 2)])
        );

        // Given other rules, it's the user's own, and isn't made twice.
        let rules = json!({"rules": [{"field": "genre", "op": "contains", "value": "tech"}]});
        let techno = id(&ctx, "Techno");
        run_json(
            &mut ctx,
            "update_smart_playlist",
            json!({"id": techno, "rules": rules}),
        )
        .unwrap();
        add(&mut ctx, "f", "Tech House");
        assert_eq!(
            held(&ctx),
            list(&[
                ("House", 3),
                ("Jungle heat", 0),
                ("Tech House", 1),
                ("Techno", 3)
            ])
        );
    }

    /// Analysis isn't recorded: the playlist it adds mustn't stop the edit
    /// before it being undone.
    #[test]
    fn a_key_found_by_analysis_gets_its_playlist() {
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        run_json(&mut ctx, "group_into_playlists", json!({"field": "key"})).unwrap();
        let a = add(&mut ctx, "a", "Techno");
        assert_eq!(held(&ctx), list(&[("No key", 1)]));
        let key = MusicalKey::parse("8A").map(|k| (k, 0.9));
        ctx.library
            .save_analysis(a, None, None, &[], None, key, None, false)
            .unwrap();
        ctx.library.refresh_smart_folders(false).unwrap();
        assert_eq!(held(&ctx), list(&[("8A", 1), ("No key", 0)]));
        run_json(&mut ctx, "undo", json!({})).unwrap();
        assert_eq!(held(&ctx), []);
    }

    /// Hundreds of playlists, thousands of tracks: the tree still reads at once.
    #[test]
    #[ignore = "timing; run with --release"]
    fn a_big_smart_folder_lists_quickly() {
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let import = ctx.library.import("test", "lib").unwrap();
        for n in 0..10_000 {
            let info = TrackInfo {
                path: format!("/m/{n}.mp3"),
                title: n.to_string(),
                artist: Some(format!("Artist {}", n % 2_000)),
                ..Default::default()
            };
            import.upsert_track(&n.to_string(), &info, None).unwrap();
        }
        import.commit().unwrap();
        run_json(&mut ctx, "group_into_playlists", json!({"field": "artist"})).unwrap();
        ctx.library.set_playlist_color(1, None).unwrap(); // empties the cache
        let t = std::time::Instant::now();
        assert_eq!(held(&ctx).len(), 2_000);
        let took = t.elapsed();
        eprintln!("listed 2,000 smart playlists in {took:?}");
        assert!(took.as_millis() < 500, "{took:?}");
    }
}
