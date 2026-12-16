//! Carrying other people's sealed envelopes (store-and-forward).
//!
//! Every phone keeps a bounded pile of envelopes it has heard and passes them
//! to neighbours it meets, until they expire. It can't read them, can't tell
//! who they're for, and can't tell DMs from group messages. That's how a
//! message reaches someone who was out of range when it was sent.

use std::collections::HashMap;

use crate::seal::{Envelope, ENVELOPE_POW_BITS};
use crate::ChatError;

/// Most hops an envelope makes.
pub const MAX_HOPS: u8 = 7;
/// Envelopes kept per phone.
pub const DEFAULT_CAPACITY: usize = 2_000;

struct Held {
    env: Envelope,
    hops: u8,
}

pub struct EnvelopeStore {
    held: HashMap<[u8; 32], Held>,
    capacity: usize,
    pub min_pow_bits: u8,
}

impl Default for EnvelopeStore {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

impl EnvelopeStore {
    pub fn new(capacity: usize) -> Self {
        EnvelopeStore { held: HashMap::new(), capacity: capacity.max(1), min_pow_bits: ENVELOPE_POW_BITS }
    }

    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    pub fn contains(&self, env: &Envelope) -> bool {
        self.held.contains_key(&env.id())
    }

    /// Checks and keeps an envelope. Returns `Ok(true)` if it's new and should
    /// be passed on.
    pub fn accept(&mut self, env: &Envelope, hops: u8, now: u64) -> Result<bool, ChatError> {
        env.check(now, self.min_pow_bits)?;
        let id = env.id();
        if self.held.contains_key(&id) {
            return Ok(false);
        }
        if self.held.len() >= self.capacity
            && let Some(victim) = self.held.iter().min_by_key(|(_, h)| h.env.expires_at).map(|(k, _)| *k)
        {
            self.held.remove(&victim);
        }
        self.held.insert(id, Held { env: env.clone(), hops });
        Ok(hops < MAX_HOPS)
    }

    /// Envelopes to hand a neighbour who just came into range, with the hop
    /// count they should carry.
    pub fn to_share(&self, now: u64) -> Vec<(Envelope, u8)> {
        self.held
            .values()
            .filter(|h| h.env.expires_at > now && h.hops < MAX_HOPS)
            .map(|h| (h.env.clone(), h.hops + 1))
            .collect()
    }

    /// Everything held, with hop counts, for saving to disk.
    pub fn export(&self) -> Vec<(Envelope, u8)> {
        self.held.values().map(|h| (h.env.clone(), h.hops)).collect()
    }

    /// Puts back saved envelopes (checked again; expired ones dropped).
    pub fn import(&mut self, envs: Vec<(Envelope, u8)>, now: u64) -> usize {
        envs.into_iter().filter(|(e, h)| self.accept(e, *h, now).is_ok()).count()
    }

    pub fn prune(&mut self, now: u64) -> usize {
        let before = self.held.len();
        self.held.retain(|_, h| h.env.expires_at > now);
        before - self.held.len()
    }
}
