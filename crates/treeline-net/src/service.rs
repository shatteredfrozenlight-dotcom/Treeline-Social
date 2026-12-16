//! The background service: the part of Treeline that keeps running when the
//! app isn't on screen.
//!
//! The platform shell (an Android foreground service, a desktop tray process)
//! owns one [`Service`] and calls [`Service::tick`] a few times a second.
//! Each tick:
//! - collects everything the transports heard (Bluetooth, Wi-Fi Direct, WLAN)
//! - checks and stores posts and vouches through the core rules, and passes
//!   them on
//! - when a neighbour comes into range, hands them what they're missing
//!   (store-and-forward: posts travel with people as they move)
//! - fetches photos, voice clips and files over fast links only, and runs
//!   every one through Shield before keeping it
//! - returns [`Activity`] the app can show as notifications, each with sent
//!   and received times

use std::collections::{HashMap, HashSet};

use treeline_chat::ChatError;
use treeline_chat::client::{ChatClient, ChatEvent, GroupChange, GroupId, MessageId};
use treeline_chat::keys::ChatKeys;
use treeline_chat::relay::EnvelopeStore;
use treeline_chat::seal::Envelope;
use treeline_core::identity::Identity;
use treeline_core::market::{ListingBody, ListingId, ListingStatus};
use treeline_core::node::{Node, NodeConfig};
use treeline_core::policy::RejectReason;
use treeline_core::post::{MediaRef, PostBody, PostId};
use treeline_core::ratelimit::{RateConfig, RateLimiter};
use treeline_core::store::TimelineFilter;
use treeline_core::trust::Trust;
use treeline_core::wire::{Packet, Payload};
use treeline_shield::{BlockReason, Shield, Verdict};

use treeline_spaces::listener::StateChange;
use treeline_spaces::protocol::SpaceId;

use crate::frame::{Frame, MEDIA_CHUNK, SessionId};

#[path = "space_link.rs"]
mod space_link;
use crate::NetError;
use crate::link::{LinkEvent, LinkManager, NeighborId, Transport, TransportKind, TransportStatus};
pub use space_link::NearbySpace;

/// How often to re-ask for media we still want.
const MEDIA_RETRY_SECS: u64 = 20;
/// Housekeeping (melting expired posts) runs this often.
const HOUSEKEEPING_SECS: u64 = 60;
/// Most media files kept on the device.
pub const MAX_MEDIA_ITEMS: usize = 500;
/// Most downloads in progress at once (each reserves its full size).
pub const MAX_WANTED: usize = 32;
/// Media this small (picture badges, short clips) may also cross Bluetooth;
/// anything bigger waits for a Wi-Fi link.
pub const SMALL_MEDIA_BYTES: u32 = 16 * 1024;
/// Most bytes of media kept in memory (oldest go first; your picture stays).
pub const MEDIA_STORE_BYTES: usize = 384 * 1024 * 1024;
/// Most bytes of media being fetched at once; the rest wait their turn.
pub const WANTED_BYTES: usize = 64 * 1024 * 1024;
/// Media that makes no progress for this long stops being fetched.
pub const WANTED_GIVE_UP_SECS: u64 = 30 * 60;
/// Media waiting for room to start fetching.
const DEFERRED_MAX: usize = 256;

/// What a device saves to disk so it keeps carrying posts and sealed mail
/// after a restart (media are saved as separate files alongside).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct SavedMesh {
    pub version: u32,
    pub carried: treeline_core::node::Carried,
    pub envelopes: Vec<(treeline_chat::seal::Envelope, u8)>,
}

impl SavedMesh {
    pub const VERSION: u32 = 2;

    /// Reads a save file from this build or an earlier one.
    pub fn decode(bytes: &[u8]) -> Option<SavedMesh> {
        if let Ok(s) = postcard::from_bytes::<SavedMesh>(bytes)
            && s.version == Self::VERSION
        {
            return Some(s);
        }
        #[derive(serde::Deserialize)]
        struct V1 {
            version: u32,
            carried: treeline_core::node::CarriedV1,
            envelopes: Vec<(treeline_chat::seal::Envelope, u8)>,
        }
        let v1: V1 = postcard::from_bytes(bytes).ok()?;
        (v1.version == 1).then(|| SavedMesh { version: Self::VERSION, carried: v1.carried.into(), envelopes: v1.envelopes })
    }
}

/// Something the app might want to show or notify about.
/// A change to a group (see `Service::group_edit`).
#[derive(Clone, Debug)]
pub enum GroupAction {
    Add(Vec<[u8; 32]>),
    Remove(Vec<[u8; 32]>),
    Admin([u8; 32], bool),
    Owner([u8; 32]),
    Edit { name: String, about: String },
    OnlyAdminsPost(bool),
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Activity {
    NeighborUp {
        routes: Vec<TransportKind>,
    },
    NeighborDown,
    PostReceived {
        id: PostId,
        /// When the author posted it (their clock).
        sent_at: u64,
        /// When this device got it.
        received_at: u64,
        hops: u8,
        via: TransportKind,
        trusted: bool,
    },
    MediaReceived {
        hash: [u8; 32],
        received_at: u64,
        via: TransportKind,
    },
    MediaBlocked {
        hash: [u8; 32],
        reason: BlockReason,
    },
    /// Something happened in a DM or group chat.
    Chat(ChatEvent),
    /// A private attachment (in a DM, or a group when `group` is set)
    /// arrived whole, matched its name and passed Shield on this device.
    /// It isn't kept by the mesh: the app stores it, sealed.
    PrivateMedia {
        media: MediaRef,
        from: [u8; 32],
        group: Option<GroupId>,
        bytes: Vec<u8>,
    },
    /// A live Space was heard nearby (for the Voices tab).
    SpaceFound {
        id: SpaceId,
        title: String,
        host: [u8; 32],
        recording: bool,
    },
    /// We're in, listening through a neighbour (depth = hops from the host).
    SpaceJoined {
        id: SpaceId,
        depth: u8,
    },
    /// The host changed something: who's on stage, recording, ended.
    SpaceChanged {
        id: SpaceId,
        change: StateChange,
    },
    /// Host only: someone wants the mic.
    HandRaised {
        id: SpaceId,
        who: [u8; 32],
        vouched: bool,
    },
    SpaceReaction {
        id: SpaceId,
        who: [u8; 32],
        emoji: &'static str,
    },
    /// A public comment in the Space you're in (or hosting).
    SpaceComment {
        id: SpaceId,
        who: [u8; 32],
        text: String,
        at: u64,
    },
    SpaceEnded {
        id: SpaceId,
    },
    /// Something for sale arrived, or a seller changed one (sold, back up…).
    ListingReceived {
        id: ListingId,
    },
    /// A community alert arrived, or an update or a vote on one (build 45).
    /// `new` is true for an alert this device hadn't seen before.
    Alert {
        key: treeline_core::alerts::AlertKey,
        new: bool,
    },
}

/// Marks the build 33 market save file (listings and ratings).
const MARKET_SAVE_MAGIC: &[u8] = b"TLM2";
/// Build 34's: listings, ratings and apps.
const MARKET_SAVE_MAGIC_3: &[u8] = b"TLM3";
const MARKET_SAVE_MAGIC_4: &[u8] = b"TLM4";

fn check_private_total(files: &[(MediaRef, Vec<u8>)]) -> Result<(), ChatError> {
    let total: usize = files.iter().map(|f| f.1.len()).sum();
    if total > treeline_chat::client::MAX_PRIVATE_MEDIA_BYTES || files.iter().any(|f| !f.0.matches(&f.1)) {
        return Err(ChatError::TooLarge);
    }
    Ok(())
}

/// One timeline entry with everything the UI shows.
#[derive(Clone, Debug)]
pub struct FeedItem {
    pub id: PostId,
    pub author: [u8; 32],
    pub kind: treeline_core::post::PostKind,
    pub title: Option<String>,
    pub text: String,
    pub sent_at: u64,
    pub received_at: u64,
    pub hops: u8,
    pub trusted: bool,
    pub media: Vec<MediaRef>,
    /// The name the author chose (unverified).
    pub display_name: Option<String>,
    /// The post this one quotes or reposts (for a repost, the post itself).
    pub quoted: Option<Box<FeedQuote>>,
    /// Reposts and quotes of this post that this device has seen.
    pub reposts: u32,
    pub quotes: u32,
    /// You've reposted this already.
    pub reposted_by_me: bool,
    /// Set on a comment: the post it's under.
    pub reply_to: Option<PostId>,
    /// Comments under this post that this device has.
    pub comments: u32,
}

/// A post shown inside a quote or repost.
#[derive(Clone, Debug)]
pub struct FeedQuote {
    pub id: PostId,
    pub author: [u8; 32],
    pub display_name: Option<String>,
    pub kind: treeline_core::post::PostKind,
    pub title: Option<String>,
    pub text: String,
    pub sent_at: u64,
    pub media: Vec<MediaRef>,
    /// What *it* quotes (one level deeper at most).
    pub quoted: Option<Box<FeedQuote>>,
    /// Its author is hidden on this device.
    pub hidden: bool,
}

struct Wanted {
    media: MediaRef,
    buf: Vec<u8>,
    have: Vec<bool>,
    asked_at: Option<u64>,
    /// When it was wanted, or last got a chunk (stale ones are dropped so
    /// media nobody has can't block the queue).
    progress_at: u64,
}

struct StoredMedia {
    /// Exactly what the author signed, for passing on to others.
    original: Vec<u8>,
    received_at: u64,
}

pub struct Service {
    node: Node,
    links: LinkManager,
    shield: Shield,
    media: HashMap<[u8; 32], StoredMedia>,
    /// Media never evicted to make room (your own picture badge).
    pinned: std::collections::HashSet<[u8; 32]>,
    /// Private attachments arriving in pieces (never in `media`).
    private_media: crate::private_media::PrivateMedia,
    wanted: HashMap<[u8; 32], Wanted>,
    /// Media waiting for room to start fetching (see `want`).
    deferred: std::collections::VecDeque<MediaRef>,
    /// The last time the service was ticked (seconds).
    clock_secs: u64,
    last_housekeeping: u64,
    chat: ChatClient,
    envelopes: EnvelopeStore,
    /// Per-neighbour limit on sealed envelopes (they can't be limited by
    /// sender, since nobody can see the sender).
    envelope_limiter: RateLimiter,
    spaces: space_link::SpaceLink,
    /// Fetch photos and voice clips from everyone's public posts, vouched or
    /// not (on by default: the public timeline is open). Every file still
    /// goes through Shield, and at most `MAX_WANTED` are waited on at once.
    pub auto_fetch_unvouched: bool,
    wifi_direct: Option<crate::wifi_direct::WifiDirect>,
    lan: Option<crate::lan::LanHandle>,
    last_lan_share: u64,
    /// The time at the last tick, in seconds (for work done between ticks).
    last_now: u64,
    /// Per-neighbour limits (see [`crate::guard`]).
    guard: crate::guard::Guard,
    /// What we'd catch a neighbour up on, as ids, rebuilt now and then.
    inventory: Option<Inventory>,
    /// Neighbours we've sent a summary to and not yet heard one from. If
    /// none comes (an older device), they get the old full catch-up.
    awaiting_summary: HashMap<NeighborId, u64>,
    /// Buckets already answered for each neighbour on this meeting, so
    /// one device can't make us send everything over and over.
    answered: HashMap<NeighborId, Vec<bool>>,
    /// Behave like a device from before build 40 (for tests and comparisons).
    old_catch_up: bool,
    /// Pass on chat keys we already had, as devices did before build 40
    /// (for measuring the flood that caused; never wanted otherwise).
    old_key_relay: bool,
}

/// Seconds to wait for a summary before assuming an older device.
const LEGACY_CATCH_UP_SECS: u64 = 5;

/// Everything we'd catch a neighbour up on, as ids, bucketed.
struct Inventory {
    built_at: u64,
    ids: Vec<Vec<[u8; 8]>>,
    summary: Vec<(u32, u64)>,
}

/// An item's id for catch-up: the first 8 bytes of its SHA-256. For a
/// packet, of the payload only (the hop count differs between holders).
fn item_id(bytes: &[u8]) -> [u8; 8] {
    use sha2::Digest;
    let h = sha2::Sha256::digest(bytes);
    let mut id = [0u8; 8];
    id.copy_from_slice(&h[..8]);
    id
}

/// Which bucket an item goes in. Vouches and profiles get the first
/// buckets, so a neighbour learns who's trusted before the posts arrive;
/// sealed mail gets the last.
fn bucket_of(class: u8, id: &[u8; 8]) -> u8 {
    let x = u64::from_le_bytes(*id);
    match class {
        0 => (x % 32) as u8,
        1 => 32 + (x % 192) as u8,
        _ => 224 + (x % 32) as u8,
    }
}

fn random_session() -> SessionId {
    use rand::RngCore;
    let mut s = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut s);
    s
}

fn neighbor_key(n: &NeighborId) -> [u8; 32] {
    let mut k = [0u8; 32];
    k[..16].copy_from_slice(n);
    k
}

impl Service {
    pub fn new(identity: Identity, cfg: NodeConfig) -> Self {
        let chat =
            ChatClient::new(&identity, identity.public().created_at).expect("fresh chat keys");
        Service {
            chat,
            envelopes: EnvelopeStore::default(),
            envelope_limiter: RateLimiter::new(RateConfig {
                burst: 300,
                per_hour: 3_600,
            }),
            spaces: space_link::SpaceLink::default(),
            node: Node::new(identity, cfg),
            links: LinkManager::new(random_session()),
            shield: Shield::new(),
            media: HashMap::new(),
            pinned: Default::default(),
            private_media: Default::default(),
            wanted: HashMap::new(),
            deferred: Default::default(),
            clock_secs: 0,
            last_housekeeping: 0,
            auto_fetch_unvouched: true,
            wifi_direct: None,
            lan: None,
            last_lan_share: 0,
            last_now: 0,
            guard: crate::guard::Guard::new(),
            inventory: None,
            awaiting_summary: HashMap::new(),
            answered: HashMap::new(),
            old_catch_up: false,
            old_key_relay: false,
        }
    }

    /// Makes this device catch neighbours up the way devices did before
    /// build 40: everything, on every meeting, and it ignores summaries.
    /// For tests and for measuring the difference; never needed otherwise.
    #[doc(hidden)]
    pub fn set_old_catch_up(&mut self, on: bool) {
        self.old_catch_up = on;
    }

    #[doc(hidden)]
    pub fn set_old_key_relay(&mut self, on: bool) {
        self.old_key_relay = on;
    }

    /// Adds a way of reaching neighbours. Add every one the device supports;
    /// the service uses whichever is available at any moment.
    pub fn add_transport(&mut self, t: Box<dyn Transport>) {
        self.links.add_transport(t);
    }

    /// Lets the service set up Wi-Fi Direct groups with neighbours it meets
    /// over Bluetooth. Add the matching transport with `add_transport` too.
    pub fn enable_wifi_direct(&mut self, wfd: crate::wifi_direct::WifiDirect) {
        self.wifi_direct = Some(wfd);
    }

    /// The WLAN transport's handle: its addresses are told to neighbours met
    /// over Bluetooth, and theirs are dialled.
    /// Whether any neighbour is reachable over WLAN or Wi-Fi Direct.
    pub fn has_fast_neighbor(&self) -> bool {
        self.links.neighbors().any(|n| self.links.has_fast_route(n))
    }

    pub fn set_lan(&mut self, lan: crate::lan::LanHandle) {
        self.lan = Some(lan);
    }

    fn share_lan_addrs(&mut self, n: &NeighborId) {
        let Some(lan) = &self.lan else { return };
        let addrs: Vec<String> = lan.reachable_at().iter().map(|a| a.to_string()).collect();
        if !addrs.is_empty() {
            let _ = self.links.send(n, &Frame::LanAddrs(addrs), false);
        }
    }

    fn dial_lan_addrs(&mut self, from: &NeighborId, addrs: Vec<String>) {
        let Some(lan) = &self.lan else { return };
        if self.links.has_fast_route(from) {
            return;
        }
        let mine: Vec<std::net::SocketAddr> = lan.reachable_at();
        for a in addrs.iter().take(8) {
            let Ok(sa) = a.parse::<std::net::SocketAddr>() else {
                continue;
            };
            // Only private addresses on a local network, never ourselves.
            if !lan.may_dial(&sa) || mine.contains(&sa) || lan.linked_to(sa.ip()) {
                continue;
            }
            lan.connect(sa);
        }
    }

    fn send_wfd(&mut self, out: crate::wifi_direct::Outbox) {
        for (n, m) in out {
            let _ = self.links.send(&n, &Frame::WifiDirect(m), false);
        }
    }

    pub fn node(&self) -> &Node {
        &self.node
    }

    pub fn node_mut(&mut self) -> &mut Node {
        self.inventory = None;
        &mut self.node
    }

    pub fn shield_mut(&mut self) -> &mut Shield {
        &mut self.shield
    }

    pub fn status(&self) -> Vec<TransportStatus> {
        self.links.status()
    }

    pub fn neighbor_count(&self) -> usize {
        self.links.neighbors().count()
    }

    /// Checks and prepares a photo, voice clip or file to attach. Only what
    /// Shield passes is kept; the returned reference goes into the post.
    pub fn attach(&mut self, name: &str, bytes: &[u8], now: u64) -> Result<MediaRef, BlockReason> {
        match self.shield.check_outgoing(name, bytes) {
            Verdict::Clean(f) => {
                self.keep_media(f.media.hash, f.bytes, now);
                Ok(f.media)
            }
            Verdict::Blocked(r) => Err(r),
        }
    }

    fn keep_media(&mut self, hash: [u8; 32], original: Vec<u8>, now: u64) {
        // Room by count and by bytes: the oldest go first (never your picture).
        loop {
            let bytes: usize = self.media.values().map(|m| m.original.len()).sum();
            if self.media.len() < MAX_MEDIA_ITEMS && bytes + original.len() <= MEDIA_STORE_BYTES {
                break;
            }
            let Some(oldest) = self
                .media
                .iter()
                .filter(|(h, _)| !self.pinned.contains(*h))
                .min_by_key(|(_, m)| m.received_at)
                .map(|(h, _)| *h)
            else {
                break;
            };
            self.media.remove(&oldest);
        }
        self.media.insert(
            hash,
            StoredMedia {
                original,
                received_at: now,
            },
        );
    }

    // ---------- Saving what this device carries ----------

    /// Posts, profile cards, vouches and sealed mail this device holds, for
    /// saving to disk so they survive the app or the phone restarting.
    pub fn saved_state(&self) -> SavedMesh {
        SavedMesh { version: SavedMesh::VERSION, carried: self.node.export_carried(), envelopes: self.envelopes.export() }
    }

    /// Puts back a saved state (everything re-checked; expired dropped).
    /// Returns how many posts came back.
    pub fn restore(&mut self, saved: SavedMesh, now: u64) -> usize {
        if saved.version != SavedMesh::VERSION {
            return 0;
        }
        self.envelopes.import(saved.envelopes, now);
        self.node.import_carried(saved.carried, now)
    }

    /// Changes whenever the private-message state changes (to know when to save).
    pub fn chat_generation(&self) -> u64 {
        self.chat.generation()
    }

    /// The private-message state (Olm account, conversations, groups),
    /// sealed under `key` (see `treeline_chat::vault`).
    pub fn save_chat(&self, key: &[u8; 32]) -> Result<Vec<u8>, treeline_chat::ChatError> {
        self.chat.save(key)
    }

    /// Puts back saved private-message state. Call before going on the
    /// mesh. False (and the fresh state kept) if it can't be opened.
    pub fn restore_chat(&mut self, sealed: &[u8], key: &[u8; 32]) -> bool {
        match ChatClient::restore(self.node.identity(), sealed, key) {
            Ok(mut c) => {
                c.pow_bits = self.chat.pow_bits;
                c.send_receipts = self.chat.send_receipts;
                self.chat = c;
                true
            }
            Err(_) => false,
        }
    }

    /// Media still worth keeping on disk: what the posts and profile cards
    /// held here point to, plus your own picture. (hash, bytes, received at)
    pub fn media_to_save(&self) -> Vec<([u8; 32], &[u8], u64)> {
        fn walk(q: &crate::service::FeedQuote, out: &mut std::collections::HashSet<[u8; 32]>) {
            out.extend(q.media.iter().map(|m| m.hash));
            if let Some(i) = &q.quoted {
                walk(i, out);
            }
        }
        let mut wanted: std::collections::HashSet<[u8; 32]> = self.pinned.clone();
        for f in self.all_items(true) {
            wanted.extend(f.media.iter().map(|m| m.hash));
            if let Some(q) = &f.quoted {
                walk(q, &mut wanted);
            }
        }
        for c in self.node.profiles() {
            if let Some(m) = &c.photo {
                wanted.insert(m.hash);
            }
        }
        for h in self.node.market.all() {
            wanted.extend(h.listing.body.photos.iter().map(|m| m.hash));
        }
        self.media
            .iter()
            .filter(|(h, _)| wanted.contains(*h))
            .map(|(h, m)| (*h, m.original.as_slice(), m.received_at))
            .collect()
    }

    /// Puts back one saved media file, if its bytes still match its hash.
    pub fn restore_media(&mut self, hash: [u8; 32], bytes: Vec<u8>, received_at: u64) -> bool {
        if treeline_core::sha256(&[&bytes]) != hash {
            return false;
        }
        if self.media.contains_key(&hash) {
            return true;
        }
        self.keep_media(hash, bytes, received_at);
        true
    }

    /// Changes whenever what's carried changes (to know when to save).
    pub fn carried_fingerprint(&self) -> u64 {
        let mut h: u64 = 1469598103934665603;
        let mut mix = |x: u64| {
            h ^= x;
            h = h.wrapping_mul(1099511628211);
        };
        for s in self.node.store.all() {
            mix(u64::from_le_bytes(s.id[..8].try_into().unwrap_or_default()));
        }
        for c in self.node.profiles() {
            mix(c.updated_at ^ u64::from_le_bytes(c.author.sign_pk[..8].try_into().unwrap_or_default()));
        }
        mix(self.node.stored_vouch_count() as u64);
        for h in self.node.alerts.all() {
            mix(u64::from_le_bytes(h.alert.key()[..8].try_into().unwrap_or_default()) ^ h.alert.draft.seq as u64 ^ (h.votes.len() as u64) << 40);
        }
        mix(self.node.ratings.len() as u64);
        for (r, _) in self.node.ratings.all() {
            mix(r.at ^ u64::from_le_bytes(r.rater.sign_pk[..8].try_into().unwrap_or_default()));
        }
        for h in self.node.market.all() {
            mix(h.listing.created_at ^ h.update.as_ref().map(|u| u.at).unwrap_or(0) ^ u64::from_le_bytes(h.listing.author.sign_pk[..8].try_into().unwrap_or_default()));
        }
        mix(self.envelopes.len() as u64);
        for k in self.media.keys() {
            mix(u64::from_le_bytes(k[..8].try_into().unwrap_or_default()));
        }
        h
    }

    /// Makes your picture badge from a picture you picked (Shield checks
    /// and shrinks it; see `Shield::make_badge_photo`). It's kept on this
    /// device so others can fetch it.
    pub fn attach_badge_photo(&mut self, name: &str, bytes: &[u8], now: u64) -> Result<MediaRef, BlockReason> {
        match self.shield.make_badge_photo(name, bytes) {
            Verdict::Clean(f) => {
                self.keep_media(f.media.hash, f.bytes, now);
                Ok(f.media)
            }
            Verdict::Blocked(r) => Err(r),
        }
    }

    /// Puts back your picture badge at start-up (saved with your profile),
    /// and keeps it from being pushed out. Refused if the bytes don't match.
    pub fn restore_badge_photo(&mut self, m: &MediaRef, bytes: Vec<u8>, now: u64) -> bool {
        if !m.matches(&bytes) || !self.shield.check_incoming(m, &bytes).is_clean() {
            return false;
        }
        self.keep_media(m.hash, bytes, now);
        self.pinned.insert(m.hash);
        true
    }

    /// Keeps `hash` from being pushed out of the media store (or lets it go).
    pub fn pin_media(&mut self, hash: [u8; 32], pin: bool) {
        if pin {
            self.pinned.insert(hash);
        } else {
            self.pinned.remove(&hash);
        }
    }

    /// The stored bytes for `hash` as they travel (not re-checked).
    pub fn media_original(&self, hash: &[u8; 32]) -> Option<&[u8]> {
        self.media.get(hash).map(|m| m.original.as_slice())
    }

    /// The media bytes for display, re-checked by Shield on this device.
    pub fn media_for_display(&self, m: &MediaRef) -> Option<Vec<u8>> {
        if m.kind == treeline_core::post::MediaKind::LockedApp {
            return None; // never shown
        }
        let stored = self.media.get(&m.hash)?;
        match self.shield.check_incoming(m, &stored.original) {
            Verdict::Clean(f) => Some(f.bytes),
            Verdict::Blocked(_) => None,
        }
    }

    pub fn has_media(&self, hash: &[u8; 32]) -> bool {
        self.media.contains_key(hash)
    }

    /// Sends a community alert you wrote (its work already done).
    pub fn publish_alert(&mut self, a: treeline_core::alerts::Alert, now: u64) -> Result<treeline_core::alerts::AlertKey, treeline_core::Error> {
        let key = a.key();
        let packet = self.node.publish_alert(a, now)?;
        if let Ok(bytes) = packet.encode() {
            self.inventory = None;
            self.links.broadcast(&Frame::Packet(bytes), None);
        }
        Ok(key)
    }

    /// "I see this too" (1), "False alarm" (2) or take your vote back (0).
    pub fn vote_alert(&mut self, key: &treeline_core::alerts::AlertKey, says: u8, now: u64) -> Result<(), treeline_core::Error> {
        let packet = self.node.vote_alert(key, says, now)?;
        if let Ok(bytes) = packet.encode() {
            self.inventory = None;
            self.links.broadcast(&Frame::Packet(bytes), None);
        }
        Ok(())
    }

    /// After an in-person check (QR or pairing code plus matching words):
    /// marks them verified and shares the vouch with the mesh.
    pub fn verify_in_person(
        &mut self,
        who: &treeline_core::identity::PublicIdentity,
        now: u64,
    ) -> Result<(), treeline_core::Error> {
        let packet = self.node.verify_in_person(who, now)?;
        if let Ok(bytes) = packet.encode() {
            self.inventory = None;
            self.links.broadcast(&Frame::Packet(bytes), None);
        }
        Ok(())
    }

    /// Posts something and sends it to everyone in range.
    /// Reposts a post this device holds (a repost's original, for a repost).
    pub fn repost(
        &mut self,
        id: &PostId,
        now: u64,
        lifetime_secs: u64,
    ) -> Result<PostId, treeline_core::Error> {
        let q = self.node.quotable(id)?;
        self.publish(PostBody::repost(q), now, lifetime_secs)
    }

    /// Quotes a post with your own words. `body` is a story; its `quoted`
    /// is filled in here.
    pub fn quote(
        &mut self,
        id: &PostId,
        mut body: PostBody,
        now: u64,
        lifetime_secs: u64,
    ) -> Result<PostId, treeline_core::Error> {
        body.quoted = Some(Box::new(self.node.quotable(id)?));
        self.publish(body, now, lifetime_secs)
    }

    /// Posts you can make before the cooldown, and seconds left on it.
    pub fn post_allowance(&mut self, now: u64) -> (u32, u64) {
        self.node.post_allowance(now)
    }

    pub fn publish(
        &mut self,
        body: PostBody,
        now: u64,
        lifetime_secs: u64,
    ) -> Result<PostId, treeline_core::Error> {
        let (id, packet) = self.node.publish(body, now, lifetime_secs)?;
        if let Ok(bytes) = packet.encode() {
            self.inventory = None;
            self.links.broadcast(&Frame::Packet(bytes), None);
        }
        Ok(id)
    }

    /// 👍 (1), 👎 (2) or 🖕 (3) on a post, or 0 to take yours back; sent to
    /// everyone in range and passed along with the post.
    pub fn react_post(&mut self, post: &PostId, emoji: u8, now: u64) -> Result<(), treeline_core::Error> {
        let packet = self.node.react(post, emoji, now)?;
        if let Ok(bytes) = packet.encode() {
            self.inventory = None;
            self.links.broadcast(&Frame::Packet(bytes), None);
        }
        Ok(())
    }

    // ---------- The marketplace ----------

    /// Our chat keys as a listing carries them, so buyers can message us.
    fn my_keys_bytes(&self) -> Option<Vec<u8>> {
        postcard::to_allocvec(self.chat.keys()).ok()
    }

    /// Puts something up for sale and sends it to everyone in range. The
    /// photos must already be attached (see [`Service::attach`]); they're
    /// kept here for as long as the listing is.
    pub fn publish_listing(&mut self, mut body: ListingBody, now: u64) -> Result<ListingId, treeline_core::Error> {
        body.seller_keys = self.my_keys_bytes();
        let photos: Vec<[u8; 32]> = body.photos.iter().map(|m| m.hash).collect();
        if photos.iter().any(|h| !self.media.contains_key(h)) {
            return Err(treeline_core::Error::Limit("a photo is missing: attach it again"));
        }
        let (id, packet) = self.node.publish_listing(body, now)?;
        for h in photos {
            self.pinned.insert(h);
        }
        if let Ok(bytes) = packet.encode() {
            self.inventory = None;
            self.links.broadcast(&Frame::Packet(bytes), None);
        }
        Ok(id)
    }

    /// Puts an app up for sale. Shield must already have checked `apk` (on
    /// this device). The app is locked with a fresh key and kept here (and
    /// served to buyers) for as long as the listing is. Returns the listing
    /// id and the key, which only goes to a buyer once a deal is agreed.
    pub fn publish_app_listing(&mut self, mut body: ListingBody, mut app: treeline_core::apps::AppDetails, apk: &[u8], now: u64) -> Result<(ListingId, [u8; 32]), treeline_core::Error> {
        if apk.len() > treeline_core::apps::MAX_APP_BYTES as usize {
            return Err(treeline_core::Error::Limit("apps can be up to 60 MB"));
        }
        body.seller_keys = self.my_keys_bytes();
        if body.photos.iter().any(|m| !self.media.contains_key(&m.hash)) {
            return Err(treeline_core::Error::Limit("a screenshot is missing: add it again"));
        }
        let key: [u8; 32] = rand::random();
        let locked = treeline_chat::vault::seal_bytes(&key, apk).map_err(|_| treeline_core::Error::Limit("couldn't lock the app"))?;
        app.apk_sha256 = treeline_core::sha256(&[apk]);
        app.apk_size = apk.len() as u32;
        app.locked = MediaRef::for_bytes(&locked, treeline_core::post::MediaKind::LockedApp, None, None);
        let photos: Vec<[u8; 32]> = body.photos.iter().map(|m| m.hash).collect();
        let locked_hash = app.locked.hash;
        let (id, packet) = self.node.publish_app_listing(body, app, now)?;
        self.keep_media(locked_hash, locked, now);
        self.pinned.insert(locked_hash);
        for h in photos {
            self.pinned.insert(h);
        }
        if let Ok(bytes) = packet.encode() {
            self.inventory = None;
            self.links.broadcast(&Frame::Packet(bytes), None);
        }
        Ok((id, key))
    }

    /// Shield's app check (for the app store), on this device.
    pub fn inspect_apk(&self, apk: &[u8]) -> Result<treeline_shield::apk::ApkInfo, treeline_shield::apk::ApkProblem> {
        treeline_shield::apk::inspect(apk, self.shield.rules())
    }

    /// A locked app this device holds (as it travels; unlock it with the key).
    pub fn locked_app(&self, hash: &[u8; 32]) -> Option<&[u8]> {
        self.media.get(hash).map(|m| m.original.as_slice())
    }

    /// Lets go of a locked app once it's been unlocked (or isn't wanted).
    pub fn drop_media(&mut self, hash: &[u8; 32]) {
        if !self.pinned.contains(hash) {
            self.media.remove(hash);
        }
    }

    /// The seller marking a listing sold, back up, taken down, or renewing it
    /// for 30 days from now; sent to everyone in range.
    pub fn update_listing(&mut self, id: &ListingId, status: ListingStatus, renew: bool, now: u64) -> Result<(), treeline_core::Error> {
        let keys = self.my_keys_bytes();
        let packet = self.node.update_listing(id, status, renew, keys, now)?;
        if status == ListingStatus::Removed
            && let Some(h) = self.node.market.get(id)
        {
            for m in &h.listing.body.photos {
                self.pinned.remove(&m.hash);
            }
            if let Some(a) = self.node.market.app(id) {
                self.pinned.remove(&a.locked.hash);
            }
        }
        if let Ok(bytes) = packet.encode() {
            self.inventory = None;
            self.links.broadcast(&Frame::Packet(bytes), None);
        }
        Ok(())
    }

    /// Keeps the photos of your own listings from being pushed out (after a
    /// restart, say).
    pub fn pin_my_listing_photos(&mut self) {
        let mut hashes: Vec<[u8; 32]> = self.node.my_listings().iter().flat_map(|h| h.listing.body.photos.iter().map(|m| m.hash)).collect();
        let apps: Vec<[u8; 32]> = self.node.my_listings().iter().filter_map(|h| self.node.market.app(&h.listing.id()).map(|a| a.locked.hash)).collect();
        hashes.extend(apps);
        self.pinned.extend(hashes);
    }

    /// Marketplace business to `to` (an offer, a yes or no), privately in
    /// your DM with them.
    pub fn send_deal(&mut self, to: &[u8; 32], msg: &treeline_core::deal::DealMsg, now: u64) -> Result<(), ChatError> {
        let bytes = msg.encode().map_err(|_| ChatError::Encoding)?;
        let env = self.chat.send_market(to, bytes, now)?;
        self.send_envelopes(vec![env], now);
        Ok(())
    }

    /// Puts up a job post and sends it to everyone in range. Photos are
    /// optional; any must already be attached.
    pub fn publish_job_listing(&mut self, mut body: ListingBody, job: treeline_core::jobs::JobDetails, now: u64) -> Result<ListingId, treeline_core::Error> {
        body.seller_keys = self.my_keys_bytes();
        let photos: Vec<[u8; 32]> = body.photos.iter().map(|m| m.hash).collect();
        if photos.iter().any(|h| !self.media.contains_key(h)) {
            return Err(treeline_core::Error::Limit("a photo is missing: attach it again"));
        }
        let (id, packet) = self.node.publish_job_listing(body, job, now)?;
        for h in photos {
            self.pinned.insert(h);
        }
        if let Ok(bytes) = packet.encode() {
            self.inventory = None;
            self.links.broadcast(&Frame::Packet(bytes), None);
        }
        Ok(id)
    }

    /// Flags a job or listing as a possible scam (0 reasons takes it back),
    /// and sends it to everyone in range.
    pub fn flag_listing(&mut self, id: &ListingId, reasons: u16, note: &str, now: u64) -> Result<(), treeline_core::Error> {
        let packet = self.node.flag_listing(id, reasons, note, now)?;
        if let Ok(bytes) = packet.encode() {
            self.inventory = None;
            self.links.broadcast(&Frame::Packet(bytes), None);
        }
        Ok(())
    }

    /// Rates the other side of a deal you were in, and sends it to everyone
    /// in range (ratings are public: they make up reputations).
    pub fn rate_deal(&mut self, deal: treeline_core::deal::Deal, good: bool, note: &str, now: u64) -> Result<(), treeline_core::Error> {
        let packet = self.node.rate(deal, good, note, now)?;
        if let Ok(bytes) = packet.encode() {
            self.inventory = None;
            self.links.broadcast(&Frame::Packet(bytes), None);
        }
        Ok(())
    }

    /// Learns a seller's chat keys from their listing, if they're really
    /// the seller's, so buyers can message them.
    fn learn_seller_keys(&mut self, id: &ListingId) {
        let Some(h) = self.node.market.get(id) else { return };
        let seller = h.listing.seller();
        let Some(bytes) = h.seller_keys() else { return };
        let Ok(k) = postcard::from_bytes::<ChatKeys>(bytes) else { return };
        if k.owner_id() == seller && k.verify().is_ok() && seller != self.node.id() {
            let _ = self.chat.learn_keys(&k);
        }
    }

    /// True if we hold `who`'s chat keys (so a message to them can be sealed).
    pub fn can_message(&self, who: &[u8; 32]) -> bool {
        self.chat.known_keys().any(|k| k.owner_id() == *who)
    }

    /// The listings and ratings this phone holds, for saving to disk.
    pub fn market_to_save(&self) -> Vec<u8> {
        let mut out = MARKET_SAVE_MAGIC_4.to_vec();
        let flags: Vec<(treeline_core::flags::Flag, u8)> = self.node.flags.all().cloned().collect();
        out.extend(
            postcard::to_allocvec(&(self.node.market.export(), self.node.ratings.export(), self.node.market.export_apps(), self.node.market.export_jobs(), flags))
                .unwrap_or_default(),
        );
        // Community alerts (build 45) follow, so a phone that restarts keeps
        // carrying them; older builds stop reading before them.
        out.extend(postcard::to_allocvec(&self.node.alerts.export()).unwrap_or_default());
        out
    }

    /// Puts back saved listings and ratings (re-checked). Returns how many
    /// listings came back. Reads build 32's save (listings only) too.
    pub fn restore_market(&mut self, bytes: &[u8], now: u64) -> usize {
        type Saved = (Vec<treeline_core::market::Held>, Vec<(treeline_core::deal::Rating, u8)>);
        type Saved3 = (Vec<treeline_core::market::Held>, Vec<(treeline_core::deal::Rating, u8)>, Vec<treeline_core::apps::AppListing>);
        type Saved4 = (
            Vec<treeline_core::market::Held>,
            Vec<(treeline_core::deal::Rating, u8)>,
            Vec<treeline_core::apps::AppListing>,
            Vec<treeline_core::jobs::JobListing>,
            Vec<(treeline_core::flags::Flag, u8)>,
        );
        let mut alerts: Vec<treeline_core::alerts::HeldAlert> = Vec::new();
        let (held, ratings, apps, jobs, flags) = if let Some(rest) = bytes.strip_prefix(MARKET_SAVE_MAGIC_4) {
            match postcard::take_from_bytes::<Saved4>(rest) {
                Ok((s, after)) => {
                    if !after.is_empty() {
                        alerts = postcard::from_bytes(after).unwrap_or_default();
                    }
                    s
                }
                Err(_) => return 0,
            }
        } else if let Some(rest) = bytes.strip_prefix(MARKET_SAVE_MAGIC_3) {
            match postcard::from_bytes::<Saved3>(rest) {
                Ok((h, r, a)) => (h, r, a, vec![], vec![]),
                Err(_) => return 0,
            }
        } else if let Some(rest) = bytes.strip_prefix(MARKET_SAVE_MAGIC) {
            match postcard::from_bytes::<Saved>(rest) {
                Ok((h, r)) => (h, r, vec![], vec![], vec![]),
                Err(_) => return 0,
            }
        } else {
            match postcard::from_bytes::<Vec<treeline_core::market::Held>>(bytes) {
                Ok(h) => (h, vec![], vec![], vec![], vec![]),
                Err(_) => return 0,
            }
        };
        let pow = self.node_cfg_pow_bits();
        self.node.ratings.import(ratings, pow.saturating_sub(treeline_core::deal::RATING_POW_DISCOUNT), now);
        let n = self.node.market.import(held, pow, now);
        self.node.market.import_apps(apps, pow);
        self.node.market.import_jobs(jobs, pow);
        // Flags come back checked, for listings that came back.
        let flag_pow = pow.saturating_sub(treeline_core::deal::RATING_POW_DISCOUNT);
        for (f, hops) in flags {
            if self.node.market.get(&f.listing).is_some() && f.verify(flag_pow).is_ok() {
                let trust = &self.node.trust;
                self.node.flags.take(f, hops, now, |k| trust.trust(k).is_trusted());
            }
        }
        let alert_bits = self.node.alert_pow_bits();
        self.node.alerts.import(alerts, alert_bits, flag_pow, now);
        let ids: Vec<ListingId> = self.node.market.all().map(|h| h.listing.id()).collect();
        for id in ids {
            self.learn_seller_keys(&id);
        }
        self.pin_my_listing_photos();
        n
    }

    pub fn reaction_counts(&self, post: &PostId) -> treeline_core::reaction::Counts {
        self.node.reaction_counts(post)
    }

    pub fn my_reaction(&self, post: &PostId) -> u8 {
        self.node.my_reaction(post)
    }

    /// A comment under a post (a short reply that melts with it).
    pub fn comment_post(&mut self, post: &PostId, body: PostBody, now: u64, lifetime_secs: u64) -> Result<PostId, treeline_core::Error> {
        self.publish(body.replying_to(*post), now, lifetime_secs)
    }

    /// Signs a new profile card and sends it to everyone in range.
    pub fn set_profile(
        &mut self,
        name: &str,
        badges: &[String],
        bio: &str,
        place: &str,
        photo: Option<MediaRef>,
        now: u64,
    ) -> Result<(), treeline_core::Error> {
        let packet = self.node.set_profile(name, badges, bio, place, photo, now)?;
        if let Ok(bytes) = packet.encode() {
            self.inventory = None;
            self.links.broadcast(&Frame::Packet(bytes), None);
        }
        Ok(())
    }

    /// Sends your current card to everyone in range again (after the
    /// one-change-a-minute gap, so a quick second edit isn't missed).
    pub fn share_my_profile(&mut self) {
        let me = self.node.id();
        if let Some(card) = self.node.profile(&me).cloned() {
            let packet = Packet { hops: 0, payload: Payload::Profile(card) };
            if let Ok(bytes) = packet.encode() {
                self.inventory = None;
                self.links.broadcast(&Frame::Packet(bytes), None);
            }
        }
    }

    /// The newest profile card this device has for `who`.
    pub fn profile(&self, who: &[u8; 32]) -> Option<&treeline_core::profile::ProfileCard> {
        self.node.profile(who)
    }

    /// Puts back your own card at start-up.
    pub fn restore_profile(&mut self, card: treeline_core::profile::ProfileCard) {
        self.node.restore_profile(card);
    }

    // ---------- Private messages ----------

    pub fn chat(&self) -> &ChatClient {
        &self.chat
    }

    pub fn chat_mut(&mut self) -> &mut ChatClient {
        &mut self.chat
    }

    /// Lowers the proof-of-work on envelopes (tests only; phones use the default).
    #[doc(hidden)]
    pub fn set_envelope_work(&mut self, bits: u8) {
        self.chat.pow_bits = bits;
        self.envelopes.min_pow_bits = bits;
    }

    fn send_envelopes(&mut self, envs: Vec<Envelope>, now: u64) {
        self.inventory = None;
        for e in envs {
            if self.envelopes.accept(&e, 0, now).is_ok()
                && let Ok(bytes) = e.encode()
            {
                self.links.broadcast(
                    &Frame::Sealed {
                        hops: 0,
                        envelope: bytes,
                    },
                    None,
                );
            }
        }
    }

    /// Adds someone you met as a chat contact (their keys come with the in-person scan).
    pub fn add_contact(&mut self, keys: &ChatKeys) -> Result<[u8; 32], ChatError> {
        let id = self.chat.add_contact(keys)?;
        self.send_owed_keys(&id, self.last_now);
        Ok(id)
    }

    /// Someone's chat keys just arrived: hand them any group keys we owed them.
    fn send_owed_keys(&mut self, who: &[u8; 32], now: u64) {
        let envs = self.chat.keys_owed_to(who, now);
        if !envs.is_empty() {
            self.send_envelopes(envs, now);
        }
    }

    /// Sends an end-to-end encrypted direct message. It travels sealed and
    /// waits on the mesh (up to 7 days) until it reaches them.
    pub fn send_dm(
        &mut self,
        to: &[u8; 32],
        text: &str,
        media: Vec<MediaRef>,
        now: u64,
    ) -> Result<MessageId, ChatError> {
        let (id, env) = self.chat.send_message(to, text, media, now)?;
        self.send_envelopes(vec![env], now);
        Ok(id)
    }

    /// A DM with private attachments: the message, then each file in
    /// pieces, all as sealed mail. `files` are (reference, bytes) from
    /// [`Service::attach_private`].
    pub fn send_dm_with_files(
        &mut self,
        to: &[u8; 32],
        text: &str,
        files: &[(MediaRef, Vec<u8>)],
        now: u64,
    ) -> Result<MessageId, ChatError> {
        check_private_total(files)?;
        let (id, env) = self.chat.send_message(to, text, files.iter().map(|f| f.0.clone()).collect(), now)?;
        let mut envs = vec![env];
        for (m, b) in files {
            envs.extend(self.chat.media_parts_dm(to, m.hash, b, now)?);
        }
        self.send_envelopes(envs, now);
        Ok(id)
    }

    /// A group message with private attachments.
    pub fn send_group_with_files(
        &mut self,
        group: &GroupId,
        text: &str,
        files: &[(MediaRef, Vec<u8>)],
        now: u64,
    ) -> Result<MessageId, ChatError> {
        check_private_total(files)?;
        let (id, mut envs) = self.chat.send_group(group, text, files.iter().map(|f| f.0.clone()).collect(), now)?;
        for (m, b) in files {
            envs.extend(self.chat.media_parts_group(group, m.hash, b, now)?);
        }
        self.send_envelopes(envs, now);
        Ok(id)
    }

    /// Checks a file for a private message with Shield (rebuilt, metadata
    /// removed) without putting it in the public media store.
    pub fn attach_private(&self, name: &str, bytes: &[u8]) -> Result<(MediaRef, Vec<u8>), BlockReason> {
        match self.shield.check_outgoing(name, bytes) {
            Verdict::Clean(f) => Ok((f.media, f.bytes)),
            Verdict::Blocked(r) => Err(r),
        }
    }

    /// A private attachment's bytes, re-checked by Shield, for display.
    pub fn private_for_display(&self, m: &MediaRef, bytes: &[u8]) -> Option<Vec<u8>> {
        if !m.matches(bytes) {
            return None;
        }
        match self.shield.check_incoming(m, bytes) {
            Verdict::Clean(f) => Some(f.bytes),
            Verdict::Blocked(_) => None,
        }
    }

    /// Private attachments named in messages that haven't all arrived yet.
    pub fn private_media_waiting(&self) -> usize {
        self.private_media.waiting()
    }

    fn private_media_event(&mut self, ev: &ChatEvent, now: u64, out: &mut Vec<Activity>) {
        let arrived = match ev {
            ChatEvent::Message { from, media, .. } if !media.is_empty() => self.private_media.expect(media, *from, None, now),
            ChatEvent::GroupMessage { from, group, media, .. } if !media.is_empty() => self.private_media.expect(media, *from, Some(*group), now),
            ChatEvent::MediaPart { from, group, media, index, count, bytes } => {
                self.private_media.part(*from, *group, *media, *index, *count, bytes.clone(), now).into_iter().collect()
            }
            _ => Vec::new(),
        };
        for a in arrived {
            match self.shield.check_incoming(&a.media, &a.bytes) {
                Verdict::Clean(_) => out.push(Activity::PrivateMedia { media: a.media, from: a.from, group: a.group, bytes: a.bytes }),
                Verdict::Blocked(reason) => out.push(Activity::MediaBlocked { hash: a.media.hash, reason }),
            }
        }
    }

    /// 👍 👎 🖕 (1-3) on a message in your DMs with `to`; 0 takes it back.
    pub fn react_dm(&mut self, to: &[u8; 32], id: &MessageId, emoji: u8, now: u64) -> Result<(), ChatError> {
        let env = self.chat.react_dm(to, id, emoji, now)?;
        self.send_envelopes(vec![env], now);
        Ok(())
    }

    /// The same, on a message in a group.
    pub fn react_group(&mut self, group: &GroupId, id: &MessageId, emoji: u8, now: u64) -> Result<(), ChatError> {
        let envs = self.chat.react_group(group, id, emoji, now)?;
        self.send_envelopes(envs, now);
        Ok(())
    }

    pub fn create_group(
        &mut self,
        name: &str,
        members: &[[u8; 32]],
        allows_machines: bool,
        now: u64,
    ) -> Result<GroupId, ChatError> {
        let (gid, envs) =
            self.chat
                .create_group(self.node.identity(), name, members, allows_machines, now)?;
        self.send_envelopes(envs, now);
        Ok(gid)
    }

    /// Group invites from people we haven't paired back with (see
    /// [`ChatEvent::GroupInvite`]).
    pub fn group_invites(&self) -> Vec<(GroupId, String, treeline_core::identity::KeyId, usize, u64)> {
        self.chat.group_invites()
    }

    /// Joins a group we were invited to. Returns what happened (the join,
    /// and any of its messages that arrived meanwhile), for the app to show.
    pub fn accept_group_invite(&mut self, group: &GroupId, now: u64) -> Result<Vec<Activity>, ChatError> {
        let got = self.chat.accept_invite(group, now)?;
        let mut out = Vec::new();
        for ev in got.events {
            self.private_media_event(&ev, now, &mut out);
            if !matches!(ev, ChatEvent::MediaPart { .. }) {
                out.push(Activity::Chat(ev));
            }
        }
        if !got.replies.is_empty() {
            self.send_envelopes(got.replies, now);
        }
        Ok(out)
    }

    pub fn decline_group_invite(&mut self, group: &GroupId) -> bool {
        self.chat.decline_invite(group)
    }

    pub fn send_group(
        &mut self,
        group: &GroupId,
        text: &str,
        media: Vec<MediaRef>,
        now: u64,
    ) -> Result<MessageId, ChatError> {
        let (id, envs) = self.chat.send_group(group, text, media, now)?;
        self.send_envelopes(envs, now);
        Ok(id)
    }

    pub fn add_member(
        &mut self,
        group: &GroupId,
        who: &[u8; 32],
        now: u64,
    ) -> Result<(), ChatError> {
        let envs = self
            .chat
            .add_member(self.node.identity(), group, who, now)?;
        self.send_envelopes(envs, now);
        Ok(())
    }

    pub fn remove_member(
        &mut self,
        group: &GroupId,
        who: &[u8; 32],
        now: u64,
    ) -> Result<(), ChatError> {
        let envs = self
            .chat
            .remove_member(self.node.identity(), group, who, now)?;
        self.send_envelopes(envs, now);
        Ok(())
    }

    /// Changes a group as us (owner or admin; see `GroupState::allows`).
    /// Returns what changed, for the line in the conversation.
    pub fn group_edit(&mut self, group: &GroupId, action: GroupAction, now: u64) -> Result<Vec<GroupChange>, ChatError> {
        let id = self.node.identity();
        let (envs, changes) = match action {
            GroupAction::Add(who) => self.chat.add_members(id, group, &who, now)?,
            GroupAction::Remove(who) => self.chat.remove_members(id, group, &who, now)?,
            GroupAction::Admin(who, on) => self.chat.set_admin(id, group, &who, on, now)?,
            GroupAction::Owner(who) => self.chat.make_owner(id, group, &who, now)?,
            GroupAction::Edit { name, about } => self.chat.edit_group(id, group, &name, &about, now)?,
            GroupAction::OnlyAdminsPost(on) => self.chat.set_only_admins_post(id, group, on, now)?,
            GroupAction::Close => self.chat.close_group(id, group, now)?,
        };
        self.send_envelopes(envs, now);
        Ok(changes)
    }

    /// Leaves a group (handing it on first if we own it).
    pub fn leave_group(&mut self, group: &GroupId, now: u64) -> Result<(), ChatError> {
        let envs = self.chat.leave_group(self.node.identity(), group, now)?;
        self.send_envelopes(envs, now);
        Ok(())
    }

    /// Forgets a closed group, or one we were taken out of, on this device.
    pub fn forget_group(&mut self, group: &GroupId) {
        self.chat.forget_group(group);
    }

    /// Envelopes this phone is carrying for others.
    pub fn carried_envelopes(&self) -> usize {
        self.envelopes.len()
    }

    fn keys_frame(keys: &ChatKeys, hops: u8) -> Option<Frame> {
        postcard::to_allocvec(keys)
            .ok()
            .map(|k| Frame::ChatKeys { hops, keys: k })
    }

    /// Asks for media we don't have yet (over a fast link, when one exists).
    pub fn want(&mut self, m: &MediaRef) {
        if self.media.contains_key(&m.hash) || self.wanted.contains_key(&m.hash) {
            return;
        }
        // A reference from a message or profile names its own size; never
        // believe one bigger than anything the app would ever send.
        if m.size == 0 || m.size > treeline_core::post::MAX_VIDEO_BYTES.max(treeline_core::post::MAX_MEDIA_BYTES) {
            return;
        }
        let in_flight: usize = self.wanted.values().map(|w| w.buf.len()).sum();
        if self.wanted.len() >= MAX_WANTED || in_flight + m.size as usize > WANTED_BYTES {
            // No room right now: it starts when something else finishes.
            if !self.deferred.iter().any(|d| d.hash == m.hash) {
                if self.deferred.len() >= DEFERRED_MAX {
                    self.deferred.pop_front();
                }
                self.deferred.push_back(m.clone());
            }
            return;
        }
        let chunks = (m.size as usize).div_ceil(MEDIA_CHUNK).max(1);
        self.wanted.insert(
            m.hash,
            Wanted {
                media: m.clone(),
                buf: vec![0; m.size as usize],
                have: vec![false; chunks],
                asked_at: None,
                progress_at: self.clock_secs,
            },
        );
    }

    /// Media still waiting for a fast link.
    pub fn pending_media(&self) -> usize {
        self.wanted.len()
    }

    fn feed_quote_inner(&self, p: &treeline_core::post::InnerPost) -> FeedQuote {
        FeedQuote {
            id: p.id(),
            author: p.author.sign_pk,
            display_name: p.body.display_name.clone(),
            kind: p.body.kind,
            title: p.body.title.clone(),
            text: p.body.text.clone(),
            sent_at: p.created_at,
            media: p.body.media.clone(),
            quoted: None,
            hidden: self.node.trust.trust(&p.author.sign_pk)
                == treeline_core::trust::Trust::Flagged,
        }
    }

    fn feed_quote(&self, p: &treeline_core::post::QuotedPost) -> FeedQuote {
        FeedQuote {
            id: p.id(),
            author: p.author.sign_pk,
            display_name: p.body.display_name.clone(),
            kind: p.body.kind,
            title: p.body.title.clone(),
            text: p.body.text.clone(),
            sent_at: p.created_at,
            media: p.body.media.clone(),
            quoted: p
                .body
                .quoted
                .as_ref()
                .map(|q| Box::new(self.feed_quote_inner(q))),
            hidden: self.node.trust.trust(&p.author.sign_pk)
                == treeline_core::trust::Trust::Flagged,
        }
    }

    /// The feed, newest first, with sent and received times. Reposts of
    /// people you've hidden are left out.
    /// The public timeline: posts, newest first (comments sit under their
    /// posts, see `comments_on`).
    pub fn feed(&self, include_unvouched: bool) -> Vec<FeedItem> {
        self.all_items(include_unvouched).into_iter().filter(|i| i.reply_to.is_none()).collect()
    }

    /// The comments under a post, oldest first.
    pub fn comments_on(&self, post: &PostId, include_unvouched: bool) -> Vec<FeedItem> {
        let mut v: Vec<FeedItem> =
            self.all_items(include_unvouched).into_iter().filter(|i| i.reply_to.as_ref() == Some(post)).collect();
        v.sort_by_key(|i| (i.sent_at, i.id));
        v
    }

    /// Every post held here, comments included.
    pub fn all_items(&self, include_unvouched: bool) -> Vec<FeedItem> {
        use treeline_core::post::PostKind;
        let me = self.node.id();
        let all = self.node.timeline(&TimelineFilter::default(), true);
        let mut counts: HashMap<PostId, (u32, u32, bool)> = HashMap::new();
        let mut comments: HashMap<PostId, u32> = HashMap::new();
        for i in &all {
            let p = &i.stored.post;
            if let Some(parent) = p.body.reply_to {
                *comments.entry(parent).or_default() += 1;
            }
            if let Some(q) = &p.body.quoted {
                let c = counts.entry(q.id()).or_default();
                if p.body.kind == PostKind::Repost {
                    c.0 += 1;
                    c.2 |= p.author.sign_pk == me;
                } else {
                    c.1 += 1;
                }
            }
        }
        self.node
            .timeline(&TimelineFilter::default(), include_unvouched)
            .into_iter()
            .map(|i| {
                let id = i.stored.id;
                let quoted = i
                    .stored
                    .post
                    .body
                    .quoted
                    .as_ref()
                    .map(|q| Box::new(self.feed_quote(q)));
                // A repost counts toward the original's numbers.
                let key = if i.stored.post.body.kind == PostKind::Repost {
                    quoted.as_ref().map(|q| q.id).unwrap_or(id)
                } else {
                    id
                };
                let (reposts, quotes, mine) = counts.get(&key).copied().unwrap_or_default();
                (i, id, quoted, reposts, quotes, mine)
            })
            .filter(|(i, _, quoted, ..)| {
                !(i.stored.post.body.kind == PostKind::Repost
                    && quoted.as_ref().is_some_and(|q| q.hidden))
            })
            .map(
                |(i, id, quoted, reposts, quotes, reposted_by_me)| FeedItem {
                    id,
                    author: i.stored.post.author.sign_pk,
                    kind: i.stored.post.body.kind,
                    title: i.stored.post.body.title.clone(),
                    text: i.stored.post.body.text.clone(),
                    sent_at: i.stored.post.created_at,
                    received_at: i.stored.received_at,
                    hops: i.stored.hops,
                    trusted: i.trust.is_trusted(),
                    media: i.stored.post.body.media.clone(),
                    display_name: i.stored.post.body.display_name.clone(),
                    quoted,
                    reposts,
                    quotes,
                    reposted_by_me,
                    reply_to: i.stored.post.body.reply_to,
                    comments: comments.get(&id).copied().unwrap_or(0),
                },
            )
            .collect()
    }

    /// Everything we'd catch a neighbour up on, in sending order, with
    /// each item's bucket and id.
    fn catch_up_items(&self, now: u64) -> Vec<(u8, [u8; 8], Frame)> {
        let mut out = Vec::new();
        let packets = |class: u8, list: Vec<Packet>, out: &mut Vec<(u8, [u8; 8], Frame)>| {
            for p in list {
                let (Ok(payload), Ok(bytes)) = (postcard::to_allocvec(&p.payload), p.encode()) else {
                    continue;
                };
                let id = item_id(&payload);
                out.push((bucket_of(class, &id), id, Frame::Packet(bytes)));
            }
        };
        // Community alerts before anything else, then vouches (so posts land
        // as trusted), then profiles and chat keys (ours, and those of people
        // we trust), then the rest.
        packets(0, self.node.alerts_to_share(now), &mut out);
        packets(0, self.node.sync_packets(), &mut out);
        let mut keys = vec![self.chat.keys().clone()];
        keys.extend(
            self.chat
                .known_keys()
                .filter(|k| self.node.trust.trust(&k.owner_id()).is_trusted())
                .cloned(),
        );
        for k in keys {
            if let Ok(bytes) = postcard::to_allocvec(&k) {
                let id = item_id(&bytes);
                out.push((bucket_of(0, &id), id, Frame::ChatKeys { hops: 0, keys: bytes }));
            }
        }
        packets(0, self.node.profiles_to_share(), &mut out);
        packets(1, self.node.posts_to_share(now), &mut out);
        packets(1, self.node.reactions_to_share(now), &mut out);
        packets(1, self.node.listings_to_share(now), &mut out);
        packets(1, self.node.ratings_to_share(now), &mut out);
        packets(1, self.node.flags_to_share(now), &mut out);
        for (env, hops) in self.envelopes.to_share(now) {
            if let Ok(bytes) = env.encode() {
                let id = item_id(&bytes);
                out.push((bucket_of(2, &id), id, Frame::Sealed { hops, envelope: bytes }));
            }
        }
        out
    }

    /// The bucketed ids of what we hold. Reused within the same second
    /// (a crowd arriving at once costs one build, not one each), and
    /// dropped as soon as anything new arrives, so it's never out of date.
    fn inventory(&mut self, now: u64) -> &Inventory {
        let stale = self
            .inventory
            .as_ref()
            .is_none_or(|i| i.built_at != now);
        if stale {
            let mut ids = vec![Vec::new(); crate::frame::SYNC_BUCKETS];
            let mut summary = vec![(0u32, 0u64); crate::frame::SYNC_BUCKETS];
            for (b, id, _) in self.catch_up_items(now) {
                let b = b as usize;
                ids[b].push(id);
                summary[b].0 += 1;
                summary[b].1 = summary[b].1.wrapping_add(u64::from_le_bytes(id));
            }
            self.inventory = Some(Inventory { built_at: now, ids, summary });
        }
        self.inventory.as_ref().expect("just built")
    }

    fn send_summary(&mut self, to: &NeighborId, now: u64) {
        let summary = self.inventory(now).summary.clone();
        let _ = self.links.send(to, &Frame::SyncSummary(summary), false);
    }

    /// The old way, for older devices: send everything.
    fn full_catch_up(&mut self, to: &NeighborId, now: u64) {
        for (_, _, f) in self.catch_up_items(now) {
            let _ = self.links.send(to, &f, false);
        }
    }

    /// Their summary: for every bucket that differs from ours, tell them
    /// the ids we hold there. Both sides do this, and each then sends the
    /// other just what it lacks.
    fn on_sync_summary(&mut self, from: &NeighborId, theirs: &[(u32, u64)], now: u64) {
        self.awaiting_summary.remove(from);
        if theirs.len() != crate::frame::SYNC_BUCKETS {
            self.strike(from, now);
            return;
        }
        let inv = self.inventory(now);
        let differ: Vec<usize> = (0..crate::frame::SYNC_BUCKETS).filter(|b| inv.summary[*b] != theirs[*b]).collect();
        let mut frames = Vec::new();
        let (mut buckets, mut ids): (Vec<u8>, Vec<[u8; 8]>) = (Vec::new(), Vec::new());
        for b in differ {
            let mine = &inv.ids[b];
            if !buckets.is_empty() && ids.len() + mine.len() > crate::frame::SYNC_IDS_PER_FRAME {
                frames.push(Frame::SyncHave { buckets: std::mem::take(&mut buckets), ids: std::mem::take(&mut ids) });
            }
            buckets.push(b as u8);
            // A bucket too big for one frame (never with today's limits)
            // just lists part: the rest is sent again and dropped as a repeat.
            let room = crate::frame::SYNC_IDS_PER_FRAME.saturating_sub(ids.len());
            ids.extend(mine.iter().take(room));
        }
        if !buckets.is_empty() {
            frames.push(Frame::SyncHave { buckets, ids });
        }
        for f in frames {
            let _ = self.links.send(from, &f, false);
        }
    }

    /// What they hold in some buckets: send what they lack there. Each
    /// bucket is answered once per meeting.
    fn on_sync_have(&mut self, from: &NeighborId, buckets: &[u8], ids: &[[u8; 8]], now: u64) {
        if ids.len() > crate::frame::SYNC_IDS_PER_FRAME || buckets.len() > crate::frame::SYNC_BUCKETS {
            self.strike(from, now);
            return;
        }
        let done = self
            .answered
            .entry(*from)
            .or_insert_with(|| vec![false; crate::frame::SYNC_BUCKETS]);
        let mut fresh = [false; crate::frame::SYNC_BUCKETS];
        for b in buckets {
            let b = *b as usize;
            if !done[b] {
                done[b] = true;
                fresh[b] = true;
            }
        }
        if !fresh.iter().any(|f| *f) {
            return;
        }
        let theirs: HashSet<[u8; 8]> = ids.iter().copied().collect();
        for (b, id, f) in self.catch_up_items(now) {
            if fresh[b as usize] && !theirs.contains(&id) {
                let _ = self.links.send(from, &f, false);
            }
        }
    }

    /// A neighbour sent something forged; too many and it's ignored a while.
    fn strike(&mut self, from: &NeighborId, now: u64) {
        if self.guard.strike(from, now) {
            self.links.block(from, now + crate::guard::QUIET_SECS);
            self.guard.forget(from);
        }
    }

    /// Drops media that stopped making progress, and starts waiting ones
    /// as room frees up.
    fn tidy_wanted(&mut self, now: u64) {
        self.clock_secs = now;
        self.wanted.retain(|_, w| {
            if w.progress_at == 0 {
                w.progress_at = now; // wanted before the first tick
            }
            now.saturating_sub(w.progress_at) < WANTED_GIVE_UP_SECS
        });
        let waiting: Vec<MediaRef> = self.deferred.drain(..).collect();
        for m in waiting {
            self.want(&m);
        }
    }

    fn ask_for_media(&mut self, now: u64) {
        let neighbors: Vec<NeighborId> = self.links.neighbors().copied().collect();
        let due: Vec<[u8; 32]> = self
            .wanted
            .iter()
            .filter(|(_, w)| {
                w.asked_at
                    .is_none_or(|t| now.saturating_sub(t) >= MEDIA_RETRY_SECS)
            })
            .map(|(h, _)| *h)
            .collect();
        for hash in due {
            let mut asked = false;
            let need_fast = self.wanted.get(&hash).is_none_or(|w| w.media.size > SMALL_MEDIA_BYTES);
            for n in &neighbors {
                if self.links.send(n, &Frame::MediaWant { hash }, need_fast).is_ok() {
                    asked = true;
                }
            }
            if asked && let Some(w) = self.wanted.get_mut(&hash) {
                w.asked_at = Some(now);
            }
        }
    }

    fn serve_media(&mut self, to: &NeighborId, hash: [u8; 32]) {
        let Some(m) = self.media.get(&hash) else {
            return;
        };
        let total = m.original.len() as u32;
        let need_fast = total > SMALL_MEDIA_BYTES;
        let chunks: Vec<(u32, Vec<u8>)> = m
            .original
            .chunks(MEDIA_CHUNK)
            .enumerate()
            .map(|(i, c)| ((i * MEDIA_CHUNK) as u32, c.to_vec()))
            .collect();
        for (offset, data) in chunks {
            // Photos never crawl over Bluetooth; only small things do.
            if self
                .links
                .send(
                    to,
                    &Frame::MediaChunk {
                        hash,
                        offset,
                        total,
                        data,
                    },
                    need_fast,
                )
                .is_err()
            {
                return;
            }
        }
    }

    fn take_chunk(
        &mut self,
        hash: [u8; 32],
        offset: u32,
        total: u32,
        data: Vec<u8>,
        via: TransportKind,
        now: u64,
    ) -> Option<Activity> {
        let w = self.wanted.get_mut(&hash)?;
        let off = offset as usize;
        if total != w.media.size
            || !off.is_multiple_of(MEDIA_CHUNK)
            || data.is_empty()
            || data.len() > MEDIA_CHUNK
            || off + data.len() > w.buf.len()
            || (off + data.len() != w.buf.len() && data.len() != MEDIA_CHUNK)
        {
            return None; // doesn't fit what the author signed: ignore it
        }
        let idx = off / MEDIA_CHUNK;
        if w.have[idx] {
            return None;
        }
        w.buf[off..off + data.len()].copy_from_slice(&data);
        w.have[idx] = true;
        w.progress_at = now;
        if !w.have.iter().all(|h| *h) {
            return None;
        }
        let w = self.wanted.remove(&hash)?;
        if w.media.kind == treeline_core::post::MediaKind::LockedApp {
            // Locked: nothing can open it until the buyer has the key, and
            // nothing shows it. It must be exactly the file the seller signed
            // for; Shield checks what's inside once it's unlocked.
            if !w.media.matches(&w.buf) {
                return None;
            }
            self.keep_media(hash, w.buf, now);
            return Some(Activity::MediaReceived { hash, received_at: now, via });
        }
        match self.shield.check_incoming(&w.media, &w.buf) {
            Verdict::Clean(_) => {
                self.keep_media(hash, w.buf, now);
                Some(Activity::MediaReceived {
                    hash,
                    received_at: now,
                    via,
                })
            }
            Verdict::Blocked(reason) => Some(Activity::MediaBlocked { hash, reason }),
        }
    }

    /// Runs one round of background work. Call it a few times a second.
    pub fn tick(&mut self, now: u64) -> Vec<Activity> {
        self.tick_ms(now * 1_000)
    }

    /// Like [`Service::tick`], with millisecond time (needed for live audio).
    pub fn tick_ms(&mut self, now_ms: u64) -> Vec<Activity> {
        let now = now_ms / 1_000;
        let mut out = Vec::new();
        self.last_now = now;
        self.links.set_clock(now);
        for ev in self.links.poll() {
            match ev {
                LinkEvent::NeighborUp(n) => {
                    out.push(Activity::NeighborUp {
                        routes: self.links.routes(&n),
                    });
                    // Compare first, then send only what they're missing
                    // (see `on_sync_summary`). Older devices don't answer and
                    // get the full catch-up after LEGACY_CATCH_UP_SECS.
                    if self.old_catch_up {
                        self.full_catch_up(&n, now);
                    } else {
                        self.send_summary(&n, now);
                        self.awaiting_summary.insert(n, now);
                    }
                    for w in self.wanted.values_mut() {
                        w.asked_at = None; // ask the newcomer straight away
                    }
                    // Chat keys (ours, and those of people we trust) are part of the catch-up.
                    self.space_neighbor_up(&n);
                    if !self.links.has_fast_route(&n) {
                        self.share_lan_addrs(&n);
                    }
                    if !self.links.has_fast_route(&n)
                        && let Some(w) = self.wifi_direct.as_mut()
                    {
                        let o = w.neighbor_up(n);
                        self.send_wfd(o);
                    }
                    // Sealed mail we're carrying is part of the catch-up.
                }
                LinkEvent::NeighborDown(n) => {
                    self.awaiting_summary.remove(&n);
                    self.answered.remove(&n);
                    self.guard.forget(&n);
                    self.space_neighbor_down(&n);
                    if let Some(w) = self.wifi_direct.as_mut() {
                        w.neighbor_down(&n);
                    }
                    out.push(Activity::NeighborDown);
                }
                LinkEvent::Frame { from, via, frame } => match frame {
                    Frame::Hello { .. } => {}
                    Frame::LanAddrs(addrs) => self.dial_lan_addrs(&from, addrs),
                    Frame::WifiDirect(m) => {
                        let fast = self.links.has_fast_route(&from);
                        let me = self.links.session();
                        if via == TransportKind::Bluetooth
                            && let Some(w) = self.wifi_direct.as_mut()
                        {
                            let o = w.receive(from, m, &me, fast, now);
                            self.send_wfd(o);
                        }
                    }
                    Frame::Packet(bytes) => {
                        if !self.guard.allow_packet(&from, now) {
                            continue; // this neighbour is sending far too much
                        }
                        let Ok(packet) = Packet::decode(&bytes) else {
                            continue;
                        };
                        let result = self.node.receive(&packet, now);
                        if result.accepted {
                            self.inventory = None;
                        }
                        if matches!(
                            result.rejected,
                            Some(RejectReason::Invalid(treeline_core::Error::BadSignature | treeline_core::Error::BadKey))
                        ) {
                            self.strike(&from, now);
                            continue;
                        }
                        if let Some(relay) = &result.relay
                            && let Ok(b) = relay.encode()
                        {
                            self.inventory = None;
                            self.links.broadcast(&Frame::Packet(b), Some(&from));
                        }
                        // Someone's picture badge: small, so fetch it whatever the link.
                        if result.accepted
                            && let Payload::Profile(card) = &packet.payload
                            && let Some(m) = &card.photo
                        {
                            self.want(m);
                        }
                        if result.accepted
                            && let Payload::Listing(l) = &packet.payload
                        {
                            let id = l.id();
                            let trusted = self.node.trust.trust(&l.seller()).is_trusted();
                            if trusted || self.auto_fetch_unvouched {
                                for m in &l.body.photos {
                                    self.want(m);
                                }
                            }
                            self.learn_seller_keys(&id);
                            out.push(Activity::ListingReceived { id });
                        }
                        if result.accepted
                            && let Payload::AppListing(a) = &packet.payload
                        {
                            let id = a.listing.id();
                            let trusted = self.node.trust.trust(&a.listing.seller()).is_trusted();
                            if trusted || self.auto_fetch_unvouched {
                                // The screenshots only: the locked app is fetched by a buyer.
                                for m in &a.listing.body.photos {
                                    self.want(m);
                                }
                            }
                            self.learn_seller_keys(&id);
                            out.push(Activity::ListingReceived { id });
                        }
                        if result.accepted
                            && let Payload::JobListing(j) = &packet.payload
                        {
                            let id = j.listing.id();
                            let trusted = self.node.trust.trust(&j.listing.seller()).is_trusted();
                            if trusted || self.auto_fetch_unvouched {
                                for m in &j.listing.body.photos {
                                    self.want(m);
                                }
                            }
                            self.learn_seller_keys(&id);
                            out.push(Activity::ListingReceived { id });
                        }
                        if result.accepted {
                            match &packet.payload {
                                Payload::Alert(a) => out.push(Activity::Alert { key: a.key(), new: a.draft.seq == 0 }),
                                Payload::AlertVote(v) => out.push(Activity::Alert { key: v.alert, new: false }),
                                _ => {}
                            }
                        }
                        if result.accepted
                            && let Payload::Flag(f) = &packet.payload
                        {
                            out.push(Activity::ListingReceived { id: f.listing });
                        }
                        if result.accepted
                            && let Payload::ListingUpdate(u) = &packet.payload
                        {
                            self.learn_seller_keys(&u.listing);
                            out.push(Activity::ListingReceived { id: u.listing });
                        }
                        if result.accepted
                            && let Payload::Post(post) = &packet.payload
                        {
                            let trusted = self.node.trust.trust(&post.author.sign_pk).is_trusted();
                            if trusted || self.auto_fetch_unvouched {
                                for m in post.all_media() {
                                    self.want(&m);
                                }
                            }
                            out.push(Activity::PostReceived {
                                id: post.id(),
                                sent_at: post.created_at,
                                received_at: now,
                                hops: packet.hops,
                                via,
                                trusted,
                            });
                        }
                    }
                    Frame::Sealed { hops, envelope } => {
                        if !self.envelope_limiter.allow(&neighbor_key(&from), now) {
                            continue;
                        }
                        let Ok(env) = Envelope::decode(&envelope) else {
                            continue;
                        };
                        let Ok(fresh) = self.envelopes.accept(&env, hops, now) else {
                            continue;
                        };
                        if fresh {
                            self.inventory = None;
                        }
                        let got = self.chat.receive(&env, now);
                        for ev in got.events {
                            self.private_media_event(&ev, now, &mut out);
                            if !matches!(ev, ChatEvent::MediaPart { .. }) {
                                out.push(Activity::Chat(ev));
                            }
                        }
                        if !got.replies.is_empty() {
                            self.send_envelopes(got.replies, now);
                        }
                        // Keep carrying it either way: a relay that dropped mail
                        // addressed to it would reveal who it was for.
                        if fresh
                            && hops < treeline_chat::relay::MAX_HOPS
                            && let Ok(bytes) = env.encode()
                        {
                            self.links.broadcast(
                                &Frame::Sealed {
                                    hops: hops + 1,
                                    envelope: bytes,
                                },
                                Some(&from),
                            );
                        }
                    }
                    f @ (Frame::SpaceAnnounce { .. }
                    | Frame::SpaceState(_)
                    | Frame::SpaceJoin { .. }
                    | Frame::SpaceJoined { .. }
                    | Frame::SpaceLeave { .. }
                    | Frame::SpaceHand(_)
                    | Frame::SpaceReaction(_)
                    | Frame::SpaceComment(_)
                    | Frame::SpaceAudio(_)
                    | Frame::SpaceFloor(_)
                    | Frame::SpaceCount { .. }) => self.space_frame(from, via, f, now_ms, &mut out),
                    Frame::ChatKeys { hops, keys } => {
                        if !self.guard.allow_packet(&from, now) {
                            continue;
                        }
                        let Ok(k) = postcard::from_bytes::<ChatKeys>(&keys) else {
                            continue;
                        };
                        if k.verify().is_err() {
                            self.strike(&from, now);
                            continue;
                        }
                        if k.owner_id() == self.node.id() {
                            continue;
                        }
                        // Pass keys on only the first time we see them: passing
                        // on ones we already had multiplied every meeting
                        // into a flood across the whole mesh.
                        let fresh = !self.chat.known_keys().any(|x| *x == k);
                        let _ = self.chat.learn_keys(&k);
                        if fresh {
                            self.inventory = None;
                            self.send_owed_keys(&k.owner_id(), now);
                        }
                        if !fresh && !self.old_key_relay {
                            continue;
                        }
                        let trusted = self.node.trust.trust(&k.owner_id()).is_trusted();
                        // Sellers' keys travel too, so buyers further away can message them.
                        let selling = self.node.market.up_by(&k.owner_id(), now) > 0;
                        if (trusted || selling)
                            && hops < self.node_cfg_max_hops()
                            && let Some(f) = Self::keys_frame(&k, hops + 1)
                        {
                            self.links.broadcast(&f, Some(&from));
                        }
                    }
                    Frame::MediaWant { hash } => {
                        let Some(size) = self.media.get(&hash).map(|m| m.original.len() as u64) else {
                            continue;
                        };
                        let small = size <= SMALL_MEDIA_BYTES as u64;
                        if (via.is_fast() || small) && self.guard.allow_media(&from, &hash, size, now) {
                            self.serve_media(&from, hash);
                        }
                    }
                    Frame::SyncSummary(_) | Frame::SyncHave { .. } if self.old_catch_up => {}
                    Frame::SyncSummary(theirs) => self.on_sync_summary(&from, &theirs, now),
                    Frame::SyncHave { buckets, ids } => self.on_sync_have(&from, &buckets, &ids, now),
                    Frame::MediaChunk {
                        hash,
                        offset,
                        total,
                        data,
                    } => {
                        if (via.is_fast() || total <= SMALL_MEDIA_BYTES)
                            && let Some(a) = self.take_chunk(hash, offset, total, data, via, now)
                        {
                            out.push(a);
                        }
                    }
                },
            }
        }
        // Neighbours that never sent a summary are older devices: catch
        // them up the old way.
        let late: Vec<NeighborId> = self
            .awaiting_summary
            .iter()
            .filter(|(_, t)| now.saturating_sub(**t) >= LEGACY_CATCH_UP_SECS)
            .map(|(n, _)| *n)
            .collect();
        for n in late {
            self.awaiting_summary.remove(&n);
            if self.links.neighbors().any(|x| *x == n) {
                self.full_catch_up(&n, now);
            }
        }
        // Now and then, tell neighbours we only reach over Bluetooth where
        // we are on the WLAN (Wi-Fi may have come on since we met).
        if self.lan.is_some() && now.saturating_sub(self.last_lan_share) >= 20 {
            self.last_lan_share = now;
            let slow: Vec<NeighborId> = self
                .links
                .neighbors()
                .copied()
                .filter(|n| !self.links.has_fast_route(n))
                .collect();
            for n in slow {
                self.share_lan_addrs(&n);
            }
        }
        if self.wifi_direct.is_some() {
            let me = self.links.session();
            let ns: Vec<(NeighborId, bool)> = self
                .links
                .neighbors()
                .copied()
                .collect::<Vec<_>>()
                .into_iter()
                .map(|n| (n, self.links.has_fast_route(&n)))
                .collect();
            let o = self.wifi_direct.as_mut().unwrap().tick(now, &ns, &me);
            self.send_wfd(o);
        }
        self.tidy_wanted(now);
        self.ask_for_media(now);
        self.space_periodic(now_ms, &mut out);
        if now.saturating_sub(self.last_housekeeping) >= HOUSEKEEPING_SECS {
            self.node.tick(now);
            self.node.tidy_reactions(now);
            self.envelopes.prune(now);
            self.private_media.tidy(now);
            self.last_housekeeping = now;
        }
        out
    }

    fn node_cfg_pow_bits(&self) -> u8 {
        self.node.pow_bits()
    }

    fn node_cfg_max_hops(&self) -> u8 {
        7
    }

    /// Trust of an author, for the UI.
    pub fn trust_of(&self, author: &[u8; 32]) -> Trust {
        self.node.trust.trust(author)
    }

    /// Sends a frame to a specific neighbour (used by tests and the DM layer).
    pub fn send_frame(
        &mut self,
        to: &NeighborId,
        frame: &Frame,
    ) -> Result<TransportKind, NetError> {
        self.links.send(to, frame, false)
    }

    pub fn neighbors(&self) -> Vec<NeighborId> {
        self.links.neighbors().copied().collect()
    }

    pub fn routes(&self, n: &NeighborId) -> Vec<TransportKind> {
        self.links.routes(n)
    }

    #[doc(hidden)]
    pub fn known_neighbors(&self) -> HashSet<NeighborId> {
        self.links.neighbors().copied().collect()
    }
}
