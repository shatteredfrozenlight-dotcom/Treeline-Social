//! Over-the-air packet format. One version byte, then a postcard-encoded
//! [`Packet`]. Postcard is compact (varints, no field names), which matters on
//! Bluetooth LE where every byte costs airtime.

use serde::{Deserialize, Serialize};

use crate::apps::AppListing;
use crate::deal::Rating;
use crate::market::{Listing, ListingUpdate};
use crate::post::Post;
use crate::profile::ProfileCard;
use crate::reaction::PostReaction;
use crate::vouch::Vouch;
use crate::{Error, Result};

pub const WIRE_VERSION: u8 = 1;

/// Largest packet accepted. Fits a maximum-length article (20,000 characters)
/// with room to spare. Bluetooth transports fragment below this layer.
pub const MAX_PACKET_BYTES: usize = 96 * 1024;

// A rating carries its whole deal, so it's the biggest by far; packets are
// short-lived, so the extra size in memory doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Payload {
    Post(Post),
    Vouch(Vouch),
    /// Added in build 14; older devices skip it (it fails to decode there).
    Profile(ProfileCard),
    /// 👍 👎 🖕 on a post. Added in build 21; older devices skip it.
    Reaction(PostReaction),
    /// Something for sale. Added in build 32; older devices skip it.
    Listing(Listing),
    /// The seller marking a listing sold, back up, taken down or renewed.
    ListingUpdate(ListingUpdate),
    /// How a deal went, from one side. Added in build 33; older devices skip it.
    Rating(Rating),
    /// A listing that comes with an app. Added in build 34; older devices skip it.
    AppListing(AppListing),
    /// A job post. Added in build 38; older devices skip it.
    JobListing(crate::jobs::JobListing),
    /// Someone flagging a job or listing as a possible scam. Added in build 38.
    Flag(crate::flags::Flag),
    /// A community alert (fire, flood, road closed…), or an update to one.
    /// Added in build 45; older devices skip it.
    Alert(crate::alerts::Alert),
    /// "I see this too" or "False alarm" on an alert. Added in build 45.
    AlertVote(crate::alerts::AlertVote),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Packet {
    /// Relays taken so far. 0 when sent by the author.
    pub hops: u8,
    pub payload: Payload,
}

impl Packet {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut out = vec![WIRE_VERSION];
        out.extend(postcard::to_allocvec(self)?);
        if out.len() > MAX_PACKET_BYTES {
            return Err(Error::Limit("packet too large"));
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Packet> {
        if bytes.len() > MAX_PACKET_BYTES {
            return Err(Error::Limit("packet too large"));
        }
        match bytes.split_first() {
            Some((&WIRE_VERSION, rest)) => {
                let (packet, trailing) = postcard::take_from_bytes(rest)?;
                if !trailing.is_empty() {
                    return Err(Error::Encoding);
                }
                Ok(packet)
            }
            Some((&v, _)) => Err(Error::UnsupportedVersion(v)),
            None => Err(Error::Encoding),
        }
    }

    /// The same packet, one relay further along.
    pub fn relayed(&self) -> Packet {
        Packet { hops: self.hops.saturating_add(1), payload: self.payload.clone() }
    }
}
