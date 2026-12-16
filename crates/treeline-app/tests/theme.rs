//! The colour theme is saved with the profile and comes back after a restart.

use treeline_app::session::Session;

#[test]
fn the_theme_is_remembered() {
    let dir = std::env::temp_dir().join(format!("tl-theme-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    {
        let mut s = Session::open(dir.clone());
        assert_eq!(s.me().unwrap()["theme"], "autumn", "Autumn is the default");
        assert!(s.set_theme("sunset").is_err(), "unknown themes are refused");
        s.set_theme("winter").unwrap();
    }
    let s = Session::open(dir.clone());
    assert_eq!(s.me().unwrap()["theme"], "winter");
    let _ = std::fs::remove_dir_all(&dir);
}
