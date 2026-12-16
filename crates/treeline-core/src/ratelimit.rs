//! Rate limits. Each phone limits how many posts from any one key it will
//! accept and carry, so one script can't flood the mesh.
//!
//! - [`PostLimiter`]: the per-person rule for posts. 7 posts, then a
//!   3-minute cooldown, then a fresh 7. Someone who posts less often than
//!   every 3 minutes never meets it.
//! - [`RateLimiter`]: token buckets, used for the shared cap on brand-new
//!   keys and for private-mail relaying.

use std::collections::HashMap;

use crate::identity::KeyId;

#[derive(Clone, Copy, Debug)]
pub struct RateConfig {
    /// Posts allowed in a burst.
    pub burst: u32,
    /// Sustained posts per hour.
    pub per_hour: u32,
}

impl RateConfig {
    /// One shared allowance for *all* unvouched authors together. Keys cost
    /// nothing to make, so per-key limits alone don't stop a swarm of them.
    pub fn unvouched_global() -> Self {
        RateConfig { burst: 120, per_hour: 600 }
    }
}

impl Default for RateConfig {
    /// A person can post 6 in a row and about one every 5 minutes after that.
    fn default() -> Self {
        RateConfig { burst: 6, per_hour: 12 }
    }
}

#[derive(Clone, Copy, Debug)]
struct Bucket {
    /// One token = 3600 units, refilled at `per_hour` units per second, so
    /// refill is exact in integer maths.
    units: u64,
    last: u64,
}

pub struct RateLimiter {
    cfg: RateConfig,
    buckets: HashMap<KeyId, Bucket>,
}

impl RateLimiter {
    pub fn new(cfg: RateConfig) -> Self {
        RateLimiter { cfg, buckets: HashMap::new() }
    }

    /// Takes one token for `who` at time `now` (seconds). False means "too fast".
    pub fn allow(&mut self, who: &KeyId, now: u64) -> bool {
        const UNIT: u64 = 3600;
        let cap = self.cfg.burst as u64 * UNIT;
        let b = self.buckets.entry(*who).or_insert(Bucket { units: cap, last: now });
        let elapsed = now.saturating_sub(b.last);
        b.units = (b.units + elapsed * self.cfg.per_hour as u64).min(cap);
        b.last = b.last.max(now);
        if b.units >= UNIT {
            b.units -= UNIT;
            true
        } else {
            false
        }
    }

    /// Forgets keys that have been quiet long enough to have a full bucket.
    pub fn prune(&mut self, now: u64) {
        let full_after = 3600 * self.cfg.burst as u64 / self.cfg.per_hour.max(1) as u64 + 1;
        self.buckets.retain(|_, b| now.saturating_sub(b.last) < full_after);
    }
}

/// The per-person post rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PostLimitConfig {
    /// Posts allowed before the cooldown.
    pub burst: u32,
    /// How long the cooldown lasts once the burst is used up. Also: a gap
    /// this long between posts starts the count again.
    pub cooldown_secs: u64,
}

impl Default for PostLimitConfig {
    /// 7 posts, then a 3-minute wait. Scripts that hammer away give up long
    /// before a person notices.
    fn default() -> Self {
        PostLimitConfig { burst: 7, cooldown_secs: 180 }
    }
}

#[derive(Clone, Copy, Debug)]
struct Window {
    used: u32,
    last: u64,
    locked_until: u64,
}

pub struct PostLimiter {
    cfg: PostLimitConfig,
    people: HashMap<KeyId, Window>,
}

impl PostLimiter {
    pub fn new(cfg: PostLimitConfig) -> Self {
        PostLimiter { cfg, people: HashMap::new() }
    }

    pub fn config(&self) -> PostLimitConfig {
        self.cfg
    }

    fn window(&mut self, who: &KeyId, now: u64) -> &mut Window {
        let cd = self.cfg.cooldown_secs;
        let w = self.people.entry(*who).or_insert(Window { used: 0, last: 0, locked_until: 0 });
        if now >= w.locked_until && now.saturating_sub(w.last) >= cd {
            w.used = 0; // cooled down, or a long enough gap: a fresh 7
        }
        if now >= w.locked_until && w.used >= self.cfg.burst {
            w.used = 0; // the cooldown has run out
        }
        w
    }

    /// Counts one post from `who` at `now` (seconds). False means "wait".
    pub fn allow(&mut self, who: &KeyId, now: u64) -> bool {
        let (burst, cd) = (self.cfg.burst, self.cfg.cooldown_secs);
        let w = self.window(who, now);
        if now < w.locked_until {
            return false;
        }
        w.used += 1;
        w.last = now;
        if w.used >= burst {
            w.locked_until = now + cd;
        }
        true
    }

    /// Posts `who` can still make before the cooldown, and seconds left on
    /// the cooldown (0 when they can post).
    pub fn status(&mut self, who: &KeyId, now: u64) -> (u32, u64) {
        let burst = self.cfg.burst;
        let w = *self.window(who, now);
        if now < w.locked_until { (0, w.locked_until - now) } else { (burst - w.used.min(burst), 0) }
    }

    /// Forgets people who have been quiet past their cooldown.
    pub fn prune(&mut self, now: u64) {
        let cd = self.cfg.cooldown_secs;
        self.people.retain(|_, w| now < w.locked_until || now.saturating_sub(w.last) < cd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seven_then_a_three_minute_cooldown() {
        let mut pl = PostLimiter::new(PostLimitConfig::default());
        let k = [1u8; 32];
        for i in 0..7 {
            assert!(pl.allow(&k, 100 + i), "post {}", i + 1);
        }
        assert_eq!(pl.status(&k, 107), (0, 180 - 1));
        assert!(!pl.allow(&k, 107), "8th waits");
        assert!(!pl.allow(&k, 285), "still cooling down");
        assert!(pl.allow(&k, 286), "cooldown over: a fresh 7");
        assert_eq!(pl.status(&k, 286), (6, 0));
        // Someone else is unaffected.
        assert!(pl.allow(&[2u8; 32], 107));
    }

    #[test]
    fn people_who_pace_themselves_never_wait() {
        let mut pl = PostLimiter::new(PostLimitConfig::default());
        let k = [3u8; 32];
        // One post every 3 minutes, all day.
        for i in 0..480 {
            assert!(pl.allow(&k, i * 180));
        }
        // A quick burst after a quiet spell gets the full 7.
        let t = 480 * 180 + 1_000;
        assert!((0..7).all(|i| pl.allow(&k, t + i)));
        assert!(!pl.allow(&k, t + 7));
    }

    #[test]
    fn steady_fast_posting_still_hits_the_cooldown() {
        let mut pl = PostLimiter::new(PostLimitConfig::default());
        let k = [4u8; 32];
        // One a minute: the count never resets, so the 8th waits.
        for i in 0..7 {
            assert!(pl.allow(&k, i * 60));
        }
        assert!(!pl.allow(&k, 7 * 60));
        assert!(pl.allow(&k, 6 * 60 + 180));
    }

    #[test]
    fn burst_then_refill() {
        let mut rl = RateLimiter::new(RateConfig { burst: 3, per_hour: 12 });
        let k = [1u8; 32];
        assert!(rl.allow(&k, 0));
        assert!(rl.allow(&k, 0));
        assert!(rl.allow(&k, 0));
        assert!(!rl.allow(&k, 0));
        assert!(!rl.allow(&k, 200)); // 12/h = one per 300 s
        assert!(rl.allow(&k, 300));
        assert!(!rl.allow(&k, 301));
        // Other keys are unaffected.
        assert!(rl.allow(&[2u8; 32], 0));
    }
}
