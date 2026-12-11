//! Playlists as files: m3u/m3u8 in (from other apps, or a folder of
//! downloads with its list), m3u8 or a tab-separated text list out, as
//! rekordbox's playlist menu exports them.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{PlaylistId, PlaylistKind, Track, TrackId};

use crate::export_usb::write_atomic;
use crate::{Command, Context, Effect, Error, Result};

/// The audio files an m3u/m3u8 lists, in order: comments and blank lines
/// skipped, `file://` URLs decoded, relative paths taken from `dir`.
fn entries(text: &str, dir: &Path) -> Vec<PathBuf> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| match l.strip_prefix("file://") {
            // file:///Users/… or file://localhost/Users/…
            Some(rest) => PathBuf::from(percent_decode(rest.trim_start_matches("localhost"))),
            None => dir.join(l.replace('\\', "/")),
        })
        .collect()
}

pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(h), Some(l)) = (
                bytes.get(i + 1).and_then(|&b| hex(b)),
                bytes.get(i + 2).and_then(|&b| hex(b)),
            )
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub struct ImportM3u;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportM3uInput {
    /// An .m3u or .m3u8 file.
    pub path: String,
    /// The new playlist's name; the file's name without its extension by default.
    #[serde(default)]
    pub name: Option<String>,
    /// A folder to put the playlist in; the top level by default.
    #[serde(default)]
    pub parent_id: Option<PlaylistId>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ImportM3uOutput {
    pub playlist_id: PlaylistId,
    pub name: String,
    pub tracks: usize,
    /// Of those, files that weren't in the collection and were added.
    pub added: usize,
    /// Listed files that aren't on disk or aren't readable audio.
    pub missing: Vec<String>,
}

impl Command for ImportM3u {
    const NAME: &'static str = "import_m3u";
    const DESCRIPTION: &'static str = "Makes a playlist from an .m3u or .m3u8 file. Listed files already in the collection are used; others are added to it as add_files does. Files that aren't on disk are reported in missing.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ImportM3uInput;
    type Output = ImportM3uOutput;

    fn run(ctx: &mut Context, input: ImportM3uInput) -> Result<ImportM3uOutput> {
        let file = PathBuf::from(&input.path);
        let bytes = std::fs::read(&file).map_err(|_| Error::NotFound(input.path.clone()))?;
        // m3u8 is UTF-8; old .m3u files may be Latin-1.
        let text = String::from_utf8(bytes.clone())
            .unwrap_or_else(|_| bytes.iter().map(|&b| b as char).collect());
        let dir = file.parent().unwrap_or(Path::new("/"));
        let name = input
            .name
            .filter(|n| !n.trim().is_empty())
            .or_else(|| file.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "Imported".into());

        let (mut tracks, mut missing, mut added) = (Vec::new(), Vec::new(), 0);
        for path in entries(&text, dir) {
            let text = path.to_string_lossy().into_owned();
            if let Some(id) = ctx.library.track_by_path(&text)? {
                tracks.push(id);
                continue;
            }
            if !path.is_file() {
                missing.push(text);
                continue;
            }
            let out = crate::add_files::add(ctx, vec![path])?;
            added += out.added.len();
            match out.track_ids.first() {
                Some(&id) => tracks.push(id),
                None => missing.push(text),
            }
        }
        let playlist_id =
            ctx.library
                .create_playlist(input.parent_id, &name, PlaylistKind::Playlist)?;
        ctx.library.set_playlist_tracks(playlist_id, &tracks)?;
        Ok(ImportM3uOutput {
            playlist_id,
            name,
            tracks: tracks.len(),
            added,
            missing,
        })
    }
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PlaylistFileFormat {
    M3u8,
    Txt,
}

pub struct ExportPlaylistFile;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportPlaylistFileInput {
    pub playlist_id: PlaylistId,
    /// Where to write it; replaced if it exists.
    pub path: String,
    /// m3u8 (players and other apps) or txt (a tab-separated track list).
    /// By default from the path's extension, else m3u8.
    #[serde(default)]
    pub format: Option<PlaylistFileFormat>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ExportPlaylistFileOutput {
    pub path: String,
    pub tracks: usize,
}

fn m3u8(tracks: &[Track]) -> String {
    let mut out = String::from("#EXTM3U\n");
    for t in tracks {
        let i = &t.info;
        let secs = i.duration_secs.map_or(-1, |d| d.round() as i64);
        let shown = match &i.artist {
            Some(a) if !a.is_empty() => format!("{a} - {}", i.title),
            _ => i.title.clone(),
        };
        out.push_str(&format!("#EXTINF:{secs},{shown}\n{}\n", i.path));
    }
    out
}

fn txt(tracks: &[Track]) -> String {
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let opt = |s: &Option<String>| s.as_deref().map(clean).unwrap_or_default();
    let mut out = String::from("#\tTitle\tArtist\tAlbum\tGenre\tBPM\tKey\tTime\tPath\n");
    for (n, t) in tracks.iter().enumerate() {
        let i = &t.info;
        let time = i.duration_secs.map_or(String::new(), |d| {
            let d = d.round() as u64;
            format!("{}:{:02}", d / 60, d % 60)
        });
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{time}\t{}\n",
            n + 1,
            clean(&i.title),
            opt(&i.artist),
            opt(&i.album),
            opt(&i.genre),
            i.bpm.map_or(String::new(), |b| format!("{b:.2}")),
            i.key.map_or(String::new(), |k| k.camelot()),
            clean(&i.path),
        ));
    }
    out
}

impl Command for ExportPlaylistFile {
    const NAME: &'static str = "export_playlist_file";
    const DESCRIPTION: &'static str = "Writes a playlist to a file: m3u8 (absolute paths, for players and other apps) or txt (a tab-separated list: #, title, artist, album, genre, BPM, key, time, path).";
    const EFFECT: Effect = Effect::Read;
    type Input = ExportPlaylistFileInput;
    type Output = ExportPlaylistFileOutput;

    fn run(ctx: &mut Context, input: ExportPlaylistFileInput) -> Result<ExportPlaylistFileOutput> {
        ctx.library
            .playlist(input.playlist_id)?
            .ok_or_else(|| Error::NotFound(format!("playlist {}", input.playlist_id)))?;
        let ids: Vec<TrackId> = ctx.library.playlist_tracks(input.playlist_id)?;
        let mut tracks = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(t) = ctx.library.track(id)? {
                tracks.push(t);
            }
        }
        let path = PathBuf::from(&input.path);
        let format = input.format.unwrap_or_else(|| {
            match path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("txt") => PlaylistFileFormat::Txt,
                _ => PlaylistFileFormat::M3u8,
            }
        });
        let text = match format {
            PlaylistFileFormat::M3u8 => m3u8(&tracks),
            PlaylistFileFormat::Txt => txt(&tracks),
        };
        write_atomic(&path, text.as_bytes())?;
        Ok(ExportPlaylistFileOutput {
            path: input.path,
            tracks: tracks.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tuneox_library::Library;

    #[test]
    fn reads_m3u_paths_urls_and_relative_entries() {
        let text = "\u{feff}#EXTM3U\n#EXTINF:300,A - B\n/music/a b.mp3\n\nfile:///music/caf%C3%A9.flac\nsub\\c.wav\n";
        let got = entries(text, Path::new("/lists"));
        assert_eq!(
            got,
            [
                PathBuf::from("/music/a b.mp3"),
                PathBuf::from("/music/café.flac"),
                PathBuf::from("/lists/sub/c.wav")
            ]
        );
    }

    #[test]
    fn playlists_go_out_to_m3u8_and_text_and_back_in() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        // Two collection tracks whose files exist (not real audio: they're
        // found by path, never read).
        let mut ids = Vec::new();
        for (title, artist) in [("Bulletproof", Some("La Roux")), ("Tab\tTitle", None)] {
            let path = tmp.path().join(format!("{}.mp3", ids.len()));
            std::fs::write(&path, b"x").unwrap();
            let info = tuneox_core::TrackInfo {
                path: path.display().to_string(),
                title: title.into(),
                artist: artist.map(Into::into),
                duration_secs: Some(206.4),
                bpm: Some(123.0),
                ..Default::default()
            };
            let import = ctx.library.import("test", "local").unwrap();
            ids.push(
                import
                    .upsert_track(&info.path.clone(), &info, None)
                    .unwrap()
                    .id,
            );
            import.commit().unwrap();
        }
        let list = ctx
            .library
            .create_playlist(None, "Set", PlaylistKind::Playlist)
            .unwrap();
        ctx.library
            .set_playlist_tracks(list, &[ids[1], ids[0]])
            .unwrap();

        let run = |ctx: &mut Context, name: &str, input: serde_json::Value| {
            crate::run_json(ctx, name, input).unwrap()
        };
        let m3u = tmp.path().join("Set.m3u8");
        run(
            &mut ctx,
            "export_playlist_file",
            json!({ "playlist_id": list, "path": m3u }),
        );
        let text = std::fs::read_to_string(&m3u).unwrap();
        assert!(
            text.starts_with("#EXTM3U\n#EXTINF:206,Tab\tTitle\n"),
            "{text}"
        );
        assert!(text.contains("#EXTINF:206,La Roux - Bulletproof\n"));

        let txt = tmp.path().join("Set.txt");
        run(
            &mut ctx,
            "export_playlist_file",
            json!({ "playlist_id": list, "path": txt }),
        );
        let text = std::fs::read_to_string(&txt).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(
            lines[1].starts_with("1\tTab Title\t\t\t\t123.00\t\t3:26\t"),
            "{}",
            lines[1]
        );

        // Back in: the same tracks, in order, plus a file that's gone.
        std::fs::write(
            &m3u,
            format!(
                "{text}/nowhere/gone.mp3\n",
                text = std::fs::read_to_string(&m3u).unwrap()
            ),
        )
        .unwrap();
        let out = run(&mut ctx, "import_m3u", json!({ "path": m3u }));
        assert_eq!(out["name"], "Set");
        assert_eq!(out["tracks"], 2);
        assert_eq!(out["added"], 0);
        assert_eq!(out["missing"], json!(["/nowhere/gone.mp3"]));
        let made = out["playlist_id"].as_i64().unwrap();
        assert_eq!(ctx.library.playlist_tracks(made).unwrap(), [ids[1], ids[0]]);
    }
}
