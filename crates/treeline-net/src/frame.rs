//! What neighbours say to each other over any link.

use serde::{Deserialize, Serialize};

use crate::NetError;

pub const NET_VERSION: u8 = 1;
/// Largest frame on any link (a max-size article packet plus headroom).
pub const MAX_FRAME: usize = 128 * 1024;
/// Media travels in chunks of this size.
pub const MEDIA_CHUNK: usize = 32 * 1024;

/// A short random id a device uses on the links while the app is running.
/// It is *not* the user's identity key, so beacons can't be used to track
/// someone across days.
pub type SessionId = [u8; 16];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Frame {
    /// First thing sent on every new link.
    Hello {
        version: u8,
        session: SessionId,
    },
    /// An encoded `treeline_core::wire::Packet` (post or vouch).
    Packet(Vec<u8>),
    /// "Please send me the media with this hash." Fast links only.
    MediaWant {
        hash: [u8; 32],
    },
    /// One piece of a media file.
    MediaChunk {
        hash: [u8; 32],
        offset: u32,
        total: u32,
        data: Vec<u8>,
    },
    /// A sealed private envelope (DM or group message). Nobody but the
    /// recipient can open it or tell who it's from or for.
    Sealed {
        hops: u8,
        envelope: Vec<u8>,
    },
    /// Someone's signed chat keys, so others can message them.
    ChatKeys {
        hops: u8,
        keys: Vec<u8>,
    },
    /// "This Space is live" (any link, so people nearby can find it).
    SpaceAnnounce {
        hops: u8,
        data: Vec<u8>,
    },
    /// The host's signed room state, passed down the listener tree.
    SpaceState(Vec<u8>),
    /// "Let me listen through you."
    SpaceJoin {
        space: [u8; 16],
    },
    /// "You're in; you're this many hops from the host."
    SpaceJoined {
        space: [u8; 16],
        depth: u8,
    },
    /// Leaving (or a parent leaving: find another).
    SpaceLeave {
        space: [u8; 16],
    },
    /// A raised or lowered hand, passed up to the host.
    SpaceHand(Vec<u8>),
    SpaceReaction(Vec<u8>),
    /// A speaker asking for the floor or giving it back, passed up to the host.
    SpaceFloor(Vec<u8>),
    /// Signed live audio (fast links only).
    SpaceAudio(Vec<u8>),
    /// How many listeners are below this one, passed up for the host's count.
    SpaceCount {
        space: [u8; 16],
        listeners: u32,
    },
    /// Setting up a Wi-Fi Direct group (sent over Bluetooth only).
    WifiDirect(crate::wifi_direct::WfdMsg),
    /// "You can reach me on the WLAN at these addresses." Sent over
    /// Bluetooth, so devices on the same Wi-Fi link up even when the
    /// router drops discovery messages.
    LanAddrs(Vec<String>),
    /// A public comment in a live Space (signed by its author). Added in
    /// build 20; older devices skip it.
    SpaceComment(Vec<u8>),
    /// Sent when two devices meet (build 40): a fingerprint of everything
    /// this device would catch the other up on, in [`SYNC_BUCKETS`] buckets
    /// of (count, sum of item ids). Buckets that match need nothing sent.
    /// Older devices skip it and get the old full catch-up instead.
    SyncSummary(Vec<(u32, u64)>),
    /// The answer for buckets that didn't match: every item id this device
    /// holds in those buckets, so the other side sends only what's missing.
    SyncHave {
        buckets: Vec<u8>,
        /// The first 8 bytes of each item's SHA-256.
        ids: Vec<[u8; 8]>,
    },
}

/// Buckets in a [`Frame::SyncSummary`].
pub const SYNC_BUCKETS: usize = 256;
/// Most item ids in one [`Frame::SyncHave`] (keeps it well under [`MAX_FRAME`]).
pub const SYNC_IDS_PER_FRAME: usize = 12_000;

impl Frame {
    pub fn encode(&self) -> Result<Vec<u8>, NetError> {
        let mut out = vec![NET_VERSION];
        out.extend(postcard::to_allocvec(self).map_err(|_| NetError::Encoding)?);
        if out.len() > MAX_FRAME {
            return Err(NetError::TooLarge);
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Frame, NetError> {
        if bytes.len() > MAX_FRAME {
            return Err(NetError::TooLarge);
        }
        match bytes.split_first() {
            Some((&NET_VERSION, rest)) => {
                let (f, trailing) =
                    postcard::take_from_bytes(rest).map_err(|_| NetError::Encoding)?;
                if !trailing.is_empty() {
                    return Err(NetError::Encoding);
                }
                Ok(f)
            }
            _ => Err(NetError::Encoding),
        }
    }
}
