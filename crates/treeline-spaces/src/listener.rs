//! Being in a Space as a listener or speaker: following the host's room state,
//! raising a hand, speaking when approved, and playing verified audio.

use std::collections::{HashMap, HashSet, VecDeque};

use rand::Rng;
use treeline_core::identity::{Identity, KeyId, KeyKind, PublicIdentity};

use crate::jitter::{JitterBuffer, Playout, DEFAULT_DELAY_MS};
use crate::protocol::{check_frames, Announce, AudioBody, AudioPacket, FloorRequest, HandRaise, Reaction, RoomState, Signed, SpaceId, MAX_AUDIO_HOPS, REACTIONS, check_comment_text, Comment};
use crate::SpaceError;

/// Audio sent more than this long ago is refused (stops replays).
pub const MAX_AUDIO_AGE_SECS: u64 = 10;
const SEEN_MAX: usize = 20_000;

/// What changed for this device when a new room state arrived.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StateChange {
    pub became_speaker: bool,
    pub left_stage: bool,
    pub recording_started: bool,
    pub recording_stopped: bool,
    pub ended: bool,
    /// The floor just came to this device: it's your turn.
    pub got_floor: bool,
    /// The floor was taken back (you closed your mic, went quiet, or the
    /// host closed it). Stop sending.
    pub lost_floor: bool,
}

/// A verified audio packet, and what to pass on to listeners further away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accepted {
    pub speaker: KeyId,
    pub forward: Option<AudioPacket>,
}

pub struct SpaceListener {
    me: PublicIdentity,
    announce: Signed<Announce>,
    state: Option<Signed<RoomState>>,
    acknowledged_recording: bool,
    session: u32,
    seq: u32,
    t0_ms: Option<u64>,
    seen: HashSet<(KeyId, u32, u32)>,
    seen_order: VecDeque<(KeyId, u32, u32)>,
    jitter: HashMap<KeyId, (u32, JitterBuffer)>,
    pub delay_ms: u32,
}

impl SpaceListener {
    pub fn join(me: &PublicIdentity, announce: Signed<Announce>) -> Result<Self, SpaceError> {
        announce.verify()?;
        if announce.body.ended {
            return Err(SpaceError::Ended);
        }
        Ok(SpaceListener {
            me: me.clone(),
            announce,
            state: None,
            acknowledged_recording: false,
            session: rand::thread_rng().r#gen(),
            seq: 0,
            t0_ms: None,
            seen: HashSet::new(),
            seen_order: VecDeque::new(),
            jitter: HashMap::new(),
            delay_ms: DEFAULT_DELAY_MS,
        })
    }

    pub fn id(&self) -> SpaceId {
        self.announce.body.id
    }

    pub fn title(&self) -> &str {
        &self.announce.body.title
    }

    /// The latest signed state, for passing on to listeners below us.
    pub fn signed_state(&self) -> Option<&Signed<RoomState>> {
        self.state.as_ref()
    }

    pub fn state(&self) -> Option<&RoomState> {
        self.state.as_ref().map(|s| &s.body)
    }

    pub fn is_speaker(&self) -> bool {
        self.state.as_ref().is_some_and(|s| s.speaker(&self.me.sign_pk).is_some())
    }

    /// Who is speaking right now, if anyone.
    pub fn floor(&self) -> Option<KeyId> {
        self.state.as_ref().and_then(|s| s.body.floor)
    }

    /// This device holds the floor: its mic may send.
    pub fn has_floor(&self) -> bool {
        self.floor() == Some(self.me.sign_pk)
    }

    /// This device is waiting in the "up next" line; 0 = next.
    pub fn place_in_line(&self) -> Option<usize> {
        self.state.as_ref().and_then(|s| s.body.up_next.iter().position(|k| *k == self.me.sign_pk))
    }

    /// Ask for the floor (or a place in line if someone is talking).
    pub fn request_floor(&self, identity: &Identity, now: u64) -> Result<Signed<FloorRequest>, SpaceError> {
        if identity.kind() != KeyKind::Human {
            return Err(SpaceError::Machine);
        }
        if !self.is_speaker() {
            return Err(SpaceError::NotOnStage);
        }
        Signed::sign(identity, FloorRequest { space: self.id(), who: identity.public().clone(), at: now, release: false })
    }

    /// Done talking, or no longer waiting.
    pub fn release_floor(&self, identity: &Identity, now: u64) -> Result<Signed<FloorRequest>, SpaceError> {
        Signed::sign(identity, FloorRequest { space: self.id(), who: identity.public().clone(), at: now, release: true })
    }

    /// The red banner: show whenever this is true.
    pub fn is_recorded(&self) -> bool {
        self.state.as_ref().is_some_and(|s| s.body.recording)
    }

    /// Applies a newer room state from the host. Older or forged ones are refused.
    pub fn apply_state(&mut self, s: Signed<RoomState>) -> Result<StateChange, SpaceError> {
        s.verify()?;
        if s.body.id != self.id() || s.body.host != self.announce.body.host {
            return Err(SpaceError::NotHost);
        }
        if self.state.as_ref().is_some_and(|cur| s.body.version <= cur.body.version) {
            return Err(SpaceError::Stale);
        }
        let was_speaker = self.is_speaker();
        let was_recording = self.is_recorded();
        let had_floor = self.has_floor();
        self.state = Some(s);
        let now_speaker = self.is_speaker();
        let now_recording = self.is_recorded();
        let has_floor = self.has_floor();
        if now_recording && !was_recording {
            self.acknowledged_recording = false; // must be seen again
        }
        let st = &self.state.as_ref().expect("just set").body;
        let still: HashSet<KeyId> = st.speakers.iter().map(|p| p.sign_pk).collect();
        self.jitter.retain(|k, _| still.contains(k));
        Ok(StateChange {
            became_speaker: now_speaker && !was_speaker,
            left_stage: was_speaker && !now_speaker,
            recording_started: now_recording && !was_recording,
            recording_stopped: was_recording && !now_recording,
            ended: st.ended,
            got_floor: has_floor && !had_floor,
            lost_floor: had_floor && !has_floor,
        })
    }

    pub fn raise_hand(&self, identity: &Identity, now: u64) -> Result<Signed<HandRaise>, SpaceError> {
        if identity.kind() != KeyKind::Human {
            return Err(SpaceError::Machine);
        }
        Signed::sign(identity, HandRaise { space: self.id(), who: identity.public().clone(), at: now, lower: false })
    }

    pub fn lower_hand(&self, identity: &Identity, now: u64) -> Result<Signed<HandRaise>, SpaceError> {
        Signed::sign(identity, HandRaise { space: self.id(), who: identity.public().clone(), at: now, lower: true })
    }

    /// Comments are on (the host's latest state says so).
    pub fn comments_on(&self) -> bool {
        self.state().is_some_and(|s| s.comments && !s.ended)
    }

    /// A public comment, while the host has comments on.
    pub fn comment(&self, identity: &Identity, text: &str, now: u64) -> Result<Signed<Comment>, SpaceError> {
        if !self.comments_on() {
            return Err(SpaceError::Invalid("comments are off"));
        }
        let text = text.trim();
        check_comment_text(text)?;
        Signed::sign(identity, Comment { space: self.id(), who: identity.public().clone(), text: text.into(), at: now })
    }

    pub fn react(&self, identity: &Identity, emoji: u8, now: u64) -> Result<Signed<Reaction>, SpaceError> {
        if emoji as usize >= REACTIONS.len() {
            return Err(SpaceError::Invalid("reaction"));
        }
        Signed::sign(identity, Reaction { space: self.id(), who: identity.public().clone(), emoji, at: now })
    }

    /// Recording is on and this speaker hasn't said they're OK with it yet.
    pub fn needs_recording_ok(&self) -> bool {
        self.is_recorded() && !self.acknowledged_recording
    }

    /// The speaker saw the "Recorded by the host" notice and chose to speak.
    pub fn acknowledge_recording(&mut self) {
        self.acknowledged_recording = true;
    }

    /// Signs a few freshly encoded Opus frames for sending. Refused unless
    /// this device is on stage, and, if recording, the notice was acknowledged.
    pub fn speak(&mut self, identity: &Identity, frames: Vec<Vec<u8>>, now_ms: u64) -> Result<AudioPacket, SpaceError> {
        if identity.kind() != KeyKind::Human {
            return Err(SpaceError::Machine);
        }
        if !self.is_speaker() || self.state().is_some_and(|s| s.ended) {
            return Err(SpaceError::NotOnStage);
        }
        if !self.has_floor() {
            return Err(SpaceError::NotYourTurn);
        }
        if self.is_recorded() && !self.acknowledged_recording {
            return Err(SpaceError::RecordingNotAcknowledged);
        }
        check_frames(&frames)?;
        let t0 = *self.t0_ms.get_or_insert(now_ms);
        let body = AudioBody {
            space: self.id(),
            speaker: identity.id(),
            session: self.session,
            sent_at: now_ms / 1_000,
            seq: self.seq,
            ts_ms: now_ms.saturating_sub(t0) as u32,
            frames,
        };
        self.seq = self.seq.wrapping_add(1);
        Ok(AudioPacket { hops: 0, audio: Signed::sign(identity, body)? })
    }

    /// Verifies audio heard on the mesh and queues it for playback. Only
    /// speakers the host has approved are played; anything else is refused.
    pub fn receive_audio(&mut self, pkt: &AudioPacket, now_ms: u64) -> Result<Accepted, SpaceError> {
        let st = self.state.as_ref().ok_or(SpaceError::NoState)?;
        let a = &pkt.audio.body;
        if pkt.hops > MAX_AUDIO_HOPS || a.space != self.id() || st.body.ended {
            return Err(SpaceError::Invalid("not for this Space"));
        }
        let now_s = now_ms / 1_000;
        if a.sent_at.saturating_add(MAX_AUDIO_AGE_SECS) < now_s || a.sent_at > now_s.saturating_add(MAX_AUDIO_AGE_SECS) {
            return Err(SpaceError::Invalid("stale audio"));
        }
        let speaker = st.speaker(&a.speaker).ok_or(SpaceError::NotOnStage)?.clone();
        if st.body.floor != Some(a.speaker) {
            return Err(SpaceError::NotYourTurn); // nobody talks over the floor holder
        }
        check_frames(&a.frames)?;
        pkt.audio.verify_by(&speaker)?;
        let key = (a.speaker, a.session, a.seq);
        if !self.seen.insert(key) {
            return Err(SpaceError::Duplicate);
        }
        self.seen_order.push_back(key);
        while self.seen_order.len() > SEEN_MAX {
            if let Some(k) = self.seen_order.pop_front() {
                self.seen.remove(&k);
            }
        }
        if a.speaker != self.me.sign_pk {
            let delay = self.delay_ms;
            let entry = self.jitter.entry(a.speaker).or_insert_with(|| (a.session, JitterBuffer::new(delay)));
            if entry.0 != a.session {
                *entry = (a.session, JitterBuffer::new(delay)); // speaker's app restarted
            }
            entry.1.push(a.seq, a.ts_ms, a.frames.clone(), now_ms);
        }
        let forward = (pkt.hops < MAX_AUDIO_HOPS).then(|| AudioPacket { hops: pkt.hops + 1, audio: pkt.audio.clone() });
        Ok(Accepted { speaker: a.speaker, forward })
    }

    /// Opus frames (or loss markers) to decode and play now, per speaker.
    /// The platform decodes each speaker and mixes them.
    pub fn playout(&mut self, now_ms: u64) -> Vec<(KeyId, Playout)> {
        let mut out = Vec::new();
        for (k, (_, j)) in self.jitter.iter_mut() {
            out.extend(j.pop(now_ms).into_iter().map(|p| (*k, p)));
        }
        out
    }

    pub fn jitter_stats(&self, speaker: &KeyId) -> Option<crate::jitter::JitterStats> {
        self.jitter.get(speaker).map(|(_, j)| j.stats)
    }
}
