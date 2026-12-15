//! Edits an existing `export.pdb` in place, such as one rekordbox wrote:
//! only the tables an edit touches are rewritten; every other page, and every
//! existing row of a touched table, stays byte for byte. That keeps what
//! TuneOx doesn't read (play history, artwork, My Tag links, row fields
//! TuneOx doesn't parse) intact.
//!
//! A replaced table reuses its own pages in chain order and takes new pages
//! from the end of the file when it grows; pages it no longer needs are left
//! out of its chain, as rekordbox itself leaves pages behind.

use std::collections::HashMap;

use crate::pdb::{self, DeviceLibrary, PdbTrack, Result};
use crate::pdb_write::{
    MAX_INDEXED, Table, TrackRefs, album_row, artist_row, dstring, export_info, id_name, key_row,
    paginate, playlist_rows, today, track_row, write_data_page, write_index_page,
};

const PAGE: usize = 4096;
const TRACKS: u32 = 0;
const GENRES: u32 = 1;
const ARTISTS: u32 = 2;
const ALBUMS: u32 = 3;
const LABELS: u32 = 4;
const KEYS: u32 = 5;
const PLAYLIST_TREE: u32 = 7;
const PLAYLIST_ENTRIES: u32 = 8;
const EXPORT_INFO: u32 = 19;

/// Applies an edit to `export.pdb` bytes. `edit` gets the stick's library as
/// TuneOx reads it and may change playlists, add tracks (new ids), remove
/// tracks and change their tags, BPM and analysis path; other changes to
/// existing tracks are ignored. Returns the new file.
pub fn edit(data: &[u8], edit: impl FnOnce(&mut DeviceLibrary)) -> Result<Vec<u8>> {
    let before = pdb::parse(data)?;
    let mut lib = before.clone();
    edit(&mut lib);
    let mut file = File::new(data.to_vec())?;

    let known: std::collections::HashSet<u32> = before.tracks.iter().map(|t| t.id).collect();
    let added: Vec<&PdbTrack> = lib
        .tracks
        .iter()
        .filter(|t| !known.contains(&t.id))
        .collect();
    let kept: std::collections::HashSet<u32> = lib.tracks.iter().map(|t| t.id).collect();
    let removed = before.tracks.iter().any(|t| !kept.contains(&t.id));
    if removed {
        // ponytail: play histories keep entries for removed tracks (players
        // skip ids they can't find); drop them too if a player minds.
        let rows = file.rows(TRACKS)?;
        let rows = rows
            .into_iter()
            .filter(|r| le_u32(r, 0x48).is_none_or(|id| kept.contains(&id)))
            .collect();
        file.replace(TRACKS, rows)?;
    }
    let was: HashMap<u32, &PdbTrack> = before.tracks.iter().map(|t| (t.id, t)).collect();
    let changed: Vec<(&PdbTrack, &PdbTrack)> = lib
        .tracks
        .iter()
        .filter_map(|t| Some((*was.get(&t.id)?, t)).filter(|(a, b)| a != b))
        .collect();
    if !added.is_empty() || !changed.is_empty() {
        put_tracks(&mut file, &added, &changed)?;
    }
    if removed || !added.is_empty() {
        // Table 19 holds the track count players rely on.
        if let Some(mut info) = file.rows(EXPORT_INFO)?.into_iter().next() {
            info[4..8].copy_from_slice(&(lib.tracks.len() as u32).to_le_bytes());
            file.replace(EXPORT_INFO, vec![info])?;
        } else {
            file.replace(EXPORT_INFO, vec![export_info(lib.tracks.len(), &today())])?;
        }
    }
    if lib.playlists != before.playlists {
        let (tree, entries) = playlist_rows(&lib.playlists);
        file.replace(PLAYLIST_TREE, tree)?;
        file.replace(PLAYLIST_ENTRIES, entries)?;
    }
    Ok(file.data)
}

/// Appends rows for `tracks` and rewrites those of `changed` (before,
/// after), adding any genre, artist, album, label or key names the stick
/// doesn't have yet. Existing names keep their ids.
fn put_tracks(
    file: &mut File,
    tracks: &[&PdbTrack],
    changed: &[(&PdbTrack, &PdbTrack)],
) -> Result<()> {
    let mut genres = Names::read(file, GENRES, pdb::id_name_row)?;
    let mut labels = Names::read(file, LABELS, pdb::id_name_row)?;
    let mut keys = Names::read(file, KEYS, pdb::key_row)?;
    let mut artists = Names::read(file, ARTISTS, pdb::artist_row)?;
    let mut album_rows = file.rows(ALBUMS)?;
    let mut albums: HashMap<(String, u32), u32> = HashMap::new();
    let mut album_next = 1;
    for r in &album_rows {
        if let Some((id, artist, name)) = pdb::album_row(r) {
            albums.entry((name, artist)).or_insert(id);
            album_next = album_next.max(id + 1);
        }
    }
    let mut album_id = |name: Option<&str>, artist: u32| match name.filter(|a| !a.is_empty()) {
        None => 0,
        Some(name) => *albums.entry((name.to_string(), artist)).or_insert_with(|| {
            album_rows.push(album_row(album_next, artist, name));
            album_next += 1;
            album_next - 1
        }),
    };
    let mut track_rows = file.rows(TRACKS)?;
    for (old, t) in changed {
        let Some(row) = track_rows
            .iter_mut()
            .find(|r| le_u32(r, 0x48) == Some(t.id))
        else {
            continue;
        };
        // A name that didn't change keeps its id.
        let at = |at: usize| le_u32(row, at).unwrap_or(0);
        let artist = if old.artist == t.artist {
            at(0x44)
        } else {
            artists.id(t.artist.as_deref(), artist_row)
        };
        let refs = TrackRefs {
            artist,
            album: if old.album == t.album && old.artist == t.artist {
                at(0x40)
            } else {
                album_id(t.album.as_deref(), artist)
            },
            genre: if old.genre == t.genre {
                at(0x3c)
            } else {
                genres.id(t.genre.as_deref(), id_name)
            },
            label: if old.label == t.label {
                at(0x28)
            } else {
                labels.id(t.label.as_deref(), id_name)
            },
            remixer: if old.remixer == t.remixer {
                at(0x2c)
            } else {
                artists.id(t.remixer.as_deref(), artist_row)
            },
            key: if old.key == t.key {
                at(0x20)
            } else {
                keys.id(t.key.as_deref(), key_row)
            },
            artwork: at(0x1c),
        };
        *row = changed_row(row, old, t, &refs).ok_or(pdb::Error::Format("bad track row"))?;
    }
    for t in tracks {
        let artist = artists.id(t.artist.as_deref(), artist_row);
        let album = album_id(t.album.as_deref(), artist);
        let refs = TrackRefs {
            artist,
            album,
            genre: genres.id(t.genre.as_deref(), id_name),
            label: labels.id(t.label.as_deref(), id_name),
            remixer: artists.id(t.remixer.as_deref(), artist_row),
            key: keys.id(t.key.as_deref(), key_row),
            // ponytail: tracks added by stick edits get no artwork; patch
            // table 13 too if that's wanted.
            artwork: 0,
        };
        track_rows.push(track_row(t, &refs));
    }
    for (kind, names) in [
        (GENRES, genres),
        (LABELS, labels),
        (KEYS, keys),
        (ARTISTS, artists),
    ] {
        if names.grew {
            file.replace(kind, names.rows)?;
        }
    }
    file.replace(ALBUMS, album_rows)?;
    file.replace(TRACKS, track_rows)
}

/// `row` with `t`'s tags in place of `old`'s. Everything TuneOx doesn't
/// model (ISRC, composer, dates, unknown fields) keeps its bytes.
fn changed_row(row: &[u8], old: &PdbTrack, t: &PdbTrack, ids: &TrackRefs) -> Option<Vec<u8>> {
    const STRINGS: usize = 0x5e;
    let mut r = row.get(..STRINGS + 2 * 21)?.to_vec();
    for (at, v) in [
        (0x20, ids.key),
        (0x28, ids.label),
        (0x2c, ids.remixer),
        (0x34, t.track_number),
        (0x38, t.bpm.map_or(0, |b| (b * 100.0).round() as u32)),
        (0x3c, ids.genre),
        (0x40, ids.album),
        (0x44, ids.artist),
    ] {
        r[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    r[0x50..0x52].copy_from_slice(&t.year.to_le_bytes());
    r[0x58] = t.color;
    r[0x59] = t.rating;
    for i in 0..21 {
        let slot = STRINGS + 2 * i;
        let from = u16::from_le_bytes([row[slot], row[slot + 1]]) as usize;
        let kind = *row.get(from)?;
        // A short string's length is in its first byte, a long one's after it.
        let len = if kind & 1 == 1 {
            (kind >> 1) as usize
        } else {
            u16::from_le_bytes([*row.get(from + 1)?, *row.get(from + 2)?]) as usize
        };
        let new = match i {
            2 | 3 if old.analysis_path.is_none() && t.analysis_path.is_some() => Some("2"),
            14 if old.analysis_path != t.analysis_path => {
                Some(t.analysis_path.as_deref().unwrap_or(""))
            }
            16 if old.comment != t.comment => Some(t.comment.as_deref().unwrap_or("")),
            17 if old.title != t.title => Some(t.title.as_str()),
            _ => None,
        };
        let at = u16::try_from(r.len()).ok()?;
        r[slot..slot + 2].copy_from_slice(&at.to_le_bytes());
        match new {
            Some(s) => r.extend(dstring(s)),
            None => r.extend(row.get(from..from + len.max(1))?),
        }
    }
    Some(r)
}

/// A name table's rows, with new names appended under fresh ids.
struct Names {
    rows: Vec<Vec<u8>>,
    ids: HashMap<String, u32>,
    next: u32,
    grew: bool,
}

impl Names {
    fn read(file: &File, kind: u32, parse: fn(&[u8]) -> Option<(u32, String)>) -> Result<Self> {
        let rows = file.rows(kind)?;
        let mut ids = HashMap::new();
        let mut next = 1;
        for r in &rows {
            if let Some((id, name)) = parse(r) {
                ids.entry(name).or_insert(id);
                next = next.max(id + 1);
            }
        }
        Ok(Self {
            rows,
            ids,
            next,
            grew: false,
        })
    }

    fn id(&mut self, name: Option<&str>, row: fn(u32, &str) -> Vec<u8>) -> u32 {
        let Some(name) = name.filter(|n| !n.is_empty()) else {
            return 0;
        };
        if let Some(&id) = self.ids.get(name) {
            return id;
        }
        let id = self.next;
        self.next += 1;
        self.ids.insert(name.to_string(), id);
        self.rows.push(row(id, name));
        self.grew = true;
        id
    }
}

/// An export.pdb as pages.
struct File {
    data: Vec<u8>,
    /// Written pages' sequence number: one past the file's.
    seq: u32,
}

impl File {
    fn new(data: Vec<u8>) -> Result<Self> {
        let u = |at| le_u32(&data, at).ok_or(pdb::Error::Format("too short"));
        if u(4)? as usize != PAGE || !data.len().is_multiple_of(PAGE) {
            return Err(pdb::Error::Format("unexpected page size"));
        }
        let seq = u(0x14)? + 1;
        let mut f = Self { data, seq };
        f.put32(0x14, seq);
        Ok(f)
    }

    fn u32(&self, at: usize) -> u32 {
        le_u32(&self.data, at).unwrap_or(0)
    }

    fn put32(&mut self, at: usize, v: u32) {
        self.data[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// Header slot of a table: (offset of its 16 header bytes).
    fn table(&self, kind: u32) -> Result<usize> {
        (0..self.u32(8) as usize)
            .map(|i| 0x1c + 16 * i)
            .find(|&h| self.u32(h) == kind)
            .ok_or(pdb::Error::Format("table missing"))
    }

    /// A table's data pages in chain order (after its index page).
    fn chain(&self, kind: u32) -> Result<Vec<usize>> {
        let h = self.table(kind)?;
        let (index, last) = (self.u32(h + 8) as usize, self.u32(h + 12) as usize);
        let mut pages = Vec::new();
        let mut at = index;
        while at != last {
            at = self.u32(at * PAGE + 0x0c) as usize;
            if pages.len() > self.data.len() / PAGE || (at + 1) * PAGE > self.data.len() {
                return Err(pdb::Error::Corrupt(index * PAGE));
            }
            pages.push(at);
        }
        Ok(pages)
    }

    /// A table's present rows, each exactly as long as it is on its page.
    fn rows(&self, kind: u32) -> Result<Vec<Vec<u8>>> {
        let mut rows = Vec::new();
        for page in self.chain(kind)? {
            let p = &self.data[page * PAGE..(page + 1) * PAGE];
            if p[0x1b] & 0x40 != 0 || le_u32(p, 8) != Some(kind) {
                continue;
            }
            let slots = (u16::from_le_bytes([p[0x18], p[0x19]]) & 0x1fff) as usize;
            let heap_end = u16::from_le_bytes([p[0x1e], p[0x1f]]) as usize;
            // Every slot's offset, deleted rows included, bounds the row before it.
            let mut offsets = Vec::new();
            for slot in 0..slots {
                let end = PAGE - (slot / 16) * 0x24;
                let at = end - 6 - 2 * (slot % 16);
                let present =
                    u16::from_le_bytes([p[end - 4], p[end - 3]]) & (1 << (slot % 16)) != 0;
                offsets.push((u16::from_le_bytes([p[at], p[at + 1]]) as usize, present));
            }
            let mut bounds: Vec<usize> = offsets.iter().map(|o| o.0).chain([heap_end]).collect();
            bounds.sort_unstable();
            bounds.dedup();
            for (ofs, present) in offsets {
                let end = bounds
                    .iter()
                    .copied()
                    .find(|&b| b > ofs)
                    .unwrap_or(heap_end);
                let (start, end) = (0x28 + ofs, 0x28 + end);
                if present {
                    rows.push(
                        p.get(start..end)
                            .ok_or(pdb::Error::Corrupt(page * PAGE))?
                            .to_vec(),
                    );
                }
            }
        }
        Ok(rows)
    }

    /// Rewrites a table with `rows`, reusing its pages and adding pages at
    /// the end of the file as needed.
    fn replace(&mut self, kind: u32, rows: Vec<Vec<u8>>) -> Result<()> {
        let h = self.table(kind)?;
        let (empty, index) = (self.u32(h + 4) as usize, self.u32(h + 8) as usize);
        let mut pages = self.chain(kind)?;
        let t = Table::for_kind(kind, rows);
        let paged = paginate(&t.rows);
        while pages.len() < paged.len() {
            // The file header's next unused page.
            let page = self.u32(0x0c) as usize;
            self.data.resize((page + 1) * PAGE, 0);
            self.put32(0x0c, page as u32 + 1);
            pages.push(page);
        }
        pages.truncate(paged.len());
        let listed = if t.indexed {
            pages.len().min(MAX_INDEXED)
        } else {
            0
        };
        for (k, page_rows) in paged.iter().enumerate() {
            let next = pages.get(k + 1).copied().unwrap_or(empty);
            write_data_page(
                &mut self.data[pages[k] * PAGE..(pages[k] + 1) * PAGE],
                pages[k],
                next,
                &t,
                page_rows,
                k < listed,
                self.seq,
            );
        }
        write_index_page(
            &mut self.data[index * PAGE..(index + 1) * PAGE],
            index,
            kind,
            pages.first().copied(),
            empty,
            &pages[..listed],
            self.seq,
        );
        self.put32(h + 12, pages.last().copied().unwrap_or(index) as u32);
        Ok(())
    }
}

fn le_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdb::PdbPlaylist;

    fn track(id: u32, title: &str, artist: &str, album: &str) -> PdbTrack {
        PdbTrack {
            id,
            title: title.into(),
            artist: Some(artist.into()),
            album: Some(album.into()),
            genre: Some("House".into()),
            key: Some("8A".into()),
            path: format!("/Contents/{artist}/{album}/{title}.mp3"),
            ..Default::default()
        }
    }

    fn stick() -> Vec<u8> {
        let tracks: Vec<_> = (1..=40)
            .map(|i| {
                track(
                    i,
                    &format!("Track {i}"),
                    &format!("Artist {}", i % 5),
                    "Album",
                )
            })
            .collect();
        crate::pdb_write::write_export(&DeviceLibrary {
            playlists: vec![PdbPlaylist {
                id: 1,
                parent_id: 0,
                sort_order: 0,
                name: "Set".into(),
                is_folder: false,
                track_ids: vec![1, 2, 3],
            }],
            tracks,
            histories: vec![],
        })
    }

    #[test]
    fn a_playlist_edit_leaves_every_other_table_alone() {
        let data = stick();
        let out = edit(&data, |lib| {
            lib.playlists[0].name = "Friday".into();
            lib.playlists[0].track_ids.push(40);
        })
        .unwrap();
        let lib = pdb::parse(&out).unwrap();
        assert_eq!(lib.playlists[0].name, "Friday");
        assert_eq!(lib.playlists[0].track_ids, [1, 2, 3, 40]);
        // Pages of tables other than 7 and 8 are unchanged.
        let (before, after) = (File::new(data.clone()).unwrap(), File::new(out).unwrap());
        for kind in [0, 1, 2, 3, 5, 6, 16, 17, 18, 19] {
            for page in before.chain(kind).unwrap() {
                assert_eq!(
                    data[page * PAGE..(page + 1) * PAGE],
                    after.data[page * PAGE..(page + 1) * PAGE],
                    "table {kind} page {page}"
                );
            }
        }
    }

    #[test]
    fn added_tracks_reuse_names_and_keep_existing_rows() {
        let data = stick();
        let before = File::new(data.clone()).unwrap();
        let old_rows = before.rows(TRACKS).unwrap();
        let out = edit(&data, |lib| {
            for (i, artist) in [(41, "Artist 1"), (42, "Somebody New")] {
                lib.tracks
                    .push(track(i, &format!("New {i}"), artist, "Album"));
                lib.playlists[0].track_ids.push(i);
            }
        })
        .unwrap();
        let after = File::new(out.clone()).unwrap();
        let rows = after.rows(TRACKS).unwrap();
        assert_eq!(rows[..40], old_rows[..], "existing track rows untouched");
        let lib = pdb::parse(&out).unwrap();
        assert_eq!(lib.tracks.len(), 42);
        let new: Vec<_> = lib.tracks[40..]
            .iter()
            .map(|t| t.artist.clone().unwrap())
            .collect();
        assert_eq!(new, ["Artist 1", "Somebody New"]);
        // "Artist 1" kept its id; one artist row was added.
        assert_eq!(after.rows(ARTISTS).unwrap().len(), 6);
        assert_eq!(after.rows(GENRES).unwrap().len(), 1, "House reused");
        let info = &after.rows(EXPORT_INFO).unwrap()[0];
        assert_eq!(u32::from_le_bytes(info[4..8].try_into().unwrap()), 42);
        assert_eq!(lib.playlists[0].track_ids, [1, 2, 3, 41, 42]);
    }

    #[test]
    fn a_changed_tag_keeps_the_rest_of_the_row_and_every_other_row() {
        // Fields TuneOx doesn't model: an ISRC and an unknown number.
        let mut data = File::new(stick()).unwrap();
        let mut rows = data.rows(TRACKS).unwrap();
        let isrc = rows[4].len() as u16;
        rows[4].extend(dstring("GBAYE0601498"));
        rows[4][0x5e..0x60].copy_from_slice(&isrc.to_le_bytes());
        rows[4][0x24..0x28].copy_from_slice(&77u32.to_le_bytes());
        data.replace(TRACKS, rows.clone()).unwrap();
        let out = edit(&data.data, |lib| {
            let t = &mut lib.tracks[4];
            t.title = "Für Elise".into();
            t.genre = Some("Electro".into());
        })
        .unwrap();
        let lib = pdb::parse(&out).unwrap();
        let mut want = pdb::parse(&data.data).unwrap();
        want.tracks[4].title = "Für Elise".into();
        want.tracks[4].genre = Some("Electro".into());
        assert_eq!(lib.tracks, want.tracks);
        let after = File::new(out).unwrap().rows(TRACKS).unwrap();
        for i in (0..40).filter(|&i| i != 4) {
            assert_eq!(after[i], rows[i], "row {i}");
        }
        assert_eq!(le_u32(&after[4], 0x24), Some(77));
        let at = u16::from_le_bytes([after[4][0x5e], after[4][0x5f]]) as usize;
        assert!(after[4][at..].starts_with(&dstring("GBAYE0601498")));
    }

    #[test]
    fn growing_a_table_past_its_pages_appends_new_ones() {
        let data = stick();
        let pages_before = data.len() / PAGE;
        let out = edit(&data, |lib| {
            lib.playlists[0].track_ids = (0..2000).map(|i| i % 40 + 1).collect();
        })
        .unwrap();
        assert!(out.len() / PAGE > pages_before);
        assert_eq!(pdb::parse(&out).unwrap().playlists[0].track_ids.len(), 2000);
    }
}
