//! `PIONEER/TuneOx/stick.json`: what TuneOx last wrote to a stick. Players
//! ignore it. It makes exports incremental (audio already copied from the
//! same file isn't copied again), lets an export remove the files only an
//! earlier export needed, and records which playlists TuneOx wrote, so ones
//! made on a player can be told apart.
//!
//! ponytail: files are identified by size and the source's modification
//! time, not a content hash; hash them if two Macs ever share a stick.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use tuneox_pioneer::pdb;

use crate::Result;
use crate::export_usb::{MARKER, on_stick, remove_apple_double, write_atomic};

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Manifest {
    pub written_by: String,
    pub formats: Vec<String>,
    /// Seconds since 1970.
    pub exported_at: String,
    /// Stays the same across exports to the same stick.
    #[serde(default)]
    pub stick_id: String,
    /// Audio and analysis files written, by their path on the stick.
    #[serde(default)]
    pub files: BTreeMap<String, Written>,
    /// Playlists and folders written, by their ID on the stick.
    #[serde(default)]
    pub playlists: BTreeMap<u32, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Written {
    pub size: u64,
    /// For audio: the file on this computer it's a copy of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Source>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Source {
    pub path: String,
    pub size: u64,
    /// Milliseconds since 1970.
    pub modified: i64,
}

/// The stick's manifest, if TuneOx exported to it. A marker from before
/// manifests listed files reads as one with no files.
pub(crate) fn read(root: &Path) -> Option<Manifest> {
    serde_json::from_slice(&std::fs::read(root.join(MARKER)).ok()?).ok()
}

pub(crate) fn write(root: &Path, manifest: &Manifest) -> Result<()> {
    let path = root.join(MARKER);
    std::fs::create_dir_all(path.parent().unwrap())?;
    let json = serde_json::to_vec_pretty(manifest).map_err(std::io::Error::other)?;
    write_atomic(&path, &json)?;
    remove_apple_double(root, &format!("/{MARKER}"));
    Ok(())
}

/// Copies audio to `dest` on the stick unless what's there is already a copy
/// of it: the same source, unchanged, per the last export's record; or, for
/// a file that record doesn't list, a file of the same size. Returns the
/// bytes copied (none if skipped) and the record for the new manifest.
pub(crate) fn copy_audio(
    from: &Path,
    root: &Path,
    dest: &str,
    before: Option<&Written>,
) -> Result<(Option<u64>, Written)> {
    let meta = std::fs::metadata(from)?;
    let source = Source {
        path: from.display().to_string(),
        size: meta.len(),
        modified: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as i64),
    };
    let to = on_stick(root, dest);
    let on_stick_size = std::fs::metadata(&to).ok().map(|m| m.len());
    let current = match before {
        Some(w) => w.from.as_ref() == Some(&source) && on_stick_size == Some(w.size),
        None => on_stick_size == Some(source.size),
    };
    let copied = if current {
        None
    } else {
        std::fs::create_dir_all(to.parent().unwrap())?;
        let tmp = to.with_extension("tuneox-partial");
        std::fs::copy(from, &tmp)?;
        std::fs::rename(&tmp, &to)?;
        Some(source.size)
    };
    let written = Written {
        size: source.size,
        from: Some(source),
    };
    Ok((copied, written))
}

/// The record for a file just written to the stick, if it's there.
pub(crate) fn written(root: &Path, stored: &str) -> Option<Written> {
    let size = std::fs::metadata(on_stick(root, stored)).ok()?.len();
    Some(Written { size, from: None })
}

/// Removes files an earlier export wrote that this one doesn't list, as long
/// as they're still what was written (same size), then any folders that
/// leaves empty. Only audio, analysis and artwork files, never anything else on the
/// stick. Returns how many files were removed.
pub(crate) fn remove_stale(root: &Path, before: &Manifest, now: &Manifest) -> usize {
    let mut removed = 0;
    for (stored, w) in &before.files {
        if now.files.contains_key(stored)
            || !(stored.starts_with("/Contents/")
                || stored.starts_with("/PIONEER/USBANLZ/")
                || stored.starts_with("/PIONEER/Artwork/"))
            || stored.contains("/../")
        {
            continue;
        }
        let path = on_stick(root, stored);
        if !std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == w.size)
            || std::fs::remove_file(&path).is_err()
        {
            continue;
        }
        removed += 1;
        if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
            let _ = std::fs::remove_file(dir.join(format!("._{}", name.to_string_lossy())));
        }
        // Up to, not including, /Contents or /PIONEER/USBANLZ; remove_dir
        // only removes empty folders.
        let top = [root.join("Contents"), root.join("PIONEER/USBANLZ")];
        let mut dir = path.parent();
        while let Some(d) = dir.filter(|d| top.iter().any(|t| d.starts_with(t) && d != t)) {
            if std::fs::remove_dir(d).is_err() {
                break;
            }
            dir = d.parent();
        }
    }
    removed
}

/// After TuneOx edits a stick's playlists (`before` → `after`): playlists
/// it created are TuneOx's too, ones it deleted are gone, renames follow.
/// Playlists made on a player stay unlisted. No-op on a stick TuneOx never
/// exported to.
pub(crate) fn note_playlists(root: &Path, before: &[u8], after: &[u8]) {
    let Some(mut m) = read(root) else { return };
    let (Ok(before), Ok(after)) = (pdb::parse(before), pdb::parse(after)) else {
        return;
    };
    m.playlists = after
        .playlists
        .iter()
        .filter(|p| {
            m.playlists.contains_key(&p.id) || !before.playlists.iter().any(|b| b.id == p.id)
        })
        .map(|p| (p.id, p.name.clone()))
        .collect();
    if let Err(e) = write(root, &m) {
        eprintln!("{}: couldn't update {MARKER}: {e}", root.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuneox_pioneer::pdb::{DeviceLibrary, PdbPlaylist};
    use tuneox_pioneer::pdb_write::write_export;

    fn pdb(lists: &[(u32, &str)]) -> Vec<u8> {
        write_export(&DeviceLibrary {
            tracks: vec![],
            playlists: lists
                .iter()
                .map(|&(id, name)| PdbPlaylist {
                    id,
                    parent_id: 0,
                    sort_order: id,
                    name: name.into(),
                    is_folder: false,
                    track_ids: vec![],
                })
                .collect(),
            histories: vec![],
        })
    }

    #[test]
    fn tuneox_edits_are_tuneox_playlists_and_player_ones_are_not() {
        let tmp = tempfile::tempdir().unwrap();
        note_playlists(tmp.path(), &pdb(&[]), &pdb(&[(1, "A")]));
        assert!(read(tmp.path()).is_none(), "no manifest, nothing written");

        let mut m = Manifest::default();
        m.playlists.insert(1, "Friday".into());
        m.playlists.insert(4, "Deleted".into());
        write(tmp.path(), &m).unwrap();
        // 2 was made on a player; TuneOx renames 1, deletes 4, creates 3.
        let before = pdb(&[(1, "Friday"), (2, "On the player"), (4, "Deleted")]);
        let after = pdb(&[(1, "Fri"), (2, "On the player"), (3, "New")]);
        note_playlists(tmp.path(), &before, &after);
        let names: Vec<_> = read(tmp.path()).unwrap().playlists.into_iter().collect();
        assert_eq!(names, [(1, "Fri".to_string()), (3, "New".to_string())]);
    }
}
