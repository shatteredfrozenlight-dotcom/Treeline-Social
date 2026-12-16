//! # treeline-spaces
//!
//! Live audio rooms, like Twitter Spaces but peer to peer and local.
//!
//! - **Public, for the people nearby.** Spaces are announced over any link
//!   (Bluetooth included) so people nearby can find them. The audio travels
//!   over Wi-Fi Direct or WLAN, and listeners re-share it up to 3 hops.
//! - **The host decides who speaks.** By default the host approves each
//!   raised hand. Auto-approve can be switched on, covering vouched people
//!   only unless the host opens it to everyone. At most 6 people are on stage.
//! - **No bots on the mic.** AI keys can't host, request, or speak. That's
//!   enforced in the signed room state every listener checks, not just the UI.
//! - **One voice at a time.** Speakers take the floor in turn. While someone
//!   has it, nobody can talk over them: every device plays only the floor
//!   holder. Others raise a hand to be up next, and the floor passes to them
//!   when the holder closes their mic (or goes quiet for 15 seconds).
//! - **Signed audio.** Every packet is signed by its speaker and played only
//!   if the host approved that speaker, so nobody can inject audio or replay
//!   old recordings.
//! - **Recording is the host's option.** When it's on, every device shows the
//!   banner, and a speaker's device won't send their voice until they've seen
//!   it.
//!
//! The platform apps do the microphone, the speaker, and Opus encoding and
//! decoding. This crate does everything between.

pub mod host;
pub mod jitter;
pub mod listener;
pub mod protocol;
pub mod recorder;
pub mod tape;

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SpaceError {
    #[error("{0}")]
    Core(treeline_core::Error),
    #[error("signature does not verify")]
    BadSignature,
    #[error("AI accounts can't host, request the mic, or speak in Spaces")]
    Machine,
    #[error("only the host can do that")]
    NotHost,
    #[error("not on stage")]
    NotOnStage,
    #[error("someone else has the floor: wait your turn")]
    NotYourTurn,
    #[error("the host is recording: acknowledge the notice before speaking")]
    RecordingNotAcknowledged,
    #[error("the stage is full")]
    StageFull,
    #[error("no such request")]
    NoSuchRequest,
    #[error("haven't received the room state yet")]
    NoState,
    #[error("older than what we have")]
    Stale,
    #[error("already received")]
    Duplicate,
    #[error("this Space has ended")]
    Ended,
    #[error("invalid: {0}")]
    Invalid(&'static str),
    #[error("encoding failed")]
    Encoding,
}
