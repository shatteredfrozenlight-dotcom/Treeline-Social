//! Your profile (name, badges, bio, place) is signed into a card, shown on
//! your posts, and comes back after a restart.

use treeline_app::session::Session;

#[test]
fn profile_is_set_shown_and_remembered() {
    let dir = std::env::temp_dir().join(format!("tl-profile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let id;
    {
        let mut s = Session::open(dir.clone());
        let me = s.me().unwrap();
        id = me["id"].as_str().unwrap().to_string();
        assert!(me["all_badges"].as_array().unwrap().len() >= 30);
        assert_eq!(me["badges"].as_array().unwrap().len(), 0);

        // Unknown badge ids are dropped; the rest are kept in order.
        let me = s
            .set_profile(" Avery ", vec!["kayak".into(), "not-a-badge".into(), "pine".into()], "Paddling the coast.\r\nTea, not coffee.", "Squamish, BC", None)
            .unwrap();
        assert_eq!(me["name"], "Avery");
        assert_eq!(me["badges"], serde_json::json!(["kayak", "pine"]));
        assert_eq!(me["bio"], "Paddling the coast.\nTea, not coffee.");
        assert_eq!(me["place"], "Squamish, BC");

        assert!(s.set_profile("Avery", vec![], &"x".repeat(281), "", None).is_err(), "bio too long");
        assert!(s.set_profile("Avery", vec!["sun".into(), "moon".into(), "star".into(), "fire".into()], "", "", None).is_err(), "four badges");

        // Your posts carry your badges in the feed.
        s.publish("story", "Hello from the coast".into(), None, &[], None).unwrap();
        let feed = s.feed(false, None).unwrap();
        assert_eq!(feed[0]["badges"], serde_json::json!(["kayak", "pine"]));

        let v = s.profile_view(&id).unwrap();
        assert_eq!(v["mine"], true);
        assert_eq!(v["bio"], "Paddling the coast.\nTea, not coffee.");
        assert_eq!(v["posts"].as_array().unwrap().len(), 1);

        // Renaming keeps the badges and bio.
        s.set_name("Avery K").unwrap();
        assert_eq!(s.me().unwrap()["badges"], serde_json::json!(["kayak", "pine"]));
    }
    let s = Session::open(dir.clone());
    let me = s.me().unwrap();
    assert_eq!(me["name"], "Avery K");
    assert_eq!(me["badges"], serde_json::json!(["kayak", "pine"]));
    assert_eq!(s.profile_view(&id).unwrap()["place"], "Squamish, BC");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn picture_badge_is_checked_kept_and_restored() {
    const JPEG: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg");
    let dir = std::env::temp_dir().join(format!("tl-photo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let hash;
    {
        let mut s = Session::open(dir.clone());
        assert!(s.set_badge_photo("virus.exe", b"MZ\x90\x00 this is not a picture at all").is_err());
        hash = s.set_badge_photo("me.jpg", JPEG).unwrap()["hash"].as_str().unwrap().to_string();
        let me = s.set_profile("Avery", vec!["pine".into()], "", "", Some(&hash)).unwrap();
        assert_eq!(me["photo"], hash.as_str());
        assert!(s.media_bytes(&hash).is_ok(), "shown here, re-checked by Shield");
        s.publish("story", "hi".into(), None, &[], None).unwrap();
        assert_eq!(s.feed(false, None).unwrap()[0]["badge_photo"], hash.as_str());
        let me_id = s.me().unwrap()["id"].as_str().unwrap().to_string();
        assert_eq!(s.photos().unwrap()[&me_id], hash.as_str(), "your picture replaces your initials");
    }
    {
        // After a restart the picture is still there for others to fetch.
        let mut s = Session::open(dir.clone());
        assert_eq!(s.me().unwrap()["photo"], hash.as_str());
        assert!(s.media_bytes(&hash).is_ok());
        // Removing it.
        let me = s.set_profile("Avery", vec![], "", "", None).unwrap();
        assert!(me["photo"].is_null());
    }
    let _ = std::fs::remove_dir_all(&dir);
}
