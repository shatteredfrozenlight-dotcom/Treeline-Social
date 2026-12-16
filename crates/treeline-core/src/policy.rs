//! The relay policy: what a phone accepts, shows, and passes along.
//!
//! These rules are the backend's anti-bot wall. Every honest client runs them,
//! so a script that ignores them only hurts its own reach:
//!
//! 1. The post must verify: valid signature, human key, content limits, and
//!    enough proof-of-work.
//! 2. Expired posts and posts "from the future" are dropped.
//! 3. Keys I flagged are dropped.
//! 4. Each author may post 7 times, then waits 3 minutes ([`PostLimiter`]).
//!    All unvouched authors together also share one large cap (keys are
//!    free, so a swarm of new keys must not get a fresh allowance each).
//! 5. The public timeline is open: every post that passes 1 to 4 shows in
//!    the main feed and travels up to `max_hops`, whether or not anyone has
//!    vouched for its author. Vouching only adds a "met in person" badge and
//!    protects that person's posts when stores fill up during a flood.

use crate::post::Post;
use crate::pow::DEFAULT_POST_BITS;
use crate::ratelimit::{PostLimiter, RateLimiter};
use crate::trust::{Trust, TrustGraph};
use crate::Error;

/// Bucket key for the shared unvouched allowance.
const ALL_UNVOUCHED: [u8; 32] = [0xff; 32];

#[derive(Clone, Copy, Debug)]
pub struct RelayPolicy {
    pub min_pow_bits: u8,
    /// Hop limit for trusted authors (bitchat uses 7).
    pub max_hops: u8,
    /// Hop limit for unvouched authors.
    pub unvouched_max_hops: u8,
    /// How far in the future a timestamp may be, to allow for clock drift.
    pub clock_skew_secs: u64,
    /// Proof of work a community alert needs (build 45).
    pub alert_pow_bits: u8,
}

impl Default for RelayPolicy {
    fn default() -> Self {
        RelayPolicy {
            min_pow_bits: DEFAULT_POST_BITS,
            max_hops: 7,
            unvouched_max_hops: 7,
            clock_skew_secs: 300,
            alert_pow_bits: crate::alerts::ALERT_POW_BITS,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RejectReason {
    Invalid(Error),
    Expired,
    FromFuture,
    Flagged,
    RateLimited,
    Duplicate,
    /// The store is full of posts from trusted people; an unvouched post
    /// doesn't get to push one out.
    StoreFull,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Accept {
        /// Main feed (true) or folded behind "unvouched" (false).
        in_main_feed: bool,
        /// Pass it on to neighbours.
        relay: bool,
    },
    Reject(RejectReason),
}

impl RelayPolicy {
    /// Decides what to do with a post that has travelled `hops` relays to reach us.
    ///
    /// `limiter` is per author; `unvouched` is the single shared bucket for
    /// all unvouched authors.
    pub fn evaluate(
        &self,
        post: &Post,
        hops: u8,
        now: u64,
        trust: &TrustGraph,
        limiter: &mut PostLimiter,
        unvouched: &mut RateLimiter,
    ) -> Verdict {
        if let Err(e) = post.verify(self.min_pow_bits) {
            return Verdict::Reject(RejectReason::Invalid(e));
        }
        if post.expires_at <= now {
            return Verdict::Reject(RejectReason::Expired);
        }
        if post.created_at > now + self.clock_skew_secs {
            return Verdict::Reject(RejectReason::FromFuture);
        }
        let t = trust.trust(&post.author.sign_pk);
        if t == Trust::Flagged {
            return Verdict::Reject(RejectReason::Flagged);
        }
        if t != Trust::Me && !limiter.allow(&post.author.sign_pk, now) {
            return Verdict::Reject(RejectReason::RateLimited);
        }
        if !t.is_trusted() && !unvouched.allow(&ALL_UNVOUCHED, now) {
            return Verdict::Reject(RejectReason::RateLimited);
        }
        if t.is_trusted() {
            Verdict::Accept { in_main_feed: true, relay: hops < self.max_hops }
        } else {
            Verdict::Accept { in_main_feed: true, relay: hops < self.unvouched_max_hops }
        }
    }
}
