//! The marketplace as the screens see it: sell something, mark it sold, put
//! it back up, take it down, and find it all still there after a restart.

use treeline_app::session::Session;

const JPEG: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg");

#[test]
fn sell_mark_sold_and_come_back_after_a_restart() {
    let dir = std::env::temp_dir().join(format!("tl-market-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let id;
    {
        let mut s = Session::open(dir.clone());
        // Something that isn't a picture can't be a listing photo.
        assert!(s.publish_listing("Canoe", "", "$900", &[], None, None).is_err(), "needs a photo");
        let photo = s.attach("canoe.jpg", JPEG).unwrap();
        let hash = photo["hash"].as_str().unwrap().to_string();
        assert!(s.publish_listing("Canoe", "", "$900", std::slice::from_ref(&hash), Some("Bitcoin"), Some("not an address!")).is_err());
        id = s
            .publish_listing("Cedar strip canoe", "16 ft, two paddles.", "$900", &[hash], Some("Bitcoin"), Some("bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh"))
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();
        let m = s.market(true).unwrap();
        assert_eq!(m.as_array().unwrap().len(), 1);
        assert_eq!(m[0]["price"], "$900");
        assert_eq!(m[0]["wallet"]["coin"], "Bitcoin");
        assert_eq!(m[0]["mine"], true);
        assert_eq!(m[0]["photos_ready"][0], true);
        assert!(s.message_seller(&id).is_err(), "not to yourself");

        let qr = s.wallet_qr("bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh").unwrap();
        assert!(qr["svg"].as_str().unwrap().starts_with("<?xml") || qr["svg"].as_str().unwrap().contains("<svg"));
        assert!(qr["width"].as_u64().unwrap() >= 21);

        s.update_listing(&id, "sold").unwrap();
        assert_eq!(s.market(true).unwrap()[0]["status"], "sold");
        s.update_listing(&id, "listed").unwrap();
        assert_eq!(s.market(true).unwrap()[0]["status"], "listed");
        s.update_listing(&id, "renew").unwrap();
        s.save_carried();
    }
    {
        let mut s = Session::open(dir.clone());
        let m = s.market(true).unwrap();
        assert_eq!(m[0]["title"], "Cedar strip canoe", "came back after a restart");
        assert_eq!(m[0]["photos_ready"][0], true, "with its photo");
        s.update_listing(&id, "remove").unwrap();
        assert!(s.market(true).unwrap().as_array().unwrap().is_empty());
        assert!(s.my_listings().unwrap().as_array().unwrap().is_empty());
    }
    let _ = std::fs::remove_dir_all(&dir);
}
