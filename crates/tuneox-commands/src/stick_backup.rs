//! Device library backups (rekordbox's Device Library Backup, which is paid
//! and cloud-only there): a stick's `PIONEER` folder (databases, analysis,
//! artwork, settings) copied to a folder on this computer, optionally with
//! its audio, and put back on a stick later.
//!
//! A backup is a folder mirroring the stick (`PIONEER/…`, `Contents/…`) with
//! `tuneox-backup.json` describing it. `PIONEER/extracted` (which holds what
//! looks like stored credentials) is never read, copied or replaced, nor are
//! the backups an export leaves in `PIONEER/TuneOx/backup-*`.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Command, Context, Effect, Error, Result};

const MANIFEST: &str = "tuneox-backup.json";
/// Under the stick root: never read or replaced.
const SKIPPED: [&str; 1] = ["PIONEER/extracted"];
/// The stick's library: replaced as a whole on restore, so files only the
/// stick had (newer analysis, say) don't mix with the backup's.
const LIBRARY: [&str; 3] = ["PIONEER/rekordbox", "PIONEER/USBANLZ", "PIONEER/Artwork"];

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct UsbBackup {
    /// The backup's folder.
    pub path: String,
    /// The stick's volume name when it was backed up.
    pub stick_name: String,
    /// TuneOx's ID for the stick (`PIONEER/TuneOx/stick.json`), if TuneOx
    /// exported to it.
    pub stick_id: Option<String>,
    /// Seconds since 1970.
    pub created_at: u64,
    pub device_library: bool,
    pub onelibrary: bool,
    /// The audio (`Contents`) is in it too.
    pub audio: bool,
    pub files: u64,
    pub bytes: u64,
}

fn stick_id(root: &Path) -> Option<String> {
    crate::stick_manifest::read(root)
        .map(|m| m.stick_id)
        .filter(|id| !id.is_empty())
}

fn volume_name(root: &Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string())
}

fn has_library(root: &Path) -> (bool, bool) {
    let db = root.join(crate::export_usb::REKORDBOX_DIR);
    (
        db.join("export.pdb").is_file(),
        db.join("exportLibrary.db").is_file(),
    )
}

/// Copies `from` into `to` (both under their roots), skipping hidden files,
/// `SKIPPED` and export backups. Counts files and bytes.
fn copy_tree(from_root: &Path, to_root: &Path, rel: &Path, count: &mut (u64, u64)) -> Result<()> {
    let from = from_root.join(rel);
    let Ok(entries) = std::fs::read_dir(&from) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = rel.join(&name);
        let text = rel.to_string_lossy().replace('\\', "/");
        if name.starts_with('.')
            || SKIPPED.contains(&text.as_str())
            || name == "gcred.dat"
            || text.starts_with("PIONEER/TuneOx/backup-")
        {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(from_root, to_root, &rel, count)?;
        } else if kind.is_file() {
            let to = to_root.join(&rel);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            count.1 += std::fs::copy(entry.path(), &to)?;
            count.0 += 1;
        }
    }
    Ok(())
}

fn backups_dir(ctx: &Context, dir: Option<String>) -> Result<PathBuf> {
    match dir {
        Some(d) => Ok(PathBuf::from(d)),
        None => ctx
            .library_path
            .as_ref()
            .and_then(|p| p.parent())
            .map(|d| d.join("Device Library Backups"))
            .ok_or_else(|| Error::InvalidInput("give a folder for the backups".into())),
    }
}

fn read_backup(dir: &Path) -> Option<UsbBackup> {
    let mut b: UsbBackup = serde_json::from_slice(&std::fs::read(dir.join(MANIFEST)).ok()?).ok()?;
    b.path = dir.display().to_string();
    Some(b)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BackupUsbInput {
    /// The stick, where it's mounted.
    pub path: String,
    /// Copy the audio (`Contents`) too. Off by default: the library alone is
    /// small, and the audio is usually on this computer already.
    #[serde(default)]
    pub audio: bool,
    /// The folder backups go in; by default `Device Library Backups` next
    /// to the library.
    #[serde(default)]
    pub dir: Option<String>,
}

pub struct BackupUsb;

impl Command for BackupUsb {
    const NAME: &'static str = "backup_usb";
    const DESCRIPTION: &'static str = "Backs up a USB stick's device library to a folder on this computer: its PIONEER folder (export.pdb, exportLibrary.db, analysis files, artwork, player settings), and with `audio` its Contents folder too. Each backup is a new folder with a tuneox-backup.json manifest; list_usb_backups lists them and restore_usb puts one back. The stick is only read.";
    const EFFECT: Effect = Effect::Read;
    type Input = BackupUsbInput;
    type Output = UsbBackup;

    fn run(ctx: &mut Context, input: BackupUsbInput) -> Result<UsbBackup> {
        let root = PathBuf::from(&input.path);
        let (device_library, onelibrary) = has_library(&root);
        if !device_library && !onelibrary {
            return Err(Error::InvalidInput(format!(
                "{} has no rekordbox library to back up",
                root.display()
            )));
        }
        let created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let stick_name = volume_name(&root);
        let parent = backups_dir(ctx, input.dir)?;
        let dir = (1..)
            .map(|n| match n {
                1 => parent.join(format!("{stick_name} {created_at}")),
                n => parent.join(format!("{stick_name} {created_at} {n}")),
            })
            .find(|p| !p.exists())
            .expect("a free name");
        std::fs::create_dir_all(&dir)?;
        let mut count = (0, 0);
        ctx.progress("backing up the device library", 0, 1);
        copy_tree(&root, &dir, Path::new("PIONEER"), &mut count)?;
        if input.audio {
            ctx.progress("backing up the audio", 0, 1);
            copy_tree(&root, &dir, Path::new("Contents"), &mut count)?;
        }
        let backup = UsbBackup {
            path: dir.display().to_string(),
            stick_name,
            stick_id: stick_id(&root),
            created_at,
            device_library,
            onelibrary,
            audio: input.audio,
            files: count.0,
            bytes: count.1,
        };
        crate::export_usb::write_atomic(
            &dir.join(MANIFEST),
            &serde_json::to_vec_pretty(&backup).expect("JSON"),
        )?;
        Ok(backup)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListUsbBackupsInput {
    /// The folder backups are in; by default `Device Library Backups` next
    /// to the library.
    #[serde(default)]
    pub dir: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ListUsbBackupsOutput {
    /// Newest first.
    pub backups: Vec<UsbBackup>,
}

pub struct ListUsbBackups;

impl Command for ListUsbBackups {
    const NAME: &'static str = "list_usb_backups";
    const DESCRIPTION: &'static str = "The device library backups made with backup_usb, newest first, with which stick each came from.";
    const EFFECT: Effect = Effect::Read;
    type Input = ListUsbBackupsInput;
    type Output = ListUsbBackupsOutput;

    fn run(ctx: &mut Context, input: ListUsbBackupsInput) -> Result<ListUsbBackupsOutput> {
        let dir = backups_dir(ctx, input.dir)?;
        let mut backups: Vec<UsbBackup> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| read_backup(&e.path()))
            .collect();
        backups.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.path.cmp(&a.path)));
        Ok(ListUsbBackupsOutput { backups })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RestoreUsbInput {
    /// The backup's folder (from list_usb_backups).
    pub backup: String,
    /// The stick to put it on, where it's mounted.
    pub path: String,
    /// Restore over a stick holding a different library (another stick's
    /// ID, or another name).
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RestoreUsbOutput {
    pub files: u64,
    pub bytes: u64,
}

pub struct RestoreUsb;

impl Command for RestoreUsb {
    const NAME: &'static str = "restore_usb";
    const DESCRIPTION: &'static str = "Puts a device library backup back on a USB stick: the stick's library (PIONEER/rekordbox, USBANLZ, Artwork) is replaced by the backup's, its player settings overwritten, and the backup's audio (if it has any) copied into Contents; other audio on the stick stays. Refuses a stick holding another stick's library (by TuneOx's stick ID, else its name) unless `force`; an empty stick is fine.";
    const EFFECT: Effect = Effect::Destructive;
    type Input = RestoreUsbInput;
    type Output = RestoreUsbOutput;

    fn run(_ctx: &mut Context, input: RestoreUsbInput) -> Result<RestoreUsbOutput> {
        let dir = PathBuf::from(&input.backup);
        let backup = read_backup(&dir).ok_or_else(|| {
            Error::NotFound(format!("a device library backup in {}", dir.display()))
        })?;
        let root = PathBuf::from(&input.path);
        if !root.is_dir() {
            return Err(Error::NotFound(root.display().to_string()));
        }
        let (pdb, onelibrary) = has_library(&root);
        if (pdb || onelibrary) && !input.force {
            let same = match (stick_id(&root), &backup.stick_id) {
                (Some(here), Some(there)) => here == *there,
                _ => volume_name(&root) == backup.stick_name,
            };
            if !same {
                return Err(Error::InvalidInput(format!(
                    "{} holds another stick's library (the backup is of \"{}\"); pass force to replace it",
                    root.display(),
                    backup.stick_name
                )));
            }
        }
        for part in LIBRARY {
            let p = root.join(part);
            if p.is_dir() {
                std::fs::remove_dir_all(&p)?;
            }
        }
        let mut count = (0, 0);
        copy_tree(&dir, &root, Path::new("PIONEER"), &mut count)?;
        copy_tree(&dir, &root, Path::new("Contents"), &mut count)?;
        Ok(RestoreUsbOutput {
            files: count.0,
            bytes: count.1,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;
    use tuneox_library::Library;

    use crate::{Context, run_json};

    fn write(root: &Path, rel: &str, bytes: &[u8]) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    /// A fake stick: a Device Library, analysis, settings, audio, and the
    /// credentials-like file that must never be touched.
    fn stick(root: &Path, id: &str) {
        write(root, "PIONEER/rekordbox/export.pdb", b"pdb v1");
        write(root, "PIONEER/rekordbox/exportLibrary.db", b"onelibrary v1");
        write(root, "PIONEER/USBANLZ/P001/0001/ANLZ0000.DAT", b"anlz");
        write(root, "PIONEER/MYSETTING.DAT", b"settings v1");
        write(root, "PIONEER/extracted/gcred.dat", b"secret");
        write(
            root,
            "PIONEER/TuneOx/backup-1/export.pdb",
            b"old export backup",
        );
        write(
            root,
            "PIONEER/TuneOx/stick.json",
            format!(r#"{{"written_by":"t","formats":[],"exported_at":"0","stick_id":"{id}"}}"#)
                .as_bytes(),
        );
        write(root, "Contents/a.mp3", b"audio");
    }

    #[test]
    fn device_library_backs_up_and_restores_to_the_same_stick_only() {
        let tmp = tempfile::tempdir().unwrap();
        let usb = tmp.path().join("WALTER");
        let other = tmp.path().join("OTHER");
        let backups = tmp.path().join("backups");
        stick(&usb, "stick-1");
        stick(&other, "stick-2");
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let dir = backups.display().to_string();

        let b = run_json(&mut ctx, "backup_usb", json!({ "path": usb, "dir": dir })).unwrap();
        assert_eq!(b["stick_name"], "WALTER");
        assert_eq!(b["stick_id"], "stick-1");
        assert_eq!(
            b["files"], 5,
            "PIONEER only, without extracted/ or export backups"
        );
        let bdir = Path::new(b["path"].as_str().unwrap()).to_path_buf();
        assert!(!bdir.join("PIONEER/extracted").exists());
        assert!(!bdir.join("Contents").exists());
        assert!(!bdir.join("PIONEER/TuneOx/backup-1").exists());
        let with_audio = run_json(
            &mut ctx,
            "backup_usb",
            json!({ "path": usb, "dir": dir, "audio": true }),
        )
        .unwrap();
        assert_eq!(with_audio["files"], 6);
        let list = run_json(&mut ctx, "list_usb_backups", json!({ "dir": dir })).unwrap();
        assert_eq!(list["backups"].as_array().unwrap().len(), 2);

        // The stick changes; restoring brings back the backup's library.
        write(&usb, "PIONEER/rekordbox/export.pdb", b"pdb v2");
        write(&usb, "PIONEER/USBANLZ/P002/0002/ANLZ0000.DAT", b"new anlz");
        write(&usb, "Contents/b.mp3", b"new audio");
        let restored = run_json(
            &mut ctx,
            "restore_usb",
            json!({ "backup": bdir, "path": usb }),
        )
        .unwrap();
        assert_eq!(restored["files"], 5);
        assert_eq!(
            std::fs::read(usb.join("PIONEER/rekordbox/export.pdb")).unwrap(),
            b"pdb v1"
        );
        assert!(
            !usb.join("PIONEER/USBANLZ/P002").exists(),
            "the library is replaced as a whole"
        );
        assert!(usb.join("Contents/b.mp3").exists(), "other audio stays");
        assert_eq!(
            std::fs::read(usb.join("PIONEER/extracted/gcred.dat")).unwrap(),
            b"secret"
        );

        // Another stick's library is refused unless forced; an empty stick is fine.
        let err = run_json(
            &mut ctx,
            "restore_usb",
            json!({ "backup": bdir, "path": other }),
        );
        assert!(err.is_err());
        assert_eq!(
            std::fs::read(other.join("PIONEER/rekordbox/export.pdb")).unwrap(),
            b"pdb v1"
        );
        write(&other, "PIONEER/rekordbox/export.pdb", b"other pdb");
        run_json(
            &mut ctx,
            "restore_usb",
            json!({ "backup": bdir, "path": other, "force": true }),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(other.join("PIONEER/rekordbox/export.pdb")).unwrap(),
            b"pdb v1"
        );
        let empty = tmp.path().join("EMPTY");
        std::fs::create_dir(&empty).unwrap();
        run_json(
            &mut ctx,
            "restore_usb",
            json!({ "backup": with_audio["path"], "path": empty }),
        )
        .unwrap();
        assert!(empty.join("Contents/a.mp3").is_file());
        assert!(!empty.join("PIONEER/extracted").exists());

        assert!(
            run_json(
                &mut ctx,
                "backup_usb",
                json!({ "path": empty.join("Contents"), "dir": dir })
            )
            .is_err()
        );
    }
}
