//! Importing the Apple Music (iTunes) library from the XML file Music exports
//! (File > Library > Export Library…, or Settings > Advanced > "Share Library
//! XML with other applications"): its songs, added where they are, and its
//! playlists and folders, rebuilt in a top-level "Apple Music" folder.

use std::collections::HashMap;
use std::path::PathBuf;

use plist::{Dictionary, Value};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{PlaylistId, PlaylistKind, TrackId};

use crate::{Command, Context, Effect, Error, Result};

const FOLDER: &str = "Apple Music";

/// Where Music and iTunes keep a shared library XML.
fn default_path() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    [
        "Music/Music/Library.xml",
        "Music/Music/Music Library.xml",
        "Music/iTunes/iTunes Music Library.xml",
        "Music/iTunes/iTunes Library.xml",
    ]
    .iter()
    .map(|p| home.join(p))
    .find(|p| p.is_file())
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportAppleMusicInput {
    /// The exported library XML; by default the one Music shares in ~/Music.
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ImportAppleMusicOutput {
    /// Songs new to the collection.
    pub added: usize,
    /// Songs already in it.
    pub already_in_library: u64,
    /// Songs whose file isn't on this Mac (in the cloud only, or moved).
    pub not_on_this_mac: usize,
    /// Files that couldn't be read as audio (protected, damaged).
    pub failed: u64,
    pub folder_id: Option<PlaylistId>,
    pub playlists: usize,
    pub folders: usize,
}

fn text<'a>(d: &'a Dictionary, key: &str) -> Option<&'a str> {
    d.get(key).and_then(Value::as_string)
}

fn int(d: &Dictionary, key: &str) -> Option<i64> {
    d.get(key).and_then(Value::as_signed_integer)
}

/// A `file://` location as a path.
fn location(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    Some(PathBuf::from(crate::playlist_files::percent_decode(
        rest.trim_start_matches("localhost"),
    )))
}

pub struct ImportAppleMusic;

impl Command for ImportAppleMusic {
    const NAME: &'static str = "import_apple_music";
    const DESCRIPTION: &'static str = "Imports the Apple Music (iTunes) library from the XML Music exports (File > Library > Export Library…; by default the one Music shares in ~/Music): songs whose files are on this Mac join the collection where they are (not copied), with tags read from the files, and the playlists and folders are rebuilt in a top-level \"Apple Music\" folder (replaced on re-import). Music's own lists (Library, Music, Downloaded…) are skipped; smart playlists come in as their current songs.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ImportAppleMusicInput;
    type Output = ImportAppleMusicOutput;

    fn run(ctx: &mut Context, input: ImportAppleMusicInput) -> Result<ImportAppleMusicOutput> {
        let path = input.path.map(PathBuf::from).or_else(default_path).ok_or_else(|| {
            Error::NotFound(
                "an Apple Music library XML: in Music choose File > Library > Export Library…, then import that file".into(),
            )
        })?;
        let root = Value::from_file(&path)
            .map_err(|e| Error::InvalidInput(format!("{}: {e}", path.display())))?;
        let root = root
            .as_dictionary()
            .ok_or_else(|| Error::InvalidInput("not a Music library XML".into()))?;
        let tracks = root
            .get("Tracks")
            .and_then(Value::as_dictionary)
            .ok_or_else(|| Error::InvalidInput("no Tracks in it".into()))?;

        // Songs on this Mac, added where they are.
        let mut files: HashMap<i64, PathBuf> = HashMap::new();
        let mut not_on_this_mac = 0;
        for t in tracks.values().filter_map(Value::as_dictionary) {
            let (Some(id), Some(file)) =
                (int(t, "Track ID"), text(t, "Location").and_then(location))
            else {
                not_on_this_mac += 1;
                continue;
            };
            if file.is_file() {
                files.insert(id, file);
            } else {
                not_on_this_mac += 1;
            }
        }
        let mut list: Vec<PathBuf> = files.values().cloned().collect();
        list.sort();
        let copies = ctx.music_folder.take();
        let added = crate::add_files::add(ctx, list);
        ctx.music_folder = copies;
        let added = added?;
        let mut library_of: HashMap<i64, TrackId> = HashMap::new();
        for (id, file) in &files {
            if let Some(track) = ctx.library.track_by_path(&file.to_string_lossy())? {
                library_of.insert(*id, track);
            }
        }

        let mut out = ImportAppleMusicOutput {
            added: added.added.len(),
            already_in_library: added.already_in_library,
            not_on_this_mac,
            failed: added.failed_count,
            folder_id: None,
            playlists: 0,
            folders: 0,
        };
        let lists: Vec<&Dictionary> = root
            .get("Playlists")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_dictionary).collect())
            .unwrap_or_default();
        let mine = |p: &&Dictionary| {
            ![
                "Master",
                "Distinguished Kind",
                "Music",
                "Movies",
                "TV Shows",
                "Podcasts",
                "Audiobooks",
                "Purchased Music",
            ]
            .iter()
            .any(|k| p.get(k).is_some_and(|v| v.as_boolean() != Some(false)))
                && p.get("Visible").and_then(Value::as_boolean) != Some(false)
        };
        let lists: Vec<&Dictionary> = lists.into_iter().filter(mine).collect();
        if lists.is_empty() {
            return Ok(out);
        }
        // ponytail: replaces a top-level "Apple Music" folder, even one made by hand.
        for p in ctx.library.playlists()? {
            if p.parent_id.is_none() && p.kind == PlaylistKind::Folder && p.name == FOLDER {
                ctx.library.delete_playlist(p.id)?;
            }
        }
        let folder = ctx
            .library
            .create_playlist(None, FOLDER, PlaylistKind::Folder)?;
        out.folder_id = Some(folder);
        // Parents before children: walk from the top, in the XML's order.
        let mut todo: Vec<(Option<&str>, PlaylistId)> = vec![(None, folder)];
        while let Some((parent, into)) = todo.pop() {
            for p in lists
                .iter()
                .filter(|p| text(p, "Parent Persistent ID") == parent)
            {
                let name = text(p, "Name").unwrap_or("Playlist");
                let is_folder = p.get("Folder").and_then(Value::as_boolean) == Some(true);
                let kind = if is_folder {
                    PlaylistKind::Folder
                } else {
                    PlaylistKind::Playlist
                };
                let id = ctx.library.create_playlist(Some(into), name, kind)?;
                if is_folder {
                    out.folders += 1;
                    if let Some(pid) = text(p, "Playlist Persistent ID") {
                        todo.push((Some(pid), id));
                    }
                } else {
                    let ids: Vec<TrackId> = p
                        .get("Playlist Items")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|i| int(i.as_dictionary()?, "Track ID"))
                        .filter_map(|t| library_of.get(&t).copied())
                        .collect();
                    ctx.library.set_playlist_tracks(id, &ids)?;
                    out.playlists += 1;
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_json;
    use serde_json::json;

    #[test]
    fn music_library_xml_brings_songs_and_playlists() {
        let tmp = tempfile::tempdir().unwrap();
        let media = tmp.path().join("Media Folder");
        std::fs::create_dir_all(&media).unwrap();
        for f in ["a song.wav", "b.wav"] {
            crate::add_files::tests::write_wav(&media.join(f));
        }
        let url = |f: &str| format!("file://{}", media.join(f).display()).replace(' ', "%20");
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Tracks</key><dict>
  <key>1</key><dict><key>Track ID</key><integer>1</integer><key>Name</key><string>A</string><key>Location</key><string>{a}</string></dict>
  <key>2</key><dict><key>Track ID</key><integer>2</integer><key>Location</key><string>{b}</string></dict>
  <key>3</key><dict><key>Track ID</key><integer>3</integer><key>Name</key><string>Cloud only</string></dict>
</dict>
<key>Playlists</key><array>
  <dict><key>Name</key><string>Library</string><key>Master</key><true/><key>Playlist Items</key><array><dict><key>Track ID</key><integer>1</integer></dict></array></dict>
  <dict><key>Name</key><string>Music</string><key>Distinguished Kind</key><integer>4</integer></dict>
  <dict><key>Name</key><string>Sets</string><key>Folder</key><true/><key>Playlist Persistent ID</key><string>F1</string></dict>
  <dict><key>Name</key><string>Friday</string><key>Parent Persistent ID</key><string>F1</string><key>Playlist Items</key><array>
    <dict><key>Track ID</key><integer>2</integer></dict><dict><key>Track ID</key><integer>3</integer></dict><dict><key>Track ID</key><integer>1</integer></dict></array></dict>
</array></dict></plist>"#,
            a = url("a song.wav"),
            b = url("b.wav")
        );
        let file = tmp.path().join("Library.xml");
        std::fs::write(&file, xml).unwrap();
        let mut ctx = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
        ctx.music_folder = Some(tmp.path().join("TuneOx"));

        let out = run_json(&mut ctx, "import_apple_music", json!({ "path": file })).unwrap();
        assert_eq!(
            (out["added"].as_u64(), out["not_on_this_mac"].as_u64()),
            (Some(2), Some(1))
        );
        assert_eq!(
            (out["playlists"].as_u64(), out["folders"].as_u64()),
            (Some(1), Some(1))
        );
        assert!(!tmp.path().join("TuneOx").exists(), "not copied");
        let all = ctx.library.playlists().unwrap();
        let names: Vec<_> = all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Apple Music", "Sets", "Friday"]);
        let friday = ctx.library.playlist_tracks(all[2].id).unwrap();
        let paths: Vec<_> = friday
            .iter()
            .map(|&t| ctx.library.track(t).unwrap().unwrap().info.path)
            .collect();
        assert_eq!(
            paths,
            [media.join("b.wav"), media.join("a song.wav")].map(|p| p.display().to_string())
        );

        // Again: nothing new, the folder replaced.
        let again = run_json(&mut ctx, "import_apple_music", json!({ "path": file })).unwrap();
        assert_eq!(
            (
                again["added"].as_u64(),
                again["already_in_library"].as_u64()
            ),
            (Some(0), Some(2))
        );
        assert_eq!(ctx.library.playlists().unwrap().len(), 3);
    }
}
