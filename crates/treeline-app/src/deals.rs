//! Your marketplace deals: offers you've made or received, and how they
//! ended. Kept on this device only, sealed with the same key as your
//! private messages (the terms you agreed are between you and the other
//! person).

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use treeline_chat::vault::{open_bytes, seal_bytes};
use treeline_core::deal::{Deal, DealOffer};
use treeline_core::identity::KeyId;

const FILE: &str = "deals.sealed";
/// Deals kept (the oldest finished ones go first).
pub const MAX_DEALS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DealStatus {
    /// Waiting for the seller's answer.
    Pending,
    /// Both agreed: the item is sold to the buyer. Final.
    Agreed,
    Declined { why: String },
    /// The buyer took the offer back before an answer.
    Withdrawn,
}

/// Where an app bought in a deal stands, on the buyer's device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppState {
    /// Agreed; waiting for the key or the locked app to arrive.
    Waiting,
    /// Unlocked and checked by Shield: ready to save and install.
    Ready,
    /// It arrived but didn't pass (why).
    Problem(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DealRec {
    pub offer: DealOffer,
    pub terms: String,
    pub salt: [u8; 16],
    /// The listing's name when the offer was made.
    pub title: String,
    /// The other person.
    pub other: KeyId,
    /// The name they said they go by (a buyer's, with their offer).
    #[serde(default)]
    pub claimed: Option<String>,
    /// True if you're the buyer.
    pub buying: bool,
    pub status: DealStatus,
    pub deal: Option<Deal>,
    /// When it last changed.
    pub at: u64,
    /// For an app: what the listing promised (kept from the offer).
    pub app: Option<treeline_core::apps::AppDetails>,
    /// For an app the buyer is getting: the key, once the seller sent it.
    pub app_key: Option<[u8; 32]>,
    pub app_state: Option<AppState>,
    /// What goes on the receipt besides the signed deal itself.
    pub receipt: ReceiptInfo,
}

/// Details for a deal's receipt, kept as they were at the time (the listing
/// may be gone later, and names can change).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ReceiptInfo {
    /// The listing's asking price when the offer was made.
    pub price: Option<String>,
    /// The cryptocurrency the listing accepted, if any.
    pub coin: Option<String>,
    /// Your name when the deal was agreed.
    pub my_name: Option<String>,
}

/// Build 34–36's record (no receipt details), still readable.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct DealRecV2 {
    offer: DealOffer,
    terms: String,
    salt: [u8; 16],
    title: String,
    other: KeyId,
    claimed: Option<String>,
    buying: bool,
    status: DealStatus,
    deal: Option<Deal>,
    at: u64,
    app: Option<treeline_core::apps::AppDetails>,
    app_key: Option<[u8; 32]>,
    app_state: Option<AppState>,
}

/// Build 33's record (no apps), still readable.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct DealRecV1 {
    offer: DealOffer,
    terms: String,
    salt: [u8; 16],
    title: String,
    other: KeyId,
    claimed: Option<String>,
    buying: bool,
    status: DealStatus,
    deal: Option<Deal>,
    at: u64,
}

const MAGIC_2: &[u8] = b"TLD2";
const MAGIC_3: &[u8] = b"TLD3";

impl DealRec {
    pub fn id(&self) -> [u8; 32] {
        self.offer.id()
    }
}

pub fn load(dir: &Path, key: &[u8; 32]) -> Vec<DealRec> {
    let Some(plain) = fs::read(dir.join(FILE)).ok().and_then(|b| open_bytes(key, &b).ok()) else { return vec![] };
    if let Some(rest) = plain.strip_prefix(MAGIC_3) {
        return postcard::from_bytes(rest).unwrap_or_default();
    }
    if let Some(rest) = plain.strip_prefix(MAGIC_2) {
        let old: Vec<DealRecV2> = postcard::from_bytes(rest).unwrap_or_default();
        return old
            .into_iter()
            .map(|d| DealRec {
                offer: d.offer,
                terms: d.terms,
                salt: d.salt,
                title: d.title,
                other: d.other,
                claimed: d.claimed,
                buying: d.buying,
                status: d.status,
                deal: d.deal,
                at: d.at,
                app: d.app,
                app_key: d.app_key,
                app_state: d.app_state,
                receipt: ReceiptInfo::default(),
            })
            .collect();
    }
    let old: Vec<DealRecV1> = postcard::from_bytes(&plain).unwrap_or_default();
    old.into_iter()
        .map(|d| DealRec {
            offer: d.offer,
            terms: d.terms,
            salt: d.salt,
            title: d.title,
            other: d.other,
            claimed: d.claimed,
            buying: d.buying,
            status: d.status,
            deal: d.deal,
            at: d.at,
            app: None,
            app_key: None,
            app_state: None,
            receipt: ReceiptInfo::default(),
        })
        .collect()
}

pub fn save(dir: &Path, key: &[u8; 32], deals: &[DealRec]) -> std::io::Result<()> {
    let mut plain = MAGIC_3.to_vec();
    plain.extend(postcard::to_allocvec(deals).map_err(std::io::Error::other)?);
    let sealed = seal_bytes(key, &plain).map_err(|e| std::io::Error::other(e.to_string()))?;
    crate::store::write_private(&dir.join(FILE), &sealed)
}

/// The seller's keys for their app listings (sealed like the deals).
const KEYS_FILE: &str = "app-keys.sealed";

pub fn load_app_keys(dir: &Path, key: &[u8; 32]) -> Vec<([u8; 32], [u8; 32])> {
    fs::read(dir.join(KEYS_FILE)).ok().and_then(|b| open_bytes(key, &b).ok()).and_then(|b| postcard::from_bytes(&b).ok()).unwrap_or_default()
}

pub fn save_app_keys(dir: &Path, key: &[u8; 32], keys: &[([u8; 32], [u8; 32])]) -> std::io::Result<()> {
    let plain = postcard::to_allocvec(keys).map_err(std::io::Error::other)?;
    let sealed = seal_bytes(key, &plain).map_err(|e| std::io::Error::other(e.to_string()))?;
    crate::store::write_private(&dir.join(KEYS_FILE), &sealed)
}

/// Keeps the list bounded: finished deals go first, oldest first.
pub fn trim(deals: &mut Vec<DealRec>) {
    while deals.len() > MAX_DEALS {
        // Declined and taken-back offers go first, then the oldest agreed
        // deals (which you might still rate, or whose app is still coming).
        let i = deals
            .iter()
            .enumerate()
            .filter(|(_, d)| d.status != DealStatus::Pending)
            .min_by_key(|(_, d)| (d.status == DealStatus::Agreed, d.at))
            .map(|(i, _)| i)
            .unwrap_or(0);
        deals.remove(i);
    }
}
