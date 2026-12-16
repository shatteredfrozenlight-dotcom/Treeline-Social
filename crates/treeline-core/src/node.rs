//! A Treeline node: one device's identity, trust, store and rules in one place.
//!
//! The platform shell (Android service, desktop Tauri backend) owns a `Node`
//! and does three things with it:
//! 1. When the user posts: call [`Node::publish`] and broadcast the packet.
//! 2. When bytes arrive from a neighbour: [`Packet::decode`], then
//!    [`Node::receive`], and broadcast `relay` if there is one.
//! 3. Every few minutes: [`Node::tick`] to melt expired posts.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::deal::{Deal, Rating, Ratings, Reputation, RATING_POW_DISCOUNT};
use crate::identity::{Identity, KeyId, PublicIdentity};
use crate::market::{Held, ListingBody, ListingId, ListingStatus, ListingUpdate, Listing, Market, Took, LISTING_LIFETIME_SECS, MAX_LISTINGS_PER_SELLER};
use crate::policy::{RejectReason, RelayPolicy, Verdict};
use crate::post::{Post, PostBody, PostId, PostKind, QuotedPost};
use crate::profile::ProfileCard;
use crate::reaction::{Counts, PostReaction, POW_DISCOUNT_BITS};
use crate::ratelimit::{PostLimitConfig, PostLimiter, RateConfig, RateLimiter};
use crate::store::{PostStore, StoredPost, TimelineFilter};
use crate::trust::{Trust, TrustGraph};
use crate::vouch::Vouch;
use crate::wire::{Packet, Payload};
use crate::Result;

/// Most vouches kept from people this phone doesn't trust yet. They wait here
/// in case the voucher becomes trusted later; beyond this, the oldest go.
pub const MAX_PENDING_VOUCHES: usize = 2_000;

#[derive(Clone, Copy, Debug)]
pub struct NodeConfig {
    pub policy: RelayPolicy,
    pub rate: PostLimitConfig,
    pub store_capacity: usize,
    pub vouch_threshold: usize,
    pub vouch_depth: u8,
}

impl Default for NodeConfig {
    fn default() -> Self {
        NodeConfig {
            policy: RelayPolicy::default(),
            rate: PostLimitConfig::default(),
            store_capacity: 5_000,
            vouch_threshold: 2,
            vouch_depth: 3,
        }
    }
}

/// What happened to an incoming packet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiveOutcome {
    pub accepted: bool,
    pub rejected: Option<RejectReason>,
    /// Broadcast this to neighbours, if present.
    pub relay: Option<Packet>,
}

impl ReceiveOutcome {
    fn reject(r: RejectReason) -> Self {
        ReceiveOutcome { accepted: false, rejected: Some(r), relay: None }
    }
}

/// One entry in a timeline, with the trust info the UI needs.
pub struct TimelineItem<'a> {
    pub stored: &'a StoredPost,
    pub trust: Trust,
}

pub struct Node {
    identity: Identity,
    pub trust: TrustGraph,
    pub store: PostStore,
    limiter: PostLimiter,
    unvouched_limiter: RateLimiter,
    cfg: NodeConfig,
    /// Vouches from trusted people: in the trust graph, re-shared on sync.
    vouches: HashMap<[u8; 32], Vouch>,
    /// Valid vouches from people not trusted (yet). Bounded, oldest first.
    pending: VecDeque<Vouch>,
    pending_ids: HashSet<[u8; 32]>,
    /// Newest profile card per person, and the hops it took to get here.
    profiles: HashMap<KeyId, (ProfileCard, u8)>,
    /// Reactions per post: each person's latest, and the hops it took.
    reactions: HashMap<PostId, HashMap<KeyId, (PostReaction, u8)>>,
    reaction_limiter: RateLimiter,
    /// One shared allowance for reactions from everyone not vouched for.
    stranger_reactions: RateLimiter,
    /// Comments (replies) have their own allowance, so a conversation under
    /// a post doesn't use up your posts.
    reply_limiter: PostLimiter,
    /// When each person's card was last replaced (one change a minute).
    profile_changed_at: HashMap<KeyId, u64>,
    /// Things for sale nearby.
    pub market: Market,
    /// New listings per seller.
    listing_limiter: RateLimiter,
    /// One shared allowance for listings from everyone not vouched for.
    stranger_listings: RateLimiter,
    /// Sold / back up / renew / take down, per seller.
    listing_update_limiter: RateLimiter,
    /// How deals went: reputations.
    pub ratings: Ratings,
    rating_limiter: RateLimiter,
    stranger_ratings: RateLimiter,
    /// Scam flags on jobs and listings.
    pub flags: crate::flags::Flags,
    flag_limiter: RateLimiter,
    stranger_flags: RateLimiter,
    /// Community alerts (build 45).
    pub alerts: crate::alerts::Alerts,
    alert_vote_limiter: RateLimiter,
    stranger_alert_votes: RateLimiter,
    stranger_alerts: RateLimiter,
}

/// What a phone carries, for saving to disk (see `Node::export_carried`).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Carried {
    /// Post, hops it took to get here, when it arrived.
    pub posts: Vec<(Post, u8, u64)>,
    pub cards: Vec<(ProfileCard, u8)>,
    pub vouches: Vec<Vouch>,
    /// Reactions and the hops they took (added in build 21).
    pub reactions: Vec<(PostReaction, u8)>,
}

/// The build 18-20 save format (no reactions), still readable.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct CarriedV1 {
    pub posts: Vec<(Post, u8, u64)>,
    pub cards: Vec<(ProfileCard, u8)>,
    pub vouches: Vec<Vouch>,
}

impl From<CarriedV1> for Carried {
    fn from(c: CarriedV1) -> Self {
        Carried { posts: c.posts, cards: c.cards, vouches: c.vouches, reactions: vec![] }
    }
}

/// Profile cards kept at most. Strangers' cards make way for those of people
/// you trust.
pub const MAX_PROFILES: usize = 4_096;
/// Reactions kept at most, all posts together. Past this, only people you
/// trust can still add new ones (keys are free; counts mustn't be a way to
/// fill a phone's memory).
pub const MAX_REACTIONS: usize = 50_000;
/// A person's card is replaced at most this often (a flood of edits is dropped).
pub const PROFILE_MIN_GAP_SECS: u64 = 60;

impl Node {
    pub fn new(identity: Identity, cfg: NodeConfig) -> Self {
        let trust = TrustGraph::with_params(identity.id(), cfg.vouch_threshold, cfg.vouch_depth);
        Node {
            identity,
            trust,
            store: PostStore::new(cfg.store_capacity),
            limiter: PostLimiter::new(cfg.rate),
            unvouched_limiter: RateLimiter::new(RateConfig::unvouched_global()),
            cfg,
            vouches: HashMap::new(),
            pending: VecDeque::new(),
            pending_ids: HashSet::new(),
            profiles: HashMap::new(),
            reactions: HashMap::new(),
            reaction_limiter: RateLimiter::new(RateConfig { burst: 60, per_hour: 600 }),
            stranger_reactions: RateLimiter::new(RateConfig { burst: 600, per_hour: 6_000 }),
            reply_limiter: PostLimiter::new(crate::ratelimit::PostLimitConfig { burst: 20, cooldown_secs: 180 }),
            profile_changed_at: HashMap::new(),
            market: Market::default(),
            listing_limiter: RateLimiter::new(RateConfig { burst: 10, per_hour: 10 }),
            stranger_listings: RateLimiter::new(RateConfig { burst: 300, per_hour: 600 }),
            listing_update_limiter: RateLimiter::new(RateConfig { burst: 30, per_hour: 120 }),
            ratings: Ratings::default(),
            rating_limiter: RateLimiter::new(RateConfig { burst: 20, per_hour: 40 }),
            stranger_ratings: RateLimiter::new(RateConfig { burst: 300, per_hour: 1_000 }),
            flags: crate::flags::Flags::default(),
            flag_limiter: RateLimiter::new(RateConfig { burst: 20, per_hour: 40 }),
            stranger_flags: RateLimiter::new(RateConfig { burst: 300, per_hour: 1_000 }),
            alerts: crate::alerts::Alerts::default(),
            alert_vote_limiter: RateLimiter::new(RateConfig { burst: 20, per_hour: 60 }),
            stranger_alert_votes: RateLimiter::new(RateConfig { burst: 300, per_hour: 1_000 }),
            stranger_alerts: RateLimiter::new(RateConfig {
                burst: crate::alerts::STRANGER_ALERTS_BURST,
                per_hour: crate::alerts::STRANGER_ALERTS_PER_HOUR,
            }),
        }
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub fn id(&self) -> KeyId {
        self.identity.id()
    }

    /// Proof-of-work this phone asks of posts and listings.
    pub fn pow_bits(&self) -> u8 {
        self.cfg.policy.min_pow_bits
    }

    /// Writes a post and returns the packet to broadcast.
    ///
    /// Your own posts follow the same 7-then-cooldown rule every other phone
    /// applies to you, so nothing you write is silently dropped downstream.
    pub fn publish(&mut self, body: PostBody, now: u64, lifetime_secs: u64) -> Result<(PostId, Packet)> {
        let me = self.identity.id();
        let is_reply = body.reply_to.is_some();
        let mut lifetime_secs = lifetime_secs;
        if let Some(parent) = body.reply_to.and_then(|p| self.post(&p).map(|p| p.expires_at)) {
            // A comment melts with the post it's under.
            lifetime_secs = lifetime_secs.min(parent.saturating_sub(now));
            if lifetime_secs < 60 {
                return Err(crate::Error::Limit("that post is about to melt"));
            }
        }
        let limiter = if is_reply { &mut self.reply_limiter } else { &mut self.limiter };
        let (left, wait) = limiter.status(&me, now);
        if left == 0 {
            return Err(crate::Error::TooFast { wait_secs: wait });
        }
        let post = Post::create(&self.identity, body, now, lifetime_secs, self.cfg.policy.min_pow_bits)?;
        let id = post.id();
        let packet = Packet { hops: 0, payload: Payload::Post(post.clone()) };
        packet.encode()?; // too big to travel (a long article quoted, say)
        if is_reply {
            self.reply_limiter.allow(&me, now);
        } else {
            self.limiter.allow(&me, now);
        }
        self.store.insert(post.clone(), 0, now);
        Ok((id, Packet { hops: 0, payload: Payload::Post(post) }))
    }

    /// A post this phone holds.
    pub fn post(&self, id: &PostId) -> Option<&Post> {
        self.store.get(id).map(|s| &s.post)
    }

    /// What to carry when quoting or reposting `id`. Reposting a repost
    /// passes on the original it carries.
    pub fn quotable(&self, id: &PostId) -> Result<QuotedPost> {
        let p = self.post(id).ok_or(crate::Error::Limit("that post isn't here any more"))?;
        if p.body.kind == PostKind::Repost
            && let Some(q) = &p.body.quoted
        {
            return Ok((**q).clone());
        }
        p.to_quoted()
    }

    /// How many posts you can make before the cooldown, and seconds left on
    /// it (0 when you can post).
    pub fn post_allowance(&mut self, now: u64) -> (u32, u64) {
        let me = self.identity.id();
        self.limiter.status(&me, now)
    }

    /// Called after an in-person QR scan with matching check-words: marks the
    /// person verified and returns a vouch to broadcast.
    pub fn verify_in_person(&mut self, them: &PublicIdentity, now: u64) -> Result<Packet> {
        self.trust.mark_verified(them)?;
        let v = Vouch::create(&self.identity, them, now)?;
        self.trust.add_vouch(&v)?;
        self.vouches.insert(v.id(), v.clone());
        self.promote_pending();
        Ok(Packet { hops: 0, payload: Payload::Vouch(v) })
    }

    /// Flags a key as spam/bot and deletes its posts from this phone.
    pub fn flag(&mut self, who: KeyId) {
        self.trust.flag(who);
        self.store.remove_author(&who);
        self.profiles.remove(&who);
        self.market.remove_seller(&who);
        self.ratings.remove_rater(&who);
        self.flags.remove_flagger(&who);
    }

    /// Signs a new profile card for you and returns the packet to broadcast.
    pub fn set_profile(
        &mut self,
        name: &str,
        badges: &[String],
        bio: &str,
        place: &str,
        photo: Option<crate::post::MediaRef>,
        now: u64,
    ) -> Result<Packet> {
        let me = self.identity.id();
        // Never older than the card it replaces, even if the clock went back.
        let at = self.profiles.get(&me).map(|(c, _)| now.max(c.updated_at + 1)).unwrap_or(now);
        let card = ProfileCard::create(&self.identity, name, badges, bio, place, photo, at)?;
        self.profiles.insert(me, (card.clone(), 0));
        Ok(Packet { hops: 0, payload: Payload::Profile(card) })
    }

    /// Restores your own card at start-up (it was signed earlier).
    pub fn restore_profile(&mut self, card: ProfileCard) {
        if card.author.sign_pk == self.identity.id() && card.verify().is_ok() {
            self.profiles.insert(card.author.sign_pk, (card, 0));
        }
    }

    /// Everything this phone is carrying for others (and its own posts), so
    /// it can be saved and survive the app or phone restarting.
    pub fn export_carried(&self) -> Carried {
        let mut vouches: Vec<Vouch> = self.vouches.values().cloned().collect();
        vouches.extend(self.pending.iter().cloned());
        Carried {
            posts: self.store.all().map(|s| (s.post.clone(), s.hops, s.received_at)).collect(),
            cards: self.profiles.values().map(|(c, h)| (c.clone(), *h)).collect(),
            vouches,
            reactions: self.reactions.values().flat_map(|m| m.values().cloned()).collect(),
        }
    }

    /// Puts back what was saved. Everything is checked again (signatures,
    /// proof-of-work, limits); anything expired, flagged or broken is
    /// dropped. Returns how many posts came back.
    pub fn import_carried(&mut self, c: Carried, now: u64) -> usize {
        // Vouches first: they decide who is trusted, and so what is kept.
        let mut vouches = c.vouches;
        vouches.sort_by_key(|v| v.created_at);
        for _ in 0..2 {
            for v in &vouches {
                let _ = self.receive(&Packet { hops: 1, payload: Payload::Vouch(v.clone()) }, now);
            }
        }
        let me = self.identity.id();
        for (card, hops) in c.cards {
            let who = card.author.sign_pk;
            if who == me || self.trust.trust(&who) == Trust::Flagged || card.verify().is_err() {
                continue;
            }
            if self.profiles.get(&who).is_none_or(|(old, _)| old.updated_at < card.updated_at) && self.profiles.len() < MAX_PROFILES {
                self.profiles.insert(who, (card, hops));
            }
        }
        let reactions = c.reactions;
        let mut posts = c.posts;
        // Newest last, so if the store fills up the newest are kept.
        posts.sort_by_key(|(p, _, _)| p.created_at);
        let mut back = 0;
        for (post, hops, received_at) in posts {
            let who = post.author.sign_pk;
            if post.expires_at <= now
                || self.store.contains(&post.id())
                || self.trust.trust(&who) == Trust::Flagged
                || post.verify(self.cfg.policy.min_pow_bits).is_err()
            {
                continue;
            }
            let trusted = who == me || self.trust.trust(&who).is_trusted();
            let trust = &self.trust;
            if self.store.insert_ranked(post, hops, received_at.min(now), trusted, |p| {
                p.post.author.sign_pk == me || trust.trust(&p.post.author.sign_pk).is_trusted()
            }) {
                back += 1;
            }
        }
        // Reactions last: they need their posts.
        for (r, hops) in reactions {
            let who = r.author.sign_pk;
            if r.expires_at <= now
                || self.trust.trust(&who) == Trust::Flagged
                || self.post(&r.post).is_none_or(|p| p.expires_at != r.expires_at)
                || r.verify(self.reaction_pow_bits()).is_err()
            {
                continue;
            }
            let m = self.reactions.entry(r.post).or_default();
            if m.get(&who).is_none_or(|(old, _)| old.at < r.at) {
                m.insert(who, (r, hops));
            }
        }
        back
    }

    // ---------- Reactions ----------

    fn reaction_pow_bits(&self) -> u8 {
        self.cfg.policy.min_pow_bits.saturating_sub(POW_DISCOUNT_BITS)
    }

    /// Reacts to a post this phone holds (`emoji` 0 takes it back). Returns
    /// the packet to broadcast.
    pub fn react(&mut self, post: &PostId, emoji: u8, now: u64) -> Result<Packet> {
        let expires_at = self.post(post).ok_or(crate::Error::Limit("that post isn't here any more"))?.expires_at;
        let me = self.identity.id();
        // Never older than the one it replaces.
        let at = self.reactions.get(post).and_then(|m| m.get(&me)).map(|(r, _)| now.max(r.at + 1)).unwrap_or(now);
        let r = PostReaction::create(&self.identity, *post, emoji, at, expires_at, self.reaction_pow_bits())?;
        self.reactions.entry(*post).or_default().insert(me, (r.clone(), 0));
        Ok(Packet { hops: 0, payload: Payload::Reaction(r) })
    }

    /// How many of each reaction a post has (that this phone knows of).
    pub fn reaction_counts(&self, post: &PostId) -> Counts {
        let mut c = Counts::default();
        if let Some(m) = self.reactions.get(post) {
            for (who, (r, _)) in m {
                if self.trust.trust(who) == Trust::Flagged {
                    continue;
                }
                match r.emoji {
                    1 => c.up += 1,
                    2 => c.down += 1,
                    3 => c.finger += 1,
                    _ => {}
                }
            }
        }
        c
    }

    /// Your own reaction to a post (0 if none).
    pub fn my_reaction(&self, post: &PostId) -> u8 {
        self.reactions.get(post).and_then(|m| m.get(&self.identity.id())).map(|(r, _)| r.emoji).unwrap_or(0)
    }

    fn receive_reaction(&mut self, r: &PostReaction, hops: u8, now: u64) -> ReceiveOutcome {
        let who = r.author.sign_pk;
        if who == self.identity.id() {
            return ReceiveOutcome::reject(RejectReason::Duplicate);
        }
        let trust = self.trust.trust(&who);
        if trust == Trust::Flagged {
            return ReceiveOutcome::reject(RejectReason::Flagged);
        }
        // Only for posts held here, and never outliving them.
        let Some(post) = self.post(&r.post) else {
            return ReceiveOutcome::reject(RejectReason::Expired);
        };
        if r.expires_at != post.expires_at || r.expires_at <= now {
            return ReceiveOutcome::reject(RejectReason::Expired);
        }
        if r.at > now + self.cfg.policy.clock_skew_secs {
            return ReceiveOutcome::reject(RejectReason::FromFuture);
        }
        if self.reactions.get(&r.post).and_then(|m| m.get(&who)).is_some_and(|(old, _)| old.at >= r.at) {
            return ReceiveOutcome::reject(RejectReason::Duplicate);
        }
        if let Err(e) = r.verify(self.reaction_pow_bits()) {
            return ReceiveOutcome::reject(RejectReason::Invalid(e));
        }
        let fresh = self.reactions.get(&r.post).is_none_or(|m| !m.contains_key(&who));
        if fresh && !trust.is_trusted() {
            let total: usize = self.reactions.values().map(|m| m.len()).sum();
            if total >= MAX_REACTIONS {
                return ReceiveOutcome::reject(RejectReason::StoreFull);
            }
            // All strangers together share one allowance too, like posts.
            if !self.stranger_reactions.allow(&[0xfe; 32], now) {
                return ReceiveOutcome::reject(RejectReason::RateLimited);
            }
        }
        if !self.reaction_limiter.allow(&who, now) {
            return ReceiveOutcome::reject(RejectReason::RateLimited);
        }
        self.reactions.entry(r.post).or_default().insert(who, (r.clone(), hops));
        let limit = if trust.is_trusted() { self.cfg.policy.max_hops } else { self.cfg.policy.unvouched_max_hops };
        let relay = (hops < limit).then(|| Packet { hops: hops + 1, payload: Payload::Reaction(r.clone()) });
        ReceiveOutcome { accepted: true, rejected: None, relay }
    }

    /// Drops reactions whose post is gone.
    pub fn tidy_reactions(&mut self, now: u64) {
        let store = &self.store;
        self.reactions.retain(|p, m| {
            m.retain(|_, (r, _)| r.expires_at > now);
            !m.is_empty() && store.contains(p)
        });
    }

    /// Reactions to hand a neighbour who just came into range (for posts
    /// this phone carries), one hop further along.
    pub fn reactions_to_share(&self, now: u64) -> Vec<Packet> {
        let p = &self.cfg.policy;
        let me = self.identity.id();
        let mut out = Vec::new();
        for (post, m) in &self.reactions {
            if !self.store.contains(post) {
                continue;
            }
            for (who, (r, hops)) in m {
                if r.expires_at <= now {
                    continue;
                }
                let ok = if *who == me {
                    true
                } else {
                    match self.trust.trust(who) {
                        Trust::Flagged => false,
                        t if t.is_trusted() => *hops < p.max_hops,
                        _ => *hops < p.unvouched_max_hops,
                    }
                };
                if ok {
                    out.push(Packet { hops: if *who == me { 0 } else { hops.saturating_add(1) }, payload: Payload::Reaction(r.clone()) });
                }
            }
        }
        out
    }

    /// Every profile card held here.
    pub fn profiles(&self) -> impl Iterator<Item = &ProfileCard> {
        self.profiles.values().map(|(c, _)| c)
    }

    /// A picture badge (from any card held here) by its hash.
    pub fn profile_photo(&self, hash: &[u8; 32]) -> Option<&crate::post::MediaRef> {
        self.profiles.values().find_map(|(c, _)| c.photo.as_ref().filter(|m| &m.hash == hash))
    }

    /// The newest card this phone has for `who`.
    pub fn profile(&self, who: &KeyId) -> Option<&ProfileCard> {
        self.profiles.get(who).map(|(c, _)| c)
    }

    /// Cards worth handing to a neighbour who just came into range: yours,
    /// and those of everyone you'd carry posts for, one hop further along.
    pub fn profiles_to_share(&self) -> Vec<Packet> {
        let p = &self.cfg.policy;
        let me = self.identity.id();
        let mut out: Vec<(&ProfileCard, u8)> = self
            .profiles
            .iter()
            .filter(|(who, (_, hops))| {
                if **who == me {
                    return true;
                }
                match self.trust.trust(who) {
                    Trust::Flagged => false,
                    t if t.is_trusted() => *hops < p.max_hops,
                    _ => *hops < p.unvouched_max_hops,
                }
            })
            .map(|(_, (c, h))| (c, *h))
            .collect();
        out.sort_by_key(|(c, _)| std::cmp::Reverse(c.updated_at));
        out.into_iter()
            .map(|(c, h)| Packet { hops: if c.author.sign_pk == me { 0 } else { h.saturating_add(1) }, payload: Payload::Profile(c.clone()) })
            .collect()
    }

    fn receive_profile(&mut self, card: &ProfileCard, hops: u8, now: u64) -> ReceiveOutcome {
        let who = card.author.sign_pk;
        if who == self.identity.id() {
            return ReceiveOutcome::reject(RejectReason::Duplicate); // ours, echoed back
        }
        let trust = self.trust.trust(&who);
        if trust == Trust::Flagged {
            return ReceiveOutcome::reject(RejectReason::Flagged);
        }
        if self.profiles.get(&who).is_some_and(|(c, _)| c.updated_at >= card.updated_at) {
            return ReceiveOutcome::reject(RejectReason::Duplicate);
        }
        if card.updated_at > now + self.cfg.policy.clock_skew_secs {
            return ReceiveOutcome::reject(RejectReason::FromFuture);
        }
        if self.profile_changed_at.get(&who).is_some_and(|t| now < t + PROFILE_MIN_GAP_SECS) {
            return ReceiveOutcome::reject(RejectReason::RateLimited);
        }
        if let Err(e) = card.verify() {
            return ReceiveOutcome::reject(RejectReason::Invalid(e));
        }
        if !self.profiles.contains_key(&who) && self.profiles.len() >= MAX_PROFILES {
            // Make room by dropping the stalest stranger's card; a stranger
            // can't push out someone you trust.
            let me = self.identity.id();
            let victim = self
                .profiles
                .iter()
                .filter(|(k, _)| **k != me && !self.trust.trust(k).is_trusted())
                .min_by_key(|(_, (c, _))| c.updated_at)
                .map(|(k, (c, _))| (*k, c.updated_at));
            match victim {
                Some((k, at)) if trust.is_trusted() || at < card.updated_at => {
                    self.profiles.remove(&k);
                    self.profile_changed_at.remove(&k);
                }
                _ => return ReceiveOutcome::reject(RejectReason::StoreFull),
            }
        }
        self.profiles.insert(who, (card.clone(), hops));
        self.profile_changed_at.insert(who, now);
        let limit = if trust.is_trusted() { self.cfg.policy.max_hops } else { self.cfg.policy.unvouched_max_hops };
        let relay = (hops < limit).then(|| Packet { hops: hops + 1, payload: Payload::Profile(card.clone()) });
        ReceiveOutcome { accepted: true, rejected: None, relay }
    }

    /// Undoes [`Node::flag`].
    pub fn unflag(&mut self, who: KeyId) {
        self.trust.unflag(who);
        self.promote_pending();
    }

    /// How many vouches this phone is holding (trusted + pending).
    pub fn stored_vouch_count(&self) -> usize {
        self.vouches.len() + self.pending.len()
    }

    /// Moves waiting vouches into the trust graph once their voucher is
    /// trusted. Repeats, because each promotion can make someone else trusted.
    fn promote_pending(&mut self) {
        loop {
            let mut moved = false;
            let mut keep = VecDeque::with_capacity(self.pending.len());
            while let Some(v) = self.pending.pop_front() {
                if self.trust.trust(&v.voucher.sign_pk).is_trusted() {
                    let id = v.id();
                    self.pending_ids.remove(&id);
                    if self.trust.add_vouch(&v).is_ok() {
                        self.vouches.insert(id, v);
                        moved = true;
                    }
                } else {
                    keep.push_back(v);
                }
            }
            self.pending = keep;
            if !moved {
                break;
            }
        }
    }

    /// Handles a packet from a neighbour.
    pub fn receive(&mut self, packet: &Packet, now: u64) -> ReceiveOutcome {
        match &packet.payload {
            Payload::Post(post) => {
                if self.store.contains(&post.id()) {
                    return ReceiveOutcome::reject(RejectReason::Duplicate);
                }
                let limiter = if post.body.reply_to.is_some() { &mut self.reply_limiter } else { &mut self.limiter };
                let verdict = self.cfg.policy.evaluate(
                    post,
                    packet.hops,
                    now,
                    &self.trust,
                    limiter,
                    &mut self.unvouched_limiter,
                );
                match verdict {
                    Verdict::Accept { relay, in_main_feed } => {
                        let trust = &self.trust;
                        let stored = self.store.insert_ranked(post.clone(), packet.hops, now, in_main_feed, |p| {
                            trust.trust(&p.post.author.sign_pk).is_trusted()
                        });
                        if !stored {
                            return ReceiveOutcome::reject(RejectReason::StoreFull);
                        }
                        ReceiveOutcome { accepted: true, rejected: None, relay: relay.then(|| packet.relayed()) }
                    }
                    Verdict::Reject(r) => ReceiveOutcome::reject(r),
                }
            }
            Payload::Profile(card) => self.receive_profile(card, packet.hops, now),
            Payload::Listing(l) => self.receive_listing(l, packet.hops, now),
            Payload::ListingUpdate(u) => self.receive_listing_update(u, packet.hops, now),
            Payload::Rating(r) => self.receive_rating(r, packet.hops, now),
            Payload::AppListing(a) => self.receive_app_listing(a, packet.hops, now),
            Payload::JobListing(j) => self.receive_job_listing(j, packet.hops, now),
            Payload::Flag(f) => self.receive_flag(f, packet.hops, now),
            Payload::Alert(a) => self.receive_alert(a, packet.hops, now),
            Payload::AlertVote(v) => self.receive_alert_vote(v, packet.hops, now),
            Payload::Reaction(r) => self.receive_reaction(r, packet.hops, now),
            Payload::Vouch(v) => {
                let vid = v.id();
                if self.vouches.contains_key(&vid) || self.pending_ids.contains(&vid) {
                    return ReceiveOutcome::reject(RejectReason::Duplicate);
                }
                if let Err(e) = v.verify() {
                    return ReceiveOutcome::reject(RejectReason::Invalid(e));
                }
                if !self.trust.trust(&v.voucher.sign_pk).is_trusted() {
                    // Keep it aside (bounded) and don't carry it: a bot ring
                    // can't use the mesh to spread its own fake vouches, or
                    // fill a phone's memory with them.
                    if self.pending.len() >= MAX_PENDING_VOUCHES
                        && let Some(old) = self.pending.pop_front()
                    {
                        self.pending_ids.remove(&old.id());
                    }
                    self.pending_ids.insert(vid);
                    self.pending.push_back(v.clone());
                    return ReceiveOutcome { accepted: true, rejected: None, relay: None };
                }
                if let Err(e) = self.trust.add_vouch(v) {
                    return ReceiveOutcome::reject(RejectReason::Invalid(e));
                }
                self.vouches.insert(vid, v.clone());
                self.promote_pending();
                let relay = (packet.hops < self.cfg.policy.max_hops).then(|| packet.relayed());
                ReceiveOutcome { accepted: true, rejected: None, relay }
            }
        }
    }

    /// Vouches worth sharing with a neighbour who just connected: every vouch
    /// made by someone this phone trusts. Vouches heard *before* we trusted
    /// the voucher weren't relayed at the time; this is how they catch up.
    pub fn sync_packets(&self) -> Vec<Packet> {
        let mut out: Vec<&Vouch> = self
            .vouches
            .values()
            .filter(|v| self.trust.trust(&v.voucher.sign_pk).is_trusted())
            .collect();
        out.sort_by_key(|v| v.created_at);
        out.into_iter().map(|v| Packet { hops: 0, payload: Payload::Vouch(v.clone()) }).collect()
    }

    /// Posts worth handing to a neighbour who just came into range: the
    /// ones this phone would have relayed, one hop further along. This is how
    /// posts travel with people as they move around (store-and-forward).
    pub fn posts_to_share(&self, now: u64) -> Vec<Packet> {
        let p = &self.cfg.policy;
        let mut out: Vec<&StoredPost> = self
            .store
            .timeline(&TimelineFilter::default())
            .into_iter()
            .filter(|s| s.post.expires_at > now)
            .filter(|s| {
                let t = self.trust.trust(&s.post.author.sign_pk);
                if t == Trust::Flagged {
                    false
                } else if t.is_trusted() {
                    s.hops < p.max_hops
                } else {
                    s.hops < p.unvouched_max_hops
                }
            })
            .collect();
        out.reverse(); // oldest first, so the neighbour's timeline fills in order
        out.into_iter()
            .map(|s| Packet { hops: s.hops.saturating_add(1), payload: Payload::Post(s.post.clone()) })
            .collect()
    }

    // ---------- The marketplace ----------

    /// Puts something up for sale (30 days) and returns the packet to send.
    pub fn publish_listing(&mut self, body: ListingBody, now: u64) -> Result<(ListingId, Packet)> {
        let me = self.identity.id();
        if self.market.up_by(&me, now) >= MAX_LISTINGS_PER_SELLER {
            return Err(crate::Error::Limit("you have 20 listings up: mark some sold or take them down first"));
        }
        let listing = Listing::create(&self.identity, body, now, self.cfg.policy.min_pow_bits)?;
        let id = listing.id();
        let packet = Packet { hops: 0, payload: Payload::Listing(listing.clone()) };
        packet.encode()?;
        match self.market.take_listing(listing, 0, now, |_| true) {
            Took::Kept => Ok((id, packet)),
            Took::Rejected(why) => Err(crate::Error::Limit(why)),
            _ => Err(crate::Error::Limit("couldn't put that up")),
        }
    }

    /// Puts an app up for sale: the listing and the app's details, signed
    /// together. Returns the packet to send.
    pub fn publish_app_listing(&mut self, body: ListingBody, app: crate::apps::AppDetails, now: u64) -> Result<(ListingId, Packet)> {
        let me = self.identity.id();
        if self.market.up_by(&me, now) >= MAX_LISTINGS_PER_SELLER {
            return Err(crate::Error::Limit("you have 20 listings up: mark some sold or take them down first"));
        }
        let listing = Listing::create(&self.identity, body, now, self.cfg.policy.min_pow_bits)?;
        let a = crate::apps::AppListing::sign(&self.identity, listing, app)?;
        let id = a.listing.id();
        let packet = Packet { hops: 0, payload: Payload::AppListing(a.clone()) };
        packet.encode()?;
        match self.market.take_app_listing(a, 0, now, |_| true) {
            Took::Kept => Ok((id, packet)),
            Took::Rejected(why) => Err(crate::Error::Limit(why)),
            _ => Err(crate::Error::Limit("couldn't put that up")),
        }
    }

    /// Puts up a job post: a listing (photos optional) with the job's
    /// details signed on top. Returns its id and the packet to send.
    pub fn publish_job_listing(&mut self, body: ListingBody, job: crate::jobs::JobDetails, now: u64) -> Result<(ListingId, Packet)> {
        let me = self.identity.id();
        if self.market.up_by(&me, now) >= MAX_LISTINGS_PER_SELLER {
            return Err(crate::Error::Limit("you have 20 listings and jobs up: mark some filled or take them down first"));
        }
        let listing = Listing::create(&self.identity, body, now, self.cfg.policy.min_pow_bits)?;
        let j = crate::jobs::JobListing::sign(&self.identity, listing, job)?;
        let id = j.listing.id();
        let packet = Packet { hops: 0, payload: Payload::JobListing(j.clone()) };
        packet.encode()?;
        match self.market.take_job_listing(j, 0, now, |_| true) {
            Took::Kept => Ok((id, packet)),
            Took::Rejected(why) => Err(crate::Error::Limit(why)),
            _ => Err(crate::Error::Limit("couldn't put that up")),
        }
    }

    fn receive_job_listing(&mut self, j: &crate::jobs::JobListing, hops: u8, now: u64) -> ReceiveOutcome {
        let id = j.listing.id();
        if self.market.job(&id).is_some() {
            return ReceiveOutcome::reject(RejectReason::Duplicate);
        }
        let poster = j.listing.seller();
        if self.trust.trust(&poster) == Trust::Flagged {
            return ReceiveOutcome::reject(RejectReason::Flagged);
        }
        if let Err(e) = j.verify(self.cfg.policy.min_pow_bits) {
            return ReceiveOutcome::reject(RejectReason::Invalid(e));
        }
        if j.listing.expires_at <= now {
            return ReceiveOutcome::reject(RejectReason::Expired);
        }
        let trusted = self.trust.trust(&poster).is_trusted();
        if !self.listing_limiter.allow(&poster, now) || (!trusted && !self.stranger_listings.allow(&[0xff; 32], now)) {
            return ReceiveOutcome::reject(RejectReason::RateLimited);
        }
        let trust = &self.trust;
        match self.market.take_job_listing(j.clone(), hops, now, |k| trust.trust(k).is_trusted()) {
            Took::Kept => {
                let relay = (hops < self.hop_limit_for(&poster)).then(|| Packet { hops: hops + 1, payload: Payload::JobListing(j.clone()) });
                ReceiveOutcome { accepted: true, rejected: None, relay }
            }
            Took::Duplicate | Took::Early => ReceiveOutcome::reject(RejectReason::Duplicate),
            Took::Rejected(why) => ReceiveOutcome::reject(RejectReason::Invalid(crate::Error::Limit(why))),
        }
    }

    /// Flags a job or listing as a possible scam (`reasons` = bits of
    /// [`crate::flags::REASONS`]; 0 takes your flag back). Returns the packet.
    pub fn flag_listing(&mut self, listing: &ListingId, reasons: u16, note: &str, now: u64) -> Result<Packet> {
        let me = self.identity.id();
        let h = self.market.get(listing).ok_or(crate::Error::Limit("that isn't here any more"))?;
        if h.listing.seller() == me {
            return Err(crate::Error::Limit("you can't flag your own post"));
        }
        // Never older than your last word on it, even if the clock went back.
        let at = self.flags.by(listing, &me).map(|f| now.max(f.at + 1)).unwrap_or(now);
        let f = crate::flags::Flag::create(&self.identity, *listing, reasons, note, at, self.rating_pow())?;
        let packet = Packet { hops: 0, payload: Payload::Flag(f.clone()) };
        packet.encode()?;
        match self.flags.take(f, 0, now, |_| true) {
            Took::Kept => Ok(packet),
            Took::Duplicate => Err(crate::Error::Limit("you just did that")),
            _ => Err(crate::Error::Limit("couldn't save that")),
        }
    }

    fn receive_flag(&mut self, f: &crate::flags::Flag, hops: u8, now: u64) -> ReceiveOutcome {
        let who = f.flagger_id();
        if self.trust.trust(&who) == Trust::Flagged {
            return ReceiveOutcome::reject(RejectReason::Flagged);
        }
        if self.flags.by(&f.listing, &who).is_some_and(|old| old.at >= f.at) {
            return ReceiveOutcome::reject(RejectReason::Duplicate);
        }
        // Only for listings this device holds, and never the poster's own.
        match self.market.get(&f.listing) {
            Some(h) if h.listing.seller() != who => {}
            _ => return ReceiveOutcome::reject(RejectReason::Duplicate),
        }
        if let Err(e) = f.verify(self.rating_pow()) {
            return ReceiveOutcome::reject(RejectReason::Invalid(e));
        }
        let trusted = self.trust.trust(&who).is_trusted();
        if !self.flag_limiter.allow(&who, now) || (!trusted && !self.stranger_flags.allow(&[0xff; 32], now)) {
            return ReceiveOutcome::reject(RejectReason::RateLimited);
        }
        let trust = &self.trust;
        match self.flags.take(f.clone(), hops, now, |k| trust.trust(k).is_trusted()) {
            Took::Kept => {
                let relay = (hops < self.hop_limit_for(&who)).then(|| Packet { hops: hops + 1, payload: Payload::Flag(f.clone()) });
                ReceiveOutcome { accepted: true, rejected: None, relay }
            }
            Took::Duplicate | Took::Early => ReceiveOutcome::reject(RejectReason::Duplicate),
            Took::Rejected(why) => ReceiveOutcome::reject(RejectReason::Invalid(crate::Error::Limit(why))),
        }
    }

    /// Flags to pass on to a neighbour (take-backs too, so they spread).
    pub fn flags_to_share(&self, now: u64) -> Vec<Packet> {
        let me = self.identity.id();
        let mut v: Vec<&(crate::flags::Flag, u8)> = self
            .flags
            .all()
            .filter(|(f, _)| f.expires_at() > now)
            .filter(|(f, _)| self.trust.trust(&f.flagger_id()) != Trust::Flagged)
            .filter(|(f, h)| *h < self.hop_limit_for(&f.flagger_id()))
            .filter(|(f, _)| self.market.get(&f.listing).is_some())
            .collect();
        v.sort_by_key(|(f, _)| f.at);
        v.into_iter()
            .map(|(f, h)| Packet { hops: if f.flagger_id() == me { 0 } else { h.saturating_add(1) }, payload: Payload::Flag(f.clone()) })
            .collect()
    }

    /// The scam flags on a job or listing, as this device sees them.
    pub fn flag_summary(&self, listing: &ListingId) -> crate::flags::FlagSummary {
        let t = &self.trust;
        self.flags.summary(listing, &self.identity.id(), |k| t.trust(k).is_trusted(), |k| t.trust(k) == Trust::Flagged)
    }

    fn receive_app_listing(&mut self, a: &crate::apps::AppListing, hops: u8, now: u64) -> ReceiveOutcome {
        let id = a.listing.id();
        if self.market.app(&id).is_some() {
            return ReceiveOutcome::reject(RejectReason::Duplicate);
        }
        let seller = a.listing.seller();
        if self.trust.trust(&seller) == Trust::Flagged {
            return ReceiveOutcome::reject(RejectReason::Flagged);
        }
        if let Err(e) = a.verify(self.cfg.policy.min_pow_bits) {
            return ReceiveOutcome::reject(RejectReason::Invalid(e));
        }
        if a.listing.expires_at <= now {
            return ReceiveOutcome::reject(RejectReason::Expired);
        }
        let trusted = self.trust.trust(&seller).is_trusted();
        if !self.listing_limiter.allow(&seller, now) || (!trusted && !self.stranger_listings.allow(&[0xff; 32], now)) {
            return ReceiveOutcome::reject(RejectReason::RateLimited);
        }
        let trust = &self.trust;
        match self.market.take_app_listing(a.clone(), hops, now, |k| trust.trust(k).is_trusted()) {
            Took::Kept => {
                let relay = (hops < self.hop_limit_for(&seller)).then(|| Packet { hops: hops + 1, payload: Payload::AppListing(a.clone()) });
                ReceiveOutcome { accepted: true, rejected: None, relay }
            }
            Took::Duplicate | Took::Early => ReceiveOutcome::reject(RejectReason::Duplicate),
            Took::Rejected(why) => ReceiveOutcome::reject(RejectReason::Invalid(crate::Error::Limit(why))),
        }
    }

    /// The seller changing their listing: `renew` puts it up for another 30
    /// days from now. Returns the packet to send.
    pub fn update_listing(&mut self, id: &ListingId, status: ListingStatus, renew: bool, seller_keys: Option<Vec<u8>>, now: u64) -> Result<Packet> {
        let me = self.identity.id();
        let held = self.market.get(id).ok_or(crate::Error::Limit("that listing isn't here any more"))?;
        if held.listing.seller() != me {
            return Err(crate::Error::Limit("only the seller can change a listing"));
        }
        let expires_at = if renew { now + LISTING_LIFETIME_SECS } else { held.expires_at() };
        if expires_at <= now {
            return Err(crate::Error::Limit("this listing has run out: renew it to put it back up"));
        }
        if !held.showing(now) && status != ListingStatus::Removed && self.market.up_by(&me, now) >= MAX_LISTINGS_PER_SELLER {
            return Err(crate::Error::Limit("you have 20 listings up: mark some sold or take them down first"));
        }
        // Always newer than the last word, even if two changes share a second.
        let at = held.update.as_ref().map(|u| now.max(u.at + 1)).unwrap_or(now);
        let u = ListingUpdate::create(&self.identity, *id, status, expires_at.max(at + 1), seller_keys, at)?;
        let packet = Packet { hops: 0, payload: Payload::ListingUpdate(u.clone()) };
        packet.encode()?;
        match self.market.take_update(u, now) {
            Took::Kept => Ok(packet),
            Took::Rejected(why) => Err(crate::Error::Limit(why)),
            _ => Err(crate::Error::Limit("couldn't change that listing")),
        }
    }

    // ---------- Community alerts ----------

    /// Someone whose alert travels far and shows loudly: you, someone you
    /// met, or someone vouched for by people you met (two steps at most).
    pub fn alert_author_trusted(&self, who: &KeyId) -> bool {
        matches!(self.trust.trust(who), Trust::Me | Trust::Verified | Trust::Vouched { depth: 1 })
    }

    /// Trusted, as this device sees it: a trusted author, or confirmed by
    /// people this device trusts, and not called a false alarm by them.
    pub fn alert_trusted(&self, h: &crate::alerts::HeldAlert) -> bool {
        let t = &self.trust;
        let (confirms, falses) = h.tally(|k| t.trust(k).is_trusted());
        if falses >= crate::alerts::FALSE_TO_DEMOTE && falses > confirms {
            return false;
        }
        self.alert_author_trusted(&h.alert.author_id()) || confirms >= crate::alerts::CONFIRMS_TO_TRUST
    }

    fn alert_hop_limit(&self, h: &crate::alerts::HeldAlert) -> u8 {
        if self.alert_trusted(h) { crate::alerts::FAR_HOPS } else { crate::alerts::NEAR_HOPS }
    }

    /// The next version number for one of your alerts (0 for a new one).
    pub fn alert_next_seq(&self, key: &crate::alerts::AlertKey) -> u32 {
        self.alerts.get(key).map(|h| h.alert.draft.seq + 1).unwrap_or(0)
    }

    /// Keeps and sends an alert you wrote (its work already done, see
    /// [`crate::alerts::mine`]). Returns the packet to send.
    pub fn publish_alert(&mut self, a: crate::alerts::Alert, now: u64) -> Result<Packet> {
        if a.author_id() != self.identity.id() {
            return Err(crate::Error::Limit("not your alert"));
        }
        a.verify(self.cfg.policy.alert_pow_bits, now)?;
        let packet = Packet { hops: 0, payload: Payload::Alert(a.clone()) };
        packet.encode()?;
        match self.alerts.take(a, 0, now, |_| true) {
            crate::alerts::Took::Kept => Ok(packet),
            crate::alerts::Took::Duplicate => Err(crate::Error::Limit("that update is already out")),
            crate::alerts::Took::Rejected(why) => Err(crate::Error::Limit(why)),
        }
    }

    /// "I see this too" (1), "False alarm" (2) or take your vote back (0).
    pub fn vote_alert(&mut self, key: &crate::alerts::AlertKey, says: u8, now: u64) -> Result<Packet> {
        let me = self.identity.id();
        let h = self.alerts.get(key).ok_or(crate::Error::Limit("that alert isn't here any more"))?;
        if h.alert.author_id() == me {
            return Err(crate::Error::Limit("you can't vote on your own alert"));
        }
        let at = h.votes.get(&me).map(|(v, _)| now.max(v.at + 1)).unwrap_or(now);
        let v = crate::alerts::AlertVote::create(&self.identity, *key, says, at, self.rating_pow())?;
        let packet = Packet { hops: 0, payload: Payload::AlertVote(v.clone()) };
        packet.encode()?;
        match self.alerts.vote(v, 0, |_| true) {
            crate::alerts::Took::Kept => Ok(packet),
            crate::alerts::Took::Duplicate => Err(crate::Error::Limit("you just did that")),
            crate::alerts::Took::Rejected(why) => Err(crate::Error::Limit(why)),
        }
    }

    fn receive_alert(&mut self, a: &crate::alerts::Alert, hops: u8, now: u64) -> ReceiveOutcome {
        let who = a.author_id();
        if self.trust.trust(&who) == Trust::Flagged {
            return ReceiveOutcome::reject(RejectReason::Flagged);
        }
        if self.alerts.get(&a.key()).is_some_and(|h| h.alert.draft.seq >= a.draft.seq) {
            return ReceiveOutcome::reject(RejectReason::Duplicate);
        }
        if a.draft.expires_at <= now {
            return ReceiveOutcome::reject(RejectReason::Expired);
        }
        if let Err(e) = a.verify(self.cfg.policy.alert_pow_bits, now) {
            return ReceiveOutcome::reject(RejectReason::Invalid(e));
        }
        // New alerts from strangers share one small allowance (updates to an
        // alert already held don't use it).
        let is_new = self.alerts.get(&a.key()).is_none();
        if is_new && !self.trust.trust(&who).is_trusted() && !self.stranger_alerts.allow(&[0xff; 32], now) {
            return ReceiveOutcome::reject(RejectReason::RateLimited);
        }
        let trust = &self.trust;
        match self.alerts.take(a.clone(), hops, now, |k| trust.trust(k).is_trusted()) {
            crate::alerts::Took::Kept => {
                let limit = self.alerts.get(&a.key()).map(|h| self.alert_hop_limit(h)).unwrap_or(crate::alerts::NEAR_HOPS);
                let relay = (hops < limit).then(|| Packet { hops: hops + 1, payload: Payload::Alert(a.clone()) });
                ReceiveOutcome { accepted: true, rejected: None, relay }
            }
            crate::alerts::Took::Duplicate => ReceiveOutcome::reject(RejectReason::Duplicate),
            crate::alerts::Took::Rejected(why) => ReceiveOutcome::reject(RejectReason::Invalid(crate::Error::Limit(why))),
        }
    }

    fn receive_alert_vote(&mut self, v: &crate::alerts::AlertVote, hops: u8, now: u64) -> ReceiveOutcome {
        let who = v.voter_id();
        if self.trust.trust(&who) == Trust::Flagged {
            return ReceiveOutcome::reject(RejectReason::Flagged);
        }
        let Some(h) = self.alerts.get(&v.alert) else {
            return ReceiveOutcome::reject(RejectReason::Duplicate);
        };
        if h.votes.get(&who).is_some_and(|(old, _)| old.at >= v.at) {
            return ReceiveOutcome::reject(RejectReason::Duplicate);
        }
        if v.at > now + self.cfg.policy.clock_skew_secs {
            return ReceiveOutcome::reject(RejectReason::FromFuture);
        }
        if let Err(e) = v.verify(self.rating_pow()) {
            return ReceiveOutcome::reject(RejectReason::Invalid(e));
        }
        let trusted = self.trust.trust(&who).is_trusted();
        if !self.alert_vote_limiter.allow(&who, now) || (!trusted && !self.stranger_alert_votes.allow(&[0xff; 32], now)) {
            return ReceiveOutcome::reject(RejectReason::RateLimited);
        }
        let trust = &self.trust;
        match self.alerts.vote(v.clone(), hops, |k| trust.trust(k).is_trusted()) {
            crate::alerts::Took::Kept => {
                // A vote travels as far as its alert now does (confirmations
                // can make it reach further).
                let limit = self.alerts.get(&v.alert).map(|h| self.alert_hop_limit(h)).unwrap_or(crate::alerts::NEAR_HOPS);
                let relay = (hops < limit).then(|| Packet { hops: hops + 1, payload: Payload::AlertVote(v.clone()) });
                ReceiveOutcome { accepted: true, rejected: None, relay }
            }
            crate::alerts::Took::Duplicate => ReceiveOutcome::reject(RejectReason::Duplicate),
            crate::alerts::Took::Rejected(why) => ReceiveOutcome::reject(RejectReason::Invalid(crate::Error::Limit(why))),
        }
    }

    /// Alerts and their votes to pass on when meeting someone: everything
    /// still live that hasn't gone as far as it may.
    pub fn alerts_to_share(&self, now: u64) -> Vec<Packet> {
        let me = self.identity.id();
        let mut out = Vec::new();
        let mut held: Vec<&crate::alerts::HeldAlert> = self
            .alerts
            .all()
            .filter(|h| h.alert.draft.expires_at > now)
            .filter(|h| self.trust.trust(&h.alert.author_id()) != Trust::Flagged)
            .collect();
        held.sort_by_key(|h| h.first_seen);
        for h in held {
            let limit = self.alert_hop_limit(h);
            let mine = h.alert.author_id() == me;
            if mine || h.hops < limit {
                out.push(Packet { hops: if mine { 0 } else { h.hops.saturating_add(1) }, payload: Payload::Alert(h.alert.clone()) });
            }
            for (v, vh) in h.votes.values() {
                if self.trust.trust(&v.voter_id()) == Trust::Flagged {
                    continue;
                }
                let own = v.voter_id() == me;
                if own || *vh < limit {
                    out.push(Packet { hops: if own { 0 } else { vh.saturating_add(1) }, payload: Payload::AlertVote(v.clone()) });
                }
            }
        }
        out
    }

    fn hop_limit_for(&self, who: &KeyId) -> u8 {
        if self.trust.trust(who).is_trusted() { self.cfg.policy.max_hops } else { self.cfg.policy.unvouched_max_hops }
    }

    fn receive_listing(&mut self, l: &Listing, hops: u8, now: u64) -> ReceiveOutcome {
        let seller = l.seller();
        if self.market.get(&l.id()).is_some() {
            return ReceiveOutcome::reject(RejectReason::Duplicate);
        }
        if self.trust.trust(&seller) == Trust::Flagged {
            return ReceiveOutcome::reject(RejectReason::Flagged);
        }
        if let Err(e) = l.verify(self.cfg.policy.min_pow_bits) {
            return ReceiveOutcome::reject(RejectReason::Invalid(e));
        }
        if l.expires_at <= now {
            return ReceiveOutcome::reject(RejectReason::Expired);
        }
        let trusted = self.trust.trust(&seller).is_trusted();
        if !self.listing_limiter.allow(&seller, now) || (!trusted && !self.stranger_listings.allow(&[0xff; 32], now)) {
            return ReceiveOutcome::reject(RejectReason::RateLimited);
        }
        let trust = &self.trust;
        match self.market.take_listing(l.clone(), hops, now, |k| trust.trust(k).is_trusted()) {
            Took::Kept => {
                let relay = (hops < self.hop_limit_for(&seller)).then(|| Packet { hops: hops + 1, payload: Payload::Listing(l.clone()) });
                ReceiveOutcome { accepted: true, rejected: None, relay }
            }
            Took::Duplicate => ReceiveOutcome::reject(RejectReason::Duplicate),
            Took::Early => ReceiveOutcome { accepted: true, rejected: None, relay: None },
            Took::Rejected(why) => ReceiveOutcome::reject(RejectReason::Invalid(crate::Error::Limit(why))),
        }
    }

    fn receive_listing_update(&mut self, u: &ListingUpdate, hops: u8, now: u64) -> ReceiveOutcome {
        let seller = u.author.sign_pk;
        if self.trust.trust(&seller) == Trust::Flagged {
            return ReceiveOutcome::reject(RejectReason::Flagged);
        }
        if self.market.get(&u.listing).and_then(|h| h.update.as_ref()).is_some_and(|old| old.at >= u.at) {
            return ReceiveOutcome::reject(RejectReason::Duplicate);
        }
        if let Err(e) = u.verify() {
            return ReceiveOutcome::reject(RejectReason::Invalid(e));
        }
        if !self.listing_update_limiter.allow(&seller, now) {
            return ReceiveOutcome::reject(RejectReason::RateLimited);
        }
        match self.market.take_update(u.clone(), now) {
            Took::Kept => {
                let relay = (hops < self.hop_limit_for(&seller)).then(|| Packet { hops: hops + 1, payload: Payload::ListingUpdate(u.clone()) });
                ReceiveOutcome { accepted: true, rejected: None, relay }
            }
            // Kept aside until its listing turns up; not passed on.
            Took::Early => ReceiveOutcome { accepted: true, rejected: None, relay: None },
            Took::Duplicate => ReceiveOutcome::reject(RejectReason::Duplicate),
            Took::Rejected(why) => ReceiveOutcome::reject(RejectReason::Invalid(crate::Error::Limit(why))),
        }
    }

    /// Listings (and their latest changes) to hand a neighbour who just came
    /// into range. Taken-down listings send only the "taken down", so it
    /// reaches phones still showing them.
    pub fn listings_to_share(&self, now: u64) -> Vec<Packet> {
        let mut held: Vec<&Held> = self
            .market
            .all()
            .filter(|h| h.expires_at() > now)
            .filter(|h| self.trust.trust(&h.listing.seller()) != Trust::Flagged)
            .filter(|h| h.hops < self.hop_limit_for(&h.listing.seller()))
            .collect();
        held.sort_by_key(|h| h.listing.created_at);
        let me = self.identity.id();
        let mut out = Vec::new();
        for h in held {
            // Your own go out as fresh from you; others' one hop further on.
            let hops = if h.listing.seller() == me { 0 } else { h.hops.saturating_add(1) };
            if h.status() != ListingStatus::Removed {
                // A listing that sells an app always travels with its app.
                // A job post always travels with its details (it can't be
                // shown without them), and so does an app.
                let id = h.listing.id();
                let payload = match (self.market.app_listing(&id), self.market.job_listing(&id)) {
                    (Some(a), _) => Payload::AppListing(a),
                    (_, Some(j)) => Payload::JobListing(j),
                    _ => Payload::Listing(h.listing.clone()),
                };
                out.push(Packet { hops, payload });
            }
            if let Some(u) = &h.update {
                out.push(Packet { hops, payload: Payload::ListingUpdate(u.clone()) });
            }
        }
        out
    }

    /// What's for sale, newest first: listings that are up (for sale or
    /// sold), from people you haven't blocked. `include_unvouched: false`
    /// narrows it to people you trust.
    pub fn listings(&self, include_unvouched: bool, now: u64) -> Vec<(&Held, Trust)> {
        let me = self.identity.id();
        let mut v: Vec<(&Held, Trust)> = self
            .market
            .all()
            .filter(|h| h.showing(now))
            .map(|h| (h, self.trust.trust(&h.listing.seller())))
            .filter(|(_, t)| *t != Trust::Flagged)
            .filter(|(h, t)| include_unvouched || t.is_trusted() || h.listing.seller() == me)
            .collect();
        v.sort_by_key(|(h, _)| std::cmp::Reverse(h.update.as_ref().map(|u| u.at.max(h.listing.created_at)).unwrap_or(h.listing.created_at)));
        v
    }

    /// Your own listings, including ones that ran out (to renew).
    pub fn my_listings(&self) -> Vec<&Held> {
        let me = self.identity.id();
        let mut v: Vec<&Held> = self.market.all().filter(|h| h.listing.seller() == me && h.status() != ListingStatus::Removed).collect();
        v.sort_by_key(|h| std::cmp::Reverse(h.listing.created_at));
        v
    }

    // ---------- Reputation ----------

    /// Proof of work an alert needs on this device's mesh.
    pub fn alert_pow_bits(&self) -> u8 {
        self.cfg.policy.alert_pow_bits
    }

    fn rating_pow(&self) -> u8 {
        self.cfg.policy.min_pow_bits.saturating_sub(RATING_POW_DISCOUNT)
    }

    /// Rates the other side of a deal you were in; returns the packet to send.
    /// Rating the same deal again replaces your earlier word.
    pub fn rate(&mut self, deal: Deal, good: bool, note: &str, now: u64) -> Result<Packet> {
        let r = Rating::create(&self.identity, deal, good, note, now, self.rating_pow())?;
        let packet = Packet { hops: 0, payload: Payload::Rating(r.clone()) };
        packet.encode()?;
        match self.ratings.take(r, 0, now, |_| true) {
            crate::market::Took::Kept => Ok(packet),
            crate::market::Took::Duplicate => Err(crate::Error::Limit("you just rated that")),
            _ => Err(crate::Error::Limit("couldn't save that rating")),
        }
    }

    fn receive_rating(&mut self, r: &Rating, hops: u8, now: u64) -> ReceiveOutcome {
        let rater = r.rater_id();
        if self.trust.trust(&rater) == Trust::Flagged {
            return ReceiveOutcome::reject(RejectReason::Flagged);
        }
        let key_known = self.ratings.by(&r.deal.id(), &rater).is_some_and(|old| old.at >= r.at);
        if key_known {
            return ReceiveOutcome::reject(RejectReason::Duplicate);
        }
        if let Err(e) = r.verify(self.rating_pow()) {
            return ReceiveOutcome::reject(RejectReason::Invalid(e));
        }
        let trusted = self.trust.trust(&rater).is_trusted();
        if !self.rating_limiter.allow(&rater, now) || (!trusted && !self.stranger_ratings.allow(&[0xff; 32], now)) {
            return ReceiveOutcome::reject(RejectReason::RateLimited);
        }
        let trust = &self.trust;
        match self.ratings.take(r.clone(), hops, now, |k| trust.trust(k).is_trusted()) {
            crate::market::Took::Kept => {
                let relay = (hops < self.hop_limit_for(&rater)).then(|| Packet { hops: hops + 1, payload: Payload::Rating(r.clone()) });
                ReceiveOutcome { accepted: true, rejected: None, relay }
            }
            crate::market::Took::Duplicate => ReceiveOutcome::reject(RejectReason::Duplicate),
            crate::market::Took::Rejected(why) => ReceiveOutcome::reject(RejectReason::Invalid(crate::Error::Limit(why))),
            crate::market::Took::Early => ReceiveOutcome::reject(RejectReason::Duplicate),
        }
    }

    /// Ratings to hand a neighbour who just came into range.
    pub fn ratings_to_share(&self, now: u64) -> Vec<Packet> {
        let me = self.identity.id();
        let mut v: Vec<&(Rating, u8)> = self
            .ratings
            .all()
            .filter(|(r, _)| r.expires_at() > now)
            .filter(|(r, _)| self.trust.trust(&r.rater_id()) != Trust::Flagged)
            .filter(|(r, h)| *h < self.hop_limit_for(&r.rater_id()))
            .collect();
        v.sort_by_key(|(r, _)| r.at);
        v.into_iter()
            .map(|(r, h)| Packet { hops: if r.rater_id() == me { 0 } else { h.saturating_add(1) }, payload: Payload::Rating(r.clone()) })
            .collect()
    }

    /// `who`'s reputation from the deals rated on this phone. Ratings by
    /// people you've blocked don't count.
    pub fn reputation(&self, who: &KeyId) -> Reputation {
        let t = &self.trust;
        let me = self.identity.id();
        // Your own word counts, but not as "from people vouched for".
        self.ratings.reputation(who, |k| *k != me && t.trust(k).is_trusted(), |k| t.trust(k) == Trust::Flagged)
    }

    /// Housekeeping: melts expired posts and forgets idle rate buckets.
    pub fn tick(&mut self, now: u64) -> usize {
        self.limiter.prune(now);
        self.market.prune(now);
        self.ratings.prune(now);
        self.flags.prune(now);
        self.alerts.expire(now);
        let market = &self.market;
        self.flags.keep_listings(|id| market.get(id).is_some());
        self.store.prune(now)
    }

    /// The feed, newest first. Everyone's posts are included by default;
    /// `include_unvouched: false` narrows it to people you trust.
    pub fn timeline(&self, filter: &TimelineFilter, include_unvouched: bool) -> Vec<TimelineItem<'_>> {
        self.store
            .timeline(filter)
            .into_iter()
            .map(|stored| TimelineItem { trust: self.trust.trust(&stored.post.author.sign_pk), stored })
            .filter(|i| i.trust != Trust::Flagged)
            .filter(|i| include_unvouched || i.trust.is_trusted())
            .collect()
    }
}

#[cfg(test)]
mod alert_tests {
    use super::*;
    use crate::alerts::{Alert, AlertDraft, VOTE_CONFIRM, VOTE_FALSE};
    use crate::identity::KeyKind;

    const T0: u64 = 1_790_000_000;

    fn node(cfg_bits: u8) -> Node {
        let cfg = NodeConfig {
            policy: crate::policy::RelayPolicy { min_pow_bits: 8, alert_pow_bits: cfg_bits, ..Default::default() },
            ..NodeConfig::default()
        };
        Node::new(Identity::generate(KeyKind::Human, T0), cfg)
    }

    fn alert_from(who: &Identity, series: u8) -> Alert {
        let d = AlertDraft {
            series: [series; 16],
            seq: 0,
            kind: 0,
            area: "Glenmore".into(),
            text: "Smoke on the ridge.".into(),
            at: T0,
            expires_at: T0 + 3600,
            all_clear: false,
        };
        Alert::create(who, d, T0, 6).unwrap()
    }

    /// A stranger's alert is quiet until people you trust confirm it, and
    /// "False alarm" from people you trust quiets it again.
    #[test]
    fn people_you_trust_decide_how_loud_an_alert_is() {
        let mut me = node(6);
        let stranger = Identity::generate(KeyKind::Human, T0);
        let a = alert_from(&stranger, 1);
        let key = a.key();
        assert!(me.receive(&Packet { hops: 2, payload: Payload::Alert(a) }, T0).accepted);
        assert!(!me.alert_trusted(me.alerts.get(&key).unwrap()));

        let mut friends: Vec<Node> = (0..4).map(|_| node(6)).collect();
        for f in &friends {
            me.verify_in_person(f.identity().public(), T0).unwrap();
        }
        for f in friends.iter_mut().take(2) {
            let v = crate::alerts::AlertVote::create(f.identity(), key, VOTE_CONFIRM, T0 + 1, 8).unwrap();
            assert!(me.receive(&Packet { hops: 1, payload: Payload::AlertVote(v) }, T0 + 1).accepted);
        }
        assert!(me.alert_trusted(me.alerts.get(&key).unwrap()), "two people you met confirmed it");

        for f in friends.iter_mut().skip(1) {
            let v = crate::alerts::AlertVote::create(f.identity(), key, VOTE_FALSE, T0 + 2, 8).unwrap();
            assert!(me.receive(&Packet { hops: 1, payload: Payload::AlertVote(v) }, T0 + 2).accepted);
        }
        assert!(!me.alert_trusted(me.alerts.get(&key).unwrap()), "three of them now say it's a false alarm");
    }

    /// Someone you met: loud and far straight away.
    #[test]
    fn an_alert_from_someone_you_met_is_trusted_straight_away() {
        let mut me = node(6);
        let friend = Identity::generate(KeyKind::Human, T0);
        me.verify_in_person(friend.public(), T0).unwrap();
        let a = alert_from(&friend, 1);
        let key = a.key();
        let r = me.receive(&Packet { hops: 12, payload: Payload::Alert(a) }, T0);
        assert!(r.accepted && r.relay.is_some(), "still travelling at 12 hops");
        assert!(me.alert_trusted(me.alerts.get(&key).unwrap()));
    }
}
