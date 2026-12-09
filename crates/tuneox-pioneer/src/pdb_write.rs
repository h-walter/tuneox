//! Writer for Device Library exports: `export.pdb` and `exportExt.pdb`.
//!
//! Lays the file out the way a fresh rekordbox export does (checked against
//! the WALTER, HUGOTECH and stick-tracks exports; see docs/specs/usb-export.md):
//! page 0 is the file header, table `i` gets its index page at `1 + 2i` and its
//! first data page at `2 + 2i`, and further data pages are appended. Like
//! rekordbox, each table's index page lists its data pages (flag 0x34), except
//! the key, colour and menu tables, whose pages are unindexed (flag 0x24).
//! Players browse by walking the page chain but load a track onto a deck
//! through the index: with empty indexes an XDJ-RX3 shows no title on the deck.

use std::collections::HashMap;

use crate::pdb::{DeviceLibrary, PdbPlaylist, PdbTrack};
use crate::pdb_fixed::*;

const PAGE: usize = 4096;
const HEADER: usize = 0x28;
/// Heap plus row index: everything after the page header.
const BODY: usize = PAGE - HEADER;
const EMPTY_INDEX_ENTRY: u32 = 0x1fff_fff8;
/// The keys table, unindexed in rekordbox's exports.
const KEYS: u32 = 5;

/// `export.pdb` for these tracks and playlists. Track and playlist IDs are
/// written as given; playlist entries refer to track IDs.
pub fn write_export(lib: &DeviceLibrary) -> Vec<u8> {
    let mut genres = Names::default();
    let mut artists = Names::default();
    let mut albums: HashMap<(String, u32), u32> = HashMap::new();
    let mut album_rows = Vec::new();
    let mut labels = Names::default();
    let mut keys = Names::default();
    let mut artwork = Names::default();

    let mut track_rows = Vec::new();
    for t in &lib.tracks {
        let artist = artists.id(t.artist.as_deref());
        let album = match t.album.as_deref().filter(|a| !a.is_empty()) {
            None => 0,
            Some(name) => {
                let next = albums.len() as u32 + 1;
                *albums.entry((name.to_string(), artist)).or_insert_with(|| {
                    album_rows.push(album_row(next, artist, name));
                    next
                })
            }
        };
        let ids = TrackRefs {
            artist,
            album,
            genre: genres.id(t.genre.as_deref()),
            label: labels.id(t.label.as_deref()),
            remixer: artists.id(t.remixer.as_deref()),
            key: keys.id(t.key.as_deref()),
            artwork: artwork.id(t.artwork_path.as_deref()),
        };
        track_rows.push(track_row(t, &ids));
    }

    let (tree, entries) = playlist_rows(&lib.playlists);

    let fixed = |rows: &[&[u8]]| rows.iter().map(|r| r.to_vec()).collect::<Vec<_>>();
    let tables = vec![
        Table::shifted(0, track_rows),
        Table::new(1, genres.rows(id_name)),
        Table::shifted(2, artists.rows(artist_row)),
        Table::shifted(3, album_rows),
        Table::new(4, labels.rows(id_name)),
        Table::new(5, keys.rows(key_row)),
        Table::fixed(6, fixed(COLOR_ROWS)),
        Table::new(7, tree),
        Table::new(8, entries),
        Table::new(9, vec![]),
        Table::new(10, vec![]),
        Table::new(11, vec![]),
        Table::new(12, vec![]),
        Table::new(13, artwork.rows(id_name)),
        Table::new(14, vec![]),
        Table::new(15, vec![]),
        Table::fixed(16, fixed(MENU_COLUMN_ROWS)),
        Table::fixed(17, fixed(MENU_TABLE17_ROWS)),
        Table::fixed(18, fixed(MENU_TABLE18_ROWS)),
        Table::shifted(19, vec![export_info(lib.tracks.len(), &today())]),
    ];
    build(&tables)
}

/// `exportExt.pdb`: nine tables, empty apart from one fixed row. TuneOx has no
/// My Tag data to write yet.
pub fn write_export_ext() -> Vec<u8> {
    let tables: Vec<Table> = (0..9)
        .map(|t| match t {
            // Unindexed in rekordbox's exportExt.pdb.
            7 => Table {
                indexed: false,
                ..Table::new(7, EXT_TABLE7_ROWS.iter().map(|r| r.to_vec()).collect())
            },
            _ => Table::new(t, vec![]),
        })
        .collect();
    build(&tables)
}

/// Table 19's one row: the track count and export date. rekordbox always
/// writes it; without it an XDJ-RX3 browses the stick but shows no title on
/// the deck and offers no sorting.
pub(crate) fn export_info(tracks: usize, date: &str) -> Vec<u8> {
    let mut r = vec![0x80, 0x02, 0, 0];
    r.extend((tracks as u32).to_le_bytes());
    r.extend(0u32.to_le_bytes());
    r.extend(dstring(date));
    // Constants as in every rekordbox export seen, then a name, left empty.
    r.extend([0x19, 0x1e]);
    r.extend(dstring("1000"));
    r.extend(dstring(""));
    r.resize(r.len().max(40), 0);
    r
}

/// Today's date (UTC) as YYYY-MM-DD.
pub(crate) fn today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400) as i64;
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02}")
}

pub(crate) struct TrackRefs {
    pub artist: u32,
    pub album: u32,
    pub genre: u32,
    pub label: u32,
    pub remixer: u32,
    pub key: u32,
    pub artwork: u32,
}

/// One track row: 0x5e bytes of fixed fields, 21 string offsets, then the
/// strings. Unexplained constants are copied from rekordbox's own rows.
pub(crate) fn track_row(t: &PdbTrack, ids: &TrackRefs) -> Vec<u8> {
    let mut r = vec![0u8; 0x5e + 2 * 21];
    let mut put32 = |at: usize, v: u32| r[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put32(0x04, 0x000c_0700);
    put32(0x08, t.sample_rate);
    put32(0x10, t.file_size);
    // Unknown per-track value (rex calls it a checksum); TuneOx's export
    // writes 0, rewrites keep the stick's.
    put32(0x14, t.unknown_14);
    put32(0x1c, ids.artwork);
    put32(0x20, ids.key);
    put32(0x28, ids.label);
    put32(0x2c, ids.remixer);
    put32(0x30, t.bitrate);
    put32(0x34, t.track_number);
    put32(0x38, t.bpm.map_or(0, |b| (b * 100.0).round() as u32));
    put32(0x3c, ids.genre);
    put32(0x40, ids.album);
    put32(0x44, ids.artist);
    put32(0x48, t.id);
    let mut put16 = |at: usize, v: u16| r[at..at + 2].copy_from_slice(&v.to_le_bytes());
    put16(0x00, 0x24);
    put16(0x18, 0xb17c);
    put16(0x1a, 0x9e22);
    put16(0x4e, t.play_count);
    put16(0x50, t.year);
    put16(0x52, t.bit_depth);
    put16(0x54, t.duration_secs.min(u16::MAX as u32) as u16);
    put16(0x56, 0x29);
    put16(0x5a, file_type(&t.path));
    // rekordbox refuses a file where this is 0.
    put16(0x5c, 3);
    r[0x58] = t.color;
    r[0x59] = t.rating;

    let analysed = if t.analysis_path.is_some() { "2" } else { "1" };
    let date = t.date_added.as_deref().unwrap_or("");
    let file_name = t.path.rsplit('/').next().unwrap_or("");
    let strings: [&str; 21] = [
        "",                                       // 0 ISRC
        "",                                       // 1 lyricist
        analysed,                                 // 2 key analysed
        analysed,                                 // 3 phrase analysed
        "",                                       // 4
        "",                                       // 5 message
        "ON",                                     // 6 KUVO public
        "ON",                                     // 7 autoload hot cues
        "",                                       // 8
        "",                                       // 9
        date,                                     // 10 date added
        "",                                       // 11 release date
        "",                                       // 12 mix name
        "",                                       // 13
        t.analysis_path.as_deref().unwrap_or(""), // 14 analysis path
        date,                                     // 15 analysis date
        t.comment.as_deref().unwrap_or(""),       // 16 comment
        &t.title,                                 // 17 title
        "",                                       // 18
        file_name,                                // 19 file name
        &t.path,                                  // 20 file path
    ];
    for (i, s) in strings.iter().enumerate() {
        let at = r.len() as u16;
        r[0x5e + 2 * i..0x60 + 2 * i].copy_from_slice(&at.to_le_bytes());
        r.extend(dstring(s));
    }
    r
}

pub(crate) fn file_type(path: &str) -> u16 {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "mp3" => 0x01,
        "m4a" | "mp4" | "aac" => 0x04,
        "flac" => 0x05,
        "wav" => 0x0b,
        "aif" | "aiff" => 0x0c,
        _ => 0,
    }
}

/// Rows for the playlist tree (table 7) and playlist entries (table 8).
pub(crate) fn playlist_rows(playlists: &[PdbPlaylist]) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut tree = Vec::new();
    let mut entries = Vec::new();
    for p in playlists {
        let mut row = Vec::new();
        for v in [p.parent_id, 0, p.sort_order, p.id, p.is_folder as u32] {
            row.extend(v.to_le_bytes());
        }
        row.extend(dstring(&p.name));
        tree.push(row);
        for (i, track) in p.track_ids.iter().enumerate() {
            let mut row = Vec::new();
            for v in [i as u32 + 1, *track, p.id] {
                row.extend(v.to_le_bytes());
            }
            entries.push(row);
        }
    }
    (tree, entries)
}

pub(crate) fn key_row(id: u32, name: &str) -> Vec<u8> {
    let mut r = id.to_le_bytes().to_vec();
    r.extend(id.to_le_bytes());
    r.extend(dstring(name));
    r
}

pub(crate) fn id_name(id: u32, name: &str) -> Vec<u8> {
    let mut r = id.to_le_bytes().to_vec();
    r.extend(dstring(name));
    r
}

pub(crate) fn artist_row(id: u32, name: &str) -> Vec<u8> {
    let mut r = vec![0x60, 0x00, 0, 0];
    r.extend(id.to_le_bytes());
    r.extend([0x03, 0x0a]);
    r.extend(dstring(name));
    r
}

pub(crate) fn album_row(id: u32, artist: u32, name: &str) -> Vec<u8> {
    let mut r = vec![0x80, 0x00, 0, 0, 0, 0, 0, 0];
    r.extend(artist.to_le_bytes());
    r.extend(id.to_le_bytes());
    r.extend([0, 0, 0, 0, 0x03, 0x16]);
    r.extend(dstring(name));
    r
}

/// Interns names into 1-based IDs in first-seen order.
#[derive(Default)]
struct Names {
    ids: HashMap<String, u32>,
    order: Vec<String>,
}

impl Names {
    fn id(&mut self, name: Option<&str>) -> u32 {
        let Some(name) = name.filter(|n| !n.is_empty()) else {
            return 0;
        };
        if let Some(&id) = self.ids.get(name) {
            return id;
        }
        self.order.push(name.to_string());
        let id = self.order.len() as u32;
        self.ids.insert(name.to_string(), id);
        id
    }

    fn rows(&self, row: impl Fn(u32, &str) -> Vec<u8>) -> Vec<Vec<u8>> {
        (1..).zip(&self.order).map(|(id, n)| row(id, n)).collect()
    }
}

/// A DeviceSQL string: short ASCII, long ASCII, or UTF-16LE.
pub(crate) fn dstring(s: &str) -> Vec<u8> {
    if s.is_ascii() && s.len() < 127 {
        let mut v = vec![(((s.len() + 1) << 1) | 1) as u8];
        v.extend(s.as_bytes());
        return v;
    }
    let (kind, body): (u8, Vec<u8>) = if s.is_ascii() {
        (0x40, s.as_bytes().to_vec())
    } else {
        (0x90, s.encode_utf16().flat_map(u16::to_le_bytes).collect())
    };
    let mut v = vec![kind];
    v.extend(((body.len() + 4) as u16).to_le_bytes());
    v.push(0);
    v.extend(body);
    v
}

pub(crate) struct Table {
    pub(crate) kind: u32,
    pub(crate) rows: Vec<Vec<u8>>,
    /// Rows carry their slot on the page (×0x20) at byte 2.
    pub(crate) shifted: bool,
    /// Written once with the file, like rekordbox's colour and menu tables:
    /// the page counts its rows in a different header field.
    pub(crate) fixed: bool,
    /// Listed in its index page (data pages flagged 0x34), as rekordbox does
    /// for the tables players look rows up in.
    pub(crate) indexed: bool,
}

impl Table {
    fn new(kind: u32, rows: Vec<Vec<u8>>) -> Self {
        Self {
            kind,
            rows,
            shifted: false,
            fixed: false,
            indexed: kind != KEYS,
        }
    }
    /// The layout a table of this kind has in export.pdb.
    pub(crate) fn for_kind(kind: u32, rows: Vec<Vec<u8>>) -> Self {
        match kind {
            0 | 2 | 3 | 19 => Self::shifted(kind, rows),
            6 | 16 | 17 | 18 => Self::fixed(kind, rows),
            _ => Self::new(kind, rows),
        }
    }
    fn shifted(kind: u32, rows: Vec<Vec<u8>>) -> Self {
        Self {
            shifted: true,
            ..Self::new(kind, rows)
        }
    }
    fn fixed(kind: u32, rows: Vec<Vec<u8>>) -> Self {
        Self {
            fixed: true,
            indexed: false,
            ..Self::new(kind, rows)
        }
    }
}

/// Space the row index takes for `n` rows: 2 bytes per row plus 4 per group of 16.
fn index_size(n: usize) -> usize {
    2 * n + 4 * n.div_ceil(16)
}

/// Splits rows into pages, each row 4-byte aligned in the heap.
pub(crate) fn paginate(rows: &[Vec<u8>]) -> Vec<Vec<&Vec<u8>>> {
    let mut pages: Vec<Vec<&Vec<u8>>> = Vec::new();
    let mut used = 0;
    for row in rows {
        let len = row.len().next_multiple_of(4);
        let fits = pages
            .last()
            .is_some_and(|p| used + len + index_size(p.len() + 1) <= BODY && p.len() < 0x7ff);
        if !fits {
            assert!(len + index_size(1) <= BODY, "row larger than a page");
            pages.push(Vec::new());
            used = 0;
        }
        pages.last_mut().unwrap().push(row);
        used += len;
    }
    pages
}

fn build(tables: &[Table]) -> Vec<u8> {
    let n = tables.len();
    let paged: Vec<_> = tables.iter().map(|t| paginate(&t.rows)).collect();
    // Page numbers: index pages at 1+2i, first data (or empty) page at 2+2i,
    // overflow data pages after those, then one empty page per table with data.
    let mut next = 1 + 2 * n;
    let mut data_pages: Vec<Vec<usize>> = Vec::new();
    for (i, pages) in paged.iter().enumerate() {
        data_pages.push(
            (0..pages.len())
                .map(|k| {
                    if k == 0 {
                        2 + 2 * i
                    } else {
                        (next, next += 1).0
                    }
                })
                .collect(),
        );
    }
    let empty: Vec<usize> = (0..n)
        .map(|i| {
            if paged[i].is_empty() {
                2 + 2 * i
            } else {
                (next, next += 1).0
            }
        })
        .collect();
    let mut file = vec![0u8; next * PAGE];

    put32(&mut file, 4, PAGE as u32);
    put32(&mut file, 8, n as u32);
    put32(&mut file, 0x0c, next as u32);
    put32(&mut file, 0x10, 5);
    put32(&mut file, 0x14, 2);
    for (i, t) in tables.iter().enumerate() {
        let index = 1 + 2 * i;
        let last = data_pages[i].last().copied().unwrap_or(index);
        let h = 0x1c + 16 * i;
        put32(&mut file, h, t.kind);
        put32(&mut file, h + 4, empty[i] as u32);
        put32(&mut file, h + 8, index as u32);
        put32(&mut file, h + 12, last as u32);

        // ponytail: one index page holds 1004 entries (~10k tracks); later
        // pages stay unindexed. Chain index pages if bigger libraries need it.
        let listed = if t.indexed {
            data_pages[i].len().min(MAX_INDEXED)
        } else {
            0
        };
        write_index_page(
            &mut file[index * PAGE..(index + 1) * PAGE],
            index,
            t.kind,
            data_pages[i].first().copied(),
            empty[i],
            &data_pages[i][..listed],
            1,
        );
        for (k, rows) in paged[i].iter().enumerate() {
            let page_no = data_pages[i][k];
            let next_page = data_pages[i].get(k + 1).copied().unwrap_or(empty[i]);
            write_data_page(
                &mut file[page_no * PAGE..(page_no + 1) * PAGE],
                page_no,
                next_page,
                t,
                rows,
                k < listed,
                1,
            );
        }
    }
    file
}

/// Data pages one index page can list.
pub(crate) const MAX_INDEXED: usize = (PAGE - 20 - 0x3c) / 4;

fn put32(p: &mut [u8], at: usize, v: u32) {
    p[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn put16(p: &mut [u8], at: usize, v: u16) {
    p[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

/// A table's index page, listing `listed` (its data pages that players look
/// rows up through). `first_data` starts the table's page chain; with no data
/// pages the chain goes straight to the empty page.
pub(crate) fn write_index_page(
    p: &mut [u8],
    index: usize,
    kind: u32,
    first_data: Option<usize>,
    empty: usize,
    listed: &[usize],
    seq: u32,
) {
    p.fill(0);
    put32(p, 4, index as u32);
    put32(p, 8, kind);
    put32(p, 0x0c, first_data.unwrap_or(empty) as u32);
    put32(p, 0x10, seq);
    p[0x1b] = 0x64;
    put16(p, 0x20, 0x1fff);
    put16(p, 0x22, 0x1fff);
    put16(p, 0x24, 0x03ec);
    put32(p, 0x28, index as u32);
    put32(p, 0x2c, first_data.map_or(0x03ff_ffff, |d| d as u32));
    put32(p, 0x30, 0x03ff_ffff);
    put16(p, 0x3a, 0x1fff);
    for at in (0x3c..PAGE - 20).step_by(4) {
        put32(p, at, EMPTY_INDEX_ENTRY);
    }
    put16(p, 0x26, listed.len() as u16);
    put16(p, 0x38, listed.len() as u16);
    for (k, &page) in listed.iter().enumerate() {
        put32(p, 0x3c + 4 * k, (page as u32) << 3);
    }
}

/// One data page holding `rows` (at least one), flagged 0x34 when its
/// table's index page lists it.
pub(crate) fn write_data_page(
    p: &mut [u8],
    page_no: usize,
    next_page: usize,
    t: &Table,
    rows: &[&Vec<u8>],
    indexed: bool,
    seq: u32,
) {
    p.fill(0);
    put32(p, 4, page_no as u32);
    put32(p, 8, t.kind);
    put32(p, 0x0c, next_page as u32);
    put32(p, 0x10, seq);
    let count = rows.len();
    let packed = (count as u32) | ((count as u32) << 13);
    p[0x18..0x1b].copy_from_slice(&packed.to_le_bytes()[..3]);
    p[0x1b] = if indexed { 0x34 } else { 0x24 };
    let mut heap = 0;
    for (slot, row) in rows.iter().enumerate() {
        let at = HEADER + heap;
        p[at..at + row.len()].copy_from_slice(row);
        if t.shifted {
            put16(p, at + 2, (slot as u16) * 0x20);
        }
        let (group, bit) = (slot / 16, slot % 16);
        let end = PAGE - group * 0x24;
        put16(p, end - 6 - 2 * bit, heap as u16);
        let present = u16::from_le_bytes([p[end - 4], p[end - 3]]) | (1 << bit);
        put16(p, end - 4, present);
        heap += row.len().next_multiple_of(4);
    }
    // The second word of each group: all rows for tables written in one
    // go, otherwise the last row written (rekordbox's own pattern).
    let groups = count.div_ceil(16);
    for g in 0..groups {
        let end = PAGE - g * 0x24;
        let present = u16::from_le_bytes([p[end - 4], p[end - 3]]);
        let marker = if t.fixed {
            present
        } else if g == groups - 1 {
            1 << (15 - present.leading_zeros())
        } else {
            0
        };
        put16(p, end - 2, marker);
    }
    put16(p, 0x1c, (BODY - heap - index_size(count)) as u16);
    put16(p, 0x1e, heap as u16);
    if t.fixed {
        put16(p, 0x20, count as u16);
    } else {
        put16(p, 0x20, 1);
        put16(p, 0x22, count as u16 - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdb::{PdbPlaylist, parse};

    fn track(id: u32, title: &str, artist: &str) -> PdbTrack {
        PdbTrack {
            id,
            title: title.into(),
            artist: Some(artist.into()),
            album: Some("Album".into()),
            genre: Some("Techno".into()),
            key: Some("8A".into()),
            bpm: Some(128.5),
            duration_secs: 301,
            sample_rate: 44_100,
            bit_depth: 16,
            path: format!("/Contents/{artist}/Album/{title}.mp3"),
            analysis_path: Some(format!("/PIONEER/USBANLZ/P000/{id:08X}/ANLZ0000.DAT")),
            date_added: Some("2026-12-08".into()),
            ..Default::default()
        }
    }

    #[test]
    fn strings_use_the_shortest_encoding() {
        assert_eq!(dstring("ab"), [0x07, b'a', b'b']);
        assert_eq!(dstring(""), [0x03]);
        assert_eq!(dstring("夜"), [0x90, 6, 0, 0, 0x1c, 0x59]);
        let long = "x".repeat(200);
        assert_eq!(&dstring(&long)[..4], &[0x40, 204, 0, 0]);
    }

    #[test]
    fn round_trips_through_the_reader() {
        // Enough tracks to need several pages, with non-ASCII names.
        let tracks: Vec<_> = (1..=400)
            .map(|i| {
                track(
                    i,
                    &format!("Track {i} — Café"),
                    &format!("Artist {}", i % 37),
                )
            })
            .collect();
        let lib = DeviceLibrary {
            histories: vec![],
            playlists: vec![
                PdbPlaylist {
                    id: 1,
                    parent_id: 0,
                    sort_order: 0,
                    name: "Folder".into(),
                    is_folder: true,
                    track_ids: vec![],
                },
                PdbPlaylist {
                    id: 2,
                    parent_id: 1,
                    sort_order: 0,
                    name: "夜テクノ".into(),
                    is_folder: false,
                    track_ids: (1..=300).rev().collect(),
                },
            ],
            tracks,
        };
        let back = parse(&write_export(&lib)).unwrap();
        assert_eq!(back.tracks, lib.tracks);
        assert_eq!(back.playlists, lib.playlists);
    }

    #[test]
    fn an_empty_library_is_a_valid_file() {
        let file = write_export(&DeviceLibrary::default());
        let back = parse(&file).unwrap();
        assert!(back.tracks.is_empty() && back.playlists.is_empty());
        // exportExt's tables mean other things, so only its header is checked:
        // nine tables, table 7 holding its one fixed row.
        let ext = write_export_ext();
        assert_eq!(&ext[8..12], &9u32.to_le_bytes());
        let t7_first = u32::from_le_bytes(ext[0x1c + 16 * 7 + 8..][..4].try_into().unwrap());
        let t7_last = u32::from_le_bytes(ext[0x1c + 16 * 7 + 12..][..4].try_into().unwrap());
        assert_ne!(t7_first, t7_last, "table 7 has a data page");
    }

    #[test]
    fn page_counters_add_up() {
        let tracks: Vec<_> = (1..=60).map(|i| track(i, "T", "A")).collect();
        let file = write_export(&DeviceLibrary {
            tracks,
            ..Default::default()
        });
        let u16_at = |o: usize| u16::from_le_bytes([file[o], file[o + 1]]) as usize;
        let mut pages = 0;
        for p in 1..file.len() / PAGE {
            let o = p * PAGE;
            if file[o + 0x1b] & 0xef != 0x24 {
                continue;
            }
            pages += 1;
            let rows = (file[o + 0x18] as usize) | ((file[o + 0x19] as usize & 0x1f) << 8);
            // rekordbox's invariant: free + used + row index = page body.
            assert_eq!(u16_at(o + 0x1c) + u16_at(o + 0x1e) + index_size(rows), BODY);
        }
        assert!(pages > 3);
    }

    #[test]
    fn the_track_index_lists_every_track_page() {
        let tracks: Vec<_> = (1..=60).map(|i| track(i, "T", "A")).collect();
        let file = write_export(&DeviceLibrary {
            tracks,
            ..Default::default()
        });
        let u32_at = |o: usize| u32::from_le_bytes(file[o..o + 4].try_into().unwrap());
        // Table 0 (tracks): index page 1, chain from page 2 to the header's last page.
        let (index, last) = (u32_at(0x1c + 8) as usize, u32_at(0x1c + 12) as usize);
        let mut chain = vec![u32_at(index * PAGE + 0x0c) as usize];
        while *chain.last().unwrap() != last {
            chain.push(u32_at(chain.last().unwrap() * PAGE + 0x0c) as usize);
        }
        assert!(chain.len() > 1);
        let o = index * PAGE;
        assert_eq!(
            u16::from_le_bytes([file[o + 0x38], file[o + 0x39]]) as usize,
            chain.len()
        );
        for (k, page) in chain.iter().enumerate() {
            assert_eq!(u32_at(o + 0x3c + 4 * k) as usize, page << 3);
            assert_eq!(file[page * PAGE + 0x1b], 0x34);
        }
        assert_eq!(u32_at(o + 0x3c + 4 * chain.len()), EMPTY_INDEX_ENTRY);
    }

    #[test]
    fn writes_the_export_info_row_like_rekordbox() {
        // WALTER's row, from a rekordbox 7.3 export of 148 tracks.
        let walter = "80 02 20 00 94 00 00 00 00 00 00 00 17 32 30 32 35 2d 31 32 2d 31 33 19 1e 0b 31 30 30 30 03 00 00 00 00 00 00 00 00 00";
        let mut ours = export_info(148, "2025-12-13");
        ours[2] = 0x20; // its slot shift; the writer sets ours
        let hex: Vec<_> = ours.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex.join(" "), walter);
        assert_eq!(today().len(), 10);
    }
}
