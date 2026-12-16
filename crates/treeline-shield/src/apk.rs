//! Android apps (APK files) for the app store.
//!
//! Shield never lets programs into posts, messages or listing photos. An
//! app listing is the one exception, and it gets its own, stricter check,
//! written for Treeline (no outside scanner touches it):
//!
//! 1. **It must really be an Android app**: a well-formed ZIP with exactly
//!    one `AndroidManifest.xml`, no duplicate or encrypted entries and no
//!    file names that try to escape a folder (tricks used to show a scanner
//!    one file and Android another).
//! 2. **It must be signed** with Android's v2 or v3 scheme. The signing
//!    certificate's fingerprint is shown to buyers and pinned in the
//!    listing, so the file a buyer gets is from the same signer.
//! 3. **No hidden payloads**: no app, JAR or extra Android code tucked
//!    inside it to be unpacked later, and no Windows programs or scripts.
//! 4. **No droppers or lockers**: apps that ask to install other apps, or
//!    to become a device administrator (used to lock phones for ransom),
//!    aren't allowed.
//! 5. **Every permission is read from the app itself**, from its binary
//!    manifest (using Android's own attribute IDs, so blanked-out names
//!    don't hide anything), including the special powers apps get through
//!    services (accessibility, notification access, VPN, keyboard). The
//!    seller must give a reason for each, or the listing is refused.
//! 6. Known-bad files are refused by Shield's signed rules.
//!
//! Android's installer and Play Protect check the app again when the buyer
//! installs it. None of this can promise an app is harmless; it makes it
//! much harder to hide what an app does, and impossible to hide what it's
//! allowed to do.

use std::collections::{BTreeSet, HashSet};
use std::io::Read;

use flate2::read::DeflateDecoder;
use sha2::{Digest, Sha256};

/// The largest app Treeline carries.
pub const MAX_APK_BYTES: usize = 60 * 1024 * 1024;
const MAX_ENTRIES: usize = 50_000;
const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
const MAX_PERMISSIONS: usize = 150;
/// The most Shield unpacks from ZIPs inside an app (to look for code in them).
const MAX_NESTED_BYTES: usize = 128 * 1024 * 1024;
/// Longest manifest text Shield reads (names, versions, labels).
const MAX_VALUE_BYTES: usize = 4096;

const SIG_V2: u32 = 0x7109_871a;
const SIG_V3: u32 = 0xf053_68c0;
const SIG_V31: u32 = 0x1b93_ad61;

// Android's resource IDs for the manifest attributes we read.
const ATTR_NAME: u32 = 0x0101_0003;
const ATTR_PERMISSION: u32 = 0x0101_0006;
const ATTR_VERSION_CODE: u32 = 0x0101_021b;
const ATTR_VERSION_NAME: u32 = 0x0101_021c;
const ATTR_MIN_SDK: u32 = 0x0101_020c;
const ATTR_TARGET_SDK: u32 = 0x0101_0270;
const ATTR_LABEL: u32 = 0x0101_0001;

/// What Shield read out of an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApkInfo {
    pub package: String,
    pub version_name: String,
    pub version_code: u64,
    pub min_sdk: Option<u32>,
    pub target_sdk: Option<u32>,
    /// Everything the app may do that the seller must explain: its
    /// permissions, and the special powers its services ask for.
    pub permissions: Vec<String>,
    /// SHA-256 of the first signing certificate.
    pub cert_sha256: [u8; 32],
    /// The app's name, when the manifest has it as plain text.
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApkProblem {
    TooLarge,
    NotAnApk(&'static str),
    Tricky(String),
    Unsigned,
    HiddenPayload(String),
    NotAllowed(String),
    KnownBad(String),
}

impl ApkProblem {
    pub fn message(&self) -> String {
        match self {
            ApkProblem::TooLarge => "This app is over 60 MB, the most Treeline carries.".into(),
            ApkProblem::NotAnApk(why) => format!("This isn't a working Android app ({why})."),
            ApkProblem::Tricky(why) => format!("This app is built in a way used to hide things from checks ({why}), so it can't be listed."),
            ApkProblem::Unsigned => "This app isn't signed with Android's v2 or v3 signature, so it can't be listed. Build a signed release APK.".into(),
            ApkProblem::HiddenPayload(what) => format!("This app has another program tucked inside it ({what}), so it can't be listed."),
            ApkProblem::NotAllowed(why) => format!("Apps that {why} aren't allowed on Treeline."),
            ApkProblem::KnownBad(what) => format!("Shield recognised this app as {what}."),
        }
    }
}

// ---------- Little-endian reading, always bounds-checked ----------

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

// ---------- ZIP ----------

struct Entry {
    name: String,
    method: u16,
    comp: usize,
    size: usize,
    local: usize,
}

/// The central directory: (entries, where it starts).
fn zip_entries(b: &[u8]) -> Result<(Vec<Entry>, usize), ApkProblem> {
    let bad = |w| ApkProblem::NotAnApk(w);
    if b.len() < 22 {
        return Err(bad("too short"));
    }
    let lowest = b.len().saturating_sub(22 + 65_535);
    // The end record must really be the end (its comment reaching exactly to
    // the end of the file): a fake one hidden in a comment can show a
    // checker one list of files and Android another.
    let eocd = (lowest..=b.len() - 22)
        .rev()
        .find(|&i| u32_at(b, i) == Some(0x0605_4b50) && u16_at(b, i + 20).is_some_and(|c| i + 22 + c as usize == b.len()))
        .ok_or(bad("no ZIP directory"))?;
    let (disk, cd_disk) = (u16_at(b, eocd + 4).unwrap_or(1), u16_at(b, eocd + 6).unwrap_or(1));
    let count = u16_at(b, eocd + 10).unwrap_or(0) as usize;
    let cd_size = u32_at(b, eocd + 12).unwrap_or(0) as usize;
    let cd_at = u32_at(b, eocd + 16).unwrap_or(u32::MAX) as usize;
    if disk != 0 || cd_disk != 0 || count == 0xffff || cd_at == u32::MAX as usize {
        return Err(ApkProblem::Tricky("a split or ZIP64 archive".into()));
    }
    if cd_at.checked_add(cd_size).is_none_or(|end| end > eocd) {
        return Err(bad("damaged ZIP directory"));
    }
    if count > MAX_ENTRIES {
        return Err(ApkProblem::Tricky("too many files".into()));
    }
    let mut out = Vec::with_capacity(count);
    let mut at = cd_at;
    for _ in 0..count {
        if u32_at(b, at) != Some(0x0201_4b50) {
            return Err(bad("damaged ZIP directory"));
        }
        let flags = u16_at(b, at + 8).ok_or(bad("damaged"))?;
        let method = u16_at(b, at + 10).ok_or(bad("damaged"))?;
        let comp = u32_at(b, at + 20).ok_or(bad("damaged"))? as usize;
        let size = u32_at(b, at + 24).ok_or(bad("damaged"))? as usize;
        let n = u16_at(b, at + 28).ok_or(bad("damaged"))? as usize;
        let e = u16_at(b, at + 30).ok_or(bad("damaged"))? as usize;
        let c = u16_at(b, at + 32).ok_or(bad("damaged"))? as usize;
        let local = u32_at(b, at + 42).ok_or(bad("damaged"))? as usize;
        let raw = b.get(at + 46..at + 46 + n).ok_or(bad("damaged"))?;
        let name = std::str::from_utf8(raw).map_err(|_| ApkProblem::Tricky("a file name that isn't valid text".into()))?.to_string();
        if flags & 1 != 0 {
            return Err(ApkProblem::Tricky(format!("an encrypted file, {name}")));
        }
        out.push(Entry { name, method, comp, size, local });
        at += 46 + n + e + c;
        if at > cd_at + cd_size {
            return Err(bad("damaged ZIP directory"));
        }
    }
    Ok((out, cd_at))
}

/// Where an entry's (compressed) bytes are. The local header must name the
/// same file as the directory does.
fn entry_range(b: &[u8], e: &Entry) -> Result<(usize, usize), ApkProblem> {
    let bad = |w| ApkProblem::NotAnApk(w);
    if u32_at(b, e.local) != Some(0x0403_4b50) {
        return Err(bad("damaged file entry"));
    }
    let n = u16_at(b, e.local + 26).ok_or(bad("damaged"))? as usize;
    let x = u16_at(b, e.local + 28).ok_or(bad("damaged"))? as usize;
    if b.get(e.local + 30..e.local + 30 + n) != Some(e.name.as_bytes()) {
        return Err(ApkProblem::Tricky(format!("a file listed as {} but stored under another name", e.name)));
    }
    let start = e.local + 30 + n + x;
    let end = start.checked_add(e.comp).ok_or(bad("damaged"))?;
    if end > b.len() {
        return Err(bad("damaged file entry"));
    }
    Ok((start, end))
}

fn entry_bytes(b: &[u8], e: &Entry, limit: usize) -> Result<Vec<u8>, ApkProblem> {
    let bad = |w| ApkProblem::NotAnApk(w);
    let (start, end) = entry_range(b, e)?;
    let data = &b[start..end];
    if e.size > limit {
        return Err(ApkProblem::Tricky(format!("{} is far too big", e.name)));
    }
    match e.method {
        0 => Ok(data.to_vec()),
        8 => {
            let mut out = Vec::new();
            DeflateDecoder::new(data).take(limit as u64 + 1).read_to_end(&mut out).map_err(|_| bad("damaged compressed file"))?;
            if out.len() > limit {
                return Err(ApkProblem::Tricky(format!("{} unpacks to far more than it says", e.name)));
            }
            Ok(out)
        }
        _ => Err(ApkProblem::Tricky(format!("an unusual compression in {}", e.name))),
    }
}

// ---------- The signing block (v2 / v3) ----------

/// A length-prefixed (u32) piece starting at `at`: (its bytes, where the next starts).
fn lp(b: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let n = u32_at(b, at)? as usize;
    let end = at.checked_add(4)?.checked_add(n)?;
    Some((b.get(at + 4..end)?, end))
}

/// The first signer's first certificate in a v2/v3 block value.
fn first_cert(value: &[u8]) -> Option<&[u8]> {
    let (signers, _) = lp(value, 0)?;
    let (signer, _) = lp(signers, 0)?;
    let (signed_data, _) = lp(signer, 0)?;
    let (_digests, next) = lp(signed_data, 0)?;
    let (certs, _) = lp(signed_data, next)?;
    let (cert, _) = lp(certs, 0)?;
    (!cert.is_empty()).then_some(cert)
}

/// The signer's certificate fingerprint, and where the signing block starts.
fn signing_cert(b: &[u8], cd_at: usize) -> Option<([u8; 32], usize)> {
    let footer = cd_at.checked_sub(24)?;
    if b.get(footer + 8..footer + 24)? != b"APK Sig Block 42" {
        return None;
    }
    let size = u64_at(b, footer)? as usize;
    let start = cd_at.checked_sub(size.checked_add(8)?)?;
    if u64_at(b, start)? as usize != size {
        return None;
    }
    let mut at = start + 8;
    let end = footer;
    let mut found: Option<[u8; 32]> = None;
    while at + 12 <= end {
        let len = u64_at(b, at)? as usize;
        let id = u32_at(b, at + 8)?;
        let value = b.get(at + 12..(at + 8).checked_add(len)?)?;
        if matches!(id, SIG_V2 | SIG_V3 | SIG_V31)
            && found.is_none()
            && let Some(cert) = first_cert(value)
        {
            found = Some(Sha256::digest(cert).into());
        }
        at = (at + 8).checked_add(len)?;
    }
    found.map(|f| (f, start))
}

// ---------- Binary XML (the compiled AndroidManifest.xml) ----------

/// The manifest's string pool, read on demand: a crafted manifest can point
/// thousands of entries at one huge string, so nothing is copied out until
/// it's needed, and never more than a little at a time.
struct Strings<'a> {
    chunk: &'a [u8],
    count: usize,
    start: usize,
    header: usize,
    utf8: bool,
}

enum Str {
    Missing,
    TooLong,
    Text(String),
}

impl Str {
    fn text(self) -> Option<String> {
        match self {
            Str::Text(t) => Some(t),
            _ => None,
        }
    }
}

fn string_pool(chunk: &[u8]) -> Option<Strings<'_>> {
    let count = u32_at(chunk, 8)? as usize;
    let flags = u32_at(chunk, 16)?;
    let start = u32_at(chunk, 20)? as usize;
    if count > 200_000 {
        return None;
    }
    Some(Strings { chunk, count, start, header: u16_at(chunk, 2)? as usize, utf8: flags & 0x100 != 0 })
}

impl Strings<'_> {
    /// String `i`, if it's at most `max` bytes long.
    fn get(&self, i: usize, max: usize) -> Str {
        self.read(i, max).unwrap_or(Str::Missing)
    }

    fn read(&self, i: usize, max: usize) -> Option<Str> {
        if i >= self.count {
            return None;
        }
        let c = self.chunk;
        let off = u32_at(c, self.header.checked_add(i * 4)?)? as usize;
        let at = self.start.checked_add(off)?;
        Some(if self.utf8 {
            // UTF-16 length (1-2 bytes), then UTF-8 length (1-2 bytes), then bytes.
            let mut p = at;
            let l1 = *c.get(p)? as usize;
            p += if l1 & 0x80 != 0 { 2 } else { 1 };
            let l2 = *c.get(p)? as usize;
            let n = if l2 & 0x80 != 0 { ((l2 & 0x7f) << 8) | *c.get(p + 1)? as usize } else { l2 };
            p += if l2 & 0x80 != 0 { 2 } else { 1 };
            if n > max {
                return Some(Str::TooLong);
            }
            Str::Text(String::from_utf8_lossy(c.get(p..p + n)?).into_owned())
        } else {
            let l = u16_at(c, at)? as usize;
            let (n, p) = if l & 0x8000 != 0 { (((l & 0x7fff) << 16) | u16_at(c, at + 2)? as usize, at + 4) } else { (l, at + 2) };
            if n * 2 > max {
                return Some(Str::TooLong);
            }
            let units: Vec<u16> = (0..n).map(|k| u16_at(c, p + k * 2)).collect::<Option<_>>()?;
            Str::Text(String::from_utf16_lossy(&units))
        })
    }
}

#[derive(Default)]
struct Manifest {
    package: Option<String>,
    version_name: Option<String>,
    version_code: Option<u64>,
    min_sdk: Option<u32>,
    target_sdk: Option<u32>,
    label: Option<String>,
    permissions: BTreeSet<String>,
    /// Something built to confuse a checker (Shield refuses the app).
    strange: Option<&'static str>,
}

fn parse_manifest(x: &[u8]) -> Option<Manifest> {
    if u16_at(x, 0)? != 0x0003 {
        return None;
    }
    let total = (u32_at(x, 4)? as usize).min(x.len());
    let mut at = u16_at(x, 2)? as usize;
    let mut strings: Option<Strings> = None;
    let mut res_ids: Vec<u32> = Vec::new();
    let mut depth: usize = 0;
    let mut m = Manifest::default();
    // Attribute values, read only for the elements and attributes that matter.
    let value = |s: &Strings, raw: u32, dtype: u8, data: u32, m: &mut Manifest| -> Option<String> {
        let i = if raw != u32::MAX { raw } else if dtype == 0x03 { data } else { return None };
        match s.get(i as usize, MAX_VALUE_BYTES) {
            Str::Text(t) => Some(t),
            Str::TooLong => {
                m.strange.get_or_insert("an enormously long name or value");
                None
            }
            Str::Missing => None,
        }
    };
    while at + 8 <= total && m.strange.is_none() {
        let kind = u16_at(x, at)?;
        let size = u32_at(x, at + 4)? as usize;
        if size < 8 {
            return None;
        }
        let chunk = x.get(at..at.checked_add(size)?)?;
        match kind {
            0x0001 => strings = Some(string_pool(chunk)?),
            0x0180 => res_ids = (8..chunk.len()).step_by(4).filter_map(|o| u32_at(chunk, o)).collect(),
            0x0102 => {
                let s = strings.as_ref()?;
                // Longer names can't be any element Android acts on.
                let name = s.get(u32_at(chunk, 20)? as usize, 64).text().unwrap_or_default();
                let attr_start = u16_at(chunk, 24)? as usize;
                let attr_size = u16_at(chunk, 26)? as usize;
                let count = u16_at(chunk, 28)? as usize;
                if attr_size < 20 {
                    return None;
                }
                let wanted = matches!(
                    (depth, name.as_str()),
                    (0, "manifest") | (1, "uses-permission" | "uses-permission-sdk-23" | "uses-permission-sdk-m" | "uses-sdk" | "application") | (2, "service" | "receiver" | "activity" | "activity-alias" | "provider")
                );
                if wanted {
                    // Each attribute: (its Android ID or 0, its name index, raw, type, data).
                    let mut attrs: Vec<(u32, usize, u32, u8, u32)> = Vec::with_capacity(count.min(64));
                    for k in 0..count {
                        let a = 16 + attr_start + k * attr_size;
                        let name_i = u32_at(chunk, a + 4)? as usize;
                        let id = res_ids.get(name_i).copied().unwrap_or(0);
                        if id != 0 && attrs.iter().any(|t| t.0 == id) {
                            // Android reads one, a checker might read the other.
                            m.strange = Some("an attribute given twice");
                        }
                        attrs.push((id, name_i, u32_at(chunk, a + 8)?, *chunk.get(a + 15)?, u32_at(chunk, a + 16)?));
                    }
                    let by_id = |id: u32| attrs.iter().find(|a| a.0 == id).copied();
                    let num = |a: (u32, usize, u32, u8, u32)| matches!(a.3, 0x10 | 0x11).then_some(a.4);
                    match (depth, name.as_str()) {
                        (0, _) => {
                            let pkgs: Vec<_> = attrs.iter().filter(|a| a.0 == 0 && s.get(a.1, 16).text().as_deref() == Some("package")).copied().collect();
                            if pkgs.len() > 1 {
                                m.strange = Some("two package names");
                            }
                            m.package = pkgs.first().and_then(|a| value(s, a.2, a.3, a.4, &mut m));
                            m.version_code = by_id(ATTR_VERSION_CODE).and_then(|a| num(a).map(u64::from).or_else(|| value(s, a.2, a.3, a.4, &mut m).and_then(|t| t.parse().ok())));
                            m.version_name = by_id(ATTR_VERSION_NAME).and_then(|a| value(s, a.2, a.3, a.4, &mut m));
                        }
                        (1, "uses-sdk") => {
                            m.min_sdk = by_id(ATTR_MIN_SDK).and_then(|a| num(a).or_else(|| value(s, a.2, a.3, a.4, &mut m).and_then(|t| t.parse().ok())));
                            m.target_sdk = by_id(ATTR_TARGET_SDK).and_then(|a| num(a).or_else(|| value(s, a.2, a.3, a.4, &mut m).and_then(|t| t.parse().ok())));
                        }
                        (1, "application") => {
                            m.label = by_id(ATTR_LABEL).and_then(|a| value(s, a.2, a.3, a.4, &mut m));
                        }
                        (1, _) => {
                            if let Some(p) = by_id(ATTR_NAME).and_then(|a| value(s, a.2, a.3, a.4, &mut m)) {
                                m.permissions.insert(p);
                            }
                        }
                        _ => {
                            // A component that asks for a system power (accessibility,
                            // device admin, notification access…) is how an app gets it.
                            if let Some(p) = by_id(ATTR_PERMISSION).and_then(|a| value(s, a.2, a.3, a.4, &mut m))
                                && p.starts_with("android.permission.BIND_")
                            {
                                m.permissions.insert(p);
                            }
                        }
                    }
                    if m.permissions.len() > MAX_PERMISSIONS {
                        m.strange = Some("an unusually long list of permissions");
                    }
                }
                depth += 1;
            }
            0x0103 => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        at += size;
    }
    Some(m)
}

fn package_ok(p: &str) -> bool {
    let parts: Vec<&str> = p.split('.').collect();
    p.len() <= 150
        && parts.len() >= 2
        && parts.iter().all(|s| {
            let mut c = s.chars();
            c.next().is_some_and(|f| f.is_ascii_alphabetic()) && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        })
}

/// The first few bytes of an entry (without unpacking the rest).
fn head(b: &[u8], e: &Entry) -> Result<Vec<u8>, ApkProblem> {
    let (start, end) = entry_range(b, e)?;
    let data = &b[start..end];
    Ok(match e.method {
        0 => data[..data.len().min(8)].to_vec(),
        8 => {
            let mut out = Vec::new();
            let _ = DeflateDecoder::new(data).take(8).read_to_end(&mut out);
            out
        }
        _ => return Err(ApkProblem::Tricky(format!("an unusual compression in {}", e.name))),
    })
}

fn is_code_name(lower_base: &str) -> bool {
    lower_base.ends_with(".dex")
        || [".apk", ".jar", ".apks", ".xapk", ".aab", ".aar", ".so", ".exe", ".dll", ".bat", ".cmd", ".ps1", ".vbs", ".msi", ".scr"].iter().any(|x| lower_base.ends_with(x))
        || lower_base == "androidmanifest.xml"
}

/// Looks at what each file really is, whatever it's called. At the top
/// level only the app's own code is allowed (`classes*.dex` at the root,
/// native libraries under `lib/`); inside a ZIP tucked into the app, no code
/// at all.
fn look_inside(b: &[u8], entries: &[Entry], depth: u8, budget: &mut usize) -> Result<(), ApkProblem> {
    for e in entries {
        if e.name.ends_with('/') || e.size == 0 {
            continue;
        }
        let lower = e.name.to_ascii_lowercase();
        let base = lower.rsplit('/').next().unwrap_or("");
        let own_dex = depth == 0 && !lower.contains('/') && base.starts_with("classes") && base.ends_with(".dex");
        let own_lib = depth == 0 && lower.starts_with("lib/");
        if depth > 0 && is_code_name(base) {
            return Err(ApkProblem::HiddenPayload(e.name.clone()));
        }
        let h = head(b, e)?;
        if h.starts_with(b"dex\n") && !own_dex {
            return Err(ApkProblem::HiddenPayload(format!("Android code disguised as {}", e.name)));
        }
        if h.starts_with(b"\x7fELF") && !own_lib {
            return Err(ApkProblem::HiddenPayload(format!("a native program disguised as {}", e.name)));
        }
        if h.starts_with(b"PK\x03\x04") || h.starts_with(b"PK\x05\x06") {
            if depth > 0 {
                return Err(ApkProblem::Tricky(format!("ZIPs inside ZIPs ({})", e.name)));
            }
            if e.size > *budget {
                return Err(ApkProblem::Tricky(format!("{} is too big a ZIP to check", e.name)));
            }
            *budget -= e.size;
            let inner = entry_bytes(b, e, e.size)?;
            let (inner_entries, _) = zip_entries(&inner).map_err(|_| ApkProblem::Tricky(format!("a damaged ZIP inside the app ({})", e.name)))?;
            look_inside(&inner, &inner_entries, depth + 1, budget).map_err(|p| match p {
                ApkProblem::HiddenPayload(w) => ApkProblem::HiddenPayload(format!("{w}, inside {}", e.name)),
                other => other,
            })?;
        }
    }
    Ok(())
}

/// Checks an APK and reads what it is and what it may do.
pub fn inspect(bytes: &[u8], rules: &crate::rules::RuleSet) -> Result<ApkInfo, ApkProblem> {
    if bytes.len() > MAX_APK_BYTES {
        return Err(ApkProblem::TooLarge);
    }
    if !bytes.starts_with(b"PK\x03\x04") {
        return Err(ApkProblem::NotAnApk("it isn't a ZIP file"));
    }
    if let Some(hit) = rules.scan_app(bytes) {
        return Err(ApkProblem::KnownBad(hit.description));
    }
    let (entries, cd_at) = zip_entries(bytes)?;
    let mut seen = HashSet::new();
    let mut manifest = None;
    for e in &entries {
        let n = &e.name;
        if !seen.insert(n.as_str()) {
            return Err(ApkProblem::Tricky(format!("two files both called {n}")));
        }
        if n.starts_with('/') || n.contains('\\') || n.split('/').any(|p| p == ".." || p == ".") || n.chars().any(|c| c.is_control()) {
            return Err(ApkProblem::Tricky(format!("a file named {n:?}")));
        }
        let lower = n.to_ascii_lowercase();
        let base = lower.rsplit('/').next().unwrap_or("");
        let root_dex = !lower.contains('/') && base.starts_with("classes") && base.ends_with(".dex");
        if (base.ends_with(".dex") && !root_dex) || [".apk", ".jar", ".apks", ".xapk", ".aab", ".exe", ".dll", ".bat", ".cmd", ".ps1", ".vbs", ".msi", ".scr"].iter().any(|x| base.ends_with(x)) {
            return Err(ApkProblem::HiddenPayload(n.clone()));
        }
        if lower.ends_with(".so") && !lower.starts_with("lib/") {
            return Err(ApkProblem::HiddenPayload(n.clone()));
        }
        if n == "AndroidManifest.xml" {
            manifest = Some(e);
        }
    }
    let manifest = manifest.ok_or(ApkProblem::NotAnApk("no AndroidManifest.xml"))?;
    let (cert_sha256, block_at) = signing_cert(bytes, cd_at).ok_or(ApkProblem::Unsigned)?;
    // Every file's bytes in their own place, before the signing block: no
    // two names sharing (or overlapping) the same bytes.
    let mut ranges: Vec<(usize, usize, usize)> = Vec::with_capacity(entries.len());
    for e in &entries {
        let (start, end) = entry_range(bytes, e)?;
        ranges.push((e.local, end, start));
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|w| w[1].0 < w[0].1) || ranges.last().is_some_and(|r| r.1 > block_at) {
        return Err(ApkProblem::Tricky("files that overlap each other".into()));
    }
    // Look inside the files too: code hidden under another name, or in a
    // ZIP tucked inside the app.
    let mut budget = MAX_NESTED_BYTES;
    look_inside(bytes, &entries, 0, &mut budget)?;
    let x = entry_bytes(bytes, manifest, MAX_MANIFEST_BYTES)?;
    let m = parse_manifest(&x).ok_or(ApkProblem::NotAnApk("its manifest can't be read"))?;
    if let Some(why) = m.strange {
        return Err(ApkProblem::Tricky(why.into()));
    }
    let package = m.package.filter(|p| package_ok(p)).ok_or(ApkProblem::NotAnApk("no valid package name"))?;
    for p in &m.permissions {
        if p.len() > 200 || p.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(ApkProblem::Tricky("a strangely named permission".into()));
        }
        match p.as_str() {
            "android.permission.REQUEST_INSTALL_PACKAGES" | "android.permission.INSTALL_PACKAGES" | "android.permission.DELETE_PACKAGES" | "android.permission.REQUEST_DELETE_PACKAGES" => {
                return Err(ApkProblem::NotAllowed("install or remove other apps".into()));
            }
            "android.permission.BIND_DEVICE_ADMIN" => return Err(ApkProblem::NotAllowed("make themselves a device administrator (used to lock phones for ransom)".into())),
            _ => {}
        }
    }
    let label = m.label.filter(|l| !l.is_empty() && !l.starts_with("res/") && l.chars().count() <= 60 && !l.chars().any(|c| c.is_control()));
    Ok(ApkInfo {
        package,
        version_name: m.version_name.unwrap_or_default().chars().filter(|c| !c.is_control()).take(40).collect(),
        version_code: m.version_code.unwrap_or(0),
        min_sdk: m.min_sdk,
        target_sdk: m.target_sdk,
        permissions: m.permissions.into_iter().collect(),
        cert_sha256,
        label,
    })
}

/// Plain words for the permissions that matter most, for buyers.
pub fn risk(permission: &str) -> Option<&'static str> {
    let p = permission.strip_prefix("android.permission.").unwrap_or(permission);
    Some(match p {
        "BIND_ACCESSIBILITY_SERVICE" => "can see and control everything on screen (often abused to steal logins)",
        "SYSTEM_ALERT_WINDOW" => "can draw over other apps (can fake login screens)",
        "READ_SMS" | "RECEIVE_SMS" => "can read your text messages, including login codes",
        "SEND_SMS" => "can send text messages (can cost money)",
        "READ_CALL_LOG" | "WRITE_CALL_LOG" | "PROCESS_OUTGOING_CALLS" => "can see who you call",
        "CALL_PHONE" => "can make phone calls",
        "READ_CONTACTS" | "WRITE_CONTACTS" => "can read your contacts",
        "ACCESS_FINE_LOCATION" => "can see exactly where you are",
        "ACCESS_BACKGROUND_LOCATION" => "can track where you are even when closed",
        "RECORD_AUDIO" => "can use the microphone",
        "CAMERA" => "can use the camera",
        "MANAGE_EXTERNAL_STORAGE" => "can read and change all your files",
        "READ_EXTERNAL_STORAGE" | "READ_MEDIA_IMAGES" | "READ_MEDIA_VIDEO" => "can see your photos and videos",
        "QUERY_ALL_PACKAGES" => "can see every app you have",
        "BIND_NOTIFICATION_LISTENER_SERVICE" => "can read all your notifications, including messages and codes",
        "BIND_VPN_SERVICE" => "can see your internet traffic (it's a VPN)",
        "BIND_INPUT_METHOD" => "is a keyboard: sees everything you type",
        "READ_PHONE_STATE" | "READ_PHONE_NUMBERS" => "can read your phone number and call status",
        "WRITE_SETTINGS" => "can change system settings",
        "BODY_SENSORS" | "BODY_SENSORS_BACKGROUND" => "can read health sensors",
        "USE_FULL_SCREEN_INTENT" => "can take over the screen",
        "GET_ACCOUNTS" => "can see the accounts on your phone",
        _ => return None,
    })
}

#[cfg(test)]
pub(crate) mod testapk {
    //! Builds APKs exactly as Android's format specifies (binary XML as
    //! aapt writes it, ZIP, the v2 signing block), for the tests.
    use super::*;

    pub struct Elem {
        pub name: &'static str,
        /// (Android attribute ID or 0, plain name, value)
        pub attrs: Vec<(u32, &'static str, Val)>,
        pub kids: Vec<Elem>,
    }
    pub enum Val {
        S(&'static str),
        I(u32),
    }

    struct Pool {
        strings: Vec<String>,
    }
    impl Pool {
        fn idx(&mut self, s: &str) -> u32 {
            if let Some(i) = self.strings.iter().position(|x| x == s) {
                return i as u32;
            }
            self.strings.push(s.to_string());
            (self.strings.len() - 1) as u32
        }
    }

    fn collect(e: &Elem, ids: &mut Vec<(u32, &'static str)>) {
        for (id, n, _) in &e.attrs {
            if *id != 0 && !ids.iter().any(|x| x.1 == *n) {
                ids.push((*id, n));
            }
        }
        for k in &e.kids {
            collect(k, ids);
        }
    }

    fn chunk(kind: u16, header: &[u8], body: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend(kind.to_le_bytes());
        v.extend(((8 + header.len()) as u16).to_le_bytes());
        v.extend(((8 + header.len() + body.len()) as u32).to_le_bytes());
        v.extend(header);
        v.extend(body);
        v
    }

    fn write(e: &Elem, p: &mut Pool, out: &mut Vec<u8>, ns: u32) {
        let name = p.idx(e.name);
        let mut ext = Vec::new();
        ext.extend(u32::MAX.to_le_bytes()); // ns
        ext.extend(name.to_le_bytes());
        ext.extend(20u16.to_le_bytes());
        ext.extend(20u16.to_le_bytes());
        ext.extend((e.attrs.len() as u16).to_le_bytes());
        ext.extend([0u8; 6]);
        for (id, n, v) in &e.attrs {
            let ni = p.idx(n);
            ext.extend((if *id != 0 { ns } else { u32::MAX }).to_le_bytes());
            ext.extend(ni.to_le_bytes());
            match v {
                Val::S(s) => {
                    let si = p.idx(s);
                    ext.extend(si.to_le_bytes());
                    ext.extend([8, 0, 0, 0x03]);
                    ext.extend(si.to_le_bytes());
                }
                Val::I(i) => {
                    ext.extend(u32::MAX.to_le_bytes());
                    ext.extend([8, 0, 0, 0x10]);
                    ext.extend(i.to_le_bytes());
                }
            }
        }
        let mut head = Vec::new();
        head.extend(1u32.to_le_bytes()); // line
        head.extend(u32::MAX.to_le_bytes()); // comment
        out.extend(chunk(0x0102, &head, &ext));
        for k in &e.kids {
            write(k, p, out, ns);
        }
        let mut end = Vec::new();
        end.extend(u32::MAX.to_le_bytes());
        end.extend(name.to_le_bytes());
        out.extend(chunk(0x0103, &head, &end));
    }

    /// The manifest as binary XML; `utf8` picks the string encoding.
    pub fn axml(root: &Elem, utf8: bool, blank_names: bool) -> Vec<u8> {
        // Attribute names with IDs go first in the pool, matching the resource map.
        let mut ids = Vec::new();
        collect(root, &mut ids);
        let mut p = Pool { strings: ids.iter().map(|x| x.1.to_string()).collect() };
        let ns_uri = p.idx("http://schemas.android.com/apk/res/android");
        let ns_prefix = p.idx("android");
        let mut body = Vec::new();
        write(root, &mut p, &mut body, ns_uri);
        if blank_names {
            for s in p.strings.iter_mut().take(ids.len()) {
                s.clear(); // what some malware does to trip up parsers
            }
        }
        // String pool.
        let mut data = Vec::new();
        let mut offs = Vec::new();
        for s in &p.strings {
            offs.push(data.len() as u32);
            if utf8 {
                let n16 = s.encode_utf16().count();
                data.push(n16 as u8);
                data.push(s.len() as u8);
                data.extend(s.as_bytes());
                data.push(0);
            } else {
                let u: Vec<u16> = s.encode_utf16().collect();
                data.extend((u.len() as u16).to_le_bytes());
                for c in u {
                    data.extend(c.to_le_bytes());
                }
                data.extend([0, 0]);
            }
        }
        while data.len() % 4 != 0 {
            data.push(0);
        }
        let mut head = Vec::new();
        head.extend((p.strings.len() as u32).to_le_bytes());
        head.extend(0u32.to_le_bytes());
        head.extend((if utf8 { 0x100u32 } else { 0 }).to_le_bytes());
        head.extend((28 + offs.len() as u32 * 4).to_le_bytes());
        head.extend(0u32.to_le_bytes());
        let mut pool_body = Vec::new();
        for o in offs {
            pool_body.extend(o.to_le_bytes());
        }
        pool_body.extend(data);
        let pool = chunk(0x0001, &head, &pool_body);
        let resmap = chunk(0x0180, &[], &ids.iter().flat_map(|x| x.0.to_le_bytes()).collect::<Vec<u8>>());
        let mut nsh = Vec::new();
        nsh.extend(1u32.to_le_bytes());
        nsh.extend(u32::MAX.to_le_bytes());
        let mut nsb = Vec::new();
        nsb.extend(ns_prefix.to_le_bytes());
        nsb.extend(ns_uri.to_le_bytes());
        let ns_start = chunk(0x0100, &nsh, &nsb);
        let ns_end = chunk(0x0101, &nsh, &nsb);
        let mut all = Vec::new();
        all.extend(pool);
        all.extend(resmap);
        all.extend(ns_start);
        all.extend(body);
        all.extend(ns_end);
        chunk(0x0003, &[], &all)
    }

    /// A ZIP with these files (deflated when `deflate`), plus a v2 signing
    /// block naming `cert` when given.
    pub fn zip(files: &[(&str, Vec<u8>)], cert: Option<&[u8]>) -> Vec<u8> {
        use flate2::write::DeflateEncoder;
        use std::io::Write;
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, data) in files {
            let mut enc = DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(data).unwrap();
            let comp = enc.finish().unwrap();
            let local = out.len() as u32;
            out.extend(0x0403_4b50u32.to_le_bytes());
            out.extend([20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
            out.extend(0u32.to_le_bytes()); // crc (not checked here)
            out.extend((comp.len() as u32).to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(name.as_bytes());
            out.extend(&comp);
            cd.extend(0x0201_4b50u32.to_le_bytes());
            cd.extend([20, 0, 20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
            cd.extend(0u32.to_le_bytes());
            cd.extend((comp.len() as u32).to_le_bytes());
            cd.extend((data.len() as u32).to_le_bytes());
            cd.extend((name.len() as u16).to_le_bytes());
            cd.extend([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            cd.extend(local.to_le_bytes());
            cd.extend(name.as_bytes());
        }
        if let Some(cert) = cert {
            let w = |v: &[u8]| {
                let mut x = (v.len() as u32).to_le_bytes().to_vec();
                x.extend(v);
                x
            };
            let signed_data = [w(&[]), w(&w(cert)), w(&[])].concat();
            let signer = [w(&signed_data), w(&[]), w(&[])].concat();
            let value = w(&w(&signer));
            let mut pair = ((value.len() + 4) as u64).to_le_bytes().to_vec();
            pair.extend(SIG_V2.to_le_bytes());
            pair.extend(&value);
            let size = (pair.len() + 8 + 16) as u64;
            out.extend(size.to_le_bytes());
            out.extend(&pair);
            out.extend(size.to_le_bytes());
            out.extend(b"APK Sig Block 42");
        }
        let cd_at = out.len() as u32;
        out.extend(&cd);
        out.extend(0x0605_4b50u32.to_le_bytes());
        out.extend([0, 0, 0, 0]);
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((cd.len() as u32).to_le_bytes());
        out.extend(cd_at.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }

    pub fn manifest(pkg: &'static str, perms: &[&'static str], services: &[&'static str]) -> Elem {
        let mut kids: Vec<Elem> = vec![Elem { name: "uses-sdk", attrs: vec![(ATTR_MIN_SDK, "minSdkVersion", Val::I(26)), (ATTR_TARGET_SDK, "targetSdkVersion", Val::I(35))], kids: vec![] }];
        for p in perms {
            kids.push(Elem { name: "uses-permission", attrs: vec![(ATTR_NAME, "name", Val::S(p))], kids: vec![] });
        }
        let comps = services.iter().map(|s| Elem { name: "service", attrs: vec![(ATTR_NAME, "name", Val::S(".Svc")), (ATTR_PERMISSION, "permission", Val::S(s))], kids: vec![] }).collect();
        kids.push(Elem { name: "application", attrs: vec![(ATTR_LABEL, "label", Val::S("Trail Maps"))], kids: comps });
        Elem {
            name: "manifest",
            attrs: vec![(ATTR_VERSION_CODE, "versionCode", Val::I(42)), (ATTR_VERSION_NAME, "versionName", Val::S("1.4.2")), (0, "package", Val::S(pkg))],
            kids,
        }
    }

    pub fn apk(perms: &[&'static str], services: &[&'static str], extra: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let m = axml(&manifest("ca.trails.maps", perms, services), false, false);
        let mut files = vec![("AndroidManifest.xml", m), ("classes.dex", b"dex\n035\0 pretend code".to_vec()), ("res/drawable/icon.png", vec![1, 2, 3])];
        files.extend(extra.iter().map(|(n, b)| (*n, b.clone())));
        zip(&files, Some(b"0\x82\x01\x0a a pretend certificate"))
    }
}

#[cfg(test)]
mod tests {
    use super::testapk::*;
    use super::*;

    fn rules() -> crate::rules::RuleSet {
        crate::rules::RuleSet::builtin()
    }

    #[test]
    fn reads_what_an_app_is_and_everything_it_may_do() {
        let b = apk(&["android.permission.INTERNET", "android.permission.ACCESS_FINE_LOCATION", "android.permission.INTERNET"], &["android.permission.BIND_NOTIFICATION_LISTENER_SERVICE"], &[]);
        let i = inspect(&b, &rules()).unwrap();
        assert_eq!(i.package, "ca.trails.maps");
        assert_eq!((i.version_name.as_str(), i.version_code), ("1.4.2", 42));
        assert_eq!((i.min_sdk, i.target_sdk), (Some(26), Some(35)));
        assert_eq!(i.label.as_deref(), Some("Trail Maps"));
        assert_eq!(
            i.permissions,
            vec!["android.permission.ACCESS_FINE_LOCATION", "android.permission.BIND_NOTIFICATION_LISTENER_SERVICE", "android.permission.INTERNET"],
            "each once, and the special power its service asks for too"
        );
        assert_eq!(i.cert_sha256, <[u8; 32]>::from(Sha256::digest(b"0\x82\x01\x0a a pretend certificate")));
        assert!(risk("android.permission.ACCESS_FINE_LOCATION").is_some());
        assert!(risk("android.permission.INTERNET").is_none());
    }

    #[test]
    fn both_string_encodings_and_blanked_attribute_names_are_read() {
        for (utf8, blank) in [(true, false), (false, true), (true, true)] {
            let m = axml(&manifest("ca.trails.maps", &["android.permission.READ_SMS"], &[]), utf8, blank);
            let b = zip(&[("AndroidManifest.xml", m), ("classes.dex", vec![0])], Some(b"cert"));
            let i = inspect(&b, &rules()).unwrap();
            assert_eq!(i.permissions, vec!["android.permission.READ_SMS"], "utf8 {utf8} blank {blank}: nothing hides");
        }
    }

    #[test]
    fn unsigned_apps_are_refused() {
        let m = axml(&manifest("ca.trails.maps", &[], &[]), false, false);
        let b = zip(&[("AndroidManifest.xml", m), ("classes.dex", vec![0])], None);
        assert_eq!(inspect(&b, &rules()), Err(ApkProblem::Unsigned));
    }

    #[test]
    fn code_under_another_name_or_inside_a_zip_is_refused() {
        let dex = b"dex\n035\0 hidden code".to_vec();
        let elf = b"\x7fELF\x02\x01\x01 program".to_vec();
        for (name, data, why) in [("assets/font.ttf", dex.clone(), "dex disguised as a font"), ("assets/data.bin", elf, "a native program in assets")] {
            assert!(matches!(inspect(&apk(&[], &[], &[(name, data)]), &rules()), Err(ApkProblem::HiddenPayload(_))), "{why}");
        }
        let inner = zip(&[("classes.dex", dex.clone())], None);
        assert!(matches!(inspect(&apk(&[], &[], &[("assets/bundle.zip", inner)]), &rules()), Err(ApkProblem::HiddenPayload(_))), "code in a zip");
        let inner = zip(&[("payload/run.jar", vec![1, 2, 3])], None);
        assert!(matches!(inspect(&apk(&[], &[], &[("assets/maps.dat", inner)]), &rules()), Err(ApkProblem::HiddenPayload(_))), "a jar in a renamed zip");
        let inner = zip(&[("tiles/1.png", vec![9; 50])], None);
        assert!(inspect(&apk(&[], &[], &[("assets/tiles.zip", inner)]), &rules()).is_ok(), "a zip of pictures is fine");
    }

    #[test]
    fn zip_tricks_are_refused() {
        let good = apk(&[], &[], &[]);
        assert!(inspect(&good, &rules()).is_ok());
        // Something after the end record (where a second, fake one could hide).
        let mut b = good.clone();
        b.extend(b"PK\x05\x06 tail");
        assert!(inspect(&b, &rules()).is_err());
        // The directory says one name, the file itself another.
        let mut b = good.clone();
        let at = b.windows(9).position(|w| w == b"res/drawa").unwrap();
        b[at] = b'R';
        assert!(matches!(inspect(&b, &rules()), Err(ApkProblem::Tricky(_))));
    }

    #[test]
    fn manifest_tricks_are_refused() {
        // A permission name built to exhaust memory or hide in plain sight.
        let long: &'static str = Box::leak(format!("android.permission.{}", "A".repeat(5000)).into_boxed_str());
        assert!(matches!(inspect(&apk(&[long], &[], &[]), &rules()), Err(ApkProblem::Tricky(_))));
        // The same attribute twice: Android reads one, a checker might read the other.
        let mut m = manifest("ca.trails.maps", &[], &[]);
        m.kids.push(Elem { name: "uses-permission", attrs: vec![(ATTR_NAME, "name", Val::S("android.permission.INTERNET")), (ATTR_NAME, "name2", Val::S("android.permission.READ_SMS"))], kids: vec![] });
        let b = zip(&[("AndroidManifest.xml", axml(&m, true, false)), ("classes.dex", b"dex\n035\0".to_vec())], Some(b"cert"));
        assert!(matches!(inspect(&b, &rules()), Err(ApkProblem::Tricky(_))));
    }

    #[test]
    fn hidden_payloads_and_tricks_are_refused() {
        for (name, why) in [
            ("assets/payload.dex", "hidden code"),
            ("assets/update.apk", "an app inside"),
            ("res/raw/x.jar", "a jar inside"),
            ("assets/setup.exe", "a windows program"),
            ("assets/libevil.so", "native code outside lib/"),
        ] {
            let b = apk(&[], &[], &[(name, vec![1, 2, 3])]);
            assert!(matches!(inspect(&b, &rules()), Err(ApkProblem::HiddenPayload(_))), "{why}");
        }
        let b = apk(&[], &[], &[("../../etc/evil", vec![1])]);
        assert!(matches!(inspect(&b, &rules()), Err(ApkProblem::Tricky(_))));
        let b = apk(&[], &[], &[("classes.dex", vec![1])]);
        assert!(matches!(inspect(&b, &rules()), Err(ApkProblem::Tricky(_))), "two files with one name");
        // Normal app parts are fine.
        assert!(inspect(&apk(&[], &[], &[("lib/arm64-v8a/libmaps.so", vec![1]), ("classes2.dex", vec![1])]), &rules()).is_ok());
    }

    #[test]
    fn droppers_and_phone_lockers_are_refused() {
        let b = apk(&["android.permission.REQUEST_INSTALL_PACKAGES"], &[], &[]);
        assert!(matches!(inspect(&b, &rules()), Err(ApkProblem::NotAllowed(_))));
        let mut m = manifest("ca.trails.maps", &[], &[]);
        m.kids.last_mut().unwrap().kids.push(Elem { name: "receiver", attrs: vec![(ATTR_PERMISSION, "permission", Val::S("android.permission.BIND_DEVICE_ADMIN"))], kids: vec![] });
        let b = zip(&[("AndroidManifest.xml", axml(&m, false, false)), ("classes.dex", vec![0])], Some(b"cert"));
        assert!(matches!(inspect(&b, &rules()), Err(ApkProblem::NotAllowed(_))));
    }

    #[test]
    fn not_an_app_at_all() {
        assert!(inspect(b"MZ\x90\x00 a windows program", &rules()).is_err());
        let b = zip(&[("hello.txt", b"hi".to_vec())], Some(b"cert"));
        assert!(matches!(inspect(&b, &rules()), Err(ApkProblem::NotAnApk(_))));
        // Cut short anywhere: refused, never a crash.
        let full = apk(&["android.permission.CAMERA"], &[], &[]);
        for cut in (0..full.len()).step_by(7) {
            let _ = inspect(&full[..cut], &rules());
        }
    }
}

#[cfg(test)]
mod fixture {
    /// Writes `tests/fixtures/trail-maps.apk` (a spec-built test app) for
    /// the other crates' tests: `cargo test -p treeline-shield -- --ignored write_fixture`.
    #[test]
    #[ignore]
    fn write_fixture() {
        let b = super::testapk::apk(&["android.permission.INTERNET", "android.permission.ACCESS_FINE_LOCATION"], &[], &[("lib/arm64-v8a/libmaps.so", vec![7; 4000])]);
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/trail-maps.apk"), b).unwrap();
    }
}
