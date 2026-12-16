//! # treeline-app
//!
//! The pieces every Treeline app shares on top of the engine, so a phone and
//! a computer stay compatible: where identity and profile are saved, the
//! pairing code format, and how names are shown.

pub mod carry;
pub mod chatmedia;
pub mod chatvault;
pub mod deals;
pub mod applock;
pub mod receipt;
pub mod recordings;
pub mod session;
pub mod store;
pub mod videojob;
pub mod voice;

use base64::Engine;
use serde::{Deserialize, Serialize};
use treeline_chat::keys::ChatKeys;
use treeline_core::identity::PublicIdentity;
use treeline_core::post::PostKind;

/// What a pairing code (and its QR) carries.
#[derive(Clone, Serialize, Deserialize)]
pub struct PairCode {
    pub identity: PublicIdentity,
    pub chat: ChatKeys,
}

pub const PAIR_PREFIX: &str = "TL1-";

/// Your pairing code: "TL1-" and your public keys.
pub fn encode_pair(identity: &PublicIdentity, chat: &ChatKeys) -> Result<String, String> {
    let code = PairCode { identity: identity.clone(), chat: chat.clone() };
    let bytes = postcard::to_allocvec(&code).map_err(|e| e.to_string())?;
    Ok(format!("{PAIR_PREFIX}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)))
}

/// Reads and checks someone's pairing code.
pub fn decode_pair(code: &str) -> Result<PairCode, String> {
    let body = code.trim().strip_prefix(PAIR_PREFIX).ok_or("That isn't a Treeline pairing code.")?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(body).map_err(|_| "The code is damaged.")?;
    let p: PairCode = postcard::from_bytes(&bytes).map_err(|_| "The code is damaged.")?;
    p.identity.verify().map_err(|_| "The code's identity doesn't check out.")?;
    p.chat.verify().map_err(|_| "The code's chat keys don't check out.")?;
    if p.chat.owner != p.identity {
        return Err("The code's parts don't belong together.".into());
    }
    Ok(p)
}

/// The QR code as an SVG picture (desktop).
pub fn qr_svg(code: &str) -> String {
    qrcode::QrCode::new(code.as_bytes())
        .map(|q| {
            q.render::<qrcode::render::svg::Color>()
                .min_dimensions(220, 220)
                .dark_color(qrcode::render::svg::Color("#0F1311"))
                .light_color(qrcode::render::svg::Color("#E8EDE9"))
                .build()
        })
        .unwrap_or_default()
}

/// The QR code as squares (phones draw it themselves): width, then
/// width x width cells, row by row, true = dark.
pub fn qr_cells(code: &str) -> (u32, Vec<bool>) {
    match qrcode::QrCode::new(code.as_bytes()) {
        Ok(q) => {
            let w = q.width() as u32;
            (w, q.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect())
        }
        Err(_) => (0, vec![]),
    }
}

/// First 4 bytes of an id, in hex.
pub fn short(k: &[u8; 32]) -> String {
    hex::encode(&k[..4])
}

pub fn parse_id(s: &str) -> Result<[u8; 32], String> {
    hex::decode(s).ok().and_then(|v| <[u8; 32]>::try_from(v).ok()).ok_or_else(|| "bad id".to_string())
}

pub fn parse_16(s: &str) -> Result<[u8; 16], String> {
    hex::decode(s).ok().and_then(|v| <[u8; 16]>::try_from(v).ok()).ok_or_else(|| "bad id".to_string())
}

/// Your own name, cleaned to a post's display-name rules: plain
/// characters (no direction tricks or control characters), at most 32.
pub fn clean_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        .collect();
    clean.trim().chars().take(treeline_core::post::DISPLAY_NAME_MAX_CHARS).collect::<String>().trim().to_owned()
}

/// How a person is named: you, your name for them, or their short id.
pub fn name_of(profile: &store::Profile, me: &[u8; 32], id: &[u8; 32]) -> String {
    if id == me {
        return if profile.my_name.is_empty() { "you".into() } else { format!("{} (you)", profile.my_name) };
    }
    profile.petnames.get(&hex::encode(id)).cloned().unwrap_or_else(|| short(id))
}

/// Name for a post's author: your own name for them if you gave one,
/// otherwise the name they chose, marked with their short id so a stranger
/// can't pass as someone you know.
pub fn post_name(profile: &store::Profile, me: &[u8; 32], id: &[u8; 32], claimed: Option<&str>) -> String {
    if id == me || profile.petnames.contains_key(&hex::encode(id)) {
        return name_of(profile, me, id);
    }
    match claimed {
        Some(n) => format!("{n} ~{}", short(id)),
        None => short(id),
    }
}

pub fn kind_str(k: PostKind) -> &'static str {
    match k {
        PostKind::Story => "story",
        PostKind::Article => "article",
        PostKind::Voice => "voice",
        PostKind::Repost => "repost",
    }
}

/// Wording for a post that couldn't be made.
pub fn post_err(e: treeline_core::Error) -> String {
    match e {
        treeline_core::Error::TooFast { wait_secs } => {
            format!("That's 7 posts. You can post again in {}:{:02}.", wait_secs / 60, wait_secs % 60)
        }
        treeline_core::Error::Limit("packet too large") => "Too long to send: try quoting something shorter.".into(),
        treeline_core::Error::Limit(m) => {
            let mut c = m.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str() + ".").unwrap_or_default()
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use treeline_chat::client::ChatClient;
    use treeline_core::identity::{Identity, KeyKind};

    #[test]
    fn pairing_codes_round_trip_and_reject_damage() {
        let id = Identity::generate(KeyKind::Human, 1);
        let chat = ChatClient::new(&id, 1).unwrap();
        let code = encode_pair(id.public(), chat.keys()).unwrap();
        assert!(code.starts_with("TL1-"));
        let p = decode_pair(&code).unwrap();
        assert_eq!(&p.identity, id.public());
        let mut bad = code.clone();
        bad.pop();
        bad.push('A');
        assert!(decode_pair(&bad).is_err() || decode_pair(&bad).unwrap().identity == *id.public());
        assert!(decode_pair("hello").is_err());
        let (w, cells) = qr_cells(&code);
        assert!(w > 20);
        assert_eq!(cells.len(), (w * w) as usize);
    }

    #[test]
    fn names_are_cleaned_and_strangers_are_marked() {
        assert_eq!(clean_name("  Ro\u{202E}wan\n "), "Rowan");
        assert_eq!(clean_name(&"x".repeat(50)).len(), 32);
        let p = store::Profile::default();
        let (me, them) = ([1u8; 32], [2u8; 32]);
        assert_eq!(post_name(&p, &me, &them, Some("Maple")), "Maple ~02020202");
        assert_eq!(post_name(&p, &me, &them, None), "02020202");
    }
}
