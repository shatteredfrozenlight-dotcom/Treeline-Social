//! Treeline's own malware signature engine.
//!
//! Two kinds of rule:
//! - **patterns:** byte sequences that mark hidden programs or attack
//!   payloads, matched in one pass with Aho-Corasick
//! - **hashes:** SHA-256 of specific known-bad files
//!
//! Rules ship built into the app, and newer rule sets travel over the mesh as
//! [`SignedRules`] bundles. A bundle is only accepted if it is signed by the
//! Treeline rules key and newer than the one in use, so nobody on the mesh can
//! push fake rules or roll them back.

use std::collections::HashSet;

use aho_corasick::AhoCorasick;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ShieldError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    /// Anywhere in any file.
    All,
    /// Anywhere in a non-text file (images, audio, PDF).
    Binary,
    /// Only within the last N bytes of a non-text file (appended payloads).
    BinaryTail(u32),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatternRule {
    pub id: String,
    pub description: String,
    pub pattern: Vec<u8>,
    pub scope: Scope,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleBundle {
    /// Monotonic version; updates must increase it.
    pub version: u32,
    pub issued_at: u64,
    pub patterns: Vec<PatternRule>,
    pub hashes: Vec<[u8; 32]>,
}

/// A rule bundle as it travels: encoded bytes plus the publisher's signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRules {
    pub bundle: Vec<u8>,
    pub sig: Signature,
}

const RULES_DOMAIN: &[u8] = b"treeline/shield-rules/v1";

impl SignedRules {
    /// Signs a bundle (done by the project's release tooling, never on phones).
    pub fn sign(bundle: &RuleBundle, key: &SigningKey) -> Result<Self, ShieldError> {
        let bytes = postcard::to_allocvec(bundle).map_err(|_| ShieldError::BadRules("encoding"))?;
        let mut msg = RULES_DOMAIN.to_vec();
        msg.extend_from_slice(&bytes);
        Ok(SignedRules { bundle: bytes, sig: key.sign(&msg) })
    }

    /// Checks the signature and decodes the bundle.
    pub fn open(&self, publisher: &VerifyingKey) -> Result<RuleBundle, ShieldError> {
        let mut msg = RULES_DOMAIN.to_vec();
        msg.extend_from_slice(&self.bundle);
        publisher.verify(&msg, &self.sig).map_err(|_| ShieldError::BadRules("signature does not verify"))?;
        postcard::from_bytes(&self.bundle).map_err(|_| ShieldError::BadRules("malformed bundle"))
    }
}

/// The standard, harmless antivirus test file. Lets anyone check Shield works.
pub const EICAR: &[u8] = b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";

fn rule(id: &str, description: &str, pattern: &[u8], scope: Scope) -> PatternRule {
    PatternRule { id: id.into(), description: description.into(), pattern: pattern.to_vec(), scope }
}

/// The rules compiled into the app. Version 1.
pub fn builtin() -> RuleBundle {
    use Scope::*;
    RuleBundle {
        version: 1,
        issued_at: 0,
        patterns: vec![
            rule("eicar", "the antivirus test file", EICAR, All),
            rule("pe-dos-stub", "a hidden Windows program", b"This program cannot be run in DOS mode", Binary),
            rule("pe-win32-stub", "a hidden Windows program", b"This program must be run under Win32", Binary),
            rule("elf64", "a hidden Linux/Android program", b"\x7fELF\x02\x01\x01", Binary),
            rule("elf32", "a hidden Linux/Android program", b"\x7fELF\x01\x01\x01", Binary),
            rule("macho64", "a hidden macOS program", b"\xcf\xfa\xed\xfe\x07\x00\x00\x01", Binary),
            rule("macho-arm64", "a hidden macOS program", b"\xcf\xfa\xed\xfe\x0c\x00\x00\x01", Binary),
            rule("dex", "hidden Android app code", b"dex\n035\0", Binary),
            rule("zip-appended", "a ZIP archive hidden at the end", b"PK\x05\x06", BinaryTail(65_557)),
            rule("rar-embedded", "a hidden RAR archive", b"Rar!\x1a\x07", Binary),
            rule("7z-embedded", "a hidden 7-Zip archive", b"7z\xbc\xaf\x27\x1c", Binary),
            rule("html-script", "hidden web script", b"<script", Binary),
            rule("html-script-uc", "hidden web script", b"<SCRIPT", Binary),
            rule("html-script-mc", "hidden web script", b"<Script", Binary),
            rule("php-tag", "a hidden PHP web shell", b"<?php", Binary),
            rule("js-uri", "a hidden javascript: link", b"javascript:", Binary),
        ],
        hashes: vec![Sha256::digest(EICAR).into()],
    }
}

/// A compiled rule set, ready to scan.
pub struct RuleSet {
    version: u32,
    patterns: Vec<PatternRule>,
    matcher: AhoCorasick,
    hashes: HashSet<[u8; 32]>,
}

/// Why a file matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub rule_id: String,
    pub description: String,
}

impl RuleSet {
    pub fn compile(bundle: RuleBundle) -> Result<Self, ShieldError> {
        if bundle.patterns.iter().any(|p| p.pattern.len() < 4) {
            return Err(ShieldError::BadRules("patterns must be at least 4 bytes"));
        }
        let matcher = AhoCorasick::new(bundle.patterns.iter().map(|p| &p.pattern))
            .map_err(|_| ShieldError::BadRules("could not compile patterns"))?;
        Ok(RuleSet {
            version: bundle.version,
            matcher,
            hashes: bundle.hashes.into_iter().collect(),
            patterns: bundle.patterns,
        })
    }

    pub fn builtin() -> Self {
        Self::compile(builtin()).expect("built-in rules compile")
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    /// Replaces these rules with a newer signed bundle.
    pub fn update(&mut self, signed: &SignedRules, publisher: &VerifyingKey) -> Result<(), ShieldError> {
        let bundle = signed.open(publisher)?;
        if bundle.version <= self.version {
            return Err(ShieldError::BadRules("not newer than the rules in use"));
        }
        *self = Self::compile(bundle)?;
        Ok(())
    }

    /// Scans a whole file. `is_text` relaxes the binary-only rules.
    /// For an Android app (the app store): known-bad files, and the
    /// patterns that mean trouble in any file. (An app is made of ZIP and
    /// Android code, which the other patterns rightly flag in a photo.)
    pub fn scan_app(&self, bytes: &[u8]) -> Option<Hit> {
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        if self.hashes.contains(&digest) {
            return Some(Hit { rule_id: format!("sha256:{}", hex::encode(&digest[..8])), description: "a known malicious app".into() });
        }
        for m in self.matcher.find_overlapping_iter(bytes) {
            let rule = &self.patterns[m.pattern().as_usize()];
            if rule.scope == Scope::All {
                return Some(Hit { rule_id: rule.id.clone(), description: rule.description.clone() });
            }
        }
        None
    }

    pub fn scan(&self, bytes: &[u8], is_text: bool) -> Option<Hit> {
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        if self.hashes.contains(&digest) {
            return Some(Hit { rule_id: format!("sha256:{}", hex::encode(&digest[..8])), description: "a known malicious file".into() });
        }
        for m in self.matcher.find_overlapping_iter(bytes) {
            let rule = &self.patterns[m.pattern().as_usize()];
            let applies = match rule.scope {
                Scope::All => true,
                Scope::Binary => !is_text,
                Scope::BinaryTail(n) => !is_text && m.start() >= bytes.len().saturating_sub(n as usize),
            };
            if applies {
                return Some(Hit { rule_id: rule.id.clone(), description: rule.description.clone() });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::OsRng;

    #[test]
    fn builtin_rules_catch_eicar_and_hidden_programs() {
        let r = RuleSet::builtin();
        assert!(r.scan(EICAR, true).unwrap().rule_id.starts_with("sha256:"));
        let mut padded = b"notes ".to_vec();
        padded.extend_from_slice(EICAR);
        assert_eq!(r.scan(&padded, true).unwrap().rule_id, "eicar");

        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0];
        jpeg.extend(std::iter::repeat_n(0x42u8, 1000));
        assert!(r.scan(&jpeg, false).is_none());
        jpeg.extend_from_slice(b"MZ\x90\0This program cannot be run in DOS mode.");
        assert_eq!(r.scan(&jpeg, false).unwrap().rule_id, "pe-dos-stub");

        // Talking about <script> in a text file is fine.
        assert!(r.scan(b"use a <script> tag", true).is_none());
    }

    #[test]
    fn appended_zip_only_counts_near_the_end() {
        let r = RuleSet::builtin();
        let mut early = b"PK\x05\x06".to_vec();
        early.extend(vec![0u8; 100_000]);
        assert!(r.scan(&early, false).is_none());
        let mut late = vec![0u8; 100_000];
        late.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        assert_eq!(r.scan(&late, false).unwrap().rule_id, "zip-appended");
    }

    #[test]
    fn updates_must_be_signed_and_newer() {
        let publisher = SigningKey::generate(&mut OsRng);
        let mallory = SigningKey::generate(&mut OsRng);
        let mut rules = RuleSet::builtin();

        let mut b = builtin();
        b.version = 2;
        b.patterns.push(rule("new-threat", "a new threat", b"NEWTHREAT", Scope::All));

        let forged = SignedRules::sign(&b, &mallory).unwrap();
        assert!(rules.update(&forged, &publisher.verifying_key()).is_err());

        let good = SignedRules::sign(&b, &publisher).unwrap();
        rules.update(&good, &publisher.verifying_key()).unwrap();
        assert_eq!(rules.version(), 2);
        assert_eq!(rules.scan(b"xx NEWTHREAT xx", true).unwrap().rule_id, "new-threat");

        // Replaying the old v1 bundle is refused.
        let old = SignedRules::sign(&builtin(), &publisher).unwrap();
        assert!(rules.update(&old, &publisher.verifying_key()).is_err());
    }
}
