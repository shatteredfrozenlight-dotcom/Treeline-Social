//! Splitting frames for Bluetooth LE.
//!
//! BLE moves a few hundred bytes at a time, so the Bluetooth transports in the
//! Android and desktop apps cut each frame into numbered fragments and glue
//! them back together on the other side. The reassembler is strict about
//! limits, so a neighbour can't make a phone hold endless half-messages.

use std::collections::HashMap;

use crate::frame::MAX_FRAME;

/// Fragment header: message id (4) + index (2) + count (2).
pub const HEADER: usize = 8;
/// Half-finished messages are dropped after this long.
pub const TIMEOUT_SECS: u64 = 30;
/// Most half-finished messages held per neighbour.
pub const MAX_PARTIAL_PER_PEER: usize = 16;

/// Splits `frame` into fragments of at most `mtu` bytes each.
pub fn fragment(msg_id: u32, frame: &[u8], mtu: usize) -> Vec<Vec<u8>> {
    let payload = mtu.saturating_sub(HEADER).max(1);
    let chunks: Vec<&[u8]> = if frame.is_empty() {
        vec![&[][..]]
    } else {
        frame.chunks(payload).collect()
    };
    let count = chunks.len() as u16;
    chunks
        .into_iter()
        .enumerate()
        .map(|(i, c)| {
            let mut f = Vec::with_capacity(HEADER + c.len());
            f.extend_from_slice(&msg_id.to_be_bytes());
            f.extend_from_slice(&(i as u16).to_be_bytes());
            f.extend_from_slice(&count.to_be_bytes());
            f.extend_from_slice(c);
            f
        })
        .collect()
}

struct Partial {
    parts: Vec<Option<Vec<u8>>>,
    bytes: usize,
    started: u64,
}

#[derive(Default)]
pub struct Reassembler {
    partial: HashMap<(u64, u32), Partial>,
}

impl Reassembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a fragment from `peer`. Returns the whole frame once complete.
    /// Malformed or over-limit fragments are silently dropped.
    pub fn push(&mut self, peer: u64, frag: &[u8], now: u64) -> Option<Vec<u8>> {
        if frag.len() < HEADER {
            return None;
        }
        let msg = u32::from_be_bytes(frag[0..4].try_into().ok()?);
        let index = u16::from_be_bytes(frag[4..6].try_into().ok()?) as usize;
        let count = u16::from_be_bytes(frag[6..8].try_into().ok()?) as usize;
        let data = &frag[HEADER..];
        if count == 0 || index >= count || count > MAX_FRAME / 8 + 1 {
            return None;
        }
        if count == 1 {
            return Some(data.to_vec());
        }
        let key = (peer, msg);
        if !self.partial.contains_key(&key) {
            let mine = self.partial.keys().filter(|(p, _)| *p == peer).count();
            if mine >= MAX_PARTIAL_PER_PEER {
                return None;
            }
            self.partial.insert(
                key,
                Partial {
                    parts: vec![None; count],
                    bytes: 0,
                    started: now,
                },
            );
        }
        let p = self.partial.get_mut(&key)?;
        if p.parts.len() != count {
            self.partial.remove(&key);
            return None;
        }
        if p.parts[index].is_none() {
            p.bytes += data.len();
            if p.bytes > MAX_FRAME {
                self.partial.remove(&key);
                return None;
            }
            p.parts[index] = Some(data.to_vec());
        }
        if p.parts.iter().all(Option::is_some) {
            let p = self.partial.remove(&key)?;
            return Some(p.parts.into_iter().flatten().flatten().collect());
        }
        None
    }

    /// Drops half-finished messages older than the timeout.
    pub fn prune(&mut self, now: u64) {
        self.partial
            .retain(|_, p| now.saturating_sub(p.started) < TIMEOUT_SECS);
    }

    pub fn pending(&self) -> usize {
        self.partial.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_in_any_order() {
        let frame: Vec<u8> = (0..5_000u32).map(|i| (i % 251) as u8).collect();
        let mut frags = fragment(7, &frame, 185);
        assert!(frags.iter().all(|f| f.len() <= 185));
        frags.reverse();
        let mut r = Reassembler::new();
        let mut out = None;
        for f in &frags {
            if let Some(done) = r.push(1, f, 0) {
                out = Some(done);
            }
        }
        assert_eq!(out.unwrap(), frame);
        assert_eq!(r.pending(), 0);
    }

    #[test]
    fn limits_and_timeouts() {
        let mut r = Reassembler::new();
        // Garbage and impossible headers are ignored.
        assert!(r.push(1, b"abc", 0).is_none());
        assert!(r.push(1, &[0, 0, 0, 1, 0, 5, 0, 2, 9], 0).is_none());
        // Too many half-messages from one neighbour.
        for m in 0..40u32 {
            r.push(1, &fragment(m, &[1u8; 400], 100)[0], 0);
        }
        assert_eq!(r.pending(), MAX_PARTIAL_PER_PEER);
        r.prune(TIMEOUT_SECS + 1);
        assert_eq!(r.pending(), 0);
    }
}
