//! Deals and reputation in the marketplace.
//!
//! **Agreeing.** A buyer who wants something signs a [`DealOffer`]: which
//! listing, whose it is, and the terms they agree to ("$850, pick up
//! Saturday"). Only a salted hash of the terms is in what gets signed and
//! shown around later; the words themselves travel privately in the
//! buyer and seller's encrypted conversation. The seller accepts by signing
//! it too, which makes it a [`Deal`]: proof that both of them agreed.
//!
//! **Rating.** After a deal, each side can say how it went, once (they can
//! change their mind later; the newest word counts): good or bad, and a
//! short note. A [`Rating`] carries the whole deal, so any phone can check
//! that the person rating really did a deal with the person they rate. Keys
//! are free to make, so a reputation counts each person who rated only
//! once, and phones show separately how much of it comes from people you've
//! met or who were vouched for.

use std::collections::HashMap;

use ed25519_dalek::Signature;
use serde::{Deserialize, Serialize};

use crate::identity::{verifying_key, Identity, KeyId, KeyKind, PublicIdentity};
use crate::market::{ListingId, Took};
use crate::post::is_bidi_control;
use crate::pow::leading_zero_bits;
use crate::{Error, Result};

const OFFER_DOMAIN: &[u8] = b"treeline/deal-offer/v1";
const DEAL_DOMAIN: &[u8] = b"treeline/deal/v1";
const RATING_DOMAIN: &[u8] = b"treeline/rating/v1";
const TERMS_DOMAIN: &[u8] = b"treeline/terms/v1";

/// What the buyer agrees to, in their words.
pub const TERMS_MAX_CHARS: usize = 200;
/// A rating's note.
pub const NOTE_MAX_CHARS: usize = 140;
/// How long a rating counts.
pub const RATING_LIFETIME_SECS: u64 = 365 * 24 * 3600;
/// Ratings a phone keeps (everyone's together).
pub const MAX_RATINGS: usize = 20_000;
/// Proof-of-work for a rating: this many bits fewer than a post.
pub const RATING_POW_DISCOUNT: u8 = 2;
/// Ratings kept about any one person. Past this, a new one replaces the
/// oldest from someone you don't trust, so a crowd of made-up accounts
/// can't push real ratings out.
pub const MAX_RATINGS_ABOUT_ONE: usize = 300;
const CLOCK_SLACK_SECS: u64 = 300;

pub type DealId = [u8; 32];

fn plain(s: &str) -> bool {
    !s.chars().any(|c| c.is_control() || is_bidi_control(c))
}

/// The salted hash of the terms that gets signed (the words stay private).
pub fn terms_hash(terms: &str, salt: &[u8; 16]) -> [u8; 32] {
    crate::sha256(&[TERMS_DOMAIN, salt, terms.as_bytes()])
}

/// Checks a buyer's terms: 1-200 plain characters on one line.
pub fn check_terms(terms: &str) -> Result<()> {
    let n = terms.chars().count();
    if n == 0 || n > TERMS_MAX_CHARS || !plain(terms) {
        return Err(Error::Limit("say what you agree to in 1-200 characters (the price, when and where)"));
    }
    Ok(())
}

/// A buyer agreeing to buy a listing on certain terms. Signed by the buyer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DealOffer {
    pub listing: ListingId,
    pub seller: KeyId,
    pub buyer: PublicIdentity,
    pub terms_hash: [u8; 32],
    pub at: u64,
    pub sig: Signature,
}

fn offer_bytes(listing: &ListingId, seller: &KeyId, buyer: &PublicIdentity, terms_hash: &[u8; 32], at: u64) -> Result<[u8; 32]> {
    let b = postcard::to_allocvec(&(listing, seller, buyer, terms_hash, at))?;
    Ok(crate::sha256(&[OFFER_DOMAIN, &b]))
}

impl DealOffer {
    pub fn create(buyer: &Identity, listing: ListingId, seller: KeyId, terms: &str, salt: &[u8; 16], now: u64) -> Result<Self> {
        if buyer.kind() != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        if seller == buyer.id() {
            return Err(Error::Limit("that's your own listing"));
        }
        check_terms(terms)?;
        let th = terms_hash(terms, salt);
        let h = offer_bytes(&listing, &seller, buyer.public(), &th, now)?;
        Ok(DealOffer { listing, seller, buyer: buyer.public().clone(), terms_hash: th, at: now, sig: buyer.sign(&h) })
    }

    pub fn id(&self) -> [u8; 32] {
        offer_bytes(&self.listing, &self.seller, &self.buyer, &self.terms_hash, self.at).unwrap_or([0; 32])
    }

    pub fn buyer_id(&self) -> KeyId {
        self.buyer.sign_pk
    }

    pub fn verify(&self) -> Result<()> {
        self.buyer.verify()?;
        if self.buyer.kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        if self.seller == self.buyer.sign_pk {
            return Err(Error::Limit("buyer and seller are the same"));
        }
        let h = offer_bytes(&self.listing, &self.seller, &self.buyer, &self.terms_hash, self.at)?;
        verifying_key(&self.buyer.sign_pk)?.verify_strict(&h, &self.sig).map_err(|_| Error::BadSignature)
    }

    /// True if `terms` (with `salt`) are the terms this offer agrees to.
    pub fn is_for_terms(&self, terms: &str, salt: &[u8; 16]) -> bool {
        terms_hash(terms, salt) == self.terms_hash
    }
}

/// An offer the seller accepted: signed by both.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deal {
    pub offer: DealOffer,
    pub seller: PublicIdentity,
    pub accepted_at: u64,
    pub sig: Signature,
}

fn deal_bytes(offer_id: &[u8; 32], seller: &PublicIdentity, accepted_at: u64) -> Result<[u8; 32]> {
    let b = postcard::to_allocvec(&(offer_id, seller, accepted_at))?;
    Ok(crate::sha256(&[DEAL_DOMAIN, &b]))
}

impl Deal {
    /// The seller accepting `offer` (which must be for them).
    pub fn accept(seller: &Identity, offer: DealOffer, now: u64) -> Result<Self> {
        if offer.seller != seller.id() {
            return Err(Error::Limit("that offer isn't for you"));
        }
        offer.verify()?;
        let at = now.max(offer.at);
        let h = deal_bytes(&offer.id(), seller.public(), at)?;
        Ok(Deal { offer, seller: seller.public().clone(), accepted_at: at, sig: seller.sign(&h) })
    }

    pub fn id(&self) -> DealId {
        deal_bytes(&self.offer.id(), &self.seller, self.accepted_at).unwrap_or([0; 32])
    }

    pub fn buyer(&self) -> KeyId {
        self.offer.buyer.sign_pk
    }

    pub fn seller_id(&self) -> KeyId {
        self.seller.sign_pk
    }

    /// The other side of the deal from `who`, if `who` is in it.
    pub fn other(&self, who: &KeyId) -> Option<KeyId> {
        if *who == self.buyer() {
            Some(self.seller_id())
        } else if *who == self.seller_id() {
            Some(self.buyer())
        } else {
            None
        }
    }

    pub fn verify(&self) -> Result<()> {
        self.offer.verify()?;
        self.seller.verify()?;
        if self.seller.kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        if self.seller.sign_pk != self.offer.seller {
            return Err(Error::Limit("signed by someone other than the seller"));
        }
        if self.accepted_at + CLOCK_SLACK_SECS < self.offer.at {
            return Err(Error::Limit("accepted before it was offered"));
        }
        let h = deal_bytes(&self.offer.id(), &self.seller, self.accepted_at)?;
        verifying_key(&self.seller.sign_pk)?.verify_strict(&h, &self.sig).map_err(|_| Error::BadSignature)
    }
}

/// Marketplace business between buyer and seller, sent privately inside
/// their encrypted conversation (never over the open mesh).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DealMsg {
    /// "I agree to buy this on these terms." The words and the salt let the
    /// seller check they're what the buyer signed.
    /// `name`: what the buyer goes by (a claim, like a post's display name).
    Offer { offer: DealOffer, terms: String, salt: [u8; 16], title: String, name: Option<String> },
    /// The seller's yes: the deal, signed by both.
    Accept { deal: Deal },
    /// The seller's no (with a reason, maybe "Sold to someone else").
    Decline { offer: [u8; 32], why: String },
    /// The buyer taking their offer back before an answer.
    Withdraw { offer: [u8; 32] },
    /// For an app: the key that unlocks it, sent with the seller's yes.
    /// (Build 34.)
    Deliver { offer: [u8; 32], key: [u8; 32] },
    /// "Here's where to pay me": the sender's own wallet, shown to the
    /// other person as text and a QR code drawn on their device. (Build 39.)
    Wallet { coin: String, address: String },
}

impl DealMsg {
    pub fn encode(&self) -> Result<Vec<u8>> {
        Ok(postcard::to_allocvec(self)?)
    }

    pub fn decode(b: &[u8]) -> Result<Self> {
        postcard::from_bytes(b).map_err(|_| Error::Encoding)
    }
}

/// How a deal went, from one side, about the other. Public.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rating {
    pub deal: Deal,
    pub rater: PublicIdentity,
    pub good: bool,
    pub note: String,
    pub at: u64,
    pub nonce: u64,
    pub sig: Signature,
}

fn rating_work(deal: &DealId, rater: &PublicIdentity, good: bool, note: &str, at: u64, nonce: u64) -> [u8; 32] {
    let b = postcard::to_allocvec(&(deal, rater, good, note, at)).unwrap_or_default();
    crate::sha256(&[RATING_DOMAIN, &b, &nonce.to_le_bytes()])
}

impl Rating {
    pub fn create(me: &Identity, deal: Deal, good: bool, note: &str, now: u64, pow_bits: u8) -> Result<Self> {
        deal.verify()?;
        if deal.other(&me.id()).is_none() {
            return Err(Error::Limit("you can only rate a deal you were in"));
        }
        let note = note.trim();
        if note.chars().count() > NOTE_MAX_CHARS || !plain(note) {
            return Err(Error::Limit("a note can be up to 140 characters"));
        }
        let at = now.max(deal.accepted_at);
        let did = deal.id();
        let mut nonce: u64 = rand::random();
        let h = loop {
            let h = rating_work(&did, me.public(), good, note, at, nonce);
            if leading_zero_bits(&h) >= pow_bits {
                break h;
            }
            nonce = nonce.wrapping_add(1);
        };
        Ok(Rating { deal, rater: me.public().clone(), good, note: note.to_string(), at, nonce, sig: me.sign(&h) })
    }

    /// Who this rating is about.
    pub fn about(&self) -> KeyId {
        self.deal.other(&self.rater.sign_pk).unwrap_or([0; 32])
    }

    pub fn rater_id(&self) -> KeyId {
        self.rater.sign_pk
    }

    pub fn id(&self) -> [u8; 32] {
        rating_work(&self.deal.id(), &self.rater, self.good, &self.note, self.at, self.nonce)
    }

    pub fn expires_at(&self) -> u64 {
        self.at + RATING_LIFETIME_SECS
    }

    pub fn verify(&self, pow_bits: u8) -> Result<()> {
        self.rater.verify()?;
        if self.rater.kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        self.deal.verify()?;
        if self.deal.other(&self.rater.sign_pk).is_none() {
            return Err(Error::Limit("only someone in the deal can rate it"));
        }
        if self.note.chars().count() > NOTE_MAX_CHARS || !plain(&self.note) || self.note.trim() != self.note {
            return Err(Error::Limit("a note can be up to 140 characters"));
        }
        if self.at + CLOCK_SLACK_SECS < self.deal.accepted_at {
            return Err(Error::Limit("rated before the deal"));
        }
        let h = self.id();
        let have = leading_zero_bits(&h);
        if have < pow_bits {
            return Err(Error::InsufficientWork { have, need: pow_bits });
        }
        verifying_key(&self.rater.sign_pk)?.verify_strict(&h, &self.sig).map_err(|_| Error::BadSignature)
    }
}

/// Someone's reputation, as this phone sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Reputation {
    /// People who said a deal with them went well (each person once).
    pub good: u32,
    pub bad: u32,
    /// Of those, people you've met or who were vouched for.
    pub good_trusted: u32,
    pub bad_trusted: u32,
    /// The newest notes: (good, note, at, rater).
    pub notes: Vec<(bool, String, u64, KeyId)>,
}

/// Ratings this phone holds, one per person per deal (their newest).
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Ratings {
    held: HashMap<(DealId, KeyId), (Rating, u8)>,
}

impl Ratings {
    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    pub fn all(&self) -> impl Iterator<Item = &(Rating, u8)> {
        self.held.values()
    }

    /// `who`'s own rating of deal `deal`, if they've given one.
    pub fn by(&self, deal: &DealId, who: &KeyId) -> Option<&Rating> {
        self.held.get(&(*deal, *who)).map(|(r, _)| r)
    }

    /// Takes in a rating that has already been verified. `keep_first`:
    /// people whose ratings stay when the phone is full.
    pub fn take(&mut self, r: Rating, hops: u8, now: u64, keep_first: impl Fn(&KeyId) -> bool) -> Took {
        if r.expires_at() <= now {
            return Took::Rejected("too old");
        }
        if r.at > now + CLOCK_SLACK_SECS {
            return Took::Rejected("from the future");
        }
        let key = (r.deal.id(), r.rater_id());
        if let Some((old, _)) = self.held.get(&key)
            && old.at >= r.at
        {
            return Took::Duplicate;
        }
        // Only someone's newest rating of a person counts: their older ones
        // about the same person (from other deals) make way.
        let (rater, about) = (r.rater_id(), r.about());
        if self.held.iter().any(|(k, (x, _))| *k != key && k.1 == rater && x.about() == about && x.at >= r.at) {
            return Took::Duplicate;
        }
        self.held.retain(|k, (x, _)| !(*k != key && k.1 == rater && x.about() == about));
        if !self.held.contains_key(&key) {
            let about_them: Vec<(&(DealId, KeyId), u64)> = self.held.iter().filter(|(_, (x, _))| x.about() == about).map(|(k, (x, _))| (k, x.at)).collect();
            if about_them.len() >= MAX_RATINGS_ABOUT_ONE {
                let victim = about_them.iter().filter(|(k, _)| !keep_first(&k.1)).min_by_key(|(_, at)| *at).map(|(k, at)| (**k, *at));
                match victim {
                    Some((v, at)) if at < r.at || keep_first(&rater) => {
                        self.held.remove(&v);
                    }
                    _ => return Took::Rejected("full"),
                }
            }
        }
        if !self.held.contains_key(&key) && self.held.len() >= MAX_RATINGS {
            self.prune(now);
            if self.held.len() >= MAX_RATINGS {
                if !keep_first(&r.rater_id()) {
                    return Took::Rejected("full");
                }
                let victim = self.held.iter().filter(|(_, (x, _))| !keep_first(&x.rater_id())).min_by_key(|(_, (x, _))| x.at).map(|(k, _)| *k);
                match victim {
                    Some(v) => {
                        self.held.remove(&v);
                    }
                    None => return Took::Rejected("full"),
                }
            }
        }
        self.held.insert(key, (r, hops));
        Took::Kept
    }

    pub fn prune(&mut self, now: u64) {
        self.held.retain(|_, (r, _)| r.expires_at() > now);
    }

    /// Forgets ratings by someone you've blocked.
    pub fn remove_rater(&mut self, who: &KeyId) {
        self.held.retain(|(_, rater), _| rater != who);
    }

    /// `who`'s reputation. Each person who rated them counts once (their
    /// newest rating of any deal with them); `trusted` says who you trust;
    /// `hidden` ratings (from people you've blocked) don't count.
    pub fn reputation(&self, who: &KeyId, trusted: impl Fn(&KeyId) -> bool, hidden: impl Fn(&KeyId) -> bool) -> Reputation {
        let mut newest: HashMap<KeyId, &Rating> = HashMap::new();
        for (r, _) in self.held.values() {
            if r.about() != *who || r.rater_id() == *who || hidden(&r.rater_id()) {
                continue;
            }
            let e = newest.entry(r.rater_id()).or_insert(r);
            if r.at > e.at {
                *e = r;
            }
        }
        let mut rep = Reputation::default();
        let mut notes: Vec<(bool, String, u64, KeyId)> = Vec::new();
        for (rater, r) in &newest {
            let t = trusted(rater);
            if r.good {
                rep.good += 1;
                rep.good_trusted += t as u32;
            } else {
                rep.bad += 1;
                rep.bad_trusted += t as u32;
            }
            if !r.note.is_empty() {
                notes.push((r.good, r.note.clone(), r.at, *rater));
            }
        }
        // Notes from people you trust first, then the newest.
        notes.sort_by_key(|n| (!trusted(&n.3), std::cmp::Reverse(n.2)));
        notes.truncate(5);
        rep.notes = notes;
        rep
    }

    pub fn export(&self) -> Vec<(Rating, u8)> {
        self.held.values().cloned().collect()
    }

    /// Puts back saved ratings (checked again on the way in).
    pub fn import(&mut self, saved: Vec<(Rating, u8)>, pow_bits: u8, now: u64) -> usize {
        let mut n = 0;
        for (r, hops) in saved {
            if r.verify(pow_bits).is_ok() && self.take(r, hops, now, |_| true) == Took::Kept {
                n += 1;
            }
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> Identity {
        Identity::generate(KeyKind::Human, 0)
    }

    fn deal(buyer: &Identity, seller: &Identity, at: u64) -> Deal {
        let salt = [7u8; 16];
        let offer = DealOffer::create(buyer, [1; 32], seller.id(), "$850, pick up Saturday", &salt, at).unwrap();
        offer.verify().unwrap();
        assert!(offer.is_for_terms("$850, pick up Saturday", &salt));
        assert!(!offer.is_for_terms("$85, pick up Saturday", &salt), "the terms can't be swapped after");
        Deal::accept(seller, offer, at + 60).unwrap()
    }

    #[test]
    fn an_offer_becomes_a_deal_only_when_the_seller_signs() {
        let (buyer, seller, other) = (me(), me(), me());
        let d = deal(&buyer, &seller, 1_000);
        d.verify().unwrap();
        assert_eq!(d.other(&buyer.id()), Some(seller.id()));
        assert_eq!(d.other(&other.id()), None);

        // Someone else can't accept an offer made to the seller.
        let offer = DealOffer::create(&buyer, [2; 32], seller.id(), "$10", &[0; 16], 1_000).unwrap();
        assert!(Deal::accept(&other, offer.clone(), 1_100).is_err());
        // Nor graft their signature onto it.
        let mut forged = Deal::accept(&seller, offer, 1_100).unwrap();
        forged.seller = other.public().clone();
        assert!(forged.verify().is_err());
        // And buyers can't offer on their own listing.
        assert!(DealOffer::create(&seller, [3; 32], seller.id(), "$1", &[0; 16], 1_000).is_err());
    }

    #[test]
    fn only_the_two_people_in_a_deal_can_rate_it_and_each_counts_once() {
        let (buyer, seller, stranger) = (me(), me(), me());
        let d = deal(&buyer, &seller, 1_000);
        let r = Rating::create(&buyer, d.clone(), true, "Exactly as described", 2_000, 2).unwrap();
        r.verify(2).unwrap();
        assert_eq!(r.about(), seller.id());
        assert!(Rating::create(&stranger, d.clone(), false, "", 2_000, 0).is_err());
        let mut forged = r.clone();
        forged.good = false;
        assert!(forged.verify(0).is_err());

        let mut rs = Ratings::default();
        assert_eq!(rs.take(r.clone(), 1, 2_000, |_| false), Took::Kept);
        assert_eq!(rs.take(r.clone(), 1, 2_000, |_| false), Took::Duplicate);
        // A second deal with the same buyer doesn't count them twice.
        let d2 = deal(&buyer, &seller, 3_000);
        rs.take(Rating::create(&buyer, d2, true, "", 4_000, 0).unwrap(), 1, 4_000, |_| false);
        let rep = rs.reputation(&seller.id(), |_| false, |_| false);
        assert_eq!((rep.good, rep.bad), (1, 0));
        assert!(rep.notes.is_empty(), "only their newest word counts, and it has no note");

        // Changing your mind: the newest word counts.
        let r3 = Rating::create(&buyer, d, false, "Never showed up", 5_000, 0).unwrap();
        rs.take(r3, 1, 5_000, |_| false);
        let rep = rs.reputation(&seller.id(), |k| *k == buyer.id(), |_| false);
        assert_eq!((rep.good, rep.bad, rep.bad_trusted), (0, 1, 1));
        // Blocking the rater takes their word away.
        assert_eq!(rs.reputation(&seller.id(), |_| false, |k| *k == buyer.id()).bad, 0);
    }

    #[test]
    fn a_crowd_of_made_up_accounts_cant_push_real_ratings_out() {
        let seller = me();
        let friend = me();
        let mut rs = Ratings::default();
        let trusted = |k: &KeyId| *k == friend.id();
        rs.take(Rating::create(&friend, deal(&friend, &seller, 100), true, "Great trade", 200, 0).unwrap(), 0, 200, trusted);
        for i in 0..MAX_RATINGS_ABOUT_ONE + 20 {
            let fake = me();
            let at = 1_000 + i as u64;
            assert_ne!(rs.take(Rating::create(&fake, deal(&fake, &seller, at), false, "Scam", at, 0).unwrap(), 1, at, trusted), Took::Rejected("from the future"));
        }
        assert!(rs.len() <= MAX_RATINGS_ABOUT_ONE, "capped per person");
        let rep = rs.reputation(&seller.id(), trusted, |_| false);
        assert_eq!(rep.good_trusted, 1, "the friend's word stays");
        assert_eq!(rep.notes[0].1, "Great trade", "and is shown first");
    }

    #[test]
    fn the_seller_rates_the_buyer_too() {
        let (buyer, seller) = (me(), me());
        let d = deal(&buyer, &seller, 1_000);
        let mut rs = Ratings::default();
        rs.take(Rating::create(&seller, d, true, "Paid on time", 2_000, 0).unwrap(), 0, 2_000, |_| true);
        assert_eq!(rs.reputation(&buyer.id(), |_| false, |_| false).good, 1);
        assert_eq!(rs.reputation(&seller.id(), |_| false, |_| false).good, 0);
    }

    #[test]
    fn ratings_fade_after_a_year_and_come_back_checked() {
        let (buyer, seller) = (me(), me());
        let d = deal(&buyer, &seller, 1_000);
        let r = Rating::create(&buyer, d, true, "", 2_000, 0).unwrap();
        let mut rs = Ratings::default();
        rs.take(r.clone(), 0, 2_000, |_| true);
        let mut saved = rs.export();
        let mut forged = saved[0].clone();
        forged.0.good = false;
        forged.0.at += 1;
        saved.push(forged);
        let mut back = Ratings::default();
        assert_eq!(back.import(saved, 0, 3_000), 1);
        back.prune(2_000 + RATING_LIFETIME_SECS + 1);
        assert!(back.is_empty());
    }
}
