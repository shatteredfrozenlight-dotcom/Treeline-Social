//! Saving the chat client to disk, encrypted, so private messages keep
//! working after the app closes or the phone restarts: the Olm account,
//! every conversation's ratchet, group keys, contacts, receipts and replay
//! protection.
//!
//! The whole snapshot is sealed with ChaCha20-Poly1305 under a 32-byte
//! vault key the app keeps (with a fresh random nonce each save); the
//! vodozemac pickles inside are encrypted again with the same key. A file
//! that's been changed, or opened with the wrong key, is refused.

use std::collections::{HashMap, HashSet, VecDeque};

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use treeline_core::identity::{Identity, KeyId, PublicIdentity};
use vodozemac::megolm::{GroupSession, GroupSessionPickle, InboundGroupSession, InboundGroupSessionPickle};
use vodozemac::olm::{Account, AccountPickle, Session, SessionPickle};
use zeroize::Zeroize;

use crate::client::{ChatClient, Delivery, Group, GroupId, GroupState, GroupStateV1, MessageId, SignedGroupState, SignedGroupStateV1};
use crate::keys::ChatKeys;
use crate::seal::Envelope;
use crate::ChatError;

const MAGIC: &[u8; 8] = b"TLCHAT01";
/// 2 since build 46 (groups with owners, admins and settings). Version 1
/// saves still open and are upgraded.
const VERSION: u32 = 2;

/// A group as saved since build 46.
#[derive(Serialize, Deserialize)]
struct GroupSave {
    state: GroupState,
    signed: Option<SignedGroupState>,
}

#[derive(Serialize, Deserialize)]
struct GroupSnap<S> {
    state: S,
    outer_keys: Vec<(u32, [u8; 32])>,
    outbound: String,
    outbound_started: u64,
    outbound_sent: u32,
    inbound: Vec<(KeyId, Vec<String>)>,
    seen: Vec<(String, u32)>,
}

/// Saved after the snapshot (build 45), so older saves still open and
/// older builds still read newer ones (they stop at the end of the snapshot).
#[derive(Serialize, Deserialize, Default)]
struct Extra {
    /// Group invites waiting for a yes or no: (group, from, state, when).
    invites: Vec<(GroupId, KeyId, SignedGroupStateV1, u64)>,
    /// Members still owed our group key (see `ChatClient::key_owed`).
    key_owed: Vec<(GroupId, Vec<KeyId>)>,
    /// Groups we said no to.
    declined: Vec<GroupId>,
}

/// What follows the snapshot since build 46.
#[derive(Serialize, Deserialize, Default)]
struct Extra2 {
    invites: Vec<(GroupId, KeyId, GroupState, Option<SignedGroupState>, u64)>,
    key_owed: Vec<(GroupId, Vec<KeyId>)>,
    state_owed: Vec<(GroupId, Vec<KeyId>)>,
    declined: Vec<GroupId>,
    left: Vec<(GroupId, u32)>,
}

#[derive(Serialize, Deserialize)]
struct Snapshot<S> {
    version: u32,
    me: PublicIdentity,
    account: String,
    envelope_sk: [u8; 32],
    my_keys: ChatKeys,
    contacts: Vec<ChatKeys>,
    explicit: Vec<KeyId>,
    sessions: Vec<(KeyId, Vec<String>)>,
    sent: Vec<(MessageId, KeyId, u64, Option<u64>)>,
    groups: Vec<(GroupId, GroupSnap<S>)>,
    pending_keys: Vec<(KeyId, GroupId, u32, Vec<u8>)>,
    pending_group: Vec<Envelope>,
    seen: Vec<([u8; 32], u64)>,
    used_base_keys: Vec<[u8; 32]>,
    send_receipts: bool,
}

/// Seals `plain` under `key`: magic, nonce, ciphertext.
pub fn seal_bytes(key: &[u8; 32], plain: &[u8]) -> Result<Vec<u8>, ChatError> {
    let mut nonce = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let ct = ChaCha20Poly1305::new(Key::from_slice(key))
        .encrypt(Nonce::from_slice(&nonce), chacha20poly1305::aead::Payload { msg: plain, aad: MAGIC })
        .map_err(|_| ChatError::Crypto)?;
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&nonce);
    out.extend(ct);
    Ok(out)
}

/// Opens what `seal_bytes` made; fails on a wrong key or any change.
pub fn open_bytes(key: &[u8; 32], sealed: &[u8]) -> Result<Vec<u8>, ChatError> {
    if sealed.len() < MAGIC.len() + 12 + 16 || &sealed[..8] != MAGIC {
        return Err(ChatError::Crypto);
    }
    ChaCha20Poly1305::new(Key::from_slice(key))
        .decrypt(Nonce::from_slice(&sealed[8..20]), chacha20poly1305::aead::Payload { msg: &sealed[20..], aad: MAGIC })
        .map_err(|_| ChatError::Crypto)
}

impl ChatClient {
    /// Everything needed to carry on every conversation, sealed under `key`.
    pub fn save(&self, key: &[u8; 32]) -> Result<Vec<u8>, ChatError> {
        let p = self;
        let snap = Snapshot {
            version: VERSION,
            me: p.me.clone(),
            account: p.account.pickle().encrypt(key),
            envelope_sk: p.envelope_sk,
            my_keys: p.my_keys.clone(),
            contacts: p.contacts.values().cloned().collect(),
            explicit: p.explicit.iter().copied().collect(),
            sessions: p
                .sessions
                .iter()
                .map(|(k, v)| (*k, v.iter().map(|s| s.pickle().encrypt(key)).collect()))
                .collect(),
            sent: p.sent.iter().map(|(id, d)| (*id, d.to, d.sent_at, d.delivered_at)).collect(),
            groups: p
                .groups
                .iter()
                .map(|(id, g)| {
                    (
                        *id,
                        GroupSnap {
                            state: GroupSave { state: g.state.clone(), signed: g.signed.clone() },
                            outer_keys: g.outer_keys.clone(),
                            outbound: g.outbound.pickle().encrypt(key),
                            outbound_started: g.outbound_started,
                            outbound_sent: g.outbound_sent,
                            inbound: g
                                .inbound
                                .iter()
                                .map(|(k, v)| (*k, v.iter().map(|s| s.pickle().encrypt(key)).collect()))
                                .collect(),
                            seen: g.seen.iter().cloned().collect(),
                        },
                    )
                })
                .collect(),
            pending_keys: p.pending_keys.iter().cloned().collect(),
            pending_group: p.pending_group.iter().cloned().collect(),
            seen: p.seen.iter().map(|(k, v)| (*k, *v)).collect(),
            used_base_keys: p.used_base_keys.iter().copied().collect(),
            send_receipts: p.send_receipts,
        };
        let mut plain = postcard::to_allocvec(&snap).map_err(|_| ChatError::Crypto)?;
        let extra = Extra2 {
            invites: p.invites.iter().map(|(g, (f, st, sg, t))| (*g, *f, st.clone(), sg.clone(), *t)).collect(),
            key_owed: p.key_owed.iter().map(|(g, s)| (*g, s.iter().copied().collect())).collect(),
            state_owed: p.state_owed.iter().map(|(g, s)| (*g, s.iter().copied().collect())).collect(),
            declined: p.declined.iter().copied().collect(),
            left: p.left.iter().map(|(g, e)| (*g, *e)).collect(),
        };
        plain.extend(postcard::to_allocvec(&extra).map_err(|_| ChatError::Crypto)?);
        let out = seal_bytes(key, &plain);
        plain.zeroize();
        out
    }

    /// Opens a saved client. Refused if the file was changed, the key is
    /// wrong, or it belongs to a different identity.
    pub fn restore(identity: &Identity, sealed: &[u8], key: &[u8; 32]) -> Result<ChatClient, ChatError> {
        let mut plain = open_bytes(key, sealed)?;
        let parsed = Self::parse_snapshot(&plain);
        plain.zeroize();
        let (snap, extra) = parsed.ok_or(ChatError::Crypto)?;
        if snap.me.sign_pk != identity.id() {
            return Err(ChatError::Crypto);
        }
        let account = Account::from_pickle(AccountPickle::from_encrypted(&snap.account, key).map_err(|_| ChatError::Crypto)?);
        let olm = |s: &String| -> Result<Session, ChatError> {
            Ok(Session::from_pickle(SessionPickle::from_encrypted(s, key).map_err(|_| ChatError::Crypto)?))
        };
        let mut sessions = HashMap::new();
        for (k, v) in &snap.sessions {
            sessions.insert(*k, v.iter().map(olm).collect::<Result<Vec<_>, _>>()?);
        }
        let mut groups = HashMap::new();
        for (id, g) in snap.groups {
            let outbound = GroupSession::from_pickle(GroupSessionPickle::from_encrypted(&g.outbound, key).map_err(|_| ChatError::Crypto)?);
            let mut inbound = HashMap::new();
            for (k, v) in g.inbound {
                let list = v
                    .iter()
                    .map(|s| {
                        InboundGroupSessionPickle::from_encrypted(s, key)
                            .map(InboundGroupSession::from_pickle)
                            .map_err(|_| ChatError::Crypto)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                inbound.insert(k, list);
            }
            groups.insert(
                id,
                Group {
                    state: g.state.state,
                    signed: g.state.signed,
                    outer_keys: g.outer_keys,
                    outbound,
                    outbound_started: g.outbound_started,
                    outbound_sent: g.outbound_sent,
                    inbound,
                    seen: g.seen.into_iter().collect::<HashSet<_>>(),
                },
            );
        }
        let contacts: HashMap<KeyId, ChatKeys> = snap.contacts.into_iter().map(|k| (k.owner_id(), k)).collect();
        let by_olm = contacts.iter().map(|(id, k)| (k.olm_identity, *id)).collect();
        Ok(ChatClient {
            me: snap.me,
            account,
            envelope_sk: snap.envelope_sk,
            my_keys: snap.my_keys,
            contacts,
            explicit: snap.explicit.into_iter().collect(),
            by_olm,
            sessions,
            sent: snap
                .sent
                .into_iter()
                .map(|(id, to, sent_at, delivered_at)| (id, Delivery { to, sent_at, delivered_at }))
                .collect(),
            groups,
            pending_keys: snap.pending_keys.into_iter().collect::<VecDeque<_>>(),
            pending_group: snap.pending_group.into_iter().collect::<VecDeque<_>>(),
            unopened: VecDeque::new(),
            seen: snap.seen.into_iter().collect(),
            used_base_keys: snap.used_base_keys.into_iter().collect(),
            send_receipts: snap.send_receipts,
            pow_bits: crate::seal::ENVELOPE_POW_BITS,
            generation: 0,
            invites: extra.invites.into_iter().map(|(g, f, st, sg, t)| (g, (f, st, sg, t))).collect(),
            key_owed: extra.key_owed.into_iter().map(|(g, v)| (g, v.into_iter().collect())).collect(),
            state_owed: extra.state_owed.into_iter().map(|(g, v)| (g, v.into_iter().collect())).collect(),
            declined: extra.declined.into_iter().collect(),
            left: extra.left.into_iter().collect(),
        })
    }

    /// Reads a save of either version; version 1 is upgraded.
    fn parse_snapshot(plain: &[u8]) -> Option<(Snapshot<GroupSave>, Extra2)> {
        let (version, _) = postcard::take_from_bytes::<u32>(plain).ok()?;
        match version {
            VERSION => {
                let (snap, rest) = postcard::take_from_bytes::<Snapshot<GroupSave>>(plain).ok()?;
                let extra = if rest.is_empty() { Extra2::default() } else { postcard::from_bytes(rest).unwrap_or_default() };
                Some((snap, extra))
            }
            1 => {
                let (old, rest) = postcard::take_from_bytes::<Snapshot<GroupStateV1>>(plain).ok()?;
                let extra: Extra = if rest.is_empty() { Extra::default() } else { postcard::from_bytes(rest).unwrap_or_default() };
                let snap = Snapshot {
                    version: VERSION,
                    me: old.me,
                    account: old.account,
                    envelope_sk: old.envelope_sk,
                    my_keys: old.my_keys,
                    contacts: old.contacts,
                    explicit: old.explicit,
                    sessions: old.sessions,
                    sent: old.sent,
                    groups: old
                        .groups
                        .into_iter()
                        .map(|(id, g)| {
                            (
                                id,
                                GroupSnap {
                                    state: GroupSave { state: g.state.upgrade(), signed: None },
                                    outer_keys: g.outer_keys,
                                    outbound: g.outbound,
                                    outbound_started: g.outbound_started,
                                    outbound_sent: g.outbound_sent,
                                    inbound: g.inbound,
                                    seen: g.seen,
                                },
                            )
                        })
                        .collect(),
                    pending_keys: old.pending_keys,
                    pending_group: old.pending_group,
                    seen: old.seen,
                    used_base_keys: old.used_base_keys,
                    send_receipts: old.send_receipts,
                };
                let extra = Extra2 {
                    invites: extra
                        .invites
                        .into_iter()
                        .filter_map(|(g, f, st, t)| st.verify_and_upgrade().ok().map(|s| (g, f, s, None, t)))
                        .collect(),
                    key_owed: extra.key_owed,
                    state_owed: vec![],
                    declined: extra.declined,
                    left: vec![],
                };
                Some((snap, extra))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use treeline_core::identity::KeyKind;

    /// A save from build 45 or older (version 1, one-admin groups) opens,
    /// and its groups come back with the old admin as owner.
    #[test]
    fn a_version_1_save_opens_and_upgrades_its_groups() {
        let a = Identity::generate(KeyKind::Human, 1_790_000_000);
        let b = Identity::generate(KeyKind::Human, 1_790_000_000);
        let mut ca = ChatClient::new(&a, 1_790_000_000).unwrap();
        let cb = ChatClient::new(&b, 1_790_000_000).unwrap();
        ca.add_contact(cb.keys()).unwrap();
        let (gid, _) = ca.create_group(&a, "Old crew", &[b.id()], false, 1_790_000_000).unwrap();
        let key = [9u8; 32];
        // Write it the way version 1 did.
        let plain = open_bytes(&key, &ca.save(&key).unwrap()).unwrap();
        let (snap, _) = ChatClient::parse_snapshot(&plain).unwrap();
        let old = Snapshot::<GroupStateV1> {
            version: 1,
            me: snap.me,
            account: snap.account,
            envelope_sk: snap.envelope_sk,
            my_keys: snap.my_keys,
            contacts: snap.contacts,
            explicit: snap.explicit,
            sessions: snap.sessions,
            sent: snap.sent,
            groups: snap
                .groups
                .into_iter()
                .map(|(id, g)| {
                    let s = g.state.state;
                    let v1 = GroupStateV1 {
                        id: s.id,
                        name: s.name,
                        admin: s.signer,
                        epoch: s.epoch,
                        members: s.members,
                        allows_machines: s.allows_machines,
                        outer_key: s.outer_key,
                    };
                    (
                        id,
                        GroupSnap {
                            state: v1,
                            outer_keys: g.outer_keys,
                            outbound: g.outbound,
                            outbound_started: g.outbound_started,
                            outbound_sent: g.outbound_sent,
                            inbound: g.inbound,
                            seen: g.seen,
                        },
                    )
                })
                .collect(),
            pending_keys: snap.pending_keys,
            pending_group: snap.pending_group,
            seen: snap.seen,
            used_base_keys: snap.used_base_keys,
            send_receipts: snap.send_receipts,
        };
        let mut bytes = postcard::to_allocvec(&old).unwrap();
        bytes.extend(postcard::to_allocvec(&Extra::default()).unwrap());
        let sealed = seal_bytes(&key, &bytes).unwrap();
        let back = ChatClient::restore(&a, &sealed, &key).unwrap();
        let st = back.group_state(&gid).unwrap();
        assert_eq!((st.name.as_str(), st.owner, st.members.len()), ("Old crew", a.id(), 2));
        assert!(st.admins.is_empty() && !st.closed && !st.only_admins_post);
    }
}
