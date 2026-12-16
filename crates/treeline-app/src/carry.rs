//! Saving what this device carries (posts, profile cards, vouches, sealed
//! mail for others, and the photos and clips they point to) so that it
//! survives the app closing or the phone restarting, and keeps being
//! passed along until each post's 7 days are up.
//!
//! Everything is checked again when it's loaded (signatures, proof-of-work,
//! hashes); expired things are dropped then and as they expire.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use treeline_net::service::{SavedMesh, Service};

const FILE: &str = "carried.bin";
const MEDIA_DIR: &str = "carried-media";
/// Listings (things for sale), saved apart so older save files still load.
const MARKET_FILE: &str = "market.bin";

fn media_dir(dir: &Path) -> PathBuf {
    dir.join(MEDIA_DIR)
}

/// Writes `data` to `path` without ever leaving a half-written file, owner-only.
/// (What you carry is mostly public, but which posts and sealed mail you
/// happen to carry says where you've been, so it stays private too.)
fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    crate::store::write_private(path, data)
}

/// Saves everything carried. Media files are written once and removed
/// when nothing here points to them any more.
pub fn save(dir: &Path, svc: &Service) -> io::Result<()> {
    let bytes = postcard::to_allocvec(&svc.saved_state()).map_err(io::Error::other)?;
    write_atomic(&dir.join(FILE), &bytes)?;
    write_atomic(&dir.join(MARKET_FILE), &svc.market_to_save())?;

    let mdir = media_dir(dir);
    crate::store::private_dir(&mdir)?;
    let mut keep = HashSet::new();
    for (hash, data, received_at) in svc.media_to_save() {
        let name = format!("{}-{}", hex::encode(hash), received_at);
        let path = mdir.join(&name);
        if !path.exists() {
            write_atomic(&path, data)?;
        }
        keep.insert(name);
    }
    for e in fs::read_dir(&mdir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !keep.contains(&name) {
            let _ = fs::remove_file(e.path());
        }
    }
    Ok(())
}

/// Loads what was saved. Returns how many posts came back.
pub fn load(dir: &Path, svc: &mut Service, now: u64) -> usize {
    let mdir = media_dir(dir);
    if let Ok(entries) = fs::read_dir(&mdir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some((h, at)) = name.split_once('-') else { continue };
            let (Ok(h), Ok(at)) = (hex::decode(h), at.parse::<u64>()) else { continue };
            let Ok(hash) = <[u8; 32]>::try_from(h.as_slice()) else { continue };
            if let Ok(bytes) = fs::read(e.path())
                && !svc.restore_media(hash, bytes, at)
            {
                let _ = fs::remove_file(e.path()); // damaged
            }
        }
    }
    let n = match fs::read(dir.join(FILE)).ok().and_then(|b| SavedMesh::decode(&b)) {
        Some(saved) => svc.restore(saved, now),
        None => 0,
    };
    if let Ok(b) = fs::read(dir.join(MARKET_FILE)) {
        svc.restore_market(&b, now);
    }
    n
}
