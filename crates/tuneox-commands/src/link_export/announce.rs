//! Being seen on the PRO DJ LINK network: keep-alives on UDP 50000 (and
//! watching other devices' ones), media queries on 50002. Packet layouts:
//! research/pro-dj-link.md.

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::Serialize;

/// Every PRO DJ LINK packet starts with this.
pub(crate) const MAGIC: &[u8; 10] = b"Qspt1WmJOL";
/// rekordbox's device type in keep-alives (CDJ 1, mixer 3).
const COMPUTER: u8 = 0x04;
/// Computers take numbers from 0x11 up, leaving 1–6 to players and 0x21+
/// to mixers.
const NUMBERS: std::ops::RangeInclusive<u8> = 0x11..=0x1f;
pub(crate) const NAME: &str = "TuneOx";
/// How long a device counts as present after its last keep-alive.
pub(crate) const GONE_AFTER: Duration = Duration::from_secs(10);

/// A device seen on the network.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Player {
    pub number: u8,
    pub name: String,
    pub ip: String,
    /// "player", "mixer", "computer" or "other".
    pub kind: String,
    #[serde(skip)]
    #[schemars(skip)]
    pub seen: Option<Instant>,
}

fn name_field(name: &str) -> [u8; 20] {
    let mut f = [0u8; 20];
    for (d, s) in f.iter_mut().zip(name.bytes().take(19)) {
        *d = s;
    }
    f
}

/// Our keep-alive: 54 bytes.
pub(crate) fn keep_alive(number: u8, mac: [u8; 6], ip: Ipv4Addr, peers: u8) -> Vec<u8> {
    let mut p = MAGIC.to_vec();
    p.extend([0x06, 0x00]);
    p.extend(name_field(NAME));
    p.extend([0x01, 0x02, 0x00, 0x36, number, COMPUTER]);
    p.extend(mac);
    p.extend(ip.octets());
    p.extend([peers, 0, 0, 0, COMPUTER, 0]);
    p
}

/// Someone else's keep-alive.
pub(crate) fn parse_keep_alive(p: &[u8]) -> Option<Player> {
    if p.len() < 0x36 || &p[..10] != MAGIC || p[0x0a] != 0x06 {
        return None;
    }
    let name: String = String::from_utf8_lossy(&p[0x0c..0x20])
        .trim_end_matches('\0')
        .to_string();
    let ip = Ipv4Addr::new(p[0x2c], p[0x2d], p[0x2e], p[0x2f]);
    let kind = match p[0x25] {
        _ if p[0x24] >= 0x21 => "mixer",
        COMPUTER => "computer",
        1 | 2 if p[0x24] <= 6 => "player",
        _ => "other",
    };
    Some(Player {
        number: p[0x24],
        name,
        ip: ip.to_string(),
        kind: kind.into(),
        seen: Some(Instant::now()),
    })
}

/// The lowest computer number nobody else holds.
pub(crate) fn free_number(taken: &[u8]) -> u8 {
    NUMBERS.clone().find(|n| !taken.contains(n)).unwrap_or(0x11)
}

/// A media query (type 0x05, 48 bytes): who asks (IP) and which device's
/// slot.
pub(crate) fn parse_media_query(p: &[u8]) -> Option<(Ipv4Addr, u8, u8)> {
    if p.len() < 0x30 || &p[..10] != MAGIC || p[0x0a] != 0x05 {
        return None;
    }
    Some((
        Ipv4Addr::new(p[0x24], p[0x25], p[0x26], p[0x27]),
        p[0x2b],
        p[0x2f],
    ))
}

/// The answer to a media query about our collection (type 0x06, 0xc0
/// bytes).
pub(crate) fn media_response(number: u8, slot: u8, tracks: u16, playlists: u16) -> Vec<u8> {
    let mut p = vec![0u8; 0xc0];
    p[..10].copy_from_slice(MAGIC);
    p[0x0a] = 0x06;
    p[0x0b..0x1f].copy_from_slice(&name_field(NAME));
    p[0x1f] = 0x01;
    p[0x21] = number;
    p[0x22..0x24].copy_from_slice(&0x9cu16.to_be_bytes());
    p[0x27] = number;
    p[0x2b] = slot;
    let media: Vec<u8> = "TuneOx".encode_utf16().flat_map(u16::to_be_bytes).collect();
    p[0x2c..0x2c + media.len()].copy_from_slice(&media);
    p[0xa6..0xa8].copy_from_slice(&tracks.to_be_bytes());
    p[0xaa] = 0x01; // a rekordbox-style database
    p[0xae..0xb0].copy_from_slice(&playlists.to_be_bytes());
    p
}

/// A network interface with an IPv4 address.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Interface {
    pub name: String,
    pub ip: String,
    #[serde(skip)]
    #[schemars(skip)]
    pub(crate) addr: Ipv4Addr,
    #[serde(skip)]
    #[schemars(skip)]
    pub(crate) netmask: Ipv4Addr,
    #[serde(skip)]
    #[schemars(skip)]
    pub(crate) mac: [u8; 6],
}

impl Interface {
    pub(crate) fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(self.addr.to_bits() | !self.netmask.to_bits())
    }
}

/// IPv4 interfaces that are up, loopback left out.
pub(crate) fn interfaces() -> Vec<Interface> {
    let mut found: Vec<Interface> = Vec::new();
    let mut macs: Vec<(String, [u8; 6])> = Vec::new();
    // SAFETY: getifaddrs fills a list we only read and then free.
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return found;
        }
        let mut at = list;
        while !at.is_null() {
            let ifa = &*at;
            at = ifa.ifa_next;
            if ifa.ifa_addr.is_null()
                || ifa.ifa_flags & libc::IFF_UP as u32 == 0
                || ifa.ifa_flags & libc::IFF_LOOPBACK as u32 != 0
            {
                continue;
            }
            let name = std::ffi::CStr::from_ptr(ifa.ifa_name)
                .to_string_lossy()
                .into_owned();
            let family = (*ifa.ifa_addr).sa_family as i32;
            if family == libc::AF_INET && !ifa.ifa_netmask.is_null() {
                let addr = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let mask = &*(ifa.ifa_netmask as *const libc::sockaddr_in);
                let addr = Ipv4Addr::from(u32::from_be(addr.sin_addr.s_addr));
                found.push(Interface {
                    ip: addr.to_string(),
                    name,
                    addr,
                    netmask: Ipv4Addr::from(u32::from_be(mask.sin_addr.s_addr)),
                    mac: [0; 6],
                });
            } else if let Some(mac) = link_address(ifa.ifa_addr) {
                macs.push((name, mac));
            }
        }
        libc::freeifaddrs(list);
    }
    for i in &mut found {
        if let Some((_, mac)) = macs.iter().find(|(n, _)| *n == i.name) {
            i.mac = *mac;
        }
    }
    found
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
unsafe fn link_address(addr: *const libc::sockaddr) -> Option<[u8; 6]> {
    // SAFETY: the caller passes a valid sockaddr; AF_LINK ones are sockaddr_dl.
    unsafe {
        if (*addr).sa_family as i32 != libc::AF_LINK {
            return None;
        }
        let dl = &*(addr as *const libc::sockaddr_dl);
        if dl.sdl_alen != 6 {
            return None;
        }
        let data = dl.sdl_data.as_ptr() as *const u8;
        let mac = std::slice::from_raw_parts(data.add(dl.sdl_nlen as usize), 6);
        mac.try_into().ok()
    }
}

#[cfg(target_os = "linux")]
unsafe fn link_address(addr: *const libc::sockaddr) -> Option<[u8; 6]> {
    // SAFETY: the caller passes a valid sockaddr; AF_PACKET ones are sockaddr_ll.
    unsafe {
        if (*addr).sa_family as i32 != libc::AF_PACKET {
            return None;
        }
        let ll = &*(addr as *const libc::sockaddr_ll);
        ll.sll_addr[..6].try_into().ok()
    }
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "linux"
)))]
unsafe fn link_address(_: *const libc::sockaddr) -> Option<[u8; 6]> {
    None
}

/// Sends keep-alives every 1.5 s and records everyone else's, after
/// listening 2 s first to pick a free number.
pub(crate) fn run(
    socket: UdpSocket,
    iface: Interface,
    port: u16,
    shared: &super::Shared,
    stopped: impl Fn() -> bool,
) {
    let started = Instant::now();
    let mut last_sent: Option<Instant> = None;
    let mut buf = [0u8; 1500];
    let target = SocketAddrV4::new(iface.broadcast(), port);
    while !stopped() {
        if let Ok((n, _)) = socket.recv_from(&mut buf)
            && let Some(peer) = parse_keep_alive(&buf[..n])
            && peer.ip != iface.ip
        {
            let mine = shared.device();
            if peer.number == mine {
                // Someone has our number: move.
                let taken: Vec<u8> = shared
                    .players()
                    .iter()
                    .map(|p| p.number)
                    .chain([mine])
                    .collect();
                shared.set_device(free_number(&taken));
            }
            shared.seen(peer);
        }
        if started.elapsed() < Duration::from_secs(2) {
            continue;
        }
        if shared.device() == 0 {
            let taken: Vec<u8> = shared.players().iter().map(|p| p.number).collect();
            shared.set_device(free_number(&taken));
        }
        if last_sent.is_none_or(|t| t.elapsed() >= Duration::from_millis(1500)) {
            let peers = shared.players().len().min(254) as u8 + 1;
            let packet = keep_alive(shared.device(), iface.mac, iface.addr, peers);
            let _ = socket.send_to(&packet, target);
            last_sent = Some(Instant::now());
        }
    }
}

/// Answers media queries about our collection on the status port.
pub(crate) fn answer_media(
    socket: UdpSocket,
    port: u16,
    shared: &super::Shared,
    stopped: impl Fn() -> bool,
) {
    let mut buf = [0u8; 1500];
    while !stopped() {
        let Ok((n, _)) = socket.recv_from(&mut buf) else {
            continue;
        };
        let Some((from, device, slot)) = parse_media_query(&buf[..n]) else {
            continue;
        };
        if device != shared.device() || device == 0 {
            continue;
        }
        let (tracks, playlists) = shared.counts();
        let reply = media_response(device, slot, tracks, playlists);
        let _ = socket.send_to(&reply, SocketAddrV4::new(from, port));
    }
}
