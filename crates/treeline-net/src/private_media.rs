//! Private attachments (photos, voice notes, videos, files in DMs and group
//! chats) being put back together from the pieces that arrive as sealed
//! mail.
//!
//! The pieces are only accepted from the person who sent the message that
//! names the file, only add up to a file whose SHA-256 matches that name,
//! and are kept within a memory budget. These files never go into the
//! public media store: nobody can ask this device for them by hash.

use std::collections::HashMap;

use treeline_chat::client::{GroupId, MAX_MEDIA_PARTS, MAX_PRIVATE_MEDIA_BYTES};
use treeline_core::identity::KeyId;
use treeline_core::post::MediaRef;

/// Half-arrived files kept at once, and their bytes all together.
const MAX_PARTIALS: usize = 48;
const MAX_PARTIAL_BYTES: usize = 48 * 1024 * 1024;
/// Half-arrived files from any one person.
const MAX_PARTIALS_EACH: usize = 8;
/// Files named in messages but not yet complete.
const MAX_EXPECTED: usize = 512;
/// Pieces still missing after this long are given up on (sealed mail lasts 7 days).
const GIVE_UP_SECS: u64 = 8 * 86_400;

struct Partial {
    from: KeyId,
    group: Option<GroupId>,
    parts: Vec<Option<Vec<u8>>>,
    bytes: usize,
    started: u64,
}

/// A file that arrived whole and matches its name.
pub struct Arrived {
    pub media: MediaRef,
    pub from: KeyId,
    pub group: Option<GroupId>,
    pub bytes: Vec<u8>,
}

/// A file is tracked per sender and chat, not just by its hash: two people
/// sending the same picture, or someone who knows a file's hash sending
/// junk pieces for it first, can't get in the way of anyone else's copy.
type Key = ([u8; 32], KeyId, Option<GroupId>);

#[derive(Default)]
pub struct PrivateMedia {
    /// Named in a message: (the file, who sent it, which chat, when).
    expected: HashMap<Key, (MediaRef, KeyId, Option<GroupId>, u64)>,
    partial: HashMap<Key, Partial>,
}

impl PrivateMedia {
    /// A message named these files.
    pub fn expect(&mut self, media: &[MediaRef], from: KeyId, group: Option<GroupId>, now: u64) -> Vec<Arrived> {
        let mut out = Vec::new();
        for m in media {
            if m.size == 0 || m.size as usize > MAX_PRIVATE_MEDIA_BYTES {
                continue;
            }
            if self.expected.len() >= MAX_EXPECTED {
                self.drop_oldest_expected();
            }
            let key = (m.hash, from, group);
            self.expected.entry(key).or_insert((m.clone(), from, group, now));
            // The pieces may have got here first.
            if let Some(a) = self.try_finish(key) {
                out.push(a);
            }
        }
        out
    }

    /// One piece arrived.
    #[allow(clippy::too_many_arguments)]
    pub fn part(&mut self, from: KeyId, group: Option<GroupId>, media: [u8; 32], index: u16, count: u16, bytes: Vec<u8>, now: u64) -> Option<Arrived> {
        if count == 0 || count > MAX_MEDIA_PARTS || index >= count {
            return None;
        }
        let media = (media, from, group);
        if let Some((m, f, g, _)) = self.expected.get(&media) {
            // Only from whoever sent the message, in the same chat, and no
            // more pieces than the file's size needs.
            let need = (m.size as usize).div_ceil(treeline_chat::client::MEDIA_PART_BYTES) as u16;
            if *f != from || *g != group || count != need {
                return None;
            }
        }
        if !self.partial.contains_key(&media) {
            let total: usize = self.partial.values().map(|p| p.bytes).sum();
            // Nobody gets more than a share of the room, so one sender
            // can't fill it and keep everyone else's files out.
            let theirs = self.partial.values().filter(|p| p.from == from).count();
            if self.partial.len() >= MAX_PARTIALS || theirs >= MAX_PARTIALS_EACH || total + bytes.len() > MAX_PARTIAL_BYTES {
                return None;
            }
            self.partial.insert(media, Partial { from, group, parts: vec![None; count as usize], bytes: 0, started: now });
        }
        let p = self.partial.get_mut(&media)?;
        if p.from != from || p.group != group || p.parts.len() != count as usize {
            return None;
        }
        let slot = &mut p.parts[index as usize];
        if slot.is_none() {
            if p.bytes + bytes.len() > MAX_PRIVATE_MEDIA_BYTES {
                self.partial.remove(&media);
                return None;
            }
            p.bytes += bytes.len();
            *slot = Some(bytes);
        }
        self.try_finish(media)
    }

    fn try_finish(&mut self, media: Key) -> Option<Arrived> {
        let p = self.partial.get(&media)?;
        if !p.parts.iter().all(Option::is_some) {
            return None;
        }
        // Whole, but which file it is (and so how to check it) comes with
        // its message: wait for that.
        let (m, from, group, _) = self.expected.get(&media)?.clone();
        let p = self.partial.remove(&media)?;
        let bytes: Vec<u8> = p.parts.into_iter().flatten().flatten().collect();
        self.expected.remove(&media);
        if from != p.from || group != p.group || !m.matches(&bytes) {
            return None;
        }
        Some(Arrived { media: m, from, group, bytes })
    }

    fn drop_oldest_expected(&mut self) {
        if let Some(k) = self.expected.iter().min_by_key(|(_, v)| v.3).map(|(k, _)| *k) {
            self.expected.remove(&k);
        }
    }

    /// Forgets files whose pieces never all came.
    pub fn tidy(&mut self, now: u64) {
        self.partial.retain(|_, p| now.saturating_sub(p.started) < GIVE_UP_SECS);
        self.expected.retain(|_, e| now.saturating_sub(e.3) < GIVE_UP_SECS);
    }

    /// Files still arriving (for "photo arriving…").
    pub fn waiting(&self) -> usize {
        self.expected.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use treeline_core::post::MediaKind;

    #[test]
    fn someone_else_sending_pieces_for_the_same_file_first_cannot_block_it() {
        let file = vec![7u8; 60_000]; // two pieces
        let m = MediaRef::for_bytes(&file, MediaKind::Image, None, None);
        let (friend, stranger) = ([1u8; 32], [2u8; 32]);
        let mut pm = PrivateMedia::default();
        // A stranger who knows the hash sends junk for it first.
        assert!(pm.part(stranger, None, m.hash, 0, 2, vec![0; 49_152], 1).is_none());
        assert!(pm.part(stranger, None, m.hash, 1, 2, vec![0; 10_848], 1).is_none());
        // The friend's message names it, then the real pieces come.
        assert!(pm.expect(std::slice::from_ref(&m), friend, None, 2).is_empty());
        assert!(pm.part(friend, None, m.hash, 0, 2, file[..49_152].to_vec(), 2).is_none());
        let got = pm.part(friend, None, m.hash, 1, 2, file[49_152..].to_vec(), 2).expect("arrives");
        assert_eq!(got.bytes, file);
        assert_eq!(got.from, friend);
    }

    #[test]
    fn one_sender_cannot_fill_the_room_for_everyone() {
        let mut pm = PrivateMedia::default();
        let spam = [9u8; 32];
        for i in 0..40u8 {
            pm.part(spam, None, [i; 32], 0, 2, vec![0; 100], 1);
        }
        assert_eq!(pm.partial.len(), MAX_PARTIALS_EACH);
        let file = vec![3u8; 70_000];
        let m = MediaRef::for_bytes(&file, MediaKind::Image, None, None);
        pm.expect(std::slice::from_ref(&m), [1u8; 32], None, 1);
        pm.part([1u8; 32], None, m.hash, 0, 2, file[..49_152].to_vec(), 1);
        assert!(pm.part([1u8; 32], None, m.hash, 1, 2, file[49_152..].to_vec(), 1).is_some());
    }
}
