//! Transports and the link manager.
//!
//! A [`Transport`] is one way of reaching nearby devices: Bluetooth LE,
//! Wi-Fi Direct, or the local network (WLAN). The Bluetooth and Wi-Fi Direct
//! transports live in the Android and desktop apps, because they need each
//! platform's radio APIs. The WLAN transport is in this crate ([`crate::lan`]).
//!
//! The [`LinkManager`] runs all of them at once. When the same neighbour is
//! reachable several ways, it sees one neighbour with several links and always
//! uses the best one that's available right now: WLAN, then Wi-Fi Direct, then
//! Bluetooth. If a link drops, it falls back to the next without the rest of
//! the app noticing.

use std::collections::{HashMap, HashSet};

use crate::NetError;
use crate::frame::{Frame, NET_VERSION, SessionId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TransportKind {
    Bluetooth,
    WifiDirect,
    Wlan,
}

impl TransportKind {
    /// Fast enough for photos, voice clips and files.
    pub fn is_fast(self) -> bool {
        !matches!(self, TransportKind::Bluetooth)
    }

    /// Higher is preferred.
    pub fn preference(self) -> u8 {
        match self {
            TransportKind::Wlan => 3,
            TransportKind::WifiDirect => 2,
            TransportKind::Bluetooth => 1,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TransportKind::Bluetooth => "Bluetooth",
            TransportKind::WifiDirect => "Wi-Fi Direct",
            TransportKind::Wlan => "WLAN",
        }
    }
}

/// A transport's own handle for one connected device.
pub type PeerHandle = u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransportEvent {
    Connected(PeerHandle),
    Disconnected(PeerHandle),
    Received(PeerHandle, Vec<u8>),
}

/// One way of reaching nearby devices. Implementations discover neighbours
/// and keep running in the background; the manager just polls them.
pub trait Transport: Send {
    fn kind(&self) -> TransportKind;
    /// Radio on and permission granted.
    fn is_available(&self) -> bool;
    /// Sends one whole frame to a connected device.
    fn send(&mut self, peer: PeerHandle, frame: &[u8]) -> Result<(), NetError>;
    /// Bytes still waiting to go out to `peer` (only slow links queue).
    fn backlog(&self, _peer: PeerHandle) -> usize {
        0
    }
    /// Everything that happened since the last poll.
    fn poll(&mut self) -> Vec<TransportEvent>;
}

/// A neighbour is identified by the session id from its Hello.
pub type NeighborId = SessionId;

/// Most bytes of live audio allowed to wait on a slow link (about half a
/// second of voice); more than that and packets are dropped.
pub const LIVE_BACKLOG: usize = 6 * 1024;

type LinkKey = (usize, PeerHandle);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkEvent {
    NeighborUp(NeighborId),
    NeighborDown(NeighborId),
    Frame {
        from: NeighborId,
        via: TransportKind,
        frame: Frame,
    },
}

/// Per-transport status for the UI ("Bluetooth · on · 9 peers").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportStatus {
    pub kind: TransportKind,
    pub available: bool,
    pub neighbors: usize,
}

pub struct LinkManager {
    session: SessionId,
    transports: Vec<Box<dyn Transport>>,
    unidentified: HashSet<LinkKey>,
    by_link: HashMap<LinkKey, NeighborId>,
    neighbors: HashMap<NeighborId, Vec<LinkKey>>,
    /// The service's clock, in seconds (for how long blocks last).
    now: u64,
    /// Neighbours ignored until a time, by session and by link, so a
    /// fresh Hello on the same link doesn't get them straight back in.
    blocked: HashMap<NeighborId, u64>,
    blocked_links: HashMap<LinkKey, u64>,
    /// Events produced outside `poll` (a block's NeighborDown).
    pending: Vec<LinkEvent>,
}

impl LinkManager {
    pub fn new(session: SessionId) -> Self {
        LinkManager {
            session,
            transports: Vec::new(),
            unidentified: HashSet::new(),
            by_link: HashMap::new(),
            neighbors: HashMap::new(),
            now: 0,
            blocked: HashMap::new(),
            blocked_links: HashMap::new(),
            pending: Vec::new(),
        }
    }

    /// Tells the manager the time, in seconds (called each tick).
    pub fn set_clock(&mut self, now: u64) {
        self.now = now;
        if !self.blocked.is_empty() || !self.blocked_links.is_empty() {
            self.blocked.retain(|_, until| *until > now);
            self.blocked_links.retain(|_, until| *until > now);
        }
    }

    /// Ignores `n` until `until` (seconds): everything it sends is dropped
    /// unread, and it counts as gone (a NeighborDown follows).
    pub fn block(&mut self, n: &NeighborId, until: u64) {
        self.blocked.insert(*n, until);
        let keys = self.neighbors.get(n).cloned().unwrap_or_default();
        let mut out = Vec::new();
        for k in keys {
            self.blocked_links.insert(k, until);
            self.drop_link(k, &mut out);
        }
        self.pending.extend(out);
    }

    pub fn is_blocked(&self, n: &NeighborId) -> bool {
        self.blocked.get(n).is_some_and(|u| *u > self.now)
    }

    pub fn session(&self) -> SessionId {
        self.session
    }

    pub fn add_transport(&mut self, t: Box<dyn Transport>) {
        self.transports.push(t);
    }

    pub fn neighbors(&self) -> impl Iterator<Item = &NeighborId> {
        self.neighbors.keys()
    }

    /// How a neighbour can be reached right now, best first.
    pub fn routes(&self, n: &NeighborId) -> Vec<TransportKind> {
        let mut kinds: Vec<TransportKind> = self
            .neighbors
            .get(n)
            .into_iter()
            .flatten()
            .filter(|(t, _)| self.transports[*t].is_available())
            .map(|(t, _)| self.transports[*t].kind())
            .collect();
        kinds.sort_by_key(|k| std::cmp::Reverse(k.preference()));
        kinds.dedup();
        kinds
    }

    pub fn has_fast_route(&self, n: &NeighborId) -> bool {
        self.routes(n).first().is_some_and(|k| k.is_fast())
    }

    pub fn status(&self) -> Vec<TransportStatus> {
        self.transports
            .iter()
            .enumerate()
            .map(|(i, t)| TransportStatus {
                kind: t.kind(),
                available: t.is_available(),
                neighbors: self.by_link.keys().filter(|(ti, _)| *ti == i).count(),
            })
            .collect()
    }

    /// Polls every transport and turns raw events into neighbour events.
    pub fn poll(&mut self) -> Vec<LinkEvent> {
        let mut out = std::mem::take(&mut self.pending);
        for ti in 0..self.transports.len() {
            let events = self.transports[ti].poll();
            for ev in events {
                match ev {
                    TransportEvent::Connected(p) => {
                        self.unidentified.insert((ti, p));
                        if let Ok(hello) = (Frame::Hello {
                            version: NET_VERSION,
                            session: self.session,
                        })
                        .encode()
                        {
                            let _ = self.transports[ti].send(p, &hello);
                        }
                    }
                    TransportEvent::Disconnected(p) => self.drop_link((ti, p), &mut out),
                    TransportEvent::Received(p, bytes) => {
                        let key = (ti, p);
                        if self.blocked_links.get(&key).is_some_and(|u| *u > self.now) {
                            continue; // dropped unread
                        }
                        let Ok(frame) = Frame::decode(&bytes) else {
                            continue;
                        };
                        if let Frame::Hello { session, .. } = frame {
                            if session == self.session {
                                continue; // our own echo
                            }
                            if self.blocked.get(&session).is_some_and(|u| *u > self.now) {
                                self.blocked_links.insert(key, self.blocked[&session]);
                                continue;
                            }
                            if let Some(old) = self.by_link.get(&key).copied() {
                                if old == session {
                                    continue;
                                }
                                self.drop_link(key, &mut out);
                            }
                            self.unidentified.remove(&key);
                            self.by_link.insert(key, session);
                            let links = self.neighbors.entry(session).or_default();
                            let first = links.is_empty();
                            links.push(key);
                            if first {
                                out.push(LinkEvent::NeighborUp(session));
                            }
                        } else if let Some(n) = self.by_link.get(&key).copied() {
                            out.push(LinkEvent::Frame {
                                from: n,
                                via: self.transports[ti].kind(),
                                frame,
                            });
                        }
                        // Frames before Hello are ignored.
                    }
                }
            }
        }
        out
    }

    fn drop_link(&mut self, key: LinkKey, out: &mut Vec<LinkEvent>) {
        self.unidentified.remove(&key);
        if let Some(n) = self.by_link.remove(&key)
            && let Some(links) = self.neighbors.get_mut(&n)
        {
            links.retain(|k| *k != key);
            if links.is_empty() {
                self.neighbors.remove(&n);
                out.push(LinkEvent::NeighborDown(n));
            }
        }
    }

    /// Sends to one neighbour over its best available link, falling back to
    /// the next if a send fails. With `need_fast`, Bluetooth isn't used.
    pub fn send(
        &mut self,
        to: &NeighborId,
        frame: &Frame,
        need_fast: bool,
    ) -> Result<TransportKind, NetError> {
        let bytes = frame.encode()?;
        let mut links: Vec<LinkKey> = self
            .neighbors
            .get(to)
            .ok_or(NetError::NoRoute)?
            .iter()
            .copied()
            .filter(|(t, _)| self.transports[*t].is_available())
            .filter(|(t, _)| !need_fast || self.transports[*t].kind().is_fast())
            .collect();
        if links.is_empty() {
            return Err(if need_fast {
                NetError::NoFastRoute
            } else {
                NetError::NoRoute
            });
        }
        links.sort_by_key(|(t, _)| std::cmp::Reverse(self.transports[*t].kind().preference()));
        for (t, p) in links {
            if self.transports[t].send(p, &bytes).is_ok() {
                return Ok(self.transports[t].kind());
            }
        }
        Err(NetError::NoRoute)
    }

    /// Sends live audio: over the fastest link, or over Bluetooth when that's
    /// all there is, but never into a queue that's already behind. Late
    /// voice is worse than a short gap, so a packet that would wait more
    /// than about half a second is dropped instead.
    pub fn send_live(&mut self, to: &NeighborId, frame: &Frame) -> Result<TransportKind, NetError> {
        if self.has_fast_route(to) {
            return self.send(to, frame, true);
        }
        let bytes = frame.encode()?;
        let links: Vec<LinkKey> = self
            .neighbors
            .get(to)
            .ok_or(NetError::NoRoute)?
            .iter()
            .copied()
            .filter(|(t, _)| self.transports[*t].is_available())
            .collect();
        for (t, p) in links {
            if self.transports[t].backlog(p) > LIVE_BACKLOG {
                continue;
            }
            if self.transports[t].send(p, &bytes).is_ok() {
                return Ok(self.transports[t].kind());
            }
        }
        Err(NetError::NoRoute)
    }

    /// Sends to every neighbour except `except`. Returns how many it reached.
    pub fn broadcast(&mut self, frame: &Frame, except: Option<&NeighborId>) -> usize {
        let targets: Vec<NeighborId> = self
            .neighbors
            .keys()
            .filter(|n| Some(*n) != except)
            .copied()
            .collect();
        targets
            .iter()
            .filter(|n| self.send(n, frame, false).is_ok())
            .count()
    }
}
