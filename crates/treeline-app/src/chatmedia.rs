//! Photos, voice notes, videos and files from private messages, on disk.
//!
//! Each is its own file in `chat-media/`, sealed with ChaCha20-Poly1305
//! under the same vault key as the chat history, named by the file's
//! SHA-256 (which says nothing about what's in it). They're never part of
//! what the mesh carries or serves to others. A file no message in the
//! history points to any more is removed.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use treeline_chat::vault::{open_bytes, seal_bytes};

const DIR: &str = "chat-media";

fn path(dir: &Path, hash: &[u8; 32]) -> PathBuf {
    dir.join(DIR).join(format!("{}.sealed", hex::encode(hash)))
}

/// Keeps `bytes` (whose SHA-256 is `hash`), sealed.
pub fn put(dir: &Path, key: &[u8; 32], hash: &[u8; 32], bytes: &[u8]) -> std::io::Result<()> {
    let p = path(dir, hash);
    if p.exists() {
        return Ok(());
    }
    crate::store::private_dir(&dir.join(DIR))?;
    let sealed = seal_bytes(key, bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
    crate::store::write_private(&p, &sealed)
}

/// The bytes, if they're here and open with this device's key.
pub fn get(dir: &Path, key: &[u8; 32], hash: &[u8; 32]) -> Option<Vec<u8>> {
    let sealed = fs::read(path(dir, hash)).ok()?;
    open_bytes(key, &sealed).ok()
}

pub fn has(dir: &Path, hash: &[u8; 32]) -> bool {
    path(dir, hash).exists()
}

/// Removes files nothing points to any more.
pub fn tidy(dir: &Path, keep: &HashSet<[u8; 32]>) {
    let Ok(rd) = fs::read_dir(dir.join(DIR)) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let keep_it = name
            .strip_suffix(".sealed")
            .and_then(|h| hex::decode(h).ok())
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .is_some_and(|h| keep.contains(&h));
        if !keep_it {
            let _ = fs::remove_file(e.path());
        }
    }
}
