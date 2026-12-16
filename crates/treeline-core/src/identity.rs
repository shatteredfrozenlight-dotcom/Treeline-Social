//! Long-term identity keys.
//!
//! Each device holds two key pairs, the same split bitchat uses:
//! - an Ed25519 signing key, whose public half *is* the user's id ([`KeyId`]);
//!   it signs posts, vouches and the identity binding;
//! - an X25519 static key for Noise key agreement in encrypted DMs.
//!
//! The public halves plus a [`KeyKind`] flag are bundled into a
//! [`PublicIdentity`] and bound together by a signature, so nobody can attach
//! someone else's encryption key to your name, or strip the "machine" flag off
//! an AI's key.
//!
//! Hardware backing (Android Keystore / Windows & Linux TPM) belongs in the
//! platform shells: they persist the secret bytes from
//! [`Identity::secret_bytes`] inside the secure element and hand them back
//! through [`Identity::from_secret_bytes`].

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use x25519_dalek::{PublicKey as DhPublic, StaticSecret};

use crate::{sha256, wordlist::WORDS, Error, Result};

/// A user's id: their Ed25519 public key.
pub type KeyId = [u8; 32];

/// Whether a key belongs to a person or to software.
///
/// Machine keys (an offline LLM someone adds to a group chat, for example) are
/// permanently marked. Clients refuse them in public posts and one-to-one DMs
/// and only let them speak in groups that explicitly invited them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyKind {
    Human,
    Machine,
}

/// Where something is being said. Used to decide whether a key may speak.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    PublicFeed,
    DirectMessage,
    Group { allows_machines: bool },
}

impl KeyKind {
    /// May a key of this kind speak in `ctx`?
    pub fn may_speak_in(self, ctx: Context) -> bool {
        match (self, ctx) {
            (KeyKind::Human, _) => true,
            (KeyKind::Machine, Context::Group { allows_machines }) => allows_machines,
            (KeyKind::Machine, _) => false,
        }
    }

    fn byte(self) -> u8 {
        match self {
            KeyKind::Human => 0,
            KeyKind::Machine => 1,
        }
    }
}

const BINDING_DOMAIN: &[u8] = b"treeline/identity-binding/v1";
const FINGERPRINT_DOMAIN: &[u8] = b"treeline/fingerprint/v1";

/// Number of check-words shown for in-person verification. The QR code
/// carries the full fingerprint; the words are a quick spoken cross-check.
pub const CHECK_WORDS: usize = 6;

/// The public half of an identity, safe to broadcast.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicIdentity {
    pub sign_pk: KeyId,
    pub dh_pk: [u8; 32],
    pub kind: KeyKind,
    pub created_at: u64,
    pub binding_sig: Signature,
}

impl PublicIdentity {
    fn binding_bytes(sign_pk: &KeyId, dh_pk: &[u8; 32], kind: KeyKind, created_at: u64) -> Vec<u8> {
        let mut v = Vec::with_capacity(BINDING_DOMAIN.len() + 32 + 32 + 1 + 8);
        v.extend_from_slice(BINDING_DOMAIN);
        v.extend_from_slice(sign_pk);
        v.extend_from_slice(dh_pk);
        v.push(kind.byte());
        v.extend_from_slice(&created_at.to_be_bytes());
        v
    }

    /// The user's id.
    pub fn id(&self) -> KeyId {
        self.sign_pk
    }

    /// Checks the binding signature and that the encryption key isn't weak.
    pub fn verify(&self) -> Result<()> {
        if is_weak_x25519(&self.dh_pk) {
            return Err(Error::BadKey);
        }
        let vk = verifying_key(&self.sign_pk)?;
        let msg = Self::binding_bytes(&self.sign_pk, &self.dh_pk, self.kind, self.created_at);
        vk.verify_strict(&msg, &self.binding_sig)
            .map_err(|_| Error::BadSignature)
    }

    /// Verifies a signature made with [`Identity::sign_ext`].
    pub fn verify_ext(&self, domain: &[u8], msg: &[u8], sig: &Signature) -> Result<()> {
        if !domain.starts_with(EXT_DOMAIN_PREFIX) {
            return Err(Error::Limit("extension domains must start with treeline/ext/"));
        }
        let mut m = domain.to_vec();
        m.push(0);
        m.extend_from_slice(msg);
        verifying_key(&self.sign_pk)?.verify_strict(&m, sig).map_err(|_| Error::BadSignature)
    }

    /// Full fingerprint, encoded in the follow QR code.
    pub fn fingerprint(&self) -> [u8; 32] {
        sha256(&[FINGERPRINT_DOMAIN, &self.sign_pk, &self.dh_pk, &[self.kind.byte()]])
    }

    /// Short display form, e.g. `7f3a 91c2 e04d 5b18`.
    pub fn short_fingerprint(&self) -> String {
        let fp = self.fingerprint();
        fp[..8]
            .chunks(2)
            .map(hex::encode)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Words to read aloud when verifying someone in person.
    pub fn check_words(&self) -> [&'static str; CHECK_WORDS] {
        let fp = self.fingerprint();
        core::array::from_fn(|i| WORDS[fp[i] as usize])
    }
}

/// True if an X25519 public key is one of the few "weak" (small-order)
/// points that make every shared secret zero, letting an attacker predict
/// session keys. The same class of issue reported in vodozemac in 2026.
/// Multiplying by a clamped scalar (a multiple of 8) sends exactly these
/// points to zero.
pub fn is_weak_x25519(public: &[u8; 32]) -> bool {
    x25519_dalek::x25519([1u8; 32], *public) == [0u8; 32]
}

/// Prefix every signature made through [`Identity::sign_ext`] must use, so
/// extension signatures can never be confused with posts, vouches or the
/// identity binding.
pub const EXT_DOMAIN_PREFIX: &[u8] = b"treeline/ext/";

pub(crate) fn verifying_key(bytes: &KeyId) -> Result<VerifyingKey> {
    VerifyingKey::from_bytes(bytes).map_err(|_| Error::BadKey)
}

/// A full identity, including secret keys. Never leaves the device.
pub struct Identity {
    signing: SigningKey,
    dh: StaticSecret,
    public: PublicIdentity,
}

impl Identity {
    /// Creates a fresh identity.
    pub fn generate(kind: KeyKind, now: u64) -> Self {
        let signing = SigningKey::generate(&mut OsRng);
        let dh = StaticSecret::random_from_rng(OsRng);
        Self::assemble(signing, dh, kind, now)
    }

    /// Rebuilds an identity from stored secret bytes.
    pub fn from_secret_bytes(sign_sk: [u8; 32], dh_sk: [u8; 32], kind: KeyKind, created_at: u64) -> Self {
        Self::assemble(SigningKey::from_bytes(&sign_sk), StaticSecret::from(dh_sk), kind, created_at)
    }

    fn assemble(signing: SigningKey, dh: StaticSecret, kind: KeyKind, created_at: u64) -> Self {
        let sign_pk = signing.verifying_key().to_bytes();
        let dh_pk = DhPublic::from(&dh).to_bytes();
        let msg = PublicIdentity::binding_bytes(&sign_pk, &dh_pk, kind, created_at);
        let binding_sig = signing.sign(&msg);
        let public = PublicIdentity { sign_pk, dh_pk, kind, created_at, binding_sig };
        Identity { signing, dh, public }
    }

    /// Secret bytes for persistence: (signing key, DH key). Store these in the
    /// platform's secure element, never in plain files.
    pub fn secret_bytes(&self) -> ([u8; 32], [u8; 32]) {
        (self.signing.to_bytes(), self.dh.to_bytes())
    }

    pub fn public(&self) -> &PublicIdentity {
        &self.public
    }

    pub fn id(&self) -> KeyId {
        self.public.sign_pk
    }

    pub fn kind(&self) -> KeyKind {
        self.public.kind
    }

    /// Signs data for another Treeline component (chat keys, group state).
    /// `domain` must start with `treeline/ext/`, so these signatures can never
    /// pass as a post, vouch or identity binding.
    pub fn sign_ext(&self, domain: &[u8], msg: &[u8]) -> Result<Signature> {
        if !domain.starts_with(EXT_DOMAIN_PREFIX) {
            return Err(Error::Limit("extension domains must start with treeline/ext/"));
        }
        let mut m = domain.to_vec();
        m.push(0);
        m.extend_from_slice(msg);
        Ok(self.signing.sign(&m))
    }

    pub(crate) fn sign(&self, msg: &[u8]) -> Signature {
        self.signing.sign(msg)
    }

    pub(crate) fn dh_secret(&self) -> [u8; 32] {
        self.dh.to_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_verifies_and_detects_tampering() {
        let id = Identity::generate(KeyKind::Human, 1_000);
        assert!(id.public().verify().is_ok());

        // Stripping the machine flag, or swapping the DH key, breaks the binding.
        let bot = Identity::generate(KeyKind::Machine, 1_000);
        let mut disguised = bot.public().clone();
        disguised.kind = KeyKind::Human;
        assert_eq!(disguised.verify(), Err(Error::BadSignature));

        let mut swapped = id.public().clone();
        swapped.dh_pk = bot.public().dh_pk;
        assert_eq!(swapped.verify(), Err(Error::BadSignature));
    }

    #[test]
    fn weak_encryption_keys_are_rejected() {
        // The all-zero key and a known small-order point.
        assert!(is_weak_x25519(&[0u8; 32]));
        let mut one = [0u8; 32];
        one[0] = 1;
        assert!(is_weak_x25519(&one));
        let id = Identity::generate(KeyKind::Human, 1);
        assert!(!is_weak_x25519(&id.public().dh_pk));

        // An identity carrying a weak key fails verification even with a
        // valid signature over it (what a malicious client would publish).
        let signing = ed25519_dalek::SigningKey::generate(&mut OsRng);
        let sign_pk = signing.verifying_key().to_bytes();
        let msg = PublicIdentity::binding_bytes(&sign_pk, &one, KeyKind::Human, 1);
        let forged = PublicIdentity { sign_pk, dh_pk: one, kind: KeyKind::Human, created_at: 1, binding_sig: signing.sign(&msg) };
        assert_eq!(forged.verify(), Err(Error::BadKey));
    }

    #[test]
    fn extension_signatures_are_domain_separated() {
        let id = Identity::generate(KeyKind::Human, 1);
        let sig = id.sign_ext(b"treeline/ext/chat-keys/v1", b"data").unwrap();
        assert!(id.public().verify_ext(b"treeline/ext/chat-keys/v1", b"data", &sig).is_ok());
        assert!(id.public().verify_ext(b"treeline/ext/group/v1", b"data", &sig).is_err());
        assert!(id.sign_ext(b"treeline/post/v1", b"x").is_err());
    }

    #[test]
    fn secret_roundtrip_keeps_identity() {
        let id = Identity::generate(KeyKind::Human, 42);
        let (s, d) = id.secret_bytes();
        let back = Identity::from_secret_bytes(s, d, KeyKind::Human, 42);
        assert_eq!(back.public(), id.public());
    }

    #[test]
    fn check_words_are_stable_and_distinct_per_key() {
        let a = Identity::generate(KeyKind::Human, 1);
        let b = Identity::generate(KeyKind::Human, 1);
        assert_eq!(a.public().check_words(), a.public().check_words());
        assert_ne!(a.public().check_words(), b.public().check_words());
        assert_eq!(a.public().short_fingerprint().len(), 19);
    }

    #[test]
    fn machine_keys_only_speak_in_groups_that_allow_them() {
        let m = KeyKind::Machine;
        assert!(!m.may_speak_in(Context::PublicFeed));
        assert!(!m.may_speak_in(Context::DirectMessage));
        assert!(!m.may_speak_in(Context::Group { allows_machines: false }));
        assert!(m.may_speak_in(Context::Group { allows_machines: true }));
        assert!(KeyKind::Human.may_speak_in(Context::PublicFeed));
    }
}
