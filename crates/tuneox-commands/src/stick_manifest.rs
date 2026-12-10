//! `PIONEER/TuneOx/stick.json`: what TuneOx last wrote to a stick. Players
//! ignore it. It makes exports incremental (audio already copied from the
//! same file isn't copied again), lets an export remove the files only an
//! earlier export needed, and records which playlists TuneOx wrote, so ones
//! made on a player can be told apart.
//!
//! ponytail: files are identified by size and the source's modification
//! time, not a content hash; hash them if two Macs ever share a stick.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use tuneox_core::PlaylistId;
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
    /// A hash of each track's tags as written (`tag_hash`), by its audio
    /// path on the stick: tells tags changed on the stick from ones changed
    /// in TuneOx.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tags: BTreeMap<String, u64>,
    /// The library playlist each stick playlist was written from, by its ID
    /// on the stick: tracks added to one on the stick go into the library's
    /// too, or the next sync would take them off again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub from_library: BTreeMap<u32, PlaylistId>,
    /// What was exported, so `sync_usb_sticks` can export it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<Selection>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Selection {
    /// The library it came from: a stick another library exported to isn't
    /// synced from this one.
    pub library: String,
    /// The library's playlists that were exported; `None` for all of them.
    pub playlist_ids: Option<Vec<PlaylistId>>,
    /// Playlists deleted from the stick in TuneOx: kept off it, unless an
    /// export chooses one again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<PlaylistId>,
    pub newer_players: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Written {
    pub size: u64,
    /// For audio: the file on this computer it's a copy of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Source>,
    /// For analysis and artwork: a hash of the bytes written, so the next
    /// export knows they're unchanged without reading them back (a cold
    /// stick reads slowly).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<u64>,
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
/// of it: the same source, unchanged, per the last export's record; or the
/// same audio, whatever its tags say (players read tags from the stick's
/// library, not the file). Returns the bytes copied (none if skipped) and
/// the record for the new manifest.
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
    let current = match (before, on_stick_size) {
        (Some(w), Some(size)) if w.from.as_ref() == Some(&source) && size == w.size => true,
        (_, Some(_)) => same_audio(from, &to),
        (_, None) => false,
    };
    let (copied, size) = match on_stick_size.filter(|_| current) {
        Some(size) => (None, size),
        None => {
            std::fs::create_dir_all(to.parent().unwrap())?;
            let tmp = to.with_extension("tuneox-partial");
            std::fs::copy(from, &tmp)?;
            std::fs::rename(&tmp, &to)?;
            (Some(source.size), source.size)
        }
    };
    let written = Written {
        size,
        from: Some(source),
        hash: None,
    };
    Ok((copied, written))
}

/// Where a file's audio is, as (offset, length): what's left with tags and
/// other metadata set aside, so a copy whose tags or cover were edited is
/// still the same audio. A format this doesn't know is all audio.
fn audio_range(path: &Path) -> Option<(u64, u64)> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut head = [0u8; 12];
    f.read_exact(&mut head).ok()?;
    // RIFF and AIFF: the one chunk that holds the samples.
    let chunk = |f: &mut File, big_endian: bool, want: &[u8; 4]| {
        let mut at = 12;
        while at + 8 <= len {
            let mut h = [0u8; 8];
            f.seek(SeekFrom::Start(at)).ok()?;
            f.read_exact(&mut h).ok()?;
            let size = [h[4], h[5], h[6], h[7]];
            let size = if big_endian {
                u32::from_be_bytes(size)
            } else {
                u32::from_le_bytes(size)
            } as u64;
            if &h[..4] == want {
                return Some((at + 8, size.min(len - at - 8)));
            }
            at += 8 + size + (size & 1);
        }
        None
    };
    match (&head[..4], &head[8..]) {
        (b"RIFF" | b"RF64", b"WAVE") => chunk(&mut f, false, b"data"),
        (b"FORM", b"AIFF" | b"AIFC") => chunk(&mut f, true, b"SSND"),
        _ => {
            // MP3, FLAC and the rest: an ID3v2 tag in front, FLAC's
            // metadata blocks (where its cover is), an ID3v1 tag at the end.
            let mut start = 0;
            if &head[..3] == b"ID3" {
                let size = head[6..10]
                    .iter()
                    .fold(0u64, |n, &b| n << 7 | (b & 0x7f) as u64);
                start = 10 + size + if head[5] & 0x10 != 0 { 10 } else { 0 };
            }
            let mut block = [0u8; 4];
            f.seek(SeekFrom::Start(start)).ok()?;
            if f.read_exact(&mut block).is_ok() && &block == b"fLaC" {
                start += 4;
                loop {
                    f.seek(SeekFrom::Start(start)).ok()?;
                    f.read_exact(&mut block).ok()?;
                    start += 4 + u32::from_be_bytes([0, block[1], block[2], block[3]]) as u64;
                    if block[0] & 0x80 != 0 {
                        break;
                    }
                }
            }
            let mut end = len;
            let mut tag = [0u8; 3];
            if len >= 128
                && f.seek(SeekFrom::Start(len - 128)).is_ok()
                && f.read_exact(&mut tag).is_ok()
                && &tag == b"TAG"
            {
                end -= 128;
            }
            (start <= end).then(|| (start, end - start))
        }
    }
}

/// The length of a file's audio, tags aside.
pub(crate) fn audio_len(path: &Path) -> Option<u64> {
    audio_range(path).map(|(_, len)| len)
}

/// Whether two files hold the same audio, tags aside: the same length, and
/// the same bytes at nine places through it.
///
/// ponytail: sampled rather than hashed, so a slow stick isn't read end to
/// end; two different recordings of exactly the same length and the same
/// bytes at all nine places would pass. Hash in full if that ever happens.
pub(crate) fn same_audio(a: &Path, b: &Path) -> bool {
    const BLOCK: u64 = 64 * 1024;
    let (Some((at_a, len)), Some((at_b, len_b))) = (audio_range(a), audio_range(b)) else {
        return false;
    };
    let (Ok(mut fa), Ok(mut fb)) = (File::open(a), File::open(b)) else {
        return false;
    };
    let n = BLOCK.min(len) as usize;
    let (mut ba, mut bb) = (vec![0; n], vec![0; n]);
    len == len_b
        && (0..=8).all(|i| {
            let off = (len - n as u64) * i / 8;
            fa.seek(SeekFrom::Start(at_a + off)).is_ok()
                && fb.seek(SeekFrom::Start(at_b + off)).is_ok()
                && fa.read_exact(&mut ba).is_ok()
                && fb.read_exact(&mut bb).is_ok()
                && ba == bb
        })
}

/// The audio files under a stick's `/Contents`, by the length of their
/// audio, as paths stored on the stick: where to look for a copy before
/// copying a track there.
pub(crate) fn audio_on_stick(root: &Path) -> HashMap<u64, Vec<String>> {
    fn walk(dir: &Path, root: &Path, found: &mut HashMap<u64, Vec<String>>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("._") || name.ends_with(".tuneox-partial") {
                continue;
            }
            if path.is_dir() {
                walk(&path, root, found);
            } else if let (Some(len), Ok(rel)) = (audio_len(&path), path.strip_prefix(root)) {
                let parts: Vec<_> = rel.iter().map(|p| p.to_string_lossy()).collect();
                found
                    .entry(len)
                    .or_default()
                    .push(format!("/{}", parts.join("/")));
            }
        }
    }
    let mut found = HashMap::new();
    walk(&root.join("Contents"), root, &mut found);
    found
}

/// Writes a small file (analysis, artwork) to the stick unless it already
/// holds these bytes: per the last export's record when there is one, else
/// by reading it. Returns the record for the new manifest.
pub(crate) fn write_small(
    root: &Path,
    stored: &str,
    bytes: &[u8],
    before: Option<&Manifest>,
) -> Result<Written> {
    let path = on_stick(root, stored);
    let size = bytes.len() as u64;
    let hash = fnv(bytes);
    let on_stick_size = std::fs::metadata(&path).ok().map(|m| m.len());
    let same = match before.and_then(|m| m.files.get(stored)) {
        Some(w) if w.hash.is_some() => {
            w.hash == Some(hash) && w.size == size && on_stick_size == Some(size)
        }
        _ => on_stick_size == Some(size) && std::fs::read(&path).is_ok_and(|b| b == bytes),
    };
    if !same {
        std::fs::create_dir_all(path.parent().unwrap())?;
        write_atomic(&path, bytes)?;
    }
    Ok(Written {
        size,
        from: None,
        hash: Some(hash),
    })
}

/// 64-bit FNV-1a: stable across builds, unlike std's hasher.
pub(crate) fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    })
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

/// A hash of the tags a stick track carries that TuneOx brings home (not
/// BPM: it follows the beat grid). Blank and missing are the same.
pub(crate) fn tag_hash(t: &pdb::PdbTrack) -> u64 {
    let text = |s: &Option<String>| s.as_deref().map(str::trim).unwrap_or("").to_string();
    let fields = [
        t.title.trim().to_string(),
        text(&t.artist),
        text(&t.album),
        text(&t.genre),
        text(&t.label),
        text(&t.remixer),
        text(&t.comment),
        t.year.to_string(),
        t.track_number.to_string(),
        t.rating.min(5).to_string(),
        t.color.to_string(),
        text(&t.key),
    ];
    fnv(fields.join("\u{1f}").as_bytes())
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
