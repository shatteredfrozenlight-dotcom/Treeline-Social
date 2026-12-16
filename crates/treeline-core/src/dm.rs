//! End-to-end encrypted direct messages.
//!
//! Uses the same Noise pattern as bitchat, `Noise_XX_25519_ChaChaPoly_SHA256`:
//! three handshake messages, after which both sides share keys with forward
//! secrecy. Each side sends its signed [`PublicIdentity`] *inside* the
//! encrypted handshake, and we check that the Noise static key matches it, so
//! you know exactly which Treeline user you're talking to and onlookers learn
//! nothing about who is talking.
//!
//! Machine keys are refused: DMs are human-to-human only.
//!
//! The session uses explicit message counters, so messages may arrive out of
//! order (normal on a mesh) and replays are rejected.
//!
//! ```text
//! let (mut alice, m1) = DmHandshake::initiate(&alice_id, Some(bob_key))?;
//! let mut bob = DmHandshake::respond(&bob_id)?;
//! let m2 = bob.handle(&m1)?.unwrap();
//! let m3 = alice.handle(&m2)?.unwrap();
//! assert!(bob.handle(&m3)?.is_none());
//! let (mut a, mut b) = (alice.into_session()?, bob.into_session()?);
//! ```

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use snow::{HandshakeState, StatelessTransportState};

use crate::identity::{Context, Identity, KeyId, PublicIdentity};
use crate::post::{MediaRef, MAX_MEDIA};
use crate::{Error, Result};

pub const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_SHA256";
pub const DM_MAX_CHARS: usize = 4_000;
const MAX_NOISE_MSG: usize = 65_535;
const REPLAY_WINDOW: usize = 4_096;
/// Mixed into the handshake so Treeline sessions can never be confused with
/// another protocol that happens to use the same Noise pattern.
const PROLOGUE: &[u8] = b"treeline/dm/v1";

/// A message inside an encrypted DM: text plus optional photos, voice notes
/// and files (by reference; the bytes are sent encrypted separately).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmMessage {
    pub sent_at: u64,
    pub text: String,
    pub media: Vec<MediaRef>,
}

impl DmMessage {
    pub fn text(sent_at: u64, text: impl Into<String>) -> Self {
        DmMessage { sent_at, text: text.into(), media: vec![] }
    }

    fn validate(&self) -> Result<()> {
        if self.text.chars().count() > DM_MAX_CHARS {
            return Err(Error::Limit("message too long"));
        }
        if self.media.len() > MAX_MEDIA {
            return Err(Error::Limit("too many attachments"));
        }
        Ok(())
    }
}

/// An in-progress Noise XX handshake.
pub struct DmHandshake {
    hs: HandshakeState,
    me: PublicIdentity,
    expected: Option<KeyId>,
    peer: Option<PublicIdentity>,
}

fn builder_for<'a>(me: &Identity, key: &'a [u8; 32]) -> Result<snow::Builder<'a>> {
    if !me.kind().may_speak_in(Context::DirectMessage) {
        return Err(Error::MachineNotAllowed);
    }
    let params = NOISE_PATTERN.parse().map_err(|e: snow::Error| Error::Noise(e.to_string()))?;
    Ok(snow::Builder::new(params).prologue(PROLOGUE).local_private_key(key))
}

impl DmHandshake {
    /// Starts a handshake with someone. `expected` is their id if known
    /// (it always is when you tap "Message" on a profile).
    pub fn initiate(me: &Identity, expected: Option<KeyId>) -> Result<(Self, Vec<u8>)> {
        let key = me.dh_secret();
        let hs = builder_for(me, &key)?.build_initiator()?;
        let mut this = DmHandshake { hs, me: me.public().clone(), expected, peer: None };
        let mut buf = vec![0u8; MAX_NOISE_MSG];
        let n = this.hs.write_message(&[], &mut buf)?;
        buf.truncate(n);
        Ok((this, buf))
    }

    /// Waits for someone else's first handshake message.
    pub fn respond(me: &Identity) -> Result<Self> {
        let key = me.dh_secret();
        let hs = builder_for(me, &key)?.build_responder()?;
        Ok(DmHandshake { hs, me: me.public().clone(), expected: None, peer: None })
    }

    /// Processes an incoming handshake message. Returns the reply to send, or
    /// `None` once the handshake is complete.
    pub fn handle(&mut self, msg: &[u8]) -> Result<Option<Vec<u8>>> {
        let mut buf = vec![0u8; MAX_NOISE_MSG];
        let n = self.hs.read_message(msg, &mut buf)?;
        if n > 0 {
            self.accept_peer(&buf[..n])?;
        }
        if self.hs.is_handshake_finished() {
            return Ok(None);
        }
        let me = postcard::to_allocvec(&self.me)?;
        let n = self.hs.write_message(&me, &mut buf)?;
        buf.truncate(n);
        Ok(Some(buf))
    }

    fn accept_peer(&mut self, bytes: &[u8]) -> Result<()> {
        let peer: PublicIdentity = postcard::from_bytes(bytes)?;
        peer.verify()?;
        if !peer.kind.may_speak_in(Context::DirectMessage) {
            return Err(Error::MachineNotAllowed);
        }
        let remote = self.hs.get_remote_static().ok_or(Error::PeerMismatch)?;
        if remote != peer.dh_pk {
            return Err(Error::PeerMismatch);
        }
        if self.expected.is_some_and(|e| e != peer.sign_pk) {
            return Err(Error::PeerMismatch);
        }
        self.peer = Some(peer);
        Ok(())
    }

    /// Who's on the other end (known after their identity arrives).
    pub fn peer(&self) -> Option<&PublicIdentity> {
        self.peer.as_ref()
    }

    pub fn into_session(self) -> Result<DmSession> {
        if !self.hs.is_handshake_finished() {
            return Err(Error::HandshakeIncomplete);
        }
        let peer = self.peer.ok_or(Error::HandshakeIncomplete)?;
        Ok(DmSession {
            transport: self.hs.into_stateless_transport_mode()?,
            peer,
            send_counter: 0,
            seen: BTreeSet::new(),
            floor: 0,
            sent: std::collections::BTreeMap::new(),
        })
    }
}

/// What travels inside an encrypted DM frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum DmBody {
    Message(DmMessage),
    /// "Your message number `counter` reached my phone at `received_at`."
    Receipt { counter: u64, received_at: u64 },
}

/// Something that arrived in a DM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DmEvent {
    /// A message, with the counter to acknowledge it by.
    Message { counter: u64, msg: DmMessage },
    /// The other side confirms one of our messages arrived.
    Receipt { counter: u64, received_at: u64 },
}

/// Sent and delivered times for one of our messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub sent_at: u64,
    /// When the other phone says it arrived. `None` = "waiting to be in range".
    pub delivered_at: Option<u64>,
}

/// Most recent sent messages whose delivery we keep track of.
const DELIVERY_LOG: usize = 4_096;

/// An established, encrypted conversation with one person.
pub struct DmSession {
    transport: StatelessTransportState,
    peer: PublicIdentity,
    send_counter: u64,
    seen: BTreeSet<u64>,
    /// Counters at or below this are too old to accept.
    floor: u64,
    sent: std::collections::BTreeMap<u64, Delivery>,
}

impl DmSession {
    pub fn peer(&self) -> &PublicIdentity {
        &self.peer
    }

    fn seal(&mut self, body: &DmBody) -> Result<(u64, Vec<u8>)> {
        let plain = postcard::to_allocvec(body)?;
        self.send_counter += 1;
        let nonce = self.send_counter;
        let mut out = vec![0u8; 8 + plain.len() + 16];
        out[..8].copy_from_slice(&nonce.to_be_bytes());
        let n = self.transport.write_message(nonce, &plain, &mut out[8..])?;
        out.truncate(8 + n);
        Ok((nonce, out))
    }

    /// Encrypts a message. Output = 8-byte counter + ciphertext. The send
    /// time is recorded so [`DmSession::delivery`] can report it.
    pub fn encrypt(&mut self, msg: &DmMessage) -> Result<Vec<u8>> {
        msg.validate()?;
        let (counter, out) = self.seal(&DmBody::Message(msg.clone()))?;
        self.sent.insert(counter, Delivery { sent_at: msg.sent_at, delivered_at: None });
        while self.sent.len() > DELIVERY_LOG {
            self.sent.pop_first();
        }
        Ok(out)
    }

    /// The counter of the last message we encrypted.
    pub fn last_sent(&self) -> u64 {
        self.send_counter
    }

    /// Sent / delivered times for one of our messages.
    pub fn delivery(&self, counter: u64) -> Option<Delivery> {
        self.sent.get(&counter).copied()
    }

    /// An encrypted "delivered" receipt for a message we received.
    pub fn receipt_for(&mut self, counter: u64, received_at: u64) -> Result<Vec<u8>> {
        Ok(self.seal(&DmBody::Receipt { counter, received_at })?.1)
    }

    /// Decrypts anything from the other side, in any order, each at most once.
    /// Receipts update [`DmSession::delivery`] automatically.
    pub fn open(&mut self, data: &[u8]) -> Result<DmEvent> {
        if data.len() < 8 + 16 {
            return Err(Error::Encoding);
        }
        let nonce = u64::from_be_bytes(data[..8].try_into().map_err(|_| Error::Encoding)?);
        if nonce <= self.floor || self.seen.contains(&nonce) {
            return Err(Error::Replay);
        }
        let mut plain = vec![0u8; data.len()];
        let n = self.transport.read_message(nonce, &data[8..], &mut plain)?;
        let body: DmBody = postcard::from_bytes(&plain[..n])?;
        let event = match body {
            DmBody::Message(msg) => {
                msg.validate()?;
                DmEvent::Message { counter: nonce, msg }
            }
            DmBody::Receipt { counter, received_at } => {
                if let Some(d) = self.sent.get_mut(&counter) {
                    d.delivered_at.get_or_insert(received_at);
                }
                DmEvent::Receipt { counter, received_at }
            }
        };
        self.seen.insert(nonce);
        while self.seen.len() > REPLAY_WINDOW {
            if let Some(oldest) = self.seen.pop_first() {
                self.floor = oldest;
            }
        }
        Ok(event)
    }

    /// Decrypts a message (convenience over [`DmSession::open`]). A receipt is
    /// processed but reported as `Error::Limit("receipt, not a message")`.
    pub fn decrypt(&mut self, data: &[u8]) -> Result<DmMessage> {
        match self.open(data)? {
            DmEvent::Message { msg, .. } => Ok(msg),
            DmEvent::Receipt { .. } => Err(Error::Limit("receipt, not a message")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::KeyKind;

    fn handshake(a: &Identity, b: &Identity) -> Result<(DmSession, DmSession)> {
        let (mut ia, m1) = DmHandshake::initiate(a, Some(b.id()))?;
        let mut rb = DmHandshake::respond(b)?;
        let m2 = rb.handle(&m1)?.expect("m2");
        let m3 = ia.handle(&m2)?.expect("m3");
        assert!(rb.handle(&m3)?.is_none());
        Ok((ia.into_session()?, rb.into_session()?))
    }

    #[test]
    fn full_conversation_out_of_order_and_no_replays() {
        let a = Identity::generate(KeyKind::Human, 1);
        let b = Identity::generate(KeyKind::Human, 1);
        let (mut sa, mut sb) = handshake(&a, &b).unwrap();
        assert_eq!(sa.peer().id(), b.id());
        assert_eq!(sb.peer().id(), a.id());

        let photo = MediaRef::for_bytes(b"jpeg", crate::post::MediaKind::Image, None, None);
        let m1 = sa.encrypt(&DmMessage::text(10, "Still on for Saturday?")).unwrap();
        let m2 = sa.encrypt(&DmMessage { sent_at: 11, text: "Here's the spot".into(), media: vec![photo] }).unwrap();

        // Arrive out of order.
        assert_eq!(sb.decrypt(&m2).unwrap().text, "Here's the spot");
        assert_eq!(sb.decrypt(&m1).unwrap().text, "Still on for Saturday?");
        assert_eq!(sb.decrypt(&m1).unwrap_err(), Error::Replay);

        let reply = sb.encrypt(&DmMessage::text(12, "Yes, bring gloves")).unwrap();
        assert_eq!(sa.decrypt(&reply).unwrap().text, "Yes, bring gloves");

        // Tampered ciphertext fails.
        let mut bad = sa.encrypt(&DmMessage::text(13, "hi")).unwrap();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(sb.decrypt(&bad).is_err());
    }

    #[test]
    fn delivery_receipts_record_sent_and_delivered_times() {
        let a = Identity::generate(KeyKind::Human, 1);
        let b = Identity::generate(KeyKind::Human, 1);
        let (mut sa, mut sb) = handshake(&a, &b).unwrap();

        let ct = sa.encrypt(&DmMessage::text(1_000, "6:30 at the dock")).unwrap();
        let mine = sa.last_sent();
        assert_eq!(sa.delivery(mine), Some(Delivery { sent_at: 1_000, delivered_at: None }));

        // Bob's phone gets it at 1_090 and answers with a receipt.
        let DmEvent::Message { counter, msg } = sb.open(&ct).unwrap() else { panic!() };
        assert_eq!(msg.sent_at, 1_000);
        let receipt = sb.receipt_for(counter, 1_090).unwrap();

        assert_eq!(sa.open(&receipt).unwrap(), DmEvent::Receipt { counter: mine, received_at: 1_090 });
        assert_eq!(sa.delivery(mine).unwrap().delivered_at, Some(1_090));
        // A replayed receipt is refused.
        assert_eq!(sa.open(&receipt).unwrap_err(), Error::Replay);
    }

    #[test]
    fn wrong_peer_is_detected() {
        let a = Identity::generate(KeyKind::Human, 1);
        let b = Identity::generate(KeyKind::Human, 1);
        let mallory = Identity::generate(KeyKind::Human, 1);
        // Alice wants Bob, Mallory answers.
        let (mut ia, m1) = DmHandshake::initiate(&a, Some(b.id())).unwrap();
        let mut rm = DmHandshake::respond(&mallory).unwrap();
        let m2 = rm.handle(&m1).unwrap().unwrap();
        assert_eq!(ia.handle(&m2).unwrap_err(), Error::PeerMismatch);
    }

    #[test]
    fn machines_cannot_dm() {
        let a = Identity::generate(KeyKind::Human, 1);
        let bot = Identity::generate(KeyKind::Machine, 1);
        assert_eq!(DmHandshake::initiate(&bot, Some(a.id())).err(), Some(Error::MachineNotAllowed));
        assert_eq!(DmHandshake::respond(&bot).err(), Some(Error::MachineNotAllowed));
    }
}
