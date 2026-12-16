//! Private messages on disk: the chat state (Olm account, every
//! conversation's ratchet, group keys, receipts, replay protection) and the
//! message history, sealed with ChaCha20-Poly1305 under this device's own
//! vault key. Saved whenever they change, so messages keep working and your
//! conversations are still there after the app closes or the phone restarts.
//!
//! The vault key is random, made on first run and kept next to your
//! identity in the app's private folder (owner-only on Linux; the app's own
//! sandbox on Android, never backed up).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use rand::RngCore;
use serde::{Deserialize, Serialize};
use treeline_chat::client::GroupId;
use treeline_chat::vault::{open_bytes, seal_bytes};
use treeline_core::identity::KeyId;
use treeline_net::service::Service;

use crate::session::{ChatItem, GroupMeta};

const KEY_FILE: &str = "chat.key";
const VAULT_FILE: &str = "chat.vault";
const VERSION: u32 = 3;
/// Messages kept per conversation (oldest go first).
pub const HISTORY_PER_THREAD: usize = 5_000;

#[derive(Serialize, Deserialize)]
struct VaultFile {
    version: u32,
    /// Already sealed by `ChatClient::save`.
    client: Vec<u8>,
    threads: Vec<(KeyId, Vec<ChatItem>)>,
    groups: Vec<(GroupId, GroupMeta)>,
}

/// Build 19-20 vaults (messages had no reactions yet), still readable.
#[derive(Deserialize)]
struct ItemV1 {
    mine: bool,
    from: String,
    text: String,
    sent_at: u64,
    received_at: Option<u64>,
    delivered_at: Option<u64>,
    id: String,
    machine: bool,
}

#[derive(Deserialize)]
struct GroupV1 {
    name: String,
    items: Vec<ItemV1>,
}

#[derive(Deserialize)]
struct VaultFileV1 {
    version: u32,
    client: Vec<u8>,
    threads: Vec<(KeyId, Vec<ItemV1>)>,
    groups: Vec<(GroupId, GroupV1)>,
}

impl From<ItemV1> for ChatItem {
    fn from(i: ItemV1) -> Self {
        ChatItem {
            mine: i.mine,
            from: i.from,
            text: i.text,
            sent_at: i.sent_at,
            received_at: i.received_at,
            delivered_at: i.delivered_at,
            id: i.id,
            machine: i.machine,
            reactions: Default::default(),
            media: Vec::new(),
        }
    }
}

/// Build 21-23 vaults (messages had no attachments yet), still readable.
#[derive(Deserialize)]
struct ItemV2 {
    mine: bool,
    from: String,
    text: String,
    sent_at: u64,
    received_at: Option<u64>,
    delivered_at: Option<u64>,
    id: String,
    machine: bool,
    reactions: std::collections::BTreeMap<String, u8>,
}

#[derive(Deserialize)]
struct GroupV2 {
    name: String,
    items: Vec<ItemV2>,
}

#[derive(Deserialize)]
struct VaultFileV2 {
    version: u32,
    client: Vec<u8>,
    threads: Vec<(KeyId, Vec<ItemV2>)>,
    groups: Vec<(GroupId, GroupV2)>,
}

impl From<ItemV2> for ChatItem {
    fn from(i: ItemV2) -> Self {
        ChatItem {
            mine: i.mine,
            from: i.from,
            text: i.text,
            sent_at: i.sent_at,
            received_at: i.received_at,
            delivered_at: i.delivered_at,
            id: i.id,
            machine: i.machine,
            reactions: i.reactions,
            media: Vec::new(),
        }
    }
}

fn decode(plain: &[u8]) -> Option<VaultFile> {
    if let Ok(f) = postcard::from_bytes::<VaultFile>(plain)
        && f.version == VERSION
    {
        return Some(f);
    }
    if let Ok(v2) = postcard::from_bytes::<VaultFileV2>(plain)
        && v2.version == 2
    {
        return Some(VaultFile {
            version: VERSION,
            client: v2.client,
            threads: v2.threads.into_iter().map(|(k, v)| (k, v.into_iter().map(Into::into).collect())).collect(),
            groups: v2
                .groups
                .into_iter()
                .map(|(k, g)| (k, GroupMeta { name: g.name, items: g.items.into_iter().map(Into::into).collect() }))
                .collect(),
        });
    }
    let v1: VaultFileV1 = postcard::from_bytes(plain).ok()?;
    (v1.version == 1).then(|| VaultFile {
        version: VERSION,
        client: v1.client,
        threads: v1.threads.into_iter().map(|(k, v)| (k, v.into_iter().map(Into::into).collect())).collect(),
        groups: v1
            .groups
            .into_iter()
            .map(|(k, g)| (k, GroupMeta { name: g.name, items: g.items.into_iter().map(Into::into).collect() }))
            .collect(),
    })
}

/// This device's vault key (made on first use).
pub fn vault_key(dir: &Path) -> [u8; 32] {
    let path = dir.join(KEY_FILE);
    if let Ok(b) = fs::read(&path)
        && let Ok(k) = <[u8; 32]>::try_from(b.as_slice())
    {
        return k;
    }
    if path.exists() {
        // Damaged: keep it (and the vault it opens) aside rather than lose them.
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = fs::rename(&path, dir.join(format!("{KEY_FILE}.unreadable-{t}")));
        let _ = fs::rename(dir.join(VAULT_FILE), dir.join(format!("{VAULT_FILE}.unreadable-{t}")));
    }
    let mut k = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut k);
    let _ = crate::store::private_dir(dir);
    let _ = crate::store::write_private(&path, &k);
    k
}

pub fn save(
    dir: &Path,
    key: &[u8; 32],
    svc: &Service,
    threads: &HashMap<KeyId, Vec<ChatItem>>,
    groups: &HashMap<GroupId, GroupMeta>,
) -> io::Result<()> {
    let client = svc.save_chat(key).map_err(|e| io::Error::other(e.to_string()))?;
    let trim = |v: &Vec<ChatItem>| v[v.len().saturating_sub(HISTORY_PER_THREAD)..].to_vec();
    let file = VaultFile {
        version: VERSION,
        client,
        threads: threads.iter().map(|(k, v)| (*k, trim(v))).collect(),
        groups: groups
            .iter()
            .map(|(k, g)| (*k, GroupMeta { name: g.name.clone(), items: trim(&g.items) }))
            .collect(),
    };
    let plain = postcard::to_allocvec(&file).map_err(io::Error::other)?;
    let sealed = seal_bytes(key, &plain).map_err(|e| io::Error::other(e.to_string()))?;
    crate::store::write_private(&dir.join(VAULT_FILE), &sealed)
}

/// Puts back the chat state and returns the history, if there's a vault
/// this device can open.
#[allow(clippy::type_complexity)]
pub fn load(
    dir: &Path,
    key: &[u8; 32],
    svc: &mut Service,
) -> Option<(HashMap<KeyId, Vec<ChatItem>>, HashMap<GroupId, GroupMeta>)> {
    let sealed = fs::read(dir.join(VAULT_FILE)).ok()?;
    let plain = open_bytes(key, &sealed).ok()?;
    let file = decode(&plain)?;
    if !svc.restore_chat(&file.client, key) {
        return None;
    }
    Some((file.threads.into_iter().collect(), file.groups.into_iter().collect()))
}
