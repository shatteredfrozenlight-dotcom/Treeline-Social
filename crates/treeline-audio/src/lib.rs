//! # treeline-audio
//!
//! The sound side of Treeline, used by the desktop apps (Android uses its own
//! audio stack and the same formats):
//!
//! - [`codec`]: Opus voice at 48 kHz mono in 20 ms frames, the format Spaces
//!   and voice notes share.
//! - [`voicenote`]: recording a voice note to a standard Ogg Opus file, and
//!   decoding one for playback.
//! - [`device`]: the microphone and the speaker, through the system's own
//!   audio (ALSA/PulseAudio/PipeWire on Linux, WASAPI on Windows). Nothing
//!   leaves the computer from here: frames go to the caller.

pub mod codec;
#[cfg(feature = "devices")]
pub mod device;
pub mod voicenote;

use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AudioError {
    #[error("no microphone found")]
    NoMicrophone,
    #[error("no speaker or headphones found")]
    NoSpeaker,
    #[error("the sound device refused: {0}")]
    Device(String),
    #[error("Opus: {0}")]
    Codec(String),
    #[error("not a voice clip this app can play: {0}")]
    BadClip(String),
}

impl From<opus::Error> for AudioError {
    fn from(e: opus::Error) -> Self {
        AudioError::Codec(e.to_string())
    }
}
