//! # treeline-core
//!
//! The shared protocol core for Treeline: a peer-to-peer, offline-first social
//! network that travels phone-to-phone over Bluetooth LE (text) and Wi-Fi Direct
//! (media). This crate has no radio code in it. It defines what goes over the
//! air and the rules every client applies, so the Android (Kotlin) and desktop
//! (Tauri) shells only have to move bytes between neighbours.
//!
//! Module map:
//! - [`identity`]: long-term keys, the human/machine flag, fingerprints and check-words
//! - [`post`]: signed public posts (story, article, voice) with media references
//! - [`pow`]: proof-of-work used to make mass posting expensive
//! - [`vouch`] and [`trust`]: in-person vouching and the local web of trust
//! - [`ratelimit`] and [`policy`]: the anti-bot relay rules
//! - [`store`]: the local, chronological, self-expiring post store
//! - [`dm`]: end-to-end encrypted direct messages (Noise XX)
//! - [`market`]: things for sale nearby (signed listings, sold/listed updates)
//! - [`deal`]: buyer and seller agreeing (signed by both), and ratings after
//! - [`wire`]: the over-the-air packet format
//! - [`node`]: ties it all together into one object a platform shell drives

pub mod alerts;
pub mod apps;
pub mod deal;
pub mod dm;
pub mod error;
pub mod flags;
pub mod identity;
pub mod jobs;
pub mod market;
pub mod node;
pub mod policy;
pub mod post;
pub mod pow;
pub mod profile;
pub mod reaction;
pub mod ratelimit;
pub mod store;
pub mod trust;
pub mod vouch;
pub mod wire;
mod wordlist;

pub use error::Error;

/// Crate-wide result type.
pub type Result<T> = core::result::Result<T, Error>;

/// SHA-256 over several byte slices, in order.
pub fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}
