//! Sealed envelopes: how DMs and group messages cross the mesh.
//!
//! Every private message is wrapped in an envelope that looks the same from
//! the outside whoever sent it, whoever it's for, and whether it's a DM or a
//! group message: 32 random-looking bytes, then ciphertext padded to one of a
//! few standard sizes. A phone relaying it learns none of the sender,
//! recipient, conversation, or length. Recipients find their mail by trying to
//! open each envelope, which is cheap.
//!
//! - **To a person:** HPKE (RFC 9180), base mode, DHKEM(X25519, HKDF-SHA256),
//!   HKDF-SHA256, ChaCha20-Poly1305, to the recipient's envelope key.
//! - **To a group:** a fresh key per envelope from HKDF(group outer key,
//!   random salt), with ChaCha20-Poly1305. Only current members hold the outer
//!   key, and it changes whenever membership does.
//!
//! The content inside is already end-to-end encrypted by Olm or Megolm. The
//! envelope is the second layer that hides the metadata.
//!
//! Every envelope also carries a small proof-of-work (relays can't see who
//! sent it, so they can't rate-limit by sender) and an expiry of at most 7 days.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305 as Cipher, Key, Nonce};
use hkdf::Hkdf;
use hpke::aead::ChaCha20Poly1305;
use hpke::kdf::HkdfSha256;
use hpke::kem::X25519HkdfSha256;
use hpke::{Deserializable, Kem as KemTrait, OpModeR, OpModeS, Serializable};
use rand::rngs::OsRng;
use rand::{Rng, RngCore};

/// HPKE uses rand_core 0.9; this is the OS's secure random source for it.
fn hpke_rng() -> rand_core09::UnwrapErr<rand_core09::OsRng> {
    rand_core09::UnwrapErr(rand_core09::OsRng)
}
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use treeline_core::pow::leading_zero_bits;

use crate::ChatError;

pub const ENVELOPE_POW_BITS: u8 = 16;
pub const MAX_ENVELOPE: usize = 64 * 1024;
pub const MAX_ENVELOPE_LIFETIME: u64 = 7 * 86_400;
const CLOCK_SKEW: u64 = 300;
/// Padded plaintext sizes. Everything is rounded up to one of these.
pub const BUCKETS: [usize; 6] = [512, 1_024, 2_048, 4_096, 16_384, 61_440];

const PERSONAL_INFO: &[u8] = b"treeline/envelope/personal/v1";
const GROUP_INFO: &[u8] = b"treeline/envelope/group/v1";
const ID_DOMAIN: &[u8] = b"treeline/envelope/id/v1";

type Kem = X25519HkdfSha256;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub enc: [u8; 32],
    pub ct: Vec<u8>,
    pub expires_at: u64,
    pub nonce: u64,
}

impl Envelope {
    /// Stable id for de-duplication (doesn't include the proof-of-work nonce).
    pub fn id(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(ID_DOMAIN);
        h.update(self.enc);
        h.update((self.ct.len() as u32).to_be_bytes());
        h.update(&self.ct);
        h.update(self.expires_at.to_be_bytes());
        h.finalize().into()
    }

    fn work(&self) -> u8 {
        let mut h = Sha256::new();
        h.update(self.id());
        h.update(self.nonce.to_le_bytes());
        leading_zero_bits(&h.finalize().into())
    }

    fn mine(&mut self, bits: u8) {
        self.nonce = rand::thread_rng().r#gen();
        while self.work() < bits {
            self.nonce = self.nonce.wrapping_add(1);
        }
    }

    /// What every relay checks before storing or passing an envelope on.
    pub fn check(&self, now: u64, min_pow_bits: u8) -> Result<(), ChatError> {
        if self.ct.len() + 48 > MAX_ENVELOPE || !BUCKETS.iter().any(|b| b + 16 == self.ct.len()) {
            return Err(ChatError::BadEnvelope("size"));
        }
        if self.expires_at <= now || self.expires_at > now + MAX_ENVELOPE_LIFETIME + CLOCK_SKEW {
            return Err(ChatError::BadEnvelope("expiry"));
        }
        if self.work() < min_pow_bits {
            return Err(ChatError::BadEnvelope("proof-of-work"));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>, ChatError> {
        postcard::to_allocvec(self).map_err(|_| ChatError::Encoding)
    }

    pub fn decode(b: &[u8]) -> Result<Self, ChatError> {
        if b.len() > MAX_ENVELOPE {
            return Err(ChatError::BadEnvelope("size"));
        }
        let (e, rest) = postcard::take_from_bytes(b).map_err(|_| ChatError::Encoding)?;
        if !rest.is_empty() {
            return Err(ChatError::Encoding);
        }
        Ok(e)
    }
}

fn pad(plain: &[u8]) -> Result<Vec<u8>, ChatError> {
    let need = plain.len() + 4;
    let bucket = *BUCKETS.iter().find(|b| **b >= need).ok_or(ChatError::TooLarge)?;
    let mut out = Vec::with_capacity(bucket);
    out.extend_from_slice(&(plain.len() as u32).to_be_bytes());
    out.extend_from_slice(plain);
    out.resize(bucket, 0);
    Ok(out)
}

fn unpad(padded: &[u8]) -> Option<Vec<u8>> {
    let len = u32::from_be_bytes(padded.get(..4)?.try_into().ok()?) as usize;
    let body = padded.get(4..4 + len)?;
    // Padding must be zeros: rejects anything crafted to smuggle data.
    if padded[4 + len..].iter().any(|b| *b != 0) {
        return None;
    }
    Some(body.to_vec())
}

/// A fresh keypair for receiving sealed envelopes: (secret, public).
pub fn envelope_keypair() -> ([u8; 32], [u8; 32]) {
    let (sk, pk) = Kem::gen_keypair(&mut hpke_rng());
    let mut s = [0u8; 32];
    let mut p = [0u8; 32];
    s.copy_from_slice(&sk.to_bytes());
    p.copy_from_slice(&pk.to_bytes());
    (s, p)
}

/// Seals `inner` so only the holder of `recipient`'s envelope key can open it.
pub fn seal_to_person(recipient: &[u8; 32], inner: &[u8], expires_at: u64, pow_bits: u8) -> Result<Envelope, ChatError> {
    let pk = <Kem as KemTrait>::PublicKey::from_bytes(recipient).map_err(|_| ChatError::WeakKey)?;
    let padded = pad(inner)?;
    let (enc, ct) = hpke::single_shot_seal::<ChaCha20Poly1305, HkdfSha256, Kem, _>(
        &OpModeS::Base,
        &pk,
        PERSONAL_INFO,
        &padded,
        &expires_at.to_be_bytes(),
        &mut hpke_rng(),
    )
    .map_err(|_| ChatError::Crypto)?;
    let mut e = [0u8; 32];
    e.copy_from_slice(&enc.to_bytes());
    let mut env = Envelope { enc: e, ct, expires_at, nonce: 0 };
    env.mine(pow_bits);
    Ok(env)
}

/// Tries to open an envelope as one addressed to us. `None` = not for us.
pub fn open_personal(secret: &[u8; 32], env: &Envelope) -> Option<Vec<u8>> {
    let sk = <Kem as KemTrait>::PrivateKey::from_bytes(secret).ok()?;
    let enc = <Kem as KemTrait>::EncappedKey::from_bytes(&env.enc).ok()?;
    let padded = hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, Kem>(
        &OpModeR::Base,
        &sk,
        &enc,
        PERSONAL_INFO,
        &env.ct,
        &env.expires_at.to_be_bytes(),
    )
    .ok()?;
    unpad(&padded)
}

fn group_cipher(outer_key: &[u8; 32], salt: &[u8; 32]) -> Cipher {
    let hk = Hkdf::<Sha256>::new(Some(salt), outer_key);
    let mut k = [0u8; 32];
    hk.expand(GROUP_INFO, &mut k).expect("32 bytes is a valid HKDF length");
    Cipher::new(Key::from_slice(&k))
}

/// Seals `inner` for everyone holding the group's current outer key.
pub fn seal_to_group(outer_key: &[u8; 32], inner: &[u8], expires_at: u64, pow_bits: u8) -> Result<Envelope, ChatError> {
    let mut salt = [0u8; 32];
    OsRng.fill_bytes(&mut salt);
    salt[31] &= 0x7f; // match the shape of an X25519 public key
    let padded = pad(inner)?;
    let ct = group_cipher(outer_key, &salt)
        .encrypt(Nonce::from_slice(&[0u8; 12]), Payload { msg: &padded, aad: &expires_at.to_be_bytes() })
        .map_err(|_| ChatError::Crypto)?;
    let mut env = Envelope { enc: salt, ct, expires_at, nonce: 0 };
    env.mine(pow_bits);
    Ok(env)
}

/// Tries to open an envelope with a group's outer key. `None` = not this group.
pub fn open_group(outer_key: &[u8; 32], env: &Envelope) -> Option<Vec<u8>> {
    let padded = group_cipher(outer_key, &env.enc)
        .decrypt(Nonce::from_slice(&[0u8; 12]), Payload { msg: &env.ct, aad: &env.expires_at.to_be_bytes() })
        .ok()?;
    unpad(&padded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_and_group_envelopes_look_alike_and_open_only_for_the_right_key() {
        let (sk, pk) = envelope_keypair();
        let (other_sk, _) = envelope_keypair();
        let p = seal_to_person(&pk, b"hi bob", 2_000, 4).unwrap();
        let g = seal_to_group(&[7u8; 32], b"hi group, this one is a bit longer", 2_000, 4).unwrap();

        // Same padded size class, nothing readable.
        assert_eq!(p.ct.len(), g.ct.len());
        assert!(!p.ct.windows(6).any(|w| w == b"hi bob"));

        assert_eq!(open_personal(&sk, &p).unwrap(), b"hi bob");
        assert!(open_personal(&other_sk, &p).is_none());
        assert!(open_personal(&sk, &g).is_none());
        assert!(open_group(&[7u8; 32], &g).is_some());
        assert!(open_group(&[8u8; 32], &g).is_none());
        assert!(open_group(&[7u8; 32], &p).is_none());
    }

    #[test]
    fn relays_check_size_expiry_and_work() {
        let (_, pk) = envelope_keypair();
        let mut e = seal_to_person(&pk, b"x", 2_000, 10).unwrap();
        assert!(e.check(1_000, 10).is_ok());
        assert!(e.check(2_000, 10).is_err(), "expired");
        assert!(e.check(1_000, 30).is_err(), "not enough work");
        e.ct.push(0);
        assert!(e.check(1_000, 0).is_err(), "odd size reveals nothing and isn't accepted");
    }

    #[test]
    fn tampering_and_extension_are_rejected() {
        let (sk, pk) = envelope_keypair();
        let mut e = seal_to_person(&pk, b"meet at six", 5_000, 0).unwrap();
        e.expires_at += 1_000; // try to keep it alive longer
        assert!(open_personal(&sk, &e).is_none());
    }
}
