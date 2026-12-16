//! What an app keeps on disk: the identity keys and a small profile.
//!
//! The identity file is created owner-only on Linux and Android (and lives
//! in the app's private storage on Android and in the user profile on
//! Windows). Moving
//! the keys into the OS keyring (Secret Service / Windows Credential Manager)
//! is planned with the storage build.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use treeline_core::identity::{Identity, KeyKind};

#[derive(Serialize, Deserialize)]
struct StoredIdentity {
    sign: String,
    dh: String,
    created_at: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Profile {
    /// What you call yourself on this device.
    pub my_name: String,
    /// Names you gave the people you paired with (hex id -> name).
    pub petnames: HashMap<String, String>,
    /// People hidden from the public timeline on this device (hex ids).
    #[serde(default)]
    pub hidden: Vec<String>,
    /// Relays to keep connected ("host:port").
    pub relays: Vec<String>,
    /// Pairing codes of people verified in person, restored at start-up.
    #[serde(default)]
    pub paired: Vec<String>,
    /// "autumn" (default), "winter" or "northern".
    #[serde(default)]
    pub theme: String,
    /// Your profile card as last signed (badges, bio, place live in it).
    #[serde(default)]
    pub card: Option<treeline_core::profile::ProfileCard>,
    /// Your picture badge's bytes (hex), so others can fetch it after a restart.
    #[serde(default)]
    pub badge_photo: Option<String>,
    /// Your own wallet, for getting paid: kept on this device only and sent
    /// only when you choose to, in a private message. (coin, address)
    #[serde(default)]
    pub wallet: Option<(String, String)>,
    /// People whose community alerts you've muted (hex ids).
    #[serde(default)]
    pub muted_alerts: Vec<String>,
}

/// The app's folder, created owner-only (0700) so nobody else on the
/// computer can even list what's in it.
pub(crate) fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if !dir.exists() {
            fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)
    }
}

/// Writes a file only its owner can read (0600 from the moment it exists, not
/// changed afterwards), via a temporary file and a rename, so a crash or a
/// full disk never leaves it half-written.
pub(crate) fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".part");
    let tmp = path.with_file_name(name);
    let _ = fs::remove_file(&tmp);
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp, path)
}

/// An identity from the bytes of an identity file (as the app lock keeps it).
pub fn identity_from_json(bytes: &[u8]) -> Option<Identity> {
    let s: StoredIdentity = serde_json::from_slice(bytes).ok()?;
    let sign = <[u8; 32]>::try_from(hex::decode(&s.sign).ok()?).ok()?;
    let dh = <[u8; 32]>::try_from(hex::decode(&s.dh).ok()?).ok()?;
    Some(Identity::from_secret_bytes(sign, dh, KeyKind::Human, s.created_at))
}

pub fn load_or_create_identity(dir: &Path, now: u64) -> Identity {
    let path = dir.join("identity.json");
    let _ = private_dir(dir);
    if let Ok(text) = fs::read_to_string(&path)
        && let Ok(s) = serde_json::from_str::<StoredIdentity>(&text)
        && let (Ok(sign), Ok(dh)) = (hex::decode(&s.sign), hex::decode(&s.dh))
        && let (Ok(sign), Ok(dh)) = (<[u8; 32]>::try_from(sign), <[u8; 32]>::try_from(dh))
    {
        return Identity::from_secret_bytes(sign, dh, KeyKind::Human, s.created_at);
    }
    // A file that's there but can't be read is never silently replaced: it's
    // set aside so the old keys can still be recovered by hand.
    if path.exists() {
        let _ = fs::rename(&path, dir.join(format!("identity.unreadable-{now}.json")));
    }
    let id = Identity::generate(KeyKind::Human, now);
    let (sign, dh) = id.secret_bytes();
    let s = StoredIdentity { sign: hex::encode(sign), dh: hex::encode(dh), created_at: now };
    let _ = write_private(&path, serde_json::to_string(&s).unwrap_or_default().as_bytes());
    id
}

pub fn profile_path(dir: &Path) -> PathBuf {
    dir.join("profile.json")
}

pub fn load_profile(dir: &Path) -> Profile {
    fs::read_to_string(profile_path(dir)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_profile(dir: &Path, p: &Profile) {
    let _ = private_dir(dir);
    let _ = write_private(&profile_path(dir), serde_json::to_string_pretty(p).unwrap_or_default().as_bytes());
}
