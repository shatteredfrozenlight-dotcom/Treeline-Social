//! Scam flags: anyone can flag a job post or a listing as a possible scam,
//! saying why. Flags travel like ratings, so everyone nearby sees the
//! warning and the reasons. Each person's newest flag on a listing counts
//! once; they can take it back by flagging again with no reasons.
//!
//! Flags are people's opinions, not findings: Treeline doesn't check them,
//! and shows separately how many come from people you trust.

use std::collections::HashMap;

use ed25519_dalek::Signature;
use serde::{Deserialize, Serialize};

use crate::identity::{verifying_key, Identity, KeyId, KeyKind, PublicIdentity};
use crate::market::{plain, ListingId, Took};
use crate::pow::leading_zero_bits;
use crate::{Error, Result};

const FLAG_DOMAIN: &[u8] = b"treeline/flag/v1";

/// Why someone flagged it. Bits of [`Flag::reasons`].
pub const REASONS: [&str; 8] = [
    "Asks for money up front",
    "Asks for banking, ID numbers or passwords",
    "Too good to be true",
    "Fake person, company or item",
    "Wants to move to another app to talk or pay",
    "Illegal, stolen or unsafe",
    "Spam or posted over and over",
    "Something else (see note)",
];
pub const REASON_OTHER: u16 = 1 << 7;
const ALL_REASONS: u16 = (1 << REASONS.len()) - 1;

pub const FLAG_NOTE_MAX_CHARS: usize = 140;
/// Flags last as long as a listing can (renewed or not) and then some.
pub const FLAG_LIFETIME_SECS: u64 = 60 * 24 * 3600;
/// Flags kept about one listing; past this, the oldest from someone you
/// don't trust makes way.
pub const MAX_FLAGS_PER_LISTING: usize = 200;
pub const MAX_FLAGS: usize = 10_000;
const CLOCK_SLACK_SECS: u64 = 300;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flag {
    pub listing: ListingId,
    /// Bit set of [`REASONS`]; 0 takes back an earlier flag.
    pub reasons: u16,
    pub note: String,
    pub at: u64,
    pub flagger: PublicIdentity,
    pub nonce: u64,
    pub sig: Signature,
}

fn flag_work(listing: &ListingId, flagger: &PublicIdentity, reasons: u16, note: &str, at: u64, nonce: u64) -> [u8; 32] {
    let b = postcard::to_allocvec(&(listing, flagger, reasons, note, at)).unwrap_or_default();
    crate::sha256(&[FLAG_DOMAIN, &b, &nonce.to_le_bytes()])
}

impl Flag {
    pub fn create(me: &Identity, listing: ListingId, reasons: u16, note: &str, now: u64, pow_bits: u8) -> Result<Self> {
        let note = note.trim();
        check(reasons, note)?;
        let mut nonce: u64 = rand::random();
        let h = loop {
            let h = flag_work(&listing, me.public(), reasons, note, now, nonce);
            if leading_zero_bits(&h) >= pow_bits {
                break h;
            }
            nonce = nonce.wrapping_add(1);
        };
        Ok(Flag { listing, reasons, note: note.to_string(), at: now, flagger: me.public().clone(), nonce, sig: me.sign(&h) })
    }

    pub fn flagger_id(&self) -> KeyId {
        self.flagger.sign_pk
    }

    /// A take-back: no reasons.
    pub fn withdrawn(&self) -> bool {
        self.reasons == 0
    }

    pub fn id(&self) -> [u8; 32] {
        flag_work(&self.listing, &self.flagger, self.reasons, &self.note, self.at, self.nonce)
    }

    pub fn verify(&self, pow_bits: u8) -> Result<()> {
        self.flagger.verify()?;
        if self.flagger.kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        if self.note.trim() != self.note {
            return Err(Error::Limit("a note can be up to 140 characters"));
        }
        check(self.reasons, &self.note)?;
        let h = self.id();
        let have = leading_zero_bits(&h);
        if have < pow_bits {
            return Err(Error::InsufficientWork { have, need: pow_bits });
        }
        verifying_key(&self.flagger.sign_pk)?.verify_strict(&h, &self.sig).map_err(|_| Error::BadSignature)
    }

    pub fn expires_at(&self) -> u64 {
        self.at + FLAG_LIFETIME_SECS
    }
}

fn check(reasons: u16, note: &str) -> Result<()> {
    if reasons & !ALL_REASONS != 0 {
        return Err(Error::Limit("unknown reason"));
    }
    if note.chars().count() > FLAG_NOTE_MAX_CHARS || !plain(note) {
        return Err(Error::Limit("a note can be up to 140 characters"));
    }
    if reasons & REASON_OTHER != 0 && note.is_empty() {
        return Err(Error::Limit("say what's wrong in a few words"));
    }
    Ok(())
}

/// What the flags on one listing add up to, as this device sees them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FlagSummary {
    /// People who flagged it (each once).
    pub people: u32,
    /// Of those, people you've met or who were vouched for.
    pub trusted: u32,
    /// How many people gave each reason, by index into [`REASONS`].
    pub reasons: [u32; 8],
    /// Notes, people you trust first, then the newest: (note, at, trusted).
    pub notes: Vec<(String, u64, bool)>,
    /// You flagged it yourself (your reasons).
    pub mine: Option<(u16, String)>,
}

/// Flags this device holds: each person's newest on each listing, with the
/// hops it has travelled.
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Flags {
    held: HashMap<(ListingId, KeyId), (Flag, u8)>,
}

impl Flags {
    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    pub fn all(&self) -> impl Iterator<Item = &(Flag, u8)> {
        self.held.values()
    }

    pub fn by(&self, listing: &ListingId, who: &KeyId) -> Option<&Flag> {
        self.held.get(&(*listing, *who)).map(|(f, _)| f)
    }

    /// Takes in a verified flag. `keep_first`: people whose flags stay when
    /// a listing has a crowd of them.
    pub fn take(&mut self, f: Flag, hops: u8, now: u64, keep_first: impl Fn(&KeyId) -> bool) -> Took {
        if f.expires_at() <= now {
            return Took::Rejected("too old");
        }
        if f.at > now + CLOCK_SLACK_SECS {
            return Took::Rejected("from the future");
        }
        let key = (f.listing, f.flagger_id());
        if let Some((old, _)) = self.held.get(&key)
            && old.at >= f.at
        {
            return Took::Duplicate;
        }
        if !self.held.contains_key(&key) {
            let on_it: Vec<((ListingId, KeyId), u64)> = self.held.iter().filter(|(k, _)| k.0 == f.listing).map(|(k, (x, _))| (*k, x.at)).collect();
            if on_it.len() >= MAX_FLAGS_PER_LISTING {
                match on_it.iter().filter(|(k, _)| !keep_first(&k.1)).min_by_key(|(_, at)| *at) {
                    Some((v, at)) if *at < f.at || keep_first(&key.1) => {
                        self.held.remove(v);
                    }
                    _ => return Took::Rejected("full"),
                }
            }
            if self.held.len() >= MAX_FLAGS {
                self.prune(now);
                if self.held.len() >= MAX_FLAGS {
                    let victim = self.held.iter().filter(|(k, _)| !keep_first(&k.1)).min_by_key(|(_, (x, _))| x.at).map(|(k, _)| *k);
                    match victim {
                        Some(v) if keep_first(&key.1) || self.held[&v].0.at < f.at => {
                            self.held.remove(&v);
                        }
                        _ => return Took::Rejected("full"),
                    }
                }
            }
        }
        self.held.insert(key, (f, hops));
        Took::Kept
    }

    pub fn prune(&mut self, now: u64) -> usize {
        let before = self.held.len();
        self.held.retain(|_, (f, _)| f.expires_at() > now);
        before - self.held.len()
    }

    /// Forgets flags on listings this device no longer holds.
    pub fn keep_listings(&mut self, has: impl Fn(&ListingId) -> bool) {
        self.held.retain(|k, _| has(&k.0));
    }

    /// Forgets everything flagged by someone you've blocked.
    pub fn remove_flagger(&mut self, who: &KeyId) {
        self.held.retain(|k, _| k.1 != *who);
    }

    /// The flags on `listing`. `trusted`: people you trust; `hidden`:
    /// people whose flags don't count (blocked). `me`: you.
    pub fn summary(&self, listing: &ListingId, me: &KeyId, trusted: impl Fn(&KeyId) -> bool, hidden: impl Fn(&KeyId) -> bool) -> FlagSummary {
        let mut s = FlagSummary::default();
        for ((l, who), (f, _)) in &self.held {
            if l != listing || f.withdrawn() || hidden(who) {
                continue;
            }
            if who == me {
                s.mine = Some((f.reasons, f.note.clone()));
            }
            let t = who != me && trusted(who);
            s.people += 1;
            s.trusted += t as u32;
            for (i, n) in s.reasons.iter_mut().enumerate() {
                *n += (f.reasons >> i & 1) as u32;
            }
            if !f.note.is_empty() {
                s.notes.push((f.note.clone(), f.at, t));
            }
        }
        s.notes.sort_by_key(|n| (!n.2, std::cmp::Reverse(n.1)));
        s.notes.truncate(5);
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> Identity {
        Identity::generate(KeyKind::Human, 0)
    }

    #[test]
    fn a_flag_signs_verifies_and_says_why() {
        let a = me();
        let f = Flag::create(&a, [1; 32], 0b11, "Wanted $50 for a uniform", 1_000, 4).unwrap();
        f.verify(4).unwrap();
        let mut bad = f.clone();
        bad.reasons = 0b111;
        assert!(bad.verify(4).is_err(), "reasons can't change on the way");
        assert!(Flag::create(&a, [1; 32], 1 << 9, "", 1_000, 0).is_err(), "unknown reason");
        assert!(Flag::create(&a, [1; 32], REASON_OTHER, "", 1_000, 0).is_err(), "\"something else\" needs a note");
    }

    #[test]
    fn each_person_counts_once_and_can_take_it_back() {
        let (a, b, c) = (me(), me(), me());
        let l = [7; 32];
        let mut fs = Flags::default();
        assert_eq!(fs.take(Flag::create(&a, l, 0b01, "", 1_000, 0).unwrap(), 1, 1_000, |_| false), Took::Kept);
        assert_eq!(fs.take(Flag::create(&a, l, 0b11, "Asked for my SIN first thing", 1_010, 0).unwrap(), 1, 1_010, |_| false), Took::Kept);
        fs.take(Flag::create(&b, l, 0b01, "", 1_020, 0).unwrap(), 2, 1_020, |_| false);
        let s = fs.summary(&l, &c.id(), |k| *k == b.id(), |_| false);
        assert_eq!((s.people, s.trusted), (2, 1));
        assert_eq!(s.reasons[0], 2);
        assert_eq!(s.reasons[1], 1);
        assert_eq!(s.notes.len(), 1);
        // a takes theirs back; an older copy can't bring it back.
        fs.take(Flag::create(&a, l, 0, "", 1_030, 0).unwrap(), 1, 1_030, |_| false);
        assert_eq!(fs.take(Flag::create(&a, l, 0b01, "", 1_000, 0).unwrap(), 1, 1_040, |_| false), Took::Duplicate);
        assert_eq!(fs.summary(&l, &c.id(), |_| false, |_| false).people, 1);
        // Someone blocked doesn't count.
        assert_eq!(fs.summary(&l, &c.id(), |_| false, |k| *k == b.id()).people, 0);
    }

    #[test]
    fn a_crowd_cant_push_out_flags_from_people_you_trust() {
        let friend = me();
        let l = [9; 32];
        let mut fs = Flags::default();
        let trusted = |k: &KeyId| *k == friend.id();
        fs.take(Flag::create(&friend, l, 1, "", 100, 0).unwrap(), 1, 200, trusted);
        for i in 0..MAX_FLAGS_PER_LISTING + 10 {
            let x = me();
            fs.take(Flag::create(&x, l, 1, "", 1_000 + i as u64, 0).unwrap(), 1, 2_000, trusted);
        }
        assert!(fs.len() <= MAX_FLAGS_PER_LISTING);
        assert!(fs.by(&l, &friend.id()).is_some());
    }
}
