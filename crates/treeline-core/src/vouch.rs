//! Vouches: signed statements that "I met this person and checked their key".
//!
//! A vouch is made when two people scan each other's follow code in person and
//! the check-words match. Vouches gossip across the mesh like posts so that
//! everyone can compute their own web of trust.

use ed25519_dalek::Signature;
use serde::{Deserialize, Serialize};

use crate::identity::{verifying_key, Identity, KeyKind, PublicIdentity};
use crate::{sha256, Error, Result};

const VOUCH_DOMAIN: &[u8] = b"treeline/vouch/v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vouch {
    pub voucher: PublicIdentity,
    pub subject: PublicIdentity,
    pub created_at: u64,
    pub sig: Signature,
}

fn vouch_bytes(voucher: &PublicIdentity, subject: &PublicIdentity, created_at: u64) -> Result<Vec<u8>> {
    let mut v = VOUCH_DOMAIN.to_vec();
    v.extend(postcard::to_allocvec(&(voucher, subject, created_at))?);
    Ok(v)
}

impl Vouch {
    /// Vouches for `subject`. Only humans vouch, and only for humans.
    pub fn create(voucher: &Identity, subject: &PublicIdentity, now: u64) -> Result<Vouch> {
        if voucher.kind() != KeyKind::Human || subject.kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        subject.verify()?;
        if subject.sign_pk == voucher.id() {
            return Err(Error::Limit("cannot vouch for yourself"));
        }
        let sig = voucher.sign(&vouch_bytes(voucher.public(), subject, now)?);
        Ok(Vouch { voucher: voucher.public().clone(), subject: subject.clone(), created_at: now, sig })
    }

    pub fn verify(&self) -> Result<()> {
        self.voucher.verify()?;
        self.subject.verify()?;
        if self.voucher.kind != KeyKind::Human || self.subject.kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        if self.voucher.sign_pk == self.subject.sign_pk {
            return Err(Error::Limit("cannot vouch for yourself"));
        }
        verifying_key(&self.voucher.sign_pk)?
            .verify_strict(&vouch_bytes(&self.voucher, &self.subject, self.created_at)?, &self.sig)
            .map_err(|_| Error::BadSignature)
    }

    /// A stable id, used to drop duplicates while gossiping.
    pub fn id(&self) -> [u8; 32] {
        sha256(&[VOUCH_DOMAIN, &self.voucher.sign_pk, &self.subject.sign_pk, &self.sig.to_bytes()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vouch_verifies_and_rejects_machines() {
        let a = Identity::generate(KeyKind::Human, 1);
        let b = Identity::generate(KeyKind::Human, 1);
        let bot = Identity::generate(KeyKind::Machine, 1);

        let v = Vouch::create(&a, b.public(), 10).unwrap();
        assert!(v.verify().is_ok());

        assert_eq!(Vouch::create(&a, bot.public(), 10).unwrap_err(), Error::MachineNotAllowed);
        assert!(Vouch::create(&a, a.public(), 10).is_err());

        let mut forged = v.clone();
        forged.subject = bot.public().clone();
        assert!(forged.verify().is_err());
    }
}
