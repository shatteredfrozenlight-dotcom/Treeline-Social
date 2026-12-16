//! Spaces on the mesh.
//!
//! - **Finding Spaces:** announcements gossip over every link, Bluetooth
//!   included, up to 7 hops, so the Voices tab shows Spaces nearby, and which
//!   ones are close enough to hear.
//! - **Joining:** a listener asks its fast neighbours (Wi-Fi Direct or WLAN)
//!   "can I listen through you?". The first member to answer becomes its
//!   parent. Members accept only while they're fewer than 3 hops from the
//!   host, which keeps the delay conversational.
//! - **The tree:** the host's room state flows down it, raised hands flow up
//!   to the host, and audio and reactions flow everywhere in it. Every device
//!   checks every signature itself.
//! - **Healing:** if a parent leaves or goes out of range, its listeners find
//!   another member and carry on.

use std::collections::{HashMap, HashSet};

use treeline_core::identity::KeyId;
use treeline_spaces::SpaceError;
use treeline_spaces::host::{HandOutcome, Request, SpaceHost};
use treeline_spaces::jitter::Playout;
use treeline_spaces::listener::SpaceListener;
use treeline_spaces::protocol::{
    Announce, AudioPacket, COMMENT_MIN_GAP_SECS, Comment, FloorRequest, HandRaise, MAX_AUDIO_HOPS, REACTIONS,
    Reaction, RoomState,
    Signed, SpaceId,
};

use super::{Activity, Frame, NeighborId, Service, TransportKind};

const ANNOUNCE_HOPS: u8 = 7;
const ANNOUNCE_EVERY_MS: u64 = 30_000;
const COUNT_EVERY_MS: u64 = 10_000;
const REJOIN_EVERY_MS: u64 = 3_000;
/// Announcements not refreshed for this long are considered over.
const ANNOUNCE_STALE_SECS: u64 = 120;
/// Most listeners one device feeds over Bluetooth (each takes ~10 KB/s).
const MAX_BLUETOOTH_CHILDREN: usize = 2;

pub(super) struct Heard {
    announce: Signed<Announce>,
    from: NeighborId,
    hops: u8,
    at: u64,
}

pub(super) struct Joined {
    listener: SpaceListener,
    parent: Option<NeighborId>,
    depth: u8,
    children: HashMap<NeighborId, u32>,
    /// Children we can only reach over Bluetooth.
    slow_children: HashSet<NeighborId>,
    /// Our way in is Bluetooth only (so we don't feed others over Bluetooth).
    slow: bool,
    joining: bool,
    last_join_try: u64,
    last_count: u64,
}

#[derive(Default)]
pub(super) struct SpaceLink {
    heard: HashMap<SpaceId, Heard>,
    hosting: Option<SpaceHost>,
    joined: Option<Joined>,
    last_announce: u64,
    seen_reactions: HashSet<[u8; 32]>,
    /// When each person last reacted (a few a second at most, so one
    /// listener can't flood the whole room).
    last_reaction: HashMap<KeyId, (u64, u8)>,
    seen_comments: HashSet<[u8; 32]>,
    /// When each person last commented (one comment every few seconds).
    last_comment: HashMap<KeyId, u64>,
    /// Spaces we've already said "ended" about (state and announcement both carry it).
    ended: HashSet<SpaceId>,
    /// Host only, while recording is (or was) on: the recording so far.
    tape: Option<Tape>,
    /// A finished recording waiting for the app to turn it into a video.
    finished_tape: Option<Tape>,
    /// Latest time seen (ms), for things that only get seconds.
    clock_ms: u64,
}

/// A Space for the Voices tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NearbySpace {
    pub id: SpaceId,
    pub title: String,
    pub host: KeyId,
    pub started_at: u64,
    pub recording: bool,
    pub speakers: Vec<KeyId>,
    pub listeners: u32,
    /// How many devices the announcement passed through.
    pub hops: u8,
    /// Whoever told us about it is still a neighbour: "Listen" works.
    pub in_reach: bool,
    /// Only over Bluetooth: you can listen, but the sound may break up.
    pub bluetooth_only: bool,
}

use treeline_spaces::tape::Tape;

fn digest(b: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(b).into()
}

impl Service {
    // ---------- Finding ----------

    pub fn spaces_nearby(&self, now: u64) -> Vec<NearbySpace> {
        let mut v: Vec<NearbySpace> = self
            .spaces
            .heard
            .values()
            .filter(|h| !h.announce.body.ended && now.saturating_sub(h.at) < ANNOUNCE_STALE_SECS)
            .map(|h| {
                let a = &h.announce.body;
                NearbySpace {
                    id: a.id,
                    title: a.title.clone(),
                    host: a.host.sign_pk,
                    started_at: a.started_at,
                    recording: a.recording,
                    speakers: a.speakers.clone(),
                    listeners: a.listeners,
                    hops: h.hops,
                    in_reach: self.links.neighbors().any(|n| *n == h.from),
                    bluetooth_only: !self.links.has_fast_route(&h.from),
                }
            })
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.started_at));
        v
    }

    /// Whether we're listening over Bluetooth (sound may break up).
    pub fn space_over_bluetooth(&self) -> bool {
        self.spaces
            .joined
            .as_ref()
            .is_some_and(|j| !j.joining && j.slow)
    }

    /// About how many people are listening to the Space we're in.
    pub fn space_listeners(&self) -> Option<u32> {
        let j = self.spaces.joined.as_ref()?;
        if self.spaces.hosting.is_some() {
            return Some(j.children.values().sum());
        }
        self.spaces
            .heard
            .get(&j.listener.id())
            .map(|h| h.announce.body.listeners)
    }

    // ---------- Hosting ----------

    /// Starts a public Space and announces it to everyone nearby.
    pub fn start_space(
        &mut self,
        title: &str,
        recording: bool,
        now_ms: u64,
    ) -> Result<SpaceId, SpaceError> {
        if self.spaces.joined.is_some() {
            return Err(SpaceError::Invalid("already in a Space"));
        }
        let identity = self.node.identity();
        let (mut host, state) = SpaceHost::start(identity, title, recording, now_ms / 1_000)?;
        let ann = host.announce(identity)?;
        let mut listener = SpaceListener::join(identity.public(), ann.clone())?;
        listener.apply_state(state)?;
        if recording {
            listener.acknowledge_recording(); // the host turned it on
        }
        let id = host.id();
        self.spaces.clock_ms = self.spaces.clock_ms.max(now_ms);
        self.spaces.finished_tape = None;
        self.spaces.tape = recording.then(|| {
            let mut t = Tape::new(title, now_ms);
            if let Some(s) = listener.state() {
                t.stage(s, now_ms);
            }
            t
        });
        self.spaces.hosting = Some(host);
        self.spaces.joined = Some(Joined {
            listener,
            parent: None,
            depth: 0,
            children: HashMap::new(),
            slow_children: HashSet::new(),
            slow: false,
            joining: false,
            last_join_try: 0,
            last_count: 0,
        });
        self.spaces.last_announce = now_ms;
        if let Ok(data) = ann.encode() {
            self.links
                .broadcast(&Frame::SpaceAnnounce { hops: 0, data }, None);
        }
        Ok(id)
    }

    fn host_do(
        &mut self,
        now: u64,
        f: impl FnOnce(
            &mut SpaceHost,
            &treeline_core::identity::Identity,
            u64,
        ) -> Result<Signed<RoomState>, SpaceError>,
    ) -> Result<(), SpaceError> {
        let host = self.spaces.hosting.as_mut().ok_or(SpaceError::NotHost)?;
        let s = f(host, self.node.identity(), now)?;
        let mut sink = Vec::new();
        self.push_state(s, &mut sink);
        Ok(())
    }

    pub fn approve_speaker(&mut self, who: &KeyId, now: u64) -> Result<(), SpaceError> {
        self.host_do(now, |h, id, t| h.approve(id, who, t))
    }

    pub fn decline_speaker(&mut self, who: &KeyId) -> bool {
        self.spaces.hosting.as_mut().is_some_and(|h| h.decline(who))
    }

    pub fn move_to_audience(&mut self, who: &KeyId, now: u64) -> Result<(), SpaceError> {
        self.host_do(now, |h, id, t| h.move_to_audience(id, who, t))
    }

    pub fn make_cohost(&mut self, who: &KeyId, now: u64) -> Result<(), SpaceError> {
        self.host_do(now, |h, id, t| h.make_cohost(id, who, t))
    }

    pub fn set_auto_approve(&mut self, on: bool, now: u64) -> Result<(), SpaceError> {
        self.host_do(now, |h, id, t| h.set_auto_approve(id, on, t))
    }

    /// Host: audience comments on or off.
    pub fn set_comments(&mut self, on: bool, now: u64) -> Result<(), SpaceError> {
        self.host_do(now, |h, id, t| h.set_comments(id, on, t))
    }

    /// The Space you're in (or hosting) takes comments right now.
    pub fn space_comments_on(&self) -> bool {
        if let Some(h) = &self.spaces.hosting {
            return h.state().comments && !h.state().ended;
        }
        self.spaces.joined.as_ref().is_some_and(|j| j.listener.comments_on())
    }

    /// Posts a public comment in the Space you're in (or hosting). Returns
    /// it as an activity too, so it shows on your own screen.
    pub fn comment(&mut self, text: &str, now: u64) -> Result<Activity, SpaceError> {
        let c = if let Some(h) = &self.spaces.hosting {
            h.comment(self.node.identity(), text, now)?
        } else {
            let j = self.spaces.joined.as_ref().ok_or(SpaceError::NoState)?;
            j.listener.comment(self.node.identity(), text, now)?
        };
        let me = self.node.id();
        if self.spaces.last_comment.get(&me).is_some_and(|t| now < t + COMMENT_MIN_GAP_SECS) {
            return Err(SpaceError::Invalid("slow down: one comment every few seconds"));
        }
        self.spaces.last_comment.insert(me, now);
        let bytes = c.encode()?;
        self.spaces.seen_comments.insert(digest(&bytes));
        self.tree_send(&Frame::SpaceComment(bytes), None, false);
        Ok(Activity::SpaceComment { id: c.body.space, who: me, text: c.body.text, at: c.body.at })
    }

    pub fn set_vouched_only(&mut self, on: bool, now: u64) -> Result<(), SpaceError> {
        self.host_do(now, |h, id, t| h.set_vouched_only(id, on, t))
    }

    pub fn set_recording(&mut self, on: bool, now: u64) -> Result<(), SpaceError> {
        self.host_do(now, |h, id, t| h.set_recording(id, on, t))?;
        if on && let Some(j) = self.spaces.joined.as_mut() {
            j.listener.acknowledge_recording();
        }
        let ms = self.spaces.clock_ms.max(now * 1_000);
        match (&mut self.spaces.tape, on) {
            (Some(t), true) => t.resume(ms),
            (Some(t), false) => t.pause(ms),
            (None, true) => {
                let title = self.space_title().unwrap_or_default().to_string();
                let mut t = Tape::new(&title, ms);
                if let Some(s) = self.space_state() {
                    t.stage(s, ms);
                }
                self.spaces.tape = Some(t);
            }
            (None, false) => {}
        }
        Ok(())
    }

    /// Host: requests to speak, oldest first.
    pub fn space_requests(&mut self, now: u64) -> Vec<Request> {
        self.spaces
            .hosting
            .as_mut()
            .map(|h| h.requests(now).to_vec())
            .unwrap_or_default()
    }

    pub fn end_space(&mut self, now: u64) -> Result<(), SpaceError> {
        let host = self.spaces.hosting.as_mut().ok_or(SpaceError::NotHost)?;
        let (s, ann) = host.end(self.node.identity(), now)?;
        let mut sink = Vec::new();
        self.push_state(s, &mut sink);
        if let Ok(data) = ann.encode() {
            self.links
                .broadcast(&Frame::SpaceAnnounce { hops: 0, data }, None);
        }
        self.spaces.hosting = None;
        self.spaces.joined = None;
        self.finish_tape();
        Ok(())
    }

    fn finish_tape(&mut self) {
        // Even an empty one: the host is told nothing was said, rather than
        // left wondering where the video is.
        if let Some(mut t) = self.spaces.tape.take() {
            t.pause(self.spaces.clock_ms);
            self.spaces.finished_tape = Some(t);
        }
    }

    /// Host: the Space's recording, once it has ended (taken once).
    pub fn take_space_recording(&mut self) -> Option<Tape> {
        self.spaces.finished_tape.take()
    }

    /// Host: how long the recording is so far (None when not recording).
    pub fn space_recording_ms(&self) -> Option<u64> {
        self.spaces.tape.as_ref().filter(|t| t.is_on()).map(|t| t.length_ms(self.spaces.clock_ms))
    }

    // ---------- Listening and speaking ----------

    /// Joins a Space heard nearby. Needs a fast link towards someone in it.
    pub fn join_space(&mut self, id: &SpaceId, now_ms: u64) -> Result<(), SpaceError> {
        if self.spaces.joined.is_some() {
            return Err(SpaceError::Invalid("already in a Space"));
        }
        let heard = self
            .spaces
            .heard
            .get(id)
            .ok_or(SpaceError::Invalid("not heard nearby"))?;
        let listener = SpaceListener::join(self.node.identity().public(), heard.announce.clone())?;
        self.spaces.joined = Some(Joined {
            listener,
            parent: None,
            depth: 0,
            children: HashMap::new(),
            slow_children: HashSet::new(),
            slow: false,
            joining: true,
            last_join_try: 0,
            last_count: 0,
        });
        self.try_join(now_ms);
        Ok(())
    }

    fn try_join(&mut self, now_ms: u64) {
        let Some(j) = self.spaces.joined.as_mut() else {
            return;
        };
        if !j.joining {
            return;
        }
        j.last_join_try = now_ms;
        let space = j.listener.id();
        // Ask over Wi-Fi first. Only if nobody is reachable that way, ask the
        // people right next to us over Bluetooth.
        let all: Vec<NeighborId> = self.links.neighbors().copied().collect();
        let fast: Vec<NeighborId> = all
            .iter()
            .copied()
            .filter(|n| self.links.has_fast_route(n))
            .collect();
        let ask = if fast.is_empty() { all } else { fast };
        for n in ask {
            let _ = self.links.send(&n, &Frame::SpaceJoin { space }, false);
        }
    }

    pub fn leave_space(&mut self) {
        if self.spaces.hosting.is_some() {
            return; // the host ends the Space instead
        }
        if let Some(j) = self.spaces.joined.take() {
            let space = j.listener.id();
            let targets: Vec<NeighborId> = j
                .parent
                .into_iter()
                .chain(j.children.keys().copied())
                .collect();
            for n in targets {
                let _ = self.links.send(&n, &Frame::SpaceLeave { space }, false);
            }
        }
    }

    pub fn space_state(&self) -> Option<&RoomState> {
        self.spaces.joined.as_ref().and_then(|j| j.listener.state())
    }

    /// Hops from the host while connected; `None` while looking for a way in.
    pub fn space_depth(&self) -> Option<u8> {
        self.spaces
            .joined
            .as_ref()
            .filter(|j| !j.joining)
            .map(|j| j.depth)
    }

    /// Title of the Space we're in (hosting or listening).
    pub fn space_title(&self) -> Option<&str> {
        self.spaces.joined.as_ref().map(|j| j.listener.title())
    }

    pub fn in_space(&self) -> Option<SpaceId> {
        self.spaces.joined.as_ref().map(|j| j.listener.id())
    }

    fn tree_send(&mut self, frame: &Frame, except: Option<&NeighborId>, fast: bool) {
        let Some(j) = self.spaces.joined.as_ref() else {
            return;
        };
        let targets: Vec<NeighborId> = j
            .parent
            .into_iter()
            .chain(j.children.keys().copied())
            .filter(|n| Some(n) != except)
            .collect();
        for n in targets {
            if fast {
                let _ = self.links.send_live(&n, frame);
            } else {
                let _ = self.links.send(&n, frame, false);
            }
        }
    }

    fn send_up(&mut self, frame: &Frame) {
        if let Some(p) = self.spaces.joined.as_ref().and_then(|j| j.parent) {
            let _ = self.links.send(&p, frame, false);
        }
    }

    pub fn raise_hand(&mut self, now: u64) -> Result<(), SpaceError> {
        let j = self.spaces.joined.as_ref().ok_or(SpaceError::NoState)?;
        let hand = j.listener.raise_hand(self.node.identity(), now)?;
        self.send_up(&Frame::SpaceHand(hand.encode()?));
        Ok(())
    }

    pub fn lower_hand(&mut self, now: u64) -> Result<(), SpaceError> {
        let j = self.spaces.joined.as_ref().ok_or(SpaceError::NoState)?;
        let hand = j.listener.lower_hand(self.node.identity(), now)?;
        self.send_up(&Frame::SpaceHand(hand.encode()?));
        Ok(())
    }

    /// Opens your mic: takes the floor if it's free, or joins the "up next"
    /// line if someone is talking. Only speakers on stage can ask.
    pub fn request_floor(&mut self, now: u64) -> Result<(), SpaceError> {
        let j = self.spaces.joined.as_ref().ok_or(SpaceError::NoState)?;
        let req = j.listener.request_floor(self.node.identity(), now)?;
        self.floor_to_host(req, now)
    }

    /// Closes your mic (passing the floor on), or leaves the line.
    pub fn release_floor(&mut self, now: u64) -> Result<(), SpaceError> {
        let j = self.spaces.joined.as_ref().ok_or(SpaceError::NoState)?;
        let req = j.listener.release_floor(self.node.identity(), now)?;
        self.floor_to_host(req, now)
    }

    fn floor_to_host(&mut self, req: Signed<FloorRequest>, now: u64) -> Result<(), SpaceError> {
        if let Some(host) = self.spaces.hosting.as_mut() {
            if let Some(s) = host.handle_floor(self.node.identity(), &req, now)? {
                let mut sink = Vec::new();
                self.push_state(s, &mut sink);
            }
        } else {
            self.send_up(&Frame::SpaceFloor(req.encode()?));
        }
        Ok(())
    }

    /// Host: closes someone's mic (takes the floor or their place in line).
    pub fn close_mic(&mut self, who: &KeyId, now: u64) -> Result<(), SpaceError> {
        self.host_do(now, |h, id, t| h.close_mic(id, who, t))
    }

    /// Recording is on and you haven't OK'd it: the mic can't send yet.
    pub fn space_needs_recording_ok(&self) -> bool {
        self.spaces
            .joined
            .as_ref()
            .is_some_and(|j| j.listener.needs_recording_ok())
    }

    /// Who has the floor right now.
    pub fn space_floor(&self) -> Option<KeyId> {
        self.spaces.joined.as_ref().and_then(|j| j.listener.floor())
    }

    /// Whether this device holds the floor (its mic may send).
    pub fn has_floor(&self) -> bool {
        self.spaces
            .joined
            .as_ref()
            .is_some_and(|j| j.listener.has_floor())
    }

    /// Place in the "up next" line (0 = next), if waiting.
    pub fn place_in_line(&self) -> Option<usize> {
        self.spaces
            .joined
            .as_ref()
            .and_then(|j| j.listener.place_in_line())
    }

    pub fn react(&mut self, emoji: u8, now: u64) -> Result<(), SpaceError> {
        let j = self.spaces.joined.as_ref().ok_or(SpaceError::NoState)?;
        let me = self.node.id();
        let (sec, n) = self.spaces.last_reaction.get(&me).copied().unwrap_or((0, 0));
        if sec == now && n >= 3 {
            return Ok(()); // others would drop it anyway
        }
        let r = j.listener.react(self.node.identity(), emoji, now)?;
        let bytes = r.encode()?;
        self.spaces.last_reaction.insert(me, if sec == now { (now, n + 1) } else { (now, 1) });
        self.spaces.seen_reactions.insert(digest(&bytes));
        self.tree_send(&Frame::SpaceReaction(bytes), None, false);
        Ok(())
    }

    /// The speaker saw the "Recorded by the host" notice.
    pub fn acknowledge_recording(&mut self) {
        if let Some(j) = self.spaces.joined.as_mut() {
            j.listener.acknowledge_recording();
        }
    }

    /// Sends freshly encoded Opus frames (usually one 20 ms frame per call).
    pub fn speak(&mut self, frames: Vec<Vec<u8>>, now_ms: u64) -> Result<(), SpaceError> {
        self.spaces.clock_ms = self.spaces.clock_ms.max(now_ms);
        let j = self.spaces.joined.as_mut().ok_or(SpaceError::NoState)?;
        let pkt = j.listener.speak(self.node.identity(), frames, now_ms)?;
        if let Some(h) = self.spaces.hosting.as_mut() {
            h.heard_audio(&self.node.id(), now_ms / 1_000);
        }
        if let Some(t) = self.spaces.tape.as_mut() {
            let a = &pkt.audio.body;
            t.audio(a.speaker, a.session, a.ts_ms, &a.frames, now_ms);
        }
        self.tree_send(&Frame::SpaceAudio(pkt.encode()?), None, true);
        Ok(())
    }

    /// What to play now: Opus frames (or gaps to conceal), per speaker.
    pub fn space_playout(&mut self, now_ms: u64) -> Vec<(KeyId, Playout)> {
        self.spaces
            .joined
            .as_mut()
            .map(|j| j.listener.playout(now_ms))
            .unwrap_or_default()
    }

    // ---------- Plumbing ----------

    fn push_state(&mut self, s: Signed<RoomState>, out: &mut Vec<Activity>) {
        let Some(j) = self.spaces.joined.as_mut() else {
            return;
        };
        let id = j.listener.id();
        if let Ok(change) = j.listener.apply_state(s.clone()) {
            let ended = change.ended;
            if let Some(t) = self.spaces.tape.as_mut() {
                t.stage(&s.body, self.spaces.clock_ms);
            }
            out.push(Activity::SpaceChanged { id, change });
            if let Ok(bytes) = s.encode() {
                let children: Vec<NeighborId> = j.children.keys().copied().collect();
                for c in children {
                    let _ = self
                        .links
                        .send(&c, &Frame::SpaceState(bytes.clone()), false);
                }
            }
            if ended {
                if self.spaces.ended.insert(id) {
                    out.push(Activity::SpaceEnded { id });
                }
                self.spaces.joined = None;
                self.spaces.hosting = None;
                self.finish_tape();
            }
        }
    }

    pub(super) fn space_neighbor_up(&mut self, n: &NeighborId) {
        let frames: Vec<Frame> = self
            .spaces
            .heard
            .values()
            .filter(|h| !h.announce.body.ended && h.hops < ANNOUNCE_HOPS)
            .filter_map(|h| {
                h.announce.encode().ok().map(|data| Frame::SpaceAnnounce {
                    hops: h.hops + 1,
                    data,
                })
            })
            .collect();
        for f in frames {
            let _ = self.links.send(n, &f, false);
        }
        if let Some(host) = self.spaces.hosting.as_mut()
            && let Ok(a) = host.announce(self.node.identity())
            && let Ok(data) = a.encode()
        {
            let _ = self
                .links
                .send(n, &Frame::SpaceAnnounce { hops: 0, data }, false);
        }
    }

    pub(super) fn space_neighbor_down(&mut self, n: &NeighborId) {
        let Some(j) = self.spaces.joined.as_mut() else {
            return;
        };
        j.children.remove(n);
        j.slow_children.remove(n);
        if j.parent == Some(*n) {
            j.parent = None;
            j.joining = true; // find another way in
            j.last_join_try = 0;
        }
    }

    pub(super) fn space_frame(
        &mut self,
        from: NeighborId,
        via: TransportKind,
        frame: Frame,
        now_ms: u64,
        out: &mut Vec<Activity>,
    ) {
        let now = now_ms / 1_000;
        self.spaces.clock_ms = self.spaces.clock_ms.max(now_ms);
        match frame {
            Frame::SpaceAnnounce { hops, data } => {
                let Ok(a) = Signed::<Announce>::decode(&data) else {
                    return;
                };
                if a.verify().is_err() || a.body.host.sign_pk == self.node.id() {
                    return;
                }
                let id = a.body.id;
                let newer = self
                    .spaces
                    .heard
                    .get(&id)
                    .is_none_or(|h| a.body.seq > h.announce.body.seq);
                if !newer {
                    return;
                }
                let first = !self.spaces.heard.contains_key(&id);
                if a.body.ended {
                    if !first && self.spaces.ended.insert(id) {
                        out.push(Activity::SpaceEnded { id });
                    }
                    if self
                        .spaces
                        .joined
                        .as_ref()
                        .is_some_and(|j| j.listener.id() == id)
                    {
                        self.spaces.joined = None; // the host is gone
                    }
                } else if first {
                    out.push(Activity::SpaceFound {
                        id,
                        title: a.body.title.clone(),
                        host: a.body.host.sign_pk,
                        recording: a.body.recording,
                    });
                }
                self.spaces.heard.insert(
                    id,
                    Heard {
                        announce: a,
                        from,
                        hops,
                        at: now,
                    },
                );
                if hops < ANNOUNCE_HOPS {
                    self.links.broadcast(
                        &Frame::SpaceAnnounce {
                            hops: hops + 1,
                            data,
                        },
                        Some(&from),
                    );
                }
            }
            Frame::SpaceJoin { space } => {
                let Some(j) = self.spaces.joined.as_mut() else {
                    return;
                };
                if j.listener.id() != space
                    || j.joining
                    || j.depth >= MAX_AUDIO_HOPS
                    || j.parent == Some(from)
                {
                    return;
                }
                // Over Bluetooth: only straight from someone on a Wi-Fi-speed
                // way in (no Bluetooth chains), and only a couple of people.
                let slow = !via.is_fast() && !self.links.has_fast_route(&from);
                if slow
                    && (j.slow
                        || (j.slow_children.len() >= MAX_BLUETOOTH_CHILDREN
                            && !j.slow_children.contains(&from)))
                {
                    return;
                }
                let depth = j.depth + 1;
                let state = j.listener.signed_state().cloned();
                j.children.entry(from).or_insert(1);
                if slow {
                    j.slow_children.insert(from);
                }
                let _ = self
                    .links
                    .send(&from, &Frame::SpaceJoined { space, depth }, false);
                if let Some(s) = state
                    && let Ok(b) = s.encode()
                {
                    let _ = self.links.send(&from, &Frame::SpaceState(b), false);
                }
            }
            Frame::SpaceJoined { space, depth } => {
                let Some(j) = self.spaces.joined.as_mut() else {
                    return;
                };
                if j.listener.id() != space {
                    return;
                }
                if !j.joining {
                    // Someone else answered first: politely decline this one.
                    if j.parent != Some(from) {
                        let _ = self.links.send(&from, &Frame::SpaceLeave { space }, false);
                    }
                    return;
                }
                j.parent = Some(from);
                j.depth = depth;
                j.joining = false;
                j.slow = !self.links.has_fast_route(&from);
                out.push(Activity::SpaceJoined { id: space, depth });
            }
            Frame::SpaceLeave { space } => {
                let Some(j) = self.spaces.joined.as_mut() else {
                    return;
                };
                if j.listener.id() != space {
                    return;
                }
                j.children.remove(&from);
                j.slow_children.remove(&from);
                if j.parent == Some(from) {
                    j.parent = None;
                    j.joining = true;
                    j.last_join_try = 0;
                }
            }
            Frame::SpaceState(bytes) => {
                let Ok(s) = Signed::<RoomState>::decode(&bytes) else {
                    return;
                };
                let from_parent = self
                    .spaces
                    .joined
                    .as_ref()
                    .is_some_and(|j| j.parent == Some(from));
                if from_parent {
                    self.push_state(s, out);
                }
            }
            Frame::SpaceHand(bytes) => {
                let Ok(hand) = Signed::<HandRaise>::decode(&bytes) else {
                    return;
                };
                let is_child = self
                    .spaces
                    .joined
                    .as_ref()
                    .is_some_and(|j| j.children.contains_key(&from));
                if !is_child || hand.verify().is_err() {
                    return;
                }
                if let Some(host) = self.spaces.hosting.as_mut() {
                    let who = hand.body.who.sign_pk;
                    let vouched = self.node.trust.trust(&who).is_trusted();
                    let id = host.id();
                    match host.handle_hand(self.node.identity(), &hand, vouched, now) {
                        Ok(HandOutcome::Approved(s)) => self.push_state(s, out),
                        Ok(HandOutcome::Queued) => {
                            out.push(Activity::HandRaised { id, who, vouched })
                        }
                        _ => {}
                    }
                } else {
                    self.send_up(&Frame::SpaceHand(bytes));
                }
            }
            Frame::SpaceFloor(bytes) => {
                let Ok(req) = Signed::<FloorRequest>::decode(&bytes) else {
                    return;
                };
                let is_child = self
                    .spaces
                    .joined
                    .as_ref()
                    .is_some_and(|j| j.children.contains_key(&from));
                if !is_child || req.verify().is_err() {
                    return;
                }
                if let Some(host) = self.spaces.hosting.as_mut() {
                    if let Ok(Some(s)) = host.handle_floor(self.node.identity(), &req, now) {
                        self.push_state(s, out);
                    }
                } else {
                    self.send_up(&Frame::SpaceFloor(bytes));
                }
            }
            Frame::SpaceReaction(bytes) => {
                let Ok(r) = Signed::<Reaction>::decode(&bytes) else {
                    return;
                };
                let Some(j) = self.spaces.joined.as_ref() else {
                    return;
                };
                let now = now_ms / 1000;
                let who = r.body.who.sign_pk;
                // Fresh (no replaying old ones later), and at most 3 a second each.
                let (sec, n) = self.spaces.last_reaction.get(&who).copied().unwrap_or((0, 0));
                if r.body.space != j.listener.id()
                    || r.body.at > now + 60
                    || r.body.at.saturating_add(60) < now
                    || (sec == now && n >= 3)
                    || self.spaces.seen_reactions.contains(&digest(&bytes))
                    || r.verify().is_err()
                {
                    return;
                }
                self.spaces.seen_reactions.insert(digest(&bytes));
                if self.spaces.last_reaction.len() > 10_000 {
                    self.spaces.last_reaction.clear();
                }
                self.spaces.last_reaction.insert(who, if sec == now { (now, n + 1) } else { (now, 1) });
                if self.spaces.seen_reactions.len() > 10_000 {
                    self.spaces.seen_reactions.clear();
                }
                out.push(Activity::SpaceReaction {
                    id: r.body.space,
                    who: r.body.who.sign_pk,
                    emoji: REACTIONS[r.body.emoji as usize],
                });
                self.tree_send(&Frame::SpaceReaction(bytes), Some(&from), false);
            }
            Frame::SpaceComment(bytes) => {
                let Ok(c) = Signed::<Comment>::decode(&bytes) else {
                    return;
                };
                let space = match (&self.spaces.hosting, &self.spaces.joined) {
                    (Some(h), _) => h.id(),
                    (None, Some(j)) => j.listener.id(),
                    _ => return,
                };
                let now = now_ms / 1000;
                let who = c.body.who.sign_pk;
                // Only while the host has comments on; signed, plain text,
                // not from the far future or long ago; each person at most
                // one every few seconds; each comment once.
                if c.body.space != space
                    || !self.space_comments_on()
                    || c.body.at > now + 60
                    || c.body.at + 600 < now
                    || self.spaces.last_comment.get(&who).is_some_and(|t| c.body.at < t + COMMENT_MIN_GAP_SECS)
                    || self.spaces.seen_comments.contains(&digest(&bytes))
                    || c.verify().is_err()
                {
                    return;
                }
                self.spaces.seen_comments.insert(digest(&bytes));
                if self.spaces.last_comment.len() > 10_000 {
                    self.spaces.last_comment.clear();
                }
                self.spaces.last_comment.insert(who, c.body.at);
                if self.spaces.seen_comments.len() > 10_000 {
                    self.spaces.seen_comments.clear();
                }
                out.push(Activity::SpaceComment { id: space, who, text: c.body.text, at: c.body.at });
                self.tree_send(&Frame::SpaceComment(bytes), Some(&from), false);
            }
            Frame::SpaceAudio(bytes) => {
                // Over Bluetooth only between direct neighbours in the tree
                // (checked below); send_live keeps the delay short.
                let Ok(pkt) = AudioPacket::decode(&bytes) else {
                    return;
                };
                let Some(j) = self.spaces.joined.as_mut() else {
                    return;
                };
                let in_tree = j.parent == Some(from) || j.children.contains_key(&from);
                if !in_tree {
                    return;
                }
                if let Ok(acc) = j.listener.receive_audio(&pkt, now_ms) {
                    if let Some(h) = self.spaces.hosting.as_mut() {
                        h.heard_audio(&acc.speaker, now);
                    }
                    if let Some(t) = self.spaces.tape.as_mut() {
                        let a = &pkt.audio.body;
                        t.audio(a.speaker, a.session, a.ts_ms, &a.frames, now_ms);
                    }
                    if let Some(fwd) = acc.forward
                        && let Ok(b) = fwd.encode()
                    {
                        self.tree_send(&Frame::SpaceAudio(b), Some(&from), true);
                    }
                }
            }
            Frame::SpaceCount { space, listeners } => {
                if let Some(j) = self.spaces.joined.as_mut()
                    && j.listener.id() == space
                    && let Some(c) = j.children.get_mut(&from)
                {
                    *c = listeners.min(100_000);
                }
            }
            _ => {}
        }
    }

    pub(super) fn space_periodic(&mut self, now_ms: u64, out: &mut Vec<Activity>) {
        self.spaces.clock_ms = self.spaces.clock_ms.max(now_ms);
        if self.spaces.tape.is_some()
            && let Some(n) = self.space_listeners()
            && let Some(t) = self.spaces.tape.as_mut()
        {
            t.listeners(n, now_ms);
        }
        // Host: pass the floor on if its holder has gone quiet.
        if let Some(host) = self.spaces.hosting.as_mut()
            && let Ok(Some(s)) = host.tick_floor(self.node.identity(), now_ms / 1_000)
        {
            self.push_state(s, out);
        }
        let Some(j) = self.spaces.joined.as_mut() else {
            return;
        };
        let below: u32 = j.children.values().sum();
        if j.joining && now_ms.saturating_sub(j.last_join_try) >= REJOIN_EVERY_MS {
            self.try_join(now_ms);
            return;
        }
        if let Some(p) = j.parent
            && now_ms.saturating_sub(j.last_count) >= COUNT_EVERY_MS
        {
            j.last_count = now_ms;
            let space = j.listener.id();
            let _ = self.links.send(
                &p,
                &Frame::SpaceCount {
                    space,
                    listeners: 1 + below,
                },
                false,
            );
        }
        if let Some(host) = self.spaces.hosting.as_mut()
            && now_ms.saturating_sub(self.spaces.last_announce) >= ANNOUNCE_EVERY_MS
        {
            self.spaces.last_announce = now_ms;
            host.listeners = below;
            if let Ok(a) = host.announce(self.node.identity())
                && let Ok(data) = a.encode()
            {
                self.links
                    .broadcast(&Frame::SpaceAnnounce { hops: 0, data }, None);
            }
        }
    }
}
