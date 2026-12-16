//! The local web of trust.
//!
//! Every device computes trust for itself, from its own point of view. Nobody
//! (no server, no company) decides who is "real".
//!
//! - **Me** and people **Verified** in person (QR scan + check-words) are roots.
//! - Anyone else becomes **Vouched** once at least `threshold` already-trusted,
//!   non-discredited people have vouched for them, out to `max_depth` steps.
//! - Keys I **flag** (spam, bots) lose all trust. Anyone who vouched for
//!   `discredit_after` (default 2) or more flagged keys is *discredited*: their
//!   vouches stop counting. One honest mistake is forgiven; a habit of letting
//!   bots in is not. That puts vouchers on the hook for who they let in.

use std::collections::{HashMap, HashSet};

use crate::identity::{KeyId, KeyKind, PublicIdentity};
use crate::vouch::Vouch;
use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    Me,
    /// Checked in person by me.
    Verified,
    /// Reached through vouches; `depth` is how many steps away.
    Vouched { depth: u8 },
    Unvouched,
    /// Flagged by me as spam or a bot.
    Flagged,
}

impl Trust {
    /// Shown in the main feed and relayed across the mesh.
    pub fn is_trusted(self) -> bool {
        matches!(self, Trust::Me | Trust::Verified | Trust::Vouched { .. })
    }
}

pub struct TrustGraph {
    me: KeyId,
    verified: HashSet<KeyId>,
    flagged: HashSet<KeyId>,
    /// subject -> set of vouchers
    vouches: HashMap<KeyId, HashSet<KeyId>>,
    threshold: usize,
    max_depth: u8,
    discredit_after: usize,
    cache: HashMap<KeyId, Trust>,
}

impl TrustGraph {
    /// Default: two independent vouches, up to three steps from me.
    pub fn new(me: KeyId) -> Self {
        Self::with_params(me, 2, 3)
    }

    pub fn with_params(me: KeyId, threshold: usize, max_depth: u8) -> Self {
        let mut g = TrustGraph {
            me,
            verified: HashSet::new(),
            flagged: HashSet::new(),
            vouches: HashMap::new(),
            threshold: threshold.max(1),
            max_depth,
            discredit_after: 2,
            cache: HashMap::new(),
        };
        g.recompute();
        g
    }

    /// How many flagged vouchees it takes to discredit a voucher (min 1).
    pub fn set_discredit_after(&mut self, n: usize) {
        self.discredit_after = n.max(1);
        self.recompute();
    }

    /// I met this person and the check-words matched.
    pub fn mark_verified(&mut self, who: &PublicIdentity) -> Result<()> {
        who.verify()?;
        if who.kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        self.verified.insert(who.sign_pk);
        self.flagged.remove(&who.sign_pk);
        self.recompute();
        Ok(())
    }

    /// Records a vouch heard on the mesh (or made by me).
    pub fn add_vouch(&mut self, v: &Vouch) -> Result<()> {
        v.verify()?;
        let newly = self.vouches.entry(v.subject.sign_pk).or_default().insert(v.voucher.sign_pk);
        if newly {
            self.recompute();
        }
        Ok(())
    }

    /// Marks a key as spam/bot. Its vouchers are discredited.
    pub fn flag(&mut self, who: KeyId) {
        if who == self.me {
            return;
        }
        self.flagged.insert(who);
        self.verified.remove(&who);
        self.recompute();
    }

    pub fn unflag(&mut self, who: KeyId) {
        if self.flagged.remove(&who) {
            self.recompute();
        }
    }

    pub fn trust(&self, who: &KeyId) -> Trust {
        self.cache.get(who).copied().unwrap_or(Trust::Unvouched)
    }

    /// Everyone currently trusted (for the "Following"-style filters and stats).
    pub fn trusted_keys(&self) -> impl Iterator<Item = &KeyId> {
        self.cache.iter().filter(|(_, t)| t.is_trusted()).map(|(k, _)| k)
    }

    fn recompute(&mut self) {
        let mut cache = HashMap::new();
        for f in &self.flagged {
            cache.insert(*f, Trust::Flagged);
        }
        // People who vouched for too many keys I flagged.
        let mut bad_vouches: HashMap<KeyId, usize> = HashMap::new();
        for voucher in self.flagged.iter().filter_map(|f| self.vouches.get(f)).flatten() {
            *bad_vouches.entry(*voucher).or_default() += 1;
        }
        let discredited: HashSet<KeyId> = bad_vouches
            .into_iter()
            .filter(|(_, n)| *n >= self.discredit_after)
            .map(|(k, _)| k)
            .collect();

        cache.insert(self.me, Trust::Me);
        for v in &self.verified {
            if !self.flagged.contains(v) {
                cache.insert(*v, Trust::Verified);
            }
        }

        for depth in 1..=self.max_depth {
            let mut promoted = Vec::new();
            for (subject, vouchers) in &self.vouches {
                if cache.contains_key(subject) {
                    continue;
                }
                let count = vouchers
                    .iter()
                    .filter(|v| !discredited.contains(*v))
                    .filter(|v| cache.get(*v).is_some_and(|t| t.is_trusted()))
                    .count();
                if count >= self.threshold {
                    promoted.push(*subject);
                }
            }
            if promoted.is_empty() {
                break;
            }
            for s in promoted {
                cache.insert(s, Trust::Vouched { depth });
            }
        }
        self.cache = cache;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Identity;

    fn human() -> Identity {
        Identity::generate(KeyKind::Human, 1)
    }

    #[test]
    fn vouching_needs_two_trusted_people() {
        let (me, a, b, c) = (human(), human(), human(), human());
        let mut g = TrustGraph::new(me.id());
        g.mark_verified(a.public()).unwrap();
        g.mark_verified(b.public()).unwrap();

        assert_eq!(g.trust(&c.id()), Trust::Unvouched);
        g.add_vouch(&Vouch::create(&a, c.public(), 5).unwrap()).unwrap();
        assert_eq!(g.trust(&c.id()), Trust::Unvouched, "one vouch is not enough");
        g.add_vouch(&Vouch::create(&b, c.public(), 5).unwrap()).unwrap();
        assert_eq!(g.trust(&c.id()), Trust::Vouched { depth: 1 });
    }

    #[test]
    fn strangers_vouching_for_each_other_do_not_count() {
        // A sock-puppet ring with no link to anyone I trust stays unvouched.
        let me = human();
        let ring: Vec<_> = (0..5).map(|_| human()).collect();
        let mut g = TrustGraph::new(me.id());
        for x in &ring {
            for y in &ring {
                if x.id() != y.id() {
                    g.add_vouch(&Vouch::create(x, y.public(), 1).unwrap()).unwrap();
                }
            }
        }
        for x in &ring {
            assert_eq!(g.trust(&x.id()), Trust::Unvouched);
        }
    }

    #[test]
    fn flagging_discredits_careless_vouchers() {
        let (me, a, b, c) = (human(), human(), human(), human());
        let (spam1, spam2, d) = (human(), human(), human());
        let mut g = TrustGraph::new(me.id());
        g.mark_verified(a.public()).unwrap();
        g.mark_verified(b.public()).unwrap();
        // a and b vouch for d and two spammers; c only gets vouched by a and b too.
        for subj in [&spam1, &spam2, &d, &c] {
            g.add_vouch(&Vouch::create(&a, subj.public(), 1).unwrap()).unwrap();
            g.add_vouch(&Vouch::create(&b, subj.public(), 1).unwrap()).unwrap();
        }
        assert!(g.trust(&spam1.id()).is_trusted());

        // One mistake is forgiven.
        g.flag(spam1.id());
        assert_eq!(g.trust(&spam1.id()), Trust::Flagged);
        assert!(g.trust(&d.id()).is_trusted());

        // Two is a pattern: a and b's vouches stop counting.
        g.flag(spam2.id());
        assert_eq!(g.trust(&d.id()), Trust::Unvouched);
        assert_eq!(g.trust(&c.id()), Trust::Unvouched);
        // a and b themselves stay verified: being fooled isn't a ban.
        assert_eq!(g.trust(&a.id()), Trust::Verified);

        g.unflag(spam2.id());
        assert!(g.trust(&d.id()).is_trusted());
    }
}
