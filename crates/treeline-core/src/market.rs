//! The marketplace: things for sale nearby.
//!
//! A [`Listing`] is a signed item for sale: a title, a short description, a
//! price (free text: "$40", "Free", "Trade for a bike"), one to four photos,
//! and optionally a crypto wallet address the buyer can pay to. No money
//! moves through Treeline; buyer and seller sort that out between them.
//!
//! A listing travels the mesh like a post (proof-of-work, hop limits, the
//! same blocking), lasts 30 days, and can be changed only by its seller
//! through a signed [`ListingUpdate`]: mark it sold, put it back up, take it
//! down, or renew it for another 30 days. The newest update wins everywhere.
//! A taken-down listing is remembered (hidden) until it would have expired,
//! so an old copy still travelling can't bring it back.

use std::collections::HashMap;

use ed25519_dalek::Signature;
use serde::{Deserialize, Serialize};

use crate::identity::{verifying_key, Identity, KeyId, KeyKind, PublicIdentity};
use crate::post::{is_bidi_control, MediaKind, MediaRef, MAX_MEDIA_BYTES};
use crate::pow::leading_zero_bits;
use crate::{Error, Result};

const LISTING_DOMAIN: &[u8] = b"treeline/listing/v1";
const UPDATE_DOMAIN: &[u8] = b"treeline/listing-update/v1";

/// How long a listing stays up before it needs renewing.
pub const LISTING_LIFETIME_SECS: u64 = 30 * 24 * 3600;
pub const LISTING_TITLE_MAX_CHARS: usize = 80;
pub const LISTING_TEXT_MAX_CHARS: usize = 1_000;
pub const PRICE_MAX_CHARS: usize = 24;
pub const MAX_LISTING_PHOTOS: usize = 4;
pub const COIN_MAX_CHARS: usize = 20;
pub const WALLET_MIN_CHARS: usize = 10;
pub const WALLET_MAX_CHARS: usize = 150;
/// The seller's chat keys, so a buyer can message them (bytes, postcard).
pub const MAX_SELLER_KEYS_BYTES: usize = 512;
/// Listings one seller can have up at once, enforced by every phone.
pub const MAX_LISTINGS_PER_SELLER: usize = 20;
/// Listings a phone keeps (all sellers together).
pub const MAX_LISTINGS: usize = 3_000;
/// Updates kept for listings that haven't arrived yet.
const MAX_EARLY_UPDATES: usize = 512;
/// Clock drift allowed between phones.
const CLOCK_SLACK_SECS: u64 = 300;

pub type ListingId = [u8; 32];

/// Where a buyer can pay, if the seller wants to take crypto.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wallet {
    /// What it is, in the seller's words: "Bitcoin", "ETH", "Monero".
    pub coin: String,
    /// The address (or payment link) exactly as the seller's wallet gave it.
    pub address: String,
}

/// What the seller wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListingBody {
    pub title: String,
    pub text: String,
    pub price: String,
    pub photos: Vec<MediaRef>,
    pub wallet: Option<Wallet>,
    /// The name the seller goes by (like a post's display name).
    pub display_name: Option<String>,
    /// The seller's chat keys (postcard bytes), so buyers can message them.
    /// Checked by the chat layer: they must belong to the seller.
    pub seller_keys: Option<Vec<u8>>,
}

pub(crate) fn plain(s: &str) -> bool {
    !s.chars().any(|c| (c.is_control() && c != '\n') || is_bidi_control(c))
}

pub(crate) fn one_line(s: &str, max: usize) -> bool {
    let n = s.chars().count();
    n > 0 && n <= max && s.trim() == s && !s.contains('\n') && plain(s)
}

impl Wallet {
    pub fn validate(&self) -> Result<()> {
        if !one_line(&self.coin, COIN_MAX_CHARS) {
            return Err(Error::Limit("say which coin in 1-20 plain characters"));
        }
        let n = self.address.len();
        // Addresses and payment links are plain ASCII; nothing that could
        // hide or change what the buyer sees.
        let ok = |c: char| c.is_ascii_alphanumeric() || ":?=&._-/@+%".contains(c);
        if !(WALLET_MIN_CHARS..=WALLET_MAX_CHARS).contains(&n) || !self.address.chars().all(ok) {
            return Err(Error::Limit("that doesn't look like a wallet address"));
        }
        // Payment links (bitcoin:…, lightning:…) are fine; web links aren't:
        // a QR code that opens a website is how payment pages get faked.
        let lower = self.address.to_ascii_lowercase();
        if lower.contains("//") || lower.starts_with("www.") || lower.starts_with("http") {
            return Err(Error::Limit("put the wallet address itself, not a web link"));
        }
        Ok(())
    }
}

impl ListingBody {
    pub fn validate(&self) -> Result<()> {
        if !one_line(&self.title, LISTING_TITLE_MAX_CHARS) {
            return Err(Error::Limit("give it a name of 1-80 characters"));
        }
        if self.text.chars().count() > LISTING_TEXT_MAX_CHARS || !plain(&self.text) {
            return Err(Error::Limit("the description can be up to 1,000 characters"));
        }
        if !one_line(&self.price, PRICE_MAX_CHARS) {
            return Err(Error::Limit("give a price of 1-24 characters (\"$40\", \"Free\", \"Trade\")"));
        }
        // Things for sale need a photo (the app asks before posting); job
        // posts may have none. Up to 4 either way.
        if self.photos.len() > MAX_LISTING_PHOTOS {
            return Err(Error::Limit("up to 4 photos"));
        }
        for p in &self.photos {
            if p.kind != MediaKind::Image || p.size > MAX_MEDIA_BYTES {
                return Err(Error::Limit("listing photos must be pictures"));
            }
        }
        if self.photos.iter().enumerate().any(|(i, p)| self.photos[..i].iter().any(|q| q.hash == p.hash)) {
            return Err(Error::Limit("the same photo twice"));
        }
        if let Some(w) = &self.wallet {
            w.validate()?;
        }
        if let Some(n) = &self.display_name
            && !one_line(n, crate::post::DISPLAY_NAME_MAX_CHARS)
        {
            return Err(Error::Limit("display name must be 1-32 plain characters"));
        }
        if self.seller_keys.as_ref().is_some_and(|k| k.len() > MAX_SELLER_KEYS_BYTES) {
            return Err(Error::Limit("seller keys too large"));
        }
        Ok(())
    }
}

/// A signed item for sale.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    pub author: PublicIdentity,
    pub created_at: u64,
    pub expires_at: u64,
    pub body: ListingBody,
    pub nonce: u64,
    pub sig: Signature,
}

fn listing_work(author: &PublicIdentity, created_at: u64, expires_at: u64, body: &ListingBody, nonce: u64) -> Result<[u8; 32]> {
    let b = postcard::to_allocvec(&(author, created_at, expires_at, body))?;
    Ok(crate::sha256(&[LISTING_DOMAIN, &b, &nonce.to_le_bytes()]))
}

impl Listing {
    /// Writes, mines and signs a listing that lasts 30 days.
    pub fn create(seller: &Identity, body: ListingBody, now: u64, pow_bits: u8) -> Result<Self> {
        if seller.kind() != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        body.validate()?;
        let expires_at = now + LISTING_LIFETIME_SECS;
        let mut nonce: u64 = rand::random();
        let h = loop {
            let h = listing_work(seller.public(), now, expires_at, &body, nonce)?;
            if leading_zero_bits(&h) >= pow_bits {
                break h;
            }
            nonce = nonce.wrapping_add(1);
        };
        Ok(Listing { author: seller.public().clone(), created_at: now, expires_at, body, nonce, sig: seller.sign(&h) })
    }

    pub fn id(&self) -> ListingId {
        listing_work(&self.author, self.created_at, self.expires_at, &self.body, self.nonce).unwrap_or([0; 32])
    }

    pub fn seller(&self) -> KeyId {
        self.author.sign_pk
    }

    pub fn verify(&self, pow_bits: u8) -> Result<()> {
        self.author.verify()?;
        if self.author.kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        if self.expires_at <= self.created_at || self.expires_at - self.created_at > LISTING_LIFETIME_SECS {
            return Err(Error::Limit("a listing lasts up to 30 days"));
        }
        self.body.validate()?;
        let h = listing_work(&self.author, self.created_at, self.expires_at, &self.body, self.nonce)?;
        let have = leading_zero_bits(&h);
        if have < pow_bits {
            return Err(Error::InsufficientWork { have, need: pow_bits });
        }
        verifying_key(&self.author.sign_pk)?.verify_strict(&h, &self.sig).map_err(|_| Error::BadSignature)
    }
}

/// Where a listing stands, as its seller last said.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ListingStatus {
    /// For sale (also: put back up after being marked sold).
    Listed,
    Sold,
    /// Taken down by the seller: hidden everywhere.
    Removed,
}

/// The seller changing a listing: its status, and when it now expires
/// (later than before when they renew).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListingUpdate {
    pub listing: ListingId,
    pub author: PublicIdentity,
    pub at: u64,
    pub status: ListingStatus,
    pub expires_at: u64,
    /// The seller's current chat keys (they change every week or so).
    pub seller_keys: Option<Vec<u8>>,
    pub sig: Signature,
}

fn update_bytes(listing: &ListingId, author: &PublicIdentity, at: u64, status: ListingStatus, expires_at: u64, keys: &Option<Vec<u8>>) -> Result<[u8; 32]> {
    let b = postcard::to_allocvec(&(listing, author, at, status, expires_at, keys))?;
    Ok(crate::sha256(&[UPDATE_DOMAIN, &b]))
}

impl ListingUpdate {
    pub fn create(seller: &Identity, listing: ListingId, status: ListingStatus, expires_at: u64, seller_keys: Option<Vec<u8>>, now: u64) -> Result<Self> {
        if seller_keys.as_ref().is_some_and(|k| k.len() > MAX_SELLER_KEYS_BYTES) {
            return Err(Error::Limit("seller keys too large"));
        }
        let h = update_bytes(&listing, seller.public(), now, status, expires_at, &seller_keys)?;
        Ok(ListingUpdate { listing, author: seller.public().clone(), at: now, status, expires_at, seller_keys, sig: seller.sign(&h) })
    }

    pub fn id(&self) -> [u8; 32] {
        update_bytes(&self.listing, &self.author, self.at, self.status, self.expires_at, &self.seller_keys).unwrap_or([0; 32])
    }

    pub fn verify(&self) -> Result<()> {
        self.author.verify()?;
        if self.expires_at <= self.at || self.expires_at - self.at > LISTING_LIFETIME_SECS + CLOCK_SLACK_SECS {
            return Err(Error::Limit("a listing lasts up to 30 days"));
        }
        if self.seller_keys.as_ref().is_some_and(|k| k.len() > MAX_SELLER_KEYS_BYTES) {
            return Err(Error::Limit("seller keys too large"));
        }
        let h = self.id();
        verifying_key(&self.author.sign_pk)?.verify_strict(&h, &self.sig).map_err(|_| Error::BadSignature)
    }
}

/// One listing as this phone holds it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Held {
    pub listing: Listing,
    pub update: Option<ListingUpdate>,
    /// Relays it took to get here (0: our own).
    pub hops: u8,
    pub received_at: u64,
}

impl Held {
    pub fn status(&self) -> ListingStatus {
        self.update.as_ref().map(|u| u.status).unwrap_or(ListingStatus::Listed)
    }

    pub fn expires_at(&self) -> u64 {
        self.update.as_ref().map(|u| u.expires_at).unwrap_or(self.listing.expires_at)
    }

    /// Up (listed or sold) and not expired.
    pub fn showing(&self, now: u64) -> bool {
        self.status() != ListingStatus::Removed && self.expires_at() > now
    }

    /// When this phone lets go of it.
    pub fn kept_until(&self) -> u64 {
        if self.hops == 0 && self.status() != ListingStatus::Removed {
            self.expires_at() + LISTING_LIFETIME_SECS
        } else {
            self.expires_at()
        }
    }

    /// The newest chat keys the seller has sent along.
    pub fn seller_keys(&self) -> Option<&Vec<u8>> {
        self.update.as_ref().and_then(|u| u.seller_keys.as_ref()).or(self.listing.body.seller_keys.as_ref())
    }
}

/// What happened to an incoming listing or update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Took {
    /// New (or newer): keep and pass on.
    Kept,
    /// Already had it, or older than what we have.
    Duplicate,
    /// Arrived before its listing: kept aside, not passed on.
    Early,
    Rejected(&'static str),
}

/// All the listings this phone holds.
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Market {
    held: HashMap<ListingId, Held>,
    #[serde(skip)]
    early: HashMap<ListingId, ListingUpdate>,
    /// The app (and the seller's signature over it) for listings that sell one.
    #[serde(skip)]
    apps: HashMap<ListingId, (crate::apps::AppDetails, ed25519_dalek::Signature)>,
    /// The job details (and the poster's signature) for listings that offer work.
    #[serde(skip)]
    jobs: HashMap<ListingId, (crate::jobs::JobDetails, ed25519_dalek::Signature)>,
}

impl Market {
    pub fn get(&self, id: &ListingId) -> Option<&Held> {
        self.held.get(id)
    }

    pub fn all(&self) -> impl Iterator<Item = &Held> {
        self.held.values()
    }

    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// The app a listing sells, if it sells one.
    pub fn app(&self, id: &ListingId) -> Option<&crate::apps::AppDetails> {
        self.apps.get(id).map(|(a, _)| a)
    }

    /// A listing with its app, as it travels.
    pub fn app_listing(&self, id: &ListingId) -> Option<crate::apps::AppListing> {
        let h = self.held.get(id)?;
        let (app, sig) = self.apps.get(id)?;
        Some(crate::apps::AppListing { listing: h.listing.clone(), app: app.clone(), sig: *sig })
    }

    /// Takes in a listing with an app (already verified).
    pub fn take_app_listing(&mut self, a: crate::apps::AppListing, hops: u8, now: u64, keep_first: impl Fn(&KeyId) -> bool) -> Took {
        let id = a.listing.id();
        if self.jobs.contains_key(&id) {
            return Took::Rejected("a listing is a job or an app, not both");
        }
        let took = self.take_listing(a.listing, hops, now, keep_first);
        if took == Took::Kept || (took == Took::Duplicate && self.held.contains_key(&id) && !self.apps.contains_key(&id)) {
            self.apps.insert(id, (a.app, a.sig));
            return Took::Kept;
        }
        took
    }

    /// Saved apps (checked again on the way back in, see [`Market::import_apps`]).
    pub fn export_apps(&self) -> Vec<crate::apps::AppListing> {
        self.apps.keys().filter_map(|id| self.app_listing(id)).collect()
    }

    pub fn import_apps(&mut self, saved: Vec<crate::apps::AppListing>, pow_bits: u8) -> usize {
        let mut n = 0;
        for a in saved {
            let id = a.listing.id();
            if self.held.contains_key(&id) && a.verify(pow_bits).is_ok() {
                self.apps.insert(id, (a.app, a.sig));
                n += 1;
            }
        }
        n
    }

    /// The job a listing offers, if it's a job post.
    pub fn job(&self, id: &ListingId) -> Option<&crate::jobs::JobDetails> {
        self.jobs.get(id).map(|(j, _)| j)
    }

    /// A listing with its job details, as it travels.
    pub fn job_listing(&self, id: &ListingId) -> Option<crate::jobs::JobListing> {
        let h = self.held.get(id)?;
        let (job, sig) = self.jobs.get(id)?;
        Some(crate::jobs::JobListing { listing: h.listing.clone(), job: job.clone(), sig: *sig })
    }

    /// Takes in a job post (already verified).
    pub fn take_job_listing(&mut self, j: crate::jobs::JobListing, hops: u8, now: u64, keep_first: impl Fn(&KeyId) -> bool) -> Took {
        let id = j.listing.id();
        if self.apps.contains_key(&id) {
            return Took::Rejected("a listing is a job or an app, not both");
        }
        let took = self.take_listing(j.listing, hops, now, keep_first);
        if took == Took::Kept || (took == Took::Duplicate && self.held.contains_key(&id) && !self.jobs.contains_key(&id)) {
            self.jobs.insert(id, (j.job, j.sig));
            return Took::Kept;
        }
        took
    }

    pub fn export_jobs(&self) -> Vec<crate::jobs::JobListing> {
        self.jobs.keys().filter_map(|id| self.job_listing(id)).collect()
    }

    pub fn import_jobs(&mut self, saved: Vec<crate::jobs::JobListing>, pow_bits: u8) -> usize {
        let mut n = 0;
        for j in saved {
            let id = j.listing.id();
            if self.held.contains_key(&id) && j.verify(pow_bits).is_ok() {
                self.jobs.insert(id, (j.job, j.sig));
                n += 1;
            }
        }
        n
    }

    /// Listings `seller` has up right now.
    pub fn up_by(&self, seller: &KeyId, now: u64) -> usize {
        self.held.values().filter(|h| h.listing.seller() == *seller && h.showing(now)).count()
    }

    /// Takes in a listing that has already been verified. `keep_first`
    /// decides who stays when the phone is full (people you trust).
    pub fn take_listing(&mut self, listing: Listing, hops: u8, now: u64, keep_first: impl Fn(&KeyId) -> bool) -> Took {
        let id = listing.id();
        if self.held.contains_key(&id) {
            return Took::Duplicate;
        }
        if listing.expires_at <= now {
            return Took::Rejected("expired");
        }
        if listing.created_at > now + CLOCK_SLACK_SECS {
            return Took::Rejected("from the future");
        }
        let seller = listing.seller();
        if self.up_by(&seller, now) >= MAX_LISTINGS_PER_SELLER {
            return Took::Rejected("that seller has too many listings up");
        }
        if self.held.len() >= MAX_LISTINGS {
            self.prune(now);
        }
        if self.held.len() >= MAX_LISTINGS {
            // Full: a stranger's oldest listing makes way, never for a stranger.
            if !keep_first(&seller) {
                return Took::Rejected("full");
            }
            let victim = self
                .held
                .iter()
                .filter(|(_, h)| h.hops > 0 && !keep_first(&h.listing.seller()))
                .min_by_key(|(_, h)| h.listing.created_at)
                .map(|(k, _)| *k);
            match victim {
                Some(v) => {
                    self.held.remove(&v);
                }
                None => return Took::Rejected("full"),
            }
        }
        let mut held = Held { listing, update: None, hops, received_at: now };
        if let Some(u) = self.early.remove(&id)
            && u.author.sign_pk == seller
            && u.at + CLOCK_SLACK_SECS >= held.listing.created_at
        {
            held.update = Some(u);
        }
        self.held.insert(id, held);
        Took::Kept
    }

    /// Takes in an update that has already been verified.
    pub fn take_update(&mut self, u: ListingUpdate, now: u64) -> Took {
        if u.expires_at <= now && u.status != ListingStatus::Removed {
            return Took::Rejected("expired");
        }
        if u.at > now + CLOCK_SLACK_SECS {
            return Took::Rejected("from the future");
        }
        let Some(h) = self.held.get(&u.listing) else {
            if self.early.len() >= MAX_EARLY_UPDATES {
                let oldest = self.early.iter().min_by_key(|(_, x)| x.at).map(|(k, _)| *k);
                if let Some(k) = oldest {
                    self.early.remove(&k);
                }
            }
            let newer = self.early.get(&u.listing).is_none_or(|old| u.at > old.at);
            if newer {
                self.early.insert(u.listing, u);
            }
            return Took::Early;
        };
        if u.author.sign_pk != h.listing.seller() {
            return Took::Rejected("only the seller can change a listing");
        }
        if u.at + CLOCK_SLACK_SECS < h.listing.created_at {
            return Took::Rejected("older than the listing");
        }
        if h.update.as_ref().is_some_and(|old| u.at <= old.at) {
            return Took::Duplicate;
        }
        // Putting a listing back up can't get round the per-seller limit.
        let reviving = !h.showing(now) && u.status != ListingStatus::Removed;
        let seller = h.listing.seller();
        if reviving && self.up_by(&seller, now) >= MAX_LISTINGS_PER_SELLER {
            return Took::Rejected("that seller has too many listings up");
        }
        if let Some(h) = self.held.get_mut(&u.listing) {
            h.update = Some(u);
        }
        Took::Kept
    }

    /// Drops listings that have run out (taken-down ones too, once they
    /// would have run out anyway). Your own run-out listings stay a further
    /// 30 days, hidden from everyone, so you can renew them.
    pub fn prune(&mut self, now: u64) -> usize {
        let before = self.held.len();
        self.held.retain(|_, h| h.kept_until() > now);
        self.early.retain(|_, u| u.expires_at > now);
        let held = &self.held;
        self.apps.retain(|id, _| held.contains_key(id));
        self.jobs.retain(|id, _| held.contains_key(id));
        before - self.held.len()
    }

    /// Forgets everything from someone you've blocked.
    pub fn remove_seller(&mut self, who: &KeyId) {
        self.held.retain(|_, h| h.listing.seller() != *who);
        let held = &self.held;
        self.apps.retain(|id, _| held.contains_key(id));
        self.jobs.retain(|id, _| held.contains_key(id));
    }

    /// For saving: everything held.
    pub fn export(&self) -> Vec<Held> {
        self.held.values().cloned().collect()
    }

    /// Restores saved listings (checked again on the way in).
    pub fn import(&mut self, saved: Vec<Held>, pow_bits: u8, now: u64) -> usize {
        let mut n = 0;
        for h in saved {
            if h.listing.verify(pow_bits).is_err() || h.update.as_ref().is_some_and(|u| u.verify().is_err()) {
                continue;
            }
            let id = h.listing.id();
            if h.update.as_ref().is_some_and(|u| u.listing != id || u.author.sign_pk != h.listing.seller()) {
                continue;
            }
            if h.kept_until() <= now || self.held.contains_key(&id) || self.held.len() >= MAX_LISTINGS {
                continue;
            }
            self.held.insert(id, h);
            n += 1;
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::post::MediaKind;

    fn me() -> Identity {
        Identity::generate(KeyKind::Human, 0)
    }

    fn body(title: &str) -> ListingBody {
        ListingBody {
            title: title.into(),
            text: "Barely used, pick up downtown.".into(),
            price: "$40".into(),
            photos: vec![MediaRef::for_bytes(title.as_bytes(), MediaKind::Image, None, None)],
            wallet: Some(Wallet { coin: "Bitcoin".into(), address: "bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh".into() }),
            display_name: Some("Jeff".into()),
            seller_keys: None,
        }
    }

    #[test]
    fn a_listing_signs_and_verifies_and_tampering_breaks_it() {
        let s = me();
        let l = Listing::create(&s, body("Canoe paddle"), 1_000, 4).unwrap();
        l.verify(4).unwrap();
        assert_eq!(l.expires_at, 1_000 + LISTING_LIFETIME_SECS);
        let mut bad = l.clone();
        bad.body.price = "$4".into();
        assert!(bad.verify(4).is_err());
        let mut long = l.clone();
        long.expires_at += 3600;
        assert!(long.verify(0).is_err());
    }

    #[test]
    fn what_a_listing_may_hold() {
        let mut b = body("Snowshoes");
        b.validate().unwrap();
        b.photos.clear();
        b.validate().unwrap(); // job posts may have none; the app asks for one on things for sale
        b.photos = vec![body("x").photos[0].clone(); 5];
        assert!(b.validate().is_err(), "at most 4");
        let mut b = body("Snowshoes");
        b.photos[0].kind = MediaKind::Video;
        assert!(b.validate().is_err(), "photos only");
        let mut b = body("Snowshoes");
        b.price = String::new();
        assert!(b.validate().is_err(), "needs a price");
        let mut b = body("Snowshoes");
        b.wallet = Some(Wallet { coin: "BTC".into(), address: "bc1q\u{202E}evil".into() });
        assert!(b.validate().is_err(), "addresses are plain ASCII");
        let mut b = body("Snowshoes");
        b.wallet = Some(Wallet { coin: "ETH".into(), address: "ethereum:0x52908400098527886E0F7030069857D2E4169EE7".into() });
        b.validate().unwrap();
        for link in ["https://pay.example.com/bc1q", "www.example.com", "bitcoin://evil.example"] {
            let mut b = body("Snowshoes");
            b.wallet = Some(Wallet { coin: "BTC".into(), address: link.into() });
            assert!(b.validate().is_err(), "a web link isn't a wallet: {link}");
        }
        let mut b = body("Snowshoes");
        b.title = "x".repeat(81);
        assert!(b.validate().is_err());
    }

    #[test]
    fn only_the_seller_can_mark_it_sold_and_the_newest_word_wins() {
        let (s, stranger) = (me(), me());
        let l = Listing::create(&s, body("Tent"), 1_000, 0).unwrap();
        let id = l.id();
        let mut m = Market::default();
        assert_eq!(m.take_listing(l.clone(), 1, 1_000, |_| false), Took::Kept);
        assert_eq!(m.take_listing(l.clone(), 1, 1_000, |_| false), Took::Duplicate);

        let fake = ListingUpdate::create(&stranger, id, ListingStatus::Sold, l.expires_at, None, 1_100).unwrap();
        fake.verify().unwrap();
        assert!(matches!(m.take_update(fake, 1_100), Took::Rejected(_)));

        let sold = ListingUpdate::create(&s, id, ListingStatus::Sold, l.expires_at, None, 1_200).unwrap();
        assert_eq!(m.take_update(sold.clone(), 1_200), Took::Kept);
        assert_eq!(m.get(&id).unwrap().status(), ListingStatus::Sold);

        let back = ListingUpdate::create(&s, id, ListingStatus::Listed, l.expires_at, None, 1_300).unwrap();
        assert_eq!(m.take_update(back, 1_300), Took::Kept);
        // The older "sold" arriving late changes nothing.
        assert_eq!(m.take_update(sold, 1_400), Took::Duplicate);
        assert_eq!(m.get(&id).unwrap().status(), ListingStatus::Listed);
    }

    #[test]
    fn renewing_keeps_it_up_and_taking_it_down_keeps_it_down() {
        let s = me();
        let l = Listing::create(&s, body("Skates"), 1_000, 0).unwrap();
        let id = l.id();
        let mut m = Market::default();
        m.take_listing(l.clone(), 0, 1_000, |_| true);
        let later = l.expires_at - 10;
        let renew = ListingUpdate::create(&s, id, ListingStatus::Listed, later + LISTING_LIFETIME_SECS, None, later).unwrap();
        renew.verify().unwrap();
        m.take_update(renew, later);
        assert!(m.get(&id).unwrap().showing(l.expires_at + 100));
        assert_eq!(m.prune(l.expires_at + 100), 0);

        let down = ListingUpdate::create(&s, id, ListingStatus::Removed, later + LISTING_LIFETIME_SECS, None, later + 5).unwrap();
        m.take_update(down, later + 5);
        assert!(!m.get(&id).unwrap().showing(later + 6));
        // An old copy still travelling doesn't bring it back.
        assert_eq!(m.take_listing(l, 3, later + 7, |_| false), Took::Duplicate);
        // Gone for good once it would have run out.
        m.prune(later + LISTING_LIFETIME_SECS + 1);
        assert!(m.get(&id).is_none());
    }

    #[test]
    fn an_update_that_beats_its_listing_waits_for_it() {
        let s = me();
        let l = Listing::create(&s, body("Kayak"), 1_000, 0).unwrap();
        let sold = ListingUpdate::create(&s, l.id(), ListingStatus::Sold, l.expires_at, None, 1_050).unwrap();
        let mut m = Market::default();
        assert_eq!(m.take_update(sold, 1_060), Took::Early);
        m.take_listing(l.clone(), 2, 1_070, |_| false);
        assert_eq!(m.get(&l.id()).unwrap().status(), ListingStatus::Sold);
    }

    #[test]
    fn one_seller_cant_flood_the_market() {
        let s = me();
        let mut m = Market::default();
        for i in 0..MAX_LISTINGS_PER_SELLER {
            let l = Listing::create(&s, body(&format!("Thing {i}")), 1_000 + i as u64, 0).unwrap();
            assert_eq!(m.take_listing(l, 1, 1_100, |_| false), Took::Kept);
        }
        let one_more = Listing::create(&s, body("Thing more"), 1_050, 0).unwrap();
        assert!(matches!(m.take_listing(one_more, 1, 1_100, |_| false), Took::Rejected(_)));
    }

    #[test]
    fn your_own_run_out_listing_waits_for_you_to_renew_it() {
        let s = me();
        let l = Listing::create(&s, body("Bike"), 1_000, 0).unwrap();
        let mut m = Market::default();
        m.take_listing(l.clone(), 0, 1_000, |_| true);
        m.take_listing(Listing::create(&me(), body("Sled"), 1_000, 0).unwrap(), 2, 1_000, |_| false);
        let after = l.expires_at + 10;
        m.prune(after);
        assert_eq!(m.len(), 1, "someone else's is gone, ours waits");
        assert!(!m.get(&l.id()).unwrap().showing(after));
        let renew = ListingUpdate::create(&s, l.id(), ListingStatus::Listed, after + LISTING_LIFETIME_SECS, None, after).unwrap();
        assert_eq!(m.take_update(renew, after), Took::Kept);
        assert!(m.get(&l.id()).unwrap().showing(after + 1));
    }

    #[test]
    fn saved_listings_come_back_checked() {
        let s = me();
        let l = Listing::create(&s, body("Axe"), 1_000, 0).unwrap();
        let mut m = Market::default();
        m.take_listing(l.clone(), 0, 1_000, |_| true);
        let mut saved = m.export();
        let mut forged = saved[0].clone();
        forged.listing.body.price = "$1".into();
        saved.push(forged);
        let mut back = Market::default();
        assert_eq!(back.import(saved, 0, 1_500), 1);
        assert_eq!(back.get(&l.id()).unwrap().listing.body.price, "$40");
    }
}
