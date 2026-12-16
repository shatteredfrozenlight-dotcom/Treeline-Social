//! What the app keeps on disk is owner-only from the first byte, and a
//! damaged key file is never silently swapped for a new identity.

use std::fs;
use treeline_app::{chatvault, store};

fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("tl-files-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

#[cfg(unix)]
#[test]
fn keys_and_folder_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir("perm").join("nested");
    let id = store::load_or_create_identity(&d, 1_790_000_000);
    let _ = chatvault::vault_key(&d);
    store::save_profile(&d, &store::Profile::default());
    let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&d), 0o700, "folder");
    for f in ["identity.json", "chat.key", "profile.json"] {
        assert_eq!(mode(&d.join(f)), 0o600, "{f}");
    }
    // No temporary copies left lying around.
    assert!(fs::read_dir(&d).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".part")));
    // Same identity next time.
    assert_eq!(store::load_or_create_identity(&d, 1_790_000_999).id(), id.id());
}

#[test]
fn a_damaged_identity_file_is_kept_aside_not_overwritten() {
    let d = dir("broken");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("identity.json"), b"{\"sign\":\"half-writ").unwrap();
    let _ = store::load_or_create_identity(&d, 1_790_000_000);
    let kept: Vec<_> = fs::read_dir(&d)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("identity.unreadable-"))
        .collect();
    assert_eq!(kept.len(), 1, "old file set aside");
    assert_eq!(fs::read(d.join(&kept[0])).unwrap(), b"{\"sign\":\"half-writ");
}
