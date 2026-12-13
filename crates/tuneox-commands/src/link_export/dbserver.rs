//! The players' remote database ("dbserver") protocol: browse menus, track
//! metadata, artwork, beat grids, cues and waveforms, answered from the
//! library. Wire format and message types: research/pro-dj-link.md.

use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Mutex;

use tuneox_core::{Track, TrackColor};
use tuneox_library::{Library, SearchQuery};
use tuneox_pioneer::anlz::AnlzFile;

const MAGIC: u32 = 0x8723_49ae;
/// Transaction ID of the setup and teardown messages.
const CONTROL_TX: u32 = 0xffff_fffe;
const ALL: u32 = 0xffff_ffff;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Arg {
    Num(u32),
    Str(String),
    Blob(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Message {
    pub tx: u32,
    pub kind: u16,
    pub args: Vec<Arg>,
}

impl Message {
    pub fn new(tx: u32, kind: u16, args: Vec<Arg>) -> Self {
        Self { tx, kind, args }
    }

    pub fn num(&self, i: usize) -> u32 {
        match self.args.get(i) {
            Some(Arg::Num(n)) => *n,
            _ => 0,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut b = Vec::new();
        num4(&mut b, MAGIC);
        num4(&mut b, self.tx);
        b.push(0x10);
        b.extend(self.kind.to_be_bytes());
        b.extend([0x0f, self.args.len() as u8, 0x14]);
        b.extend(12u32.to_be_bytes());
        let mut tags = [0u8; 12];
        for (tag, arg) in tags.iter_mut().zip(&self.args) {
            *tag = match arg {
                Arg::Num(_) => 0x06,
                Arg::Str(_) => 0x02,
                Arg::Blob(_) => 0x03,
            };
        }
        b.extend(tags);
        for arg in &self.args {
            match arg {
                Arg::Num(n) => num4(&mut b, *n),
                Arg::Str(s) => {
                    let units: Vec<u16> = s.encode_utf16().chain([0]).collect();
                    b.push(0x26);
                    b.extend((units.len() as u32).to_be_bytes());
                    b.extend(units.iter().flat_map(|u| u.to_be_bytes()));
                }
                // An empty blob is left out; the length before it says 0.
                Arg::Blob(v) if v.is_empty() => {}
                Arg::Blob(v) => {
                    b.push(0x14);
                    b.extend((v.len() as u32).to_be_bytes());
                    b.extend(v);
                }
            }
        }
        b
    }

    pub fn read(r: &mut impl Read) -> io::Result<Self> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
        if read_field(r)? != Arg::Num(MAGIC) {
            return Err(bad("bad message magic"));
        }
        let Arg::Num(tx) = read_field(r)? else {
            return Err(bad("bad transaction id"));
        };
        let Arg::Num(kind) = read_field(r)? else {
            return Err(bad("bad message type"));
        };
        let Arg::Num(argc) = read_field(r)? else {
            return Err(bad("bad argument count"));
        };
        let Arg::Blob(tags) = read_field(r)? else {
            return Err(bad("bad argument tags"));
        };
        let mut args = Vec::new();
        for i in 0..argc.min(12) as usize {
            let empty_blob = tags.get(i) == Some(&0x03) && args.last() == Some(&Arg::Num(0));
            args.push(if empty_blob {
                Arg::Blob(Vec::new())
            } else {
                read_field(r)?
            });
        }
        Ok(Self {
            tx,
            kind: kind as u16,
            args,
        })
    }
}

fn num4(b: &mut Vec<u8>, n: u32) {
    b.push(0x11);
    b.extend(n.to_be_bytes());
}

/// One field: a tag byte, then the value.
pub(crate) fn read_field(r: &mut impl Read) -> io::Result<Arg> {
    let mut tag = [0u8; 1];
    r.read_exact(&mut tag)?;
    let mut buf = |n: usize| -> io::Result<Vec<u8>> {
        let mut v = vec![0; n];
        r.read_exact(&mut v)?;
        Ok(v)
    };
    let be = |v: &[u8]| v.iter().fold(0u32, |n, &b| n << 8 | b as u32);
    Ok(match tag[0] {
        0x0f => Arg::Num(buf(1)?[0] as u32),
        0x10 => Arg::Num(be(&buf(2)?)),
        0x11 => Arg::Num(be(&buf(4)?)),
        0x14 => {
            let len = be(&buf(4)?) as usize;
            if len > 1 << 20 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "blob too big"));
            }
            Arg::Blob(buf(len)?)
        }
        0x26 => {
            let chars = be(&buf(4)?) as usize;
            if chars > 1 << 16 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "string too big"));
            }
            let bytes = buf(chars * 2)?;
            let units: Vec<u16> = bytes
                .chunks(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .take_while(|&u| u != 0)
                .collect();
            Arg::Str(String::from_utf16_lossy(&units))
        }
        t => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown field type {t:#04x}"),
            ));
        }
    })
}

/// One row of a menu (`0x4101`).
#[derive(Debug, Clone, Default)]
pub(crate) struct Item {
    pub parent: u32,
    pub main: u32,
    pub label1: String,
    pub label2: String,
    pub kind: u32,
    pub artwork: u32,
    pub position: u32,
}

impl Item {
    fn message(&self, tx: u32) -> Message {
        // Label lengths are in bytes, terminator included.
        let len = |s: &str| (s.encode_utf16().count() as u32 + 1) * 2;
        Message::new(
            tx,
            0x4101,
            vec![
                Arg::Num(self.parent),
                Arg::Num(self.main),
                Arg::Num(len(&self.label1)),
                Arg::Str(self.label1.clone()),
                Arg::Num(len(&self.label2)),
                Arg::Str(self.label2.clone()),
                Arg::Num(self.kind),
                Arg::Num(0),
                Arg::Num(self.artwork),
                Arg::Num(self.position),
                Arg::Num(0),
                Arg::Num(0),
            ],
        )
    }
}

/// Serves one player's connection until it hangs up, says goodbye or the
/// server stops (the stream has a read timeout; `stopped` is checked then).
pub(crate) fn serve(
    mut stream: TcpStream,
    library: &Mutex<Library>,
    device: impl Fn() -> u8,
    stopped: impl Fn() -> bool,
) -> io::Result<()> {
    // Greeting: the number 1, echoed back.
    let hello = loop {
        match read_field(&mut stream) {
            Ok(f) => break f,
            Err(e) if timed_out(&e) && !stopped() => continue,
            Err(e) => return Err(e),
        }
    };
    if hello != Arg::Num(1) {
        return Ok(());
    }
    stream.write_all(&[0x11, 0, 0, 0, 1])?;
    let mut menu = Vec::new();
    loop {
        let request = match Message::read(&mut stream) {
            Ok(m) => m,
            Err(e) if timed_out(&e) && !stopped() => continue,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        };
        if stopped() || request.kind == 0x0100 {
            return Ok(());
        }
        let replies = {
            let lib = library.lock().unwrap_or_else(|e| e.into_inner());
            respond(&lib, device(), &request, &mut menu)
        };
        let mut out = Vec::new();
        for m in replies {
            out.extend(m.encode());
        }
        stream.write_all(&out)?;
    }
}

fn timed_out(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// The replies to one request. Menu requests keep their rows in `menu`
/// for the render request (`0x3000`) that follows.
pub(crate) fn respond(
    lib: &Library,
    device: u8,
    req: &Message,
    menu: &mut Vec<Item>,
) -> Vec<Message> {
    let tx = req.tx;
    let ok =
        |count: u32| Message::new(tx, 0x4000, vec![Arg::Num(req.kind as u32), Arg::Num(count)]);
    let data = |kind: u16, blob: Vec<u8>, extra: Vec<Arg>| {
        let mut args = vec![
            Arg::Num(req.kind as u32),
            Arg::Num(0),
            Arg::Num(blob.len() as u32),
            Arg::Blob(blob),
        ];
        args.extend(extra);
        Message::new(tx, kind, args)
    };
    let error = || Message::new(tx, 0x4003, vec![Arg::Num(req.kind as u32), Arg::Num(0)]);
    match req.kind {
        0x0000 => {
            return vec![Message::new(
                CONTROL_TX,
                0x4000,
                vec![Arg::Num(0), Arg::Num(device as u32)],
            )];
        }
        0x3000 => {
            let offset = req.num(1) as usize;
            let limit = req.num(2) as usize;
            let mut out = vec![Message::new(
                tx,
                0x4001,
                vec![Arg::Num(0x3000), Arg::Num(0)],
            )];
            out.extend(
                menu.iter()
                    .skip(offset)
                    .take(limit)
                    .map(|item| item.message(tx)),
            );
            out.push(Message::new(tx, 0x4201, vec![]));
            return out;
        }
        _ => {}
    }
    if let Some(items) = menu_items(lib, req) {
        return match items {
            Some(items) => {
                let reply = ok(items.len() as u32);
                *menu = items;
                vec![reply]
            }
            None => {
                menu.clear();
                vec![ok(ALL)]
            }
        };
    }
    // Data requests: the track (or artwork) ID is the second argument,
    // except the waveform preview's, which is the third.
    let id = if req.kind == 0x2004 {
        req.num(2)
    } else {
        req.num(1)
    };
    let Some(track) = lib.track(id as i64).ok().flatten() else {
        return vec![error()];
    };
    let reply = match req.kind {
        0x2003 => artwork(&track, req.num(2) == 1).map(|jpeg| data(0x4002, jpeg, vec![])),
        0x2004 => preview(lib, &track).map(|p| data(0x4402, p, vec![])),
        0x2904 => section(lib, &track, b"PWV3", None).map(|(_, body)| data(0x4a02, body, vec![])),
        0x2204 => Some(data(0x4602, beat_grid(lib, &track), vec![])),
        0x2104 => {
            let (blob, hot, memory) = cue_list(lib, &track);
            Some(data(
                0x4702,
                blob,
                vec![
                    Arg::Num(0x24),
                    Arg::Num(hot),
                    Arg::Num(memory),
                    Arg::Num(0),
                    Arg::Blob(Vec::new()),
                ],
            ))
        }
        0x2b04 => {
            let (blob, count) = extended_cues(lib, &track);
            Some(data(0x4e02, blob, vec![Arg::Num(count)]))
        }
        0x2c04 => {
            let tag = fourcc(req.num(2));
            let ext = fourcc(req.num(3));
            let ext = std::str::from_utf8(&ext)
                .unwrap_or("")
                .trim_end_matches('\0');
            section(lib, &track, &tag, Some(ext))
                .map(|(whole, _)| data(0x4f02, whole, vec![Arg::Num(0)]))
        }
        _ => None,
    };
    vec![reply.unwrap_or_else(error)]
}

/// A tag or file extension sent as a number. Captures show the bytes
/// reversed ("PWV4" as 0x34565750); either order is taken: tags start with
/// 'P', extensions end with a NUL.
fn fourcc(n: u32) -> [u8; 4] {
    let be = n.to_be_bytes();
    if be[0] == b'P' || be[3] == 0 {
        be
    } else {
        n.to_le_bytes()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Category {
    Genre,
    Artist,
    Album,
    Key,
    Bpm,
}

fn value(t: &Track, c: Category) -> Option<String> {
    let i = &t.info;
    match c {
        Category::Genre => i.genre.clone(),
        Category::Artist => i.artist.clone(),
        Category::Album => i.album.clone(),
        Category::Key => i.key.map(|k| k.to_string()),
        Category::Bpm => i.bpm.map(|b| (b.round() as i64).to_string()),
    }
    .filter(|v| !v.is_empty())
}

/// Every value of a category, sorted; a value's ID is its index + 1.
fn values(tracks: &[Track], c: Category) -> Vec<String> {
    let set: BTreeSet<String> = tracks.iter().filter_map(|t| value(t, c)).collect();
    set.into_iter().collect()
}

fn id_of(all: &[Track], c: Category, t: &Track) -> u32 {
    value(t, c)
        .and_then(|v| values(all, c).iter().position(|x| *x == v))
        .map_or(0, |i| i as u32 + 1)
}

/// Tracks matching every `(category, id)`; [`ALL`] matches anything.
fn matching<'a>(all: &'a [Track], filters: &[(Category, u32)]) -> Vec<&'a Track> {
    let wanted: Vec<_> = filters
        .iter()
        .filter(|(_, id)| *id != ALL)
        .map(|&(c, id)| {
            let v = (id as usize)
                .checked_sub(1)
                .and_then(|i| values(all, c).get(i).cloned());
            (c, v)
        })
        .collect();
    all.iter()
        .filter(|t| {
            wanted
                .iter()
                .all(|(c, v)| v.is_some() && value(t, *c) == *v)
        })
        .collect()
}

const fn category_kind(c: Category) -> u32 {
    match c {
        Category::Genre => 0x06,
        Category::Artist => 0x07,
        Category::Album => 0x02,
        Category::Key => 0x0f,
        Category::Bpm => 0x0d,
    }
}

/// A list of category values, with "ALL" first when `all` is set.
fn category_items(tracks: &[&Track], c: Category, with_all: bool) -> Vec<Item> {
    let owned: Vec<Track> = tracks.iter().map(|t| (*t).clone()).collect();
    let mut items = Vec::new();
    if with_all {
        items.push(Item {
            main: ALL,
            label1: "ALL".into(),
            kind: 0xa0,
            ..Default::default()
        });
    }
    items.extend(
        values(&owned, c)
            .into_iter()
            .enumerate()
            .map(|(i, v)| Item {
                main: if c == Category::Bpm {
                    v.parse::<u32>().unwrap_or(0) * 100
                } else {
                    i as u32 + 1
                },
                label1: v,
                kind: category_kind(c),
                ..Default::default()
            }),
    );
    items
}

fn track_items(all: &[Track], tracks: &[&Track]) -> Vec<Item> {
    tracks
        .iter()
        .enumerate()
        .map(|(i, t)| Item {
            parent: id_of(all, Category::Artist, t),
            main: t.id as u32,
            label1: t.info.title.clone(),
            label2: t.info.artist.clone().unwrap_or_default(),
            // A title with the artist beside it.
            kind: 0x0704,
            artwork: t.id as u32,
            position: i as u32 + 1,
        })
        .collect()
}

/// `None` when `req` isn't a menu request; `Some(None)` for a track that
/// doesn't exist.
fn menu_items(lib: &Library, req: &Message) -> Option<Option<Vec<Item>>> {
    use Category::*;
    // ponytail: every menu request reads the whole collection; cache it
    // per connection if a big library makes browsing slow.
    let all = || lib.tracks(0, u32::MAX).unwrap_or_default();
    let list = |c: Category, filters: &[(Category, u32)], with_all: bool| {
        let all = all();
        category_items(&matching(&all, filters), c, with_all)
    };
    let tracks = |filters: &[(Category, u32)]| {
        let all = all();
        track_items(&all, &matching(&all, filters))
    };
    let (a, b, c) = (req.num(2), req.num(3), req.num(4));
    Some(Some(match req.kind {
        0x1000 => [
            ("GENRE", 0x80, 0x1001),
            ("ARTIST", 0x81, 0x1002),
            ("ALBUM", 0x82, 0x1003),
            ("TRACK", 0x83, 0x1004),
            ("KEY", 0x8b, 0x1014),
            ("BPM", 0x85, 0x1006),
            ("PLAYLIST", 0x84, 0x1105),
            ("SEARCH", 0x91, 0x1300),
        ]
        .iter()
        .map(|&(name, kind, request)| Item {
            main: request,
            // rekordbox wraps menu names in these so players translate them.
            label1: format!("\u{fffa}{name}\u{fffb}"),
            kind,
            ..Default::default()
        })
        .collect(),
        0x1001 => list(Genre, &[], false),
        0x1002 => list(Artist, &[], false),
        0x1003 => list(Album, &[], false),
        0x1006 => list(Bpm, &[], false),
        0x1014 => list(Key, &[], false),
        0x1004 => {
            let all = all();
            track_items(&all, &all.iter().collect::<Vec<_>>())
        }
        0x1101 => list(Artist, &[(Genre, a)], true),
        0x1201 => list(Album, &[(Genre, a), (Artist, b)], true),
        0x1301 => tracks(&[(Genre, a), (Artist, b), (Album, c)]),
        0x1102 => list(Album, &[(Artist, a)], true),
        0x1202 => tracks(&[(Artist, a), (Album, b)]),
        0x1103 => tracks(&[(Album, a)]),
        // ponytail: a key goes straight to its tracks, no "distance" step.
        0x1114 | 0x1214 => tracks(&[(Key, a)]),
        0x1206 => {
            let all = all();
            let bpm = a as f64 / 100.0;
            let range = bpm * b as f64 / 100.0;
            let near: Vec<_> = all
                .iter()
                .filter(|t| t.info.bpm.is_some_and(|x| (x - bpm).abs() <= range + 0.5))
                .collect();
            track_items(&all, &near)
        }
        0x1105 => {
            let id = req.num(2);
            if req.num(3) == 1 {
                let parent = (id != 0).then_some(id as i64);
                lib.playlists()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|p| p.parent_id == parent)
                    .map(|p| Item {
                        parent: id,
                        main: p.id as u32,
                        label1: p.name,
                        kind: if p.kind == tuneox_core::PlaylistKind::Folder {
                            0x01
                        } else {
                            0x08
                        },
                        ..Default::default()
                    })
                    .collect()
            } else {
                let ids = lib.playlist_tracks(id as i64).unwrap_or_default();
                let all = all();
                let listed: Vec<_> = ids
                    .iter()
                    .filter_map(|id| all.iter().find(|t| t.id == *id))
                    .collect();
                track_items(&all, &listed)
            }
        }
        0x1300 => {
            let text = req.args.iter().find_map(|a| match a {
                Arg::Str(s) => Some(s.clone()),
                _ => None,
            });
            let found = lib
                .search(&SearchQuery {
                    text,
                    limit: 1000,
                    ..Default::default()
                })
                .unwrap_or_default();
            track_items(&all(), &found.iter().collect::<Vec<_>>())
        }
        0x2002 | 0x2102 => {
            let Some(track) = lib.track(req.num(1) as i64).ok().flatten() else {
                return Some(None);
            };
            let all = all();
            if req.kind == 0x2002 {
                metadata(&all, &track)
            } else {
                track_info(&all, &track)
            }
        }
        _ => return None,
    }))
}

/// The path players ask the NFS server for (see `nfs.rs`).
pub(crate) fn virtual_path(track: &Track) -> String {
    let ext = Path::new(&track.info.path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp3")
        .to_ascii_lowercase();
    format!("/TuneOx/{}.{ext}", track.id)
}

fn title_item(all: &[Track], t: &Track) -> Item {
    Item {
        parent: id_of(all, Category::Artist, t),
        main: t.id as u32,
        label1: t.info.title.clone(),
        kind: 0x04,
        artwork: t.id as u32,
        ..Default::default()
    }
}

fn number(kind: u32, n: u32) -> Item {
    Item {
        main: n,
        kind,
        ..Default::default()
    }
}

fn text(kind: u32, main: u32, s: Option<&str>) -> Item {
    Item {
        main,
        label1: s.unwrap_or_default().to_string(),
        kind,
        ..Default::default()
    }
}

fn metadata(all: &[Track], t: &Track) -> Vec<Item> {
    use Category::*;
    let i = &t.info;
    let cat = |c| text(category_kind(c), id_of(all, c, t), value(t, c).as_deref());
    let color = i
        .color
        .and_then(|c| TrackColor::ALL.iter().position(|x| *x == c))
        .map_or(0, |n| n as u32 + 1);
    let mut items = vec![
        title_item(all, t),
        cat(Artist),
        cat(Album),
        number(0x0b, i.duration_secs.unwrap_or(0.0) as u32),
        number(0x0d, (i.bpm.unwrap_or(0.0) * 100.0).round() as u32),
        text(0x23, 0, i.comment.as_deref()),
        cat(Key),
        number(0x0a, i.rating.min(5) as u32),
        text(0x13 + color, color, None),
        cat(Genre),
        text(0x0e, 0, i.label.as_deref()),
        text(0x2e, 0, i.date_added.as_deref()),
    ];
    if let Some(remixer) = &i.remixer {
        items.push(text(0x29, 0, Some(remixer)));
    }
    if let Some(year) = i.year {
        items.push(text(0x11, year as u32, Some(&year.to_string())));
    }
    if let Some(bitrate) = i.bitrate {
        items.push(number(0x10, bitrate));
    }
    items
}

fn track_info(all: &[Track], t: &Track) -> Vec<Item> {
    let i = &t.info;
    vec![
        title_item(all, t),
        text(0x00, 0, Some(&virtual_path(t))),
        number(0x0b, i.duration_secs.unwrap_or(0.0) as u32),
        number(0x0d, (i.bpm.unwrap_or(0.0) * 100.0).round() as u32),
        text(0x23, 0, i.comment.as_deref()),
    ]
}

fn artwork(t: &Track, large: bool) -> Option<Vec<u8>> {
    let (_, data) = tuneox_audio::embedded_artwork(Path::new(&t.info.path))?;
    let image = image::load_from_memory(&data).ok()?;
    crate::artwork::square_jpeg(&image, if large { 240 } else { 80 })
}

/// The track's analysis files, as USB export makes them: rekordbox's if it
/// analysed the track, else built from TuneOx's own analysis.
fn analysis(lib: &Library, t: &Track) -> Vec<(&'static str, AnlzFile)> {
    if let Some(dir) = lib.analysis_dir(t.id).ok().flatten() {
        let files: Vec<_> = ["DAT", "EXT", "2EX"]
            .into_iter()
            .filter_map(|ext| {
                let bytes = std::fs::read(Path::new(&dir).join(format!("ANLZ0000.{ext}"))).ok()?;
                Some((ext, AnlzFile::parse(bytes).ok()?))
            })
            .collect();
        if !files.is_empty() {
            return files;
        }
    }
    use tuneox_core::{WaveformResolution, WaveformStyle};
    let mut waveforms = Vec::new();
    for style in WaveformStyle::ALL {
        for res in WaveformResolution::ALL {
            waveforms.extend(lib.generated_waveform(t.id, style, res).ok().flatten());
        }
    }
    let grid = lib.beat_grid(t.id).ok().flatten();
    tuneox_pioneer::anlz::build(
        &virtual_path(t),
        &tuneox_pioneer::anlz::NewAnalysis {
            grid: grid.as_ref(),
            waveforms: &waveforms,
            cues: &[],
            mp3_samples: None,
        },
    )
    .into_iter()
    .filter_map(|(ext, bytes)| Some((ext, AnlzFile::parse(bytes).ok()?)))
    .collect()
}

/// A section of the track's analysis, whole and body only; `ext` picks the
/// file when given.
fn section(
    lib: &Library,
    t: &Track,
    tag: &[u8; 4],
    ext: Option<&str>,
) -> Option<(Vec<u8>, Vec<u8>)> {
    analysis(lib, t)
        .iter()
        .filter(|(e, _)| ext.is_none_or(|x| x.is_empty() || x.eq_ignore_ascii_case(e)))
        .find_map(|(_, f)| {
            let s = f.section(tag)?;
            Some(([s.header, s.body].concat(), s.body.to_vec()))
        })
}

/// 400 columns of (height, whiteness) from `PWAV`, then `PWV2`'s 100-column
/// preview: 900 bytes.
fn preview(lib: &Library, t: &Track) -> Option<Vec<u8>> {
    let files = analysis(lib, t);
    let get = |tag: &[u8; 4]| {
        files
            .iter()
            .find_map(|(_, f)| Some(f.section(tag)?.body.to_vec()))
    };
    let pwav = get(b"PWAV")?;
    let mut out: Vec<u8> = pwav.iter().flat_map(|b| [b & 0x1f, b >> 5]).collect();
    out.resize(800, 0);
    let mut tiny = get(b"PWV2").unwrap_or_default();
    tiny.resize(100, 0);
    out.extend(tiny);
    Some(out)
}

/// A 20-byte header, then 16 bytes a beat: beat in bar, BPM × 100 and time
/// in ms, little-endian.
pub(crate) fn beat_grid(lib: &Library, t: &Track) -> Vec<u8> {
    let Some(grid) = lib.beat_grid(t.id).ok().flatten() else {
        return Vec::new();
    };
    let mut out = vec![0u8; 0x14];
    for beat in &grid.beats {
        out.extend((beat.bar_position as u16).to_le_bytes());
        out.extend(beat.bpm_centi.to_le_bytes());
        out.extend(((beat.time_us / 1000).max(0) as u32).to_le_bytes());
        out.extend([0; 8]);
    }
    out
}

fn cues(lib: &Library, t: &Track) -> Vec<tuneox_pioneer::anlz::AnlzCue> {
    let mut cues: Vec<_> = lib
        .cues(t.id)
        .unwrap_or_default()
        .iter()
        .filter_map(crate::devices::anlz_cue)
        .collect();
    // Hot cues in pad order, then memory cues and loops in time order.
    cues.sort_by_key(|c| (c.hot_cue == 0, c.hot_cue, c.time_ms));
    cues
}

/// Older players' cue list: 36-byte entries with positions in 1/150 s.
/// Returns the blob and the hot and memory cue counts.
pub(crate) fn cue_list(lib: &Library, t: &Track) -> (Vec<u8>, u32, u32) {
    let half_frames = |ms: u32| (ms as u64 * 150 / 1000) as u32;
    let mut blob = Vec::new();
    let (mut hot, mut memory) = (0, 0);
    for c in cues(lib, t) {
        let mut e = [0u8; 36];
        e[0] = c.loop_end_ms.is_some() as u8;
        e[1] = 1;
        e[2] = c.hot_cue as u8;
        e[12..16].copy_from_slice(&half_frames(c.time_ms).to_le_bytes());
        e[16..20].copy_from_slice(&half_frames(c.loop_end_ms.unwrap_or(0)).to_le_bytes());
        blob.extend(e);
        if c.hot_cue > 0 {
            hot += 1;
        } else {
            memory += 1;
        }
    }
    (blob, hot, memory)
}

/// nxs2 players' cue list: positions in ms, colours and comments.
pub(crate) fn extended_cues(lib: &Library, t: &Track) -> (Vec<u8>, u32) {
    let all = cues(lib, t);
    let mut blob = Vec::new();
    for c in &all {
        let comment: Vec<u8> = c
            .comment
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.encode_utf16()
                    .chain([0])
                    .flat_map(u16::to_le_bytes)
                    .collect()
            })
            .unwrap_or_default();
        let size = (0x52 + comment.len() + 3) & !3;
        let mut e = vec![0u8; size];
        e[0..4].copy_from_slice(&(size as u32).to_le_bytes());
        e[4] = c.hot_cue as u8;
        e[6] = if c.loop_end_ms.is_some() { 2 } else { 1 };
        e[12..16].copy_from_slice(&c.time_ms.to_le_bytes());
        e[16..20].copy_from_slice(&c.loop_end_ms.unwrap_or(0).to_le_bytes());
        let color = c.color.unwrap_or(0);
        if c.hot_cue == 0 {
            e[0x22] = color;
        }
        e[0x48..0x4a].copy_from_slice(&(comment.len() as u16).to_le_bytes());
        e[0x4a..0x4a + comment.len()].copy_from_slice(&comment);
        if c.hot_cue > 0 {
            e[0x4e + comment.len()] = color;
        }
        blob.extend(e);
    }
    (blob, all.len() as u32)
}
