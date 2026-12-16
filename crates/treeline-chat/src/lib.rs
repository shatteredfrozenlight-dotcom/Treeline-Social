//! # treeline-chat
//!
//! Private conversations: end-to-end encrypted direct messages and group
//! chats that only their members can read, carried across the mesh by phones
//! that can't see what they're carrying, or who it's from or for.
//!
//! - **DMs:** Olm (Double Ratchet) from vodozemac 0.10, Matrix's audited Rust
//!   library. Every message gets a new key, so a stolen key can't unlock past
//!   messages. Works when the other person is out of range: the message waits
//!   on the mesh until it reaches them.
//! - **Groups:** Megolm, also from vodozemac. Each member has their own
//!   sender key, handed to the other members privately over Olm. The admin
//!   signs the member list. Removing someone changes the group's keys, so they
//!   can't read anything sent after.
//! - **Sealed envelopes** ([`seal`]) hide the sender, recipient, conversation
//!   and length from everyone in between.
//! - **AI members** (machine keys) can be in groups that allow them, are
//!   always labelled, and can never send or receive DMs.
//!
//! Public posts are a separate system (`treeline-core`) and stay public.

pub mod client;
pub mod keys;
pub mod relay;
pub mod seal;
pub mod vault;

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ChatError {
    #[error("{0}")]
    Core(treeline_core::Error),
    #[error("a key is weak or invalid")]
    WeakKey,
    #[error("no chat keys for that person yet")]
    UnknownContact,
    #[error("AI/machine accounts can't use direct messages")]
    MachineNotAllowed,
    #[error("message too large")]
    TooLarge,
    #[error("encryption failed")]
    Crypto,
    #[error("encoding failed")]
    Encoding,
    #[error("envelope rejected: {0}")]
    BadEnvelope(&'static str),
    #[error("group error: {0}")]
    Group(&'static str),
}
