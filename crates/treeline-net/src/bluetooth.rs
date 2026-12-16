//! The Bluetooth LE transport, shared by every platform.
//!
//! The radio work (advertising, scanning, the GATT server and client) needs
//! each platform's own Bluetooth API, so it lives in the Android app
//! (Kotlin) and the desktop app (BlueZ on Linux, WinRT on Windows). That
//! code only moves small chunks of bytes. Everything else is here, so every
//! platform behaves the same:
//!
//! - cutting frames into chunks that fit the link's MTU and gluing them
//!   back together ([`crate::fragment`]), with strict limits
//! - a bounded send queue per device, so a slow link pushes back instead of
//!   eating memory (the link manager then tries another route)
//! - the rule for who connects to whom, so each pair has one link
//!
//! ## The Treeline GATT service (same UUIDs on every platform)
//! - service [`SERVICE_UUID`]
//! - [`RX_UUID`]: the connecting side (central) *writes* chunks here
//! - [`TX_UUID`]: the advertising side (peripheral) *notifies* chunks here
//!
//! Each device advertises service data under [`SERVICE_UUID`] holding a
//! 4-byte random token (new every app start, so it can't track anyone). When
//! two devices see each other, only the one with the lower token connects.
//!
//! Linux's Bluetooth stack (BlueZ) sends a notification to every device
//! subscribed to it, not to one, so a Linux computer can only serve one
//! incoming link. Linux therefore uses [`BluetoothTransport::new_preferring_central`]:
//! its tokens are always in the lower half, so it is the side that connects
//! out to phones and Windows PCs (which can serve many).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::NetError;
use crate::fragment::{self, HEADER, Reassembler};
use crate::link::{PeerHandle, Transport, TransportEvent, TransportKind};

pub const SERVICE_UUID: &str = "7d1e0001-5f3a-4c8e-9b2a-1c7a3e5b9d10";
pub const RX_UUID: &str = "7d1e0002-5f3a-4c8e-9b2a-1c7a3e5b9d10";
pub const TX_UUID: &str = "7d1e0003-5f3a-4c8e-9b2a-1c7a3e5b9d10";
/// The standard Client Characteristic Configuration descriptor (for notify).
pub const CCCD_UUID: &str = "00002902-0000-1000-8000-00805f9b34fb";

/// The MTU every platform asks for. Android and Windows usually get 247 or
/// 517; the oldest phones stay at 23.
pub const WANTED_MTU: u16 = 517;
/// Smallest chunk ever used (the 23-byte default MTU minus 3 bytes of ATT header).
pub const MIN_CHUNK: usize = 20;
/// Most bytes waiting to go out to one device. Bluetooth moves a few
/// kilobytes a second, so more than this would just be stale by the time it
/// arrived.
pub const MAX_QUEUED: usize = 256 * 1024;
/// Most devices connected over Bluetooth at once.
pub const MAX_PEERS: usize = 7;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

struct Peer {
    chunk: usize,
    out: VecDeque<Vec<u8>>,
    queued: usize,
}

struct Inner {
    available: bool,
    events: Vec<TransportEvent>,
    peers: HashMap<PeerHandle, Peer>,
    reasm: Reassembler,
    next_msg: u32,
    /// Round-robin position, so one busy device doesn't starve the others.
    turn: usize,
}

struct Shared {
    inner: Mutex<Inner>,
    ready: Condvar,
    token: u32,
}

/// The transport the link manager uses.
pub struct BluetoothTransport {
    shared: Arc<Shared>,
}

/// What the platform's Bluetooth code holds. Cheap to clone, safe to use
/// from any thread (radio callbacks usually come in on their own threads).
#[derive(Clone)]
pub struct BluetoothHandle {
    shared: Arc<Shared>,
}

impl BluetoothTransport {
    /// For phones and Windows: tokens in the upper half.
    pub fn new() -> (BluetoothTransport, BluetoothHandle) {
        Self::with_token_range(0x8000_0000, u32::MAX - 1)
    }

    /// For devices that should connect out rather than be connected to
    /// (Linux): tokens in the lower half, so they're the lower of each pair
    /// with a phone or a Windows PC.
    pub fn new_preferring_central() -> (BluetoothTransport, BluetoothHandle) {
        Self::with_token_range(1, 0x7fff_ffff)
    }

    fn with_token_range(lo: u32, hi: u32) -> (BluetoothTransport, BluetoothHandle) {
        use rand::Rng;
        let token = rand::thread_rng().gen_range(lo..=hi);
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                available: false,
                events: Vec::new(),
                peers: HashMap::new(),
                reasm: Reassembler::new(),
                next_msg: rand::random(),
                turn: 0,
            }),
            ready: Condvar::new(),
            token,
        });
        (
            BluetoothTransport {
                shared: shared.clone(),
            },
            BluetoothHandle { shared },
        )
    }
}

/// Chunk size for a negotiated ATT MTU (3 bytes go to the ATT header).
pub fn chunk_for_mtu(mtu: u16) -> usize {
    (mtu as usize).saturating_sub(3).max(MIN_CHUNK)
}

impl BluetoothHandle {
    /// The 4 bytes to put in the advertisement's service data.
    pub fn token(&self) -> [u8; 4] {
        self.shared.token.to_be_bytes()
    }

    /// Whether this device should connect to one advertising `their_token`.
    /// Exactly one side of each pair says yes.
    pub fn should_connect(&self, their_token: &[u8]) -> bool {
        let Ok(t) = <[u8; 4]>::try_from(their_token) else {
            return false;
        };
        let theirs = u32::from_be_bytes(t);
        theirs != self.shared.token && self.shared.token < theirs && self.has_room()
    }

    /// Room for another Bluetooth link.
    pub fn has_room(&self) -> bool {
        self.shared.inner.lock().unwrap().peers.len() < MAX_PEERS
    }

    /// Radio on and permissions granted (or not, any more).
    pub fn set_available(&self, on: bool) {
        let mut g = self.shared.inner.lock().unwrap();
        g.available = on;
        if !on {
            let gone: Vec<PeerHandle> = g.peers.keys().copied().collect();
            g.peers.clear();
            for p in gone {
                g.events.push(TransportEvent::Disconnected(p));
            }
        }
    }

    /// A link is ready to carry data (the central has subscribed to
    /// notifications, or this side's subscription has gone through).
    /// `peer` is any number the platform picks, unique among open links.
    /// Returns false if there's no room (the platform should disconnect).
    pub fn connected(&self, peer: PeerHandle, mtu: u16) -> bool {
        let mut g = self.shared.inner.lock().unwrap();
        if g.peers.contains_key(&peer) {
            if let Some(p) = g.peers.get_mut(&peer) {
                p.chunk = chunk_for_mtu(mtu);
            }
            return true;
        }
        if g.peers.len() >= MAX_PEERS {
            return false;
        }
        g.peers.insert(
            peer,
            Peer {
                chunk: chunk_for_mtu(mtu),
                out: VecDeque::new(),
                queued: 0,
            },
        );
        g.events.push(TransportEvent::Connected(peer));
        true
    }

    /// The MTU changed after connecting.
    pub fn set_mtu(&self, peer: PeerHandle, mtu: u16) {
        if let Some(p) = self.shared.inner.lock().unwrap().peers.get_mut(&peer) {
            p.chunk = chunk_for_mtu(mtu);
        }
    }

    pub fn disconnected(&self, peer: PeerHandle) {
        let mut g = self.shared.inner.lock().unwrap();
        if g.peers.remove(&peer).is_some() {
            g.events.push(TransportEvent::Disconnected(peer));
        }
    }

    /// One chunk arrived (a GATT write to RX, or a notification on TX).
    pub fn received(&self, peer: PeerHandle, chunk: &[u8]) {
        let mut g = self.shared.inner.lock().unwrap();
        if !g.peers.contains_key(&peer) {
            return;
        }
        let now = now_secs();
        if let Some(frame) = g.reasm.push(peer, chunk, now) {
            g.events.push(TransportEvent::Received(peer, frame));
        }
        g.reasm.prune(now);
    }

    /// The next chunk for one device, if any. Platforms with a callback per
    /// write (Android's `onCharacteristicWrite` / `onNotificationSent`) call
    /// this each time the previous chunk has gone.
    pub fn next_chunk(&self, peer: PeerHandle) -> Option<Vec<u8>> {
        let mut g = self.shared.inner.lock().unwrap();
        let p = g.peers.get_mut(&peer)?;
        let c = p.out.pop_front()?;
        p.queued -= c.len();
        Some(c)
    }

    /// Bytes waiting to go out to one device.
    pub fn queued(&self, peer: PeerHandle) -> usize {
        self.shared
            .inner
            .lock()
            .unwrap()
            .peers
            .get(&peer)
            .map(|p| p.queued)
            .unwrap_or(0)
    }

    /// Devices with chunks waiting.
    pub fn busy_peers(&self) -> Vec<PeerHandle> {
        self.shared
            .inner
            .lock()
            .unwrap()
            .peers
            .iter()
            .filter(|(_, p)| !p.out.is_empty())
            .map(|(k, _)| *k)
            .collect()
    }

    /// Up to `max` chunks, taking turns between devices. Waits up to
    /// `wait` for something to send. For platforms that pump writes from
    /// their own loop (desktop).
    pub fn take_chunks(&self, max: usize, wait: Duration) -> Vec<(PeerHandle, Vec<u8>)> {
        let mut g = self.shared.inner.lock().unwrap();
        if g.peers.values().all(|p| p.out.is_empty()) {
            g = self.shared.ready.wait_timeout(g, wait).unwrap().0;
        }
        let mut out = Vec::new();
        let mut keys: Vec<PeerHandle> = g.peers.keys().copied().collect();
        keys.sort_unstable();
        if keys.is_empty() {
            return out;
        }
        let mut idle_rounds = 0;
        while out.len() < max && idle_rounds < keys.len() {
            let k = keys[g.turn % keys.len()];
            g.turn = g.turn.wrapping_add(1);
            let p = g.peers.get_mut(&k).unwrap();
            if let Some(c) = p.out.pop_front() {
                p.queued -= c.len();
                out.push((k, c));
                idle_rounds = 0;
            } else {
                idle_rounds += 1;
            }
        }
        out
    }
}

impl Transport for BluetoothTransport {
    fn kind(&self) -> TransportKind {
        TransportKind::Bluetooth
    }

    fn is_available(&self) -> bool {
        self.shared.inner.lock().unwrap().available
    }

    fn send(&mut self, peer: PeerHandle, frame: &[u8]) -> Result<(), NetError> {
        let mut g = self.shared.inner.lock().unwrap();
        if !g.available {
            return Err(NetError::NoRoute);
        }
        let msg = g.next_msg;
        g.next_msg = g.next_msg.wrapping_add(1);
        let p = g.peers.get_mut(&peer).ok_or(NetError::NoRoute)?;
        let payload = p.chunk.saturating_sub(HEADER).max(1);
        let total = frame.len() + frame.len().div_ceil(payload) * HEADER;
        if p.queued + total > MAX_QUEUED {
            return Err(NetError::NoRoute); // full: let another link take it
        }
        for c in fragment::fragment(msg, frame, p.chunk) {
            p.queued += c.len();
            p.out.push_back(c);
        }
        drop(g);
        self.shared.ready.notify_all();
        Ok(())
    }

    fn backlog(&self, peer: PeerHandle) -> usize {
        self.shared
            .inner
            .lock()
            .unwrap()
            .peers
            .get(&peer)
            .map(|p| p.queued)
            .unwrap_or(0)
    }

    fn poll(&mut self) -> Vec<TransportEvent> {
        std::mem::take(&mut self.shared.inner.lock().unwrap().events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_connects_out_to_phones() {
        for _ in 0..50 {
            let (_p, phone) = BluetoothTransport::new();
            let (_l, linux) = BluetoothTransport::new_preferring_central();
            assert!(linux.should_connect(&phone.token()));
            assert!(!phone.should_connect(&linux.token()));
        }
    }

    #[test]
    fn exactly_one_side_connects() {
        let (_a, ha) = BluetoothTransport::new();
        let (_b, hb) = BluetoothTransport::new();
        assert_ne!(
            ha.should_connect(&hb.token()),
            hb.should_connect(&ha.token())
        );
        assert!(!ha.should_connect(&ha.token()));
        assert!(!ha.should_connect(&[1, 2]));
    }

    #[test]
    fn chunks_fit_the_mtu_and_reassemble() {
        let (mut a, ha) = BluetoothTransport::new();
        let (mut b, hb) = BluetoothTransport::new();
        ha.set_available(true);
        hb.set_available(true);
        assert!(ha.connected(1, 23));
        assert!(hb.connected(9, 23));
        let frame: Vec<u8> = (0..3_000u32).map(|i| i as u8).collect();
        a.send(1, &frame).unwrap();
        let chunks = ha.take_chunks(10_000, Duration::ZERO);
        assert!(chunks.iter().all(|(_, c)| c.len() <= 20));
        for (_, c) in chunks {
            hb.received(9, &c);
        }
        let got: Vec<_> = b.poll();
        assert!(got.contains(&TransportEvent::Received(9, frame)));
        let _ = a.poll();
    }

    #[test]
    fn a_full_queue_pushes_back() {
        let (mut a, ha) = BluetoothTransport::new();
        ha.set_available(true);
        ha.connected(1, 517);
        let big = vec![7u8; 100 * 1024];
        assert!(a.send(1, &big).is_ok());
        assert!(a.send(1, &big).is_ok());
        assert_eq!(a.send(1, &big), Err(NetError::NoRoute));
        while ha.next_chunk(1).is_some() {}
        assert!(a.send(1, &big).is_ok());
    }

    #[test]
    fn radio_off_drops_links_and_caps_peers() {
        let (mut a, ha) = BluetoothTransport::new();
        ha.set_available(true);
        for p in 0..MAX_PEERS as u64 {
            assert!(ha.connected(p, 185));
        }
        assert!(!ha.connected(99, 185));
        assert!(!ha.should_connect(&[0xff, 0xff, 0xff, 0xfe]));
        let _ = a.poll();
        ha.set_available(false);
        let ev = a.poll();
        assert_eq!(
            ev.iter()
                .filter(|e| matches!(e, TransportEvent::Disconnected(_)))
                .count(),
            MAX_PEERS
        );
        assert!(a.send(0, b"x").is_err());
    }
}
