//! Library backups: one file holding the whole library and its settings,
//! made by hand or once a day automatically, and restoring from one.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Command, Context, Effect, Error, Result};

const EXT: &str = "tuneoxbackup";
/// Automatic backups kept; older ones are deleted.
const AUTO_KEEP: usize = 7;
const AUTO_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// Settings kept next to the library, saved with it.
const SIDE_FILES: [&str; 2] = ["player-settings.json", "related-tracks.json"];

fn library_dir(ctx: &Context) -> Result<PathBuf> {
    ctx.library_path
        .as_ref()
        .and_then(|p| p.parent())
        .map(Path::to_path_buf)
        .ok_or_else(|| Error::InvalidInput("this library isn't saved on disk".into()))
}

/// Where backups go unless told otherwise.
fn backups_dir(ctx: &Context) -> Result<PathBuf> {
    Ok(library_dir(ctx)?.join("Backups"))
}

/// `dir/{name}.tuneoxbackup`, or `{name} 2`, `{name} 3`... if that's taken.
fn unused(dir: &Path, name: &str) -> PathBuf {
    (1..)
        .map(|n| match n {
            1 => dir.join(format!("{name}.{EXT}")),
            n => dir.join(format!("{name} {n}.{EXT}")),
        })
        .find(|p| !p.exists())
        .unwrap()
}

fn write_backup(ctx: &Context, path: &Path) -> Result<()> {
    let dir = library_dir(ctx)?;
    let files: Vec<_> = SIDE_FILES
        .iter()
        .filter_map(|name| Some((name.to_string(), std::fs::read(dir.join(name)).ok()?)))
        .collect();
    ctx.library.backup_to(path, &files)?;
    Ok(())
}

/// Backups in `dir` whose names start with `prefix`, newest first.
fn backups(dir: &Path, prefix: &str) -> Vec<(SystemTime, PathBuf)> {
    let mut found: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == EXT))
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(prefix))
        })
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BackupLibraryInput {
    /// Where to write it; omit for the Backups folder next to the library.
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// An automatic backup: skipped if the last one is under a day old; the
    /// newest seven are kept.
    #[serde(default)]
    pub auto: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct BackupLibraryOutput {
    /// The backup written; none if an automatic one wasn't due.
    pub path: Option<String>,
}

pub struct BackupLibrary;

impl Command for BackupLibrary {
    const NAME: &'static str = "backup_library";
    const DESCRIPTION: &'static str = "Saves the whole library (tracks, tags, cues, grids, playlists, history, My Tags, undo record) and its settings to one .tuneoxbackup file, by default in the Backups folder next to the library. With auto, only if the last automatic backup is a day old, keeping the newest seven. Audio files and analysis caches aren't included.";
    const EFFECT: Effect = Effect::Read;
    type Input = BackupLibraryInput;
    type Output = BackupLibraryOutput;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<BackupLibraryOutput> {
        let dir = backups_dir(ctx)?;
        let prefix = if i.auto { "Auto " } else { "TuneOx " };
        if i.auto
            && backups(&dir, prefix)
                .first()
                .is_some_and(|(at, _)| at.elapsed().unwrap_or_default() < AUTO_EVERY)
        {
            return Ok(BackupLibraryOutput { path: None });
        }
        let path = match i.path {
            Some(p) => p,
            None => unused(&dir, &format!("{prefix}{}", ctx.library.local_stamp()?)),
        };
        write_backup(ctx, &path)?;
        if i.auto {
            for (_, old) in backups(&dir, prefix).into_iter().skip(AUTO_KEEP) {
                let _ = std::fs::remove_file(old);
            }
        }
        Ok(BackupLibraryOutput {
            path: Some(path.to_string_lossy().into()),
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RestoreLibraryInput {
    /// A .tuneoxbackup file.
    pub path: PathBuf,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RestoreLibraryOutput {
    /// The library as it was just before, saved in case the restore was a
    /// mistake.
    pub before: String,
}

pub struct RestoreLibrary;

impl Command for RestoreLibrary {
    const NAME: &'static str = "restore_library";
    const DESCRIPTION: &'static str = "Replaces the whole library and its settings with a backup (backup_library). The library as it was is first saved to the Backups folder as 'Before restore …', so this can be reversed by restoring that.";
    const EFFECT: Effect = Effect::Edit;
    type Input = RestoreLibraryInput;
    type Output = RestoreLibraryOutput;

    fn run(ctx: &mut Context, i: Self::Input) -> Result<RestoreLibraryOutput> {
        if !i.path.is_file() {
            return Err(Error::NotFound(i.path.display().to_string()));
        }
        let stamp = ctx.library.local_stamp()?;
        let before = unused(&backups_dir(ctx)?, &format!("Before restore {stamp}"));
        write_backup(ctx, &before)?;
        let files = ctx.library.restore_from(&i.path)?;
        let dir = library_dir(ctx)?;
        for name in SIDE_FILES {
            let path = dir.join(name);
            match files.iter().find(|(n, _)| n == name) {
                Some((_, data)) => crate::export_usb::write_atomic(&path, data)?,
                None => {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        Ok(RestoreLibraryOutput {
            before: before.to_string_lossy().into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tuneox_library::Library;

    #[test]
    fn backups_restore_the_library_and_its_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("library.db");
        let mut ctx = Context::new(Library::open(&path).unwrap(), Some(path.clone()));
        let run = |ctx: &mut Context, name: &str, input: serde_json::Value| {
            crate::run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
        };
        let lists = |ctx: &mut Context| ctx.library.playlists().unwrap().len();
        run(&mut ctx, "create_playlist", json!({ "name": "Kept" }));
        std::fs::write(tmp.path().join("related-tracks.json"), "[]").unwrap();
        let backup = run(&mut ctx, "backup_library", json!({}))["path"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(backup.contains("/Backups/TuneOx "), "{backup}");

        // Changes after the backup, seen by another connection too.
        run(&mut ctx, "create_playlist", json!({ "name": "Later" }));
        std::fs::remove_file(tmp.path().join("related-tracks.json")).unwrap();
        let other = Library::open(&path).unwrap();
        assert_eq!(other.playlists().unwrap().len(), 2);

        let out = run(&mut ctx, "restore_library", json!({ "path": backup }));
        assert_eq!(lists(&mut ctx), 1);
        assert_eq!(other.playlists().unwrap().len(), 1);
        assert!(tmp.path().join("related-tracks.json").is_file());
        // The library as it was before is a backup of its own.
        run(
            &mut ctx,
            "restore_library",
            json!({ "path": out["before"] }),
        );
        assert_eq!(lists(&mut ctx), 2);

        // Not a backup: refused, library untouched.
        std::fs::write(tmp.path().join("junk.tuneoxbackup"), "not sqlite").unwrap();
        assert!(
            crate::run_json(
                &mut ctx,
                "restore_library",
                json!({ "path": tmp.path().join("junk.tuneoxbackup") })
            )
            .is_err()
        );
        assert_eq!(lists(&mut ctx), 2);

        // Automatic backups: at most one a day.
        assert!(run(&mut ctx, "backup_library", json!({ "auto": true }))["path"].is_string());
        assert!(run(&mut ctx, "backup_library", json!({ "auto": true }))["path"].is_null());
    }
}
