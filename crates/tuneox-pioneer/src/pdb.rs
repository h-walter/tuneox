//! Reader for Device Library exports (`PIONEER/rekordbox/export.pdb` on a
//! USB stick): tracks, playlists and their entries.
//!
//! The file is a DeviceSQL database, not SQLite, and isn't encrypted. Layout
//! from Deep Symmetry's "Database Exports" analysis
//! (<https://djl-analysis.deepsymmetry.org/rekordbox-export-analysis/exports.html>):
//! a header listing one table per row type, each table a chain of fixed-size
//! pages, each page a heap of rows indexed from the page's end in groups of 16.

use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not a Device Library export: {0}")]
    Format(&'static str),
    #[error("export.pdb is damaged near byte {0}")]
    Corrupt(usize),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PdbTrack {
    pub id: u32,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub label: Option<String>,
    pub remixer: Option<String>,
    pub key: Option<String>,
    pub comment: Option<String>,
    pub bpm: Option<f64>,
    pub duration_secs: u32,
    /// 0–5 stars.
    pub rating: u8,
    /// rekordbox's colour index: 0 none, 1 pink … 8 purple.
    pub color: u8,
    pub sample_rate: u32,
    pub bit_depth: u16,
    pub bitrate: u32,
    pub file_size: u32,
    pub year: u16,
    pub track_number: u32,
    pub play_count: u16,
    pub date_added: Option<String>,
    /// Audio file, relative to the stick's root (`/Contents/…`).
    pub path: String,
    /// `.DAT` analysis file, relative to the stick's root (`/PIONEER/USBANLZ/…`).
    pub analysis_path: Option<String>,
    /// rekordbox's artwork (80 px), relative to the stick's root
    /// (`/PIONEER/Artwork/…`); a 240 px copy sits beside it with `_m` added.
    pub artwork_path: Option<String>,
    /// Row field 0x14: a per-track value of unknown meaning that differs
    /// between exports of the same file. Kept so a stick rewrites faithfully.
    pub unknown_14: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PdbPlaylist {
    pub id: u32,
    /// 0 for the top level.
    pub parent_id: u32,
    pub sort_order: u32,
    pub name: String,
    pub is_folder: bool,
    /// Track IDs in playlist order.
    pub track_ids: Vec<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct DeviceLibrary {
    pub tracks: Vec<PdbTrack>,
    pub playlists: Vec<PdbPlaylist>,
    /// Play histories players recorded on the stick (HISTORY 001, …), in
    /// their order. Read only: TuneOx's export doesn't write them.
    pub histories: Vec<PdbPlaylist>,
}

// Table (= page) types.
const TRACKS: u32 = 0;
const GENRES: u32 = 1;
const ARTISTS: u32 = 2;
const ALBUMS: u32 = 3;
const LABELS: u32 = 4;
const KEYS: u32 = 5;
const PLAYLIST_TREE: u32 = 7;
const PLAYLIST_ENTRIES: u32 = 8;
const HISTORY_PLAYLISTS: u32 = 11;
const HISTORY_ENTRIES: u32 = 12;
const ARTWORK: u32 = 13;

const PAGE_HEADER: usize = 0x28;
const ROW_GROUP: usize = 0x24;

pub fn read(path: impl AsRef<Path>) -> Result<DeviceLibrary> {
    parse(&std::fs::read(path)?)
}

pub fn parse(data: &[u8]) -> Result<DeviceLibrary> {
    let db = Db::new(data)?;

    let names =
        |table: u32, row: fn(&[u8]) -> Option<(u32, String)>| -> Result<HashMap<u32, String>> {
            let mut map = HashMap::new();
            for r in db.rows(table)? {
                let (id, name) = row(r.bytes).ok_or(Error::Corrupt(r.at))?;
                map.insert(id, name);
            }
            Ok(map)
        };
    let genres = names(GENRES, id_name_row)?;
    let labels = names(LABELS, id_name_row)?;
    let keys = names(KEYS, key_row)?;
    let artwork = names(ARTWORK, id_name_row)?;
    let artists = names(ARTISTS, artist_row)?;
    let albums = names(ALBUMS, |r| album_row(r).map(|(id, _, name)| (id, name)))?;
    let lookup =
        |map: &HashMap<u32, String>, id: u32| map.get(&id).filter(|s| !s.is_empty()).cloned();

    let mut tracks = Vec::new();
    for r in db.rows(TRACKS)? {
        let b = r.bytes;
        let parse = || -> Option<PdbTrack> {
            // 21 string offsets, relative to the row, follow the fixed fields.
            let s = |i: usize| le_u16(b, 0x5e + 2 * i).and_then(|o| string(b, o as usize));
            let opt = |i: usize| s(i).filter(|v| !v.is_empty());
            let tempo = le_u32(b, 0x38)?;
            Some(PdbTrack {
                id: le_u32(b, 0x48)?,
                title: s(17)?,
                artist: lookup(&artists, le_u32(b, 0x44)?),
                album: lookup(&albums, le_u32(b, 0x40)?),
                genre: lookup(&genres, le_u32(b, 0x3c)?),
                label: lookup(&labels, le_u32(b, 0x28)?),
                remixer: lookup(&artists, le_u32(b, 0x2c)?),
                key: lookup(&keys, le_u32(b, 0x20)?),
                comment: opt(16),
                bpm: (tempo > 0).then_some(tempo as f64 / 100.0),
                duration_secs: le_u16(b, 0x54)? as u32,
                rating: *b.get(0x59)?,
                color: *b.get(0x58)?,
                sample_rate: le_u32(b, 0x08)?,
                bit_depth: le_u16(b, 0x52)?,
                bitrate: le_u32(b, 0x30)?,
                file_size: le_u32(b, 0x10)?,
                year: le_u16(b, 0x50)?,
                track_number: le_u32(b, 0x34)?,
                play_count: le_u16(b, 0x4e)?,
                date_added: opt(10),
                path: s(20)?,
                analysis_path: opt(14),
                artwork_path: lookup(&artwork, le_u32(b, 0x1c)?),
                unknown_14: le_u32(b, 0x14)?,
            })
        };
        tracks.push(parse().ok_or(Error::Corrupt(r.at))?);
    }

    let mut entries: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
    for r in db.rows(PLAYLIST_ENTRIES)? {
        let b = r.bytes;
        let (index, track, playlist) = (|| Some((le_u32(b, 0)?, le_u32(b, 4)?, le_u32(b, 8)?)))()
            .ok_or(Error::Corrupt(r.at))?;
        entries.entry(playlist).or_default().push((index, track));
    }
    let mut playlists = Vec::new();
    for r in db.rows(PLAYLIST_TREE)? {
        let b = r.bytes;
        let mut p = (|| {
            Some(PdbPlaylist {
                parent_id: le_u32(b, 0)?,
                sort_order: le_u32(b, 8)?,
                id: le_u32(b, 0x0c)?,
                is_folder: le_u32(b, 0x10)? != 0,
                name: string(b, 0x14)?,
                track_ids: Vec::new(),
            })
        })()
        .ok_or(Error::Corrupt(r.at))?;
        if let Some(mut e) = entries.remove(&p.id) {
            e.sort_unstable();
            p.track_ids = e.into_iter().map(|(_, t)| t).collect();
        }
        playlists.push(p);
    }
    playlists.sort_by_key(|p| (p.parent_id, p.sort_order));

    // Play histories the players recorded: names in table 11, entries
    // (track, history, position) in table 12.
    let mut history_entries: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
    for r in db.rows(HISTORY_ENTRIES)? {
        let b = r.bytes;
        let (track, history, index) = (|| Some((le_u32(b, 0)?, le_u32(b, 4)?, le_u32(b, 8)?)))()
            .ok_or(Error::Corrupt(r.at))?;
        history_entries
            .entry(history)
            .or_default()
            .push((index, track));
    }
    let mut histories = Vec::new();
    for r in db.rows(HISTORY_PLAYLISTS)? {
        let (id, name) = id_name_row(r.bytes).ok_or(Error::Corrupt(r.at))?;
        let mut e = history_entries.remove(&id).unwrap_or_default();
        e.sort_unstable();
        histories.push(PdbPlaylist {
            id,
            parent_id: 0,
            sort_order: histories.len() as u32,
            name,
            is_folder: false,
            track_ids: e.into_iter().map(|(_, t)| t).collect(),
        });
    }

    Ok(DeviceLibrary {
        tracks,
        playlists,
        histories,
    })
}

/// Genre, label, artwork and history-name rows: id, then the name.
pub(crate) fn id_name_row(r: &[u8]) -> Option<(u32, String)> {
    Some((le_u32(r, 0)?, string(r, 4)?))
}

pub(crate) fn key_row(r: &[u8]) -> Option<(u32, String)> {
    Some((le_u32(r, 0)?, string(r, 8)?))
}

/// Artist rows keep their name at a near (one-byte) or far (two-byte) offset.
pub(crate) fn artist_row(r: &[u8]) -> Option<(u32, String)> {
    let far = le_u16(r, 0)? == 0x64;
    let ofs = if far {
        le_u16(r, 0x0a)? as usize
    } else {
        *r.get(0x09)? as usize
    };
    Some((le_u32(r, 4)?, string(r, ofs)?))
}

/// (album id, artist id, name).
pub(crate) fn album_row(r: &[u8]) -> Option<(u32, u32, String)> {
    let far = le_u16(r, 0)? == 0x84;
    let ofs = if far {
        le_u16(r, 0x16)? as usize
    } else {
        *r.get(0x15)? as usize
    };
    Some((le_u32(r, 0x0c)?, le_u32(r, 0x08)?, string(r, ofs)?))
}

struct Db<'a> {
    data: &'a [u8],
    page_size: usize,
    /// (type, first page, last page)
    tables: Vec<(u32, u32, u32)>,
}

struct RowRef<'a> {
    at: usize,
    bytes: &'a [u8],
}

impl<'a> Db<'a> {
    fn new(data: &'a [u8]) -> Result<Self> {
        let head = |o| le_u32(data, o).ok_or(Error::Format("too short"));
        if head(0)? != 0 {
            return Err(Error::Format("bad header"));
        }
        let page_size = head(4)? as usize;
        let count = head(8)? as usize;
        if !(512..=65536).contains(&page_size) || count > 64 {
            return Err(Error::Format("bad header"));
        }
        let tables = (0..count)
            .map(|i| {
                let o = 0x1c + 16 * i;
                Ok((head(o)?, head(o + 8)?, head(o + 12)?))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            data,
            page_size,
            tables,
        })
    }

    /// Every present row of a table, in page order.
    fn rows(&self, table: u32) -> Result<Vec<RowRef<'a>>> {
        let mut rows = Vec::new();
        let Some(&(_, first, last)) = self.tables.iter().find(|t| t.0 == table) else {
            return Ok(rows);
        };
        let mut index = first as usize;
        // A chain longer than the file has pages means a loop.
        for _ in 0..=self.data.len() / self.page_size {
            let start = index * self.page_size;
            let page = self
                .data
                .get(start..start + self.page_size)
                .ok_or(Error::Corrupt(start))?;
            let next = le_u32(page, 0x0c).unwrap_or(0) as usize;
            let flags = page[0x1b];
            // Row slots ever used on the page (13 bits); deleted rows are
            // cleared from the presence bits but keep their slot.
            let count = (le_u16(page, 0x18).unwrap_or(0) & 0x1fff) as usize;
            if flags & 0x40 == 0 && le_u32(page, 8) == Some(table) {
                for group in 0..count.div_ceil(16) {
                    let end = self.page_size - group * ROW_GROUP;
                    let present = le_u16(page, end - 4).unwrap_or(0);
                    for i in 0..16 {
                        if present & (1 << i) == 0 {
                            continue;
                        }
                        let ofs =
                            le_u16(page, end - 6 - 2 * i).ok_or(Error::Corrupt(start))? as usize;
                        let at = PAGE_HEADER + ofs;
                        let bytes = page.get(at..).ok_or(Error::Corrupt(start + at))?;
                        rows.push(RowRef {
                            at: start + at,
                            bytes,
                        });
                    }
                }
            }
            if index == last as usize {
                return Ok(rows);
            }
            index = next;
        }
        Err(Error::Corrupt(first as usize * self.page_size))
    }
}

/// A DeviceSQL string at `at` within `row`.
fn string(row: &[u8], at: usize) -> Option<String> {
    let kind = *row.get(at)?;
    if kind & 1 == 1 {
        // Short ASCII: the length (including this byte) is in the high 7 bits.
        let len = (kind >> 1) as usize;
        return Some(String::from_utf8_lossy(row.get(at + 1..at + len.max(1))?).into_owned());
    }
    let len = le_u16(row, at + 1)? as usize;
    let body = row.get(at + 4..at + len.max(4))?;
    match kind {
        0x40 => Some(String::from_utf8_lossy(body).into_owned()),
        0x90 => {
            let units: Vec<u16> = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            Some(
                String::from_utf16_lossy(&units)
                    .trim_end_matches('\0')
                    .to_string(),
            )
        }
        _ => None,
    }
}

fn le_u16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_device_sql_strings() {
        // Short ASCII: (len << 1) | 1, len counts the header byte.
        assert_eq!(
            string(&[(4 << 1) | 1, b'a', b'b', b'c'], 0).as_deref(),
            Some("abc")
        );
        assert_eq!(string(&[0x03], 0).as_deref(), Some(""));
        // Long ASCII: 0x40, u16 length including the 4-byte header, pad.
        assert_eq!(
            string(&[0x40, 6, 0, 0, b'h', b'i'], 0).as_deref(),
            Some("hi")
        );
        // Long UTF-16LE.
        assert_eq!(
            string(&[0x90, 8, 0, 0, 0x1c, 0x59, 0xc6, 0x30], 0).as_deref(),
            Some("夜テ")
        );
        assert_eq!(string(&[0x22], 0), None);
    }

    /// Builds a minimal export.pdb: a header plus one page per table.
    fn build(tables: &[(u32, Vec<Vec<u8>>)]) -> Vec<u8> {
        const PAGE: usize = 4096;
        let mut file = vec![0u8; PAGE * (tables.len() + 1)];
        file[4..8].copy_from_slice(&(PAGE as u32).to_le_bytes());
        file[8..12].copy_from_slice(&(tables.len() as u32).to_le_bytes());
        for (t, (kind, rows)) in tables.iter().enumerate() {
            let page_index = t + 1;
            let h = 0x1c + 16 * t;
            file[h..h + 4].copy_from_slice(&kind.to_le_bytes());
            file[h + 8..h + 12].copy_from_slice(&(page_index as u32).to_le_bytes());
            file[h + 12..h + 16].copy_from_slice(&(page_index as u32).to_le_bytes());
            let page = &mut file[page_index * PAGE..(page_index + 1) * PAGE];
            page[8..12].copy_from_slice(&kind.to_le_bytes());
            page[0x18] = rows.len() as u8;
            let mut heap = 0usize;
            for (i, row) in rows.iter().enumerate() {
                page[PAGE_HEADER + heap..PAGE_HEADER + heap + row.len()].copy_from_slice(row);
                let (group, slot) = (i / 16, i % 16);
                let end = PAGE - group * ROW_GROUP;
                page[end - 6 - 2 * slot..end - 4 - 2 * slot]
                    .copy_from_slice(&(heap as u16).to_le_bytes());
                let present = u16::from_le_bytes([page[end - 4], page[end - 3]]) | (1 << slot);
                page[end - 4..end - 2].copy_from_slice(&present.to_le_bytes());
                heap += row.len();
            }
        }
        file
    }

    fn short(s: &str) -> Vec<u8> {
        let mut v = vec![(((s.len() + 1) << 1) | 1) as u8];
        v.extend(s.as_bytes());
        v
    }

    #[test]
    fn reads_tracks_and_playlists() {
        let mut track = vec![0u8; 0x5e + 42];
        track[0x38..0x3c].copy_from_slice(&12_800u32.to_le_bytes());
        track[0x44..0x48].copy_from_slice(&7u32.to_le_bytes()); // artist
        track[0x48..0x4c].copy_from_slice(&3u32.to_le_bytes()); // id
        track[0x54..0x56].copy_from_slice(&245u16.to_le_bytes());
        track[0x59] = 4;
        let empty = track.len();
        track.push(0x03); // ""
        let strings_at = track.len();
        let title = short("Déjà"); // not ASCII-only, but short strings are bytes
        let path = short("/Contents/a.mp3");
        track.extend(&title);
        track.extend(&path);
        for i in 0..21 {
            let at = match i {
                17 => strings_at,
                20 => strings_at + title.len(),
                _ => empty,
            };
            track[0x5e + 2 * i..0x60 + 2 * i].copy_from_slice(&(at as u16).to_le_bytes());
        }
        let mut artist = vec![0x60, 0, 0, 0, 7, 0, 0, 0, 3, 0x0a];
        artist.extend(short("Abel"));
        let mut folder = Vec::new();
        for v in [0u32, 0, 1, 10, 1] {
            folder.extend(v.to_le_bytes());
        }
        folder.extend(short("Gigs"));
        let mut list = Vec::new();
        for v in [10u32, 0, 0, 11, 0] {
            list.extend(v.to_le_bytes());
        }
        list.extend(short("Friday"));
        let entry = |index: u32, track: u32| {
            [index, track, 11]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>()
        };

        let lib = parse(&build(&[
            (TRACKS, vec![track]),
            (ARTISTS, vec![artist]),
            (PLAYLIST_TREE, vec![list, folder]),
            (PLAYLIST_ENTRIES, vec![entry(2, 9), entry(1, 3)]),
        ]))
        .unwrap();

        let t = &lib.tracks[0];
        assert_eq!(
            (t.id, t.title.as_str(), t.artist.as_deref()),
            (3, "Déjà", Some("Abel"))
        );
        assert_eq!((t.bpm, t.duration_secs, t.rating), (Some(128.0), 245, 4));
        assert_eq!(t.path, "/Contents/a.mp3");
        assert_eq!(t.album, None);
        let names: Vec<_> = lib
            .playlists
            .iter()
            .map(|p| (p.name.as_str(), p.is_folder, p.parent_id))
            .collect();
        assert_eq!(names, [("Gigs", true, 0), ("Friday", false, 10)]);
        assert_eq!(lib.playlists[1].track_ids, [3, 9]);
    }

    /// Real exports copied to `.re/fixtures/` (never committed); skipped when absent.
    #[test]
    fn reads_real_exports_if_present() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.re/fixtures");
        let Ok(dirs) = std::fs::read_dir(&root) else {
            return;
        };
        for dir in dirs.flatten() {
            let pdb = dir.path().join("PIONEER/rekordbox/export.pdb");
            if !pdb.exists() {
                continue;
            }
            let lib = read(&pdb).unwrap_or_else(|e| panic!("{}: {e}", pdb.display()));
            assert!(!lib.tracks.is_empty(), "{}", pdb.display());
            let ids: std::collections::HashSet<_> = lib.tracks.iter().map(|t| t.id).collect();
            for p in &lib.playlists {
                assert!(
                    p.track_ids.iter().all(|t| ids.contains(t)),
                    "{}: {}",
                    pdb.display(),
                    p.name
                );
            }
            assert!(lib.tracks.iter().all(|t| t.path.starts_with('/')));
        }
    }
}
