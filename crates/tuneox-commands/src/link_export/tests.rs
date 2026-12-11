//! LINK EXPORT on loopback, driven by a small player-side client: port
//! discovery, a dbserver session and file reads through the NFS subset.
//! Nothing is sent to a real network.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream, UdpSocket};
use std::time::Duration;

use tuneox_core::{Beat, BeatGrid, Cue, PlaylistKind, TrackInfo, Waveform, WaveformStyle};
use tuneox_library::Library;

use super::announce;
use super::dbserver::{Arg, Message};
use super::{Ports, Server};

/// The device number a player asks as.
const ME: u32 = 2;
/// Requesting device 2, main menu, rekordbox collection slot (4), rekordbox
/// track type.
const DMST: Arg = Arg::Num(ME << 24 | 1 << 16 | 4 << 8 | 1);

struct Fixture {
    _dir: tempfile::TempDir,
    server: Server,
    track: u32,
    folder: u32,
    playlist: u32,
    audio: Vec<u8>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let audio: Vec<u8> = (0..20_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let file = dir.path().join("Song.wav");
    std::fs::write(&file, &audio).unwrap();
    // rekordbox-style analysis files, made by the USB export's writer.
    let anlz = dir.path().join("anlz");
    std::fs::create_dir_all(&anlz).unwrap();
    let detail = Waveform {
        style: WaveformStyle::Blue,
        columns_per_second: Some(150.0),
        columns: 300,
        data: (0..300).flat_map(|i| [(i % 256) as u8, 255]).collect(),
        band_gains: None,
    };
    for (ext, bytes) in tuneox_pioneer::anlz::build(
        "/x/Song.wav",
        &tuneox_pioneer::anlz::NewAnalysis {
            grid: None,
            waveforms: &[detail],
            cues: &[],
            mp3_samples: None,
        },
    ) {
        std::fs::write(anlz.join(format!("ANLZ0000.{ext}")), bytes).unwrap();
    }

    let path = dir.path().join("library.db");
    let mut lib = Library::open(&path).unwrap();
    let import = lib.import("rekordbox", "db").unwrap();
    let info = TrackInfo {
        path: file.display().to_string(),
        title: "Song".into(),
        artist: Some("Artist".into()),
        album: Some("Album".into()),
        genre: Some("Techno".into()),
        key: tuneox_core::MusicalKey::parse("Am"),
        bpm: Some(128.0),
        duration_secs: Some(200.0),
        ..Default::default()
    };
    let track = import
        .upsert_track("1", &info, Some(anlz.to_str().unwrap()))
        .unwrap()
        .id;
    let other = TrackInfo {
        path: dir.path().join("Other.mp3").display().to_string(),
        title: "Other".into(),
        artist: Some("Someone".into()),
        bpm: Some(140.0),
        ..Default::default()
    };
    import.upsert_track("2", &other, None).unwrap();
    import
        .replace_cues(
            track,
            &[
                (
                    Cue {
                        hot_cue: Some(0),
                        start_us: 1_000_000,
                        end_us: None,
                        color: Some(3),
                        comment: Some("Drop".into()),
                        active_loop: false,
                    },
                    None,
                ),
                (
                    Cue {
                        hot_cue: None,
                        start_us: 2_000_000,
                        end_us: Some(4_000_000),
                        color: None,
                        comment: None,
                        active_loop: false,
                    },
                    None,
                ),
            ],
        )
        .unwrap();
    let beats = (0..4)
        .map(|i| Beat {
            time_us: 100_000 + i * 468_750,
            bar_position: (i % 4) as u8 + 1,
            bpm_centi: 12800,
        })
        .collect();
    import.set_beat_grid(track, &BeatGrid { beats }).unwrap();
    let folder = import
        .upsert_playlist("f", None, "Gigs", PlaylistKind::Folder, 0, None)
        .unwrap()
        .written()
        .unwrap()
        .id;
    let playlist = import
        .upsert_playlist("p", Some(folder), "Friday", PlaylistKind::Playlist, 0, None)
        .unwrap()
        .written()
        .unwrap()
        .id;
    import.replace_playlist_tracks(playlist, &[track]).unwrap();
    import.commit().unwrap();
    drop(lib);

    let server = Server::start(
        Library::open(&path).unwrap(),
        Ipv4Addr::LOCALHOST,
        None,
        Ports {
            announce: 0,
            status: 0,
            db_query: 0,
            portmap: 0,
        },
    )
    .unwrap();
    server.set_device(0x11);
    Fixture {
        _dir: dir,
        server,
        track: track as u32,
        folder: folder as u32,
        playlist: playlist as u32,
        audio,
    }
}

/// A player's dbserver session.
struct Client {
    stream: TcpStream,
    tx: u32,
}

impl Client {
    fn connect(f: &Fixture) -> Self {
        // Port discovery.
        let mut q = TcpStream::connect((Ipv4Addr::LOCALHOST, f.server.db_query_port)).unwrap();
        let mut ask = vec![0, 0, 0, 0x0f];
        ask.extend(b"RemoteDBServer\0");
        q.write_all(&ask).unwrap();
        let mut port = [0u8; 2];
        q.read_exact(&mut port).unwrap();
        let port = u16::from_be_bytes(port);
        assert_ne!(port, 0);

        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(&[0x11, 0, 0, 0, 1]).unwrap();
        let mut echo = [0u8; 5];
        stream.read_exact(&mut echo).unwrap();
        assert_eq!(echo, [0x11, 0, 0, 0, 1]);

        let mut c = Self { stream, tx: 0 };
        let setup = Message::new(0xffff_fffe, 0x0000, vec![Arg::Num(ME)]);
        c.stream.write_all(&setup.encode()).unwrap();
        let reply = c.read();
        assert_eq!(reply.kind, 0x4000);
        assert_eq!(reply.num(1), 0x11, "the server says its device number");
        c
    }

    fn read(&mut self) -> Message {
        Message::read(&mut self.stream).unwrap()
    }

    fn send(&mut self, kind: u16, args: Vec<Arg>) -> Message {
        self.tx += 1;
        self.stream
            .write_all(&Message::new(self.tx, kind, args).encode())
            .unwrap();
        let reply = self.read();
        assert_eq!(reply.tx, self.tx);
        reply
    }

    /// A menu request, then rendering all of it: (type, label1, label2, main)
    /// per row.
    fn menu(&mut self, kind: u16, args: Vec<Arg>) -> Vec<(u32, String, String, u32)> {
        let available = self.send(kind, args);
        assert_eq!(available.kind, 0x4000);
        assert_eq!(available.num(0), kind as u32);
        let count = available.num(1);
        let header = self.send(
            0x3000,
            vec![
                DMST,
                Arg::Num(0),
                Arg::Num(count),
                Arg::Num(0),
                Arg::Num(count),
                Arg::Num(0),
            ],
        );
        assert_eq!(header.kind, 0x4001);
        let mut rows = Vec::new();
        for _ in 0..count {
            let item = self.read();
            assert_eq!(item.kind, 0x4101);
            assert_eq!(item.args.len(), 12);
            let label = |i: usize| match &item.args[i] {
                Arg::Str(s) => s.clone(),
                other => panic!("label is {other:?}"),
            };
            // The byte length before each label counts its terminator.
            assert_eq!(
                item.num(2) as usize,
                (label(3).encode_utf16().count() + 1) * 2
            );
            rows.push((item.num(6), label(3), label(5), item.num(1)));
        }
        assert_eq!(self.read().kind, 0x4201);
        rows
    }
}

fn find(rows: &[(u32, String, String, u32)], kind: u32) -> &(u32, String, String, u32) {
    rows.iter()
        .find(|r| r.0 == kind)
        .unwrap_or_else(|| panic!("no item of type {kind:#x} in {rows:?}"))
}

#[test]
fn messages_encode_as_players_expect() {
    let m = Message::new(
        1,
        0x4101,
        vec![Arg::Num(5), Arg::Str("A".into()), Arg::Blob(vec![9, 8])],
    );
    let expected = [
        &[0x11, 0x87, 0x23, 0x49, 0xae][..],
        &[0x11, 0, 0, 0, 1],
        &[0x10, 0x41, 0x01],
        &[0x0f, 3],
        &[
            0x14, 0, 0, 0, 12, 0x06, 0x02, 0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ],
        &[0x11, 0, 0, 0, 5],
        // UTF-16BE with a terminator; the length counts characters.
        &[0x26, 0, 0, 0, 2, 0, b'A', 0, 0],
        &[0x14, 0, 0, 0, 2, 9, 8],
    ]
    .concat();
    assert_eq!(m.encode(), expected);
    assert_eq!(Message::read(&mut expected.as_slice()).unwrap(), m);
    // An empty blob after a zero length isn't sent at all.
    let empty = Message::new(1, 0x2004, vec![Arg::Num(0), Arg::Blob(vec![])]);
    let bytes = empty.encode();
    assert_eq!(bytes.len(), 5 + 5 + 3 + 2 + 17 + 5);
    assert_eq!(Message::read(&mut bytes.as_slice()).unwrap(), empty);
}

#[test]
fn players_browse_the_library() {
    let f = fixture();
    let mut c = Client::connect(&f);

    let root = c.menu(0x1000, vec![DMST, Arg::Num(0)]);
    assert_eq!(root.len(), 8);
    assert_eq!(find(&root, 0x84).1, "\u{fffa}PLAYLIST\u{fffb}");
    assert_eq!(find(&root, 0x81).1, "\u{fffa}ARTIST\u{fffb}");

    // Playlist tree: root folder, then the folder, then the playlist.
    let top = c.menu(0x1105, vec![DMST, Arg::Num(0), Arg::Num(0), Arg::Num(1)]);
    assert_eq!(top, vec![(0x01, "Gigs".into(), String::new(), f.folder)]);
    let inside = c.menu(
        0x1105,
        vec![DMST, Arg::Num(0), Arg::Num(f.folder), Arg::Num(1)],
    );
    assert_eq!(
        inside,
        vec![(0x08, "Friday".into(), String::new(), f.playlist)]
    );
    let tracks = c.menu(
        0x1105,
        vec![DMST, Arg::Num(0), Arg::Num(f.playlist), Arg::Num(0)],
    );
    assert_eq!(
        tracks,
        vec![(0x0704, "Song".into(), "Artist".into(), f.track)]
    );

    // Category lists and drilling into one.
    let artists = c.menu(0x1002, vec![DMST, Arg::Num(0)]);
    let names: Vec<_> = artists.iter().map(|r| r.1.as_str()).collect();
    assert_eq!(names, ["Artist", "Someone"]);
    let albums = c.menu(0x1102, vec![DMST, Arg::Num(0), Arg::Num(artists[0].3)]);
    assert_eq!(albums[0].0, 0xa0, "ALL first");
    assert_eq!(albums[1].1, "Album");
    let by_artist = c.menu(
        0x1202,
        vec![
            DMST,
            Arg::Num(0),
            Arg::Num(artists[0].3),
            Arg::Num(0xffff_ffff),
        ],
    );
    assert_eq!(by_artist.len(), 1);
    assert_eq!(by_artist[0].3, f.track);
    let bpms = c.menu(0x1006, vec![DMST, Arg::Num(0)]);
    assert_eq!(bpms.iter().map(|r| r.3).collect::<Vec<_>>(), [12800, 14000]);
    let keys = c.menu(0x1014, vec![DMST, Arg::Num(0)]);
    assert_eq!(keys[0].1, "Am");
    let genres = c.menu(0x1001, vec![DMST, Arg::Num(0)]);
    assert_eq!(genres[0].1, "Techno");
    let all = c.menu(0x1004, vec![DMST, Arg::Num(0)]);
    assert_eq!(all.len(), 2);

    let found = c.menu(
        0x1300,
        vec![
            DMST,
            Arg::Num(0),
            Arg::Num(10),
            Arg::Str("Other".into()),
            Arg::Num(0),
        ],
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1, "Other");

    // Paging: render just the second row of the root menu.
    let available = c.send(0x1000, vec![DMST, Arg::Num(0)]);
    assert_eq!(available.num(1), 8);
    c.send(
        0x3000,
        vec![
            DMST,
            Arg::Num(1),
            Arg::Num(1),
            Arg::Num(0),
            Arg::Num(1),
            Arg::Num(0),
        ],
    );
    let second = c.read();
    assert_eq!(second.num(6), 0x81);
    assert_eq!(c.read().kind, 0x4201);
}

#[test]
fn players_get_metadata_cues_grid_and_waveforms() {
    let f = fixture();
    let mut c = Client::connect(&f);
    let id = Arg::Num(f.track);

    let meta = c.menu(0x2002, vec![DMST, id.clone()]);
    assert_eq!(find(&meta, 0x04).1, "Song");
    assert_eq!(find(&meta, 0x04).3, f.track);
    assert_eq!(find(&meta, 0x07).1, "Artist");
    assert_eq!(find(&meta, 0x0d).3, 12800);
    assert_eq!(find(&meta, 0x0b).3, 200);
    assert_eq!(find(&meta, 0x0f).1, "Am");
    let missing = c.send(0x2002, vec![DMST, Arg::Num(999_999)]);
    assert_eq!(missing.num(1), 0xffff_ffff);

    let info = c.menu(0x2102, vec![DMST, id.clone()]);
    assert_eq!(find(&info, 0x00).1, format!("/TuneOx/{}.wav", f.track));

    // Classic cue list: 36-byte entries, positions in 1/150 s.
    let cues = c.send(0x2104, vec![DMST, id.clone()]);
    assert_eq!(cues.kind, 0x4702);
    let Arg::Blob(blob) = &cues.args[3] else {
        panic!()
    };
    assert_eq!(blob.len(), 72);
    assert_eq!((cues.num(4), cues.num(5), cues.num(6)), (0x24, 1, 1));
    let le = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    assert_eq!((blob[2], le(blob, 12)), (1, 150), "hot cue A at 1 s");
    assert_eq!((blob[36], blob[38]), (1, 0), "a memory loop");
    assert_eq!((le(blob, 36 + 12), le(blob, 36 + 16)), (300, 600));

    // Extended cue list: ms, colours and comments.
    let ext = c.send(0x2b04, vec![DMST, id.clone(), Arg::Num(0)]);
    assert_eq!(ext.kind, 0x4e02);
    assert_eq!(ext.num(4), 2);
    let Arg::Blob(blob) = &ext.args[3] else {
        panic!()
    };
    let size = le(blob, 0) as usize;
    assert_eq!((blob[4], blob[6], le(blob, 12)), (1, 1, 1000));
    let clen = u16::from_le_bytes([blob[0x48], blob[0x49]]) as usize;
    let comment: Vec<u16> = blob[0x4a..0x4a + clen - 2]
        .chunks(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    assert_eq!(String::from_utf16(&comment).unwrap(), "Drop");
    assert_eq!(blob[0x4e + clen], 3, "hot cue colour");
    let second = &blob[size..];
    assert_eq!(
        (second[4], second[6], le(second, 12), le(second, 16)),
        (0, 2, 2000, 4000)
    );

    let grid = c.send(0x2204, vec![DMST, id.clone()]);
    assert_eq!(grid.kind, 0x4602);
    let Arg::Blob(blob) = &grid.args[3] else {
        panic!()
    };
    assert_eq!(blob.len(), 0x14 + 4 * 16);
    let beat = &blob[0x14 + 16..];
    assert_eq!(u16::from_le_bytes([beat[0], beat[1]]), 2);
    assert_eq!(u16::from_le_bytes([beat[2], beat[3]]), 12800);
    assert_eq!(le(beat, 4), 568);

    // Waveforms come from the analysis files.
    let preview = c.send(
        0x2004,
        vec![
            DMST,
            Arg::Num(4),
            id.clone(),
            Arg::Num(0),
            Arg::Blob(vec![]),
        ],
    );
    assert_eq!(preview.kind, 0x4402);
    assert_eq!(preview.num(2), 900);
    let detail = c.send(0x2904, vec![DMST, id.clone(), Arg::Num(0)]);
    assert_eq!(detail.kind, 0x4a02);
    assert_eq!(detail.num(2), 300);
    let tag = |s: &[u8; 4]| Arg::Num(u32::from_le_bytes(*s));
    let pwv3 = c.send(0x2c04, vec![DMST, id.clone(), tag(b"PWV3"), tag(b"EXT\0")]);
    assert_eq!(pwv3.kind, 0x4f02);
    let Arg::Blob(section) = &pwv3.args[3] else {
        panic!()
    };
    assert_eq!(&section[..4], b"PWV3");

    let unknown = c.send(0x2204, vec![DMST, Arg::Num(999_999)]);
    assert_eq!(unknown.kind, 0x4003);
    c.stream
        .write_all(&Message::new(0xffff_fffe, 0x0100, vec![]).encode())
        .unwrap();
}

/// An ONC RPC call over UDP; returns the result after the accepted header.
fn rpc(sock: &UdpSocket, port: u16, prog: u32, vers: u32, proc_: u32, args: &[u8]) -> Vec<u8> {
    let mut call = Vec::new();
    for n in [0x1234, 0, 2, prog, vers, proc_, 0, 0, 0, 0] {
        call.extend(u32::to_be_bytes(n));
    }
    call.extend(args);
    sock.send_to(&call, (Ipv4Addr::LOCALHOST, port)).unwrap();
    let mut buf = [0u8; 9000];
    let (n, _) = sock.recv_from(&mut buf).unwrap();
    let reply = &buf[..n];
    assert_eq!(&reply[..4], &0x1234u32.to_be_bytes());
    assert_eq!(
        &reply[4..24],
        &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
    reply[24..].to_vec()
}

fn xdr_string(b: &[u8]) -> Vec<u8> {
    let mut v = (b.len() as u32).to_be_bytes().to_vec();
    v.extend(b);
    v.resize(v.len().div_ceil(4) * 4, 0);
    v
}

fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

#[test]
fn players_read_audio_over_nfs() {
    let f = fixture();
    let sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let pm = f.server.portmap_port;
    let be = |b: &[u8], at: usize| u32::from_be_bytes(b[at..at + 4].try_into().unwrap());

    let r = rpc(
        &sock,
        pm,
        super::nfs::PORTMAP,
        2,
        3,
        &[0, 1, 0x86, 0xa5, 0, 0, 0, 1, 0, 0, 0, 17, 0, 0, 0, 0],
    );
    let port = be(&r, 0) as u16;
    assert_ne!(port, 0);

    let r = rpc(
        &sock,
        port,
        super::nfs::MOUNT,
        1,
        1,
        &xdr_string(&utf16le("/")),
    );
    assert_eq!(be(&r, 0), 0, "mounted");
    let root = r[4..36].to_vec();

    let lookup = |dir: &[u8], name: &[u8]| {
        let mut args = dir.to_vec();
        args.extend(xdr_string(name));
        rpc(&sock, port, super::nfs::NFS, 2, 4, &args)
    };
    let r = lookup(&root, &utf16le("TuneOx"));
    assert_eq!(be(&r, 0), 0);
    let folder = r[4..36].to_vec();
    assert_eq!(be(&r, 36), 2, "a directory");
    // UTF-8 names work too.
    let r = lookup(&folder, format!("{}.wav", f.track).as_bytes());
    assert_eq!(be(&r, 0), 0);
    let file = r[4..36].to_vec();
    assert_eq!(be(&r, 36), 1, "a regular file");
    assert_eq!(be(&r, 36 + 20) as usize, f.audio.len(), "size");

    let mut args = file.clone();
    args.extend([0, 0, 0, 100, 0, 0, 0, 50, 0, 0, 0, 0]);
    let r = rpc(&sock, port, super::nfs::NFS, 2, 6, &args);
    assert_eq!(be(&r, 0), 0);
    let data_len = be(&r, 4 + 68) as usize;
    assert_eq!(&r[4 + 72..4 + 72 + data_len], &f.audio[100..150]);

    let r = rpc(&sock, port, super::nfs::NFS, 2, 1, &file);
    assert_eq!((be(&r, 0), be(&r, 4)), (0, 1), "GETATTR");

    // Nothing outside the library's tracks can be named.
    for name in ["../../etc/passwd", "999999.wav", "1.mp3x"] {
        let r = lookup(&folder, name.as_bytes());
        assert_eq!(be(&r, 0), 2, "{name} isn't found");
    }
    let r = lookup(&root, b"etc");
    assert_eq!(be(&r, 0), 2);
}

#[test]
fn keep_alives_and_media_answers() {
    let p = announce::keep_alive(0x11, [1, 2, 3, 4, 5, 6], Ipv4Addr::new(169, 254, 1, 2), 3);
    assert_eq!(p.len(), 0x36);
    assert_eq!(&p[..10], b"Qspt1WmJOL");
    assert_eq!(
        (p[0x0a], p[0x24], p[0x25], p[0x34]),
        (0x06, 0x11, 0x04, 0x04)
    );
    let seen = announce::parse_keep_alive(&p).unwrap();
    assert_eq!(
        (seen.number, seen.ip.as_str(), seen.kind.as_str()),
        (0x11, "169.254.1.2", "computer")
    );
    assert_eq!(seen.name, "TuneOx");
    assert_eq!(announce::free_number(&[0x11, 0x12, 3]), 0x13);

    let mut q = vec![0u8; 0x30];
    q[..10].copy_from_slice(b"Qspt1WmJOL");
    q[0x0a] = 0x05;
    q[0x24..0x28].copy_from_slice(&[169, 254, 9, 9]);
    q[0x2b] = 0x11;
    q[0x2f] = 4;
    assert_eq!(
        announce::parse_media_query(&q),
        Some((Ipv4Addr::new(169, 254, 9, 9), 0x11, 4))
    );
    let r = announce::media_response(0x11, 4, 1234, 7);
    assert_eq!(r.len(), 0xc0);
    assert_eq!(u16::from_be_bytes([r[0x22], r[0x23]]) as usize, 0xc0 - 0x24);
    assert_eq!(u16::from_be_bytes([r[0xa6], r[0xa7]]), 1234);
    assert_eq!(u16::from_be_bytes([r[0xae], r[0xaf]]), 7);
}

#[test]
fn commands_report_status_without_touching_the_network() {
    let mut ctx = crate::Context::new(Library::open_in_memory().unwrap(), None);
    let status = crate::run_json(&mut ctx, "link_export_status", serde_json::json!({})).unwrap();
    assert_eq!(status["running"], false);
    assert!(status["players"].as_array().unwrap().is_empty());
    // An in-memory library can't be shared: refused before any socket opens.
    let err = crate::run_json(&mut ctx, "link_export_start", serde_json::json!({})).unwrap_err();
    assert!(err.to_string().contains("library on disk"), "{err}");
}
