use thiserror::Error as ThisError;

/// Everything that can go wrong in the core.
#[derive(Debug, Clone, PartialEq, Eq, ThisError)]
pub enum Error {
    #[error("malformed public key")]
    BadKey,
    #[error("signature does not verify")]
    BadSignature,
    #[error("not enough proof-of-work: have {have} bits, need {need}")]
    InsufficientWork { have: u8, need: u8 },
    #[error("machine (AI/bot) keys are not allowed here")]
    MachineNotAllowed,
    #[error("content limit exceeded: {0}")]
    Limit(&'static str),
    #[error("could not encode or decode bytes")]
    Encoding,
    #[error("encryption error: {0}")]
    Noise(String),
    #[error("peer identity does not match the encrypted session")]
    PeerMismatch,
    #[error("handshake has not finished")]
    HandshakeIncomplete,
    #[error("message was already received (replay)")]
    Replay,
    #[error("7 posts already: you can post again in {wait_secs} s")]
    TooFast { wait_secs: u64 },
    #[error("unsupported wire version {0}")]
    UnsupportedVersion(u8),
}

impl From<snow::Error> for Error {
    fn from(e: snow::Error) -> Self {
        Error::Noise(e.to_string())
    }
}

impl From<postcard::Error> for Error {
    fn from(_: postcard::Error) -> Self {
        Error::Encoding
    }
}
