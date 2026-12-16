//! The host's side of a Space: the stage, the request list, and the settings.

use rand::RngCore;
use treeline_core::identity::{Identity, KeyId, KeyKind, PublicIdentity};

use crate::protocol::{Announce, FloorRequest, HandRaise, RoomState, Signed, SpaceId, FLOOR_IDLE_SECS, MAX_COHOSTS, MAX_SPEAKERS, REQUEST_TTL_SECS, TITLE_MAX, check_comment_text, Comment};
use crate::SpaceError;

/// Someone waiting for the mic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub who: PublicIdentity,
    pub asked_at: u64,
    pub vouched: bool,
}

/// What happened to a raised hand.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandOutcome {
    /// On stage now (auto-approve). Broadcast the new state.
    Approved(Signed<RoomState>),
    /// Waiting for the host.
    Queued,
    /// Lowered, or not valid for this Space.
    Ignored,
}

pub struct SpaceHost {
    state: RoomState,
    title: String,
    started_at: u64,
    announce_seq: u32,
    requests: Vec<Request>,
    pub listeners: u32,
    /// Last time the host heard audio from the floor holder (seconds).
    floor_heard_at: u64,
}

impl SpaceHost {
    /// Starts a Space. Only people can host. Returns the first room state.
    pub fn start(identity: &Identity, title: &str, recording: bool, now: u64) -> Result<(Self, Signed<RoomState>), SpaceError> {
        if identity.kind() != KeyKind::Human {
            return Err(SpaceError::Machine);
        }
        if title.trim().is_empty() || title.chars().count() > TITLE_MAX {
            return Err(SpaceError::Invalid("title"));
        }
        let mut id = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut id);
        let state = RoomState {
            id,
            host: identity.public().clone(),
            version: 1,
            issued_at: now,
            cohosts: vec![],
            speakers: vec![identity.public().clone()],
            auto_approve: false, // approval by default
            vouched_only: true,  // ready for when auto-approve is switched on
            recording,
            ended: false,
            floor: None,
            floor_since: now,
            up_next: vec![],
            comments: true, // on by default; the host can turn them off
        };
        let signed = Signed::sign(identity, state.clone())?;
        signed.verify()?;
        Ok((SpaceHost { state, title: title.into(), started_at: now, announce_seq: 0, requests: vec![], listeners: 0, floor_heard_at: now }, signed))
    }

    pub fn id(&self) -> SpaceId {
        self.state.id
    }

    pub fn state(&self) -> &RoomState {
        &self.state
    }

    fn check_identity(&self, identity: &Identity) -> Result<(), SpaceError> {
        if identity.public() != &self.state.host {
            return Err(SpaceError::NotHost);
        }
        Ok(())
    }

    fn reissue(&mut self, identity: &Identity, now: u64) -> Result<Signed<RoomState>, SpaceError> {
        self.check_identity(identity)?;
        self.state.version += 1;
        self.state.issued_at = now;
        let s = Signed::sign(identity, self.state.clone())?;
        s.verify()?;
        Ok(s)
    }

    /// A fresh announcement for the feed and the Voices tab. Re-send every ~30 s.
    pub fn announce(&mut self, identity: &Identity) -> Result<Signed<Announce>, SpaceError> {
        self.check_identity(identity)?;
        self.announce_seq += 1;
        Signed::sign(
            identity,
            Announce {
                id: self.state.id,
                host: self.state.host.clone(),
                title: self.title.clone(),
                started_at: self.started_at,
                recording: self.state.recording,
                speakers: self.state.speakers.iter().map(|s| s.sign_pk).collect(),
                listeners: self.listeners,
                ended: self.state.ended,
                seq: self.announce_seq,
            },
        )
    }

    /// Requests waiting for an answer, oldest first. Lapsed ones are dropped.
    pub fn requests(&mut self, now: u64) -> &[Request] {
        self.requests.retain(|r| now.saturating_sub(r.asked_at) < REQUEST_TTL_SECS);
        &self.requests
    }

    fn on_stage(&self, id: &KeyId) -> bool {
        self.state.speakers.iter().any(|s| s.sign_pk == *id)
    }

    fn qualifies_for_auto(&self, r: &Request) -> bool {
        self.state.auto_approve && (r.vouched || !self.state.vouched_only)
    }

    /// Handles a raised (or lowered) hand. `vouched` comes from the host's own
    /// web of trust.
    pub fn handle_hand(&mut self, identity: &Identity, hand: &Signed<HandRaise>, vouched: bool, now: u64) -> Result<HandOutcome, SpaceError> {
        hand.verify()?;
        let h = &hand.body;
        if h.space != self.state.id || self.state.ended {
            return Ok(HandOutcome::Ignored);
        }
        let who = h.who.sign_pk;
        if h.lower {
            self.requests.retain(|r| r.who.sign_pk != who);
            return Ok(HandOutcome::Ignored);
        }
        if self.on_stage(&who) {
            return Ok(HandOutcome::Ignored);
        }
        self.requests.retain(|r| r.who.sign_pk != who);
        let req = Request { who: h.who.clone(), asked_at: now, vouched };
        if self.qualifies_for_auto(&req) && self.state.speakers.len() < MAX_SPEAKERS {
            self.state.speakers.push(req.who);
            return Ok(HandOutcome::Approved(self.reissue(identity, now)?));
        }
        self.requests.push(req);
        Ok(HandOutcome::Queued)
    }

    /// Host approves someone who asked.
    pub fn approve(&mut self, identity: &Identity, who: &KeyId, now: u64) -> Result<Signed<RoomState>, SpaceError> {
        self.check_identity(identity)?;
        if self.state.speakers.len() >= MAX_SPEAKERS {
            return Err(SpaceError::StageFull);
        }
        let i = self.requests.iter().position(|r| r.who.sign_pk == *who).ok_or(SpaceError::NoSuchRequest)?;
        let r = self.requests.remove(i);
        self.state.speakers.push(r.who);
        self.reissue(identity, now)
    }

    /// Host declines; only the person who asked is told.
    pub fn decline(&mut self, who: &KeyId) -> bool {
        let before = self.requests.len();
        self.requests.retain(|r| r.who.sign_pk != *who);
        before != self.requests.len()
    }

    /// Moves a speaker back to the audience. If auto-approve is on, the next
    /// qualifying request takes the free spot.
    pub fn move_to_audience(&mut self, identity: &Identity, who: &KeyId, now: u64) -> Result<Signed<RoomState>, SpaceError> {
        self.check_identity(identity)?;
        if *who == self.state.host.sign_pk {
            return Err(SpaceError::Invalid("the host stays on stage"));
        }
        if !self.on_stage(who) {
            return Err(SpaceError::Invalid("not on stage"));
        }
        self.state.speakers.retain(|s| s.sign_pk != *who);
        self.state.cohosts.retain(|c| c != who);
        self.drop_from_floor(who, now);
        self.fill_from_queue();
        self.reissue(identity, now)
    }

    fn fill_from_queue(&mut self) {
        while self.state.speakers.len() < MAX_SPEAKERS {
            let Some(i) = self.requests.iter().position(|r| self.qualifies_for_auto(r)) else { break };
            let r = self.requests.remove(i);
            self.state.speakers.push(r.who);
        }
    }

    pub fn make_cohost(&mut self, identity: &Identity, who: &KeyId, now: u64) -> Result<Signed<RoomState>, SpaceError> {
        self.check_identity(identity)?;
        if !self.on_stage(who) || *who == self.state.host.sign_pk {
            return Err(SpaceError::Invalid("co-hosts are chosen from the speakers"));
        }
        if self.state.cohosts.len() >= MAX_COHOSTS {
            return Err(SpaceError::Invalid("two co-hosts at most"));
        }
        if !self.state.cohosts.contains(who) {
            self.state.cohosts.push(*who);
        }
        self.reissue(identity, now)
    }

    /// Turning auto-approve on brings up waiting requests that qualify.
    /// Turning it off leaves current speakers where they are.
    pub fn set_auto_approve(&mut self, identity: &Identity, on: bool, now: u64) -> Result<Signed<RoomState>, SpaceError> {
        self.check_identity(identity)?;
        self.state.auto_approve = on;
        if on {
            self.fill_from_queue();
        }
        self.reissue(identity, now)
    }

    /// Turns audience comments on or off for everyone.
    pub fn set_comments(&mut self, identity: &Identity, on: bool, now: u64) -> Result<Signed<RoomState>, SpaceError> {
        self.check_identity(identity)?;
        self.state.comments = on;
        self.reissue(identity, now)
    }

    /// A comment from you, the host.
    pub fn comment(&self, identity: &Identity, text: &str, now: u64) -> Result<Signed<Comment>, SpaceError> {
        self.check_identity(identity)?;
        if !self.state.comments {
            return Err(SpaceError::Invalid("comments are off"));
        }
        let text = text.trim();
        check_comment_text(text)?;
        Signed::sign(identity, Comment { space: self.id(), who: identity.public().clone(), text: text.into(), at: now })
    }

    pub fn set_vouched_only(&mut self, identity: &Identity, on: bool, now: u64) -> Result<Signed<RoomState>, SpaceError> {
        self.check_identity(identity)?;
        self.state.vouched_only = on;
        self.fill_from_queue();
        self.reissue(identity, now)
    }

    /// Start or stop recording. Everyone is told; speakers must acknowledge
    /// before their audio goes out again.
    pub fn set_recording(&mut self, identity: &Identity, on: bool, now: u64) -> Result<Signed<RoomState>, SpaceError> {
        self.check_identity(identity)?;
        self.state.recording = on;
        self.reissue(identity, now)
    }

    pub fn end(&mut self, identity: &Identity, now: u64) -> Result<(Signed<RoomState>, Signed<Announce>), SpaceError> {
        self.check_identity(identity)?;
        self.state.ended = true;
        self.requests.clear();
        self.state.floor = None;
        self.state.up_next.clear();
        let s = self.reissue(identity, now)?;
        Ok((s, self.announce(identity)?))
    }

    // ---------- The floor: one voice at a time ----------

    /// Gives the floor to the next person waiting who is still on stage.
    fn pass_floor(&mut self, now: u64) {
        self.state.floor = None;
        while !self.state.up_next.is_empty() {
            let next = self.state.up_next.remove(0);
            if self.on_stage(&next) {
                self.state.floor = Some(next);
                break;
            }
        }
        self.state.floor_since = now;
        self.floor_heard_at = now;
    }

    /// Takes someone off the floor and out of the line, passing the floor
    /// on if they had it. True if anything changed.
    fn drop_from_floor(&mut self, who: &KeyId, now: u64) -> bool {
        let before = self.state.up_next.len();
        self.state.up_next.retain(|k| k != who);
        let mut changed = before != self.state.up_next.len();
        if self.state.floor == Some(*who) {
            self.pass_floor(now);
            changed = true;
        }
        changed
    }

    /// A speaker asks for the floor or gives it back. If the floor is free
    /// they get it; if someone is talking they're added to "up next".
    /// Returns a new state to broadcast when something changed.
    pub fn handle_floor(&mut self, identity: &Identity, req: &Signed<FloorRequest>, now: u64) -> Result<Option<Signed<RoomState>>, SpaceError> {
        req.verify()?;
        let r = &req.body;
        if r.space != self.state.id || self.state.ended {
            return Ok(None);
        }
        let who = r.who.sign_pk;
        if !self.on_stage(&who) {
            return Ok(None);
        }
        let changed = if r.release {
            self.drop_from_floor(&who, now)
        } else if self.state.floor.is_none() {
            self.state.floor = Some(who);
            self.state.floor_since = now;
            self.floor_heard_at = now;
            true
        } else if self.state.floor == Some(who) || self.state.up_next.contains(&who) {
            false
        } else {
            self.state.up_next.push(who);
            true
        };
        if changed { Ok(Some(self.reissue(identity, now)?)) } else { Ok(None) }
    }

    /// The host's device heard audio from someone: keeps their turn alive.
    pub fn heard_audio(&mut self, who: &KeyId, now: u64) {
        if self.state.floor == Some(*who) {
            self.floor_heard_at = self.floor_heard_at.max(now);
        }
    }

    /// Call every second or so. If the floor holder has been silent for
    /// [`FLOOR_IDLE_SECS`] (gone, or didn't take their turn), the floor
    /// passes on.
    pub fn tick_floor(&mut self, identity: &Identity, now: u64) -> Result<Option<Signed<RoomState>>, SpaceError> {
        if self.state.ended || self.state.floor.is_none() {
            return Ok(None);
        }
        let last = self.floor_heard_at.max(self.state.floor_since);
        if now.saturating_sub(last) >= FLOOR_IDLE_SECS {
            self.pass_floor(now);
            return Ok(Some(self.reissue(identity, now)?));
        }
        Ok(None)
    }

    /// Host only: closes someone's mic (takes the floor from them, or takes
    /// them out of the line). For when a speaker won't stop.
    pub fn close_mic(&mut self, identity: &Identity, who: &KeyId, now: u64) -> Result<Signed<RoomState>, SpaceError> {
        self.check_identity(identity)?;
        if !self.drop_from_floor(who, now) {
            return Err(SpaceError::Invalid("they aren't speaking or waiting"));
        }
        self.reissue(identity, now)
    }
}
