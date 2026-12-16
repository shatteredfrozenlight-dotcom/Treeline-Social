//! Community alerts (build 45): urgent, local warnings such as a fire, a
//! flood or a road closure, for when the phone networks are down.
//!
//! An alert travels through the mesh like a post, but:
//!
//! - **It goes first** when devices meet, and travels further: up to
//!   [`FAR_HOPS`] when its author is someone this device trusts (met in
//!   person, or vouched for by people it met), or when people it trusts
//!   confirm it ("I see this too"). Otherwise it goes [`NEAR_HOPS`], as far
//!   as an ordinary post, and shows quietly as unverified. Every device
//!   decides this for itself, from its own trust, and all strangers together
//!   share one small allowance on each device, so a swarm of fake accounts
//!   gets no reach and no attention.
//! - **It can't carry garbage.** Plain words only, in a fixed category: no
//!   photos, no links or web addresses, no email addresses, no phone
//!   numbers, no long codes, no invisible characters ([`check_words`]). Every
//!   device enforces this when it receives one and drops what breaks it, so
//!   a modified app can't push one through either.
//! - **It costs effort.** Around 15 to 30 seconds of a phone's computing
//!   ([`ALERT_POW_BITS`]), and at most [`PER_PERSON_PER_DAY`] new alerts
//!   from one person in a day.
//! - **It expires** (at most 24 hours) and only its author can update it or
//!   call the all-clear, which replaces it everywhere it has reached.
//! - **People can weigh in:** "I see this too" or "False alarm". Votes from
//!   people you trust decide how loudly it shows.

use std::collections::HashMap;

use ed25519_dalek::Signature;
use serde::{Deserialize, Serialize};

use crate::identity::{verifying_key, Identity, KeyId, KeyKind, PublicIdentity};
use crate::pow::leading_zero_bits;
use crate::{Error, Result};

const ALERT_DOMAIN: &[u8] = b"treeline/alert/v1";
const POW_DOMAIN: &[u8] = b"tl/alert-pow";
const VOTE_DOMAIN: &[u8] = b"treeline/alert-vote/v1";
const KEY_DOMAIN: &[u8] = b"treeline/alert-key/v1";

/// The categories, by number. The number travels; the words are for screens.
pub const KINDS: [&str; 7] = ["Fire", "Flood", "Power out", "Road closed", "Shelter / help", "Missing person", "Other danger"];
pub const TEXT_MAX_CHARS: usize = 280;
pub const AREA_MAX_CHARS: usize = 60;
/// The longest an alert can last; renew it with an update.
pub const MAX_LIFETIME_SECS: u64 = 24 * 3600;
/// Proof of work for an alert: about 2^28 tries. Spread over a phone's
/// cores that's around 15 to 30 seconds; a few seconds on a computer. A
/// post takes a fraction of a second. For anyone mass-producing alerts it
/// costs about half a minute of one core each, every time.
pub const ALERT_POW_BITS: u8 = 28;
/// New alerts one person can send in a day (updates to them don't count).
pub const PER_PERSON_PER_DAY: usize = 2;
/// Updates to one alert, all-clear included.
pub const MAX_UPDATES: u32 = 12;
/// How far a trusted (or confirmed) alert travels, in hops.
pub const FAR_HOPS: u8 = 20;
/// How far an unverified one travels: as far as an ordinary post.
pub const NEAR_HOPS: u8 = 7;
/// New alerts a device accepts per hour from all strangers together
/// (authors it doesn't trust), after a first handful.
pub const STRANGER_ALERTS_BURST: u32 = 20;
pub const STRANGER_ALERTS_PER_HOUR: u32 = 20;
/// Confirmations from people you trust that make an alert trusted.
pub const CONFIRMS_TO_TRUST: usize = 2;
/// "False alarm" votes from people you trust that demote it.
pub const FALSE_TO_DEMOTE: usize = 2;
pub const MAX_ALERTS: usize = 2_000;
pub const MAX_VOTES_PER_ALERT: usize = 300;
const CLOCK_SLACK_SECS: u64 = 300;

pub type SeriesId = [u8; 16];
/// One alert and all its updates share this: (author, series).
pub type AlertKey = [u8; 32];

/// What the author fills in, before the work and the signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlertDraft {
    pub series: SeriesId,
    /// 0 for the first; each update counts up.
    pub seq: u32,
    pub kind: u8,
    pub area: String,
    pub text: String,
    pub at: u64,
    pub expires_at: u64,
    /// "All clear": the danger is over.
    pub all_clear: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alert {
    pub author: PublicIdentity,
    pub draft: AlertDraft,
    pub nonce: u64,
    pub sig: Signature,
}

/// The alert's content, hashed once.
fn digest(author: &PublicIdentity, d: &AlertDraft) -> [u8; 32] {
    let b = postcard::to_allocvec(&(author, d)).unwrap_or_default();
    crate::sha256(&[ALERT_DOMAIN, &b])
}

/// One try of the work: the digest and a counter, which fit in a single
/// SHA-256 block, so each try costs the same however long the alert is.
fn try_work(digest: &[u8; 32], nonce: u64) -> [u8; 32] {
    crate::sha256(&[POW_DOMAIN, digest, &nonce.to_le_bytes()])
}

fn work(author: &PublicIdentity, d: &AlertDraft, nonce: u64) -> [u8; 32] {
    try_work(&digest(author, d), nonce)
}

/// The key one alert and its updates share.
pub fn alert_key(author: &KeyId, series: &SeriesId) -> AlertKey {
    crate::sha256(&[KEY_DOMAIN, author, series])
}

/// Finds the proof of work for a draft, on every core the device has (up
/// to 8), so a real person waits a fraction as long. Someone mass-producing
/// alerts gains nothing from this: they use all their cores anyway. Needs
/// only the public identity, so apps can do it without holding anything up.
pub fn mine(author: &PublicIdentity, d: &AlertDraft, bits: u8) -> u64 {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 8);
    let start: u64 = rand::random();
    // The content is hashed once; each try only adds the counter.
    let prefix = digest(author, d);
    let found = AtomicBool::new(false);
    let answer = AtomicU64::new(0);
    std::thread::scope(|sc| {
        for t in 0..threads as u64 {
            let (found, answer, prefix) = (&found, &answer, &prefix);
            sc.spawn(move || {
                let mut nonce = start.wrapping_add(t);
                let mut n: u32 = 0;
                loop {
                    if leading_zero_bits(&try_work(prefix, nonce)) >= bits {
                        if !found.swap(true, Ordering::SeqCst) {
                            answer.store(nonce, Ordering::SeqCst);
                        }
                        return;
                    }
                    nonce = nonce.wrapping_add(threads as u64);
                    n = n.wrapping_add(1);
                    if n.is_multiple_of(4096) && found.load(Ordering::Relaxed) {
                        return;
                    }
                }
            });
        }
    });
    answer.load(Ordering::SeqCst)
}

impl AlertDraft {
    /// Checks what a person typed: the same rules every device applies.
    pub fn check(&self, now: u64) -> Result<()> {
        if self.kind as usize >= KINDS.len() {
            return Err(Error::Limit("pick what kind of alert it is"));
        }
        let area = self.area.trim();
        if area.is_empty() || area.chars().count() > AREA_MAX_CHARS {
            return Err(Error::Limit("say where, in up to 60 characters (a neighbourhood, a road, a town)"));
        }
        if self.text.trim().is_empty() || self.text.chars().count() > TEXT_MAX_CHARS {
            return Err(Error::Limit("say what's happening, in up to 280 characters"));
        }
        if area != self.area || self.text.trim() != self.text {
            return Err(Error::Limit("no spaces at the start or end"));
        }
        check_words(&self.area).map_err(Error::Limit)?;
        check_words(&self.text).map_err(Error::Limit)?;
        if self.expires_at <= self.at || self.expires_at - self.at > MAX_LIFETIME_SECS {
            return Err(Error::Limit("an alert lasts up to 24 hours"));
        }
        if self.at > now + CLOCK_SLACK_SECS {
            return Err(Error::Limit("from the future"));
        }
        if self.seq > MAX_UPDATES {
            return Err(Error::Limit("that alert has been updated as often as it can be: send a new one"));
        }
        Ok(())
    }
}

impl Alert {
    /// Signs a draft whose work is done (see [`mine`]).
    pub fn seal(me: &Identity, draft: AlertDraft, nonce: u64) -> Result<Self> {
        if me.public().kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        let h = work(me.public(), &draft, nonce);
        Ok(Alert { author: me.public().clone(), draft, nonce, sig: me.sign(&h) })
    }

    /// Drafts, works and signs in one go (tests, and anything that can wait).
    pub fn create(me: &Identity, draft: AlertDraft, now: u64, bits: u8) -> Result<Self> {
        draft.check(now)?;
        let nonce = mine(me.public(), &draft, bits);
        Self::seal(me, draft, nonce)
    }

    pub fn author_id(&self) -> KeyId {
        self.author.sign_pk
    }

    pub fn key(&self) -> AlertKey {
        alert_key(&self.author.sign_pk, &self.draft.series)
    }

    pub fn verify(&self, bits: u8, now: u64) -> Result<()> {
        self.author.verify()?;
        if self.author.kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        self.draft.check(now)?;
        let h = work(&self.author, &self.draft, self.nonce);
        let have = leading_zero_bits(&h);
        if have < bits {
            return Err(Error::InsufficientWork { have, need: bits });
        }
        verifying_key(&self.author.sign_pk)?.verify_strict(&h, &self.sig).map_err(|_| Error::BadSignature)
    }
}

/// Plain words only. Every device checks this before keeping or passing on
/// an alert, so nothing to click, call, pay or scan can ride along.
pub fn check_words(s: &str) -> std::result::Result<(), &'static str> {
    const NO_LINKS: &str = "alerts can't have links, email addresses or web addresses";
    const NO_NUMBERS: &str = "alerts can't have phone numbers or long numbers: describe the place in words";
    for c in s.chars() {
        let invisible = matches!(c as u32,
            0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F
            | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0
            | 0xE0000..=0xE007F);
        if (c.is_control() && c != '\n') || invisible {
            return Err("alerts are plain text: no hidden or control characters");
        }
        // Look-alike "wide" letters and full stops, used to dodge filters.
        if ('\u{FF01}'..='\u{FF5E}').contains(&c) || matches!(c, '\u{3002}' | '\u{FF61}' | '\u{2024}' | '\u{FE52}') {
            return Err("alerts are plain text: use ordinary letters and punctuation");
        }
    }
    if s.matches('\n').count() > 3 {
        return Err("keep it to a few lines");
    }
    let lower = s.to_lowercase();
    if lower.contains('@') || lower.contains("://") || lower.contains("www") || lower.contains("http") {
        return Err(NO_LINKS);
    }
    let squeezed: String = lower.chars().filter(|c| !c.is_whitespace()).collect();
    for spelled in ["dotcom", "dotca", "dotorg", "dotnet", "dotio", "dotxyz", "dotme", "dotinfo"] {
        if squeezed.contains(spelled) {
            return Err(NO_LINKS);
        }
    }
    // A web address: letters or digits, a dot, then two or more letters,
    // with no space between ("example.com", "bit.ly/x"). "St. John" and
    // "a.m." are fine.
    let chars: Vec<char> = lower.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if matches!(c, '.' | ',') && i > 0 && chars[i - 1].is_alphanumeric() {
            let after: String = chars[i + 1..].iter().take_while(|c| c.is_alphabetic()).collect();
            if after.chars().count() >= 2 {
                return Err(NO_LINKS);
            }
        }
    }
    // Phone numbers and other long numbers: seven or more digits in a run
    // of digits, spaces, dashes, dots, brackets or plus signs.
    let mut digits = 0;
    for c in s.chars() {
        if c.is_ascii_digit() {
            digits += 1;
            if digits >= 7 {
                return Err(NO_NUMBERS);
            }
        } else if !matches!(c, ' ' | '-' | '.' | '(' | ')' | '+' | '/') {
            digits = 0;
        }
    }
    // Long unbroken codes: wallet addresses, scrambled links, base64.
    if s.split_whitespace().any(|w| w.chars().count() >= 25) {
        return Err("alerts can't have long codes or addresses");
    }
    Ok(())
}

/// "I see this too" (1), "False alarm" (2), or taking your vote back (0).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlertVote {
    pub alert: AlertKey,
    pub says: u8,
    pub at: u64,
    pub voter: PublicIdentity,
    pub nonce: u64,
    pub sig: Signature,
}

pub const VOTE_CONFIRM: u8 = 1;
pub const VOTE_FALSE: u8 = 2;

fn vote_work(alert: &AlertKey, says: u8, at: u64, voter: &PublicIdentity, nonce: u64) -> [u8; 32] {
    let b = postcard::to_allocvec(&(alert, says, at, voter)).unwrap_or_default();
    crate::sha256(&[VOTE_DOMAIN, &b, &nonce.to_le_bytes()])
}

impl AlertVote {
    pub fn create(me: &Identity, alert: AlertKey, says: u8, now: u64, bits: u8) -> Result<Self> {
        if says > VOTE_FALSE {
            return Err(Error::Limit("unknown vote"));
        }
        if me.public().kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        let mut nonce: u64 = rand::random();
        let h = loop {
            let h = vote_work(&alert, says, now, me.public(), nonce);
            if leading_zero_bits(&h) >= bits {
                break h;
            }
            nonce = nonce.wrapping_add(1);
        };
        Ok(AlertVote { alert, says, at: now, voter: me.public().clone(), nonce, sig: me.sign(&h) })
    }

    pub fn voter_id(&self) -> KeyId {
        self.voter.sign_pk
    }

    pub fn verify(&self, bits: u8) -> Result<()> {
        self.voter.verify()?;
        if self.voter.kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        if self.says > VOTE_FALSE {
            return Err(Error::Limit("unknown vote"));
        }
        let h = vote_work(&self.alert, self.says, self.at, &self.voter, self.nonce);
        let have = leading_zero_bits(&h);
        if have < bits {
            return Err(Error::InsufficientWork { have, need: bits });
        }
        verifying_key(&self.voter.sign_pk)?.verify_strict(&h, &self.sig).map_err(|_| Error::BadSignature)
    }
}

/// One alert as this device holds it: the newest version, how many hops it
/// came, and everyone's newest vote.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HeldAlert {
    pub alert: Alert,
    pub hops: u8,
    pub votes: HashMap<KeyId, (AlertVote, u8)>,
    /// When this device first saw any version (for the order on screen).
    pub first_seen: u64,
    /// When the first version this device saw was written (for the
    /// two-a-day rule; updates keep it).
    pub started: u64,
}

impl HeldAlert {
    /// (confirmations, false-alarm votes), counting only voters `trusted` says yes to.
    pub fn tally(&self, trusted: impl Fn(&KeyId) -> bool) -> (usize, usize) {
        let mut c = (0, 0);
        for (k, (v, _)) in &self.votes {
            if !trusted(k) {
                continue;
            }
            match v.says {
                VOTE_CONFIRM => c.0 += 1,
                VOTE_FALSE => c.1 += 1,
                _ => {}
            }
        }
        c
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Took {
    Kept,
    Duplicate,
    Rejected(&'static str),
}

/// The alerts this device holds.
#[derive(Default, Serialize, Deserialize)]
pub struct Alerts {
    held: HashMap<AlertKey, HeldAlert>,
}

impl Alerts {
    pub fn get(&self, k: &AlertKey) -> Option<&HeldAlert> {
        self.held.get(k)
    }

    pub fn all(&self) -> impl Iterator<Item = &HeldAlert> {
        self.held.values()
    }

    /// Alerts from `who` started within a day of `at`.
    fn sent_around(&self, who: &KeyId, at: u64) -> usize {
        self.held
            .values()
            .filter(|h| h.alert.author_id() == *who && h.started.abs_diff(at) < 24 * 3600)
            .count()
    }

    /// Keeps an alert (already verified), or a newer version of one.
    pub fn take(&mut self, a: Alert, hops: u8, now: u64, keep_first: impl Fn(&KeyId) -> bool) -> Took {
        if a.draft.expires_at <= now {
            return Took::Rejected("that alert has expired");
        }
        let key = a.key();
        if let Some(h) = self.held.get_mut(&key) {
            if a.draft.seq <= h.alert.draft.seq {
                return Took::Duplicate;
            }
            h.alert = a;
            h.hops = hops;
            return Took::Kept;
        }
        if self.sent_around(&a.author_id(), a.draft.at) >= PER_PERSON_PER_DAY {
            return Took::Rejected("two alerts a day from one person");
        }
        if self.held.len() >= MAX_ALERTS {
            self.expire(now);
        }
        if self.held.len() >= MAX_ALERTS {
            // Make way: the oldest from someone we don't trust, or else the oldest.
            let victim = self
                .held
                .iter()
                .min_by_key(|(_, h)| (keep_first(&h.alert.author_id()), h.first_seen))
                .map(|(k, _)| *k);
            if let Some(k) = victim {
                self.held.remove(&k);
            }
        }
        let started = a.draft.at;
        self.held.insert(key, HeldAlert { alert: a, hops, votes: HashMap::new(), first_seen: now, started });
        Took::Kept
    }

    /// Keeps a vote (already verified) on an alert this device holds.
    pub fn vote(&mut self, v: AlertVote, hops: u8, keep_first: impl Fn(&KeyId) -> bool) -> Took {
        let Some(h) = self.held.get_mut(&v.alert) else { return Took::Duplicate };
        let who = v.voter_id();
        if who == h.alert.author_id() {
            return Took::Rejected("you can't vote on your own alert");
        }
        if h.votes.get(&who).is_some_and(|(old, _)| old.at >= v.at) {
            return Took::Duplicate;
        }
        if !h.votes.contains_key(&who) && h.votes.len() >= MAX_VOTES_PER_ALERT {
            let victim = h
                .votes
                .iter()
                .min_by_key(|(k, (old, _))| (keep_first(k), old.at))
                .map(|(k, _)| *k);
            if let Some(k) = victim {
                h.votes.remove(&k);
            }
        }
        h.votes.insert(who, (v, hops));
        Took::Kept
    }

    /// Everything held, for saving.
    pub fn export(&self) -> Vec<HeldAlert> {
        self.held.values().cloned().collect()
    }

    /// Puts back saved alerts: only live ones whose alert and votes check out.
    pub fn import(&mut self, saved: Vec<HeldAlert>, alert_bits: u8, vote_bits: u8, now: u64) {
        for mut h in saved {
            if self.held.len() >= MAX_ALERTS || h.alert.draft.expires_at <= now || h.alert.verify(alert_bits, now).is_err() {
                continue;
            }
            let key = h.alert.key();
            h.votes.retain(|k, (v, _)| v.voter_id() == *k && v.alert == key && v.verify(vote_bits).is_ok());
            self.held.insert(key, h);
        }
    }

    pub fn expire(&mut self, now: u64) {
        self.held.retain(|_, h| h.alert.draft.expires_at > now);
    }

    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_words_pass_and_links_numbers_and_tricks_dont() {
        for ok in [
            "Wildfire moving east toward Glenmore. Leave by the north road.",
            "Hwy 97 closed between km 120 and 135. St. John's Church hall is open, 9 a.m. to 9 p.m.",
            "Power out on Elm St. and 5th Ave.\nShelter at the rec centre.",
            "Missing: a boy, 8, red jacket, last seen at the park at 4:30.",
        ] {
            assert_eq!(check_words(ok), Ok(()), "{ok}");
        }
        for bad in [
            "Info at example.com",
            "see bit.ly/abc",
            "Go to http://x",
            "www dot something",
            "Details: example dot com",
            "Call 250-555-0199",
            "Call (250) 555 0199",
            "Text +1 604 555 1234",
            "Email me at help@relief",
            "Send donations to bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh",
            "hidden\u{200B}link",
            "wide ｅｘａｍｐｌｅ letters",
            "example\u{3002}com",
            "1\n2\n3\n4\n5",
        ] {
            assert!(check_words(bad).is_err(), "{bad}");
        }
    }

    fn draft(series: u8, seq: u32, now: u64) -> AlertDraft {
        AlertDraft {
            series: [series; 16],
            seq,
            kind: 0,
            area: "Glenmore".into(),
            text: "Smoke and flames on the ridge.".into(),
            at: now,
            expires_at: now + 6 * 3600,
            all_clear: false,
        }
    }

    #[test]
    fn an_alert_verifies_only_as_written_with_its_work_and_from_a_person() {
        let now = 1_790_000_000;
        let me = Identity::generate(KeyKind::Human, now);
        let a = Alert::create(&me, draft(1, 0, now), now, 8).unwrap();
        a.verify(8, now).unwrap();
        assert!(matches!(a.verify(30, now), Err(Error::InsufficientWork { .. })));
        let mut changed = a.clone();
        changed.draft.text = "Smoke and flames on the ridge!".into();
        assert!(changed.verify(0, now).is_err());
        let bot = Identity::generate(KeyKind::Machine, now);
        assert!(Alert::create(&bot, draft(1, 0, now), now, 4).is_err());
        let mut d = draft(2, 0, now);
        d.text = "Info at example.com".into();
        assert!(Alert::create(&me, d, now, 4).is_err());
        let mut d = draft(3, 0, now);
        d.expires_at = now + MAX_LIFETIME_SECS + 1;
        assert!(Alert::create(&me, d, now, 4).is_err());
    }

    #[test]
    fn two_a_day_updates_replace_and_votes_count_once_each() {
        let now = 1_790_000_000;
        let me = Identity::generate(KeyKind::Human, now);
        let mut s = Alerts::default();
        let keep = |_: &KeyId| true;
        assert_eq!(s.take(Alert::create(&me, draft(1, 0, now), now, 4).unwrap(), 0, now, keep), Took::Kept);
        assert_eq!(s.take(Alert::create(&me, draft(2, 0, now), now, 4).unwrap(), 0, now, keep), Took::Kept);
        assert!(matches!(s.take(Alert::create(&me, draft(3, 0, now), now, 4).unwrap(), 0, now, keep), Took::Rejected(_)));
        // An update replaces; an old version doesn't come back.
        let mut d = draft(1, 1, now + 60);
        d.all_clear = true;
        assert_eq!(s.take(Alert::create(&me, d, now + 60, 4).unwrap(), 0, now + 60, keep), Took::Kept);
        assert_eq!(s.take(Alert::create(&me, draft(1, 0, now), now, 4).unwrap(), 0, now + 60, keep), Took::Duplicate);
        let k = alert_key(&me.id(), &[1; 16]);
        assert!(s.get(&k).unwrap().alert.draft.all_clear);
        // A day later, new ones are allowed again.
        assert_eq!(s.take(Alert::create(&me, draft(4, 0, now + 25 * 3600), now + 25 * 3600, 4).unwrap(), 0, now + 25 * 3600, keep), Took::Kept);

        let other = Identity::generate(KeyKind::Human, now);
        let v = AlertVote::create(&other, k, VOTE_CONFIRM, now + 70, 4).unwrap();
        v.verify(4).unwrap();
        assert_eq!(s.vote(v.clone(), 0, keep), Took::Kept);
        assert_eq!(s.vote(v, 0, keep), Took::Duplicate);
        let v2 = AlertVote::create(&other, k, VOTE_FALSE, now + 80, 4).unwrap();
        assert_eq!(s.vote(v2, 0, keep), Took::Kept);
        assert_eq!(s.get(&k).unwrap().tally(|_| true), (0, 1), "each person's newest vote counts, once");
        let own = AlertVote::create(&me, k, VOTE_CONFIRM, now + 90, 4).unwrap();
        assert!(matches!(s.vote(own, 0, keep), Took::Rejected(_)));
    }
}
