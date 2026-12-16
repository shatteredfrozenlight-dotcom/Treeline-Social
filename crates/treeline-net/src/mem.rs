//! An in-memory "air" for tests and simulations: links of any kind between
//! devices, which can be brought up, cut, or have their radio switched off.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use crate::NetError;
use crate::link::{PeerHandle, Transport, TransportEvent, TransportKind};

#[derive(Default)]
struct Air {
    /// (device, kind) -> pending events
    queues: HashMap<(u64, TransportKind), VecDeque<TransportEvent>>,
    /// (device, kind) -> connected devices
    links: HashMap<(u64, TransportKind), Vec<u64>>,
    /// Radio switched off on (device, kind).
    off: HashMap<(u64, TransportKind), bool>,
    /// Every frame sent, when recording is on (for attack tests).
    recording: Option<Vec<Vec<u8>>>,
}

/// A shared simulated environment.
#[derive(Clone, Default)]
pub struct MemAir(Arc<Mutex<Air>>);

impl MemAir {
    pub fn new() -> Self {
        Self::default()
    }

    /// A transport of `kind` for device `device`.
    pub fn transport(&self, device: u64, kind: TransportKind) -> MemTransport {
        MemTransport {
            air: self.clone(),
            device,
            kind,
        }
    }

    /// Two devices come into range of each other on `kind`.
    pub fn connect(&self, a: u64, b: u64, kind: TransportKind) {
        let mut air = self.0.lock().unwrap();
        for (x, y) in [(a, b), (b, a)] {
            air.links.entry((x, kind)).or_default().push(y);
            air.queues
                .entry((x, kind))
                .or_default()
                .push_back(TransportEvent::Connected(y));
        }
    }

    /// Two devices move out of range on `kind`.
    pub fn disconnect(&self, a: u64, b: u64, kind: TransportKind) {
        let mut air = self.0.lock().unwrap();
        for (x, y) in [(a, b), (b, a)] {
            if let Some(l) = air.links.get_mut(&(x, kind)) {
                l.retain(|p| *p != y);
            }
            air.queues
                .entry((x, kind))
                .or_default()
                .push_back(TransportEvent::Disconnected(y));
        }
    }

    /// Switch a device's radio for `kind` on or off.
    pub fn set_radio(&self, device: u64, kind: TransportKind, on: bool) {
        self.0.lock().unwrap().off.insert((device, kind), !on);
    }

    /// Starts keeping a copy of every frame sent through this air.
    pub fn record(&self) {
        self.0.lock().unwrap().recording = Some(Vec::new());
    }

    /// The frames recorded so far.
    pub fn recorded(&self) -> Vec<Vec<u8>> {
        self.0.lock().unwrap().recording.clone().unwrap_or_default()
    }

    /// Injects raw bytes as if `from` had sent them (for attack tests).
    pub fn inject(&self, from: u64, to: u64, kind: TransportKind, bytes: Vec<u8>) {
        self.0
            .lock()
            .unwrap()
            .queues
            .entry((to, kind))
            .or_default()
            .push_back(TransportEvent::Received(from, bytes));
    }
}

pub struct MemTransport {
    air: MemAir,
    device: u64,
    kind: TransportKind,
}

impl Transport for MemTransport {
    fn kind(&self) -> TransportKind {
        self.kind
    }

    fn is_available(&self) -> bool {
        !self
            .air
            .0
            .lock()
            .unwrap()
            .off
            .get(&(self.device, self.kind))
            .copied()
            .unwrap_or(false)
    }

    fn send(&mut self, peer: PeerHandle, frame: &[u8]) -> Result<(), NetError> {
        let mut air = self.air.0.lock().unwrap();
        let linked = air
            .links
            .get(&(self.device, self.kind))
            .is_some_and(|l| l.contains(&peer));
        let peer_on = !air.off.get(&(peer, self.kind)).copied().unwrap_or(false);
        let me_on = !air
            .off
            .get(&(self.device, self.kind))
            .copied()
            .unwrap_or(false);
        if !(linked && peer_on && me_on) {
            return Err(NetError::NoRoute);
        }
        if let Some(r) = air.recording.as_mut() {
            r.push(frame.to_vec());
        }
        air.queues
            .entry((peer, self.kind))
            .or_default()
            .push_back(TransportEvent::Received(self.device, frame.to_vec()));
        Ok(())
    }

    fn poll(&mut self) -> Vec<TransportEvent> {
        let mut air = self.air.0.lock().unwrap();
        air.queues
            .get_mut(&(self.device, self.kind))
            .map(|q| q.drain(..).collect())
            .unwrap_or_default()
    }
}
