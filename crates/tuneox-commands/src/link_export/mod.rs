//! LINK EXPORT: Pioneer players on the same Ethernet network browse and
//! load the library, as they do from rekordbox. Four parts, each on its own
//! threads, all read-only:
//!
//! - `announce`: keep-alives on UDP 50000 as a computer (device 0x11+),
//!   media answers on 50002;
//! - a TCP listener on 12523 telling players where the database server is;
//! - `dbserver`: menus, metadata, artwork, grids, cues and waveforms;
//! - `nfs`: portmapper/mount/NFSv2 over UDP serving the tracks' audio.
//!
//! Protocol notes and sources: research/pro-dj-link.md.

mod announce;
pub(crate) mod dbserver;
mod nfs;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_library::Library;

pub use announce::{Interface, Player};

use crate::{Command, Context, Effect, Error, NoInput, Result};

/// How often blocked threads look at the stop flag.
const POLL: Duration = Duration::from_millis(200);

/// The ports players use. Tests move them all to free ones on loopback.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ports {
    pub announce: u16,
    pub status: u16,
    pub db_query: u16,
    pub portmap: u16,
}

const PRO_DJ_LINK: Ports = Ports {
    announce: 50000,
    status: 50002,
    db_query: 12523,
    portmap: 111,
};

/// What every server thread shares.
pub(crate) struct Shared {
    library: Mutex<Library>,
    device: AtomicU8,
    players: Mutex<BTreeMap<u8, Player>>,
    stop: AtomicBool,
}

impl Shared {
    fn device(&self) -> u8 {
        self.device.load(Ordering::Relaxed)
    }

    fn set_device(&self, n: u8) {
        self.device.store(n, Ordering::Relaxed);
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn seen(&self, p: Player) {
        self.lock_players().insert(p.number, p);
    }

    fn lock_players(&self) -> std::sync::MutexGuard<'_, BTreeMap<u8, Player>> {
        self.players.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Devices heard from in the last few seconds.
    fn players(&self) -> Vec<Player> {
        let mut players = self.lock_players();
        players.retain(|_, p| p.seen.is_some_and(|t| t.elapsed() < announce::GONE_AFTER));
        players.values().cloned().collect()
    }

    /// Tracks and playlists in the collection, for media answers.
    fn counts(&self) -> (u16, u16) {
        let lib = self.library.lock().unwrap_or_else(|e| e.into_inner());
        let s = lib.summary().ok();
        let clamp = |n: u64| n.min(u16::MAX as u64) as u16;
        s.map_or((0, 0), |s| (clamp(s.tracks), clamp(s.playlists)))
    }
}

pub(crate) struct Server {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    interface: Option<Interface>,
    pub(crate) ip: Ipv4Addr,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) db_query_port: u16,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) portmap_port: u16,
    warnings: Vec<String>,
}

impl Server {
    /// Starts serving `library` on `ip`. With `iface`, also announces on
    /// its broadcast address and answers media queries.
    pub(crate) fn start(
        library: Library,
        ip: Ipv4Addr,
        iface: Option<Interface>,
        ports: Ports,
    ) -> Result<Self> {
        let shared = Arc::new(Shared {
            library: Mutex::new(library),
            device: AtomicU8::new(0),
            players: Mutex::new(BTreeMap::new()),
            stop: AtomicBool::new(false),
        });
        let mut warnings = Vec::new();
        let mut threads = Vec::new();
        let mut spawn = |name: &str, f: Box<dyn FnOnce() + Send>| {
            let t = std::thread::Builder::new()
                .name(format!("tuneox-link-{name}"))
                .spawn(f)
                .map_err(Error::Io)?;
            threads.push(t);
            Ok::<_, Error>(())
        };

        // Database server on any free port; 12523 says which.
        let db = TcpListener::bind((ip, 0))?;
        let db_port = db.local_addr()?.port();
        let query = TcpListener::bind((ip, ports.db_query)).map_err(|e| {
            Error::InvalidInput(format!(
                "can't listen on TCP {} (is rekordbox running with LINK EXPORT on?): {e}",
                ports.db_query
            ))
        })?;
        let db_query_port = query.local_addr()?.port();
        let s = shared.clone();
        spawn(
            "query",
            Box::new(move || accept(query, &s, move |mut c, _| answer_port(&mut c, db_port))),
        )?;
        let s = shared.clone();
        spawn(
            "db",
            Box::new(move || {
                accept(db, &s, |c, s| {
                    let s = s.clone();
                    let _ = std::thread::Builder::new()
                        .name("tuneox-link-db-client".into())
                        .spawn(move || {
                            let _ = dbserver::serve(c, &s.library, || s.device(), || s.stopped());
                        });
                })
            }),
        )?;

        // Mount and NFS share one socket; the portmapper points at it.
        let rpc = UdpSocket::bind((ip, 0))?;
        rpc.set_read_timeout(Some(POLL))?;
        let rpc_ports = nfs::Ports {
            rpc: rpc.local_addr()?.port(),
        };
        let s = shared.clone();
        spawn(
            "nfs",
            Box::new(move || nfs::serve(&rpc, &s.library, rpc_ports, || s.stopped())),
        )?;
        let mut portmap_port = 0;
        match UdpSocket::bind((ip, ports.portmap)) {
            Ok(pm) => {
                pm.set_read_timeout(Some(POLL))?;
                portmap_port = pm.local_addr()?.port();
                let s = shared.clone();
                spawn(
                    "portmap",
                    Box::new(move || nfs::serve(&pm, &s.library, rpc_ports, || s.stopped())),
                )?;
            }
            Err(e) => warnings.push(format!(
                "can't listen on UDP {} (portmapper), so players can browse but not load tracks: {e}",
                ports.portmap
            )),
        }

        if let Some(iface) = iface.clone() {
            // Broadcasts only reach a socket bound to the wildcard address.
            match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, ports.announce)) {
                Ok(sock) => {
                    sock.set_broadcast(true)?;
                    sock.set_read_timeout(Some(POLL))?;
                    let s = shared.clone();
                    let port = ports.announce;
                    spawn(
                        "announce",
                        Box::new(move || announce::run(sock, iface, port, &s, || s.stopped())),
                    )?;
                }
                Err(e) => warnings.push(format!(
                    "can't listen on UDP {} (another DJ app open?), so players won't see TuneOx: {e}",
                    ports.announce
                )),
            }
            match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, ports.status)) {
                Ok(sock) => {
                    sock.set_read_timeout(Some(POLL))?;
                    let s = shared.clone();
                    let port = ports.status;
                    spawn(
                        "status",
                        Box::new(move || announce::answer_media(sock, port, &s, || s.stopped())),
                    )?;
                }
                Err(e) => warnings.push(format!("can't listen on UDP {}: {e}", ports.status)),
            }
        }

        Ok(Self {
            shared,
            threads,
            interface: iface,
            ip,
            db_query_port,
            portmap_port,
            warnings,
        })
    }

    #[cfg(test)]
    pub(crate) fn set_device(&self, n: u8) {
        self.shared.set_device(n);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        for t in std::mem::take(&mut self.threads) {
            let _ = t.join();
        }
    }
}

/// Accepts connections until stopped.
fn accept(
    listener: TcpListener,
    shared: &Arc<Shared>,
    handle: impl Fn(std::net::TcpStream, &Arc<Shared>),
) {
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    while !shared.stopped() {
        match listener.accept() {
            Ok((c, _)) => {
                if c.set_nonblocking(false).is_ok() && c.set_read_timeout(Some(POLL)).is_ok() {
                    handle(c, shared);
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Port discovery: a length-prefixed "RemoteDBServer", answered with the
/// database server's port.
fn answer_port(c: &mut std::net::TcpStream, port: u16) {
    let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
    let mut len = [0u8; 4];
    if c.read_exact(&mut len).is_err() {
        return;
    }
    let len = u32::from_be_bytes(len) as usize;
    let mut name = vec![0u8; len.min(64)];
    if c.read_exact(&mut name).is_ok() && name.starts_with(b"RemoteDBServer") {
        let _ = c.write_all(&port.to_be_bytes());
    }
}

static SERVER: Mutex<Option<Server>> = Mutex::new(None);

fn server() -> std::sync::MutexGuard<'static, Option<Server>> {
    SERVER.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkExportStartInput {
    /// Network interface the players are on (e.g. "en0"); default: the
    /// first one that's up, preferring a link-local (169.254.x.x) address,
    /// which players without a DHCP server use.
    #[serde(default)]
    pub interface: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct LinkExportStatusOutput {
    pub running: bool,
    /// The interface and address being served on.
    pub interface: Option<String>,
    pub ip: Option<String>,
    /// TuneOx's device number on the network (0x11 and up, like rekordbox),
    /// once picked (a couple of seconds after starting).
    pub device_number: Option<u8>,
    /// Devices heard from in the last 10 s.
    pub players: Vec<Player>,
    /// Interfaces that can be picked.
    pub interfaces: Vec<Interface>,
    /// What isn't working (a port in use).
    pub warnings: Vec<String>,
}

fn status() -> LinkExportStatusOutput {
    let guard = server();
    let s = guard.as_ref();
    LinkExportStatusOutput {
        running: s.is_some(),
        interface: s.and_then(|s| s.interface.as_ref().map(|i| i.name.clone())),
        ip: s.map(|s| s.ip.to_string()),
        device_number: s.map(|s| s.shared.device()).filter(|n| *n != 0),
        players: s.map(|s| s.shared.players()).unwrap_or_default(),
        interfaces: announce::interfaces(),
        warnings: s.map(|s| s.warnings.clone()).unwrap_or_default(),
    }
}

pub struct LinkExportStart;

impl Command for LinkExportStart {
    const NAME: &'static str = "link_export_start";
    const DESCRIPTION: &'static str = "Starts LINK EXPORT: Pioneer DJ players on the same wired network (PRO DJ LINK) see TuneOx as a computer, browse the collection (playlists, artist, album, genre, key, BPM, search) and load tracks with their cues, grids and waveforms, as from rekordbox. Read-only: players can't change the library, and only library tracks can be fetched. Takes over the ports rekordbox uses, so quit rekordbox first. Returns link_export_status.";
    const EFFECT: Effect = Effect::Read;
    type Input = LinkExportStartInput;
    type Output = LinkExportStatusOutput;

    fn run(ctx: &mut Context, input: LinkExportStartInput) -> Result<LinkExportStatusOutput> {
        let path = ctx
            .library_path
            .clone()
            .ok_or_else(|| Error::InvalidInput("LINK EXPORT needs a library on disk".into()))?;
        let all = announce::interfaces();
        let iface = match &input.interface {
            Some(name) => all
                .iter()
                .find(|i| i.name == *name)
                .cloned()
                .ok_or_else(|| {
                    Error::NotFound(format!(
                        "network interface {name} (or it has no IPv4 address)"
                    ))
                })?,
            None => all
                .iter()
                .find(|i| i.addr.is_link_local())
                .or_else(|| all.first())
                .cloned()
                .ok_or_else(|| Error::NotFound("a network interface that's up".into()))?,
        };
        let mut guard = server();
        // Stops the old server first, freeing its ports.
        drop(guard.take());
        *guard = Some(Server::start(
            Library::open(&path)?,
            iface.addr,
            Some(iface),
            PRO_DJ_LINK,
        )?);
        drop(guard);
        Ok(status())
    }
}

pub struct LinkExportStop;

impl Command for LinkExportStop {
    const NAME: &'static str = "link_export_stop";
    const DESCRIPTION: &'static str = "Stops LINK EXPORT: TuneOx leaves the PRO DJ LINK network and players can no longer browse or load from it.";
    const EFFECT: Effect = Effect::Read;
    type Input = NoInput;
    type Output = LinkExportStatusOutput;

    fn run(_: &mut Context, _: NoInput) -> Result<LinkExportStatusOutput> {
        drop(server().take());
        Ok(status())
    }
}

pub struct LinkExportStatus;

impl Command for LinkExportStatus {
    const NAME: &'static str = "link_export_status";
    const DESCRIPTION: &'static str = "Whether LINK EXPORT is on, the interface and address it serves on, TuneOx's device number, the players and mixers seen on the network, and the interfaces available.";
    const EFFECT: Effect = Effect::Read;
    type Input = NoInput;
    type Output = LinkExportStatusOutput;

    fn run(_: &mut Context, _: NoInput) -> Result<LinkExportStatusOutput> {
        Ok(status())
    }
}
