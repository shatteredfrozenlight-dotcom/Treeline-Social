//! Smooths out live audio that arrives unevenly over Wi-Fi.
//!
//! Each speaker gets a small buffer. Packets are played a fixed delay after
//! they were captured (default 120 ms), in order. A packet that never shows up
//! becomes a "lost" marker, so the platform's Opus decoder can conceal the gap
//! instead of stalling. Packets arriving too late to play are dropped.

use std::collections::BTreeMap;

pub const DEFAULT_DELAY_MS: u32 = 120;
const MAX_BUFFERED: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Playout {
    /// An Opus frame to decode and play.
    Frame(Vec<u8>),
    /// A frame that never arrived: decode with packet-loss concealment.
    Lost,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct JitterStats {
    pub played: u64,
    pub lost: u64,
    pub late: u64,
}

pub struct JitterBuffer {
    delay_ms: u32,
    offset: Option<i64>,
    next: Option<u32>,
    buf: BTreeMap<u32, (u32, Vec<Vec<u8>>)>,
    frames_hint: usize,
    pub stats: JitterStats,
}

impl JitterBuffer {
    pub fn new(delay_ms: u32) -> Self {
        JitterBuffer { delay_ms, offset: None, next: None, buf: BTreeMap::new(), frames_hint: 1, stats: JitterStats::default() }
    }

    pub fn push(&mut self, seq: u32, ts_ms: u32, frames: Vec<Vec<u8>>, arrival_ms: u64) {
        if self.offset.is_none() {
            self.offset = Some(arrival_ms as i64 - ts_ms as i64);
            self.next = Some(seq);
        }
        if self.next.is_some_and(|n| seq < n) {
            self.stats.late += 1;
            return;
        }
        if self.buf.len() >= MAX_BUFFERED
            && let Some(first) = self.buf.keys().next().copied()
        {
            self.buf.remove(&first);
        }
        self.frames_hint = frames.len().max(1);
        self.buf.insert(seq, (ts_ms, frames));
    }

    fn due(&self, ts_ms: u32, now_ms: u64) -> bool {
        self.offset.is_some_and(|o| o + ts_ms as i64 + self.delay_ms as i64 <= now_ms as i64)
    }

    /// Everything that should be playing by `now_ms`, in order.
    pub fn pop(&mut self, now_ms: u64) -> Vec<Playout> {
        let mut out = Vec::new();
        while let Some(n) = self.next {
            if let Some((ts, _)) = self.buf.get(&n) {
                if !self.due(*ts, now_ms) {
                    break;
                }
                let (_, frames) = self.buf.remove(&n).expect("present");
                self.stats.played += frames.len() as u64;
                out.extend(frames.into_iter().map(Playout::Frame));
                self.next = Some(n.wrapping_add(1));
                continue;
            }
            // `n` is missing. If a later packet is already due, give up on it.
            let Some((&m, &(ts, _))) = self.buf.iter().next() else { break };
            if !self.due(ts, now_ms) {
                break;
            }
            let missing = (m - n) as usize * self.frames_hint;
            self.stats.lost += missing as u64;
            out.extend(std::iter::repeat_n(Playout::Lost, missing));
            self.next = Some(m);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(b: u8) -> Vec<Vec<u8>> {
        vec![vec![b]]
    }

    #[test]
    fn reorders_conceals_and_drops_late() {
        let mut j = JitterBuffer::new(100);
        // Packets every 20 ms; #2 arrives late-ish but in time, #3 is lost, #1 comes after #2.
        j.push(0, 0, f(0), 1_000);
        j.push(2, 40, f(2), 1_045);
        j.push(1, 20, f(1), 1_050);
        j.push(4, 80, f(4), 1_085);
        assert!(j.pop(1_050).is_empty(), "nothing before the playout delay");
        assert_eq!(j.pop(1_100), vec![Playout::Frame(vec![0])]);
        assert_eq!(j.pop(1_140), vec![Playout::Frame(vec![1]), Playout::Frame(vec![2])]);
        assert_eq!(j.pop(1_180), vec![Playout::Lost, Playout::Frame(vec![4])]);
        j.push(3, 60, f(3), 1_190); // far too late
        assert!(j.pop(1_300).is_empty());
        assert_eq!(j.stats, JitterStats { played: 4, lost: 1, late: 1 });
    }
}
