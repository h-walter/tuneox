//! The read-only file server players load audio through: ONC RPC over UDP
//! with the portmapper (program 100000 v2), mount (100005 v1) and NFS
//! (100003 v2, NULL/GETATTR/LOOKUP/READ only), per RFC 1057 and RFC 1094.
//!
//! Only library tracks are reachable, under virtual paths
//! `/TuneOx/<track id>.<ext>` (see `dbserver::virtual_path`): no real path
//! on this computer can be named, so nothing else can be read.

use std::io::{Read, Seek, SeekFrom};
use std::net::UdpSocket;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use tuneox_library::Library;

pub(crate) const PORTMAP: u32 = 100_000;
pub(crate) const MOUNT: u32 = 100_005;
pub(crate) const NFS: u32 = 100_003;

const NFSERR_NOENT: u32 = 2;
const NFSERR_IO: u32 = 5;
const NFSERR_NOTDIR: u32 = 20;
const NFSERR_STALE: u32 = 70;
/// Largest READ reply (NFSv2's limit).
const MAX_READ: u32 = 8192;

/// What a file handle names.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Node {
    Root,
    Folder,
    Track(i64),
}

fn handle(node: Node) -> [u8; 32] {
    let mut h = [0u8; 32];
    match node {
        Node::Root => h[0] = 1,
        Node::Folder => h[0] = 2,
        Node::Track(id) => {
            h[0] = 3;
            h[8..16].copy_from_slice(&id.to_be_bytes());
        }
    }
    h
}

fn node(h: &[u8]) -> Option<Node> {
    match h.first()? {
        1 => Some(Node::Root),
        2 => Some(Node::Folder),
        3 => Some(Node::Track(i64::from_be_bytes(
            h.get(8..16)?.try_into().ok()?,
        ))),
        _ => None,
    }
}

/// XDR reader.
struct Xdr<'a>(&'a [u8]);

impl Xdr<'_> {
    fn u32(&mut self) -> Option<u32> {
        let (head, rest) = self.0.split_at_checked(4)?;
        self.0 = rest;
        Some(u32::from_be_bytes(head.try_into().ok()?))
    }

    fn opaque(&mut self, len: usize) -> Option<Vec<u8>> {
        let padded = len.div_ceil(4) * 4;
        let (head, rest) = self.0.split_at_checked(padded)?;
        self.0 = rest;
        Some(head[..len].to_vec())
    }

    fn bytes(&mut self) -> Option<Vec<u8>> {
        let len = self.u32()? as usize;
        self.opaque(len)
    }
}

fn put(out: &mut Vec<u8>, n: u32) {
    out.extend(n.to_be_bytes());
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    put(out, b.len() as u32);
    out.extend(b);
    out.resize(out.len().div_ceil(4) * 4, 0);
}

/// A name sent by a player: Pioneer gear sends UTF-16LE, other clients
/// UTF-8; take UTF-16LE when every other byte is 0.
fn name(bytes: &[u8]) -> String {
    let utf16 = bytes.len() >= 2
        && bytes.len().is_multiple_of(2)
        && bytes.iter().skip(1).step_by(2).all(|&b| b == 0);
    if utf16 {
        let units: Vec<u16> = bytes
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes)
            .trim_end_matches('\0')
            .to_string()
    }
}

/// Where requests for each program go, for GETPORT.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ports {
    pub rpc: u16,
}

/// Answers RPC datagrams on `socket` until `stopped` (the socket has a
/// read timeout).
pub(crate) fn serve(
    socket: &UdpSocket,
    library: &Mutex<Library>,
    ports: Ports,
    stopped: impl Fn() -> bool,
) {
    let mut buf = [0u8; 9000];
    while !stopped() {
        let Ok((n, from)) = socket.recv_from(&mut buf) else {
            continue;
        };
        if let Some(reply) = reply(&buf[..n], library, ports) {
            let _ = socket.send_to(&reply, from);
        }
    }
}

/// The reply to one RPC call, or `None` for anything that isn't one.
pub(crate) fn reply(call: &[u8], library: &Mutex<Library>, ports: Ports) -> Option<Vec<u8>> {
    let mut x = Xdr(call);
    let xid = x.u32()?;
    if x.u32()? != 0 || x.u32()? != 2 {
        return None; // not a call, or not RPC version 2
    }
    let (prog, vers, proc_) = (x.u32()?, x.u32()?, x.u32()?);
    // Credentials and verifier: any are accepted (the files are public to
    // the booth network by design; see research/pro-dj-link.md).
    x.u32()?;
    x.bytes()?;
    x.u32()?;
    x.bytes()?;
    let mut out = Vec::new();
    for n in [xid, 1, 0, 0, 0] {
        put(&mut out, n); // reply, accepted, null verifier
    }
    let supported = match prog {
        PORTMAP => 2,
        MOUNT => 1,
        NFS => 2,
        _ => {
            put(&mut out, 1); // PROG_UNAVAIL
            return Some(out);
        }
    };
    if vers != supported {
        for n in [2, supported, supported] {
            put(&mut out, n); // PROG_MISMATCH, low, high
        }
        return Some(out);
    }
    let accepted = out.len();
    put(&mut out, 0); // SUCCESS
    if proc_ == 0 {
        return Some(out); // NULL
    }
    let lib = || library.lock().unwrap_or_else(|e| e.into_inner());
    let ok = match (prog, proc_) {
        // GETPORT: mount and NFS share one socket.
        (PORTMAP, 3) => {
            let (p, _v, proto) = (x.u32()?, x.u32()?, x.u32()?);
            let known = matches!(p, MOUNT | NFS) && proto == 17;
            put(&mut out, if known { ports.rpc as u32 } else { 0 });
            true
        }
        // MNT: any path that names a folder in the tree; else the root.
        (MOUNT, 1) => {
            let path = name(&x.bytes()?);
            let at = match walk(&lib(), Node::Root, &path) {
                Some(Node::Folder) => Node::Folder,
                _ => Node::Root,
            };
            put(&mut out, 0);
            out.extend(handle(at));
            true
        }
        (MOUNT, 3) => true, // UMNT
        (NFS, 1) => {
            let n = node(&x.opaque(32)?);
            match n.and_then(|n| attributes(&lib(), n)) {
                Some(attr) => {
                    put(&mut out, 0);
                    out.extend(attr);
                }
                None => put(&mut out, NFSERR_STALE),
            }
            true
        }
        (NFS, 4) => {
            let dir = node(&x.opaque(32)?);
            let file = name(&x.bytes()?);
            let lib = lib();
            match dir {
                None => put(&mut out, NFSERR_STALE),
                Some(Node::Track(_)) => put(&mut out, NFSERR_NOTDIR),
                Some(dir) => {
                    match walk(&lib, dir, &file).and_then(|n| Some((n, attributes(&lib, n)?))) {
                        Some((n, attr)) => {
                            put(&mut out, 0);
                            out.extend(handle(n));
                            out.extend(attr);
                        }
                        None => put(&mut out, NFSERR_NOENT),
                    }
                }
            }
            true
        }
        (NFS, 6) => {
            let n = node(&x.opaque(32)?);
            let (offset, count) = (x.u32()?, x.u32()?);
            let lib = lib();
            let Some(Node::Track(id)) = n else {
                put(&mut out, NFSERR_STALE);
                return Some(out);
            };
            let (Some(path), Some(attr)) = (file(&lib, id), attributes(&lib, Node::Track(id)))
            else {
                put(&mut out, NFSERR_STALE);
                return Some(out);
            };
            match read_at(&path, offset, count.min(MAX_READ)) {
                Ok(data) => {
                    put(&mut out, 0);
                    out.extend(attr);
                    put_bytes(&mut out, &data);
                }
                Err(_) => put(&mut out, NFSERR_IO),
            }
            true
        }
        _ => false,
    };
    if !ok {
        out.truncate(accepted);
        put(&mut out, 3); // PROC_UNAVAIL
    }
    Some(out)
}

fn read_at(path: &PathBuf, offset: u32, count: u32) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(offset as u64))?;
    let mut data = Vec::with_capacity(count as usize);
    f.take(count as u64).read_to_end(&mut data)?;
    Ok(data)
}

/// The audio file behind a track, if it's in the collection and on disk.
fn file(lib: &Library, id: i64) -> Option<PathBuf> {
    let track = lib.track(id).ok()??;
    let path = PathBuf::from(&track.info.path);
    path.is_file().then_some(path)
}

/// Follows `path` (one name or several separated by `/`) from `at`.
fn walk(lib: &Library, at: Node, path: &str) -> Option<Node> {
    let mut at = at;
    for part in path.split('/').filter(|p| !p.is_empty() && *p != ".") {
        at = match (at, part) {
            (_, "..") => Node::Root,
            (Node::Root, p) if p.eq_ignore_ascii_case("TuneOx") => Node::Folder,
            (Node::Folder, p) => {
                let id: i64 = p.split('.').next()?.parse().ok()?;
                let track = lib.track(id).ok()??;
                let wanted = crate::link_export::dbserver::virtual_path(&track);
                if !wanted.ends_with(&format!("/{p}")) {
                    return None;
                }
                Node::Track(id)
            }
            _ => return None,
        };
    }
    Some(at)
}

/// NFSv2 `fattr`: 17 words.
fn attributes(lib: &Library, n: Node) -> Option<Vec<u8>> {
    let (kind, mode, size, mtime, id) = match n {
        Node::Root => (2, 0o040555, 512, 0, 1),
        Node::Folder => (2, 0o040555, 512, 0, 2),
        Node::Track(id) => {
            let meta = std::fs::metadata(file(lib, id)?).ok()?;
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as u32);
            let size = meta.len().min(u32::MAX as u64) as u32;
            (1, 0o100444, size, mtime, (id as u32).wrapping_add(16))
        }
    };
    let mut a = Vec::with_capacity(68);
    for word in [
        kind,
        mode,
        1, // links
        0,
        0, // uid, gid
        size,
        MAX_READ, // block size
        0,        // rdev
        size.div_ceil(512),
        1, // fsid
        id,
        mtime,
        0,
        mtime,
        0,
        mtime,
        0,
    ] {
        put(&mut a, word);
    }
    Some(a)
}
