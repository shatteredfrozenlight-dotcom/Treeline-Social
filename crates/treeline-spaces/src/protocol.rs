//! What Space hosts, speakers and listeners sign and exchange.
//!
//! Everything is signed by the person it comes from, with its own signing
//! domain, so nothing can be forged or replayed as something else:
//! - [`Announce`]: "this Space is live", from the host. Small, so it travels over any
//!   link, Bluetooth included, so people nearby can find it.
//! - [`RoomState`]: who may speak, co-hosts, the auto-approve and recording settings.
//!   Only the host signs it, and each version replaces the last.
//! - [`HandRaise`] and [`Reaction`]: from listeners.
//! - [`Comment`]: a short public comment from anyone in the Space, while the
//!   host has comments on. Kept in memory only, gone when the Space ends.
//! - [`FloorRequest`]: a speaker asking for the floor (or giving it back).
//!   One person speaks at a time; nobody can talk over them.
//! - [`AudioBody`]: a few Opus frames from an approved speaker.

use ed25519_dalek::Signature;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use treeline_core::identity::{Identity, KeyId, KeyKind, PublicIdentity};

use crate::SpaceError;

pub type SpaceId = [u8; 16];

pub const TITLE_MAX: usize = 100;
/// Speakers on stage at once, host included.
pub const MAX_SPEAKERS: usize = 6;
pub const MAX_COHOSTS: usize = 2;
/// How far live audio travels through listeners re-sharing it.
pub const MAX_AUDIO_HOPS: u8 = 3;
pub const MAX_FRAMES_PER_PACKET: usize = 3;
/// Opus at voice bitrates is well under this per 20 ms frame.
pub const MAX_FRAME_BYTES: usize = 400;
/// Unanswered requests to speak lapse after this long.
pub const REQUEST_TTL_SECS: u64 = 300;
/// The floor passes on if the person holding it sends no audio for this
/// long: they dropped off, or didn't take their turn.
pub const FLOOR_IDLE_SECS: u64 = 15;
pub const REACTIONS: [&str; 6] = ["👏", "🌱", "🔥", "😂", "❤️", "🙏"];
/// Longest comment.
pub const COMMENT_MAX_CHARS: usize = 280;
/// Each person may comment at most this often (relays drop faster ones).
pub const COMMENT_MIN_GAP_SECS: u64 = 3;

const ANNOUNCE_DOMAIN: &[u8] = b"treeline/ext/space-announce/v1";
const STATE_DOMAIN: &[u8] = b"treeline/ext/space-state/v1";
const HAND_DOMAIN: &[u8] = b"treeline/ext/space-hand/v1";
const REACTION_DOMAIN: &[u8] = b"treeline/ext/space-reaction/v1";
const AUDIO_DOMAIN: &[u8] = b"treeline/ext/space-audio/v1";
const FLOOR_DOMAIN: &[u8] = b"treeline/ext/space-floor/v1";
const COMMENT_DOMAIN: &[u8] = b"treeline/ext/space-comment/v1";

/// A body plus its author's signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signed<T> {
    pub body: T,
    pub sig: Signature,
}

/// Each signed type says which signing domain it uses.
pub trait Domain {
    const DOMAIN: &'static [u8];
}

impl<T: Serialize + DeserializeOwned + Domain> Signed<T> {
    pub fn sign(identity: &Identity, body: T) -> Result<Self, SpaceError> {
        let bytes = postcard::to_allocvec(&body).map_err(|_| SpaceError::Encoding)?;
        let sig = identity.sign_ext(T::DOMAIN, &bytes).map_err(SpaceError::Core)?;
        Ok(Signed { body, sig })
    }

    pub fn verify_by(&self, signer: &PublicIdentity) -> Result<(), SpaceError> {
        let bytes = postcard::to_allocvec(&self.body).map_err(|_| SpaceError::Encoding)?;
        signer.verify_ext(T::DOMAIN, &bytes, &self.sig).map_err(|_| SpaceError::BadSignature)
    }

    pub fn encode(&self) -> Result<Vec<u8>, SpaceError> {
        postcard::to_allocvec(self).map_err(|_| SpaceError::Encoding)
    }

    pub fn decode(b: &[u8]) -> Result<Self, SpaceError> {
        let (v, rest) = postcard::take_from_bytes(b).map_err(|_| SpaceError::Encoding)?;
        if !rest.is_empty() {
            return Err(SpaceError::Encoding);
        }
        Ok(v)
    }
}

fn human(p: &PublicIdentity) -> Result<(), SpaceError> {
    p.verify().map_err(SpaceError::Core)?;
    if p.kind != KeyKind::Human {
        return Err(SpaceError::Machine);
    }
    Ok(())
}

// ---------- Announce ----------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Announce {
    pub id: SpaceId,
    pub host: PublicIdentity,
    pub title: String,
    pub started_at: u64,
    pub recording: bool,
    /// Up to six speakers, for the preview avatars.
    pub speakers: Vec<KeyId>,
    pub listeners: u32,
    pub ended: bool,
    /// Goes up with every re-announcement; newer replaces older.
    pub seq: u32,
}

impl Domain for Announce {
    const DOMAIN: &'static [u8] = ANNOUNCE_DOMAIN;
}

impl Signed<Announce> {
    pub fn verify(&self) -> Result<(), SpaceError> {
        human(&self.body.host)?;
        if self.body.title.chars().count() > TITLE_MAX || self.body.speakers.len() > MAX_SPEAKERS {
            return Err(SpaceError::Invalid("announcement"));
        }
        self.verify_by(&self.body.host)
    }
}

// ---------- Room state ----------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomState {
    pub id: SpaceId,
    pub host: PublicIdentity,
    /// Each new state has a higher version. Listeners ignore older ones.
    pub version: u32,
    pub issued_at: u64,
    pub cohosts: Vec<KeyId>,
    /// Who may speak, host first. Only these people's audio is played.
    pub speakers: Vec<PublicIdentity>,
    /// Bring raised hands on stage without asking.
    pub auto_approve: bool,
    /// With auto-approve: only vouched people; others still come to the host.
    pub vouched_only: bool,
    /// The host is recording. Speakers must acknowledge before their audio is sent.
    pub recording: bool,
    pub ended: bool,
    /// Who has the floor: the one person whose voice is played right now.
    /// Everyone else's audio is refused until it's their turn.
    pub floor: Option<KeyId>,
    /// When the current holder got the floor.
    pub floor_since: u64,
    /// Speakers waiting to jump in, in order. The floor goes to the first
    /// when the holder closes their mic.
    pub up_next: Vec<KeyId>,
    /// The audience may post comments (the host turns this on and off).
    pub comments: bool,
}

impl Domain for RoomState {
    const DOMAIN: &'static [u8] = STATE_DOMAIN;
}

impl Signed<RoomState> {
    pub fn verify(&self) -> Result<(), SpaceError> {
        let s = &self.body;
        human(&s.host)?;
        if s.speakers.is_empty() || s.speakers.len() > MAX_SPEAKERS || s.cohosts.len() > MAX_COHOSTS {
            return Err(SpaceError::Invalid("room state"));
        }
        if s.speakers[0].sign_pk != s.host.sign_pk {
            return Err(SpaceError::Invalid("host must be first on stage"));
        }
        let mut seen = std::collections::HashSet::new();
        for sp in &s.speakers {
            human(sp)?; // AI keys never speak in a Space
            if !seen.insert(sp.sign_pk) {
                return Err(SpaceError::Invalid("duplicate speaker"));
            }
        }
        if s.cohosts.iter().any(|c| !seen.contains(c) || *c == s.host.sign_pk) {
            return Err(SpaceError::Invalid("co-hosts must be speakers"));
        }
        if s.floor.is_some_and(|f| !seen.contains(&f)) {
            return Err(SpaceError::Invalid("the floor holder must be on stage"));
        }
        let mut queued = std::collections::HashSet::new();
        for q in &s.up_next {
            if !seen.contains(q) || Some(*q) == s.floor || !queued.insert(*q) {
                return Err(SpaceError::Invalid("up next"));
            }
        }
        self.verify_by(&s.host)
    }

    pub fn speaker(&self, id: &KeyId) -> Option<&PublicIdentity> {
        self.body.speakers.iter().find(|s| s.sign_pk == *id)
    }
}

// ---------- Listener actions ----------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandRaise {
    pub space: SpaceId,
    pub who: PublicIdentity,
    pub at: u64,
    /// True = lowering a raised hand.
    pub lower: bool,
}

impl Domain for HandRaise {
    const DOMAIN: &'static [u8] = HAND_DOMAIN;
}

impl Signed<HandRaise> {
    pub fn verify(&self) -> Result<(), SpaceError> {
        human(&self.body.who)?;
        self.verify_by(&self.body.who)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reaction {
    pub space: SpaceId,
    pub who: PublicIdentity,
    /// Index into [`REACTIONS`].
    pub emoji: u8,
    pub at: u64,
}

impl Domain for Reaction {
    const DOMAIN: &'static [u8] = REACTION_DOMAIN;
}

impl Signed<Reaction> {
    pub fn verify(&self) -> Result<(), SpaceError> {
        if self.body.emoji as usize >= REACTIONS.len() {
            return Err(SpaceError::Invalid("reaction"));
        }
        human(&self.body.who)?;
        self.verify_by(&self.body.who)
    }
}

/// A public comment in a live Space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub space: SpaceId,
    pub who: PublicIdentity,
    pub text: String,
    pub at: u64,
}

impl Domain for Comment {
    const DOMAIN: &'static [u8] = COMMENT_DOMAIN;
}

/// Plain text, 1-280 characters, no hidden control or direction characters.
pub fn check_comment_text(text: &str) -> Result<(), SpaceError> {
    let n = text.chars().count();
    let bidi = |c: char| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}');
    if n == 0 || n > COMMENT_MAX_CHARS || text.trim() != text || text.chars().any(|c| c.is_control() || bidi(c)) {
        return Err(SpaceError::Invalid("comment"));
    }
    Ok(())
}

impl Signed<Comment> {
    pub fn verify(&self) -> Result<(), SpaceError> {
        check_comment_text(&self.body.text)?;
        human(&self.body.who)?; // AI keys don't comment in Spaces
        self.verify_by(&self.body.who)
    }
}

/// A speaker asking for the floor, or giving it back (closing their mic,
/// or leaving the "up next" line).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloorRequest {
    pub space: SpaceId,
    pub who: PublicIdentity,
    pub at: u64,
    /// True = done talking / no longer waiting.
    pub release: bool,
}

impl Domain for FloorRequest {
    const DOMAIN: &'static [u8] = FLOOR_DOMAIN;
}

impl Signed<FloorRequest> {
    pub fn verify(&self) -> Result<(), SpaceError> {
        human(&self.body.who)?;
        self.verify_by(&self.body.who)
    }
}

// ---------- Audio ----------

/// A few Opus frames from one speaker. Signed, so nobody can inject audio
/// pretending to be them; numbered, so nothing can be replayed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioBody {
    pub space: SpaceId,
    pub speaker: KeyId,
    /// Random per speaking session (an app restart starts a new one).
    pub session: u32,
    /// Wall-clock send time. Listeners refuse audio older than a few seconds,
    /// so recorded packets can't be replayed into a later Space.
    pub sent_at: u64,
    pub seq: u32,
    /// Capture time, in ms since the speaker's first packet in this Space.
    pub ts_ms: u32,
    pub frames: Vec<Vec<u8>>,
}

impl Domain for AudioBody {
    const DOMAIN: &'static [u8] = AUDIO_DOMAIN;
}

/// Audio as it travels: the signed body plus a hop count relays increment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioPacket {
    pub hops: u8,
    pub audio: Signed<AudioBody>,
}

impl AudioPacket {
    pub fn encode(&self) -> Result<Vec<u8>, SpaceError> {
        postcard::to_allocvec(self).map_err(|_| SpaceError::Encoding)
    }

    pub fn decode(b: &[u8]) -> Result<Self, SpaceError> {
        let (v, rest) = postcard::take_from_bytes(b).map_err(|_| SpaceError::Encoding)?;
        if !rest.is_empty() {
            return Err(SpaceError::Encoding);
        }
        Ok(v)
    }
}

pub(crate) fn check_frames(frames: &[Vec<u8>]) -> Result<(), SpaceError> {
    if frames.is_empty() || frames.len() > MAX_FRAMES_PER_PACKET || frames.iter().any(|f| f.is_empty() || f.len() > MAX_FRAME_BYTES) {
        return Err(SpaceError::Invalid("audio frames"));
    }
    Ok(())
}
