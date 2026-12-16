//! Per-neighbour limits, so no single nearby device can wear this one out.
//!
//! The rate limits in `treeline_core` are per *author*: they stop one person
//! flooding the mesh with posts. They don't stop one nearby device from
//! sending junk that fails to verify (checking costs time and battery),
//! from re-sending valid things far faster than anyone posts, or from
//! asking for the same large video over and over. This guard handles those:
//!
//! - **Packets:** each neighbour gets a large allowance, enough for a full
//!   catch-up when two devices meet, refilling at a steady rate. Past that,
//!   its packets are dropped unread until the allowance refills.
//! - **Junk:** each packet that fails its signature check is a strike. Too
//!   many strikes in a short time and the neighbour is ignored for a while
//!   (see [`QUIET_SECS`]). Honest devices never relay unsigned or forged
//!   things, so they don't collect strikes. Packets that just don't decode
//!   aren't counted: that is what a newer version's new features look like
//!   to an older one, and skipping them costs almost nothing.
//! - **Media:** each neighbour can fetch a given file at most once a minute,
//!   and has an upload allowance in bytes.

use std::collections::HashMap;

use crate::link::NeighborId;

/// Packets a neighbour can send in one go (a full catch-up fits).
pub const PACKET_BURST: u64 = 60_000;
/// Packets a neighbour can keep sending per second after that.
pub const PACKETS_PER_SEC: u64 = 100;
/// Strikes within [`STRIKE_WINDOW_SECS`] before a neighbour is ignored.
pub const MAX_STRIKES: u32 = 30;
pub const STRIKE_WINDOW_SECS: u64 = 600;
/// How long a neighbour that sent too much junk is ignored.
pub const QUIET_SECS: u64 = 15 * 60;
/// One neighbour can fetch the same file again only after this long
/// (a retry after a dropped transfer still gets through).
pub const MEDIA_REPEAT_SECS: u64 = 60;
/// Bytes of media one neighbour can fetch from us in one go...
pub const MEDIA_BURST_BYTES: u64 = 512 * 1024 * 1024;
/// ...and per hour after that.
pub const MEDIA_BYTES_PER_HOUR: u64 = 256 * 1024 * 1024;
/// Neighbours tracked at once (more than any device can link to).
const MAX_TRACKED: usize = 1_024;
/// Files remembered per neighbour for the repeat check.
const MAX_SERVED_EACH: usize = 512;

/// A token bucket with whole-second refill, in integer maths.
#[derive(Clone, Copy, Debug)]
struct Bucket {
    left: u64,
    at: u64,
}

impl Bucket {
    fn full(cap: u64, now: u64) -> Self {
        Bucket { left: cap, at: now }
    }

    /// Takes `n` if there's that much; `rate_num / rate_den` per second refill.
    fn take(&mut self, n: u64, cap: u64, rate_num: u64, rate_den: u64, now: u64) -> bool {
        let secs = now.saturating_sub(self.at);
        if secs > 0 {
            let add = secs.saturating_mul(rate_num) / rate_den.max(1);
            self.left = self.left.saturating_add(add).min(cap);
            self.at = now;
        }
        if self.left >= n {
            self.left -= n;
            true
        } else {
            false
        }
    }
}

#[derive(Debug)]
struct Entry {
    packets: Bucket,
    media: Bucket,
    strikes: u32,
    strikes_since: u64,
    served: HashMap<[u8; 32], u64>,
}

impl Entry {
    fn new(now: u64) -> Self {
        Entry {
            packets: Bucket::full(PACKET_BURST, now),
            media: Bucket::full(MEDIA_BURST_BYTES, now),
            strikes: 0,
            strikes_since: now,
            served: HashMap::new(),
        }
    }
}

#[derive(Default)]
pub struct Guard {
    per: HashMap<NeighborId, Entry>,
}

impl Guard {
    pub fn new() -> Self {
        Self::default()
    }

    fn entry(&mut self, n: &NeighborId, now: u64) -> &mut Entry {
        if !self.per.contains_key(n) && self.per.len() >= MAX_TRACKED {
            // Forget the quietest (fewest strikes); a fresh allowance is harmless.
            if let Some(k) = self.per.iter().min_by_key(|(_, e)| e.strikes).map(|(k, _)| *k) {
                self.per.remove(&k);
            }
        }
        self.per.entry(*n).or_insert_with(|| Entry::new(now))
    }

    /// One packet (or other signed item) from `n`. False: drop it unread.
    pub fn allow_packet(&mut self, n: &NeighborId, now: u64) -> bool {
        self.entry(n, now).packets.take(1, PACKET_BURST, PACKETS_PER_SEC, 1, now)
    }

    /// `n` sent something forged. True when that's one too many and `n`
    /// should be ignored for [`QUIET_SECS`].
    pub fn strike(&mut self, n: &NeighborId, now: u64) -> bool {
        let e = self.entry(n, now);
        if now.saturating_sub(e.strikes_since) > STRIKE_WINDOW_SECS {
            e.strikes = 0;
            e.strikes_since = now;
        }
        e.strikes += 1;
        e.strikes >= MAX_STRIKES
    }

    /// May we send `n` the file `hash` (`bytes` long) now?
    pub fn allow_media(&mut self, n: &NeighborId, hash: &[u8; 32], bytes: u64, now: u64) -> bool {
        let e = self.entry(n, now);
        if e.served.get(hash).is_some_and(|t| now.saturating_sub(*t) < MEDIA_REPEAT_SECS) {
            return false;
        }
        if !e.media.take(bytes, MEDIA_BURST_BYTES, MEDIA_BYTES_PER_HOUR, 3_600, now) {
            return false;
        }
        if e.served.len() >= MAX_SERVED_EACH {
            e.served.retain(|_, t| now.saturating_sub(*t) < MEDIA_REPEAT_SECS);
            if e.served.len() >= MAX_SERVED_EACH {
                e.served.clear();
            }
        }
        e.served.insert(*hash, now);
        true
    }

    /// `n` has gone: its allowances go with it.
    pub fn forget(&mut self, n: &NeighborId) {
        self.per.remove(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: NeighborId = [7; 16];

    #[test]
    fn a_full_catch_up_fits_but_a_steady_flood_is_cut_to_the_refill_rate() {
        let mut g = Guard::new();
        let t = 1_000;
        for _ in 0..PACKET_BURST {
            assert!(g.allow_packet(&N, t));
        }
        assert!(!g.allow_packet(&N, t));
        // Ten seconds later, exactly ten seconds' worth more.
        let ok = (0..10_000).filter(|_| g.allow_packet(&N, t + 10)).count() as u64;
        assert_eq!(ok, 10 * PACKETS_PER_SEC);
    }

    #[test]
    fn junk_gets_a_neighbour_ignored_but_old_strikes_fade() {
        let mut g = Guard::new();
        for i in 0..MAX_STRIKES - 1 {
            assert!(!g.strike(&N, 1_000 + i as u64));
        }
        // After a quiet spell the count starts over.
        assert!(!g.strike(&N, 1_000 + STRIKE_WINDOW_SECS + 100));
        for i in 0..MAX_STRIKES - 2 {
            assert!(!g.strike(&N, 2_000 + i as u64));
        }
        assert!(g.strike(&N, 2_100));
    }

    #[test]
    fn the_same_video_isnt_sent_over_and_over() {
        let mut g = Guard::new();
        let h = [1u8; 32];
        let mb = 1024 * 1024;
        assert!(g.allow_media(&N, &h, 64 * mb, 0));
        assert!(!g.allow_media(&N, &h, 64 * mb, 10));
        assert!(g.allow_media(&N, &h, 64 * mb, MEDIA_REPEAT_SECS));
        // Different files, until the byte allowance runs out.
        let mut sent = 2;
        for i in 0..100u8 {
            if g.allow_media(&N, &[i + 2; 32], 64 * mb, MEDIA_REPEAT_SECS) {
                sent += 1;
            }
        }
        assert_eq!(sent * 64 * mb, MEDIA_BURST_BYTES);
        // Someone else still gets served.
        assert!(g.allow_media(&[8; 16], &h, 64 * mb, MEDIA_REPEAT_SECS));
    }
}
