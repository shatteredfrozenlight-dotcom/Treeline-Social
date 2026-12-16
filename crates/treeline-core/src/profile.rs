//! A person's profile card: the name they go by, their own picture badge
//! and up to three icon badges shown next to it, a short bio, and (if they
//! want) where they're from.
//!
//! The picture itself isn't in the card, only its hash and size (like a
//! post's photo). Devices fetch it separately, and Shield checks it on both
//! ends: rebuilt from pixels and shrunk on the sender's device, checked
//! again on the receiver's before it's shown.
//!
//! The card is signed by its author and travels the mesh like a vouch: it
//! is passed along to neighbours, and a newer card from the same person
//! replaces the older one. Nothing in it is proof of anything. Badges are
//! decoration the person picked; the "met in person" maple badge comes from
//! vouches, never from a card, so a card can't fake it.
//!
//! Cards are a separate packet type, so devices running an older Treeline
//! simply skip them and still read everyone's posts.

use ed25519_dalek::Signature;
use serde::{Deserialize, Serialize};

use crate::identity::{verifying_key, Identity, KeyKind, PublicIdentity};
use crate::post::{is_bidi_control, MediaKind, MediaRef, DISPLAY_NAME_MAX_CHARS};
use crate::{Error, Result};

const PROFILE_DOMAIN: &[u8] = b"treeline/profile/v2";

/// Largest picture badge (it is small enough to cross Bluetooth).
pub const PHOTO_MAX_BYTES: u32 = 16 * 1024;

/// Longest bio.
pub const BIO_MAX_CHARS: usize = 280;
/// Most line breaks a bio may have.
pub const BIO_MAX_LINES: usize = 6;
/// Longest "where I'm from".
pub const PLACE_MAX_CHARS: usize = 40;
/// Badges shown next to a name.
pub const MAX_BADGES: usize = 3;
/// Longest badge id.
pub const BADGE_ID_MAX: usize = 16;

/// The badges this version knows how to draw. Cards may carry ids a newer
/// version added; apps that don't know one simply don't show it.
pub const BADGES: &[&str] = &[
    "pine", "forest", "mountain", "snow", "fire", "cabin", "hike", "kayak", "row", "sail", "fish", "ski",
    "board", "hockey", "bike", "waves", "water", "paw", "bee", "flower", "star", "moon", "sun", "heart",
    "coffee", "music", "headphones", "mic", "camera", "book", "art", "brush", "code", "games", "lotus",
];

/// How many illustrated people there are to stand for someone around the
/// fire in Voices. The choice rides in the card as a badge id older
/// versions don't draw ("figure-07"), next to (not instead of) the icon badges.
pub const FIGURES: u8 = 12;
const FIGURE_PREFIX: &str = "figure-";

/// The badge id for figure `n` (1-12).
pub fn figure_badge(n: u8) -> String {
    format!("{FIGURE_PREFIX}{n:02}")
}

fn figure_in(b: &str) -> Option<u8> {
    let n: u8 = b.strip_prefix(FIGURE_PREFIX)?.parse().ok()?;
    (1..=FIGURES).contains(&n).then_some(n)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileCard {
    pub author: PublicIdentity,
    pub updated_at: u64,
    pub name: Option<String>,
    pub badges: Vec<String>,
    pub bio: String,
    pub place: String,
    /// Their own picture badge, if they set one.
    pub photo: Option<MediaRef>,
    pub sig: Signature,
}

fn card_bytes(
    author: &PublicIdentity,
    updated_at: u64,
    name: &Option<String>,
    badges: &[String],
    bio: &str,
    place: &str,
    photo: &Option<MediaRef>,
) -> Result<Vec<u8>> {
    let mut v = PROFILE_DOMAIN.to_vec();
    v.extend(postcard::to_allocvec(&(author, updated_at, name, badges, bio, place, photo))?);
    Ok(v)
}

fn plain_line(s: &str) -> bool {
    !s.chars().any(|c| c.is_control() || is_bidi_control(c))
}

/// Checks everything a card may say.
pub fn validate(name: &Option<String>, badges: &[String], bio: &str, place: &str, photo: &Option<MediaRef>) -> Result<()> {
    if let Some(m) = photo
        && (m.kind != MediaKind::Image || m.size == 0 || m.size > PHOTO_MAX_BYTES || m.name.is_some() || m.duration_ms.is_some())
    {
        return Err(Error::Limit("picture badge must be a small photo"));
    }
    if let Some(n) = name {
        let len = n.chars().count();
        if len == 0 || len > DISPLAY_NAME_MAX_CHARS || !plain_line(n) || n.trim() != n {
            return Err(Error::Limit("name must be 1-32 plain characters"));
        }
    }
    // Up to three icon badges, plus (since build 26) one figure.
    let figures = badges.iter().filter(|b| b.starts_with(FIGURE_PREFIX)).count();
    if badges.len() - figures > MAX_BADGES || figures > 1 {
        return Err(Error::Limit("up to 3 badges"));
    }
    if badges.iter().any(|b| b.starts_with(FIGURE_PREFIX) && figure_in(b).is_none()) {
        return Err(Error::Limit("unknown figure"));
    }
    for (i, b) in badges.iter().enumerate() {
        if b.is_empty()
            || b.len() > BADGE_ID_MAX
            || !b.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return Err(Error::Limit("unknown badge"));
        }
        if badges[..i].contains(b) {
            return Err(Error::Limit("each badge once"));
        }
    }
    if bio.chars().count() > BIO_MAX_CHARS {
        return Err(Error::Limit("bio can be up to 280 characters"));
    }
    if bio.chars().any(|c| (c.is_control() && c != '\n') || is_bidi_control(c)) || bio.trim() != bio {
        return Err(Error::Limit("bio must be plain text"));
    }
    if bio.lines().count() > BIO_MAX_LINES {
        return Err(Error::Limit("bio can have up to 6 lines"));
    }
    if place.chars().count() > PLACE_MAX_CHARS || !plain_line(place) || place.trim() != place {
        return Err(Error::Limit("place must be up to 40 plain characters"));
    }
    Ok(())
}

impl ProfileCard {
    /// Signs a new card. `name` empty means none.
    pub fn create(
        me: &Identity,
        name: &str,
        badges: &[String],
        bio: &str,
        place: &str,
        photo: Option<MediaRef>,
        now: u64,
    ) -> Result<ProfileCard> {
        if me.kind() != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        let name = Some(name.trim()).filter(|n| !n.is_empty()).map(str::to_owned);
        let bio = bio.trim().to_owned();
        let place = place.trim().to_owned();
        validate(&name, badges, &bio, &place, &photo)?;
        let sig = me.sign(&card_bytes(me.public(), now, &name, badges, &bio, &place, &photo)?);
        Ok(ProfileCard { author: me.public().clone(), updated_at: now, name, badges: badges.to_vec(), bio, place, photo, sig })
    }

    pub fn verify(&self) -> Result<()> {
        self.author.verify()?;
        if self.author.kind != KeyKind::Human {
            return Err(Error::MachineNotAllowed);
        }
        validate(&self.name, &self.badges, &self.bio, &self.place, &self.photo)?;
        verifying_key(&self.author.sign_pk)?
            .verify_strict(
                &card_bytes(&self.author, self.updated_at, &self.name, &self.badges, &self.bio, &self.place, &self.photo)?,
                &self.sig,
            )
            .map_err(|_| Error::BadSignature)
    }

    /// The badges this version can draw, in the author's order.
    pub fn known_badges(&self) -> Vec<&str> {
        self.badges.iter().map(String::as_str).filter(|b| BADGES.contains(b)).collect()
    }

    /// The illustrated person they picked for Voices (1-12), if any.
    pub fn figure(&self) -> Option<u8> {
        self.badges.iter().find_map(|b| figure_in(b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn signs_and_verifies() {
        let me = Identity::generate(KeyKind::Human, 1);
        let c = ProfileCard::create(&me, " Avery ", &b(&["pine", "kayak"]), "Paddling the coast.\nTea, not coffee.", "Squamish", None, 50).unwrap();
        assert_eq!(c.name.as_deref(), Some("Avery"));
        assert!(c.verify().is_ok());
        assert_eq!(c.known_badges(), vec!["pine", "kayak"]);

        let mut forged = c.clone();
        forged.badges = b(&["star"]);
        assert_eq!(forged.verify().unwrap_err(), Error::BadSignature);
        let mut forged = c.clone();
        forged.bio = "something else".into();
        assert!(forged.verify().is_err());
    }

    #[test]
    fn the_figure_for_voices_rides_along_without_taking_a_badge_slot() {
        let me = Identity::generate(KeyKind::Human, 1);
        let c = ProfileCard::create(&me, "Avery", &b(&["pine", "kayak", "sun", "figure-07"]), "", "", None, 5).unwrap();
        assert!(c.verify().is_ok());
        assert_eq!(c.figure(), Some(7));
        assert_eq!(c.known_badges(), vec!["pine", "kayak", "sun"], "the figure isn't drawn as a badge");
        assert_eq!(ProfileCard::create(&me, "", &[], "", "", None, 5).unwrap().figure(), None);
        // One figure, and only real ones.
        for bad in [&["figure-01", "figure-02"][..], &["figure-13"], &["figure-00"], &["figure-x"]] {
            assert!(ProfileCard::create(&me, "", &b(bad), "", "", None, 5).is_err(), "{bad:?}");
        }
        assert!(ProfileCard::create(&me, "", &b(&["pine", "star", "sun", "moon", "figure-02"]), "", "", None, 5).is_err());
    }

    #[test]
    fn limits() {
        let me = Identity::generate(KeyKind::Human, 1);
        assert!(ProfileCard::create(&me, "", &b(&["pine", "star", "sun", "moon"]), "", "", None, 1).is_err());
        assert!(ProfileCard::create(&me, "", &b(&["pine", "pine"]), "", "", None, 1).is_err());
        assert!(ProfileCard::create(&me, "", &b(&["Pine!"]), "", "", None, 1).is_err());
        assert!(ProfileCard::create(&me, "", &[], &"x".repeat(281), "", None, 1).is_err());
        assert!(ProfileCard::create(&me, "", &[], "a\nb\nc\nd\ne\nf\ng", "", None, 1).is_err());
        assert!(ProfileCard::create(&me, "", &[], "evil\u{202E}txt", "", None, 1).is_err());
        assert!(ProfileCard::create(&me, "", &[], "", &"y".repeat(41), None, 1).is_err());
        // A badge a newer version added is fine; it's just not drawn here.
        let c = ProfileCard::create(&me, "", &b(&["future-badge", "sun"]), "", "", None, 1).unwrap();
        assert!(c.verify().is_ok());
        assert_eq!(c.known_badges(), vec!["sun"]);
        assert_eq!(c.name, None);
    }

    #[test]
    fn picture_badge_limits() {
        let me = Identity::generate(KeyKind::Human, 1);
        let small = MediaRef::for_bytes(&[7u8; 5000], MediaKind::Image, None, None);
        let c = ProfileCard::create(&me, "Avery", &[], "", "", Some(small.clone()), 1).unwrap();
        assert!(c.verify().is_ok());
        let big = MediaRef::for_bytes(&vec![7u8; 17 * 1024], MediaKind::Image, None, None);
        assert!(ProfileCard::create(&me, "Avery", &[], "", "", Some(big), 1).is_err());
        let audio = MediaRef::for_bytes(&[7u8; 500], MediaKind::Audio, None, Some(1000));
        assert!(ProfileCard::create(&me, "Avery", &[], "", "", Some(audio), 1).is_err());
        // Swapping the picture breaks the signature.
        let mut forged = c.clone();
        forged.photo = Some(MediaRef::for_bytes(&[9u8; 5000], MediaKind::Image, None, None));
        assert!(forged.verify().is_err());
    }

    #[test]
    fn bots_cannot_have_cards() {
        let bot = Identity::generate(KeyKind::Machine, 1);
        assert_eq!(ProfileCard::create(&bot, "bot", &[], "", "", None, 1).unwrap_err(), Error::MachineNotAllowed);
    }
}
