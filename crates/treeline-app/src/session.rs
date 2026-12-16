//! One person's running Treeline: the engine, their saved profile, chat
//! threads, and every action the screens offer. The desktop and Android apps
//! are thin wrappers around this, so they behave the same and stay
//! compatible. Views are returned as JSON, the shape both apps' screens read.
//!
//! Sound is the one thing left to each app (cpal on desktop, AudioRecord and
//! AudioTrack on Android); they reach the engine through `svc`.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value};
use treeline_chat::client::{ChatEvent, GroupChange, GroupId};
use treeline_core::identity::{KeyId, KeyKind};
use treeline_core::deal::{Deal, DealMsg, DealOffer};
use treeline_core::market::{Held, ListingBody, ListingStatus, Wallet};
use crate::deals::{AppState, DealRec, DealStatus, ReceiptInfo};
use treeline_core::node::NodeConfig;
use treeline_core::post::{MediaKind, MediaRef, PostBody, PostKind};
use treeline_net::link::TransportKind;
use treeline_net::bluetooth::{BluetoothHandle, BluetoothTransport};
use treeline_net::lan::{LanConfig, LanHandle, LanTransport};
use treeline_net::wifi_direct::{self, WifiDirectHandle};
use treeline_net::service::{Activity, FeedQuote, GroupAction, Service};
use treeline_spaces::protocol::REACTIONS;

use crate::{decode_pair, kind_str, parse_16, parse_id, post_err, short, store};

pub type R = Result<Value, String>;

/// How long public posts live.
pub const POST_LIFETIME: u64 = 7 * 86_400;
/// Largest file you can attach.
pub const MAX_ATTACH_BYTES: usize = 25 * 1024 * 1024;

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn now() -> u64 {
    now_ms() / 1_000
}

#[derive(Clone, Serialize, serde::Deserialize)]
pub struct ChatItem {
    pub mine: bool,
    pub from: String,
    pub text: String,
    pub sent_at: u64,
    pub received_at: Option<u64>,
    pub delivered_at: Option<u64>,
    pub id: String,
    pub machine: bool,
    /// Who reacted how (person id → 1 👍, 2 👎, 3 🖕).
    #[serde(default)]
    pub reactions: std::collections::BTreeMap<String, u8>,
    /// Photos, voice notes, videos and files in the message (kept sealed
    /// in `chat-media`; see `chatmedia`). (Build 24.)
    #[serde(default)]
    pub media: Vec<MediaRef>,
}

#[derive(Clone, Serialize, serde::Deserialize)]
pub struct GroupMeta {
    pub name: String,
    pub items: Vec<ChatItem>,
}

pub fn media_json(m: &MediaRef) -> Value {
    json!({
        "hash": hex::encode(m.hash),
        "kind": match m.kind { MediaKind::Image => "image", MediaKind::Audio => "audio", MediaKind::File => "file", MediaKind::Video => "video", MediaKind::LockedApp => "app" },
        "name": m.name,
        "size": m.size,
        "duration_ms": m.duration_ms,
    })
}

/// A certificate fingerprint as people read them: AB:CD:… (first 16 bytes).
fn cert_text(c: &[u8; 32]) -> String {
    c[..16].iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

fn permission_json(p: &str, why: Option<&str>) -> Value {
    json!({
        "name": p,
        "short": p.strip_prefix("android.permission.").unwrap_or(p),
        "risk": treeline_shield::apk::risk(p),
        "why": why,
    })
}

/// A line in a group conversation saying what changed (not a message).
fn system_item(text: String) -> ChatItem {
    ChatItem {
        mine: false,
        from: String::new(),
        text,
        sent_at: now(),
        received_at: None,
        delivered_at: None,
        id: format!("sys-{}", hex::encode(rand::random::<[u8; 8]>())),
        machine: false,
        reactions: Default::default(),
        media: vec![],
    }
}

/// "owner", "admin" or "member".
fn role_of(s: &treeline_chat::client::GroupState, k: &KeyId) -> &'static str {
    if s.owner == *k {
        "owner"
    } else if s.admins.contains(k) {
        "admin"
    } else {
        "member"
    }
}

/// Wording for a group change that wasn't allowed or couldn't be made.
pub fn group_err(e: treeline_chat::ChatError) -> String {
    match e {
        treeline_chat::ChatError::UnknownContact => "You don't have their chat keys yet. Pair with them first, or wait until your phones have met.".into(),
        treeline_chat::ChatError::Group(m) => {
            let mut c = m.chars();
            match c.next() {
                Some(f) => format!("{}{}.", f.to_uppercase(), c.as_str()),
                None => "That didn't work.".into(),
            }
        }
        e => chat_err(e),
    }
}

pub fn chat_err(e: treeline_chat::ChatError) -> String {
    match e {
        treeline_chat::ChatError::TooLarge => "Too big for one message (up to 4,000 characters and 3 MB of files).".into(),
        e => e.to_string(),
    }
}

pub fn space_err(e: treeline_spaces::SpaceError) -> String {
    e.to_string()
}

pub struct Session {
    /// Which radio each post arrived over, for the "walked here" trail line.
    arrived_via: HashMap<treeline_core::post::PostId, TransportKind>,
    pub svc: Service,
    pub dir: PathBuf,
    pub profile: store::Profile,
    pub lan: Option<LanHandle>,
    pub threads: HashMap<KeyId, Vec<ChatItem>>,
    pub groups: HashMap<GroupId, GroupMeta>,
    pub attachments: HashMap<String, MediaRef>,
    /// Checked files waiting to go in a private message (never in the
    /// public media store).
    private_attachments: HashMap<String, (MediaRef, Vec<u8>)>,
    /// A figure being picked (see `set_figure`).
    pending_figure: Option<u8>,
    pub reactions: VecDeque<Value>,
    /// Comments in the live Space (memory only; cleared when it ends).
    pub comments: VecDeque<Value>,
    /// Why WLAN couldn't start, if it didn't.
    pub lan_error: Option<String>,
    /// For the platform's Bluetooth LE code (off until it says the radio is on).
    pub bt: BluetoothHandle,
    /// For the platform's Wi-Fi Direct code (it sets what it can do).
    pub wfd: Option<WifiDirectHandle>,
    /// What the platform radio code last reported ("Bluetooth is off", ...).
    pub radio_notes: HashMap<String, String>,
    /// When to send your card again after an edit (see `set_profile`).
    profile_resend_at: Option<u64>,
    /// What was last saved to disk (see `carry`), and when (ms).
    saved_fingerprint: u64,
    saved_at_ms: u64,
    /// False when the person has taken this device off the mesh.
    online: bool,
    /// Seals private messages on disk (see `chatvault`).
    chat_key: [u8; 32],
    /// Your marketplace deals (sealed on disk, see `deals`).
    deals: Vec<DealRec>,
    /// Things to tell the screens about from this tick (deal news).
    news: Vec<Value>,
    /// An app picked to sell, after Shield's check (bytes, what it is).
    pending_apk: Option<(Vec<u8>, treeline_shield::apk::ApkInfo)>,
    /// Keys to your app listings (listing id, key).
    app_keys: Vec<([u8; 32], [u8; 32])>,
    /// The chat state and history last saved (generation, history fingerprint).
    chat_saved: (u64, u64),
    /// A Space recording being made into a video (host only).
    pub recording: Option<crate::recordings::RecordingJob>,
    /// The device's time-zone offset (seconds east of UTC), set by the app,
    /// for dating recordings in local time.
    pub utc_offset_s: i64,
}

/// How often what's carried is saved to disk, at most (only when it changed).
pub const SAVE_EVERY_MS: u64 = 10_000;
/// Open offers kept from any one person at a time.
const MAX_OPEN_OFFERS_FROM_ONE: usize = 3;
/// How long a seller keeps serving a sold app, and re-sends its key.
const APP_RESEND_SECS: u64 = 30 * 86_400;

/// Comments shown for a live Space (newest kept).
pub const MAX_SPACE_COMMENTS: usize = 200;

impl Session {
    /// Opens (or creates) the identity and profile saved in `dir`, restores
    /// pairings and hidden people, and starts WLAN discovery.
    pub fn open(dir: PathBuf) -> Session {
        let identity = store::load_or_create_identity(&dir, now());
        let chat_key = crate::chatvault::vault_key(&dir);
        Self::open_with(dir, identity, chat_key)
    }

    /// Opens with the keys the app lock unsealed (they're not on disk while
    /// the lock is on).
    pub fn open_unlocked(dir: PathBuf, keys: &crate::applock::Secrets) -> Result<Session, String> {
        let identity = store::identity_from_json(&keys.identity_json).ok_or("Your identity couldn't be read.")?;
        Ok(Self::open_with(dir, identity, keys.chat_key))
    }

    fn open_with(dir: PathBuf, identity: treeline_core::identity::Identity, chat_key: [u8; 32]) -> Session {
        let profile = store::load_profile(&dir);
        let mut svc = Service::new(identity, NodeConfig::default());
        // Private messages: the chat state and history from last time (sealed
        // under this device's vault key), so conversations carry on.
        let (threads, groups) = crate::chatvault::load(&dir, &chat_key, &mut svc).unwrap_or_default();
        let deals = crate::deals::load(&dir, &chat_key);
        let app_keys = crate::deals::load_app_keys(&dir, &chat_key);
        // Apps bought but not here yet: keep asking for them.
        for d in &deals {
            if d.app_key.is_some() && d.app_state == Some(AppState::Waiting)
                && let Some(a) = &d.app
            {
                svc.want(&a.locked);
            }
        }
        // People verified in person. Their chat keys update automatically
        // when their devices come into range.
        for code in &profile.paired {
            if let Ok(p) = decode_pair(code) {
                let _ = svc.verify_in_person(&p.identity, now());
                let _ = svc.add_contact(&p.chat);
            }
        }
        if let Some(card) = &profile.card {
            svc.restore_profile(card.clone());
            if let (Some(m), Some(Ok(bytes))) = (&card.photo, profile.badge_photo.as_deref().map(hex::decode)) {
                svc.restore_badge_photo(m, bytes, now());
            }
        }
        for h in &profile.hidden {
            if let Ok(k) = parse_id(h) {
                svc.node_mut().flag(k);
            }
        }
        // Everything this device was carrying before it closed or restarted
        // (posts, profiles, vouches, sealed mail, media): checked again and
        // passed along until it expires.
        crate::carry::load(&dir, &mut svc, now());
        let (mut lan, mut lan_error) = (None, None);
        match LanTransport::start(LanConfig::default()) {
            Ok(t) => {
                let h = t.handle();
                for r in &profile.relays {
                    if let Ok(a) = r.parse() {
                        h.connect(a);
                    }
                }
                svc.set_lan(h.clone());
                lan = Some(h);
                svc.add_transport(Box::new(t));
            }
            Err(e) => lan_error = Some(e.to_string()),
        }
        // Bluetooth LE and Wi-Fi Direct: the radio code for this platform
        // plugs into these handles. Until it does, they're simply off.
        // Linux computers connect out to phones (see treeline_net::bluetooth).
        #[cfg(target_os = "linux")]
        let (bt_t, bt) = BluetoothTransport::new_preferring_central();
        #[cfg(not(target_os = "linux"))]
        let (bt_t, bt) = BluetoothTransport::new();
        svc.add_transport(Box::new(bt_t));
        let wfd = match wifi_direct::start() {
            Ok((t, coord, h)) => {
                svc.add_transport(Box::new(t));
                svc.enable_wifi_direct(coord);
                Some(h)
            }
            Err(_) => None,
        };
        // Sealed chat files no message points to any more.
        let referenced: std::collections::HashSet<[u8; 32]> =
            threads.values().flatten().chain(groups.values().flat_map(|g| g.items.iter())).flat_map(|i| i.media.iter().map(|m| m.hash)).collect();
        crate::chatmedia::tidy(&dir, &referenced);
        let mut s = Session {
            arrived_via: HashMap::new(),
            svc,
            dir,
            profile,
            lan,
            threads,
            groups,
            attachments: HashMap::new(),
            private_attachments: HashMap::new(),
            pending_figure: None,
            reactions: VecDeque::new(),
            comments: VecDeque::new(),
            lan_error,
            bt,
            wfd,
            radio_notes: HashMap::new(),
            profile_resend_at: None,
            saved_fingerprint: 0,
            saved_at_ms: 0,
            online: true,
            deals,
            news: Vec::new(),
            pending_apk: None,
            app_keys,
            chat_key,
            chat_saved: (u64::MAX, 0),
            recording: None,
            utc_offset_s: 0,
        };
        s.resume_app_sales();
        s
    }

    /// Apps sold recently stay on the seller's device, and their keys go to
    /// the buyer again (in case the first message was lost on the way; the
    /// buyer's device ignores a key it already has). Bought apps whose
    /// details arrived late get them now.
    fn resume_app_sales(&mut self) {
        let t = now();
        let mut resend = Vec::new();
        for i in 0..self.deals.len() {
            let d = &self.deals[i];
            if d.buying {
                if d.app_key.is_some() && d.app.is_none() {
                    self.fill_app_details(i);
                }
                continue;
            }
            let Some(app) = &d.app else { continue };
            if d.status != DealStatus::Agreed || d.at + APP_RESEND_SECS < t {
                continue;
            }
            self.svc.pin_media(app.locked.hash, true);
            if let Some((_, key)) = self.app_keys.iter().find(|(l, _)| *l == d.offer.listing) {
                resend.push((d.other, d.id(), *key));
            }
        }
        for (buyer, offer, key) in resend {
            let _ = self.svc.send_deal(&buyer, &DealMsg::Deliver { offer, key }, t);
        }
    }

    /// For a bought app whose details hadn't reached this device when the
    /// offer was made: the seller's signed details as they are now.
    fn fill_app_details(&mut self, i: usize) {
        if self.deals[i].app.is_none() {
            let lid = self.deals[i].offer.listing;
            self.deals[i].app = self.svc.node().market.app(&lid).cloned();
            if let Some(a) = &self.deals[i].app {
                self.svc.want(&a.locked);
            }
        }
        self.save_deals();
    }

    fn save(&self) {
        store::save_profile(&self.dir, &self.profile);
    }

    pub fn me_id(&self) -> KeyId {
        self.svc.node().id()
    }

    pub fn name_of(&self, id: &[u8; 32]) -> String {
        crate::name_of(&self.profile, &self.me_id(), id)
    }

    pub fn post_name(&self, id: &[u8; 32], claimed: Option<&str>) -> String {
        let card = self.svc.profile(id).and_then(|c| c.name.as_deref());
        crate::post_name(&self.profile, &self.me_id(), id, claimed.or(card))
    }

    /// Someone's picture badge (hex hash), once it's on this device and
    /// passed Shield here.
    pub fn photo_of(&self, id: &[u8; 32]) -> Option<String> {
        let m = self.svc.profile(id)?.photo.as_ref()?;
        self.svc.has_media(&m.hash).then(|| hex::encode(m.hash))
    }

    /// Everyone's picture (person id → picture hash) that is on this device
    /// and passed Shield here, for showing in place of their initials.
    pub fn photos(&self) -> R {
        let mut out = serde_json::Map::new();
        for c in self.svc.node().profiles() {
            if let Some(m) = &c.photo
                && self.svc.has_media(&m.hash)
            {
                out.insert(hex::encode(c.author.sign_pk), json!(hex::encode(m.hash)));
            }
        }
        Ok(Value::Object(out))
    }

    /// The badges someone picked for their name (only ones this version draws).
    pub fn badges_of(&self, id: &[u8; 32]) -> Vec<String> {
        self.svc.profile(id).map(|c| c.known_badges().into_iter().map(str::to_owned).collect()).unwrap_or_default()
    }

    /// Runs the engine one step. Returns what happened, for the screens.
    /// Saves what this device carries to disk now (also done every few
    /// seconds while it changes). Call when the app goes to the background
    /// or is about to close.
    pub fn save_carried(&mut self) {
        if crate::carry::save(&self.dir, &self.svc).is_ok() {
            self.saved_fingerprint = self.svc.carried_fingerprint();
        }
        self.save_chat_if_changed();
    }

    fn history_fingerprint(&self) -> u64 {
        let mut h: u64 = 1469598103934665603;
        let mut mix = |x: u64| {
            h ^= x;
            h = h.wrapping_mul(1099511628211);
        };
        let all = self.threads.values().chain(self.groups.values().map(|g| &g.items));
        for items in all {
            mix(items.len() as u64);
            for i in items.iter().rev().take(8) {
                mix(i.sent_at ^ i.delivered_at.unwrap_or(0).rotate_left(17) ^ i.received_at.unwrap_or(0).rotate_left(33));
            }
        }
        mix(self.groups.len() as u64);
        h
    }

    /// Saves private messages (state and history) as soon as they change:
    /// a conversation's ratchet must never go back to an older state.
    pub fn save_chat_if_changed(&mut self) {
        let now = (self.svc.chat_generation(), self.history_fingerprint());
        if now != self.chat_saved
            && crate::chatvault::save(&self.dir, &self.chat_key, &self.svc, &self.threads, &self.groups).is_ok()
        {
            self.chat_saved = now;
        }
    }

    /// Off the mesh (false) or back on it (true). Off: no Wi-Fi beacons, no
    /// links, Bluetooth links dropped (the phone's radio code stops its side).
    /// What's carried is saved first and stays; it goes out again on return.
    pub fn set_online(&mut self, online: bool) {
        if !online {
            self.save_carried();
        }
        self.online = online;
        if let Some(l) = &self.lan {
            l.set_paused(!online);
        }
        if !online {
            self.bt.set_available(false);
        }
    }

    pub fn is_online(&self) -> bool {
        self.online
    }

    pub fn tick(&mut self, now_ms: u64) -> Vec<Value> {
        if now_ms.saturating_sub(self.saved_at_ms) >= SAVE_EVERY_MS {
            self.saved_at_ms = now_ms;
            if self.svc.carried_fingerprint() != self.saved_fingerprint {
                self.save_carried();
            }
        }
        if self.profile_resend_at.is_some_and(|t| now_ms / 1_000 >= t) {
            self.profile_resend_at = None;
            self.svc.share_my_profile();
        }
        let acts = self.svc.tick_ms(now_ms);
        self.save_chat_if_changed();
        if let Some(tape) = self.svc.take_space_recording() {
            self.make_recording(tape, now_ms);
        }
        for a in &acts {
            self.record(a);
        }
        let mut out: Vec<Value> = acts.iter().map(|a| self.describe(a)).collect();
        out.append(&mut self.news);
        out
    }

    fn record(&mut self, a: &Activity) {
        match a {
            Activity::MediaReceived { hash, .. } => {
                let idx: Vec<usize> = self.deals.iter().enumerate().filter(|(_, d)| d.app.as_ref().is_some_and(|a| a.locked.hash == *hash) && d.app_key.is_some() && d.app_state == Some(AppState::Waiting)).map(|(i, _)| i).collect();
                for i in idx {
                    self.unlock_app(i);
                }
            }
            Activity::ListingReceived { id } => {
                // A bought app's details, arriving after its key did.
                let idx: Vec<usize> = self.deals.iter().enumerate().filter(|(_, d)| d.buying && d.offer.listing == *id && d.app.is_none() && d.app_key.is_some()).map(|(i, _)| i).collect();
                for i in idx {
                    self.fill_app_details(i);
                }
            }
            Activity::Chat(ChatEvent::Market { from, bytes, received_at }) => {
                if let Ok(m) = DealMsg::decode(bytes) {
                    self.deal_message(*from, m, *received_at);
                }
            }
            Activity::PostReceived { id, via, .. } => {
                if self.arrived_via.len() > 50_000 {
                    self.arrived_via.clear();
                }
                self.arrived_via.entry(*id).or_insert(*via);
            }
            Activity::Chat(ChatEvent::Message { from, id, sent_at, received_at, text, media }) => {
                let item = ChatItem {
                    mine: false,
                    from: self.name_of(from),
                    text: text.clone(),
                    sent_at: *sent_at,
                    received_at: Some(*received_at),
                    delivered_at: None,
                    id: hex::encode(id),
                    machine: false,
                    reactions: Default::default(),
                    media: media.clone(),
                };
                self.threads.entry(*from).or_default().push(item);
            }
            Activity::Chat(ChatEvent::Delivered { to, id, delivered_at }) => {
                let hid = hex::encode(id);
                if let Some(t) = self.threads.get_mut(to)
                    && let Some(m) = t.iter_mut().find(|m| m.id == hid)
                {
                    m.delivered_at = Some(*delivered_at);
                }
            }
            Activity::Chat(ChatEvent::GroupJoined { group, name, admin, .. }) => {
                let line = format!("{} added you", self.post_name(admin, None));
                let g = self.groups.entry(*group).or_insert(GroupMeta { name: name.clone(), items: vec![] });
                g.name = name.clone();
                g.items.push(system_item(line));
            }
            Activity::Chat(ChatEvent::GroupUpdated { group, by, changes }) => {
                let lines: Vec<String> = changes.iter().map(|c| self.change_line(by, c)).collect();
                let new_name = self.svc.chat().group_state(group).map(|s| s.name.clone());
                if let Some(g) = self.groups.get_mut(group) {
                    if let Some(n) = new_name {
                        g.name = n;
                    }
                    g.items.extend(lines.into_iter().map(system_item));
                }
            }
            Activity::Chat(ChatEvent::GroupMessage { group, from, from_machine, id, sent_at, received_at, text, media }) => {
                let from_name = self.post_name(from, None);
                if let Some(g) = self.groups.get_mut(group) {
                    g.items.push(ChatItem {
                        mine: false,
                        from: from_name,
                        text: text.clone(),
                        sent_at: *sent_at,
                        received_at: Some(*received_at),
                        delivered_at: None,
                        id: hex::encode(id),
                        machine: *from_machine,
                        reactions: Default::default(),
                        media: media.clone(),
                    });
                }
            }
            Activity::Chat(ChatEvent::Reaction { from, group, id, emoji, .. }) => {
                let (who, mid) = (hex::encode(from), hex::encode(id));
                let items = match group {
                    Some(g) => self.groups.get_mut(g).map(|m| &mut m.items),
                    None => self.threads.get_mut(from),
                };
                if let Some(item) = items.and_then(|v| v.iter_mut().rev().find(|i| i.id == mid)) {
                    if *emoji == 0 {
                        item.reactions.remove(&who);
                    } else {
                        item.reactions.insert(who, *emoji);
                    }
                }
            }
            Activity::Chat(ChatEvent::RemovedFromGroup { .. }) => {
                // The conversation stays (read-only) until you delete it.
            }
            Activity::PrivateMedia { media, bytes, .. } => {
                let _ = crate::chatmedia::put(&self.dir, &self.chat_key, &media.hash, bytes);
            }
            Activity::SpaceReaction { who, emoji, .. } => {
                self.reactions.push_back(json!({ "who": self.name_of(who), "emoji": emoji, "at": now_ms() }));
                while self.reactions.len() > 30 {
                    self.reactions.pop_front();
                }
            }
            Activity::SpaceComment { who, text, at, .. } => self.add_comment(who, text, *at),
            Activity::SpaceEnded { .. } => self.comments.clear(),
            _ => {}
        }
    }

    fn describe(&self, a: &Activity) -> Value {
        match a {
            Activity::NeighborUp { routes } => json!({ "type": "neighbor_up", "via": routes.iter().map(|r| r.label()).collect::<Vec<_>>() }),
            Activity::NeighborDown => json!({ "type": "neighbor_down" }),
            Activity::PostReceived { .. } => json!({ "type": "post" }),
            Activity::MediaReceived { .. } => json!({ "type": "media" }),
            Activity::MediaBlocked { reason, .. } => json!({ "type": "media_blocked", "message": reason.message() }),
            Activity::Chat(ChatEvent::Message { from, .. }) => json!({ "type": "dm", "from": hex::encode(from), "name": self.name_of(from) }),
            Activity::Chat(ChatEvent::Delivered { .. }) => json!({ "type": "delivered" }),
            Activity::PrivateMedia { from, group, .. } => json!({ "type": "private_media", "from": hex::encode(from), "group": group.map(hex::encode) }),
            Activity::Chat(ChatEvent::GroupMessage { group, .. }) => json!({ "type": "group_message", "group": hex::encode(group) }),
            Activity::Chat(ChatEvent::GroupUpdated { group, .. }) => json!({ "type": "group_changed", "group": hex::encode(group) }),
            Activity::Chat(ChatEvent::RemovedFromGroup { group }) => json!({ "type": "group_changed", "group": hex::encode(group) }),
            Activity::Chat(ChatEvent::GroupJoined { group, .. }) => json!({ "type": "group_changed", "group": hex::encode(group) }),
            Activity::Chat(ChatEvent::GroupInvite { group, name, from, .. }) => {
                json!({ "type": "group_invite", "group": hex::encode(group), "name": name, "from": self.name_of(from) })
            }
            Activity::Chat(e) => json!({ "type": "chat", "detail": format!("{e:?}") }),
            Activity::SpaceFound { title, .. } => json!({ "type": "space_found", "title": title }),
            Activity::SpaceJoined { depth, .. } => json!({ "type": "space_joined", "depth": depth }),
            Activity::SpaceChanged { change, .. } => json!({
                "type": "space_changed",
                "became_speaker": change.became_speaker,
                "left_stage": change.left_stage,
                "recording_started": change.recording_started,
                "ended": change.ended,
                "got_floor": change.got_floor,
                "lost_floor": change.lost_floor,
            }),
            Activity::HandRaised { who, vouched, .. } => json!({ "type": "hand", "name": self.name_of(who), "vouched": vouched }),
            Activity::SpaceReaction { emoji, .. } => json!({ "type": "reaction", "emoji": emoji }),
            Activity::SpaceComment { .. } => json!({ "type": "space_comment" }),
            Activity::SpaceEnded { .. } => json!({ "type": "space_ended" }),
            Activity::ListingReceived { .. } => json!({ "type": "listing" }),
            Activity::Alert { key, new } => match self.svc.node().alerts.get(key) {
                Some(h) => {
                    let v = self.alert_json(h);
                    json!({ "type": "alert", "new": new, "alert": v })
                }
                None => json!({ "type": "alert", "new": new }),
            },
        }
    }

    // ---------- You ----------

    pub fn me(&self) -> R {
        let me = self.svc.node().identity().public().clone();
        let code = crate::encode_pair(&me, self.svc.chat().keys())?;
        let (w, cells) = crate::qr_cells(&code);
        Ok(json!({
            "id": hex::encode(me.sign_pk),
            "short": short(&me.sign_pk),
            "name": self.profile.my_name,
            "fingerprint": me.short_fingerprint(),
            "words": me.check_words(),
            "pair_code": code,
            "pair_qr": crate::qr_svg(&code),
            "qr_width": w,
            "qr_cells": cells.iter().map(|d| if *d { '1' } else { '0' }).collect::<String>(),
            "data_dir": self.dir.display().to_string(),
            "theme": if self.profile.theme.is_empty() { "autumn" } else { self.profile.theme.as_str() },
            "badges": self.profile.card.as_ref().map(|c| c.known_badges().into_iter().map(str::to_owned).collect::<Vec<_>>()).unwrap_or_default(),
            "figure": self.figure_of(&me.sign_pk),
            "figure_chosen": self.profile.card.as_ref().and_then(|c| c.figure()).is_some(),
            "figures": treeline_core::profile::FIGURES,
            "photo": self.photo_of(&me.sign_pk),
            "bio": self.profile.card.as_ref().map(|c| c.bio.as_str()).unwrap_or(""),
            "place": self.profile.card.as_ref().map(|c| c.place.as_str()).unwrap_or(""),
            "all_badges": treeline_core::profile::BADGES,
        }))
    }

    /// Which illustrated person stands for someone around the fire in Voices
    /// (1-12): the one they picked, or one chosen from their id.
    pub fn figure_of(&self, id: &[u8; 32]) -> u8 {
        self.svc
            .profile(id)
            .and_then(|c| c.figure())
            .unwrap_or_else(|| (u16::from_be_bytes([id[0], id[1]]) % treeline_core::profile::FIGURES as u16) as u8 + 1)
    }

    /// Picks the illustrated person who stands for you in Voices (1-12).
    /// It goes out with your profile card, so everyone sees your choice.
    pub fn set_figure(&mut self, n: u8) -> R {
        if !(1..=treeline_core::profile::FIGURES).contains(&n) {
            return Err("Pick one of the people shown.".into());
        }
        let (badges, bio, place, photo) = match &self.profile.card {
            Some(c) => (c.known_badges().into_iter().map(str::to_owned).collect(), c.bio.clone(), c.place.clone(), c.photo.as_ref().map(|m| hex::encode(m.hash))),
            None => (Vec::new(), String::new(), String::new(), None),
        };
        let name = self.profile.my_name.clone();
        self.pending_figure = Some(n);
        let r = self.set_profile(&name, badges, &bio, &place, photo.as_deref());
        self.pending_figure = None;
        r?;
        Ok(json!({ "figure": n }))
    }

    /// The colour theme, saved for next time: "autumn", "winter" or "northern".
    pub fn set_theme(&mut self, theme: &str) -> R {
        if !["autumn", "winter", "northern"].contains(&theme) {
            return Err("Unknown theme.".into());
        }
        self.profile.theme = theme.to_string();
        self.save();
        Ok(json!({ "theme": theme }))
    }

    pub fn set_name(&mut self, name: &str) -> R {
        // Same rules as a post's display name: plain characters, at most 32.
        self.profile.my_name = crate::clean_name(name);
        self.save();
        // Keep the card's name in step, if you have a card.
        if let Some(c) = self.profile.card.clone() {
            let photo = c.photo.map(|m| hex::encode(m.hash));
            let _ = self.set_profile(&self.profile.my_name.clone(), c.badges, &c.bio, &c.place, photo.as_deref());
        }
        Ok(Value::Null)
    }

    /// Your name, up to three badges, a bio and where you're from: signed
    /// into a profile card and sent to everyone in range (and on from there).
    /// `photo`: the hash of your picture badge (from `set_badge_photo`, or
    /// the one you have now), or None for no picture.
    pub fn set_profile(&mut self, name: &str, badges: Vec<String>, bio: &str, place: &str, photo: Option<&str>) -> R {
        let photo = match photo.filter(|h| !h.is_empty()) {
            None => None,
            Some(h) => {
                let current = self.profile.card.as_ref().and_then(|c| c.photo.clone()).filter(|m| hex::encode(m.hash) == h);
                let m = current.or_else(|| self.attachments.get(h).cloned()).ok_or("Pick the picture again: it's no longer here.")?;
                Some(m)
            }
        };
        let photo_bytes = match &photo {
            Some(m) => Some(self.svc.media_original(&m.hash).ok_or("Pick the picture again: it's no longer here.")?.to_vec()),
            None => None,
        };
        let name = crate::clean_name(name);
        let mut badges: Vec<String> = badges.into_iter().filter(|b| treeline_core::profile::BADGES.contains(&b.as_str())).collect();
        // Keep the figure you picked for Voices (it rides along as a badge).
        if let Some(f) = self.pending_figure.or_else(|| self.profile.card.as_ref().and_then(|c| c.figure())) {
            badges.push(treeline_core::profile::figure_badge(f));
        }
        let bio = bio.replace("\r\n", "\n").replace('\r', "\n");
        let now = now();
        self.svc.set_profile(&name, &badges, &bio, place, photo.clone(), now).map_err(post_err)?;
        if let Some(old) = self.profile.card.as_ref().and_then(|c| c.photo.as_ref()) {
            self.svc.pin_media(old.hash, false);
        }
        if let Some(m) = &photo {
            self.svc.pin_media(m.hash, true);
        }
        self.profile.badge_photo = photo_bytes.map(hex::encode);
        self.profile.my_name = name;
        self.profile.card = self.svc.profile(&self.me_id()).cloned();
        self.save();
        // Neighbours take one change a minute from each person; send it
        // again once that's passed so a quick second edit still lands.
        self.profile_resend_at = Some(now + treeline_core::node::PROFILE_MIN_GAP_SECS + 2);
        self.me()
    }

    /// Checks a picture with Shield and makes it into a picture badge
    /// (square, small). Save the profile with its hash to use it.
    pub fn set_badge_photo(&mut self, name: &str, bytes: &[u8]) -> R {
        if bytes.len() > MAX_ATTACH_BYTES {
            return Err("That picture is too big (over 25 MB).".into());
        }
        let m = self.svc.attach_badge_photo(name, bytes, now()).map_err(|r| r.message())?;
        let h = hex::encode(m.hash);
        self.attachments.insert(h.clone(), m);
        Ok(json!({ "hash": h }))
    }

    /// Someone's profile: their card (if it has reached this device), how
    /// you know them, and their posts that are here.
    pub fn profile_view(&self, id: &str) -> R {
        let who = parse_id(id)?;
        let me = self.me_id();
        let card = self.svc.profile(&who);
        let trust = self.svc.node().trust.trust(&who);
        let posts: Vec<Value> = match self.feed(true, None)? {
            Value::Array(items) => items.into_iter().filter(|v| v["author"] == json!(id)).take(50).collect(),
            _ => vec![],
        };
        Ok(json!({
            "rep": self.reputation_json(&who),
            "id": id,
            "short": short(&who),
            "name": if who == me { self.profile.my_name.clone() } else { self.post_name(&who, None) },
            "mine": who == me,
            "met": self.profile.petnames.contains_key(id) || self.profile.paired.iter().any(|c| decode_pair(c).is_ok_and(|p| p.identity.sign_pk == who)),
            "trusted": trust.is_trusted(),
            "hidden": self.profile.hidden.iter().any(|h| h == id),
            "has_card": card.is_some(),
            "badges": self.badges_of(&who),
            "photo": self.photo_of(&who),
            "bio": card.map(|c| c.bio.as_str()).unwrap_or(""),
            "place": card.map(|c| c.place.as_str()).unwrap_or(""),
            "updated_at": card.map(|c| c.updated_at),
            "posts": posts,
        }))
    }

    pub fn status(&self) -> R {
        let t: Vec<Value> = self
            .svc
            .status()
            .into_iter()
            .map(|s| {
                // Wi-Fi Direct's links are plain TCP; it's "on" only if the radio can host or join.
                let on = s.available
                    && (s.kind != TransportKind::WifiDirect
                        || s.neighbors > 0
                        || self.wfd.as_ref().is_some_and(|w| w.usable()));
                json!({ "kind": s.kind.label(), "on": on, "links": s.neighbors })
            })
            .collect();
        Ok(json!({
            "transports": t,
            "neighbors": self.svc.neighbor_count(),
            "carrying": self.svc.carried_envelopes(),
            "relays": self.profile.relays,
            "lan_error": self.lan_error,
            "wifi_direct": self.wfd.as_ref().map(|w| w.status()).unwrap_or_default(),
            // No IP addresses on screen, ours or anyone's: only whether we're
            // on a network, how many we hear, and how each link is made.
            "online": self.online,
            "carried_posts": self.svc.node().store.len(),
            "wlan_on_network": self.lan.is_some() && !treeline_net::lan::local_v4().is_empty(),
            "connections": self.svc.neighbors().iter().map(|n| {
                json!({ "via": self.svc.routes(n).iter().map(|k| k.label()).collect::<Vec<_>>() })
            }).collect::<Vec<_>>(),
            "wlan_diag": self.lan.as_ref().map(|l| {
                let d = l.diagnostics();
                json!({
                    "beacons_sent": d.beacons_sent,
                    "beacons_heard": d.beacons_heard,
                    "send_error": d.send_error,
                    "listen_error": d.listen_error,
                    "dial_failures": d.dial_failures,
                    // The reason only, without the address.
                    "last_dial_error": d.last_dial_error.as_deref().map(|e| e.split_once(": ").map(|(_, r)| r).unwrap_or(e).to_string()),
                })
            }),
            "wlan_heard_count": self.lan.as_ref().map(|l| l.heard_recently().len()).unwrap_or(0),
            "radio_notes": self.radio_notes,
        }))
    }

    pub fn add_relay(&mut self, addr: &str) -> R {
        let sock: std::net::SocketAddr = addr.trim().parse().map_err(|_| "Use the form 192.168.1.20:47700".to_string())?;
        if let Some(l) = &self.lan {
            l.connect(sock);
        }
        let a = addr.trim().to_string();
        if !self.profile.relays.contains(&a) {
            self.profile.relays.push(a);
        }
        self.save();
        Ok(Value::Null)
    }

    // ---------- Home ----------

    pub fn find_media(&self, hash: &str) -> Option<MediaRef> {
        if let Some(m) = self.attachments.get(hash) {
            return Some(m.clone());
        }
        if let Ok(h) = crate::parse_id(hash)
            && let Some(m) = self.svc.node().profile_photo(&h)
        {
            return Some(m.clone());
        }
        // A listing's photos.
        for h in self.svc.node().market.all() {
            if let Some(m) = h.listing.body.photos.iter().find(|m| hex::encode(m.hash) == hash) {
                return Some(m.clone());
            }
        }
        fn walk(q: &FeedQuote, out: &mut Vec<MediaRef>) {
            out.extend(q.media.iter().cloned());
            if let Some(i) = &q.quoted {
                walk(i, out);
            }
        }
        let mut all = Vec::new();
        for f in self.svc.feed(true) {
            all.extend(f.media);
            if let Some(q) = &f.quoted {
                walk(q, &mut all);
            }
        }
        all.into_iter().find(|m| hex::encode(m.hash) == hash)
    }

    fn quote_json(&self, q: &FeedQuote) -> Value {
        json!({
            "id": hex::encode(q.id),
            "author": hex::encode(q.author),
            "author_name": self.post_name(&q.author, q.display_name.as_deref()),
            "badges": self.badges_of(&q.author),
            "badge_photo": self.photo_of(&q.author),
            "mine": q.author == self.me_id(),
            "kind": kind_str(q.kind),
            "title": q.title,
            "text": q.text,
            "sent_at": q.sent_at,
            "hidden": q.hidden,
            "media": q.media.iter().map(media_json).collect::<Vec<_>>(),
            "media_ready": q.media.iter().map(|m| self.svc.has_media(&m.hash)).collect::<Vec<_>>(),
            "quoted": q.quoted.as_ref().map(|i| self.quote_json(i)),
        })
    }

    /// The timeline, newest first. `kind`: None, "article" or "voice".
    pub fn feed(&self, include_unvouched: bool, kind: Option<&str>) -> R {
        let me = self.me_id();
        let mut comment_counts: HashMap<treeline_core::post::PostId, u32> = HashMap::new();
        for c in self.svc.all_items(include_unvouched) {
            if let Some(p) = c.reply_to
                && !self.profile.hidden.contains(&hex::encode(c.author))
            {
                *comment_counts.entry(p).or_default() += 1;
            }
        }
        let items: Vec<Value> = self
            .svc
            .feed(include_unvouched)
            .into_iter()
            .filter(|f| {
                // A repost is filed under what it passes on.
                let k = if f.kind == PostKind::Repost { f.quoted.as_ref().map(|q| q.kind).unwrap_or(f.kind) } else { f.kind };
                match kind {
                    Some("article") => k == PostKind::Article,
                    Some("voice") => k == PostKind::Voice,
                    _ => true,
                }
            })
            .map(|f| {
                // Reactions and comments on a repost go to what it passes on.
                let target = if f.kind == PostKind::Repost { f.quoted.as_ref().map(|q| q.id).unwrap_or(f.id) } else { f.id };
                json!({
                    "id": hex::encode(f.id),
                    "target": hex::encode(target),
                    "reactions": self.svc.reaction_counts(&target),
                    "my_reaction": self.svc.my_reaction(&target),
                    "comments": comment_counts.get(&target).copied().unwrap_or(0),
                    "author": hex::encode(f.author),
                    "author_name": self.post_name(&f.author, f.display_name.as_deref()),
                    "badges": self.badges_of(&f.author),
                    "badge_photo": self.photo_of(&f.author),
                    "mine": f.author == me,
                    "trusted": f.trusted,
                    "kind": kind_str(f.kind),
                    "quoted": f.quoted.as_ref().map(|q| self.quote_json(q)),
                    "reposts": f.reposts,
                    "quotes": f.quotes,
                    "reposted_by_me": f.reposted_by_me,
                    "title": f.title,
                    "text": f.text,
                    "sent_at": f.sent_at,
                    "received_at": f.received_at,
                    "hops": f.hops,
                    "via": self.arrived_via.get(&f.id).map(|v| v.label()),
                    "media": f.media.iter().map(media_json).collect::<Vec<_>>(),
                    "media_ready": f.media.iter().map(|m| self.svc.has_media(&m.hash)).collect::<Vec<_>>(),
                })
            })
            .collect();
        Ok(Value::Array(items))
    }

    // ---------- Reactions and comments on posts ----------

    /// 👍 (1), 👎 (2), 🖕 (3) on a post; the same again, or 0, takes it back.
    pub fn react_post(&mut self, id: &str, emoji: u8) -> R {
        let pid = parse_id(id)?;
        let emoji = if emoji == self.svc.my_reaction(&pid) { 0 } else { emoji };
        self.svc.react_post(&pid, emoji, now()).map_err(post_err)?;
        Ok(json!({ "reactions": self.svc.reaction_counts(&pid), "my_reaction": self.svc.my_reaction(&pid) }))
    }

    /// The comments under a post, oldest first (people you've hidden left out).
    pub fn post_comments(&self, id: &str) -> R {
        let pid = parse_id(id)?;
        let me = self.me_id();
        let v: Vec<Value> = self
            .svc
            .comments_on(&pid, true)
            .into_iter()
            .filter(|c| !self.profile.hidden.contains(&hex::encode(c.author)))
            .map(|c| {
                json!({
                    "id": hex::encode(c.id),
                    "author": hex::encode(c.author),
                    "author_name": self.post_name(&c.author, c.display_name.as_deref()),
                    "badges": self.badges_of(&c.author),
                    "mine": c.author == me,
                    "trusted": c.trusted,
                    "text": c.text,
                    "sent_at": c.sent_at,
                    "reactions": self.svc.reaction_counts(&c.id),
                    "my_reaction": self.svc.my_reaction(&c.id),
                })
            })
            .collect();
        Ok(Value::Array(v))
    }

    /// Writes a comment under a post (text only, up to 600 characters; it
    /// melts with the post). Comments have their own allowance: 20, then a
    /// 3-minute wait.
    pub fn comment_post(&mut self, id: &str, text: &str) -> R {
        let pid = parse_id(id)?;
        let text = text.trim();
        if text.is_empty() {
            return Ok(Value::Null);
        }
        let body = PostBody::story(text.to_string()).with_display_name(&self.profile.my_name);
        let cid = self.svc.comment_post(&pid, body, now(), POST_LIFETIME).map_err(post_err)?;
        Ok(json!(hex::encode(cid)))
    }

    /// A photo, voice note, video or file from a private message (or one
    /// waiting to be sent), opened from its sealed copy and re-checked.
    fn private_media_bytes(&self, hash: &str) -> Option<Result<(MediaRef, Vec<u8>), String>> {
        if let Some((m, b)) = self.private_attachments.get(hash) {
            return Some(self.svc.private_for_display(m, b).map(|b| (m.clone(), b)).ok_or_else(|| "Shield refused it.".to_string()));
        }
        let m = self
            .threads
            .values()
            .flatten()
            .chain(self.groups.values().flat_map(|g| g.items.iter()))
            .flat_map(|i| i.media.iter())
            .find(|m| hex::encode(m.hash) == hash)?
            .clone();
        Some(match crate::chatmedia::get(&self.dir, &self.chat_key, &m.hash) {
            None => Err("Still on its way: it arrives with the message, piece by piece.".into()),
            Some(b) => self.svc.private_for_display(&m, &b).map(|b| (m, b)).ok_or_else(|| "Shield refused it.".into()),
        })
    }

    /// Checks a file for a DM or group chat with Shield on this device and
    /// keeps it ready to send. It never goes into the public media store.
    pub fn attach_private(&mut self, name: &str, bytes: &[u8]) -> R {
        let max = treeline_chat::client::MAX_PRIVATE_MEDIA_BYTES;
        let too_big = |n: usize| {
            format!(
                "This is {:.1} MB after Shield. Private messages carry up to {} MB of files at a time (it travels sealed, piece by piece). Post longer videos on the timeline instead.",
                n as f64 / 1_048_576.0,
                max / 1_048_576
            )
        };
        if bytes.len() > MAX_ATTACH_BYTES {
            return Err(too_big(bytes.len()));
        }
        let (m, clean) = self.svc.attach_private(name, bytes).map_err(|r| r.message())?;
        if clean.len() > max {
            return Err(too_big(clean.len()));
        }
        let v = media_json(&m);
        self.private_attachments.insert(hex::encode(m.hash), (m, clean));
        Ok(v)
    }

    /// Files picked for a private message, all together.
    fn take_private(&mut self, media: &[String]) -> Result<Vec<(MediaRef, Vec<u8>)>, String> {
        let files: Vec<(MediaRef, Vec<u8>)> = media.iter().filter_map(|h| self.private_attachments.get(h).cloned()).collect();
        if files.len() != media.len() {
            return Err("Attach that again: it's no longer here.".into());
        }
        let total: usize = files.iter().map(|f| f.1.len()).sum();
        if total > treeline_chat::client::MAX_PRIVATE_MEDIA_BYTES {
            return Err(format!("That's {:.1} MB of files together. One message carries up to 3 MB.", total as f64 / 1_048_576.0));
        }
        if files.len() > treeline_core::post::MAX_MEDIA {
            return Err("Up to 4 files per message.".into());
        }
        Ok(files)
    }

    /// Checks a file with Shield on this device and keeps it ready to post.
    pub fn attach(&mut self, name: &str, bytes: &[u8]) -> R {
        if bytes.len() > MAX_ATTACH_BYTES {
            return Err(format!("This file is {:.1} MB. Treeline carries files up to 25 MB.", bytes.len() as f64 / 1_048_576.0));
        }
        match self.svc.attach(name, bytes, now()) {
            Ok(m) => {
                let v = media_json(&m);
                self.attachments.insert(hex::encode(m.hash), m);
                Ok(v)
            }
            Err(reason) => Err(reason.message()),
        }
    }

    pub fn publish(&mut self, kind: &str, text: String, title: Option<String>, attachments: &[String], quote: Option<&str>) -> R {
        let media: Vec<MediaRef> = attachments.iter().filter_map(|h| self.attachments.get(h).cloned()).collect();
        let mut body = match kind {
            "article" => PostBody::article(title.unwrap_or_default(), text),
            "voice" => {
                let clip = media.iter().find(|m| m.kind == MediaKind::Audio).cloned().ok_or("Record a voice note first.")?;
                PostBody::voice(text, clip)
            }
            _ => PostBody::story(text),
        };
        for m in media {
            if !body.media.iter().any(|x| x.hash == m.hash) {
                body = body.with_media(m);
            }
        }
        body = body.with_display_name(&self.profile.my_name);
        let id = match quote {
            Some(q) if kind == "story" => self.svc.quote(&parse_id(q)?, body, now(), POST_LIFETIME),
            Some(_) => return Err("Only stories can quote a post.".into()),
            None => self.svc.publish(body, now(), POST_LIFETIME),
        }
        .map_err(post_err)?;
        Ok(json!(hex::encode(id)))
    }

    // ---------- The marketplace ----------

    fn listing_json(&self, h: &Held, trusted: bool, now: u64) -> Value {
        let l = &h.listing;
        let seller = l.seller();
        let status = match h.status() {
            ListingStatus::Listed => "listed",
            ListingStatus::Sold => "sold",
            ListingStatus::Removed => "removed",
        };
        json!({
            "id": hex::encode(l.id()),
            "title": l.body.title,
            "text": l.body.text,
            "price": l.body.price,
            "wallet": l.body.wallet.as_ref().map(|w| json!({ "coin": w.coin, "address": w.address })),
            "photos": l.body.photos.iter().map(media_json).collect::<Vec<_>>(),
            "photos_ready": l.body.photos.iter().map(|m| self.svc.has_media(&m.hash)).collect::<Vec<_>>(),
            "seller": hex::encode(seller),
            "seller_name": self.post_name(&seller, l.body.display_name.as_deref()),
            "badges": self.badges_of(&seller),
            "badge_photo": self.photo_of(&seller),
            "mine": seller == self.me_id(),
            "trusted": trusted,
            "status": status,
            "expired": h.expires_at() <= now,
            "listed_at": l.created_at,
            "changed_at": h.update.as_ref().map(|u| u.at),
            "expires_at": h.expires_at(),
            "hops": h.hops,
            "can_message": seller != self.me_id() && self.svc.can_message(&seller),
            "seller_rep": self.reputation_json(&seller),
            "app": self.svc.node().market.app(&l.id()).map(|a| self.app_json(a)),
            "job": self.svc.node().market.job(&l.id()).map(|j| json!({
                "category": j.category,
                "people": j.people,
                "pay": j.pay,
                "place": j.place,
                "when": j.when,
                "email": j.email,
            })),
            "flags": self.flags_json(&l.id()),
            "my_offer": self.deals.iter().filter(|d| d.buying && d.offer.listing == l.id()).max_by_key(|d| d.at).map(|d| json!({
                "id": hex::encode(d.id()),
                "status": match d.status { DealStatus::Pending => "pending", DealStatus::Agreed => "agreed", DealStatus::Declined { .. } => "declined", DealStatus::Withdrawn => "withdrawn" },
                "terms": d.terms,
            })),
            "offers_waiting": self.deals.iter().filter(|d| !d.buying && d.offer.listing == l.id() && d.status == DealStatus::Pending).count(),
        })
    }

    /// What's for sale nearby, newest first (sold ones included, marked).
    /// Job posts are in [`Session::jobs`]; a listing with no photo that
    /// isn't a job (its details haven't arrived) isn't shown.
    pub fn market(&self, include_unvouched: bool) -> R {
        let t = now();
        let market = &self.svc.node().market;
        let items: Vec<Value> = self
            .svc
            .node()
            .listings(include_unvouched, t)
            .into_iter()
            .filter(|(h, _)| !self.profile.hidden.contains(&hex::encode(h.listing.seller())))
            .filter(|(h, _)| market.job(&h.listing.id()).is_none() && !h.listing.body.photos.is_empty())
            .map(|(h, trust)| self.listing_json(h, trust.is_trusted(), t))
            .collect();
        Ok(Value::Array(items))
    }

    /// Jobs posted nearby, newest first (filled ones included, marked).
    pub fn jobs(&self, include_unvouched: bool) -> R {
        let t = now();
        let market = &self.svc.node().market;
        let items: Vec<Value> = self
            .svc
            .node()
            .listings(include_unvouched, t)
            .into_iter()
            .filter(|(h, _)| !self.profile.hidden.contains(&hex::encode(h.listing.seller())))
            .filter(|(h, _)| market.job(&h.listing.id()).is_some())
            .map(|(h, trust)| self.listing_json(h, trust.is_trusted(), t))
            .collect();
        Ok(Value::Array(items))
    }

    /// The scam flags on a job or listing: how many people, how many you
    /// trust, the reasons with counts, notes, and your own flag.
    fn flags_json(&self, id: &treeline_core::market::ListingId) -> Value {
        let s = self.svc.node().flag_summary(id);
        let reasons: Vec<Value> = treeline_core::flags::REASONS
            .iter()
            .zip(s.reasons)
            .filter(|(_, n)| *n > 0)
            .map(|(r, n)| json!({ "reason": r, "count": n }))
            .collect();
        json!({
            "people": s.people,
            "trusted": s.trusted,
            "reasons": reasons,
            "notes": s.notes.iter().map(|(n, at, t)| json!({ "note": n, "at": at, "trusted": t })).collect::<Vec<_>>(),
            "mine": s.mine.map(|(bits, note)| json!({ "reasons": bits, "note": note })),
        })
    }

    /// The reasons someone can give when flagging (in order: bit 0 first).
    pub fn flag_reasons(&self) -> R {
        Ok(json!(treeline_core::flags::REASONS))
    }

    /// Flags a job or listing as a possible scam. `reasons`: bit set of
    /// [`Session::flag_reasons`]; 0 takes your flag back.
    pub fn flag_listing(&mut self, id: &str, reasons: u32, note: &str) -> R {
        let lid = parse_id(id)?;
        let reasons = u16::try_from(reasons).map_err(|_| "Unknown reason.".to_string())?;
        if reasons != 0 && reasons & ((1 << treeline_core::flags::REASONS.len()) - 1) == 0 {
            return Err("Pick at least one reason.".into());
        }
        self.svc.flag_listing(&lid, reasons, note, now()).map_err(post_err)?;
        self.save_carried();
        Ok(self.flags_json(&lid))
    }

    /// Posts a job for 30 days. `pay` is required; `place`, `when`, `email`
    /// and `photos` are optional. People apply by email or a message:
    /// nothing else travels through Treeline.
    #[allow(clippy::too_many_arguments)]
    pub fn publish_job(&mut self, title: &str, text: &str, category: &str, people: u32, pay: &str, place: Option<&str>, when: Option<&str>, email: Option<&str>, photos: &[String]) -> R {
        let media: Vec<MediaRef> = photos.iter().filter_map(|h| self.attachments.get(h).cloned()).collect();
        if media.len() != photos.len() {
            return Err("A photo is missing: add it again.".into());
        }
        if media.iter().any(|m| m.kind != MediaKind::Image) {
            return Err("Job posts take pictures only.".into());
        }
        let opt = |v: Option<&str>| v.map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
        let job = treeline_core::jobs::JobDetails {
            listing: [0; 32],
            category: category.trim().to_string(),
            people: u16::try_from(people).unwrap_or(u16::MAX),
            pay: pay.trim().to_string(),
            place: opt(place),
            when: opt(when),
            email: opt(email).map(|e| e.to_ascii_lowercase()),
        };
        job.validate().map_err(post_err)?;
        let name = self.profile.my_name.trim();
        let body = ListingBody {
            title: title.trim().to_string(),
            text: text.trim().to_string(),
            // What older devices would show as a price; the pay is in the job.
            price: "Job".into(),
            photos: media,
            wallet: None,
            display_name: (!name.is_empty()).then(|| name.to_string()),
            seller_keys: None,
        };
        let id = self.svc.publish_job_listing(body, job, now()).map_err(post_err)?;
        for h in photos {
            self.attachments.remove(h);
        }
        self.save_carried();
        Ok(json!(hex::encode(id)))
    }

    /// Your own listings, including ones that ran out (to renew).
    pub fn my_listings(&self) -> R {
        let t = now();
        Ok(Value::Array(self.svc.node().my_listings().into_iter().map(|h| self.listing_json(h, true, t)).collect()))
    }

    /// Puts something up for sale for 30 days. `photos` are hashes from
    /// [`Session::attach`] (pictures only); `wallet` is optional.
    pub fn publish_listing(&mut self, title: &str, text: &str, price: &str, photos: &[String], coin: Option<&str>, address: Option<&str>) -> R {
        if photos.is_empty() {
            return Err("Add at least one photo.".into());
        }
        let media: Vec<MediaRef> = photos.iter().filter_map(|h| self.attachments.get(h).cloned()).collect();
        if media.len() != photos.len() {
            return Err("A photo is missing: add it again.".into());
        }
        if media.iter().any(|m| m.kind != MediaKind::Image) {
            return Err("Listings take pictures only.".into());
        }
        let address = address.map(str::trim).filter(|a| !a.is_empty());
        let wallet = address.map(|a| Wallet { coin: coin.map(str::trim).filter(|c| !c.is_empty()).unwrap_or("Crypto").to_string(), address: a.to_string() });
        let name = self.profile.my_name.trim();
        let body = ListingBody {
            title: title.trim().to_string(),
            text: text.trim().to_string(),
            price: price.trim().to_string(),
            photos: media,
            wallet,
            display_name: (!name.is_empty()).then(|| name.to_string()),
            seller_keys: None,
        };
        let id = self.svc.publish_listing(body, now()).map_err(post_err)?;
        for h in photos {
            self.attachments.remove(h);
        }
        self.save_carried();
        Ok(json!(hex::encode(id)))
    }

    /// The seller changing a listing: "sold", "listed" (back up), "remove"
    /// (take it down), or "renew" (30 more days from now).
    pub fn update_listing(&mut self, id: &str, action: &str) -> R {
        let lid = parse_id(id)?;
        let (status, renew) = match action {
            "sold" => (ListingStatus::Sold, false),
            "listed" => (ListingStatus::Listed, false),
            "remove" => (ListingStatus::Removed, false),
            "renew" => {
                let current = self.svc.node().market.get(&lid).map(|h| h.status()).unwrap_or(ListingStatus::Listed);
                (if current == ListingStatus::Removed { ListingStatus::Listed } else { current }, true)
            }
            _ => return Err("Unknown change.".into()),
        };
        let t = now();
        self.svc.update_listing(&lid, status, renew, t).map_err(post_err)?;
        // Taken down after selling an app: keep serving it to the buyer.
        let sold_apps: Vec<[u8; 32]> = self
            .deals
            .iter()
            .filter(|d| !d.buying && d.offer.listing == lid && d.status == DealStatus::Agreed && d.at + APP_RESEND_SECS >= t)
            .filter_map(|d| d.app.as_ref().map(|a| a.locked.hash))
            .collect();
        for h in sold_apps {
            self.svc.pin_media(h, true);
        }
        self.save_carried();
        Ok(Value::Null)
    }

    /// Who to message about a listing: the seller's id and name, if this
    /// device can reach them privately.
    pub fn message_seller(&self, id: &str) -> R {
        let lid = parse_id(id)?;
        let h = self.svc.node().market.get(&lid).ok_or("That listing isn't here any more.")?;
        let seller = h.listing.seller();
        if seller == self.me_id() {
            return Err("That's your own listing.".into());
        }
        if !self.svc.can_message(&seller) {
            return Err("Can't reach them privately yet. Try again once their post has been renewed or they're nearby.".into());
        }
        Ok(json!({ "id": hex::encode(seller), "name": self.post_name(&seller, h.listing.body.display_name.as_deref()) }))
    }

    /// A wallet address as a QR code, drawn here: an SVG (desktop) and the
    /// squares (phones draw them).
    pub fn wallet_qr(&self, address: &str) -> R {
        let w = Wallet { coin: "x".into(), address: address.trim().to_string() };
        w.validate().map_err(post_err)?;
        let (width, cells) = crate::qr_cells(&w.address);
        Ok(json!({
            "svg": crate::qr_svg(&w.address),
            "width": width,
            "cells": cells.iter().map(|d| if *d { '1' } else { '0' }).collect::<String>(),
        }))
    }

    // ---------- Deals: agreeing to buy, and ratings ----------

    fn save_deals(&mut self) {
        crate::deals::trim(&mut self.deals);
        let _ = crate::deals::save(&self.dir, &self.chat_key, &self.deals);
    }

    /// A note in your conversation with `who` (only on this device), so the
    /// deal shows where you talk about it.
    fn deal_note(&mut self, who: KeyId, mine: bool, text: String, at: u64) {
        let from = if mine { self.name_of(&self.me_id()) } else { self.post_name(&who, None) };
        let id = format!("deal-{}-{}", at, self.threads.get(&who).map(|t| t.len()).unwrap_or(0));
        let item = ChatItem { mine, from, text, sent_at: at, received_at: (!mine).then_some(at), delivered_at: None, id, machine: false, reactions: Default::default(), media: vec![] };
        self.threads.entry(who).or_default().push(item);
        self.save_chat_if_changed();
    }

    fn deal_message(&mut self, from: KeyId, m: DealMsg, at: u64) {
        let me = self.me_id();
        match m {
            DealMsg::Wallet { coin, address } => {
                // Shown only if it's a real wallet address (no web links).
                if (Wallet { coin: coin.clone(), address: address.clone() }).validate().is_ok() {
                    self.wallet_note(from, false, &coin, &address, at);
                    let name = self.post_name(&from, None);
                    self.news.push(json!({ "type": "dm", "name": name, "id": hex::encode(from) }));
                }
            }
            DealMsg::Offer { offer, terms, salt, title, name } => {
                let claimed = name.map(|n| crate::clean_name(&n)).filter(|n| !n.is_empty());
                // Someone agreeing to buy one of your listings.
                let ok = offer.verify().is_ok()
                    && offer.seller == me
                    && offer.buyer_id() == from
                    && offer.is_for_terms(&terms, &salt)
                    && treeline_core::deal::check_terms(&terms).is_ok()
                    && title.chars().count() <= treeline_core::market::LISTING_TITLE_MAX_CHARS;
                if !ok || self.deals.iter().any(|d| d.id() == offer.id()) {
                    return;
                }
                // One open offer per person per listing, and a few at most
                // from any one person: nobody can bury a seller in offers.
                let open_from_them: Vec<&DealRec> = self.deals.iter().filter(|d| !d.buying && d.other == from && d.status == DealStatus::Pending).collect();
                if open_from_them.len() >= MAX_OPEN_OFFERS_FROM_ONE || open_from_them.iter().any(|d| d.offer.listing == offer.listing) {
                    return;
                }
                let held = self.svc.node().market.get(&offer.listing).filter(|h| h.listing.seller() == me).map(|h| {
                    let b = &h.listing.body;
                    (h.status(), b.title.clone(), h.showing(now()), ReceiptInfo { price: Some(b.price.clone()).filter(|p| !p.is_empty()), coin: b.wallet.as_ref().map(|w| w.coin.clone()), my_name: None })
                });
                let Some((status, real_title, up, receipt)) = held else { return };
                let id = offer.id();
                let app = self.svc.node().market.app(&offer.listing).cloned();
                let mut rec = DealRec { offer, terms: terms.clone(), salt, title: real_title.clone(), other: from, claimed: claimed.clone(), buying: false, status: DealStatus::Pending, deal: None, at, app, app_key: None, app_state: None, receipt };
                if status != ListingStatus::Listed || !up {
                    // Already sold or taken down: say so straight away.
                    let why = "Sorry, it's already sold.".to_string();
                    let _ = self.svc.send_deal(&from, &DealMsg::Decline { offer: id, why: why.clone() }, now());
                    rec.status = DealStatus::Declined { why };
                    self.deals.push(rec);
                    self.save_deals();
                    return;
                }
                self.deals.push(rec);
                self.save_deals();
                let name = self.post_name(&from, claimed.as_deref());
                self.deal_note(from, false, format!("🤝 Agrees to buy “{real_title}”: {terms}. Accept or decline in Market › Deals."), at);
                self.news.push(json!({ "type": "deal", "what": "offer", "name": name, "title": real_title }));
            }
            DealMsg::Accept { deal } => {
                let id = deal.offer.id();
                let ok = deal.verify().is_ok() && deal.buyer() == me && deal.seller_id() == from;
                let Some(rec) = self.deals.iter_mut().find(|d| d.id() == id && d.buying && d.other == from) else { return };
                if !ok || rec.status == DealStatus::Agreed {
                    return;
                }
                rec.status = DealStatus::Agreed;
                rec.deal = Some(deal);
                rec.at = at;
                rec.receipt.my_name = Some(self.profile.my_name.trim().to_string()).filter(|n| !n.is_empty());
                let title = rec.title.clone();
                let terms = rec.terms.clone();
                self.save_deals();
                let name = self.post_name(&from, None);
                self.deal_note(from, false, format!("✅ Accepted your offer for “{title}”: {terms}. It's agreed: all sales are final. Your receipt is in Market › Deals."), at);
                self.news.push(json!({ "type": "deal", "what": "accepted", "name": name, "title": title, "offer": hex::encode(id) }));
            }
            DealMsg::Decline { offer, why } => {
                let why: String = why.chars().filter(|c| !c.is_control()).take(140).collect();
                let Some(rec) = self.deals.iter_mut().find(|d| d.id() == offer && d.buying && d.other == from) else { return };
                if rec.status != DealStatus::Pending {
                    return;
                }
                rec.status = DealStatus::Declined { why: why.clone() };
                rec.at = at;
                let title = rec.title.clone();
                self.save_deals();
                let name = self.post_name(&from, None);
                let reason = if why.is_empty() { String::new() } else { format!(" “{why}”") };
                self.deal_note(from, false, format!("✖ Declined your offer for “{title}”.{reason}"), at);
                self.news.push(json!({ "type": "deal", "what": "declined", "name": name, "title": title }));
            }
            DealMsg::Deliver { offer, key } => {
                let Some(i) = self.deals.iter().position(|d| d.id() == offer && d.buying && d.other == from) else { return };
                if self.deals[i].app_key.is_some() {
                    return;
                }
                self.deals[i].app_key = Some(key);
                self.deals[i].app_state = Some(AppState::Waiting);
                self.fill_app_details(i);
                let locked = self.deals[i].app.as_ref().map(|a| a.locked.clone());
                self.save_deals();
                if let Some(m) = locked {
                    if self.svc.has_media(&m.hash) {
                        self.unlock_app(i);
                    } else {
                        self.svc.want(&m);
                    }
                }
            }
            DealMsg::Withdraw { offer } => {
                let Some(rec) = self.deals.iter_mut().find(|d| d.id() == offer && !d.buying && d.other == from) else { return };
                if rec.status != DealStatus::Pending {
                    return;
                }
                rec.status = DealStatus::Withdrawn;
                rec.at = at;
                let title = rec.title.clone();
                self.save_deals();
                self.deal_note(from, false, format!("↩ Took back their offer for “{title}”."), at);
                self.news.push(json!({ "type": "deal", "what": "withdrawn", "name": self.post_name(&from, None), "title": title }));
            }
        }
    }

    // ---------- The app store ----------

    fn apk_json(&self, i: &treeline_shield::apk::ApkInfo, size: usize) -> Value {
        json!({
            "package": i.package,
            "label": i.label,
            "version_name": i.version_name,
            "version_code": i.version_code,
            "min_sdk": i.min_sdk,
            "target_sdk": i.target_sdk,
            "size": size,
            "cert": cert_text(&i.cert_sha256),
            "permissions": i.permissions.iter().map(|p| permission_json(p, None)).collect::<Vec<_>>(),
        })
    }

    /// Shield's check of an app picked to sell. On success it's kept here
    /// (not sent anywhere) until it's listed or another is picked; the
    /// screen then asks for a reason for every permission it lists.
    pub fn inspect_apk(&mut self, bytes: Vec<u8>) -> R {
        self.pending_apk = None;
        let info = self.svc.inspect_apk(&bytes).map_err(|p| p.message())?;
        let v = self.apk_json(&info, bytes.len());
        self.pending_apk = Some((bytes, info));
        Ok(v)
    }

    /// Lists the app picked with [`Session::inspect_apk`]. `reasons` go with
    /// its permissions in the order that listed them: every one needs a
    /// reason, or the listing is refused.
    #[allow(clippy::too_many_arguments)]
    pub fn publish_app_listing(&mut self, title: &str, text: &str, price: &str, photos: &[String], coin: Option<&str>, address: Option<&str>, reasons: &[String], instructions: &str) -> R {
        let (apk, info) = self.pending_apk.clone().ok_or("Pick the app (APK) first.")?;
        if reasons.len() != info.permissions.len() {
            return Err("Give a reason for every permission the app asks for.".into());
        }
        let mut permissions = Vec::new();
        for (p, why) in info.permissions.iter().zip(reasons) {
            let why = why.trim();
            if why.chars().count() < treeline_core::apps::REASON_MIN_CHARS {
                let short = p.strip_prefix("android.permission.").unwrap_or(p);
                return Err(format!("Say why the app needs {short}. Every permission needs a reason."));
            }
            permissions.push((p.clone(), why.to_string()));
        }
        if instructions.trim().is_empty() {
            return Err("Say how to install and use the app.".into());
        }
        let media: Vec<MediaRef> = photos.iter().filter_map(|h| self.attachments.get(h).cloned()).collect();
        if media.len() != photos.len() || media.iter().any(|m| m.kind != MediaKind::Image) {
            return Err("Add 1 to 4 screenshots (pictures).".into());
        }
        let address = address.map(str::trim).filter(|a| !a.is_empty());
        let wallet = address.map(|a| Wallet { coin: coin.map(str::trim).filter(|c| !c.is_empty()).unwrap_or("Crypto").to_string(), address: a.to_string() });
        let name = self.profile.my_name.trim();
        let body = ListingBody {
            title: title.trim().to_string(),
            text: text.trim().to_string(),
            price: price.trim().to_string(),
            photos: media,
            wallet,
            display_name: (!name.is_empty()).then(|| name.to_string()),
            seller_keys: None,
        };
        let app = treeline_core::apps::AppDetails {
            listing: [0; 32],
            package: info.package.clone(),
            version_name: info.version_name.clone(),
            version_code: info.version_code,
            min_sdk: info.min_sdk,
            target_sdk: info.target_sdk,
            cert_sha256: info.cert_sha256,
            apk_sha256: [0; 32],
            apk_size: 0,
            locked: MediaRef { hash: [0; 32], kind: MediaKind::LockedApp, size: 0, name: None, duration_ms: None },
            permissions,
            instructions: instructions.trim().replace("\r\n", "\n"),
        };
        let (id, key) = self.svc.publish_app_listing(body, app, &apk, now()).map_err(post_err)?;
        self.app_keys.push((id, key));
        let _ = crate::deals::save_app_keys(&self.dir, &self.chat_key, &self.app_keys);
        self.pending_apk = None;
        for h in photos {
            self.attachments.remove(h);
        }
        self.save_carried();
        Ok(json!(hex::encode(id)))
    }

    /// Unlocks an app the buyer got, and has Shield check it here: it must
    /// be exactly the file the listing named, from the same signer, asking
    /// for the same permissions.
    fn unlock_app(&mut self, i: usize) {
        let (Some(app), Some(key)) = (self.deals[i].app.clone(), self.deals[i].app_key) else { return };
        let Some(locked) = self.svc.locked_app(&app.locked.hash).map(|b| b.to_vec()) else { return };
        let title = self.deals[i].title.clone();
        let verdict: Result<Vec<u8>, String> = (|| {
            let apk = treeline_chat::vault::open_bytes(&key, &locked).map_err(|_| "it couldn't be unlocked with the seller's key".to_string())?;
            if apk.len() as u32 != app.apk_size || treeline_core::sha256(&[&apk]) != app.apk_sha256 {
                return Err("it isn't the file the listing named".into());
            }
            let info = self.svc.inspect_apk(&apk).map_err(|p| p.message())?;
            let listed: std::collections::BTreeSet<&str> = app.permissions.iter().map(|(p, _)| p.as_str()).collect();
            let actual: std::collections::BTreeSet<&str> = info.permissions.iter().map(|p| p.as_str()).collect();
            if info.package != app.package || info.cert_sha256 != app.cert_sha256 || info.version_code != app.version_code || listed != actual {
                return Err("it doesn't match what the listing said".into());
            }
            Ok(apk)
        })();
        match verdict {
            Ok(apk) => {
                let _ = crate::chatmedia::put(&self.dir, &self.chat_key, &app.apk_sha256, &apk);
                self.deals[i].app_state = Some(AppState::Ready);
                self.svc.drop_media(&app.locked.hash);
                self.news.push(json!({ "type": "app_ready", "title": title }));
            }
            Err(why) => {
                self.deals[i].app_state = Some(AppState::Problem(why.clone()));
                self.svc.drop_media(&app.locked.hash);
                self.news.push(json!({ "type": "app_problem", "title": title, "message": why }));
            }
        }
        self.save_deals();
    }

    /// A bought app's file, once it's ready (checked by Shield again now).
    pub fn bought_app(&self, offer: &str) -> Result<(String, Vec<u8>), String> {
        let oid = parse_id(offer)?;
        let d = self.deals.iter().find(|d| d.id() == oid && d.buying).ok_or("That deal isn't here.")?;
        let app = d.app.as_ref().ok_or("That deal isn't for an app.")?;
        if d.app_state != Some(AppState::Ready) {
            return Err("The app isn't here yet.".into());
        }
        let apk = crate::chatmedia::get(&self.dir, &self.chat_key, &app.apk_sha256).ok_or("The app file is missing.")?;
        if treeline_core::sha256(&[&apk]) != app.apk_sha256 {
            return Err("The app file has changed on this device.".into());
        }
        self.svc.inspect_apk(&apk).map_err(|p| p.message())?;
        let name = format!("{}-{}.apk", app.package, if app.version_name.is_empty() { app.version_code.to_string() } else { app.version_name.clone() });
        Ok((name, apk))
    }

    /// Writes a bought app to `path` (picked by the person).
    pub fn save_app(&self, offer: &str, path: &std::path::Path) -> R {
        let (_, apk) = self.bought_app(offer)?;
        std::fs::write(path, apk).map_err(|e| format!("Couldn't save it: {e}"))?;
        Ok(Value::Null)
    }

    fn app_json(&self, a: &treeline_core::apps::AppDetails) -> Value {
        json!({
            "package": a.package,
            "version_name": a.version_name,
            "version_code": a.version_code,
            "min_sdk": a.min_sdk,
            "target_sdk": a.target_sdk,
            "size": a.apk_size,
            "cert": cert_text(&a.cert_sha256),
            "permissions": a.permissions.iter().map(|(p, why)| permission_json(p, Some(why))).collect::<Vec<_>>(),
            "instructions": a.instructions,
        })
    }

    /// The buyer agreeing to buy a listing on `terms`. `final_ok`: they
    /// ticked "I understand all sales are final".
    pub fn offer_to_buy(&mut self, listing: &str, terms: &str, final_ok: bool) -> R {
        if !final_ok {
            return Err("Tick “I understand all sales are final” first.".into());
        }
        let lid = parse_id(listing)?;
        if self.svc.node().market.job(&lid).is_some() {
            return Err("Jobs don't take offers: apply by email or a message.".into());
        }
        let terms = terms.trim();
        treeline_core::deal::check_terms(terms).map_err(post_err)?;
        let (seller, title, status, up, seller_name, receipt) = {
            let h = self.svc.node().market.get(&lid).ok_or("That listing isn't here any more.")?;
            let b = &h.listing.body;
            let name = b.display_name.as_deref().map(crate::clean_name).filter(|n| !n.is_empty());
            let receipt = ReceiptInfo { price: Some(b.price.clone()).filter(|p| !p.is_empty()), coin: b.wallet.as_ref().map(|w| w.coin.clone()), my_name: None };
            (h.listing.seller(), b.title.clone(), h.status(), h.showing(now()), name, receipt)
        };
        let app = self.svc.node().market.app(&lid).cloned();
        if seller == self.me_id() {
            return Err("That's your own listing.".into());
        }
        if status != ListingStatus::Listed || !up {
            return Err("It's not for sale any more.".into());
        }
        if self.deals.iter().any(|d| d.buying && d.offer.listing == lid && matches!(d.status, DealStatus::Pending | DealStatus::Agreed)) {
            return Err("You already have an offer in on this. Take it back first to change it.".into());
        }
        if !self.svc.can_message(&seller) {
            return Err("Can't reach this seller privately yet. Try again once they're nearby or the listing is renewed.".into());
        }
        let salt: [u8; 16] = rand::random();
        let t = now();
        let offer = DealOffer::create(self.svc.node().identity(), lid, seller, terms, &salt, t).map_err(post_err)?;
        let my_name = self.profile.my_name.trim().to_string();
        self.svc.send_deal(&seller, &DealMsg::Offer { offer: offer.clone(), terms: terms.to_string(), salt, title: title.clone(), name: (!my_name.is_empty()).then_some(my_name) }, t).map_err(chat_err)?;
        let id = offer.id();
        self.deals.push(DealRec { offer, terms: terms.to_string(), salt, title: title.clone(), other: seller, claimed: seller_name, buying: true, status: DealStatus::Pending, deal: None, at: t, app, app_key: None, app_state: None, receipt });
        self.save_deals();
        self.deal_note(seller, true, format!("🤝 I agree to buy “{title}”: {terms}. I understand all sales are final."), t);
        Ok(json!(hex::encode(id)))
    }

    /// The seller's answer. Accepting marks the listing sold for everyone
    /// and turns down any other offers on it.
    pub fn answer_offer(&mut self, offer: &str, accept: bool, final_ok: bool, why: &str) -> R {
        let oid = parse_id(offer)?;
        let i = self.deals.iter().position(|d| d.id() == oid && !d.buying).ok_or("That offer isn't here.")?;
        if self.deals[i].status != DealStatus::Pending {
            return Err("That offer has already been answered or taken back.".into());
        }
        let t = now();
        let buyer = self.deals[i].other;
        let lid = self.deals[i].offer.listing;
        let title = self.deals[i].title.clone();
        let terms = self.deals[i].terms.clone();
        if !accept {
            let why: String = why.trim().chars().filter(|c| !c.is_control()).take(140).collect();
            self.svc.send_deal(&buyer, &DealMsg::Decline { offer: oid, why: why.clone() }, t).map_err(chat_err)?;
            self.deals[i].status = DealStatus::Declined { why };
            self.deals[i].at = t;
            self.save_deals();
            self.deal_note(buyer, true, format!("✖ Declined the offer for “{title}”."), t);
            return Ok(Value::Null);
        }
        if !final_ok {
            return Err("Tick “I understand all sales are final” first.".into());
        }
        let up = self.svc.node().market.get(&lid).is_some_and(|h| h.status() == ListingStatus::Listed && h.showing(t));
        if !up {
            return Err("This listing isn't up for sale any more.".into());
        }
        let deal = Deal::accept(self.svc.node().identity(), self.deals[i].offer.clone(), t).map_err(post_err)?;
        self.svc.send_deal(&buyer, &DealMsg::Accept { deal: deal.clone() }, t).map_err(chat_err)?;
        // Sold: for an app, the key that unlocks it goes to the buyer now.
        if let Some((_, key)) = self.app_keys.iter().find(|(l, _)| *l == lid) {
            let _ = self.svc.send_deal(&buyer, &DealMsg::Deliver { offer: oid, key: *key }, t);
        }
        self.deals[i].status = DealStatus::Agreed;
        self.deals[i].deal = Some(deal);
        self.deals[i].at = t;
        self.deals[i].receipt.my_name = Some(self.profile.my_name.trim().to_string()).filter(|n| !n.is_empty());
        // Sold: everyone nearby sees it.
        let _ = self.svc.update_listing(&lid, ListingStatus::Sold, false, t);
        // Anyone else waiting hears no.
        let others: Vec<(usize, KeyId, [u8; 32])> =
            self.deals.iter().enumerate().filter(|(j, d)| *j != i && !d.buying && d.offer.listing == lid && d.status == DealStatus::Pending).map(|(j, d)| (j, d.other, d.id())).collect();
        for (j, who, id) in others {
            let why = "Sold to someone else.".to_string();
            if self.svc.send_deal(&who, &DealMsg::Decline { offer: id, why: why.clone() }, t).is_ok() {
                self.deals[j].status = DealStatus::Declined { why };
                self.deals[j].at = t;
            }
        }
        self.save_deals();
        self.save_carried();
        self.deal_note(buyer, true, format!("✅ Accepted: “{title}” for {terms}. All sales are final."), t);
        Ok(Value::Null)
    }

    /// The buyer taking back an offer the seller hasn't answered yet.
    pub fn withdraw_offer(&mut self, offer: &str) -> R {
        let oid = parse_id(offer)?;
        let i = self.deals.iter().position(|d| d.id() == oid && d.buying).ok_or("That offer isn't here.")?;
        if self.deals[i].status != DealStatus::Pending {
            return Err("The seller has already answered.".into());
        }
        let t = now();
        let seller = self.deals[i].other;
        self.svc.send_deal(&seller, &DealMsg::Withdraw { offer: oid }, t).map_err(chat_err)?;
        self.deals[i].status = DealStatus::Withdrawn;
        self.deals[i].at = t;
        let title = self.deals[i].title.clone();
        self.save_deals();
        self.deal_note(seller, true, format!("↩ I took back my offer for “{title}”."), t);
        Ok(Value::Null)
    }

    /// Says how an agreed deal went: good or bad, and a short note. Public
    /// (it's what reputations are made of). Again replaces your earlier word.
    /// The receipt for an agreed deal: what both of you signed, with the
    /// item, price and names as they were.
    pub fn receipt(&self, offer: &str) -> R {
        Ok(self.receipt_of(offer)?.to_json())
    }

    /// Saves an agreed deal's receipt to `path` as a page to keep or print.
    pub fn save_receipt(&self, offer: &str, path: &str) -> R {
        let r = self.receipt_of(offer)?;
        std::fs::write(path, r.to_html()).map_err(|e| format!("Couldn't save the receipt: {e}"))?;
        Ok(json!({ "number": r.number }))
    }

    fn receipt_of(&self, offer: &str) -> Result<crate::receipt::Receipt, String> {
        let oid = parse_id(offer)?;
        let d = self.deals.iter().find(|d| d.id() == oid).ok_or("That deal isn't here.")?;
        // Their name as they gave it, if you know one (the receipt shows
        // their ID beside it, so no "~1a2b" marker and no bare ID).
        let n = d.claimed.clone().unwrap_or_else(|| self.post_name(&d.other, None));
        let n = n.split(" ~").next().unwrap_or("").trim().to_string();
        let other = (!n.is_empty() && !hex::encode(d.other).starts_with(&n)).then_some(n);
        crate::receipt::Receipt::of(d, other, self.utc_offset_s).ok_or_else(|| "There's a receipt once a deal is agreed.".to_string())
    }

    pub fn rate_deal(&mut self, offer: &str, good: bool, note: &str) -> R {
        let oid = parse_id(offer)?;
        let deal = self.deals.iter().find(|d| d.id() == oid).and_then(|d| d.deal.clone()).ok_or("You can rate a deal once it's agreed.")?;
        self.svc.rate_deal(deal, good, note, now()).map_err(post_err)?;
        self.save_carried();
        Ok(Value::Null)
    }

    pub fn reputation_json(&self, who: &KeyId) -> Value {
        let r = self.svc.node().reputation(who);
        json!({
            "good": r.good, "bad": r.bad, "good_trusted": r.good_trusted, "bad_trusted": r.bad_trusted,
            "notes": r.notes.iter().map(|(g, n, at, by)| json!({ "good": g, "note": n, "at": at, "by": self.post_name(by, None), "by_id": hex::encode(by) })).collect::<Vec<_>>(),
        })
    }

    /// Your deals, newest first.
    pub fn deals(&self) -> R {
        let me = self.me_id();
        let mut v: Vec<&DealRec> = self.deals.iter().collect();
        v.sort_by_key(|d| std::cmp::Reverse(d.at));
        Ok(Value::Array(
            v.into_iter()
                .map(|d| {
                    let (status, why) = match &d.status {
                        DealStatus::Pending => ("pending", None),
                        DealStatus::Agreed => ("agreed", None),
                        DealStatus::Declined { why } => ("declined", Some(why.clone())),
                        DealStatus::Withdrawn => ("withdrawn", None),
                    };
                    let did = d.deal.as_ref().map(|x| x.id());
                    let mine = did.and_then(|x| self.svc.node().ratings.by(&x, &me)).map(|r| json!({ "good": r.good, "note": r.note }));
                    let theirs = did.and_then(|x| self.svc.node().ratings.by(&x, &d.other)).map(|r| json!({ "good": r.good, "note": r.note }));
                    json!({
                        "id": hex::encode(d.id()),
                        "listing": hex::encode(d.offer.listing),
                        "title": d.title,
                        "terms": d.terms,
                        "buying": d.buying,
                        "other": hex::encode(d.other),
                        "other_name": self.post_name(&d.other, d.claimed.as_deref()),
                        "other_rep": self.reputation_json(&d.other),
                        "status": status,
                        "why": why,
                        "offered_at": d.offer.at,
                        "at": d.at,
                        "receipt": (d.status == DealStatus::Agreed && d.deal.is_some()).then(|| {
                            let id = hex::encode(d.id()).to_uppercase();
                            format!("{}-{}-{}", &id[0..4], &id[4..8], &id[8..12])
                        }),
                        "my_rating": mine,
                        "their_rating": theirs,
                        "app": d.app.as_ref().map(|a| json!({
                            "package": a.package,
                            "version_name": a.version_name,
                            "size": a.apk_size,
                            "instructions": a.instructions,
                            "state": match &d.app_state { Some(AppState::Ready) => "ready", Some(AppState::Problem(_)) => "problem", Some(AppState::Waiting) => "waiting", None => if d.buying && d.status == DealStatus::Agreed { "no_key" } else { "none" } },
                            "problem": match &d.app_state { Some(AppState::Problem(w)) => Some(w.clone()), _ => None },
                            "here": self.svc.has_media(&a.locked.hash),
                        })),
                    })
                })
                .collect(),
        ))
    }

    /// Offers waiting for your answer (for a badge).
    pub fn deals_waiting(&self) -> usize {
        self.deals.iter().filter(|d| !d.buying && d.status == DealStatus::Pending).count()
    }

    pub fn repost(&mut self, id: &str) -> R {
        let pid = parse_id(id)?;
        if self.svc.feed(true).iter().any(|f| (f.id == pid || f.quoted.as_ref().is_some_and(|q| q.id == pid)) && f.reposted_by_me) {
            return Err("You've already reposted this.".into());
        }
        let q = self.svc.node().quotable(&pid).map_err(post_err)?;
        let body = PostBody::repost(q).with_display_name(&self.profile.my_name);
        let new = self.svc.publish(body, now(), POST_LIFETIME).map_err(post_err)?;
        Ok(json!(hex::encode(new)))
    }

    pub fn post_status(&mut self) -> R {
        let (left, wait) = self.svc.post_allowance(now());
        Ok(json!({ "left": left, "wait_secs": wait }))
    }

    /// A media item's bytes, re-checked by Shield on this device.
    pub fn media_bytes(&self, hash: &str) -> Result<(MediaRef, Vec<u8>), String> {
        if let Some(r) = self.private_media_bytes(hash) {
            return r;
        }
        let m = self.find_media(hash).ok_or("Not here yet: it arrives over Wi-Fi.")?;
        let bytes = self.svc.media_for_display(&m).ok_or("Not here yet: it arrives over Wi-Fi.")?;
        Ok((m, bytes))
    }

    // ---------- People ----------

    pub fn people(&self) -> R {
        let list: Vec<Value> = self
            .svc
            .chat()
            .known_keys()
            .map(|k| {
                let id = k.owner_id();
                let t = self.svc.trust_of(&id);
                json!({
                    "id": hex::encode(id),
                    "name": self.post_name(&id, None),
                    "named": self.profile.petnames.contains_key(&hex::encode(id)),
                    "badges": self.badges_of(&id),
                    "photo": self.photo_of(&id),
                    "trust": format!("{t:?}"),
                    "trusted": t.is_trusted(),
                    "machine": k.owner.kind == KeyKind::Machine,
                })
            })
            .collect();
        Ok(Value::Array(list))
    }

    pub fn hide_person(&mut self, id: &str) -> R {
        let key = parse_id(id)?;
        if key == self.me_id() {
            return Err("That's you.".into());
        }
        self.svc.node_mut().flag(key);
        if !self.profile.hidden.iter().any(|h| h == id) {
            self.profile.hidden.push(id.to_string());
        }
        self.save();
        Ok(Value::Null)
    }

    pub fn unhide_person(&mut self, id: &str) -> R {
        let key = parse_id(id)?;
        self.svc.node_mut().unflag(key);
        self.profile.hidden.retain(|h| h != id);
        self.save();
        Ok(Value::Null)
    }

    pub fn hidden_people(&self) -> R {
        Ok(Value::Array(
            self.profile
                .hidden
                .iter()
                .map(|h| json!({ "id": h, "name": self.profile.petnames.get(h).cloned().unwrap_or_else(|| h[..8.min(h.len())].to_string()) }))
                .collect(),
        ))
    }

    pub fn preview_pair(&self, code: &str) -> R {
        let p = decode_pair(code)?;
        if p.identity.sign_pk == self.me_id() {
            return Err("That's your own code.".into());
        }
        Ok(json!({ "short": short(&p.identity.sign_pk), "words": p.identity.check_words(), "machine": p.identity.kind == KeyKind::Machine }))
    }

    /// The check-words matched: they're verified in person and a contact.
    pub fn confirm_pair(&mut self, code: &str, name: &str) -> R {
        let p = decode_pair(code)?;
        self.svc.verify_in_person(&p.identity, now()).map_err(|e| e.to_string())?;
        self.svc.add_contact(&p.chat).map_err(|e| e.to_string())?;
        let name: String = name.trim().chars().take(40).collect();
        if !name.is_empty() {
            self.profile.petnames.insert(hex::encode(p.identity.sign_pk), name);
        }
        let code = code.trim().to_string();
        if !self.profile.paired.contains(&code) {
            self.profile.paired.push(code);
        }
        self.save();
        Ok(Value::Null)
    }

    // ---------- Messages ----------

    /// A message for the screen, with its reaction counts and yours.
    fn item_json(&self, i: &ChatItem) -> Value {
        let mut v = serde_json::to_value(i).unwrap_or_default();
        let mut c = treeline_core::reaction::Counts::default();
        for e in i.reactions.values() {
            match e {
                1 => c.up += 1,
                2 => c.down += 1,
                3 => c.finger += 1,
                _ => {}
            }
        }
        v["counts"] = json!(c);
        v["media"] = Value::Array(
            i.media
                .iter()
                .map(|m| {
                    let mut j = media_json(m);
                    // Arrived (or, for your own, kept) on this device yet?
                    j["here"] = json!(crate::chatmedia::has(&self.dir, &m.hash));
                    j
                })
                .collect(),
        );
        v["my_reaction"] = json!(i.reactions.get(&hex::encode(self.me_id())).copied().unwrap_or(0));
        // A wallet someone sent (ids are made on this device, so only real
        // wallet messages carry one).
        if i.id.starts_with("sys-") {
            v["system"] = json!(true);
        }
        if i.id.starts_with("wallet-")
            && let Some((coin, address)) = i.text.split_once('\n')
        {
            v["wallet"] = json!({ "coin": coin, "address": address });
        }
        v
    }

    /// Your wallet for getting paid (kept on this device only).
    pub fn my_wallet(&self) -> R {
        Ok(self.profile.wallet.as_ref().map(|(c, a)| json!({ "coin": c, "address": a })).unwrap_or(Value::Null))
    }

    /// Saves (or, with an empty address, forgets) your wallet for getting paid.
    pub fn set_my_wallet(&mut self, coin: &str, address: &str) -> R {
        let address = address.trim();
        if address.is_empty() {
            self.profile.wallet = None;
        } else {
            let w = Wallet { coin: coin.trim().to_string(), address: address.to_string() };
            w.validate().map_err(post_err)?;
            self.profile.wallet = Some((w.coin, w.address));
        }
        store::save_profile(&self.dir, &self.profile);
        self.my_wallet()
    }

    /// Sends your wallet to someone in a private message, so they can pay
    /// you: they see the address and a QR code drawn on their own device.
    pub fn send_wallet(&mut self, to: &str) -> R {
        let who = parse_id(to)?;
        let (coin, address) = self.profile.wallet.clone().ok_or("Add your wallet first (People › Your wallet).")?;
        let t = now();
        self.svc.send_deal(&who, &DealMsg::Wallet { coin: coin.clone(), address: address.clone() }, t).map_err(|e| format!("Couldn't send it: {e:?}"))?;
        self.wallet_note(who, true, &coin, &address, t);
        Ok(Value::Null)
    }

    fn wallet_note(&mut self, who: KeyId, mine: bool, coin: &str, address: &str, at: u64) {
        let from = if mine { self.name_of(&self.me_id()) } else { self.post_name(&who, None) };
        let id = format!("wallet-{}-{}", at, self.threads.get(&who).map(|t| t.len()).unwrap_or(0));
        let item = ChatItem { mine, from, text: format!("{coin}\n{address}"), sent_at: at, received_at: (!mine).then_some(at), delivered_at: None, id, machine: false, reactions: Default::default(), media: vec![] };
        self.threads.entry(who).or_default().push(item);
        self.save_chat_if_changed();
    }

    /// Everyone you can talk to in DMs: people you've paired with or named,
    /// and anyone who has messaged you (even if you haven't paired back on
    /// this device yet). Most recent conversation first.
    pub fn conversations(&self) -> R {
        let mut ids: Vec<KeyId> = self
            .svc
            .chat()
            .known_keys()
            .map(|k| k.owner_id())
            .filter(|id| self.profile.petnames.contains_key(&hex::encode(id)) || self.svc.trust_of(id).is_trusted())
            .collect();
        for k in self.threads.keys() {
            if !ids.contains(k) {
                ids.push(*k);
            }
        }
        ids.retain(|id| *id != self.me_id() && !self.profile.hidden.iter().any(|h| *h == hex::encode(id)));
        let mut list: Vec<(u64, Value)> = ids
            .iter()
            .map(|id| {
                let paired = self.profile.petnames.contains_key(&hex::encode(id)) || self.svc.trust_of(id).is_trusted();
                let last = self.threads.get(id).and_then(|t| t.last());
                let at = last.map(|i| i.received_at.unwrap_or(i.sent_at)).unwrap_or(0);
                let preview = last.map(|i| {
                    let what = match i.media.first().map(|m| m.kind) {
                        Some(MediaKind::Image) => "📷 Photo",
                        Some(MediaKind::Video) => "🎬 Video",
                        Some(MediaKind::Audio) => "🎙 Voice note",
                        Some(_) => "📄 File",
                        None => "",
                    };
                    let text: String = i.text.chars().take(80).collect();
                    let body = if text.is_empty() { what.to_string() } else if what.is_empty() { text } else { format!("{what} · {text}") };
                    if i.mine { format!("You: {body}") } else { body }
                });
                let words = (!paired)
                    .then(|| self.svc.chat().known_keys().find(|k| k.owner_id() == *id).map(|k| k.owner.check_words()))
                    .flatten();
                (
                    at,
                    json!({
                        "id": hex::encode(id),
                        "name": self.post_name(id, None),
                        "photo": self.photo_of(id),
                        "paired": paired,
                        "last": preview,
                        "last_at": if at > 0 { Some(at) } else { None },
                        // Not paired yet: their check words, to compare with
                        // the ones on their screen before pairing back.
                        "words": words,
                    }),
                )
            })
            .collect();
        list.sort_by_key(|x| std::cmp::Reverse(x.0));
        Ok(Value::Array(list.into_iter().map(|(_, v)| v).collect()))
    }

    /// Pair back with someone who has messaged you: you compared the check
    /// words on their screen with theirs here and they match.
    pub fn confirm_sender(&mut self, id: &str, name: &str) -> R {
        let k = parse_id(id)?;
        let who = self
            .svc
            .chat()
            .known_keys()
            .find(|c| c.owner_id() == k)
            .map(|c| c.owner.clone())
            .ok_or("They need to message you first (or pair with their code on the People tab).")?;
        self.svc.verify_in_person(&who, now()).map_err(|e| e.to_string())?;
        let name: String = name.trim().chars().take(40).collect();
        if !name.is_empty() {
            self.profile.petnames.insert(hex::encode(k), name);
        }
        self.save();
        Ok(Value::Null)
    }

    pub fn dm_thread(&self, id: &str) -> R {
        let k = parse_id(id)?;
        Ok(Value::Array(self.threads.get(&k).map(|t| t.iter().map(|i| self.item_json(i)).collect()).unwrap_or_default()))
    }

    /// 👍 👎 🖕 (1-3) on a message in a DM (`kind` "dm", `thread` their id)
    /// or a group (`kind` "group", `thread` the group id). The same again
    /// takes it back.
    pub fn react_message(&mut self, kind: &str, thread: &str, message: &str, emoji: u8) -> R {
        if emoji > 3 {
            return Err("unknown reaction".into());
        }
        let me = hex::encode(self.me_id());
        let mid: [u8; 16] = parse_16(message)?;
        let t = now();
        let items = match kind {
            "group" => {
                let g = parse_16(thread)?;
                self.groups.get(&g).map(|m| &m.items)
            }
            _ => self.threads.get(&parse_id(thread)?),
        };
        let current = items.and_then(|v| v.iter().find(|i| i.id == message)).and_then(|i| i.reactions.get(&me).copied()).unwrap_or(0);
        let emoji = if emoji == current { 0 } else { emoji };
        match kind {
            "group" => {
                let g = parse_16(thread)?;
                self.svc.react_group(&g, &mid, emoji, t).map_err(|e| e.to_string())?;
                if let Some(i) = self.groups.get_mut(&g).and_then(|m| m.items.iter_mut().find(|i| i.id == message)) {
                    if emoji == 0 { i.reactions.remove(&me); } else { i.reactions.insert(me, emoji); }
                }
            }
            _ => {
                let k = parse_id(thread)?;
                self.svc.react_dm(&k, &mid, emoji, t).map_err(|e| e.to_string())?;
                if let Some(i) = self.threads.get_mut(&k).and_then(|v| v.iter_mut().find(|i| i.id == message)) {
                    if emoji == 0 { i.reactions.remove(&me); } else { i.reactions.insert(me, emoji); }
                }
            }
        }
        self.save_chat_if_changed();
        Ok(Value::Null)
    }

    pub fn send_dm(&mut self, id: &str, text: &str, media: &[String]) -> R {
        let k = parse_id(id)?;
        let text = text.trim().to_string();
        if text.is_empty() && media.is_empty() {
            return Ok(Value::Null);
        }
        let files = self.take_private(media)?;
        let t = now();
        let mid = if files.is_empty() {
            self.svc.send_dm(&k, &text, vec![], t)
        } else {
            self.svc.send_dm_with_files(&k, &text, &files, t)
        }
        .map_err(chat_err)?;
        let refs = self.keep_sent_files(media, files);
        let item = ChatItem { mine: true, from: self.name_of(&self.me_id()), text, sent_at: t, received_at: None, delivered_at: None, id: hex::encode(mid), machine: false, reactions: Default::default(), media: refs };
        self.threads.entry(k).or_default().push(item);
        self.save_chat_if_changed();
        Ok(Value::Null)
    }

    /// Your own copies of what you just sent, sealed like what you receive.
    fn keep_sent_files(&mut self, picked: &[String], files: Vec<(MediaRef, Vec<u8>)>) -> Vec<MediaRef> {
        for h in picked {
            self.private_attachments.remove(h);
        }
        files
            .into_iter()
            .map(|(m, b)| {
                let _ = crate::chatmedia::put(&self.dir, &self.chat_key, &m.hash, &b);
                m
            })
            .collect()
    }

    pub fn groups(&self) -> R {
        let v: Vec<Value> = self
            .groups
            .iter()
            .map(|(g, m)| {
                let st = self.svc.chat().group_state(g);
                let me = self.me_id();
                json!({
                    "id": hex::encode(g),
                    "name": m.name,
                    "members": st.map(|s| s.members.len()).unwrap_or(0),
                    "in_group": st.is_some(),
                    "closed": st.is_some_and(|s| s.closed),
                    "can_post": st.is_some_and(|s| s.can_post(&me)),
                    "role": st.map(|s| role_of(s, &me)).unwrap_or("none"),
                    "last_at": m.items.last().map(|i| i.sent_at).unwrap_or(0),
                })
            })
            .collect();
        Ok(Value::Array(v))
    }

    /// A line for the conversation saying what changed ("Sam added Dana").
    fn change_line(&self, by: &KeyId, c: &GroupChange) -> String {
        let me = self.me_id();
        let who = |k: &KeyId| if *k == me { "you".to_string() } else { self.post_name(k, None) };
        let by_name = if *by == me { "You".to_string() } else { self.post_name(by, None) };
        match c {
            GroupChange::Added(k) => format!("{by_name} added {}", who(k)),
            GroupChange::Removed(k) => format!("{by_name} removed {}", who(k)),
            GroupChange::Left(k) => {
                if *k == me {
                    "You left the group".into()
                } else {
                    format!("{} left", self.post_name(k, None))
                }
            }
            GroupChange::Renamed(n) => format!("{by_name} renamed the group to \u{201c}{n}\u{201d}"),
            GroupChange::About(a) if a.is_empty() => format!("{by_name} removed the description"),
            GroupChange::About(_) => format!("{by_name} changed the description"),
            GroupChange::AdminOn(k) => format!("{by_name} made {} an admin", who(k)),
            GroupChange::AdminOff(k) => format!("{by_name} removed {} as an admin", who(k)),
            GroupChange::Owner(k) => {
                if *k == me {
                    "You own the group now".into()
                } else {
                    format!("{} owns the group now", self.post_name(k, None))
                }
            }
            GroupChange::OnlyAdminsPost(true) => format!("{by_name} set the group so only admins can send messages"),
            GroupChange::OnlyAdminsPost(false) => format!("{by_name} set the group so everyone can send messages"),
            GroupChange::Closed => format!("{by_name} closed the group"),
        }
    }

    /// Everything about one group for its info panel: name, description,
    /// members with their roles, settings, and what you're allowed to do.
    pub fn group_info(&self, id: &str) -> R {
        let g = parse_16(id)?;
        let meta = self.groups.get(&g).ok_or("No such group.")?;
        let me = self.me_id();
        let Some(st) = self.svc.chat().group_state(&g) else {
            return Ok(json!({ "id": id, "name": meta.name, "in_group": false, "members": [], "role": "none" }));
        };
        let role = role_of(st, &me);
        let mut members: Vec<Value> = st
            .members
            .iter()
            .map(|m| {
                let k = m.sign_pk;
                let t = self.svc.trust_of(&k);
                json!({
                    "id": hex::encode(k),
                    "name": self.post_name(&k, None),
                    "photo": self.photo_of(&k),
                    "role": role_of(st, &k),
                    "me": k == me,
                    "machine": m.kind == KeyKind::Machine,
                    "trusted": t.is_trusted(),
                    "can_message": k != me && self.svc.can_message(&k),
                })
            })
            .collect();
        let rank = |v: &Value| match v["role"].as_str() { Some("owner") => 0, Some("admin") => 1, _ => 2 };
        members.sort_by(|a, b| rank(a).cmp(&rank(b)).then(b["me"].as_bool().cmp(&a["me"].as_bool())).then(a["name"].as_str().cmp(&b["name"].as_str())));
        Ok(json!({
            "id": id,
            "name": st.name,
            "about": st.about,
            "in_group": true,
            "role": role,
            "closed": st.closed,
            "only_admins_post": st.only_admins_post,
            "can_post": st.can_post(&me),
            "can_manage": !st.closed && role != "member",
            "is_owner": !st.closed && role == "owner",
            "members": members,
            "max_members": treeline_chat::client::GROUP_MAX_MEMBERS,
        }))
    }

    /// Owner and admin controls, leaving and deleting, in one place:
    /// - "add" [ids…], "remove" [id], "admin" [id, "on"|"off"], "owner" [id]
    /// - "edit" [name, description], "only_admins" ["on"|"off"], "close" []
    /// - "leave" [] (hands the group on first if you own it)
    /// - "delete" [] (removes a group you're no longer in from this device)
    pub fn group_manage(&mut self, id: &str, action: &str, args: &[String]) -> R {
        let g = parse_16(id)?;
        if !self.groups.contains_key(&g) {
            return Err("No such group.".into());
        }
        let t = now();
        let arg = |i: usize| args.get(i).map(|s| s.as_str()).unwrap_or("");
        let on = |i: usize| matches!(args.get(i).map(|s| s.as_str()), Some("on" | "true" | "1"));
        let act = match action {
            "add" => GroupAction::Add(args.iter().map(|a| parse_id(a)).collect::<Result<_, _>>()?),
            "remove" => GroupAction::Remove(vec![parse_id(arg(0))?]),
            "admin" => GroupAction::Admin(parse_id(arg(0))?, on(1)),
            "owner" => GroupAction::Owner(parse_id(arg(0))?),
            "edit" => {
                let name = arg(0).trim();
                if name.is_empty() {
                    return Err("Give the group a name.".into());
                }
                if name.chars().count() > treeline_chat::client::GROUP_NAME_MAX {
                    return Err(format!("Group names can be up to {} characters.", treeline_chat::client::GROUP_NAME_MAX));
                }
                if arg(1).trim().chars().count() > treeline_chat::client::GROUP_ABOUT_MAX {
                    return Err(format!("Descriptions can be up to {} characters.", treeline_chat::client::GROUP_ABOUT_MAX));
                }
                GroupAction::Edit { name: name.into(), about: arg(1).trim().into() }
            }
            "only_admins" => GroupAction::OnlyAdminsPost(on(0)),
            "close" => GroupAction::Close,
            "leave" => {
                self.svc.leave_group(&g, t).map_err(chat_err)?;
                if let Some(m) = self.groups.get_mut(&g) {
                    m.items.push(system_item("You left the group".into()));
                }
                self.save_chat_if_changed();
                return Ok(Value::Null);
            }
            "delete" => {
                if self.svc.chat().group_state(&g).is_some() {
                    return Err("Leave the group first.".into());
                }
                self.svc.forget_group(&g);
                // Its photos and files are cleared from this device the next
                // time the app starts (nothing refers to them any more).
                self.groups.remove(&g);
                self.save_chat_if_changed();
                return Ok(Value::Null);
            }
            _ => return Err("Unknown group action.".into()),
        };
        let changes = self.svc.group_edit(&g, act, t).map_err(group_err)?;
        let me = self.me_id();
        let lines: Vec<String> = changes.iter().map(|c| self.change_line(&me, c)).collect();
        let new_name = self.svc.chat().group_state(&g).map(|s| s.name.clone());
        if let Some(m) = self.groups.get_mut(&g) {
            if let Some(n) = new_name {
                m.name = n;
            }
            m.items.extend(lines.into_iter().map(system_item));
        }
        self.save_chat_if_changed();
        Ok(Value::Null)
    }

    pub fn create_group(&mut self, name: &str, members: &[String]) -> R {
        let ids: Vec<[u8; 32]> = members.iter().map(|m| parse_id(m)).collect::<Result<_, _>>()?;
        let g = self.svc.create_group(name.trim(), &ids, false, now()).map_err(|e| e.to_string())?;
        self.groups.insert(g, GroupMeta { name: name.trim().into(), items: vec![system_item("You made the group".into())] });
        self.save_chat_if_changed();
        Ok(json!(hex::encode(g)))
    }

    pub fn group_thread(&self, id: &str) -> R {
        let g = parse_16(id)?;
        Ok(Value::Array(self.groups.get(&g).map(|m| m.items.iter().map(|i| self.item_json(i)).collect()).unwrap_or_default()))
    }

    /// Groups you were added to by someone you haven't paired back with:
    /// they wait for Join or Decline.
    pub fn group_invites(&self) -> R {
        Ok(Value::Array(
            self.svc
                .group_invites()
                .into_iter()
                .map(|(g, name, from, members, at)| {
                    json!({ "id": hex::encode(g), "name": name, "from": self.name_of(&from), "from_id": hex::encode(from), "members": members, "at": at })
                })
                .collect(),
        ))
    }

    pub fn accept_group_invite(&mut self, id: &str) -> R {
        let g = parse_16(id)?;
        let acts = self.svc.accept_group_invite(&g, now()).map_err(chat_err)?;
        for a in &acts {
            self.record(a);
        }
        self.save_chat_if_changed();
        Ok(json!(id))
    }

    pub fn decline_group_invite(&mut self, id: &str) -> R {
        let g = parse_16(id)?;
        self.svc.decline_group_invite(&g);
        self.save_chat_if_changed();
        Ok(Value::Null)
    }

    pub fn send_group(&mut self, id: &str, text: &str, media: &[String]) -> R {
        let g = parse_16(id)?;
        if text.trim().is_empty() && media.is_empty() {
            return Ok(Value::Null);
        }
        let files = self.take_private(media)?;
        let t = now();
        let mid = if files.is_empty() {
            self.svc.send_group(&g, text.trim(), vec![], t)
        } else {
            self.svc.send_group_with_files(&g, text.trim(), &files, t)
        }
        .map_err(group_err)?;
        let refs = self.keep_sent_files(media, files);
        let from = self.name_of(&self.me_id());
        if let Some(m) = self.groups.get_mut(&g) {
            m.items.push(ChatItem { mine: true, from, text: text.trim().into(), sent_at: t, received_at: None, delivered_at: None, id: hex::encode(mid), machine: false, reactions: Default::default(), media: refs });
        }
        self.save_chat_if_changed();
        Ok(Value::Null)
    }

    // ---------- Community alerts ----------

    /// One alert as this device sees it. `loud` means show it as a banner and
    /// notify: from someone trusted, or confirmed by people you trust, and
    /// not called a false alarm by them.
    fn alert_json(&self, h: &treeline_core::alerts::HeldAlert) -> Value {
        let node = self.svc.node();
        let a = &h.alert;
        let author = a.author_id();
        let me = self.me_id();
        let trusted_author = node.alert_author_trusted(&author);
        let (confirms, falses) = h.tally(|k| node.trust.trust(k).is_trusted());
        let (all_confirms, all_falses) = h.tally(|_| true);
        let loud = node.alert_trusted(h) && !a.draft.all_clear;
        let muted = self.profile.muted_alerts.contains(&hex::encode(author));
        let my_vote = h.votes.get(&me).map(|(v, _)| v.says).unwrap_or(0);
        json!({
            "id": hex::encode(a.key()),
            "kind": a.draft.kind,
            "kind_name": treeline_core::alerts::KINDS.get(a.draft.kind as usize).copied().unwrap_or("Alert"),
            "area": a.draft.area,
            "text": a.draft.text,
            "at": a.draft.at,
            "first_seen": h.first_seen,
            "expires_at": a.draft.expires_at,
            "all_clear": a.draft.all_clear,
            "updated": a.draft.seq > 0,
            "author": self.name_of(&author),
            "author_id": hex::encode(author),
            "mine": author == me,
            "trusted_author": trusted_author,
            "loud": loud && !muted,
            "muted": muted,
            "confirms": confirms,
            "falses": falses,
            "confirms_all": all_confirms,
            "falses_all": all_falses,
            "my_vote": my_vote,
            "hops": h.hops,
        })
    }

    /// Live alerts, loud ones first, then the newest. Muted people's alerts
    /// are left out unless `with_muted`.
    pub fn alerts(&self, with_muted: bool) -> R {
        let now = now();
        let node = self.svc.node();
        let mut v: Vec<&treeline_core::alerts::HeldAlert> = node.alerts.all().filter(|h| h.alert.draft.expires_at > now).collect();
        v.sort_by_key(|h| (std::cmp::Reverse(node.alert_trusted(h) && !h.alert.draft.all_clear), std::cmp::Reverse(h.alert.draft.at)));
        Ok(Value::Array(
            v.into_iter().map(|h| self.alert_json(h)).filter(|j| with_muted || !j["muted"].as_bool().unwrap_or(false)).collect(),
        ))
    }

    pub fn alert_kinds(&self) -> R {
        Ok(json!(treeline_core::alerts::KINDS))
    }

    /// Step one of sending an alert, or an update or all-clear to one of
    /// yours (`update_of`): checks it and returns what the proof of work
    /// needs. The work itself (half a minute on a phone) happens outside
    /// the session, then [`Session::alert_publish`].
    pub fn alert_prepare(
        &self,
        kind: u8,
        area: &str,
        text: &str,
        hours: u64,
        update_of: Option<&str>,
        all_clear: bool,
    ) -> Result<(treeline_core::identity::PublicIdentity, treeline_core::alerts::AlertDraft, u8), String> {
        let now = now();
        let node = self.svc.node();
        let me = self.me_id();
        let (series, seq, expires_at) = match update_of {
            Some(id) => {
                let key = parse_id(id)?;
                let h = node.alerts.get(&key).ok_or("That alert isn't here any more.")?;
                if h.alert.author_id() != me {
                    return Err("Only the person who sent an alert can update it.".into());
                }
                let exp = if all_clear { (now + 3 * 3600).min(now + treeline_core::alerts::MAX_LIFETIME_SECS) } else { now + hours.clamp(1, 24) * 3600 };
                (h.alert.draft.series, node.alert_next_seq(&key), exp)
            }
            None => (rand::random::<[u8; 16]>(), 0, now + hours.clamp(1, 24) * 3600),
        };
        let d = treeline_core::alerts::AlertDraft {
            series,
            seq,
            kind,
            area: area.trim().to_string(),
            text: text.trim().to_string(),
            at: now,
            expires_at,
            all_clear,
        };
        d.check(now).map_err(post_err)?;
        if seq == 0 {
            // Say so now, rather than after half a minute of work.
            let today = node.alerts.all().filter(|h| h.alert.author_id() == me && h.started.abs_diff(now) < 24 * 3600).count();
            if today >= treeline_core::alerts::PER_PERSON_PER_DAY {
                return Err("You've sent two alerts in the last day, the most anyone can. Update one of them instead.".into());
            }
        }
        Ok((node.identity().public().clone(), d, node.alert_pow_bits()))
    }

    /// Step two: signs and sends a prepared alert once its work is done.
    pub fn alert_publish(&mut self, draft: treeline_core::alerts::AlertDraft, nonce: u64) -> R {
        let a = treeline_core::alerts::Alert::seal(self.svc.node().identity(), draft, nonce).map_err(post_err)?;
        let key = self.svc.publish_alert(a, now()).map_err(post_err)?;
        self.save_carried();
        Ok(json!(hex::encode(key)))
    }

    /// Both steps at once, for tests and anywhere that can wait.
    pub fn send_alert(&mut self, kind: u8, area: &str, text: &str, hours: u64, update_of: Option<&str>, all_clear: bool) -> R {
        let (me, d, bits) = self.alert_prepare(kind, area, text, hours, update_of, all_clear)?;
        let nonce = treeline_core::alerts::mine(&me, &d, bits);
        self.alert_publish(d, nonce)
    }

    /// "confirm" (I see this too), "false" (False alarm) or "none" (take it back).
    pub fn vote_alert(&mut self, id: &str, says: &str) -> R {
        let key = parse_id(id)?;
        let v = match says {
            "confirm" => treeline_core::alerts::VOTE_CONFIRM,
            "false" => treeline_core::alerts::VOTE_FALSE,
            "none" => 0,
            _ => return Err("Unknown vote.".into()),
        };
        self.svc.vote_alert(&key, v, now()).map_err(post_err)?;
        self.save_carried();
        Ok(Value::Null)
    }

    /// Mutes (or unmutes) someone's alerts on this device.
    pub fn mute_alerts_from(&mut self, author: &str, on: bool) -> R {
        let id = hex::encode(parse_id(author)?);
        self.profile.muted_alerts.retain(|x| *x != id);
        if on {
            self.profile.muted_alerts.push(id);
        }
        self.save();
        Ok(Value::Null)
    }

    // ---------- Voices ----------

    pub fn spaces(&self) -> R {
        let v: Vec<Value> = self
            .svc
            .spaces_nearby(now())
            .into_iter()
            .map(|s| {
                json!({
                    "id": hex::encode(s.id),
                    "title": s.title,
                    "host": self.name_of(&s.host),
                    "started_at": s.started_at,
                    "recording": s.recording,
                    "listeners": s.listeners,
                    "speakers": s.speakers.iter().map(|k| self.name_of(k)).collect::<Vec<_>>(),
                    "hops": s.hops,
                    "in_reach": s.in_reach,
                    "bluetooth_only": s.bluetooth_only,
                })
            })
            .collect();
        Ok(Value::Array(v))
    }

    /// The room you're in. `mic` is the app's own microphone state.
    pub fn space_view(&mut self, mic: Value) -> R {
        let Some(st) = self.svc.space_state().cloned() else {
            return Ok(json!({ "in_space": self.svc.in_space().is_some(), "connecting": self.svc.in_space().is_some() }));
        };
        let me = self.me_id();
        let is_host = st.host.sign_pk == me;
        let requests: Vec<Value> = self
            .svc
            .space_requests(now())
            .into_iter()
            .map(|r| json!({ "id": hex::encode(r.who.sign_pk), "name": self.name_of(&r.who.sign_pk), "vouched": r.vouched, "asked_at": r.asked_at }))
            .collect();
        let speakers: Vec<Value> = st
            .speakers
            .iter()
            .map(|s| {
                json!({
                    "id": hex::encode(s.sign_pk),
                    "name": self.name_of(&s.sign_pk),
                    "host": s.sign_pk == st.host.sign_pk,
                    "cohost": st.cohosts.contains(&s.sign_pk),
                    "me": s.sign_pk == me,
                    "figure": self.figure_of(&s.sign_pk),
                })
            })
            .collect();
        Ok(json!({
            "in_space": true,
            "connecting": self.svc.space_depth().is_none() && !is_host,
            // Joining with only Bluetooth links around: it works, but the sound may break up.
            "joining_over_bluetooth": self.svc.space_depth().is_none() && !is_host && !self.svc.has_fast_neighbor(),
            "over_bluetooth": self.svc.space_over_bluetooth(),
            "id": hex::encode(st.id),
            "title": self.svc.space_title(),
            "is_host": is_host,
            "is_speaker": st.speakers.iter().any(|s| s.sign_pk == me),
            "speakers": speakers,
            "auto_approve": st.auto_approve,
            "vouched_only": st.vouched_only,
            "recording": st.recording,
            // Host only: how long the recording is so far.
            "recording_ms": self.svc.space_recording_ms(),
            "requests": requests,
            "depth": self.svc.space_depth(),
            "listeners": self.svc.space_listeners(),
            "reactions": self.reactions.iter().cloned().collect::<Vec<_>>(),
            "comments_on": st.comments && !st.ended,
            "comments": self.comments.iter().cloned().collect::<Vec<_>>(),
            "started_at": st.issued_at,
            "floor": st.floor.map(|f| json!({ "id": hex::encode(f), "name": self.name_of(&f), "me": f == me, "since": st.floor_since })),
            "up_next": st.up_next.iter().map(|k| json!({ "id": hex::encode(k), "name": self.name_of(k), "me": *k == me })).collect::<Vec<_>>(),
            "mic": mic,
        }))
    }

    /// The Space we hosted has ended with recording on: make its video.
    fn make_recording(&mut self, tape: treeline_spaces::tape::Tape, now_ms: u64) {
        let length = tape.length_ms(now_ms);
        let mut people = HashMap::new();
        let keys = tape.stage.iter().flat_map(|m| m.speakers.iter().copied().chain([m.host]));
        for k in keys.collect::<std::collections::HashSet<_>>() {
            let photo = self.svc.profile(&k).and_then(|c| c.photo.clone()).and_then(|m| self.svc.media_for_display(&m));
            let name = self.post_name(&k, None).replace(" (you)", "");
            people.insert(k, treeline_video::spacerec::Person { name, photo });
        }
        let look = treeline_video::spacerec::Look::theme(&self.profile.theme);
        self.recording = Some(crate::recordings::RecordingJob::start(&self.dir, tape, length, people, look, self.utc_offset_s));
    }

    /// The recording being made, or just made (for the Voices tab).
    pub fn recording_status(&self) -> Value {
        self.recording.as_ref().map(|j| j.json()).unwrap_or(Value::Null)
    }

    /// Finished recordings waiting for the app to save them (path, file name).
    pub fn pending_recordings(&self) -> Vec<(PathBuf, String)> {
        crate::recordings::pending(&self.dir)
    }

    /// The app has saved this recording where the person can see it.
    pub fn recording_saved(&mut self, path: &std::path::Path) -> bool {
        crate::recordings::saved(&self.dir, path)
    }

    /// Adds a comment to the live Space's list (skips people you've hidden).
    fn add_comment(&mut self, who: &[u8; 32], text: &str, at: u64) {
        let id = hex::encode(who);
        if self.profile.hidden.contains(&id) {
            return;
        }
        let me = *who == self.me_id();
        let v = json!({
            "id": id, "name": self.post_name(who, None), "me": me, "text": text, "at": at,
            "badges": self.badges_of(who),
            "trusted": me || self.svc.node().trust.trust(who).is_trusted(),
        });
        // In time order (they can arrive a little out of order over the mesh).
        let pos = self.comments.iter().position(|c| c["at"].as_u64().unwrap_or(0) > at).unwrap_or(self.comments.len());
        self.comments.insert(pos, v);
        while self.comments.len() > MAX_SPACE_COMMENTS {
            self.comments.pop_front();
        }
    }

    /// A public comment in the Space you're in (or hosting).
    pub fn space_comment(&mut self, text: &str) -> R {
        let a = self.svc.comment(text, now()).map_err(space_err)?;
        if let Activity::SpaceComment { who, text, at, .. } = &a {
            self.add_comment(who, text, *at);
        }
        Ok(Value::Null)
    }

    pub fn start_space(&mut self, title: &str, recording: bool) -> R {
        self.reactions.clear();
        self.comments.clear();
        let id = self.svc.start_space(title.trim(), recording, now_ms()).map_err(space_err)?;
        Ok(json!(hex::encode(id)))
    }

    pub fn join_space(&mut self, id: &str) -> R {
        self.comments.clear();
        let s = parse_16(id)?;
        self.reactions.clear();
        self.svc.join_space(&s, now_ms()).map_err(space_err)?;
        Ok(Value::Null)
    }

    /// Everything in a room except the microphone (see each app's sound).
    pub fn space_action(&mut self, action: &str, who: Option<&str>, on: Option<bool>, emoji: Option<u8>) -> R {
        let t = now();
        let who = who.map(parse_id).transpose()?;
        let need = || who.ok_or_else(|| "who?".to_string());
        let r = match action {
            "leave" => {
                self.comments.clear();
                self.svc.leave_space();
                Ok(())
            }
            "end" => {
                self.comments.clear();
                self.svc.end_space(t)
            }
            "hand" => self.svc.raise_hand(t),
            "lower" => self.svc.lower_hand(t),
            "react" => self.svc.react(emoji.unwrap_or(0).min(REACTIONS.len() as u8 - 1), t),
            "approve" => self.svc.approve_speaker(&need()?, t),
            "decline" => {
                self.svc.decline_speaker(&need()?);
                Ok(())
            }
            "audience" => self.svc.move_to_audience(&need()?, t),
            "auto" => self.svc.set_auto_approve(on.unwrap_or(false), t),
            "vouched_only" => self.svc.set_vouched_only(on.unwrap_or(true), t),
            "record" => self.svc.set_recording(on.unwrap_or(false), t),
            "comments" => self.svc.set_comments(on.unwrap_or(true), t),
            "ack" => {
                self.svc.acknowledge_recording();
                Ok(())
            }
            "close_mic" => self.svc.close_mic(&need()?, t),
            _ => return Err("unknown action".into()),
        };
        r.map_err(space_err)?;
        Ok(Value::Null)
    }
}
