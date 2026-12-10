//! Missing files: collection tracks whose audio isn't where the library
//! says, and pointing them at where it went (one by one, by folder, or by
//! searching folders for the same file name).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{Track, TrackId};

use crate::{Command, Context, Effect, Error, Result};

#[derive(Debug, Serialize, JsonSchema)]
pub struct MissingFile {
    pub track_id: TrackId,
    pub path: String,
    pub title: String,
    pub artist: Option<String>,
}

fn missing(ctx: &Context) -> Result<Vec<Track>> {
    Ok(ctx
        .library
        .tracks(0, u32::MAX)?
        .into_iter()
        .filter(|t| !Path::new(&t.info.path).is_file())
        .collect())
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListMissingFilesInput {}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ListMissingFilesOutput {
    pub missing: Vec<MissingFile>,
}

pub struct ListMissingFiles;

impl Command for ListMissingFiles {
    const NAME: &'static str = "list_missing_files";
    const DESCRIPTION: &'static str = "Collection tracks whose audio file isn't where the library says (moved, renamed, or on a drive that isn't connected).";
    const EFFECT: Effect = Effect::Read;
    type Input = ListMissingFilesInput;
    type Output = ListMissingFilesOutput;

    fn run(ctx: &mut Context, _: Self::Input) -> Result<ListMissingFilesOutput> {
        let missing = missing(ctx)?
            .into_iter()
            .map(|t| MissingFile {
                track_id: t.id,
                path: t.info.path,
                title: t.info.title,
                artist: t.info.artist,
            })
            .collect();
        Ok(ListMissingFilesOutput { missing })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Move {
    pub track_id: TrackId,
    /// Where its file is now.
    pub path: PathBuf,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelocateTracksInput {
    /// Tracks and where each one's file is now.
    #[serde(default)]
    pub moves: Vec<Move>,
    /// A folder that moved: every missing track under `from` is looked for
    /// at the same place under `to`.
    #[serde(default)]
    pub from: Option<PathBuf>,
    #[serde(default)]
    pub to: Option<PathBuf>,
}

#[derive(Debug, Default, Serialize, JsonSchema)]
pub struct RelocateOutput {
    /// Tracks now pointing at their file.
    pub relocated: Vec<TrackId>,
    /// Missing tracks still not found.
    pub not_found: usize,
    /// Tracks with more than one file that could be theirs, left as they are.
    pub ambiguous: Vec<TrackId>,
}

fn relocate(ctx: &mut Context, moves: &[(TrackId, PathBuf)]) -> Result<Vec<TrackId>> {
    for (_, path) in moves {
        if !path.is_file() {
            return Err(Error::InvalidInput(format!(
                "{} isn't a file",
                path.display()
            )));
        }
    }
    let import = ctx.library.import("files", "local")?;
    for (id, path) in moves {
        import.set_path(*id, &path.to_string_lossy())?;
    }
    import.commit()?;
    Ok(moves.iter().map(|(id, _)| *id).collect())
}

pub struct RelocateTracks;

impl Command for RelocateTracks {
    const NAME: &'static str = "relocate_tracks";
    const DESCRIPTION: &'static str = "Points tracks at where their audio file is now: each of `moves`, or, with `from` and `to`, every missing track under folder `from` at the same place under `to`. Tags, cues, grids and playlists stay.";
    const EFFECT: Effect = Effect::Edit;
    type Input = RelocateTracksInput;
    type Output = RelocateOutput;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<RelocateOutput> {
        let mut moves: Vec<_> = i.moves.into_iter().map(|m| (m.track_id, m.path)).collect();
        let mut not_found = 0;
        match (i.from, i.to) {
            (Some(from), Some(to)) => {
                for t in missing(ctx)? {
                    let Ok(rest) = Path::new(&t.info.path).strip_prefix(&from) else {
                        continue;
                    };
                    let path = to.join(rest);
                    if path.is_file() {
                        moves.push((t.id, path));
                    } else {
                        not_found += 1;
                    }
                }
            }
            (None, None) => {}
            _ => return Err(Error::InvalidInput("give both from and to".into())),
        }
        let relocated = relocate(ctx, &moves)?;
        Ok(RelocateOutput {
            relocated,
            not_found,
            ..Default::default()
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutoRelocateInput {
    /// Folders to search, with everything in them.
    pub folders: Vec<PathBuf>,
}

pub struct AutoRelocate;

impl Command for AutoRelocate {
    const NAME: &'static str = "auto_relocate";
    const DESCRIPTION: &'static str = "Finds missing tracks' files in the given folders by file name (and size, when several share a name) and points the tracks at them. Tracks with more than one candidate are left for relocate_tracks.";
    const EFFECT: Effect = Effect::Edit;
    type Input = AutoRelocateInput;
    type Output = RelocateOutput;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<RelocateOutput> {
        let (mut files, mut not_audio) = (Vec::new(), 0);
        for folder in &i.folders {
            crate::add_files::collect(folder, &mut files, &mut not_audio);
        }
        let key = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
        let mut by_name: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for f in files {
            if let Some(k) = key(&f) {
                by_name.entry(k).or_default().push(f);
            }
        }
        let mut out = RelocateOutput::default();
        let mut moves = Vec::new();
        for t in missing(ctx)? {
            let found = key(Path::new(&t.info.path)).and_then(|k| by_name.get(&k));
            let Some(found) = found else {
                out.not_found += 1;
                continue;
            };
            // Several files of that name: the one of the same size, if just one is.
            let pick: Vec<_> = if found.len() == 1 {
                found.iter().collect()
            } else {
                found
                    .iter()
                    .filter(|p| {
                        t.info.file_size.is_some()
                            && std::fs::metadata(p).map(|m| m.len()).ok() == t.info.file_size
                    })
                    .collect()
            };
            match pick.as_slice() {
                [one] => moves.push((t.id, (*one).clone())),
                _ => out.ambiguous.push(t.id),
            }
        }
        out.relocated = relocate(ctx, &moves)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tuneox_core::TrackInfo;

    #[test]
    fn missing_files_are_found_and_relocated() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("old"), tmp.path().join("new"));
        std::fs::create_dir_all(new.join("sub")).unwrap();
        let mut ctx = Context::new(tuneox_library::Library::open_in_memory().unwrap(), None);
        let import = ctx.library.import("files", "local").unwrap();
        let add = |name: &str| {
            let info = TrackInfo {
                path: old.join(name).to_string_lossy().into(),
                title: name.into(),
                ..Default::default()
            };
            import.upsert_track(name, &info, None).unwrap().id
        };
        let (a, b, c, d) = (add("sub/A.mp3"), add("B.mp3"), add("C.mp3"), add("D.mp3"));
        import.commit().unwrap();
        let run = |ctx: &mut Context, name: &str, input: serde_json::Value| {
            crate::run_json(ctx, name, input).unwrap()
        };
        let ids = |v: &serde_json::Value| -> Vec<i64> {
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| {
                    x.as_i64()
                        .unwrap_or_else(|| x["track_id"].as_i64().unwrap())
                })
                .collect()
        };
        assert_eq!(
            ids(&run(&mut ctx, "list_missing_files", json!({}))["missing"]),
            [a, b, c, d]
        );

        // A moved folder.
        std::fs::write(new.join("sub/A.mp3"), b"a").unwrap();
        let out = run(
            &mut ctx,
            "relocate_tracks",
            json!({ "from": old, "to": new }),
        );
        assert_eq!(
            (ids(&out["relocated"]), out["not_found"].as_u64()),
            (vec![a], Some(3))
        );
        // One by one.
        std::fs::write(tmp.path().join("b-renamed.mp3"), b"b").unwrap();
        run(
            &mut ctx,
            "relocate_tracks",
            json!({ "moves": [{ "track_id": b, "path": tmp.path().join("b-renamed.mp3") }] }),
        );
        // Searching: C is found, D is in two places and left alone.
        for dir in ["x", "y"] {
            std::fs::create_dir_all(tmp.path().join(dir)).unwrap();
            std::fs::write(tmp.path().join(dir).join("D.mp3"), b"d").unwrap();
        }
        std::fs::write(tmp.path().join("x/c.MP3"), b"c").unwrap();
        let out = run(
            &mut ctx,
            "auto_relocate",
            json!({ "folders": [tmp.path()] }),
        );
        assert_eq!(
            (ids(&out["relocated"]), ids(&out["ambiguous"])),
            (vec![c], vec![d])
        );
        assert_eq!(
            ids(&run(&mut ctx, "list_missing_files", json!({}))["missing"]),
            [d]
        );
    }
}
