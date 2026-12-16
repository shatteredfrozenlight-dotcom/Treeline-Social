//! The app lock on computers.
//!
//! When it's on, the keys that make you *you* on Treeline (your identity
//! keys and the key your private messages, deals and bought apps are sealed
//! with) are no longer kept on disk as they are: they're sealed under a key
//! made from your PIN with Argon2id, a deliberately slow, memory-hungry
//! function, so guessing PINs from a copy of the files takes a very long
//! time for each guess. Without the PIN, someone with the computer's files
//! can't read your private messages or post as you, and deleting the lock
//! file doesn't get them in: it only throws the keys away.
//!
//! Once you've unlocked after Treeline starts, the keys stay in memory:
//! locking again hides the screens while the mesh keeps running underneath.
//! The one thing that waits for the PIN is starting up.
//!
//! Phones use the phone's own screen lock instead (and Android already
//! keeps each app's files encrypted under it).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

const FILE: &str = "applock";
const MAGIC: &[u8] = b"TLLK2";
const AAD: &[u8] = b"treeline/applock/v2";
const IDENTITY_FILE: &str = "identity.json";
const CHAT_KEY_FILE: &str = "chat.key";
/// Argon2id: 64 MiB of memory and 3 passes for every guess.
const M_KIB: u32 = 64 * 1024;
const T_COST: u32 = 3;
/// Wrong tries before a pause.
const FREE_TRIES: u32 = 5;
pub const PIN_MIN: usize = 6;
pub const PIN_MAX: usize = 64;

/// What the lock keeps sealed: the identity file and the vault key, exactly
/// as they'd otherwise sit on disk.
#[derive(Clone, Serialize, Deserialize)]
pub struct Secrets {
    pub identity_json: Vec<u8>,
    pub chat_key: [u8; 32],
}

impl Drop for Secrets {
    fn drop(&mut self) {
        self.identity_json.zeroize();
        self.chat_key.zeroize();
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Lock {
    salt: [u8; 16],
    m_kib: u32,
    t_cost: u32,
    /// Lock again after this many minutes without use (0: only when Treeline
    /// starts or you press Lock now).
    idle_minutes: u32,
    /// Wrong tries in a row, and when the last one was.
    wrong: u32,
    wrong_at: u64,
    nonce: [u8; 12],
    sealed: Vec<u8>,
}

pub struct AppLock {
    dir: PathBuf,
    lock: Option<Lock>,
}

fn kek(pin: &str, salt: &[u8; 16], m_kib: u32, t_cost: u32) -> Result<Zeroizing<[u8; 32]>, String> {
    let params = Params::new(m_kib, t_cost, 1, Some(32)).map_err(|e| e.to_string())?;
    let mut out = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(pin.as_bytes(), salt, out.as_mut())
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Seconds to wait before the next try, after `wrong` wrong ones.
fn pause_for(wrong: u32) -> u64 {
    if wrong < FREE_TRIES { 0 } else { (30u64 << (wrong - FREE_TRIES).min(8)).min(3_600) }
}

/// Writes owner-only, all the way to disk, then swaps it in.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    crate::store::write_private(path, data)
}

/// Overwrites a file with zeros, flushes it, then removes it.
fn shred(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        if let Ok(mut f) = fs::OpenOptions::new().write(true).open(path) {
            let zeros = vec![0u8; meta.len() as usize];
            let _ = f.write_all(&zeros);
            let _ = f.sync_all();
        }
        let _ = fs::remove_file(path);
    }
}

impl AppLock {
    pub fn load(dir: &Path) -> AppLock {
        let lock = fs::read(dir.join(FILE)).ok().and_then(|b| b.strip_prefix(MAGIC).and_then(|r| postcard::from_bytes::<Lock>(r).ok()));
        AppLock { dir: dir.to_path_buf(), lock }
    }

    fn save(&self) -> Result<(), String> {
        match &self.lock {
            Some(l) => {
                let mut b = MAGIC.to_vec();
                b.extend(postcard::to_allocvec(l).map_err(|e| e.to_string())?);
                write_private(&self.dir.join(FILE), &b).map_err(|e| format!("Couldn't save the lock: {e}"))
            }
            None => {
                let _ = fs::remove_file(self.dir.join(FILE));
                Ok(())
            }
        }
    }

    pub fn is_on(&self) -> bool {
        self.lock.is_some()
    }

    pub fn idle_minutes(&self) -> u32 {
        self.lock.as_ref().map(|l| l.idle_minutes).unwrap_or(0)
    }

    /// Seconds before another try is allowed.
    pub fn wait_secs(&self, now: u64) -> u64 {
        self.lock.as_ref().map(|l| (l.wrong_at + pause_for(l.wrong)).saturating_sub(now)).unwrap_or(0)
    }

    fn pin_ok(pin: &str) -> Result<(), String> {
        let n = pin.chars().count();
        if !(PIN_MIN..=PIN_MAX).contains(&n) || pin.chars().any(char::is_control) {
            return Err(format!("Use {PIN_MIN} to {PIN_MAX} characters. Longer, with letters, is much harder to guess."));
        }
        Ok(())
    }

    fn seal(secrets: &Secrets, pin: &str, idle_minutes: u32) -> Result<Lock, String> {
        let salt: [u8; 16] = rand::random();
        let nonce: [u8; 12] = rand::random();
        let k = kek(pin, &salt, M_KIB, T_COST)?;
        let plain = Zeroizing::new(postcard::to_allocvec(secrets).map_err(|e| e.to_string())?);
        let sealed = ChaCha20Poly1305::new(Key::from_slice(k.as_ref()))
            .encrypt(Nonce::from_slice(&nonce), Payload { msg: &plain, aad: AAD })
            .map_err(|_| "Couldn't seal the keys.".to_string())?;
        Ok(Lock { salt, m_kib: M_KIB, t_cost: T_COST, idle_minutes: idle_minutes.min(240), wrong: 0, wrong_at: 0, nonce, sealed })
    }

    fn open(l: &Lock, pin: &str) -> Option<Secrets> {
        let k = kek(pin, &l.salt, l.m_kib, l.t_cost).ok()?;
        let plain = Zeroizing::new(
            ChaCha20Poly1305::new(Key::from_slice(k.as_ref())).decrypt(Nonce::from_slice(&l.nonce), Payload { msg: &l.sealed, aad: AAD }).ok()?,
        );
        postcard::from_bytes(&plain).ok()
    }

    /// Checks a PIN and returns the keys. Wrong tries in a row bring longer
    /// and longer pauses.
    pub fn check(&mut self, pin: &str, now: u64) -> Result<Secrets, String> {
        let Some(l) = &mut self.lock else { return Err("The lock is off.".into()) };
        let wait = (l.wrong_at + pause_for(l.wrong)).saturating_sub(now);
        if wait > 0 {
            return Err(format!("Too many wrong tries. Try again in {}.", if wait >= 90 { format!("{} minutes", wait.div_ceil(60)) } else { format!("{wait} seconds") }));
        }
        if let Some(s) = Self::open(l, pin) {
            if l.wrong != 0 {
                l.wrong = 0;
                l.wrong_at = 0;
                let _ = self.save();
            }
            // Left over from a crash while the lock was being turned on.
            shred(&self.dir.join(IDENTITY_FILE));
            shred(&self.dir.join(CHAT_KEY_FILE));
            return Ok(s);
        }
        l.wrong += 1;
        l.wrong_at = now;
        let left = FREE_TRIES.saturating_sub(l.wrong);
        let _ = self.save();
        Err(if left > 0 { format!("That's not it. {left} more {} before a pause.", if left == 1 { "try" } else { "tries" }) } else { "That's not it. Wait a bit before trying again.".into() })
    }

    /// Turns the lock on: seals the identity and vault key under `pin`, checks
    /// the sealed copy opens, then wipes the plain files.
    pub fn turn_on(&mut self, pin: &str, idle_minutes: u32) -> Result<(), String> {
        if self.is_on() {
            return Err("The lock is already on.".into());
        }
        Self::pin_ok(pin)?;
        let identity_json = fs::read(self.dir.join(IDENTITY_FILE)).map_err(|_| "Couldn't read your identity file.".to_string())?;
        let chat_key: [u8; 32] = fs::read(self.dir.join(CHAT_KEY_FILE)).ok().and_then(|b| b.try_into().ok()).ok_or("Couldn't read your message key.")?;
        let secrets = Secrets { identity_json, chat_key };
        let lock = Self::seal(&secrets, pin, idle_minutes)?;
        if Self::open(&lock, pin).is_none_or(|s| s.identity_json != secrets.identity_json || s.chat_key != secrets.chat_key) {
            return Err("Couldn't check the sealed keys; the lock wasn't turned on.".into());
        }
        self.lock = Some(lock);
        if let Err(e) = self.save() {
            self.lock = None;
            return Err(e);
        }
        shred(&self.dir.join(IDENTITY_FILE));
        shred(&self.dir.join(CHAT_KEY_FILE));
        Ok(())
    }

    /// Changes the PIN and/or the idle time (needs the current PIN).
    pub fn change(&mut self, old: &str, new: Option<&str>, idle_minutes: u32, now: u64) -> Result<(), String> {
        let s = self.check(old, now)?;
        let pin = match new {
            Some(p) => {
                Self::pin_ok(p)?;
                p.to_string()
            }
            None => old.to_string(),
        };
        let lock = Self::seal(&s, &pin, idle_minutes)?;
        self.lock = Some(lock);
        self.save()
    }

    /// Turns the lock off (needs the PIN): the keys go back on disk as before.
    pub fn turn_off(&mut self, pin: &str, now: u64) -> Result<(), String> {
        let s = self.check(pin, now)?;
        write_private(&self.dir.join(IDENTITY_FILE), &s.identity_json).map_err(|e| format!("Couldn't put the keys back: {e}"))?;
        write_private(&self.dir.join(CHAT_KEY_FILE), &s.chat_key).map_err(|e| format!("Couldn't put the keys back: {e}"))?;
        self.lock = None;
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("applock-{}-{}", std::process::id(), rand::random::<u32>()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join(IDENTITY_FILE), b"{\"sign\":\"aa\"}").unwrap();
        fs::write(d.join(CHAT_KEY_FILE), [7u8; 32]).unwrap();
        d
    }

    #[test]
    fn the_keys_are_sealed_under_the_pin_and_come_back_with_it() {
        let d = dir();
        let mut l = AppLock::load(&d);
        assert!(l.turn_on("1234", 5).is_err(), "too short");
        l.turn_on("cedar-4821", 5).unwrap();
        // Nothing readable is left: the plain files are gone, and the lock
        // file doesn't contain them.
        assert!(!d.join(IDENTITY_FILE).exists() && !d.join(CHAT_KEY_FILE).exists());
        let raw = fs::read(d.join(FILE)).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"\"sign\""));
        let mut l = AppLock::load(&d);
        assert!(l.is_on());
        assert_eq!(l.idle_minutes(), 5);
        assert!(l.check("cedar-4822", 10).is_err());
        let s = l.check("cedar-4821", 11).unwrap();
        assert_eq!(s.chat_key, [7u8; 32]);
        // A new PIN; the old one stops working.
        l.change("cedar-4821", Some("spruce-77"), 15, 12).unwrap();
        assert!(l.check("cedar-4821", 13).is_err());
        assert_eq!(AppLock::load(&d).idle_minutes(), 15);
        // Off: the keys go back as they were.
        let mut l = AppLock::load(&d);
        l.turn_off("spruce-77", 14).unwrap();
        assert_eq!(fs::read(d.join(CHAT_KEY_FILE)).unwrap(), vec![7u8; 32]);
        assert!(!AppLock::load(&d).is_on());
    }

    #[test]
    fn a_changed_lock_file_doesnt_open() {
        let d = dir();
        let mut l = AppLock::load(&d);
        l.turn_on("cedar-4821", 0).unwrap();
        let mut raw = fs::read(d.join(FILE)).unwrap();
        let n = raw.len();
        raw[n - 3] ^= 1;
        fs::write(d.join(FILE), raw).unwrap();
        assert!(AppLock::load(&d).check("cedar-4821", 1).is_err());
    }

    #[test]
    fn guessing_brings_pauses() {
        let d = dir();
        let mut l = AppLock::load(&d);
        l.turn_on("cedar-4821", 0).unwrap();
        for i in 0..FREE_TRIES {
            assert!(l.check("wrong-pin", 100 + i as u64).is_err());
        }
        let mut l = AppLock::load(&d);
        assert!(l.wait_secs(105) > 0);
        assert!(l.check("cedar-4821", 105).is_err(), "even the right PIN waits");
        l.check("cedar-4821", 100 + 4 + 31).unwrap();
    }
}
