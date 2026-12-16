//! The chat client: one per device. It holds the device's Olm account, its
//! conversations and groups, and turns messages into sealed envelopes and back.

use std::collections::{HashMap, HashSet, VecDeque};

use ed25519_dalek::Signature;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use treeline_core::identity::{Identity, KeyId, KeyKind, PublicIdentity};
use treeline_core::post::{MediaRef, MAX_MEDIA};
use vodozemac::megolm::{GroupSession, InboundGroupSession, MegolmMessage, SessionConfig as MegolmConfig, SessionKey};
use vodozemac::olm::{Account, OlmMessage, Session, SessionConfig};
use vodozemac::Curve25519PublicKey;

use crate::keys::ChatKeys;
use crate::seal::{self, Envelope, ENVELOPE_POW_BITS, MAX_ENVELOPE_LIFETIME};
use crate::ChatError;

pub type MessageId = [u8; 16];
pub type GroupId = [u8; 16];

pub const MESSAGE_MAX_CHARS: usize = 4_000;
pub const GROUP_NAME_MAX: usize = 80;
pub const GROUP_MAX_MEMBERS: usize = 256;
/// Group invites held at once from people not paired back (oldest go first).
pub const MAX_INVITES: usize = 50;
/// A member's group key is replaced after this many messages...
pub const ROTATE_AFTER_MESSAGES: u32 = 100;
/// ...or this long, whichever comes first.
pub const ROTATE_AFTER_SECS: u64 = 7 * 86_400;
/// How long private messages wait on the mesh for their recipient.
pub const DEFAULT_LIFETIME: u64 = MAX_ENVELOPE_LIFETIME;
const SEEN_MAX: usize = 20_000;
const PENDING_MAX: usize = 256;
/// Unopened envelopes kept to try again (see `ChatClient::unopened`).
const UNOPENED_MAX: usize = 1_024;
const OLD_SESSIONS_KEPT: usize = 4;

const GROUP_STATE_DOMAIN: &[u8] = b"treeline/ext/group-state/v1";
const GROUP_STATE_DOMAIN_V2: &[u8] = b"treeline/ext/group-state/v2";
/// Longest group description.
pub const GROUP_ABOUT_MAX: usize = 300;
/// Members' chat keys per envelope when a group's keys are handed round.
const KEYS_PER_BUNDLE: usize = 40;

fn random16() -> [u8; 16] {
    let mut b = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut b);
    b
}

fn random32() -> [u8; 32] {
    let mut b = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut b);
    b
}

// ---------- What travels inside ----------

/// A group's membership and settings as builds 1 to 45 sent them: one admin,
/// nothing else. Still read from older saves and devices, then upgraded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupStateV1 {
    pub id: GroupId,
    pub name: String,
    pub admin: PublicIdentity,
    pub epoch: u32,
    pub members: Vec<PublicIdentity>,
    pub allows_machines: bool,
    pub outer_key: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedGroupStateV1 {
    pub state: GroupStateV1,
    pub sig: Signature,
}

impl SignedGroupStateV1 {
    /// Checks it the way builds 1 to 45 did, then turns it into the new form.
    pub(crate) fn verify_and_upgrade(&self) -> Result<GroupState, ChatError> {
        let s = &self.state;
        s.admin.verify().map_err(ChatError::Core)?;
        if s.admin.kind != KeyKind::Human {
            return Err(ChatError::Group("only a person can run a group"));
        }
        let bytes = postcard::to_allocvec(s).map_err(|_| ChatError::Encoding)?;
        s.admin.verify_ext(GROUP_STATE_DOMAIN, &bytes, &self.sig).map_err(ChatError::Core)?;
        let up = self.state.clone().upgrade();
        up.check_shape()?;
        Ok(up)
    }
}

impl GroupStateV1 {
    pub(crate) fn upgrade(self) -> GroupState {
        GroupState {
            id: self.id,
            name: self.name,
            about: String::new(),
            owner: self.admin.sign_pk,
            admins: vec![],
            signer: self.admin,
            epoch: self.epoch,
            members: self.members,
            allows_machines: self.allows_machines,
            only_admins_post: false,
            closed: false,
            outer_key: self.outer_key,
        }
    }
}

/// The group's membership and settings, signed by whoever made this change
/// (the owner or an admin, or a member leaving). Only ever sent inside Olm,
/// so the outer key it carries stays secret. (Build 46: owner, admins and
/// settings. Before, one admin and nothing else.)
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupState {
    pub id: GroupId,
    pub name: String,
    /// A short description, shown in the group's info.
    pub about: String,
    /// Made the group, or was handed it. Can do everything, including
    /// choosing admins, handing the group on and closing it.
    pub owner: KeyId,
    /// Can add and remove members (not the owner or other admins), rename
    /// the group and change its settings. Never includes the owner.
    pub admins: Vec<KeyId>,
    /// Who signed this version.
    pub signer: PublicIdentity,
    /// Goes up by one with every change.
    pub epoch: u32,
    pub members: Vec<PublicIdentity>,
    pub allows_machines: bool,
    /// Only the owner and admins can send messages (an announcement group).
    pub only_admins_post: bool,
    /// The owner closed the group: nobody can send any more, and it can't
    /// be changed again. Members keep what they have.
    pub closed: bool,
    pub outer_key: [u8; 32],
}

impl GroupState {
    pub fn is_member(&self, k: &KeyId) -> bool {
        self.members.iter().any(|m| m.sign_pk == *k)
    }

    /// The owner or an admin.
    pub fn is_admin(&self, k: &KeyId) -> bool {
        *k == self.owner || self.admins.contains(k)
    }

    pub fn can_post(&self, k: &KeyId) -> bool {
        !self.closed && self.is_member(k) && (!self.only_admins_post || self.is_admin(k))
    }

    fn check_shape(&self) -> Result<(), ChatError> {
        if self.name.chars().count() > GROUP_NAME_MAX
            || self.about.chars().count() > GROUP_ABOUT_MAX
            || self.members.is_empty()
            || self.members.len() > GROUP_MAX_MEMBERS
        {
            return Err(ChatError::Group("bad name, description or member count"));
        }
        let mut seen = HashSet::new();
        for m in &self.members {
            m.verify().map_err(ChatError::Core)?;
            if !seen.insert(m.sign_pk) {
                return Err(ChatError::Group("duplicate member"));
            }
            if m.kind == KeyKind::Machine && !self.allows_machines {
                return Err(ChatError::Group("this group doesn't allow AI members"));
            }
        }
        let owner = self.members.iter().find(|m| m.sign_pk == self.owner).ok_or(ChatError::Group("the owner must be a member"))?;
        if owner.kind != KeyKind::Human {
            return Err(ChatError::Group("only a person can own a group"));
        }
        let mut admins = HashSet::new();
        for a in &self.admins {
            let m = self.members.iter().find(|m| m.sign_pk == *a).ok_or(ChatError::Group("admins must be members"))?;
            if *a == self.owner || !admins.insert(*a) || m.kind != KeyKind::Human {
                return Err(ChatError::Group("bad admin list"));
            }
        }
        Ok(())
    }

    /// Whether `new` may follow `self`: it must be newer, and signed by
    /// someone allowed to make that change.
    /// - The owner can change anything (until the group is closed).
    /// - An admin can add and remove members (not the owner or an admin),
    ///   rename, describe and set who can post. Not admins, owner or closing.
    /// - Anyone can leave: a version without them, signed by them, with
    ///   nothing else changed.
    pub fn allows(&self, new: &GroupState) -> bool {
        let s = new.signer.sign_pk;
        if new.id != self.id || new.epoch <= self.epoch || self.closed || !self.is_member(&s) {
            return false;
        }
        if s == self.owner {
            return true;
        }
        let old_ids: HashSet<KeyId> = self.members.iter().map(|m| m.sign_pk).collect();
        let new_ids: HashSet<KeyId> = new.members.iter().map(|m| m.sign_pk).collect();
        let removed: Vec<KeyId> = old_ids.difference(&new_ids).copied().collect();
        let added = new_ids.difference(&old_ids).count();
        let same_settings = new.name == self.name
            && new.about == self.about
            && new.only_admins_post == self.only_admins_post
            && new.allows_machines == self.allows_machines
            && !new.closed
            && new.owner == self.owner;
        // Leaving.
        if removed == [s] && added == 0 && same_settings {
            let left: Vec<KeyId> = self.admins.iter().copied().filter(|a| *a != s).collect();
            return new.admins == left;
        }
        // An admin's change.
        self.admins.contains(&s)
            && new.owner == self.owner
            && new.admins == self.admins
            && new.allows_machines == self.allows_machines
            && !new.closed
            && removed.iter().all(|r| !self.is_admin(r))
    }
}

/// What changed in a group, for the line in the conversation ("Sam added
/// Dana", "Sam made Lee an admin").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupChange {
    Added(KeyId),
    Removed(KeyId),
    Left(KeyId),
    Renamed(String),
    About(String),
    AdminOn(KeyId),
    AdminOff(KeyId),
    Owner(KeyId),
    OnlyAdminsPost(bool),
    Closed,
}

/// The changes between two versions of a group, made by `by`.
pub fn group_changes(old: &GroupState, new: &GroupState) -> Vec<GroupChange> {
    let by = new.signer.sign_pk;
    let mut out = Vec::new();
    if new.name != old.name {
        out.push(GroupChange::Renamed(new.name.clone()));
    }
    for m in &new.members {
        if !old.is_member(&m.sign_pk) {
            out.push(GroupChange::Added(m.sign_pk));
        }
    }
    for m in &old.members {
        if !new.is_member(&m.sign_pk) {
            out.push(if m.sign_pk == by { GroupChange::Left(m.sign_pk) } else { GroupChange::Removed(m.sign_pk) });
        }
    }
    if new.owner != old.owner {
        out.push(GroupChange::Owner(new.owner));
    }
    for a in &new.admins {
        if !old.admins.contains(a) && *a != old.owner {
            out.push(GroupChange::AdminOn(*a));
        }
    }
    for a in &old.admins {
        if !new.admins.contains(a) && new.is_member(a) && *a != new.owner {
            out.push(GroupChange::AdminOff(*a));
        }
    }
    if new.about != old.about {
        out.push(GroupChange::About(new.about.clone()));
    }
    if new.only_admins_post != old.only_admins_post {
        out.push(GroupChange::OnlyAdminsPost(new.only_admins_post));
    }
    if new.closed && !old.closed {
        out.push(GroupChange::Closed);
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedGroupState {
    pub state: GroupState,
    pub sig: Signature,
}

impl SignedGroupState {
    fn sign(signer: &Identity, state: GroupState) -> Result<Self, ChatError> {
        let bytes = postcard::to_allocvec(&state).map_err(|_| ChatError::Encoding)?;
        let sig = signer.sign_ext(GROUP_STATE_DOMAIN_V2, &bytes).map_err(ChatError::Core)?;
        Ok(SignedGroupState { state, sig })
    }

    fn verify(&self) -> Result<(), ChatError> {
        let s = &self.state;
        s.signer.verify().map_err(ChatError::Core)?;
        if s.signer.kind != KeyKind::Human {
            return Err(ChatError::Group("only a person can change a group"));
        }
        let bytes = postcard::to_allocvec(s).map_err(|_| ChatError::Encoding)?;
        s.signer.verify_ext(GROUP_STATE_DOMAIN_V2, &bytes, &self.sig).map_err(ChatError::Core)?;
        s.check_shape()
    }
}
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Body {
    /// A direct message.
    Message { id: MessageId, sent_at: u64, text: String, media: Vec<MediaRef> },
    /// "Your message `id` reached my device at `received_at`."
    Receipt { id: MessageId, received_at: u64 },
    /// Group created or membership changed (builds 1 to 45; still read).
    GroupState(SignedGroupStateV1),
    /// A member's Megolm sender key for a group.
    GroupKey { group: GroupId, epoch: u32, session_key: Vec<u8> },
    /// A group message (inside Megolm).
    GroupMessage { id: MessageId, sent_at: u64, text: String, media: Vec<MediaRef> },
    /// 👍 (1) 👎 (2) 🖕 (3) on message `id`, or 0 to take it back. In a DM
    /// it travels inside Olm, in a group inside Megolm. (Build 21.)
    Reaction { id: MessageId, emoji: u8, at: u64 },
    /// One piece of a private attachment (photo, voice note, video or file).
    /// The file travels inside the conversation's own encryption (Olm for a
    /// DM, Megolm for a group), as sealed mail like the messages, so relays
    /// carry it without being able to read it or tell who it's for. The
    /// message naming it (by its SHA-256) is sent first. (Build 24.)
    MediaPart { media: [u8; 32], index: u16, count: u16, bytes: Vec<u8> },
    /// Marketplace business between two people (an offer to buy, the
    /// seller's yes or no), as bytes the app checks itself. Only in DMs.
    /// (Build 33.)
    Market { bytes: Vec<u8> },
    /// Group created or changed, with roles and settings (build 46).
    GroupStateV2(SignedGroupState),
    /// Other members' chat keys, from whoever changed the group, so every
    /// member can reach every other one, not only the person who added them.
    /// Each set of keys is signed by its owner. (Build 46.)
    MemberKeys { group: GroupId, keys: Vec<ChatKeys> },
    /// "You were taken out of this group." Sent only to the people removed,
    /// who don't get the new version (it carries the new outer key).
    RemovedYou { group: GroupId, epoch: u32 },
}

/// Largest marketplace message.
pub const MARKET_MAX_BYTES: usize = 4 * 1024;

/// Bytes of a private attachment per piece (fits the largest envelope).
pub const MEDIA_PART_BYTES: usize = 48 * 1024;
/// The biggest private attachment, all files in one message together.
pub const MAX_PRIVATE_MEDIA_BYTES: usize = 3 * 1024 * 1024;
/// Pieces in one attachment, at most.
pub const MAX_MEDIA_PARTS: u16 = MAX_PRIVATE_MEDIA_BYTES.div_ceil(MEDIA_PART_BYTES) as u16;

/// Message reactions: none, 👍, 👎, 🖕 (the same set as on posts).
pub const MESSAGE_REACTIONS: u8 = 4;

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Inner {
    Personal {
        /// Included with first messages so the recipient can verify who it is.
        sender_keys: Option<ChatKeys>,
        sender_olm: [u8; 32],
        olm_type: u8,
        olm: Vec<u8>,
    },
    Group { group: GroupId, epoch: u32, sender_olm: [u8; 32], megolm: Vec<u8> },
}

// ---------- What the app sees ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatEvent {
    Message { from: KeyId, id: MessageId, sent_at: u64, received_at: u64, text: String, media: Vec<MediaRef> },
    Delivered { to: KeyId, id: MessageId, delivered_at: u64 },
    GroupJoined { group: GroupId, name: String, admin: KeyId, members: usize, allows_machines: bool },
    GroupChanged { group: GroupId, epoch: u32, members: usize },
    /// What a change did, and who made it (build 46).
    GroupUpdated { group: GroupId, by: KeyId, changes: Vec<GroupChange> },
    RemovedFromGroup { group: GroupId },
    GroupMessage {
        group: GroupId,
        from: KeyId,
        /// Show the AI badge.
        from_machine: bool,
        id: MessageId,
        sent_at: u64,
        received_at: u64,
        text: String,
        media: Vec<MediaRef>,
    },
    /// Someone who isn't an explicit contact tried to add us to a group.
    GroupInviteIgnored { from: KeyId },
    /// Someone we haven't paired back with (they scanned us, we didn't scan
    /// them) added us to a group: it waits for a yes or no (build 45).
    /// Before, the invite was dropped and their group never reached us.
    GroupInvite { group: GroupId, name: String, from: KeyId, members: usize },
    /// A reaction to a message (in a DM when `group` is None).
    Reaction { from: KeyId, group: Option<GroupId>, id: MessageId, emoji: u8, at: u64 },
    /// One piece of a private attachment (in a DM when `group` is None).
    MediaPart { from: KeyId, group: Option<GroupId>, media: [u8; 32], index: u16, count: u16, bytes: Vec<u8> },
    /// Marketplace business from someone (an offer, an accept, a decline).
    Market { from: KeyId, bytes: Vec<u8>, received_at: u64 },
}

fn part_ok(index: u16, count: u16, bytes: &[u8]) -> bool {
    (1..=MAX_MEDIA_PARTS).contains(&count) && index < count && !bytes.is_empty() && bytes.len() <= MEDIA_PART_BYTES
}

fn split_parts(bytes: &[u8]) -> Result<Vec<(u16, u16, Vec<u8>)>, ChatError> {
    if bytes.is_empty() || bytes.len() > MAX_PRIVATE_MEDIA_BYTES {
        return Err(ChatError::TooLarge);
    }
    let count = bytes.len().div_ceil(MEDIA_PART_BYTES) as u16;
    Ok(bytes.chunks(MEDIA_PART_BYTES).enumerate().map(|(i, c)| (i as u16, count, c.to_vec())).collect())
}

/// Sent / delivered times for one of our DMs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub to: KeyId,
    pub sent_at: u64,
    pub delivered_at: Option<u64>,
}

/// The result of opening an envelope.
#[derive(Debug, Default)]
pub struct Received {
    pub events: Vec<ChatEvent>,
    /// Envelopes to send in response (receipts, our group keys).
    pub replies: Vec<Envelope>,
    /// True if the envelope was for us (so a relay copy needn't be kept).
    pub was_for_us: bool,
}

pub(crate) struct Group {
    pub(crate) state: GroupState,
    /// The signed copy of `state`, to pass on to members who missed it.
    /// None for groups from before build 46 until their next change.
    pub(crate) signed: Option<SignedGroupState>,
    /// Outer keys of this and the previous epoch (for messages in flight).
    pub(crate) outer_keys: Vec<(u32, [u8; 32])>,
    pub(crate) outbound: GroupSession,
    pub(crate) outbound_started: u64,
    pub(crate) outbound_sent: u32,
    /// Inbound sender keys per member (newest last).
    pub(crate) inbound: HashMap<KeyId, Vec<InboundGroupSession>>,
    pub(crate) seen: HashSet<(String, u32)>,
}

impl Group {
    fn member(&self, id: &KeyId) -> Option<&PublicIdentity> {
        self.state.members.iter().find(|m| m.sign_pk == *id)
    }
}

pub struct ChatClient {
    pub(crate) me: PublicIdentity,
    pub(crate) account: Account,
    pub(crate) envelope_sk: [u8; 32],
    pub(crate) my_keys: ChatKeys,
    pub(crate) contacts: HashMap<KeyId, ChatKeys>,
    pub(crate) explicit: HashSet<KeyId>,
    pub(crate) by_olm: HashMap<[u8; 32], KeyId>,
    pub(crate) sessions: HashMap<KeyId, Vec<Session>>,
    pub(crate) sent: HashMap<MessageId, Delivery>,
    pub(crate) groups: HashMap<GroupId, Group>,
    pub(crate) pending_keys: VecDeque<(KeyId, GroupId, u32, Vec<u8>)>,
    pub(crate) pending_group: VecDeque<Envelope>,
    /// Group invites from people we haven't paired back with, waiting for a
    /// yes or no: group -> (from, state, when it came).
    pub(crate) invites: HashMap<GroupId, (KeyId, GroupState, Option<SignedGroupState>, u64)>,
    /// Members we owe our group key to but couldn't send it yet, because we
    /// didn't have their chat keys (they reach us through others). Sent as
    /// soon as their keys arrive (build 45 fix: before, they were skipped
    /// for good and could never read what we wrote).
    pub(crate) key_owed: HashMap<GroupId, HashSet<KeyId>>,
    /// Groups we said no to: their invites don't come back.
    pub(crate) declined: HashSet<GroupId>,
    /// Members we couldn't send a group's latest version to (no chat keys
    /// yet); sent when their keys arrive (build 46).
    pub(crate) state_owed: HashMap<GroupId, HashSet<KeyId>>,
    /// Groups we left, and the version we left at: older versions can't
    /// bring us back in (build 46).
    pub(crate) left: HashMap<GroupId, u32>,
    /// Recent envelopes nothing here could open. Group mail can arrive
    /// before the news that we're in the group (a phone that carried both
    /// hands them over in any order); these are tried again when we join a
    /// group or its key changes. Memory only. (Build 24 fix.)
    pub(crate) unopened: VecDeque<Envelope>,
    /// Envelope ids already processed, kept until the envelope expires.
    pub(crate) seen: HashMap<[u8; 32], u64>,
    /// First-contact key exchanges already used. Prekeys are reusable (so
    /// first contact works offline), so this is what stops a recorded first
    /// message from being replayed later.
    pub(crate) used_base_keys: HashSet<[u8; 32]>,
    /// Send "delivered" receipts automatically.
    pub send_receipts: bool,
    pub pow_bits: u8,
    /// Goes up whenever anything worth saving changes (see `save`).
    pub(crate) generation: u64,
}

fn olm_bytes(k: Curve25519PublicKey) -> [u8; 32] {
    k.to_bytes()
}

impl ChatClient {
    pub fn new(identity: &Identity, now: u64) -> Result<Self, ChatError> {
        let mut account = Account::new();
        account.generate_fallback_key();
        let prekey = account.fallback_key().values().next().copied().ok_or(ChatError::Crypto)?;
        account.mark_keys_as_published();
        let (envelope_sk, envelope_pk) = seal::envelope_keypair();
        let my_keys = ChatKeys::sign(identity, olm_bytes(account.curve25519_key()), olm_bytes(prekey), envelope_pk, now)?;
        Ok(ChatClient {
            me: identity.public().clone(),
            account,
            envelope_sk,
            my_keys,
            contacts: HashMap::new(),
            explicit: HashSet::new(),
            by_olm: HashMap::new(),
            sessions: HashMap::new(),
            sent: HashMap::new(),
            groups: HashMap::new(),
            pending_keys: VecDeque::new(),
            pending_group: VecDeque::new(),
            invites: HashMap::new(),
            key_owed: HashMap::new(),
            declined: HashSet::new(),
            state_owed: HashMap::new(),
            left: HashMap::new(),
            unopened: VecDeque::new(),
            seen: HashMap::new(),
            used_base_keys: HashSet::new(),
            send_receipts: true,
            pow_bits: ENVELOPE_POW_BITS,
            generation: 0,
        })
    }

    /// Goes up whenever the state changes, so the app knows when to save.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The keys others need to message us. Share them in person (with the
    /// vouch) and over the mesh.
    pub fn keys(&self) -> &ChatKeys {
        &self.my_keys
    }

    /// Weekly: a new prekey. The previous one keeps working until next time.
    pub fn rotate_prekey(&mut self, identity: &Identity, now: u64) -> Result<(), ChatError> {
        self.generation += 1;
        self.account.generate_fallback_key();
        let prekey = self.account.fallback_key().values().next().copied().ok_or(ChatError::Crypto)?;
        self.account.mark_keys_as_published();
        self.my_keys = ChatKeys::sign(identity, self.my_keys.olm_identity, olm_bytes(prekey), self.my_keys.envelope, now)?;
        Ok(())
    }

    fn learn(&mut self, keys: &ChatKeys) -> Result<KeyId, ChatError> {
        keys.verify()?;
        let id = keys.owner_id();
        if id == self.me.sign_pk {
            return Err(ChatError::Group("that's us"));
        }
        let newer = self.contacts.get(&id).is_none_or(|k| keys.issued_at > k.issued_at);
        if newer {
            if let Some(old) = self.contacts.get(&id) {
                if old.olm_identity != keys.olm_identity {
                    self.sessions.remove(&id); // they reinstalled: start fresh
                }
                self.by_olm.remove(&old.olm_identity);
            }
            self.by_olm.insert(keys.olm_identity, id);
            self.contacts.insert(id, keys.clone());
        }
        Ok(id)
    }

    /// Adds someone you've chosen to talk to (for example after meeting in
    /// person). Only explicit contacts can add you to groups.
    pub fn add_contact(&mut self, keys: &ChatKeys) -> Result<KeyId, ChatError> {
        self.generation += 1;
        let id = self.learn(keys)?;
        self.explicit.insert(id);
        Ok(id)
    }

    /// Learns someone's keys without making them a contact (keys heard on the mesh).
    pub fn learn_keys(&mut self, keys: &ChatKeys) -> Result<KeyId, ChatError> {
        self.generation += 1;
        self.learn(keys)
    }

    /// Chat keys we know, for passing on to neighbours.
    pub fn known_keys(&self) -> impl Iterator<Item = &ChatKeys> {
        self.contacts.values()
    }

    pub fn delivery(&self, id: &MessageId) -> Option<Delivery> {
        self.sent.get(id).copied()
    }

    pub fn group_members(&self, g: &GroupId) -> Option<Vec<KeyId>> {
        self.groups.get(g).map(|g| g.state.members.iter().map(|m| m.sign_pk).collect())
    }

    pub fn group_epoch(&self, g: &GroupId) -> Option<u32> {
        self.groups.get(g).map(|g| g.state.epoch)
    }

    // ---------- Personal (Olm) layer ----------

    fn personal(&mut self, to: &KeyId, body: &Body, now: u64) -> Result<Envelope, ChatError> {
        let keys = self.contacts.get(to).ok_or(ChatError::UnknownContact)?.clone();
        let plain = postcard::to_allocvec(body).map_err(|_| ChatError::Encoding)?;
        if self.sessions.get(to).is_none_or(|v| v.is_empty()) {
            let s = self
                .account
                .create_outbound_session(
                    SessionConfig::version_1(),
                    Curve25519PublicKey::from_bytes(keys.olm_identity),
                    Curve25519PublicKey::from_bytes(keys.olm_prekey),
                )
                .map_err(|_| ChatError::WeakKey)?;
            self.sessions.entry(*to).or_default().push(s);
        }
        let session = self.sessions.get_mut(to).and_then(|v| v.last_mut()).ok_or(ChatError::Crypto)?;
        let msg = session.encrypt(&plain).map_err(|_| ChatError::Crypto)?;
        let (t, bytes) = msg.to_parts();
        let inner = Inner::Personal {
            sender_keys: (t == 0).then(|| self.my_keys.clone()),
            sender_olm: self.my_keys.olm_identity,
            olm_type: t as u8,
            olm: bytes,
        };
        let inner = postcard::to_allocvec(&inner).map_err(|_| ChatError::Encoding)?;
        let env = seal::seal_to_person(&keys.envelope, &inner, now + DEFAULT_LIFETIME, self.pow_bits)?;
        self.mark_seen(env.id()); // don't process our own echo
        Ok(env)
    }

    fn open_olm(&mut self, sender_keys: Option<ChatKeys>, sender_olm: [u8; 32], t: u8, bytes: Vec<u8>) -> Option<(KeyId, Body)> {
        if let Some(k) = &sender_keys {
            if k.olm_identity != sender_olm {
                return None;
            }
            self.learn(k).ok()?;
        }
        let from = *self.by_olm.get(&sender_olm)?;
        let msg = OlmMessage::from_parts(t as usize, &bytes).ok()?;
        let sessions = self.sessions.entry(from).or_default();
        let mut plain = None;
        for s in sessions.iter_mut().rev() {
            if let Ok(p) = s.decrypt(&msg) {
                plain = Some(p);
                break;
            }
        }
        if plain.is_none()
            && let OlmMessage::PreKey(pre) = &msg
        {
            if !self.used_base_keys.insert(pre.base_key().to_bytes()) {
                return None; // a replayed first message
            }
            let r = self
                .account
                .create_inbound_session(SessionConfig::version_1(), Curve25519PublicKey::from_bytes(sender_olm), pre)
                .ok()?;
            let sessions = self.sessions.entry(from).or_default();
            sessions.push(r.session);
            while sessions.len() > OLD_SESSIONS_KEPT {
                sessions.remove(0);
            }
            plain = Some(r.plaintext);
        }
        let body: Body = postcard::from_bytes(&plain?).ok()?;
        Some((from, body))
    }

    /// Sends a direct message. Fails for AI accounts (either side).
    pub fn send_message(&mut self, to: &KeyId, text: &str, media: Vec<MediaRef>, now: u64) -> Result<(MessageId, Envelope), ChatError> {
        self.generation += 1;
        if self.me.kind != KeyKind::Human || self.contacts.get(to).is_some_and(|k| k.owner.kind != KeyKind::Human) {
            return Err(ChatError::MachineNotAllowed);
        }
        if text.chars().count() > MESSAGE_MAX_CHARS || media.len() > MAX_MEDIA {
            return Err(ChatError::TooLarge);
        }
        let id = random16();
        let env = self.personal(to, &Body::Message { id, sent_at: now, text: text.into(), media }, now)?;
        self.sent.insert(id, Delivery { to: *to, sent_at: now, delivered_at: None });
        Ok((id, env))
    }

    /// The pieces of a private attachment for a DM (send after the message
    /// that names it). `media` is the file's SHA-256.
    pub fn media_parts_dm(&mut self, to: &KeyId, media: [u8; 32], bytes: &[u8], now: u64) -> Result<Vec<Envelope>, ChatError> {
        self.generation += 1;
        if self.me.kind != KeyKind::Human {
            return Err(ChatError::MachineNotAllowed);
        }
        let mut out = Vec::new();
        for (index, count, b) in split_parts(bytes)? {
            out.push(self.personal(to, &Body::MediaPart { media, index, count, bytes: b }, now)?);
        }
        Ok(out)
    }

    /// The pieces of a private attachment for a group.
    pub fn media_parts_group(&mut self, gid: &GroupId, media: [u8; 32], bytes: &[u8], now: u64) -> Result<Vec<Envelope>, ChatError> {
        self.generation += 1;
        let mut out = Vec::new();
        for (index, count, b) in split_parts(bytes)? {
            out.extend(self.group_send(gid, &Body::MediaPart { media, index, count, bytes: b }, now)?);
        }
        Ok(out)
    }

    /// Marketplace business to `to`, inside your DM with them.
    pub fn send_market(&mut self, to: &KeyId, bytes: Vec<u8>, now: u64) -> Result<Envelope, ChatError> {
        self.generation += 1;
        if self.me.kind != KeyKind::Human || self.contacts.get(to).is_some_and(|k| k.owner.kind != KeyKind::Human) {
            return Err(ChatError::MachineNotAllowed);
        }
        if bytes.len() > MARKET_MAX_BYTES {
            return Err(ChatError::TooLarge);
        }
        self.personal(to, &Body::Market { bytes }, now)
    }

    /// Reacts to a message in your DMs with `to` (0 takes it back).
    pub fn react_dm(&mut self, to: &KeyId, id: &MessageId, emoji: u8, now: u64) -> Result<Envelope, ChatError> {
        self.generation += 1;
        if emoji >= MESSAGE_REACTIONS {
            return Err(ChatError::TooLarge);
        }
        self.personal(to, &Body::Reaction { id: *id, emoji, at: now }, now)
    }

    /// Reacts to a message in a group (0 takes it back).
    pub fn react_group(&mut self, gid: &GroupId, id: &MessageId, emoji: u8, now: u64) -> Result<Vec<Envelope>, ChatError> {
        self.generation += 1;
        if emoji >= MESSAGE_REACTIONS {
            return Err(ChatError::TooLarge);
        }
        self.group_send(gid, &Body::Reaction { id: *id, emoji, at: now }, now)
    }

    // ---------- Groups (Megolm) ----------

    fn new_outbound(now: u64) -> (GroupSession, u64) {
        (GroupSession::new(MegolmConfig::version_1()), now)
    }

    fn key_envelopes(&mut self, gid: &GroupId, now: u64) -> Vec<Envelope> {
        let Some(g) = self.groups.get(gid) else { return vec![] };
        let body = Body::GroupKey { group: *gid, epoch: g.state.epoch, session_key: g.outbound.session_key().to_bytes() };
        let to: Vec<KeyId> = g.state.members.iter().map(|m| m.sign_pk).filter(|m| *m != self.me.sign_pk).collect();
        // A new key replaces whatever we owed before.
        self.key_owed.remove(gid);
        let mut out = Vec::new();
        for m in to {
            match self.personal(&m, &body, now) {
                Ok(env) => out.push(env),
                Err(ChatError::UnknownContact) => {
                    self.key_owed.entry(*gid).or_default().insert(m);
                }
                Err(_) => {}
            }
        }
        out
    }

    /// Someone's chat keys just arrived: send them our group keys for any
    /// group where we owed them one, and the group's latest version where
    /// we couldn't send it to them before.
    pub fn keys_owed_to(&mut self, who: &KeyId, now: u64) -> Vec<Envelope> {
        if !self.contacts.contains_key(who) {
            return vec![];
        }
        let mut out = Vec::new();
        let states: Vec<GroupId> = self.state_owed.iter().filter(|(_, s)| s.contains(who)).map(|(g, _)| *g).collect();
        for gid in states {
            if let Some(set) = self.state_owed.get_mut(&gid) {
                set.remove(who);
                if set.is_empty() {
                    self.state_owed.remove(&gid);
                }
            }
            let Some(g) = self.groups.get(&gid) else { continue };
            if g.state.is_member(who)
                && let Some(signed) = g.signed.clone()
                && let Ok(env) = self.personal(who, &Body::GroupStateV2(signed), now)
            {
                out.push(env);
            }
        }
        let groups: Vec<GroupId> = self.key_owed.iter().filter(|(_, s)| s.contains(who)).map(|(g, _)| *g).collect();
        for gid in groups {
            if let Some(set) = self.key_owed.get_mut(&gid) {
                set.remove(who);
                if set.is_empty() {
                    self.key_owed.remove(&gid);
                }
            }
            let Some(g) = self.groups.get(&gid) else { continue };
            if g.member(who).is_none() {
                continue;
            }
            let body = Body::GroupKey { group: gid, epoch: g.state.epoch, session_key: g.outbound.session_key().to_bytes() };
            if let Ok(env) = self.personal(who, &body, now) {
                out.push(env);
            }
        }
        if !out.is_empty() {
            self.generation += 1;
        }
        out
    }

    /// The new version to every member (and the members' chat keys, so they
    /// can all reach each other); a short notice to anyone taken out.
    fn state_envelopes(&mut self, signed: &SignedGroupState, removed: &[KeyId], now: u64) -> Vec<Envelope> {
        let gid = signed.state.id;
        let body = Body::GroupStateV2(signed.clone());
        let to: Vec<KeyId> = signed.state.members.iter().map(|m| m.sign_pk).filter(|m| *m != self.me.sign_pk).collect();
        self.state_owed.remove(&gid);
        let mut out = Vec::new();
        for m in &to {
            match self.personal(m, &body, now) {
                Ok(env) => out.push(env),
                Err(ChatError::UnknownContact) => {
                    self.state_owed.entry(gid).or_default().insert(*m);
                }
                Err(_) => {}
            }
        }
        // Everyone's keys that we hold, ours included.
        let mut keys = vec![self.my_keys.clone()];
        keys.extend(signed.state.members.iter().filter_map(|m| self.contacts.get(&m.sign_pk).cloned()));
        for chunk in keys.chunks(KEYS_PER_BUNDLE) {
            let body = Body::MemberKeys { group: gid, keys: chunk.to_vec() };
            for m in &to {
                if let Ok(env) = self.personal(m, &body, now) {
                    out.push(env);
                }
            }
        }
        let notice = Body::RemovedYou { group: gid, epoch: signed.state.epoch };
        for r in removed {
            if let Ok(env) = self.personal(r, &notice, now) {
                out.push(env);
            }
        }
        out
    }

    /// Creates a private group. Everyone listed must be a contact; AI members
    /// only if `allows_machines`. We own it.
    pub fn create_group(
        &mut self,
        identity: &Identity,
        name: &str,
        members: &[KeyId],
        allows_machines: bool,
        now: u64,
    ) -> Result<(GroupId, Vec<Envelope>), ChatError> {
        self.generation += 1;
        if identity.public() != &self.me || self.me.kind != KeyKind::Human {
            return Err(ChatError::Group("only a person can run a group"));
        }
        let mut list = vec![self.me.clone()];
        for m in members {
            let k = self.contacts.get(m).ok_or(ChatError::UnknownContact)?;
            if !list.iter().any(|x| x.sign_pk == k.owner.sign_pk) {
                list.push(k.owner.clone());
            }
        }
        let state = GroupState {
            id: random16(),
            name: name.into(),
            about: String::new(),
            owner: self.me.sign_pk,
            admins: vec![],
            signer: self.me.clone(),
            epoch: 1,
            members: list,
            allows_machines,
            only_admins_post: false,
            closed: false,
            outer_key: random32(),
        };
        let signed = SignedGroupState::sign(identity, state.clone())?;
        signed.verify()?;
        let (outbound, started) = Self::new_outbound(now);
        let gid = state.id;
        self.groups.insert(
            gid,
            Group {
                outer_keys: vec![(1, state.outer_key)],
                state,
                signed: Some(signed.clone()),
                outbound,
                outbound_started: started,
                outbound_sent: 0,
                inbound: HashMap::new(),
                seen: HashSet::new(),
            },
        );
        let mut out = self.state_envelopes(&signed, &[], now);
        out.extend(self.key_envelopes(&gid, now));
        Ok((gid, out))
    }

    /// The group's current version: name, owner, admins, members, settings.
    pub fn group_state(&self, g: &GroupId) -> Option<&GroupState> {
        self.groups.get(g).map(|g| &g.state)
    }

    /// Makes a change to a group as us: `f` edits a copy, which is checked
    /// against the rules (`GroupState::allows`), signed and sent. Returns
    /// the envelopes and what changed.
    fn change_group(
        &mut self,
        identity: &Identity,
        gid: &GroupId,
        f: impl FnOnce(&mut GroupState) -> Result<(), ChatError>,
        now: u64,
    ) -> Result<(Vec<Envelope>, Vec<GroupChange>), ChatError> {
        self.generation += 1;
        let g = self.groups.get(gid).ok_or(ChatError::Group("no such group"))?;
        let old = g.state.clone();
        if old.closed {
            return Err(ChatError::Group("this group was closed"));
        }
        let mut state = old.clone();
        f(&mut state)?;
        state.signer = self.me.clone();
        state.epoch += 1;
        let membership = state.members != old.members;
        if membership {
            state.outer_key = random32();
        }
        if !old.allows(&state) {
            return Err(ChatError::Group("you can't make that change in this group"));
        }
        let signed = SignedGroupState::sign(identity, state.clone())?;
        signed.verify()?;
        let changes = group_changes(&old, &state);
        let removed: Vec<KeyId> = old.members.iter().map(|m| m.sign_pk).filter(|k| !state.is_member(k)).collect();
        let g = self.groups.get_mut(gid).expect("checked above");
        let still: HashSet<KeyId> = state.members.iter().map(|m| m.sign_pk).collect();
        g.inbound.retain(|k, _| still.contains(k));
        if membership {
            g.outer_keys = vec![(state.epoch, state.outer_key)];
        } else {
            g.outer_keys.push((state.epoch, state.outer_key));
            while g.outer_keys.len() > 2 {
                g.outer_keys.remove(0);
            }
        }
        g.state = state;
        g.signed = Some(signed.clone());
        let mut out = self.state_envelopes(&signed, &removed, now);
        // New sender key after any change, so the people who left can't
        // read what comes next, and the new people get one.
        let g = self.groups.get_mut(gid).expect("checked above");
        let (outbound, started) = Self::new_outbound(now);
        g.outbound = outbound;
        g.outbound_started = started;
        g.outbound_sent = 0;
        out.extend(self.key_envelopes(gid, now));
        Ok((out, changes))
    }

    fn contact_identity(&self, who: &KeyId) -> Result<PublicIdentity, ChatError> {
        Ok(self.contacts.get(who).ok_or(ChatError::UnknownContact)?.owner.clone())
    }

    /// Owner or admin: adds contacts to a group.
    pub fn add_members(&mut self, identity: &Identity, gid: &GroupId, who: &[KeyId], now: u64) -> Result<(Vec<Envelope>, Vec<GroupChange>), ChatError> {
        let ids = who.iter().map(|w| self.contact_identity(w)).collect::<Result<Vec<_>, _>>()?;
        self.change_group(
            identity,
            gid,
            |s| {
                let before = s.members.len();
                for k in ids {
                    if !s.is_member(&k.sign_pk) {
                        s.members.push(k);
                    }
                }
                if s.members.len() == before {
                    return Err(ChatError::Group("already a member"));
                }
                Ok(())
            },
            now,
        )
    }

    /// Owner or admin: adds a contact to a group.
    pub fn add_member(&mut self, identity: &Identity, gid: &GroupId, who: &KeyId, now: u64) -> Result<Vec<Envelope>, ChatError> {
        self.add_members(identity, gid, &[*who], now).map(|r| r.0)
    }

    /// Owner or admin: takes someone out. New keys everywhere: they can't
    /// read anything sent after this, or even recognise the group's new
    /// envelopes. Admins can't remove the owner or another admin.
    pub fn remove_members(&mut self, identity: &Identity, gid: &GroupId, who: &[KeyId], now: u64) -> Result<(Vec<Envelope>, Vec<GroupChange>), ChatError> {
        let me = self.me.sign_pk;
        if who.contains(&me) {
            return Err(ChatError::Group("use Leave to take yourself out"));
        }
        self.change_group(
            identity,
            gid,
            |s| {
                let before = s.members.len();
                s.members.retain(|x| !who.contains(&x.sign_pk));
                s.admins.retain(|a| !who.contains(a));
                if s.members.len() == before {
                    return Err(ChatError::Group("not a member"));
                }
                Ok(())
            },
            now,
        )
    }

    pub fn remove_member(&mut self, identity: &Identity, gid: &GroupId, who: &KeyId, now: u64) -> Result<Vec<Envelope>, ChatError> {
        self.remove_members(identity, gid, &[*who], now).map(|r| r.0)
    }

    /// Owner: makes a member an admin, or not.
    pub fn set_admin(&mut self, identity: &Identity, gid: &GroupId, who: &KeyId, on: bool, now: u64) -> Result<(Vec<Envelope>, Vec<GroupChange>), ChatError> {
        self.change_group(
            identity,
            gid,
            |s| {
                if !s.is_member(who) || *who == s.owner {
                    return Err(ChatError::Group("not a member"));
                }
                if s.members.iter().any(|m| m.sign_pk == *who && m.kind != KeyKind::Human) {
                    return Err(ChatError::Group("AI members can't be admins"));
                }
                let had = s.admins.contains(who);
                if on == had {
                    return Err(ChatError::Group("nothing to change"));
                }
                if on {
                    s.admins.push(*who);
                } else {
                    s.admins.retain(|a| a != who);
                }
                Ok(())
            },
            now,
        )
    }

    /// Owner: hands the group to another member, who becomes the owner. We
    /// stay on as an admin.
    pub fn make_owner(&mut self, identity: &Identity, gid: &GroupId, who: &KeyId, now: u64) -> Result<(Vec<Envelope>, Vec<GroupChange>), ChatError> {
        let me = self.me.sign_pk;
        self.change_group(
            identity,
            gid,
            |s| {
                if !s.members.iter().any(|m| m.sign_pk == *who && m.kind == KeyKind::Human) || *who == me {
                    return Err(ChatError::Group("not a member"));
                }
                s.owner = *who;
                s.admins.retain(|a| a != who);
                s.admins.push(me);
                Ok(())
            },
            now,
        )
    }

    /// Owner or admin: renames the group and sets its description.
    pub fn edit_group(&mut self, identity: &Identity, gid: &GroupId, name: &str, about: &str, now: u64) -> Result<(Vec<Envelope>, Vec<GroupChange>), ChatError> {
        let (name, about) = (name.trim().to_string(), about.trim().to_string());
        if name.is_empty() {
            return Err(ChatError::Group("give the group a name"));
        }
        self.change_group(
            identity,
            gid,
            |s| {
                if s.name == name && s.about == about {
                    return Err(ChatError::Group("nothing to change"));
                }
                s.name = name;
                s.about = about;
                Ok(())
            },
            now,
        )
    }

    /// Owner or admin: only admins can send, or everyone can.
    pub fn set_only_admins_post(&mut self, identity: &Identity, gid: &GroupId, on: bool, now: u64) -> Result<(Vec<Envelope>, Vec<GroupChange>), ChatError> {
        self.change_group(
            identity,
            gid,
            |s| {
                if s.only_admins_post == on {
                    return Err(ChatError::Group("nothing to change"));
                }
                s.only_admins_post = on;
                Ok(())
            },
            now,
        )
    }

    /// Owner: closes the group for good. Nobody can send; everyone keeps
    /// what's there.
    pub fn close_group(&mut self, identity: &Identity, gid: &GroupId, now: u64) -> Result<(Vec<Envelope>, Vec<GroupChange>), ChatError> {
        self.change_group(
            identity,
            gid,
            |s| {
                s.closed = true;
                Ok(())
            },
            now,
        )
    }

    /// Leaves a group. If we own it, it goes to an admin (or else the
    /// longest-standing person) first. Older versions of the group can't
    /// bring us back. Returns the envelopes telling the others.
    pub fn leave_group(&mut self, identity: &Identity, gid: &GroupId, now: u64) -> Result<Vec<Envelope>, ChatError> {
        self.generation += 1;
        let g = self.groups.get(gid).ok_or(ChatError::Group("no such group"))?;
        let me = self.me.sign_pk;
        let st = g.state.clone();
        let others: Vec<&PublicIdentity> = st.members.iter().filter(|m| m.sign_pk != me).collect();
        let mut out = Vec::new();
        if !st.closed && !others.is_empty() {
            let mut state = st.clone();
            state.members.retain(|m| m.sign_pk != me);
            state.admins.retain(|a| *a != me);
            if st.owner == me {
                let heir = st
                    .admins
                    .iter()
                    .copied()
                    .find(|a| *a != me)
                    .or_else(|| others.iter().find(|m| m.kind == KeyKind::Human).map(|m| m.sign_pk));
                match heir {
                    Some(h) => {
                        state.owner = h;
                        state.admins.retain(|a| *a != h);
                    }
                    None => state.closed = true, // only AI members left
                }
                state.outer_key = random32();
            }
            state.signer = self.me.clone();
            state.epoch += 1;
            if state.closed {
                // Can't leave AI members with a group nobody runs: keep us in it, closed.
                state.members = st.members.clone();
                state.admins = st.admins.clone();
                state.owner = st.owner;
            }
            if st.allows(&state) {
                let signed = SignedGroupState::sign(identity, state)?;
                signed.verify()?;
                out = self.state_envelopes(&signed, &[], now);
            }
        }
        self.left.insert(*gid, st.epoch + 1);
        self.groups.remove(gid);
        self.key_owed.remove(gid);
        self.state_owed.remove(gid);
        Ok(out)
    }

    /// Forgets a group on this device only (after it was closed, or we were
    /// taken out). Nothing is sent.
    pub fn forget_group(&mut self, gid: &GroupId) {
        self.generation += 1;
        let epoch = self.groups.get(gid).map(|g| g.state.epoch).unwrap_or(0);
        self.left.insert(*gid, epoch.max(self.left.get(gid).copied().unwrap_or(0)));
        self.groups.remove(gid);
        self.key_owed.remove(gid);
        self.state_owed.remove(gid);
    }

    /// Sends to a group. May also return new-key envelopes when it's time to rotate.
    pub fn send_group(&mut self, gid: &GroupId, text: &str, media: Vec<MediaRef>, now: u64) -> Result<(MessageId, Vec<Envelope>), ChatError> {
        self.generation += 1;
        if text.chars().count() > MESSAGE_MAX_CHARS || media.len() > MAX_MEDIA {
            return Err(ChatError::TooLarge);
        }
        let mut out = Vec::new();
        {
            let me = self.me.sign_pk;
            let g = self.groups.get_mut(gid).ok_or(ChatError::Group("no such group"))?;
            if g.state.closed {
                return Err(ChatError::Group("this group was closed"));
            }
            if !g.state.can_post(&me) {
                return Err(ChatError::Group("only admins can send messages in this group"));
            }
            if g.outbound_sent >= ROTATE_AFTER_MESSAGES || now.saturating_sub(g.outbound_started) >= ROTATE_AFTER_SECS {
                let (o, s) = Self::new_outbound(now);
                g.outbound = o;
                g.outbound_started = s;
                g.outbound_sent = 0;
                out.extend(self.key_envelopes(gid, now));
            }
        }
        let id = random16();
        out.extend(self.group_send(gid, &Body::GroupMessage { id, sent_at: now, text: text.into(), media }, now)?);
        Ok((id, out))
    }

    /// Encrypts `body` for a group (Megolm, then the group's outer seal).
    fn group_send(&mut self, gid: &GroupId, body: &Body, now: u64) -> Result<Vec<Envelope>, ChatError> {
        let mut out = Vec::new();
        let g = self.groups.get_mut(gid).ok_or(ChatError::Group("no such group"))?;
        let body = postcard::to_allocvec(body).map_err(|_| ChatError::Encoding)?;
        let megolm = g.outbound.encrypt(&body).to_bytes();
        g.outbound_sent += 1;
        let inner = Inner::Group { group: *gid, epoch: g.state.epoch, sender_olm: self.my_keys.olm_identity, megolm };
        let inner = postcard::to_allocvec(&inner).map_err(|_| ChatError::Encoding)?;
        let (_, key) = *g.outer_keys.last().ok_or(ChatError::Crypto)?;
        let env = seal::seal_to_group(&key, &inner, now + DEFAULT_LIFETIME, self.pow_bits)?;
        self.mark_seen(env.id());
        out.push(env);
        Ok(out)
    }

    // ---------- Receiving ----------

    fn mark_seen_until(&mut self, id: [u8; 32], expires_at: u64) -> bool {
        if self.seen.contains_key(&id) {
            return false;
        }
        if self.seen.len() >= SEEN_MAX {
            // Forget the ones closest to expiring (they'll be refused as
            // expired soon anyway).
            let mut v: Vec<_> = self.seen.iter().map(|(k, e)| (*e, *k)).collect();
            v.sort();
            for (_, k) in v.into_iter().take(SEEN_MAX / 10) {
                self.seen.remove(&k);
            }
        }
        self.seen.insert(id, expires_at);
        true
    }

    fn mark_seen(&mut self, id: [u8; 32]) -> bool {
        self.mark_seen_until(id, u64::MAX)
    }

    /// Forgets processed envelopes that have expired.
    pub fn prune(&mut self, now: u64) {
        self.generation += 1;
        self.seen.retain(|_, e| *e > now);
    }

    /// Tries to open an envelope heard on the mesh. Most aren't for us; that's
    /// normal and costs one key agreement.
    pub fn receive(&mut self, env: &Envelope, now: u64) -> Received {
        let r = self.receive_inner(env, now);
        if r.was_for_us || !r.events.is_empty() || !r.replies.is_empty() {
            self.generation += 1;
        }
        r
    }

    fn receive_inner(&mut self, env: &Envelope, now: u64) -> Received {
        let mut r = Received::default();
        // Expired (or impossibly long-lived) envelopes are never opened, so
        // nothing can be replayed after we stop remembering it.
        if env.expires_at <= now || env.expires_at > now + MAX_ENVELOPE_LIFETIME + 300 {
            return r;
        }
        if !self.mark_seen_until(env.id(), env.expires_at) {
            return r;
        }
        if let Some(inner) = seal::open_personal(&self.envelope_sk, env) {
            r.was_for_us = true;
            if let Ok(Inner::Personal { sender_keys, sender_olm, olm_type, olm }) = postcard::from_bytes::<Inner>(&inner)
                && let Some((from, body)) = self.open_olm(sender_keys, sender_olm, olm_type, olm)
            {
                self.handle_personal(from, body, now, &mut r);
            }
            return r;
        }
        if self.try_group(env, now, &mut r) {
            r.was_for_us = true;
        } else {
            if self.unopened.len() >= UNOPENED_MAX {
                self.unopened.pop_front();
            }
            self.unopened.push_back(env.clone());
        }
        r
    }

    /// Group mail that came before we could open it (see `unopened`).
    fn retry_unopened(&mut self, now: u64, r: &mut Received) {
        let waiting: Vec<Envelope> = self.unopened.drain(..).collect();
        for env in waiting {
            if env.expires_at <= now {
                continue;
            }
            if !self.try_group(&env, now, r) {
                self.unopened.push_back(env);
            }
        }
    }

    fn handle_personal(&mut self, from: KeyId, body: Body, now: u64, r: &mut Received) {
        let from_human = self.contacts.get(&from).is_some_and(|k| k.owner.kind == KeyKind::Human);
        match body {
            Body::Message { id, sent_at, text, media } => {
                if !from_human || self.me.kind != KeyKind::Human || text.chars().count() > MESSAGE_MAX_CHARS || media.len() > MAX_MEDIA {
                    return; // DMs are human-to-human only
                }
                if self.send_receipts
                    && let Ok(e) = self.personal(&from, &Body::Receipt { id, received_at: now }, now)
                {
                    r.replies.push(e);
                }
                r.events.push(ChatEvent::Message { from, id, sent_at, received_at: now, text, media });
            }
            Body::Receipt { id, received_at } => {
                if let Some(d) = self.sent.get_mut(&id)
                    && d.to == from
                    && d.delivered_at.is_none()
                {
                    d.delivered_at = Some(received_at);
                    r.events.push(ChatEvent::Delivered { to: from, id, delivered_at: received_at });
                }
            }
            Body::GroupState(signed) => self.handle_state(from, signed, now, r),
            Body::GroupStateV2(signed) => self.handle_state_v2(from, signed, now, r),
            Body::MemberKeys { group, keys } => self.handle_member_keys(from, group, keys, now, r),
            Body::RemovedYou { group, epoch } => self.handle_removed(from, group, epoch, r),
            Body::GroupKey { group, epoch, session_key } => {
                if !self.install_key(from, group, epoch, &session_key) {
                    if self.pending_keys.len() >= PENDING_MAX {
                        self.pending_keys.pop_front();
                    }
                    self.pending_keys.push_back((from, group, epoch, session_key));
                } else {
                    self.retry_pending_group(now, r);
                }
            }
            Body::GroupMessage { .. } => {} // only valid inside Megolm
            Body::Reaction { id, emoji, at } => {
                if from_human && emoji < MESSAGE_REACTIONS {
                    r.events.push(ChatEvent::Reaction { from, group: None, id, emoji, at });
                }
            }
            Body::MediaPart { media, index, count, bytes } => {
                if from_human && self.me.kind == KeyKind::Human && part_ok(index, count, &bytes) {
                    r.events.push(ChatEvent::MediaPart { from, group: None, media, index, count, bytes });
                }
            }
            Body::Market { bytes } => {
                if from_human && self.me.kind == KeyKind::Human && bytes.len() <= MARKET_MAX_BYTES {
                    r.events.push(ChatEvent::Market { from, bytes, received_at: now });
                }
            }
        }
    }

    fn handle_state(&mut self, from: KeyId, signed: SignedGroupStateV1, now: u64, r: &mut Received) {
        if let Ok(state) = signed.verify_and_upgrade() {
            self.handle_state_from(from, state, None, now, r, false);
        }
    }

    fn handle_state_v2(&mut self, from: KeyId, signed: SignedGroupState, now: u64, r: &mut Received) {
        if signed.verify().is_ok() {
            let state = signed.state.clone();
            self.handle_state_from(from, state, Some(signed), now, r, false);
        }
    }

    /// Other members' chat keys, handed round with a group change.
    fn handle_member_keys(&mut self, from: KeyId, group: GroupId, keys: Vec<ChatKeys>, now: u64, r: &mut Received) {
        // Only from people in a group with us (or inviting us to one).
        let ok = self.groups.get(&group).is_some_and(|g| g.state.is_member(&from))
            || self.invites.get(&group).is_some_and(|(f, _, _, _)| *f == from)
            || self.explicit.contains(&from);
        if !ok || keys.len() > KEYS_PER_BUNDLE {
            return;
        }
        for k in keys {
            let id = k.owner_id();
            if id == self.me.sign_pk || k.verify().is_err() {
                continue;
            }
            let fresh = !self.contacts.get(&id).is_some_and(|x| *x == k);
            if self.learn(&k).is_ok() && fresh {
                r.replies.extend(self.keys_owed_to(&id, now));
            }
        }
        self.retry_pending_group(now, r);
    }

    /// Group invites waiting for a yes or no: (group, name, from, members, when).
    pub fn group_invites(&self) -> Vec<(GroupId, String, KeyId, usize, u64)> {
        let mut v: Vec<_> = self
            .invites
            .iter()
            .map(|(g, (f, st, _, t))| (*g, st.name.clone(), *f, st.members.len(), *t))
            .collect();
        v.sort_by_key(|x| std::cmp::Reverse(x.4));
        v
    }

    /// Joins a group we were invited to; any of its messages that arrived
    /// meanwhile open now. The replies (our group key, for the members)
    /// need sending.
    pub fn accept_invite(&mut self, group: &GroupId, now: u64) -> Result<Received, ChatError> {
        let (from, state, signed, _) = self.invites.remove(group).ok_or(ChatError::Group("that invite is gone"))?;
        let mut r = Received::default();
        self.left.remove(group);
        self.handle_state_from(from, state, signed, now, &mut r, true);
        self.generation += 1;
        Ok(r)
    }

    pub fn decline_invite(&mut self, group: &GroupId) -> bool {
        if self.declined.len() >= 1_000 {
            self.declined.clear();
        }
        self.declined.insert(*group);
        let gone = self.invites.remove(group).is_some();
        if gone {
            self.generation += 1;
        }
        gone
    }

    /// A group's new version arrived (signature already checked). It comes
    /// from whoever signed it, or from a member passing it on.
    fn handle_state_from(&mut self, from: KeyId, s: GroupState, signed: Option<SignedGroupState>, now: u64, r: &mut Received, accepted: bool) {
        let signer = s.signer.sign_pk;
        if from != signer && !s.is_member(&from) {
            return;
        }
        if self.left.get(&s.id).is_some_and(|e| s.epoch <= *e) {
            return; // an older version, from before we left
        }
        let i_am_member = s.is_member(&self.me.sign_pk);
        match self.groups.get_mut(&s.id) {
            None => {
                // New to us: whoever signed it must run it, and it must be open.
                if !s.is_admin(&signer) || !s.is_member(&signer) || s.closed {
                    return;
                }
                if !accepted && !self.explicit.contains(&from) && !self.explicit.contains(&signer) {
                    // Hold it for a yes or no, rather than dropping it: they
                    // scanned our code, we just never scanned theirs. A newer
                    // version replaces the held one.
                    if !i_am_member || (self.me.kind == KeyKind::Machine && !s.allows_machines) || self.declined.contains(&s.id) {
                        return;
                    }
                    let newer = self.invites.get(&s.id).is_none_or(|(_, old, _, _)| s.epoch > old.epoch);
                    if newer {
                        if !self.invites.contains_key(&s.id)
                            && self.invites.len() >= MAX_INVITES
                            && let Some(oldest) = self.invites.iter().min_by_key(|(_, v)| v.3).map(|(k, _)| *k)
                        {
                            self.invites.remove(&oldest);
                        }
                        let first = !self.invites.contains_key(&s.id);
                        self.invites.insert(s.id, (signer, s.clone(), signed, now));
                        self.generation += 1;
                        if first {
                            r.events.push(ChatEvent::GroupInvite { group: s.id, name: s.name.clone(), from: signer, members: s.members.len() });
                        }
                    }
                    return;
                }
                if !i_am_member || (self.me.kind == KeyKind::Machine && !s.allows_machines) {
                    return;
                }
                self.invites.remove(&s.id);
                let (outbound, started) = Self::new_outbound(now);
                r.events.push(ChatEvent::GroupJoined {
                    group: s.id,
                    name: s.name.clone(),
                    admin: signer,
                    members: s.members.len(),
                    allows_machines: s.allows_machines,
                });
                self.groups.insert(
                    s.id,
                    Group {
                        outer_keys: vec![(s.epoch, s.outer_key)],
                        state: s.clone(),
                        signed,
                        outbound,
                        outbound_started: started,
                        outbound_sent: 0,
                        inbound: HashMap::new(),
                        seen: HashSet::new(),
                    },
                );
            }
            Some(g) => {
                if !g.state.allows(&s) {
                    return; // not newer, or not theirs to change
                }
                let changes = group_changes(&g.state, &s);
                if !i_am_member {
                    self.groups.remove(&s.id);
                    self.left.insert(s.id, s.epoch);
                    r.events.push(ChatEvent::GroupUpdated { group: s.id, by: signer, changes });
                    r.events.push(ChatEvent::RemovedFromGroup { group: s.id });
                    return;
                }
                let membership = g.state.members != s.members;
                let still: HashSet<KeyId> = s.members.iter().map(|m| m.sign_pk).collect();
                g.inbound.retain(|k, _| still.contains(k));
                g.outer_keys.push((s.epoch, s.outer_key));
                while g.outer_keys.len() > 2 {
                    g.outer_keys.remove(0);
                }
                g.state = s.clone();
                g.signed = signed;
                if !membership {
                    // Same people: keep our sender key, nobody new needs it.
                    r.events.push(ChatEvent::GroupUpdated { group: s.id, by: signer, changes });
                    r.events.push(ChatEvent::GroupChanged { group: s.id, epoch: s.epoch, members: s.members.len() });
                    return;
                }
                let (outbound, started) = Self::new_outbound(now);
                g.outbound = outbound;
                g.outbound_started = started;
                g.outbound_sent = 0;
                r.events.push(ChatEvent::GroupUpdated { group: s.id, by: signer, changes });
                r.events.push(ChatEvent::GroupChanged { group: s.id, epoch: s.epoch, members: s.members.len() });
            }
        }
        // Hand our (new) sender key to the current members, then use any keys
        // that arrived before the membership did.
        r.replies.extend(self.key_envelopes(&s.id, now));
        let pending: Vec<_> = self.pending_keys.drain(..).collect();
        for (f, g, e, k) in pending {
            if !self.install_key(f, g, e, &k) && (g != s.id || e > s.epoch) {
                self.pending_keys.push_back((f, g, e, k));
            }
        }
        self.retry_unopened(now, r);
        self.retry_pending_group(now, r);
    }

    /// "You were taken out": believed only from the group's owner or an admin.
    fn handle_removed(&mut self, from: KeyId, group: GroupId, epoch: u32, r: &mut Received) {
        let Some(g) = self.groups.get(&group) else { return };
        if !g.state.is_admin(&from) || epoch <= g.state.epoch {
            return;
        }
        self.groups.remove(&group);
        self.left.insert(group, epoch);
        self.key_owed.remove(&group);
        self.state_owed.remove(&group);
        r.events.push(ChatEvent::GroupUpdated { group, by: from, changes: vec![GroupChange::Removed(self.me.sign_pk)] });
        r.events.push(ChatEvent::RemovedFromGroup { group });
    }

    fn install_key(&mut self, from: KeyId, gid: GroupId, epoch: u32, key: &[u8]) -> bool {
        let Some(g) = self.groups.get_mut(&gid) else { return false };
        if g.member(&from).is_none() || epoch != g.state.epoch {
            return false;
        }
        let Ok(k) = SessionKey::from_bytes(key) else { return false };
        let list = g.inbound.entry(from).or_default();
        list.push(InboundGroupSession::new(&k, MegolmConfig::version_1()));
        while list.len() > OLD_SESSIONS_KEPT {
            list.remove(0);
        }
        true
    }

    fn try_group(&mut self, env: &Envelope, now: u64, r: &mut Received) -> bool {
        let mut opened = None;
        for (gid, g) in &self.groups {
            for (_, key) in &g.outer_keys {
                if let Some(inner) = seal::open_group(key, env) {
                    opened = Some((*gid, inner));
                    break;
                }
            }
        }
        let Some((gid, inner)) = opened else { return false };
        if !self.decrypt_group(gid, &inner, now, r) {
            if self.pending_group.len() >= PENDING_MAX {
                self.pending_group.pop_front();
            }
            self.pending_group.push_back(env.clone());
        }
        true
    }

    /// Returns false if we don't have the sender's key yet (try again later).
    fn decrypt_group(&mut self, gid: GroupId, inner: &[u8], now: u64, r: &mut Received) -> bool {
        let Ok(Inner::Group { group, epoch, sender_olm, megolm }) = postcard::from_bytes::<Inner>(inner) else { return true };
        if group != gid {
            return true;
        }
        let Some(from) = self.by_olm.get(&sender_olm).copied() else { return false };
        let Some(g) = self.groups.get_mut(&gid) else { return true };
        let Some(member) = g.member(&from).cloned() else { return true }; // not (or no longer) a member
        let may_post = !g.state.only_admins_post || g.state.is_admin(&from);
        if !g.outer_keys.iter().any(|(e, _)| *e == epoch) {
            return true;
        }
        let Ok(msg) = MegolmMessage::from_bytes(&megolm) else { return true };
        let Some(sessions) = g.inbound.get_mut(&from) else { return false };
        let mut found = None;
        for s in sessions.iter_mut().rev() {
            if let Ok(d) = s.decrypt(&msg) {
                found = Some((s.session_id(), d));
                break;
            }
        }
        let Some((sid, d)) = found else { return false };
        if !g.seen.insert((sid, d.message_index)) {
            return true; // replay
        }
        if let Ok(Body::Reaction { id, emoji, at }) = postcard::from_bytes::<Body>(&d.plaintext)
            && emoji < MESSAGE_REACTIONS
        {
            r.events.push(ChatEvent::Reaction { from, group: Some(gid), id, emoji, at });
            return true;
        }
        if let Ok(Body::MediaPart { media, index, count, bytes }) = postcard::from_bytes::<Body>(&d.plaintext)
            && part_ok(index, count, &bytes)
        {
            r.events.push(ChatEvent::MediaPart { from, group: Some(gid), media, index, count, bytes });
            return true;
        }
        if let Ok(Body::GroupMessage { id, sent_at, text, media }) = postcard::from_bytes::<Body>(&d.plaintext)
            && may_post
            && text.chars().count() <= MESSAGE_MAX_CHARS
            && media.len() <= MAX_MEDIA
        {
            r.events.push(ChatEvent::GroupMessage {
                group: gid,
                from,
                from_machine: member.kind == KeyKind::Machine,
                id,
                sent_at,
                received_at: now,
                text,
                media,
            });
        }
        true
    }

    fn retry_pending_group(&mut self, now: u64, r: &mut Received) {
        let pending: Vec<Envelope> = self.pending_group.drain(..).collect();
        for env in pending {
            let mut opened = None;
            for (gid, g) in &self.groups {
                for (_, key) in &g.outer_keys {
                    if let Some(inner) = seal::open_group(key, &env) {
                        opened = Some((*gid, inner));
                    }
                }
            }
            match opened {
                Some((gid, inner)) => {
                    if !self.decrypt_group(gid, &inner, now, r) {
                        self.pending_group.push_back(env);
                    }
                }
                None => self.pending_group.push_back(env),
            }
        }
    }
}
