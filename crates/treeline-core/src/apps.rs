//! Apps for sale: a marketplace listing that comes with an Android app.
//!
//! The listing itself is an ordinary [`Listing`] (screenshots as its photos,
//! a name, a price, a description). [`AppDetails`] adds what Shield read
//! out of the app on the seller's device: its package, version, signing
//! certificate, the exact file (by SHA-256), and every permission it asks
//! for, each with the seller's reason, plus how to install and use it.
//! The seller signs the details together with the listing.
//!
//! The app file itself travels **locked** (encrypted with a key only the
//! seller has), like a big video. When the seller accepts a deal, the key
//! goes privately to the buyer. The buyer's device unlocks it, and Shield
//! checks it again there: it must be byte for byte the file in the
//! listing, from the same signer, asking for the same permissions.

use ed25519_dalek::Signature;
use serde::{Deserialize, Serialize};

use crate::identity::verifying_key;
use crate::market::{Listing, ListingId};
use crate::post::{is_bidi_control, MediaKind, MediaRef};
use crate::{Error, Result};

const APP_DOMAIN: &[u8] = b"treeline/app-details/v1";

/// The largest app (before locking): leaves room for the lock within what
/// the mesh carries for one file.
pub const MAX_APP_BYTES: u32 = 60 * 1024 * 1024;
pub const REASON_MIN_CHARS: usize = 3;
pub const REASON_MAX_CHARS: usize = 300;
pub const INSTRUCTIONS_MAX_CHARS: usize = 3_000;
pub const MAX_APP_PERMISSIONS: usize = 150;

/// What a seller's app is, and what it may do (with their reasons).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppDetails {
    pub listing: ListingId,
    pub package: String,
    pub version_name: String,
    pub version_code: u64,
    pub min_sdk: Option<u32>,
    pub target_sdk: Option<u32>,
    pub cert_sha256: [u8; 32],
    /// The app file before locking.
    pub apk_sha256: [u8; 32],
    pub apk_size: u32,
    /// The locked file as it travels (kind `LockedApp`).
    pub locked: MediaRef,
    /// Every permission the app asks for, with the seller's reason.
    pub permissions: Vec<(String, String)>,
    /// How to install it, set it up and use it.
    pub instructions: String,
}

fn plain(s: &str, newlines: bool) -> bool {
    !s.chars().any(|c| (c.is_control() && !(newlines && c == '\n')) || is_bidi_control(c))
}

impl AppDetails {
    pub fn validate(&self) -> Result<()> {
        let pkg_ok = self.package.len() <= 150
            && self.package.split('.').count() >= 2
            && self.package.split('.').all(|s| s.chars().next().is_some_and(|f| f.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        if !pkg_ok {
            return Err(Error::Limit("not a valid app package name"));
        }
        if self.version_name.chars().count() > 40 || !plain(&self.version_name, false) {
            return Err(Error::Limit("version name too long"));
        }
        if self.apk_size == 0 || self.apk_size > MAX_APP_BYTES {
            return Err(Error::Limit("apps can be up to 60 MB"));
        }
        if self.locked.kind != MediaKind::LockedApp || self.locked.size <= self.apk_size || self.locked.size > self.apk_size + 1024 {
            return Err(Error::Limit("the locked app doesn't match the app"));
        }
        if self.permissions.len() > MAX_APP_PERMISSIONS {
            return Err(Error::Limit("too many permissions"));
        }
        for (i, (p, why)) in self.permissions.iter().enumerate() {
            if p.is_empty() || p.len() > 200 || !p.chars().all(|c| c.is_ascii_graphic()) {
                return Err(Error::Limit("a strangely named permission"));
            }
            if self.permissions[..i].iter().any(|(q, _)| q == p) {
                return Err(Error::Limit("a permission listed twice"));
            }
            let n = why.trim().chars().count();
            if !(REASON_MIN_CHARS..=REASON_MAX_CHARS).contains(&n) || !plain(why, false) {
                return Err(Error::Limit("every permission needs a reason (3-300 characters)"));
            }
        }
        let n = self.instructions.trim().chars().count();
        if n == 0 || n > INSTRUCTIONS_MAX_CHARS || !plain(&self.instructions, true) {
            return Err(Error::Limit("say how to install and use it (up to 3,000 characters)"));
        }
        Ok(())
    }
}

/// A listing with an app, both signed by the seller.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppListing {
    pub listing: Listing,
    pub app: AppDetails,
    /// The seller's signature over the app details.
    pub sig: Signature,
}

fn app_bytes(app: &AppDetails) -> Result<[u8; 32]> {
    let b = postcard::to_allocvec(app)?;
    Ok(crate::sha256(&[APP_DOMAIN, &b]))
}

impl AppListing {
    /// Signs `app` (its listing id is filled in) to go with `listing`.
    pub fn sign(seller: &crate::identity::Identity, listing: Listing, mut app: AppDetails) -> Result<Self> {
        if listing.seller() != seller.id() {
            return Err(Error::Limit("only the seller can add an app"));
        }
        app.listing = listing.id();
        app.validate()?;
        let h = app_bytes(&app)?;
        Ok(AppListing { listing, app, sig: seller.sign(&h) })
    }

    pub fn verify(&self, pow_bits: u8) -> Result<()> {
        self.listing.verify(pow_bits)?;
        if self.app.listing != self.listing.id() {
            return Err(Error::Limit("the app belongs to another listing"));
        }
        self.app.validate()?;
        let h = app_bytes(&self.app)?;
        verifying_key(&self.listing.author.sign_pk)?.verify_strict(&h, &self.sig).map_err(|_| Error::BadSignature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{Identity, KeyKind};
    use crate::market::ListingBody;

    pub fn app() -> AppDetails {
        AppDetails {
            listing: [0; 32],
            package: "ca.trails.maps".into(),
            version_name: "1.4.2".into(),
            version_code: 42,
            min_sdk: Some(26),
            target_sdk: Some(35),
            cert_sha256: [5; 32],
            apk_sha256: [6; 32],
            apk_size: 1_000,
            locked: MediaRef { hash: [7; 32], kind: MediaKind::LockedApp, size: 1_044, name: None, duration_ms: None },
            permissions: vec![("android.permission.ACCESS_FINE_LOCATION".into(), "Shows where you are on the trail map".into())],
            instructions: "Open the APK, allow installing, then open Trail Maps.".into(),
        }
    }

    fn listing(s: &Identity) -> Listing {
        let body = ListingBody {
            title: "Trail Maps".into(),
            text: String::new(),
            price: "$3".into(),
            photos: vec![MediaRef::for_bytes(b"shot", MediaKind::Image, None, None)],
            wallet: None,
            display_name: None,
            seller_keys: None,
        };
        Listing::create(s, body, 1_000, 0).unwrap()
    }

    #[test]
    fn the_seller_signs_the_app_with_the_listing() {
        let s = Identity::generate(KeyKind::Human, 0);
        let a = AppListing::sign(&s, listing(&s), app()).unwrap();
        a.verify(0).unwrap();
        let mut bad = a.clone();
        bad.app.permissions.clear(); // hiding a permission after signing
        assert!(bad.verify(0).is_err());
        let other = Identity::generate(KeyKind::Human, 0);
        assert!(AppListing::sign(&other, listing(&s), app()).is_err());
    }

    #[test]
    fn every_permission_needs_a_reason() {
        let mut a = app();
        a.permissions[0].1 = "".into();
        assert!(a.validate().is_err());
        let mut a = app();
        a.permissions.push(a.permissions[0].clone());
        assert!(a.validate().is_err(), "listed twice");
        let mut a = app();
        a.instructions = " ".into();
        assert!(a.validate().is_err(), "needs instructions");
        let mut a = app();
        a.locked.kind = MediaKind::File;
        assert!(a.validate().is_err());
    }
}
