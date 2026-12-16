//! The WLAN transport: neighbours on the same Wi-Fi or wired network.
//!
//! - **Discovery:** every few seconds each device sends a small beacon to a
//!   local-only multicast group (it never leaves the local network: TTL 1).
//!   The beacon holds a random number and a port, nothing that identifies
//!   the user.
//! - **Links:** TCP connections carry length-prefixed frames. Only one side
//!   of each pair dials (the one with the lower random number), so there's
//!   one connection per pair.
//! - **Relays:** `static_peers` (or [`LanTransport::connect`]) dials a known
//!   address directly and redials it if it drops. That's how a phone or PC
//!   joins a relay on an extended mesh network (community Wi-Fi mesh,
//!   Yggdrasil, a home server).
//!
//! Everything runs on background threads; the app just calls `poll`.

use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::net::{
    IpAddr, Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket,
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rand::Rng;
use socket2::{Domain, Protocol, Socket, Type};

use crate::NetError;
use crate::frame::MAX_FRAME;
use crate::link::{PeerHandle, Transport, TransportEvent, TransportKind};

pub const MULTICAST_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 84, 76);
pub const DISCOVERY_PORT: u16 = 47_654;
/// TCP port for WLAN links, so a firewall needs just these ports open
/// (47653-47655). Another free port is used if it's taken.
pub const WLAN_PORT: u16 = 47_653;
/// If a beacon has been heard this long without a link to that address,
/// connect anyway, whoever "should" (one direction may be firewalled).
const DIAL_ANYWAY_AFTER: Duration = Duration::from_secs(6);
const BEACON_MAGIC: &[u8; 4] = b"TLAN";
const BEACON_VERSION: u8 = 1;

#[derive(Clone, Debug)]
pub struct LanConfig {
    /// TCP port to listen on (0 = any free port).
    pub listen_port: u16,
    /// Find neighbours automatically with multicast beacons.
    pub discovery: bool,
    pub discovery_port: u16,
    pub beacon_interval: Duration,
    /// Relays or known devices to keep a connection to.
    pub static_peers: Vec<SocketAddr>,
    /// What this transport counts as. The same TCP links are used for the
    /// WLAN and for Wi-Fi Direct groups (see [`crate::wifi_direct`]).
    pub kind: TransportKind,
    /// Tests only: advertise and accept loopback addresses, so two copies on
    /// one machine can find each other over Bluetooth. Off in the apps.
    pub loopback_for_tests: bool,
}

impl Default for LanConfig {
    fn default() -> Self {
        LanConfig {
            listen_port: WLAN_PORT,
            discovery: true,
            discovery_port: DISCOVERY_PORT,
            beacon_interval: Duration::from_secs(3),
            static_peers: Vec::new(),
            kind: TransportKind::Wlan,
            loopback_for_tests: false,
        }
    }
}

struct Shared {
    writers: Mutex<HashMap<PeerHandle, TcpStream>>,
    dialed: Mutex<HashSet<SocketAddr>>,
    dialed_by_peer: Mutex<HashMap<PeerHandle, SocketAddr>>,
    next: AtomicU64,
    tx: Sender<TransportEvent>,
    stop: AtomicBool,
    /// Off the mesh (the person disconnected): no beacons, no links.
    paused: AtomicBool,
    kind: TransportKind,
    /// The far end's address for every open link.
    peer_ips: Mutex<HashMap<PeerHandle, IpAddr>>,
    /// Devices whose beacons we've heard recently (for the status screen).
    heard: Mutex<HashMap<IpAddr, Instant>>,
    port: u16,
    loopback_for_tests: bool,
    diag: Mutex<LanDiag>,
    /// This computer's own addresses (refreshed every few seconds): another
    /// copy of the app on the same machine may always link.
    own_ips: Mutex<(Instant, Vec<IpAddr>)>,
}

impl Shared {
    fn allowed(&self, ip: IpAddr) -> bool {
        if is_local_peer(ip) {
            return true;
        }
        let mut g = self.own_ips.lock().unwrap();
        if g.0.elapsed() > Duration::from_secs(10) {
            *g = (Instant::now(), local_v4().into_iter().map(|(a, _)| IpAddr::V4(a)).collect());
        }
        g.1.contains(&ip)
    }
}

pub struct LanTransport {
    shared: Arc<Shared>,
    rx: Receiver<TransportEvent>,
    port: u16,
}

fn register(shared: &Arc<Shared>, stream: TcpStream, dialed: Option<SocketAddr>) {
    let _ = stream.set_nodelay(true);
    // Notice quickly when a Wi-Fi Direct group or a relay silently goes away.
    let _ = socket2::SockRef::from(&stream).set_tcp_keepalive(
        &socket2::TcpKeepalive::new()
            .with_time(Duration::from_secs(15))
            .with_interval(Duration::from_secs(5)),
    );
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let handle = shared.next.fetch_add(1, Ordering::Relaxed);
    shared.writers.lock().unwrap().insert(handle, writer);
    if let Ok(a) = stream.peer_addr() {
        shared.peer_ips.lock().unwrap().insert(handle, a.ip());
    }
    if let Some(a) = dialed {
        shared.dialed_by_peer.lock().unwrap().insert(handle, a);
    }
    let _ = shared.tx.send(TransportEvent::Connected(handle));

    let shared = shared.clone();
    thread::spawn(move || {
        let mut stream = stream;
        loop {
            let mut len = [0u8; 4];
            if stream.read_exact(&mut len).is_err() {
                break;
            }
            let len = u32::from_be_bytes(len) as usize;
            if len == 0 || len > MAX_FRAME {
                break; // a misbehaving peer: drop the link
            }
            let mut buf = vec![0u8; len];
            if stream.read_exact(&mut buf).is_err() {
                break;
            }
            if shared
                .tx
                .send(TransportEvent::Received(handle, buf))
                .is_err()
            {
                break;
            }
        }
        shared.writers.lock().unwrap().remove(&handle);
        shared.peer_ips.lock().unwrap().remove(&handle);
        if let Some(a) = shared.dialed_by_peer.lock().unwrap().remove(&handle) {
            shared.dialed.lock().unwrap().remove(&a);
        }
        let _ = shared.tx.send(TransportEvent::Disconnected(handle));
    });
}

fn dial(shared: &Arc<Shared>, addr: SocketAddr) {
    if shared.stop.load(Ordering::Relaxed)
        || shared.paused.load(Ordering::Relaxed)
        || !shared.dialed.lock().unwrap().insert(addr)
    {
        return;
    }
    let shared = shared.clone();
    thread::spawn(move || {
        let connect = || -> io::Result<TcpStream> {
            let s = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
            if shared.kind == TransportKind::Wlan {
                bind_wifi(&s);
            }
            s.connect_timeout(&addr.into(), Duration::from_secs(3))?;
            Ok(s.into())
        };
        match connect() {
            Ok(s) => register(&shared, s, Some(addr)),
            Err(e) => {
                shared.dialed.lock().unwrap().remove(&addr);
                let mut d = shared.diag.lock().unwrap();
                d.dial_failures += 1;
                d.last_dial_error = Some(format!("{addr}: {e}"));
            }
        }
    });
}

// ---------- Android: keep WLAN traffic on Wi-Fi ----------
//
// When a phone's Wi-Fi has no internet (an offline router, a hotspot: the
// usual mesh setup), Android sends app traffic over mobile data instead, and
// discovery never reaches the local network. The app tells us which network
// is the Wi-Fi one, and WLAN sockets are tied to it.

static WIFI_NETWORK: AtomicU64 = AtomicU64::new(0);

/// The Wi-Fi network's handle (`Network.getNetworkHandle()` on Android), or 0.
pub fn set_wifi_network(handle: u64) {
    WIFI_NETWORK.store(handle, Ordering::Relaxed);
}

#[cfg(target_os = "android")]
#[link(name = "android")]
unsafe extern "C" {
    fn android_setsocknetwork(network: u64, fd: std::os::raw::c_int) -> std::os::raw::c_int;
}

/// Ties a WLAN socket to the Wi-Fi network (Android only; elsewhere nothing to do).
fn bind_wifi(_s: &Socket) {
    #[cfg(target_os = "android")]
    {
        use std::os::fd::AsRawFd;
        let h = WIFI_NETWORK.load(Ordering::Relaxed);
        if h != 0 {
            // SAFETY: a valid socket fd and a network handle from the platform.
            unsafe {
                android_setsocknetwork(h, _s.as_raw_fd());
            }
        }
    }
}

/// What the WLAN transport has seen, for the "network check" on the status screen.
#[derive(Clone, Debug, Default)]
pub struct LanDiag {
    pub beacons_sent: u64,
    pub beacons_heard: u64,
    pub send_error: Option<String>,
    pub listen_error: Option<String>,
    pub dial_failures: u64,
    pub last_dial_error: Option<String>,
}

/// Only devices on the same local network may link to us: private ranges
/// (home/office Wi-Fi, phone hotspots, Wi-Fi Direct groups), link-local, the
/// shared 100.64/10 range used by carrier and mesh-VPN networks, and this
/// machine itself. Nobody out on the internet can open a link, even if this
/// computer has a public address or a forwarded port.
pub fn is_local_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_private() || v.is_link_local() || v.is_loopback() || (o[0] == 100 && (o[1] & 0xc0) == 64)
        }
        IpAddr::V6(v) => v.to_ipv4_mapped().is_some_and(|m| is_local_peer(IpAddr::V4(m))),
    }
}

/// This device's IPv4 addresses (not loopback), with each one's broadcast address.
pub fn local_v4() -> Vec<(Ipv4Addr, Option<Ipv4Addr>)> {
    let Ok(ifs) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    ifs.into_iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v) => Some((v.ip, v.broadcast)),
            _ => None,
        })
        .collect()
}

fn beacon_socket(port: u16) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    #[cfg(unix)]
    s.set_reuse_port(true)?;
    s.bind(&SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port)).into())?;
    // Join on every interface, not just the default route's (a VPN, Docker
    // or a second adapter would otherwise swallow discovery).
    let _ = s.join_multicast_v4(&MULTICAST_GROUP, &Ipv4Addr::UNSPECIFIED);
    for (ip, _) in local_v4() {
        let _ = s.join_multicast_v4(&MULTICAST_GROUP, &ip);
    }
    s.set_multicast_loop_v4(true)?;
    s.set_broadcast(true)?;
    s.set_read_timeout(Some(Duration::from_millis(500)))?;
    Ok(s.into())
}

impl LanTransport {
    pub fn start(cfg: LanConfig) -> io::Result<Self> {
        let any = |p| TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), p));
        let listener =
            any(cfg.listen_port).or_else(|e| if cfg.listen_port != 0 { any(0) } else { Err(e) })?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let (tx, rx) = channel();
        let shared = Arc::new(Shared {
            writers: Mutex::new(HashMap::new()),
            dialed: Mutex::new(HashSet::new()),
            dialed_by_peer: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            tx,
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            kind: cfg.kind,
            peer_ips: Mutex::new(HashMap::new()),
            heard: Mutex::new(HashMap::new()),
            port,
            loopback_for_tests: cfg.loopback_for_tests,
            diag: Mutex::new(LanDiag::default()),
            own_ips: Mutex::new((Instant::now(), local_v4().into_iter().map(|(a, _)| IpAddr::V4(a)).collect())),
        });

        // Accept incoming links.
        {
            let shared = shared.clone();
            thread::spawn(move || {
                while !shared.stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((s, from)) => {
                            if shared.paused.load(Ordering::Relaxed) || !shared.allowed(from.ip()) {
                                let _ = s.shutdown(Shutdown::Both);
                                continue;
                            }
                            let _ = s.set_nonblocking(false);
                            register(&shared, s, None);
                        }
                        Err(_) => thread::sleep(Duration::from_millis(50)),
                    }
                }
            });
        }

        // Keep relays / static peers connected.
        if !cfg.static_peers.is_empty() {
            let shared = shared.clone();
            let peers = cfg.static_peers.clone();
            thread::spawn(move || {
                while !shared.stop.load(Ordering::Relaxed) {
                    for p in &peers {
                        dial(&shared, *p);
                    }
                    thread::sleep(Duration::from_secs(2));
                }
            });
        }

        // Multicast discovery.
        if cfg.discovery {
            let nonce: u64 = rand::thread_rng().r#gen();
            let mut beacon = BEACON_MAGIC.to_vec();
            beacon.push(BEACON_VERSION);
            beacon.extend_from_slice(&nonce.to_be_bytes());
            beacon.extend_from_slice(&port.to_be_bytes());

            let sender = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
            sender.set_multicast_ttl_v4(1)?; // never leaves the local network
            sender.set_broadcast(true)?;
            let dport = cfg.discovery_port;
            {
                let shared = shared.clone();
                let interval = cfg.beacon_interval;
                thread::spawn(move || {
                    let group: socket2::SockAddr =
                        SocketAddr::V4(SocketAddrV4::new(MULTICAST_GROUP, dport)).into();
                    let all: socket2::SockAddr =
                        SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::BROADCAST, dport)).into();
                    while !shared.stop.load(Ordering::Relaxed) {
                        if shared.paused.load(Ordering::Relaxed) {
                            thread::sleep(interval);
                            continue;
                        }
                        bind_wifi(&sender);
                        let (mut ok, mut err) = (0u64, None);
                        let mut note = |r: io::Result<usize>| match r {
                            Ok(_) => ok += 1,
                            Err(e) => err = Some(e.to_string()),
                        };
                        // Multicast out of every interface, plus plain broadcasts,
                        // which many routers pass when they drop multicast.
                        note(sender.send_to(&beacon, &group));
                        for (ip, bcast) in local_v4() {
                            if sender.set_multicast_if_v4(&ip).is_ok() {
                                note(sender.send_to(&beacon, &group));
                            }
                            if let Some(b) = bcast {
                                note(sender.send_to(
                                    &beacon,
                                    &SocketAddr::V4(SocketAddrV4::new(b, dport)).into(),
                                ));
                            }
                        }
                        note(sender.send_to(&beacon, &all));
                        let _ = sender.set_multicast_if_v4(&Ipv4Addr::UNSPECIFIED);
                        {
                            let mut d = shared.diag.lock().unwrap();
                            d.beacons_sent += ok;
                            d.send_error = if ok == 0 {
                                err.or(Some("nothing could be sent".into()))
                            } else {
                                None
                            };
                        }
                        thread::sleep(interval);
                    }
                });
            }
            // If the discovery port can't be opened (another program has it),
            // keep going: links still come from Bluetooth, relays and beacons
            // others hear from us.
            let listen = match beacon_socket(cfg.discovery_port) {
                Ok(l) => Some(l),
                Err(e) => {
                    shared.diag.lock().unwrap().listen_error =
                        Some(format!("can't listen on UDP {}: {e}", cfg.discovery_port));
                    None
                }
            };
            let shared = shared.clone();
            if let Some(listen) = listen {
                thread::spawn(move || {
                    let mut buf = [0u8; 64];
                    // nonce -> when we first heard it
                    let mut first_heard: HashMap<u64, Instant> = HashMap::new();
                    let mut rejoin = Instant::now();
                    while !shared.stop.load(Ordering::Relaxed) {
                        // Wi-Fi comes and goes: join the group on new interfaces.
                        if rejoin.elapsed() > Duration::from_secs(10) {
                            rejoin = Instant::now();
                            let s = socket2::SockRef::from(&listen);
                            for (ip, _) in local_v4() {
                                let _ = s.join_multicast_v4(&MULTICAST_GROUP, &ip);
                            }
                            first_heard.retain(|_, t| t.elapsed() < Duration::from_secs(120));
                        }
                        let Ok((n, from)) = listen.recv_from(&mut buf) else {
                            continue;
                        };
                        if shared.paused.load(Ordering::Relaxed)
                            || n != 15
                            || &buf[..4] != BEACON_MAGIC
                            || buf[4] != BEACON_VERSION
                        {
                            continue;
                        }
                        let theirs = u64::from_be_bytes(buf[5..13].try_into().unwrap());
                        let their_port = u16::from_be_bytes([buf[13], buf[14]]);
                        if theirs == nonce || their_port == 0 {
                            continue;
                        }
                        if !shared.allowed(from.ip()) {
                            continue;
                        }
                        {
                            let mut h = shared.heard.lock().unwrap();
                            if h.len() > 4_096 {
                                h.clear();
                            }
                            h.insert(from.ip(), Instant::now());
                        }
                        shared.diag.lock().unwrap().beacons_heard += 1;
                        if first_heard.len() > 4_096 {
                            first_heard.clear();
                        }
                        let since = *first_heard.entry(theirs).or_insert_with(Instant::now);
                        let linked = shared
                            .peer_ips
                            .lock()
                            .unwrap()
                            .values()
                            .any(|ip| *ip == from.ip());
                        // The lower number dials, so each pair has one link. If
                        // that hasn't worked after a few seconds (a firewall on
                        // their side), the other side dials too.
                        if nonce < theirs || (!linked && since.elapsed() > DIAL_ANYWAY_AFTER) {
                            dial(&shared, SocketAddr::new(from.ip(), their_port));
                        }
                    }
                });
            }
        }

        Ok(LanTransport { shared, rx, port })
    }

    /// The TCP port this device listens on (give it to others as a relay address).
    pub fn local_port(&self) -> u16 {
        self.port
    }

    /// Connects to a known address (a relay, or a device on another subnet).
    pub fn connect(&self, addr: SocketAddr) {
        dial(&self.shared, addr);
    }

    /// A handle that can add relays later, after the transport has been
    /// handed to the service.
    pub fn handle(&self) -> LanHandle {
        LanHandle {
            shared: self.shared.clone(),
        }
    }
}

/// Lets the app connect to a relay at any time.
#[derive(Clone)]
pub struct LanHandle {
    shared: Arc<Shared>,
}

impl LanHandle {
    pub fn connect(&self, addr: SocketAddr) {
        dial(&self.shared, addr);
    }

    /// Off the mesh (true) or back on it (false). While off, this device
    /// sends no beacons, ignores others', and opens or accepts no links.
    pub fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Relaxed);
        if paused {
            self.disconnect_all();
        }
    }

    pub fn is_paused(&self) -> bool {
        self.shared.paused.load(Ordering::Relaxed)
    }

    /// Closes every link (used when leaving a Wi-Fi Direct group).
    pub fn disconnect_all(&self) {
        for s in self.shared.writers.lock().unwrap().values() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    /// Where others on this network can reach us (for telling them over Bluetooth).
    pub fn reachable_at(&self) -> Vec<SocketAddr> {
        let mut v: Vec<SocketAddr> = local_v4()
            .into_iter()
            .filter(|(ip, _)| ip.is_private() && !ip.is_link_local())
            .map(|(ip, _)| SocketAddr::new(IpAddr::V4(ip), self.shared.port))
            .collect();
        if self.shared.loopback_for_tests {
            v.push(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                self.shared.port,
            ));
        }
        v
    }

    /// Whether an address someone told us about is one we may dial: a
    /// private address on a local network (never the internet, never this
    /// device's own services).
    pub fn may_dial(&self, a: &SocketAddr) -> bool {
        let IpAddr::V4(ip) = a.ip() else { return false };
        a.port() != 0 && (ip.is_private() || (self.shared.loopback_for_tests && ip.is_loopback()))
    }

    /// Addresses of devices whose discovery messages we heard in the last 30 seconds.
    pub fn heard_recently(&self) -> Vec<IpAddr> {
        let mut h = self.shared.heard.lock().unwrap();
        h.retain(|_, t| t.elapsed() < Duration::from_secs(30));
        h.keys().copied().collect()
    }

    /// Counters and errors for the "network check".
    pub fn diagnostics(&self) -> LanDiag {
        self.shared.diag.lock().unwrap().clone()
    }

    /// Whether a link to this address is open.
    pub fn linked_to(&self, ip: IpAddr) -> bool {
        self.shared
            .peer_ips
            .lock()
            .unwrap()
            .values()
            .any(|i| *i == ip)
    }

    /// How many links are open right now.
    pub fn link_count(&self) -> usize {
        self.shared.writers.lock().unwrap().len()
    }
}

impl Drop for LanTransport {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        for (_, s) in self.shared.writers.lock().unwrap().drain() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

impl Transport for LanTransport {
    fn kind(&self) -> TransportKind {
        self.shared.kind
    }

    fn is_available(&self) -> bool {
        !self.shared.stop.load(Ordering::Relaxed)
    }

    fn send(&mut self, peer: PeerHandle, frame: &[u8]) -> Result<(), NetError> {
        if frame.is_empty() || frame.len() > MAX_FRAME {
            return Err(NetError::TooLarge);
        }
        let mut writers = self.shared.writers.lock().unwrap();
        let s = writers.get_mut(&peer).ok_or(NetError::NoRoute)?;
        let mut buf = Vec::with_capacity(4 + frame.len());
        buf.extend_from_slice(&(frame.len() as u32).to_be_bytes());
        buf.extend_from_slice(frame);
        s.write_all(&buf).map_err(|_| NetError::NoRoute)
    }

    fn poll(&mut self) -> Vec<TransportEvent> {
        self.rx.try_iter().collect()
    }
}
