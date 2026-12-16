//! Chat keys: the public keys someone needs to message you, signed by your
//! Treeline identity so nobody can substitute their own.

use ed25519_dalek::Signature;
use serde::{Deserialize, Serialize};
use treeline_core::identity::{is_weak_x25519, Identity, KeyId, PublicIdentity};

use crate::ChatError;

const KEYS_DOMAIN: &[u8] = b"treeline/ext/chat-keys/v1";

/// Published by everyone who can receive DMs and group messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatKeys {
    /// Whose keys these are. The signature below is by this identity.
    pub owner: PublicIdentity,
    /// Olm identity key (Curve25519): proves who's on the other end of a DM.
    pub olm_identity: [u8; 32],
    /// Olm prekey (vodozemac "fallback key"): lets someone start a DM while
    /// you're out of range. Rotated weekly; the previous one keeps working
    /// until the next rotation.
    pub olm_prekey: [u8; 32],
    /// The key sealed envelopes are encrypted to (HPKE, X25519).
    pub envelope: [u8; 32],
    pub issued_at: u64,
    pub sig: Signature,
}

fn signed_bytes(owner: &PublicIdentity, olm_identity: &[u8; 32], olm_prekey: &[u8; 32], envelope: &[u8; 32], issued_at: u64) -> Vec<u8> {
    postcard::to_allocvec(&(owner, olm_identity, olm_prekey, envelope, issued_at)).unwrap_or_default()
}

impl ChatKeys {
    pub(crate) fn sign(identity: &Identity, olm_identity: [u8; 32], olm_prekey: [u8; 32], envelope: [u8; 32], issued_at: u64) -> Result<Self, ChatError> {
        let owner = identity.public().clone();
        let sig = identity
            .sign_ext(KEYS_DOMAIN, &signed_bytes(&owner, &olm_identity, &olm_prekey, &envelope, issued_at))
            .map_err(ChatError::Core)?;
        Ok(ChatKeys { owner, olm_identity, olm_prekey, envelope, issued_at, sig })
    }

    pub fn owner_id(&self) -> KeyId {
        self.owner.sign_pk
    }

    /// Checks the owner's identity, the signature, and that no key is weak.
    pub fn verify(&self) -> Result<(), ChatError> {
        self.owner.verify().map_err(ChatError::Core)?;
        for k in [&self.olm_identity, &self.olm_prekey, &self.envelope] {
            if is_weak_x25519(k) {
                return Err(ChatError::WeakKey);
            }
        }
        if self.olm_identity == self.olm_prekey || self.olm_identity == self.envelope || self.olm_prekey == self.envelope {
            return Err(ChatError::WeakKey);
        }
        self.owner
            .verify_ext(KEYS_DOMAIN, &signed_bytes(&self.owner, &self.olm_identity, &self.olm_prekey, &self.envelope, self.issued_at), &self.sig)
            .map_err(ChatError::Core)
    }
}
