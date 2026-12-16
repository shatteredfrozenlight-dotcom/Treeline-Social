//! Closing the app (or the phone restarting) doesn't lose what it carries.

use treeline_app::session::Session;

const JPEG: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg");

#[test]
fn posts_and_photos_survive_closing_the_app() {
    let dir = std::env::temp_dir().join(format!("tl-carried-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let photo;
    {
        let mut s = Session::open(dir.clone());
        let m = s.attach("tide.jpg", JPEG).unwrap();
        photo = m["hash"].as_str().unwrap().to_string();
        s.publish("story", "Low tide at Porteau Cove".into(), None, std::slice::from_ref(&photo), None).unwrap();
        s.publish("story", "Second one".into(), None, &[], None).unwrap();
        // Saved within a few seconds by the tick loop; this does it at once.
        s.tick(u64::MAX / 2);
    }
    let s = Session::open(dir.clone());
    let feed = s.feed(false, None).unwrap();
    let texts: Vec<&str> = feed.as_array().unwrap().iter().map(|p| p["text"].as_str().unwrap()).collect();
    assert!(texts.contains(&"Low tide at Porteau Cove"), "{texts:?}");
    assert!(texts.contains(&"Second one"));
    assert!(s.media_bytes(&photo).is_ok(), "the photo came back too");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn going_offline_saves_and_comes_back() {
    let dir = std::env::temp_dir().join(format!("tl-offline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    {
        let mut s = Session::open(dir.clone());
        s.publish("story", "Written just before disconnecting".into(), None, &[], None).unwrap();
        s.set_online(false);
        assert!(!s.is_online());
        assert_eq!(s.status().unwrap()["online"], false);
        // Saved straight away when going offline, no tick needed.
    }
    let mut s = Session::open(dir.clone());
    assert_eq!(s.feed(false, None).unwrap()[0]["text"], "Written just before disconnecting");
    s.set_online(true);
    assert!(s.is_online());
    let _ = std::fs::remove_dir_all(&dir);
}
