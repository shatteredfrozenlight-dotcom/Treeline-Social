//! The status screen never carries an IP address, ours or anyone's.

use treeline_app::session::Session;

#[test]
fn the_status_screen_shows_no_ip_addresses() {
    let dir = std::env::temp_dir().join(format!("tl-noaddr-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let s = Session::open(dir.clone());
    let text = s.status().unwrap().to_string();
    for (ip, _) in treeline_net::lan::local_v4() {
        assert!(!text.contains(&ip.to_string()), "status shows {ip}: {text}");
    }
    assert!(!text.contains("wlan_addresses") && !text.contains("\"wlan_heard\""), "{text}");
    assert!(text.contains("wlan_on_network") && text.contains("connections"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}
