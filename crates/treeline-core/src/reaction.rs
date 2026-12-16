//! Reactions to public posts: 👍, 👎 or 🖕, one per person per post, with
//! the counts shown to everyone.
//!
//! A reaction is signed by the person reacting and carries a little
//! proof-of-work, so counts can't be pumped up for free. A newer reaction
//! from the same person replaces their older one (changing your mind, or
//! taking it back with "none"). Reactions travel with the post they're on
//! and melt when it does.

use ed25519_dalek::Signature;
use serde::{Deserialize, Serialize};

use crate::identity::{verifying_key, Identity, KeyKind, PublicIdentity};
use crate::post::PostId;
use crate::pow::leading_zero_bits;
use crate::{Error, Result};

const REACTION_DOMAIN: &[u8] = b"treeline/reaction/v1";

/// The reactions, in order. Index 0 is "none" (taking a reaction back).
pub const EMOJI: [&str; 4] = ["", "👍", "👎", "🖕"];
pub const NONE: u8 = 0;

/// Proof-of-work for a reaction: this many bits fewer than a post needs
/// (a few thousand hashes at the default, a blink on a phone).
pub const POW_DISCOUNT_BITS: u8 = 4;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostReaction {
    pub post: PostId,
    pub author: PublicIdentity,
    /// Index into [`EMOJI`]; 0 takes a reaction back.
    pub emoji: u8,
    pub at: u64,
    /// Melts with the post it's on.
    pub expires_at: u64,
    pub nonce: u64,
    pub sig: Signature,
}

fn work(post: &PostId, author: &PublicIdentity, emoji: u8, at: u64, expires_at: u64, nonce: u64) -> [u8; 32] {
    let body = postcard::to_allocvec(&(post, author, emoji, at, expires_at)).unwrap_or_default();
    crate::sha256(&[REACTION_DOMAIN, &body, &nonce.to_le_bytes()])
}

impl PostReaction {
    /// Mines and signs a reaction to `post` (which melts at `expires_at`).
    pub fn create(me: &Identity, post: PostId, emoji: u8, now: u64, expires_at: u64, pow_bits: u8) -> Result<Self> {
        if me.kind() != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        if emoji as usize >= EMOJI.len() {
            return Err(Error::Limit("unknown reaction"));
        }
        if expires_at <= now {
            return Err(Error::Limit("that post has melted"));
        }
        let mut nonce: u64 = rand::random();
        let h = loop {
            let h = work(&post, me.public(), emoji, now, expires_at, nonce);
            if leading_zero_bits(&h) >= pow_bits {
                break h;
            }
            nonce = nonce.wrapping_add(1);
        };
        Ok(PostReaction { post, author: me.public().clone(), emoji, at: now, expires_at, nonce, sig: me.sign(&h) })
    }

    /// Identifies this exact reaction (for de-duplication).
    pub fn id(&self) -> [u8; 32] {
        work(&self.post, &self.author, self.emoji, self.at, self.expires_at, self.nonce)
    }

    pub fn verify(&self, pow_bits: u8) -> Result<()> {
        self.author.verify()?;
        if self.author.kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        if self.emoji as usize >= EMOJI.len() || self.expires_at <= self.at {
            return Err(Error::Limit("bad reaction"));
        }
        let h = self.id();
        if leading_zero_bits(&h) < pow_bits {
            return Err(Error::Limit("not enough proof-of-work"));
        }
        verifying_key(&self.author.sign_pk)?.verify_strict(&h, &self.sig).map_err(|_| Error::BadSignature)
    }
}

/// Counts per emoji (index 1..), for showing next to a post.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub up: u32,
    pub down: u32,
    pub finger: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_mined_and_checked() {
        let me = Identity::generate(KeyKind::Human, 1);
        let r = PostReaction::create(&me, [7; 32], 1, 100, 1_000, 8).unwrap();
        assert!(r.verify(8).is_ok());
        let mut forged = r.clone();
        forged.emoji = 3;
        assert!(forged.verify(8).is_err(), "changing the emoji breaks it");
        let mut forged = r.clone();
        forged.post = [8; 32];
        assert!(forged.verify(0).is_err(), "moving it to another post breaks it");
        assert!(PostReaction::create(&me, [7; 32], 9, 100, 1_000, 0).is_err());
        let bot = Identity::generate(KeyKind::Machine, 1);
        assert_eq!(PostReaction::create(&bot, [7; 32], 1, 100, 1_000, 0).unwrap_err(), Error::MachineNotAllowed);
    }
}
