//! Public posts: stories, articles, voice posts, quotes and reposts.
//!
//! A quote or repost carries the post it points to whole, still signed by
//! its author, so nobody can change what was said and it reaches people who
//! never saw the original. Nesting is limited by the types themselves: a post
//! can carry a [`QuotedPost`], which can carry an [`InnerPost`], which can
//! carry nothing. A malicious packet can't nest posts deeper than that.
//!
//! Media (photos, voice clips, files) never ride inside a post. A post carries
//! small [`MediaRef`]s (hash, size, type) and the bytes move separately over
//! Wi-Fi Direct from whichever nearby phone already has them; the hash proves
//! the bytes are the ones the author signed.

use ed25519_dalek::Signature;
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::identity::{verifying_key, Context, Identity, PublicIdentity};
use crate::pow::{leading_zero_bits, MAX_POST_BITS};
use crate::{Error, Result};

/// A post's id: SHA-256 of its unsigned content. Also the proof-of-work target.
pub type PostId = [u8; 32];

pub const STORY_MAX_CHARS: usize = 600;
pub const ARTICLE_MAX_CHARS: usize = 20_000;
pub const TITLE_MAX_CHARS: usize = 140;
pub const CAPTION_MAX_CHARS: usize = 280;
pub const MAX_MEDIA: usize = 4;
pub const MAX_NAME_CHARS: usize = 120;
/// Longest a post may live before every phone deletes it.
pub const MAX_LIFETIME_SECS: u64 = 30 * 24 * 3600;
/// Largest single media item (photo, clip or file) a post may reference.
pub const MAX_MEDIA_BYTES: u32 = 25 * 1024 * 1024;
/// Largest video: 5 minutes at 720p fits comfortably under this.
pub const MAX_VIDEO_BYTES: u32 = 64 * 1024 * 1024;
/// Longest video.
pub const MAX_VIDEO_MS: u32 = 5 * 60 * 1_000;

const POST_DOMAIN: &[u8] = b"treeline/post/v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PostKind {
    /// Short writing (up to 600 characters) with optional photos or files.
    Story,
    /// Long-form writing with a title and optional cover image.
    Article,
    /// A voice clip with an optional caption.
    Voice,
    /// Someone else's (or your own) post passed on unchanged, with nothing added.
    Repost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    Image,
    Audio,
    File,
    /// A video: H.264 up to 720p and 5 minutes, with Opus sound.
    Video,
    /// An app for sale, locked (encrypted) until the seller accepts a deal.
    /// Never shown or opened as it is: only fetched by a buyer, and checked
    /// by Shield once unlocked. (Build 34.)
    LockedApp,
}

/// A reference to media bytes that travel separately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaRef {
    /// SHA-256 of the media bytes.
    pub hash: [u8; 32],
    pub kind: MediaKind,
    pub size: u32,
    /// File name, for attachments.
    pub name: Option<String>,
    /// Length of an audio clip.
    pub duration_ms: Option<u32>,
}

impl MediaRef {
    /// Builds a reference for some bytes.
    pub fn for_bytes(bytes: &[u8], kind: MediaKind, name: Option<String>, duration_ms: Option<u32>) -> Self {
        MediaRef {
            hash: crate::sha256(&[bytes]),
            kind,
            size: bytes.len() as u32,
            name,
            duration_ms,
        }
    }

    /// True if `bytes` are exactly the media this reference points to.
    pub fn matches(&self, bytes: &[u8]) -> bool {
        bytes.len() as u64 == self.size as u64 && crate::sha256(&[bytes]) == self.hash
    }
}

/// Can never exist: the innermost quoted post can't quote anything.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoQuote {}

/// What the author wrote. `Q` is what it may quote (see the module docs).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BodyOf<Q> {
    pub kind: PostKind,
    pub title: Option<String>,
    pub text: String,
    pub media: Vec<MediaRef>,
    pub reply_to: Option<PostId>,
    /// The name the author goes by, chosen by them. Signed with the post but
    /// not proof of anything: apps show it next to the author's short id
    /// unless you've named them yourself.
    pub display_name: Option<String>,
    /// The post this one quotes (a story with your words added) or reposts,
    /// carried whole and still signed by its author.
    pub quoted: Option<Box<Q>>,
}

/// A signed public post (any nesting level).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostOf<B> {
    pub author: PublicIdentity,
    pub created_at: u64,
    pub expires_at: u64,
    pub body: B,
    pub nonce: u64,
    pub sig: Signature,
}

pub type InnerBody = BodyOf<NoQuote>;
/// A post inside a quoted post: can't quote anything itself.
pub type InnerPost = PostOf<InnerBody>;
pub type QuotedBody = BodyOf<InnerPost>;
/// A post inside a quote or repost.
pub type QuotedPost = PostOf<QuotedBody>;
pub type PostBody = BodyOf<QuotedPost>;
/// A post as it travels the mesh.
pub type Post = PostOf<PostBody>;

/// Longest display name a post may carry.
pub const DISPLAY_NAME_MAX_CHARS: usize = 32;

impl PostBody {
    /// Passes `original` on unchanged.
    pub fn repost(original: QuotedPost) -> Self {
        PostBody { kind: PostKind::Repost, title: None, text: String::new(), media: vec![], reply_to: None, display_name: None, quoted: Some(Box::new(original)) }
    }

    /// A story with your words on top of `original`.
    pub fn quote(text: impl Into<String>, original: QuotedPost) -> Self {
        PostBody { kind: PostKind::Story, title: None, text: text.into(), media: vec![], reply_to: None, display_name: None, quoted: Some(Box::new(original)) }
    }

    pub fn story(text: impl Into<String>) -> Self {
        PostBody { kind: PostKind::Story, title: None, text: text.into(), media: vec![], reply_to: None, display_name: None, quoted: None }
    }

    pub fn article(title: impl Into<String>, text: impl Into<String>) -> Self {
        PostBody { kind: PostKind::Article, title: Some(title.into()), text: text.into(), media: vec![], reply_to: None, display_name: None, quoted: None }
    }

    pub fn voice(caption: impl Into<String>, clip: MediaRef) -> Self {
        PostBody { kind: PostKind::Voice, title: None, text: caption.into(), media: vec![clip], reply_to: None, display_name: None, quoted: None }
    }

    pub fn with_media(mut self, m: MediaRef) -> Self {
        self.media.push(m);
        self
    }

    /// Signs the author's chosen name into the post (empty means none).
    pub fn with_display_name(mut self, name: &str) -> Self {
        let n = name.trim();
        self.display_name = (!n.is_empty()).then(|| n.to_owned());
        self
    }

    pub fn replying_to(mut self, id: PostId) -> Self {
        self.reply_to = Some(id);
        self
    }
}

impl<Q> BodyOf<Q> {
    /// Checks the content limits for this kind of post.
    pub fn validate(&self) -> Result<()> {
        let chars = self.text.chars().count();
        if let Some(n) = &self.display_name {
            let len = n.chars().count();
            if len == 0 || len > DISPLAY_NAME_MAX_CHARS || n.chars().any(|c| c.is_control() || is_bidi_control(c)) || n.trim() != n {
                return Err(Error::Limit("display name must be 1-32 plain characters"));
            }
        }
        if self.media.len() > MAX_MEDIA {
            return Err(Error::Limit("too many attachments"));
        }
        if self.media.iter().filter(|m| m.kind == MediaKind::Video).count() > 1 {
            return Err(Error::Limit("one video per post"));
        }
        for m in &self.media {
            if m.kind == MediaKind::LockedApp {
                return Err(Error::Limit("apps are sold in the Market, not posted"));
            }
            let cap = if m.kind == MediaKind::Video { MAX_VIDEO_BYTES } else { MAX_MEDIA_BYTES };
            if m.size > cap {
                return Err(Error::Limit("attachment too large"));
            }
            if m.kind == MediaKind::Video && m.duration_ms.is_none_or(|d| d > MAX_VIDEO_MS + 1_000) {
                return Err(Error::Limit("videos can be up to 5 minutes"));
            }
            if m.name.as_ref().is_some_and(|n| n.chars().count() > MAX_NAME_CHARS) {
                return Err(Error::Limit("file name too long"));
            }
        }
        if self.quoted.is_some() && !matches!(self.kind, PostKind::Story | PostKind::Repost) {
            return Err(Error::Limit("only stories can quote"));
        }
        match self.kind {
            PostKind::Repost => {
                if self.quoted.is_none() || chars != 0 || self.title.is_some() || !self.media.is_empty() {
                    return Err(Error::Limit("a repost carries the original and nothing else"));
                }
            }
            PostKind::Story => {
                if self.title.is_some() {
                    return Err(Error::Limit("stories have no title"));
                }
                if chars > STORY_MAX_CHARS {
                    return Err(Error::Limit("story too long"));
                }
                if chars == 0 && self.media.is_empty() && self.quoted.is_none() {
                    return Err(Error::Limit("empty post"));
                }
            }
            PostKind::Article => {
                let title_len = self.title.as_ref().map(|t| t.chars().count()).unwrap_or(0);
                if title_len == 0 || title_len > TITLE_MAX_CHARS {
                    return Err(Error::Limit("article needs a title of 1-140 characters"));
                }
                if chars == 0 || chars > ARTICLE_MAX_CHARS {
                    return Err(Error::Limit("article body must be 1-20000 characters"));
                }
            }
            PostKind::Voice => {
                if self.title.is_some() {
                    return Err(Error::Limit("voice posts have no title"));
                }
                if chars > CAPTION_MAX_CHARS {
                    return Err(Error::Limit("caption too long"));
                }
                let audio = self.media.iter().filter(|m| m.kind == MediaKind::Audio).count();
                if audio != 1 {
                    return Err(Error::Limit("voice posts need exactly one audio clip"));
                }
            }
        }
        Ok(())
    }
}

/// Everything except the nonce, hashed once so mining only appends 8 bytes.
fn unsigned_prefix<B: Serialize>(author: &PublicIdentity, created_at: u64, expires_at: u64, body: &B) -> Result<Sha256> {
    let bytes = postcard::to_allocvec(&(author, created_at, expires_at, body))?;
    let mut h = Sha256::new();
    h.update(POST_DOMAIN);
    h.update(&bytes);
    Ok(h)
}

fn id_with_nonce(prefix: &Sha256, nonce: u64) -> PostId {
    let mut h = prefix.clone();
    h.update(nonce.to_le_bytes());
    h.finalize().into()
}

/// What a post may carry inside it, checked against the post carrying it.
pub trait Embeddable: MediaOf {
    fn check_inside(&self, min_pow_bits: u8, outer_created: u64, outer_expires: u64) -> Result<()>;
}

impl Embeddable for NoQuote {
    fn check_inside(&self, _: u8, _: u64, _: u64) -> Result<()> {
        match *self {}
    }
}

impl<Q: Embeddable + Serialize> Embeddable for PostOf<BodyOf<Q>> {
    fn check_inside(&self, min_pow_bits: u8, outer_created: u64, outer_expires: u64) -> Result<()> {
        self.verify(min_pow_bits)?;
        if self.body.kind == PostKind::Repost {
            return Err(Error::Limit("repost the original, not a repost"));
        }
        if outer_expires > self.expires_at {
            return Err(Error::Limit("a quote or repost can't outlive the original"));
        }
        if outer_created + CLOCK_SLACK_SECS < self.created_at {
            return Err(Error::Limit("a quote can't come before the original"));
        }
        Ok(())
    }
}

/// Media inside an embedded post (for fetching).
pub trait MediaOf {
    fn media_of(&self) -> Vec<MediaRef>;
    fn expires_at(&self) -> u64;
}

impl MediaOf for NoQuote {
    fn media_of(&self) -> Vec<MediaRef> {
        match *self {}
    }
    fn expires_at(&self) -> u64 {
        match *self {}
    }
}

impl<Q: MediaOf> MediaOf for PostOf<BodyOf<Q>> {
    fn media_of(&self) -> Vec<MediaRef> {
        let mut v = self.body.media.clone();
        if let Some(q) = &self.body.quoted {
            v.extend(q.media_of());
        }
        v
    }
    fn expires_at(&self) -> u64 {
        self.expires_at
    }
}

/// How far apart two phones' clocks may be.
const CLOCK_SLACK_SECS: u64 = 300;

impl QuotedPost {
    /// The same post, ready to sit inside another quote. Fails if it already
    /// quotes something (that would nest too deep).
    pub fn to_inner(&self) -> Result<InnerPost> {
        if self.body.quoted.is_some() {
            return Err(Error::Limit("that post quotes another one: quote the original instead"));
        }
        let b = &self.body;
        Ok(PostOf {
            author: self.author.clone(),
            created_at: self.created_at,
            expires_at: self.expires_at,
            body: BodyOf { kind: b.kind, title: b.title.clone(), text: b.text.clone(), media: b.media.clone(), reply_to: b.reply_to, display_name: b.display_name.clone(), quoted: None },
            nonce: self.nonce,
            sig: self.sig,
        })
    }
}

impl Post {
    /// The same post, ready to be quoted or reposted. Its id and signature
    /// are unchanged (the bytes are identical).
    pub fn to_quoted(&self) -> Result<QuotedPost> {
        let b = &self.body;
        let quoted = match &b.quoted {
            Some(q) => Some(Box::new(q.to_inner()?)),
            None => None,
        };
        Ok(PostOf {
            author: self.author.clone(),
            created_at: self.created_at,
            expires_at: self.expires_at,
            body: BodyOf { kind: b.kind, title: b.title.clone(), text: b.text.clone(), media: b.media.clone(), reply_to: b.reply_to, display_name: b.display_name.clone(), quoted },
            nonce: self.nonce,
            sig: self.sig,
        })
    }
}

impl<Q: Embeddable + Serialize> PostOf<BodyOf<Q>> {
    /// Writes, mines and signs a new post.
    ///
    /// Fails for machine keys: AI members can only speak inside groups.
    pub fn create(author: &Identity, body: BodyOf<Q>, now: u64, lifetime_secs: u64, pow_bits: u8) -> Result<Self> {
        if !author.kind().may_speak_in(Context::PublicFeed) {
            return Err(Error::MachineNotAllowed);
        }
        if pow_bits > MAX_POST_BITS {
            return Err(Error::Limit("proof-of-work difficulty too high"));
        }
        body.validate()?;
        let mut lifetime = lifetime_secs.clamp(60, MAX_LIFETIME_SECS);
        if let Some(q) = &body.quoted {
            // Melts no later than what it quotes.
            lifetime = lifetime.min(q.expires_at().saturating_sub(now));
            if lifetime < 60 {
                return Err(Error::Limit("that post is about to melt"));
            }
        }
        let expires_at = now + lifetime;
        let prefix = unsigned_prefix(author.public(), now, expires_at, &body)?;

        let mut nonce: u64 = rand::thread_rng().r#gen();
        let id = loop {
            let id = id_with_nonce(&prefix, nonce);
            if leading_zero_bits(&id) >= pow_bits {
                break id;
            }
            nonce = nonce.wrapping_add(1);
        };
        let sig = author.sign(&id);
        let post = PostOf { author: author.public().clone(), created_at: now, expires_at, body, nonce, sig };
        if let Some(q) = &post.body.quoted {
            q.check_inside(pow_bits, post.created_at, post.expires_at)?;
        }
        Ok(post)
    }

    /// The post's id (and proof-of-work hash).
    pub fn id(&self) -> PostId {
        match unsigned_prefix(&self.author, self.created_at, self.expires_at, &self.body) {
            Ok(prefix) => id_with_nonce(&prefix, self.nonce),
            Err(_) => [0xff; 32], // unencodable: will fail verification
        }
    }

    /// Full check: identity binding, human author, content limits, lifetime,
    /// proof-of-work and signature.
    pub fn verify(&self, min_pow_bits: u8) -> Result<()> {
        self.author.verify()?;
        if !self.author.kind.may_speak_in(Context::PublicFeed) {
            return Err(Error::MachineNotAllowed);
        }
        self.body.validate()?;
        if self.expires_at <= self.created_at || self.expires_at - self.created_at > MAX_LIFETIME_SECS {
            return Err(Error::Limit("bad lifetime"));
        }
        let id = self.id();
        let have = leading_zero_bits(&id);
        if have < min_pow_bits {
            return Err(Error::InsufficientWork { have, need: min_pow_bits });
        }
        verifying_key(&self.author.sign_pk)?
            .verify_strict(&id, &self.sig)
            .map_err(|_| Error::BadSignature)?;
        if let Some(q) = &self.body.quoted {
            q.check_inside(min_pow_bits, self.created_at, self.expires_at)?;
        }
        Ok(())
    }

    /// Every media item this post shows, its quoted posts' included.
    pub fn all_media(&self) -> Vec<MediaRef>
    where
        Q: MediaOf,
    {
        let mut v = self.body.media.clone();
        if let Some(q) = &self.body.quoted {
            v.extend(q.media_of());
        }
        v
    }
}

/// Direction overrides and isolates: they let a name display as something it
/// isn't ("evil\u{202E}gnp.exe"), so names may not contain them.
pub(crate) fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::KeyKind;

    const BITS: u8 = 8;

    fn me() -> Identity {
        Identity::generate(KeyKind::Human, 100)
    }

    #[test]
    fn story_roundtrip_verifies() {
        let id = me();
        let photo = MediaRef::for_bytes(b"jpeg bytes", MediaKind::Image, None, None);
        let p = Post::create(&id, PostBody::story("Fog on the lake this morning.").with_media(photo.clone()), 1_000, 86_400, BITS).unwrap();
        assert!(p.verify(BITS).is_ok());
        assert!(leading_zero_bits(&p.id()) >= BITS);
        assert!(photo.matches(b"jpeg bytes"));
        assert!(!photo.matches(b"other bytes"));

        let bytes = postcard::to_allocvec(&p).unwrap();
        let back: Post = postcard::from_bytes(&bytes).unwrap();
        assert!(back.verify(BITS).is_ok());
    }

    #[test]
    fn tampering_breaks_signature() {
        let p = Post::create(&me(), PostBody::story("original"), 1_000, 3_600, BITS).unwrap();
        let mut forged = p.clone();
        forged.body.text = "forged".into();
        // Either the PoW or the signature now fails.
        assert!(forged.verify(BITS).is_err());
        let mut forged2 = p.clone();
        forged2.body.text = "forged".into();
        assert!(forged2.verify(0).is_err());
    }

    #[test]
    fn machines_cannot_post_publicly() {
        let bot = Identity::generate(KeyKind::Machine, 1);
        assert_eq!(
            Post::create(&bot, PostBody::story("beep"), 1, 3_600, 0).unwrap_err(),
            Error::MachineNotAllowed
        );
    }

    #[test]
    fn hand_built_machine_post_fails_verification() {
        // A modified client could skip the check in `create`; receivers still refuse.
        let bot = Identity::generate(KeyKind::Machine, 1);
        let body = PostBody::story("I am definitely a person");
        let prefix = unsigned_prefix(bot.public(), 1, 3_601, &body).unwrap();
        let id = id_with_nonce(&prefix, 0);
        let p = Post { author: bot.public().clone(), created_at: 1, expires_at: 3_601, body, nonce: 0, sig: bot.sign(&id) };
        assert_eq!(p.verify(0), Err(Error::MachineNotAllowed));
    }

    #[test]
    fn hand_built_repost_cannot_outlive_the_original() {
        // A modified app skips `create`'s lifetime cap; receivers still refuse.
        let (alice, bob) = (me(), me());
        let orig = Post::create(&alice, PostBody::story("melts in an hour"), 1_000, 3_600, 0).unwrap();
        let body = PostBody::repost(orig.to_quoted().unwrap());
        let (created, expires) = (1_100, 1_000 + 7 * 86_400);
        let prefix = unsigned_prefix(bob.public(), created, expires, &body).unwrap();
        let id = id_with_nonce(&prefix, 0);
        let p = Post { author: bob.public().clone(), created_at: created, expires_at: expires, body, nonce: 0, sig: bob.sign(&id) };
        assert!(p.verify(0).is_err());
        // The same repost within the original's life verifies.
        let ok = Post::create(&bob, PostBody::repost(orig.to_quoted().unwrap()), 1_100, 7 * 86_400, 0).unwrap();
        assert!(ok.verify(0).is_ok());
        assert!(ok.expires_at <= orig.expires_at);
    }

    #[test]
    fn content_limits() {
        assert!(PostBody::story("a".repeat(600)).validate().is_ok());
        assert!(PostBody::story("a".repeat(601)).validate().is_err());
        assert!(PostBody::article("", "body").validate().is_err());
        assert!(PostBody::article("Title", "body").validate().is_ok());
        let not_audio = MediaRef::for_bytes(b"x", MediaKind::Image, None, None);
        assert!(PostBody::voice("hi", not_audio).validate().is_err());
        let clip = MediaRef::for_bytes(b"opus", MediaKind::Audio, None, Some(42_000));
        assert!(PostBody::voice("Choir warming up", clip).validate().is_ok());
    }

    #[test]
    fn insufficient_work_is_rejected() {
        let p = Post::create(&me(), PostBody::story("cheap"), 1_000, 3_600, 0).unwrap();
        // With 0 bits mined, a demand for 20 bits almost surely fails.
        if leading_zero_bits(&p.id()) < 20 {
            assert!(matches!(p.verify(20), Err(Error::InsufficientWork { .. })));
        }
    }
}

