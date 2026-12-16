//! Two phones, driven exactly as the Kotlin app drives them, over real WLAN
//! sockets: posting, pairing, a private message, a voice note, and a Space
//! with live audio passing between them one voice at a time.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use treeline_ffi::Treeline;

fn tmp(name: &str) -> String {
    let d = std::env::temp_dir().join(format!("treeline-ffi-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d.display().to_string()
}

/// The tests share one network: one at a time, so each pair of phones
/// only sees each other.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn j(s: String) -> Value {
    serde_json::from_str(&s).unwrap()
}

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

fn tone(hz: f32, ms: usize) -> Vec<u8> {
    let n = 48 * ms;
    (0..n).flat_map(|i| (((i as f32 * hz * std::f32::consts::TAU / 48_000.0).sin() * 10_000.0) as i16).to_le_bytes()).collect()
}

fn pitch(pcm: &[u8]) -> f32 {
    let s: Vec<i16> = pcm.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
    let z = s.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
    z as f32 / 2.0 / (s.len() as f32 / 48_000.0)
}

/// Like the phone's AudioRecord loop: 20 ms of microphone at a time.
fn speak_for(p: &Arc<Treeline>, hz: f32, ms: usize) {
    let all = tone(hz, ms);
    for chunk in all.chunks(960 * 2) {
        p.push_mic(chunk.to_vec());
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn two_phones_post_pair_message_and_talk() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let a = Treeline::open(tmp("a"));
    let b = Treeline::open(tmp("b"));
    a.set_name("Rowan".into()).unwrap();
    b.set_name("Juniper".into()).unwrap();
    wait_for("the phones to find each other", 15, || j(a.status().unwrap())["neighbors"].as_u64() == Some(1));

    // A public post, no pairing needed.
    a.publish("story".into(), "Ice is out on the lake!".into(), None, vec![], None).unwrap();
    wait_for("the post", 10, || j(b.feed(true, None).unwrap()).as_array().unwrap().len() == 1);
    let post = &j(b.feed(true, None).unwrap())[0];
    assert_eq!(post["text"], "Ice is out on the lake!");
    assert!(post["author_name"].as_str().unwrap().starts_with("Rowan ~"));

    // Pairing with codes, then an encrypted message with a delivery tick.
    let (ma, mb) = (j(a.me().unwrap()), j(b.me().unwrap()));
    let words = j(b.preview_pair(ma["pair_code"].as_str().unwrap().into()).unwrap())["words"].clone();
    assert_eq!(words, ma["words"], "the check-words match what A's screen shows");
    b.confirm_pair(ma["pair_code"].as_str().unwrap().into(), "Rowan".into()).unwrap();
    a.confirm_pair(mb["pair_code"].as_str().unwrap().into(), "Juniper".into()).unwrap();
    let (ida, idb) = (ma["id"].as_str().unwrap().to_string(), mb["id"].as_str().unwrap().to_string());
    a.send_dm(idb.clone(), "See you at the market?".into(), vec![]).unwrap();
    wait_for("the message", 10, || j(b.dm_thread(ida.clone()).unwrap()).as_array().unwrap().len() == 1);
    assert_eq!(j(b.dm_thread(ida.clone()).unwrap())[0]["text"], "See you at the market?");
    wait_for("the delivery tick", 10, || !j(a.dm_thread(idb.clone()).unwrap())[0]["delivered_at"].is_null());

    // A voice note in the DM: recorded, checked, sealed inside the
    // conversation, and played on the other phone at the right pitch.
    a.note_start().unwrap();
    for chunk in tone(330.0, 1_200).chunks(1_234) {
        a.push_mic(chunk.to_vec());
    }
    let dm_note = j(a.note_stop_private().unwrap());
    let dm_hash = dm_note["hash"].as_str().unwrap().to_string();
    a.send_dm(idb.clone(), "".into(), vec![dm_hash.clone()]).unwrap();
    wait_for("the voice note in the DM", 15, || {
        let t = j(b.dm_thread(ida.clone()).unwrap());
        t.as_array().unwrap().len() == 2 && t[1]["media"][0]["here"] == true
    });
    let pcm = b.clip_pcm(dm_hash.clone()).unwrap();
    let p = pitch(&pcm[9_600..pcm.len() - 9_600]);
    assert!((320.0..340.0).contains(&p), "DM voice note pitch {p}");
    assert!(j(b.feed(true, None).unwrap()).as_array().unwrap().iter().all(|f| f["text"] != ""), "nothing private on the timeline");

    // A voice note recorded from the "microphone" and posted.
    a.note_start().unwrap();
    assert!(a.mic_wanted());
    for chunk in tone(440.0, 1_500).chunks(1_234) {
        a.push_mic(chunk.to_vec()); // odd-sized, like a real AudioRecord
    }
    let note = j(a.note_stop().unwrap());
    assert!(!a.mic_wanted());
    assert_eq!(note["silent"], false);
    a.publish("voice".into(), "Listen".into(), None, vec![note["hash"].as_str().unwrap().into()], None).unwrap();
    let hash = note["hash"].as_str().unwrap().to_string();
    wait_for("the voice clip to arrive", 15, || b.clip_pcm(hash.clone()).is_ok());
    let pcm = b.clip_pcm(hash).unwrap();
    assert!((1.4..1.6).contains(&(pcm.len() as f32 / 2.0 / 48_000.0)));
    let p = pitch(&pcm[9_600..pcm.len() - 9_600]);
    assert!((430.0..450.0).contains(&p), "pitch {p}");

    // A Space: A hosts, B joins and is brought on stage.
    let space = j(a.start_space("Garden talk".into(), false).unwrap()).as_str().unwrap().to_string();
    wait_for("B to see the Space", 10, || j(b.spaces().unwrap()).as_array().unwrap().iter().any(|s| s["id"] == space.as_str()));
    b.join_space(space.clone()).unwrap();
    wait_for("B to be in", 10, || j(b.space_view().unwrap())["connecting"] == false);
    b.space_action("hand".into(), None, None, None).unwrap();
    wait_for("the hand", 10, || j(a.space_view().unwrap())["requests"].as_array().unwrap().len() == 1);
    a.space_action("approve".into(), Some(idb.clone()), None, None).unwrap();
    wait_for("B on stage", 10, || j(b.space_view().unwrap())["is_speaker"] == true);

    // A opens the mic and talks; B hears it.
    a.space_action("mic_open".into(), None, None, None).unwrap();
    wait_for("A live", 5, || a.mic_wanted());
    let _ = b.take_speaker(1_000_000);
    speak_for(&a, 523.0, 1_500);
    std::thread::sleep(Duration::from_millis(300));
    let heard = b.take_speaker(1_000_000);
    assert!(heard.len() > 48_000, "B heard {} samples", heard.len() / 2);
    let p = pitch(&heard);
    assert!((500.0..545.0).contains(&p), "B heard pitch {p}");

    // B asks to speak while A has the floor: B waits, and nothing of B's goes out.
    b.space_action("mic_open".into(), None, None, None).unwrap();
    wait_for("B in line", 5, || j(b.space_view().unwrap())["mic"]["place_in_line"] == 0);
    assert!(!b.mic_wanted(), "B's microphone stays off while waiting");

    // A closes the mic: B's turn starts by itself, and A hears B.
    a.space_action("mic_close".into(), None, None, None).unwrap();
    wait_for("B live", 5, || b.mic_wanted());
    let _ = a.take_speaker(1_000_000);
    speak_for(&b, 330.0, 1_500);
    std::thread::sleep(Duration::from_millis(300));
    let heard = a.take_speaker(1_000_000);
    assert!(heard.len() > 48_000, "A heard {} samples", heard.len() / 2);
    let p = pitch(&heard);
    assert!((310.0..350.0).contains(&p), "A heard pitch {p}");

    a.space_action("end".into(), None, None, None).unwrap();
    let ev = j(b.take_events());
    assert!(ev.as_array().unwrap().iter().any(|e| e["type"] == "post"));
    a.close();
    b.close();
}

#[test]
fn a_phone_shares_a_video() {
    use std::os::fd::IntoRawFd;
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let a = Treeline::open(tmp("va"));
    let b = Treeline::open(tmp("vb"));
    wait_for("the phones to find each other", 15, || j(a.status().unwrap())["neighbors"].as_u64() == Some(1));

    // The app picks a video and hands over a file descriptor.
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../treeline-video/tests/fixtures/small480.mp4");
    let fd = std::fs::File::open(path).unwrap().into_raw_fd();
    a.prepare_video_fd(fd).unwrap();
    assert_eq!(j(a.video_status())["state"], "running");
    let mut done = Value::Null;
    wait_for("the video to be prepared", 60, || {
        let s = j(a.video_status());
        if s["state"] != "running" {
            done = s;
            true
        } else {
            false
        }
    });
    assert_eq!(done["state"], "ready", "{done}");
    assert_eq!(done["media"]["kind"], "video");
    assert_eq!(j(a.video_status())["state"], "idle", "the result is handed out once");

    let hash = done["media"]["hash"].as_str().unwrap().to_string();
    a.publish("story".into(), "Spring melt".into(), None, vec![hash.clone()], None).unwrap();
    wait_for("the post", 10, || j(b.feed(true, None).unwrap()).as_array().unwrap().len() == 1);
    assert_eq!(j(b.feed(true, None).unwrap())[0]["media"][0]["kind"], "video");
    let out = std::env::temp_dir().join(format!("treeline-ffi-video-{}.mp4", std::process::id()));
    wait_for("the video to arrive", 20, || b.save_media(hash.clone(), out.display().to_string()).is_ok());
    let bytes = std::fs::read(&out).unwrap();
    let movie = treeline_shield::mp4::read(&mut std::io::Cursor::new(&bytes)).unwrap();
    assert_eq!(movie.tracks.iter().find(|t| t.is_video()).unwrap().width, 854);
    a.close();
    b.close();
}

/// Only one side scanned the other's code (the phone scanned the computer),
/// then the phone sends a DM. It must show up on the computer as a
/// conversation, marked "not paired back", with the words to check; after
/// pairing back it's a normal contact. (Build 25 fix: before, the message
/// arrived and raised the badge but had nowhere to show.)
#[test]
fn a_message_from_someone_you_havent_paired_back_still_shows() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let phone = Treeline::open(tmp("phone"));
    let computer = Treeline::open(tmp("computer"));
    phone.set_name("Jeff's phone".into()).unwrap();
    wait_for("the devices to find each other", 15, || j(phone.status().unwrap())["neighbors"].as_u64() == Some(1));

    let (mp, mc) = (j(phone.me().unwrap()), j(computer.me().unwrap()));
    phone.confirm_pair(mc["pair_code"].as_str().unwrap().into(), "Computer".into()).unwrap();
    let (idp, idc) = (mp["id"].as_str().unwrap().to_string(), mc["id"].as_str().unwrap().to_string());
    assert!(j(computer.conversations().unwrap()).as_array().unwrap().is_empty());

    phone.send_dm(idc, "Testing from my phone".into(), vec![]).unwrap();
    wait_for("the message on the computer", 10, || j(computer.dm_thread(idp.clone()).unwrap()).as_array().unwrap().len() == 1);

    let list = j(computer.conversations().unwrap());
    let c = &list.as_array().unwrap()[0];
    assert_eq!(c["id"], idp.as_str());
    assert_eq!(c["paired"], false);
    assert_eq!(c["last"], "Testing from my phone");
    assert_eq!(c["words"], mp["words"], "the words to compare are the phone's own");

    // Picking who sits for you around the fire: it's yours, it survives
    // editing your profile, and it reaches the other device in your card.
    assert_eq!(j(phone.me().unwrap())["figure_chosen"], false);
    phone.set_figure(7).unwrap();
    phone.set_profile("Jeff".into(), vec!["pine".into(), "kayak".into(), "sun".into()], "Out on the water".into(), "".into(), None).unwrap();
    let me = j(phone.me().unwrap());
    assert_eq!(me["figure"], 7);
    assert_eq!(me["badges"], serde_json::json!(["pine", "kayak", "sun"]), "the figure isn't shown as a badge");
    assert!(phone.set_figure(13).is_err());

    computer.confirm_sender(idp.clone(), "Jeff".into()).unwrap();
    let c = &j(computer.conversations().unwrap())[0];
    assert_eq!(c["paired"], true);
    assert!(c["words"].is_null());
    assert_eq!(c["name"], "Jeff");
    phone.close();
    computer.close();
}

/// The marketplace end to end, as the apps drive it: a listing, an offer
/// that has to say "all sales are final", the seller's yes, SOLD for
/// everyone, a second buyer turned down, and ratings both ways that show up
/// as reputation.
#[test]
fn two_phones_agree_a_sale_and_rate_each_other() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    const JPEG: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg");
    let seller = Treeline::open(tmp("seller"));
    let buyer = Treeline::open(tmp("buyer"));
    seller.set_name("Rowan".into()).unwrap();
    buyer.set_name("Juniper".into()).unwrap();
    wait_for("the phones to find each other", 15, || j(seller.status().unwrap())["neighbors"].as_u64() == Some(1));

    let photo = j(seller.attach("canoe.jpg".into(), JPEG.to_vec()).unwrap());
    let lid = j(seller.publish_listing("Cedar strip canoe".into(), "16 ft".into(), "$900".into(), vec![photo["hash"].as_str().unwrap().into()], None, None).unwrap());
    let lid = lid.as_str().unwrap().to_string();
    wait_for("the listing", 10, || j(buyer.market(true).unwrap()).as_array().unwrap().len() == 1);
    wait_for("the seller's keys", 10, || j(buyer.market(true).unwrap())[0]["can_message"] == true);

    // No offer without agreeing that all sales are final.
    assert!(buyer.offer_to_buy(lid.clone(), "$850 cash, Saturday".into(), false).is_err());
    let oid = j(buyer.offer_to_buy(lid.clone(), "$850 cash, Saturday".into(), true).unwrap());
    let oid = oid.as_str().unwrap().to_string();
    assert!(buyer.offer_to_buy(lid.clone(), "$800".into(), true).is_err(), "one offer at a time");

    wait_for("the offer at the seller", 10, || j(seller.deals().unwrap()).as_array().unwrap().len() == 1);
    let d = &j(seller.deals().unwrap())[0];
    assert_eq!(d["terms"], "$850 cash, Saturday");
    assert_eq!(d["status"], "pending");
    assert_eq!(d["buying"], false);
    assert!(d["other_name"].as_str().unwrap().starts_with("Juniper"));
    assert!(seller.answer_offer(oid.clone(), true, false, "".into()).is_err(), "the seller agrees to final sale too");
    seller.answer_offer(oid.clone(), true, true, "".into()).unwrap();

    wait_for("the yes at the buyer", 10, || j(buyer.deals().unwrap())[0]["status"] == "agreed");
    wait_for("SOLD for the buyer", 10, || j(buyer.market(true).unwrap())[0]["status"] == "sold");
    assert_eq!(j(buyer.market(true).unwrap())[0]["my_offer"]["status"], "agreed");
    // The deal shows in their conversation too.
    let ids = j(seller.me().unwrap())["id"].as_str().unwrap().to_string();
    let thread = j(buyer.dm_thread(ids.clone()).unwrap());
    assert!(thread.as_array().unwrap().iter().any(|m| m["text"].as_str().unwrap().contains("Accepted your offer")));

    // A receipt on both sides: the same deal, signed by both, with the
    // price as listed, the terms and both names.
    let rb = j(buyer.receipt(oid.clone()).unwrap());
    let rs = j(seller.receipt(oid.clone()).unwrap());
    assert_eq!(rb["number"], rs["number"]);
    assert_eq!(j(buyer.deals().unwrap())[0]["receipt"], rb["number"]);
    for r in [&rb, &rs] {
        assert_eq!(r["verified"], true);
        assert_eq!(r["title"], "Cedar strip canoe");
        assert_eq!(r["price"], "$900");
        assert_eq!(r["terms"], "$850 cash, Saturday");
        assert_eq!(r["seller_name"], "Rowan");
        assert_eq!(r["buyer_name"], "Juniper");
    }
    let page = std::env::temp_dir().join(format!("receipt-{}.html", std::process::id()));
    buyer.save_receipt(oid.clone(), page.to_string_lossy().into()).unwrap();
    let html = std::fs::read_to_string(&page).unwrap();
    assert!(html.contains("Cedar strip canoe") && html.contains("Signed by both") && html.contains("not a party to the sale"));
    let _ = std::fs::remove_file(&page);

    // Getting paid: the seller keeps a wallet on their phone and sends it in
    // the conversation; the buyer sees it as a wallet (to draw the QR).
    assert!(seller.send_wallet(j(buyer.me().unwrap())["id"].as_str().unwrap().into()).is_err(), "no wallet saved yet");
    assert!(seller.set_my_wallet("Bitcoin".into(), "https://pay.example.com/x".into()).is_err(), "no web links");
    seller.set_my_wallet("Bitcoin".into(), "bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh".into()).unwrap();
    let idb = j(buyer.me().unwrap())["id"].as_str().unwrap().to_string();
    seller.send_wallet(idb).unwrap();
    wait_for("the wallet at the buyer", 10, || {
        j(buyer.dm_thread(ids.clone()).unwrap()).as_array().unwrap().iter().any(|m| m["wallet"]["address"] == "bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh")
    });

    // Ratings, both ways: public, so they make up reputations.
    buyer.rate_deal(oid.clone(), true, "Exactly as described".into()).unwrap();
    seller.rate_deal(oid.clone(), true, "Paid on the spot".into()).unwrap();
    wait_for("the buyer's rating at the seller", 10, || !j(seller.deals().unwrap())[0]["their_rating"].is_null());
    let mine = j(seller.market(true).unwrap());
    assert_eq!(mine[0]["seller_rep"]["good"], 1);
    assert_eq!(mine[0]["seller_rep"]["notes"][0]["note"], "Exactly as described");
    wait_for("the seller's rating of the buyer", 10, || j(buyer.deals().unwrap())[0]["their_rating"]["good"] == true);
    let idb = j(buyer.me().unwrap())["id"].as_str().unwrap().to_string();
    assert_eq!(j(seller.profile_view(idb).unwrap())["rep"]["good"], 1);

    // A rating can't be given before a deal is agreed.
    let photo2 = j(seller.attach("paddle.jpg".into(), JPEG.to_vec()).unwrap());
    let l2 = j(seller.publish_listing("Paddle".into(), "".into(), "$40".into(), vec![photo2["hash"].as_str().unwrap().into()], None, None).unwrap());
    let l2 = l2.as_str().unwrap().to_string();
    wait_for("the second listing", 10, || j(buyer.market(true).unwrap()).as_array().unwrap().len() == 2);
    let o2 = j(buyer.offer_to_buy(l2, "$35".into(), true).unwrap()).as_str().unwrap().to_string();
    assert!(buyer.rate_deal(o2.clone(), false, "".into()).is_err());
    assert!(buyer.receipt(o2.clone()).is_err(), "no receipt before a deal is agreed");
    wait_for("the second offer", 10, || j(seller.deals().unwrap()).as_array().unwrap().len() == 2);
    seller.answer_offer(o2.clone(), false, false, "Keeping it after all".into()).unwrap();
    wait_for("the no", 10, || j(buyer.deals().unwrap()).as_array().unwrap().iter().any(|d| d["id"] == json!(o2) && d["status"] == "declined"));
    let declined = j(buyer.deals().unwrap()).as_array().unwrap().iter().find(|d| d["id"] == json!(o2)).cloned().unwrap();
    assert_eq!(declined["why"], "Keeping it after all");
    assert_eq!(j(buyer.market(true).unwrap()).as_array().unwrap().iter().find(|l| l["title"] == "Paddle").unwrap()["status"], "listed");

    seller.close();
    buyer.close();
}

/// The app store end to end: Shield reads the app's permissions, the
/// listing is refused until every one has a reason, the app travels
/// locked, and once the seller accepts it unlocks on the buyer's phone,
/// passes Shield there and is byte for byte the app that was listed.
#[test]
fn two_phones_sell_an_app_that_unlocks_only_when_sold() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    const JPEG: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg");
    const APK: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/trail-maps.apk");
    let seller = Treeline::open(tmp("appseller"));
    let buyer = Treeline::open(tmp("appbuyer"));
    seller.set_name("Rowan".into()).unwrap();
    buyer.set_name("Juniper".into()).unwrap();
    wait_for("the phones to find each other", 15, || j(seller.status().unwrap())["neighbors"].as_u64() == Some(1));

    // Shield won't take a program that isn't an app.
    assert!(seller.inspect_apk(b"MZ\x90\x00 a windows program".to_vec()).is_err());
    let info = j(seller.inspect_apk(APK.to_vec()).unwrap());
    assert_eq!(info["package"], "ca.trails.maps");
    let perms: Vec<String> = info["permissions"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(perms, vec!["android.permission.ACCESS_FINE_LOCATION", "android.permission.INTERNET"]);
    assert!(!info["permissions"][0]["risk"].is_null(), "location is flagged for buyers");

    let shot = j(seller.attach("screen.jpg".into(), JPEG.to_vec()).unwrap())["hash"].as_str().unwrap().to_string();
    let how = "Save the APK, open it, allow installing from Files, then open Trail Maps.".to_string();
    // Refused without a reason for every permission.
    let missing = seller.publish_app_listing("Trail Maps".into(), "".into(), "$3".into(), vec![shot.clone()], None, None, vec!["Shows you on the map".into(), "".into()], how.clone());
    assert!(missing.unwrap_err().to_string().contains("INTERNET"));
    let lid = j(seller
        .publish_app_listing("Trail Maps".into(), "Offline maps of BC trails.".into(), "$3".into(), vec![shot], None, None, vec!["Shows you on the map".into(), "Downloads map tiles".into()], how.clone())
        .unwrap());
    let lid = lid.as_str().unwrap().to_string();

    wait_for("the app listing", 10, || j(buyer.market(true).unwrap()).as_array().unwrap().len() == 1);
    let l = &j(buyer.market(true).unwrap())[0];
    assert_eq!(l["app"]["package"], "ca.trails.maps");
    assert_eq!(l["app"]["permissions"][0]["why"], "Shows you on the map");
    assert_eq!(l["app"]["instructions"], how.as_str());
    wait_for("the seller's keys", 10, || j(buyer.market(true).unwrap())[0]["can_message"] == true);

    let oid = j(buyer.offer_to_buy(lid, "$3 by Bitcoin".into(), true).unwrap()).as_str().unwrap().to_string();
    assert!(buyer.save_app(oid.clone(), tmp("early.apk")).is_err(), "nothing to save before it's sold");
    wait_for("the offer", 10, || j(seller.deals().unwrap()).as_array().unwrap().len() == 1);
    seller.answer_offer(oid.clone(), true, true, "".into()).unwrap();

    wait_for("the app to arrive, unlock and pass Shield", 30, || j(buyer.deals().unwrap())[0]["app"]["state"] == "ready");
    let out = tmp("trail-maps.apk");
    buyer.save_app(oid, out.clone()).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), APK, "byte for byte the app that was listed");
    seller.close();
    buyer.close();
}

/// Three phones: Rowan pairs with Juniper and with Alder, then starts a
/// group with both. Everyone sees the group and everyone's messages,
/// including Juniper and Alder, who never paired with each other.
#[test]
fn three_phones_chat_in_a_group() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let a = Treeline::open(tmp("ga"));
    let b = Treeline::open(tmp("gb"));
    let c = Treeline::open(tmp("gc"));
    let (ma, mb, mc) = (j(a.me().unwrap()), j(b.me().unwrap()), j(c.me().unwrap()));
    let (ida, idb, idc) = (
        ma["id"].as_str().unwrap().to_string(),
        mb["id"].as_str().unwrap().to_string(),
        mc["id"].as_str().unwrap().to_string(),
    );
    let code = |m: &Value| m["pair_code"].as_str().unwrap().to_string();
    // Rowan (a) pairs with Juniper (b) and Alder (c), both ways.
    a.confirm_pair(code(&mb), "Juniper".into()).unwrap();
    b.confirm_pair(code(&ma), "Rowan".into()).unwrap();
    a.confirm_pair(code(&mc), "Alder".into()).unwrap();
    c.confirm_pair(code(&ma), "Rowan".into()).unwrap();
    wait_for("everyone to meet", 20, || {
        [&a, &b, &c].iter().all(|p| j(p.status().unwrap())["neighbors"].as_u64().unwrap_or(0) >= 2)
    });

    let gid = j(a.create_group("Trail crew".into(), vec![idb.clone(), idc.clone()]).unwrap()).as_str().unwrap().to_string();
    wait_for("Juniper to see the group", 20, || j(b.groups().unwrap()).as_array().unwrap().iter().any(|g| g["id"] == gid.as_str()));
    wait_for("Alder to see the group", 20, || j(c.groups().unwrap()).as_array().unwrap().iter().any(|g| g["id"] == gid.as_str()));

    a.send_group(gid.clone(), "Meet at the trailhead at 9".into(), vec![]).unwrap();
    for (who, p) in [("Juniper", &b), ("Alder", &c)] {
        wait_for(&format!("{who} to get Rowan's message"), 20, || {
            j(p.group_thread(gid.clone()).unwrap()).as_array().unwrap().iter().any(|m| m["text"] == "Meet at the trailhead at 9")
        });
    }
    b.send_group(gid.clone(), "I'll bring the map".into(), vec![]).unwrap();
    for (who, p) in [("Rowan", &a), ("Alder", &c)] {
        wait_for(&format!("{who} to get Juniper's reply"), 20, || {
            j(p.group_thread(gid.clone()).unwrap()).as_array().unwrap().iter().any(|m| m["text"] == "I'll bring the map")
        });
    }
    let _ = (ida, idc);
    a.close();
    b.close();
    c.close();
}

/// Build 46: a group with an admin. Rowan makes Juniper an admin, she
/// renames the group and turns on "only admins can send"; Alder, a plain
/// member, can't send then; he leaves, and everyone sees each change.
#[test]
fn group_admin_controls_on_three_phones() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let a = Treeline::open(tmp("ra"));
    let b = Treeline::open(tmp("rb"));
    let c = Treeline::open(tmp("rc"));
    let (ma, mb, mc) = (j(a.me().unwrap()), j(b.me().unwrap()), j(c.me().unwrap()));
    let (idb, idc) = (mb["id"].as_str().unwrap().to_string(), mc["id"].as_str().unwrap().to_string());
    let code = |m: &Value| m["pair_code"].as_str().unwrap().to_string();
    a.confirm_pair(code(&mb), "Juniper".into()).unwrap();
    b.confirm_pair(code(&ma), "Rowan".into()).unwrap();
    a.confirm_pair(code(&mc), "Alder".into()).unwrap();
    c.confirm_pair(code(&ma), "Rowan".into()).unwrap();
    wait_for("everyone to meet", 20, || {
        [&a, &b, &c].iter().all(|p| j(p.status().unwrap())["neighbors"].as_u64().unwrap_or(0) >= 2)
    });
    let gid = j(a.create_group("Trail crew".into(), vec![idb.clone(), idc.clone()]).unwrap()).as_str().unwrap().to_string();
    wait_for("both to join", 20, || {
        [&b, &c].iter().all(|p| j(p.groups().unwrap()).as_array().unwrap().iter().any(|g| g["id"] == gid.as_str()))
    });
    let info = j(a.group_info(gid.clone()).unwrap());
    assert_eq!(info["role"], "owner");
    assert_eq!(info["members"].as_array().unwrap().len(), 3);

    a.group_manage(gid.clone(), "admin".into(), vec![idb.clone(), "on".into()]).unwrap();
    wait_for("Juniper to be an admin", 20, || j(b.group_info(gid.clone()).unwrap())["role"] == "admin");
    // A plain member can't rename.
    assert!(c.group_manage(gid.clone(), "edit".into(), vec!["Mine".into(), "".into()]).is_err());
    b.group_manage(gid.clone(), "edit".into(), vec!["Saturday hikes".into(), "Meet at 9".into()]).unwrap();
    b.group_manage(gid.clone(), "only_admins".into(), vec!["on".into()]).unwrap();
    wait_for("Alder to see the new name and setting", 20, || {
        let i = j(c.group_info(gid.clone()).unwrap());
        i["name"] == "Saturday hikes" && i["about"] == "Meet at 9" && i["can_post"] == false
    });
    assert!(c.send_group(gid.clone(), "can I post?".into(), vec![]).is_err());
    // The changes show as lines in the conversation.
    let lines: Vec<String> = j(c.group_thread(gid.clone()).unwrap())
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["system"] == true)
        .map(|m| m["text"].as_str().unwrap().to_string())
        .collect();
    assert!(lines.iter().any(|l| l.contains("made") && l.contains("an admin")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("renamed the group to")), "{lines:?}");

    c.group_manage(gid.clone(), "leave".into(), vec![]).unwrap();
    wait_for("Rowan to see Alder leave", 20, || j(a.group_info(gid.clone()).unwrap())["members"].as_array().unwrap().len() == 2);
    assert_eq!(j(c.group_info(gid.clone()).unwrap())["in_group"], false);
    c.group_manage(gid.clone(), "delete".into(), vec![]).unwrap();
    assert!(!j(c.groups().unwrap()).as_array().unwrap().iter().any(|g| g["id"] == gid.as_str()));
    a.close();
    b.close();
    c.close();
}

/// Rowan scanned Juniper's code, but Juniper never scanned Rowan's (the
/// usual case when only one of you scans). Rowan's group still reaches
/// Juniper, marked as from someone not paired back, like a DM does.
#[test]
fn a_group_from_someone_you_havent_paired_back_still_shows() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let a = Treeline::open(tmp("ha"));
    let b = Treeline::open(tmp("hb"));
    let (ma, mb) = (j(a.me().unwrap()), j(b.me().unwrap()));
    let idb = mb["id"].as_str().unwrap().to_string();
    a.confirm_pair(mb["pair_code"].as_str().unwrap().into(), "Juniper".into()).unwrap();
    let _ = ma;
    wait_for("the phones to meet", 20, || j(a.status().unwrap())["neighbors"].as_u64().unwrap_or(0) >= 1);
    let gid = j(a.create_group("Trail crew".into(), vec![idb.clone()]).unwrap()).as_str().unwrap().to_string();
    a.send_group(gid.clone(), "Meet at the trailhead at 9".into(), vec![]).unwrap();
    // It waits as an invite, from Rowan, for Juniper to say yes.
    wait_for("Juniper to get the invite", 20, || j(b.group_invites().unwrap()).as_array().unwrap().iter().any(|g| g["id"] == gid.as_str()));
    let inv = j(b.group_invites().unwrap())[0].clone();
    assert_eq!(inv["name"], "Trail crew");
    assert!(j(b.groups().unwrap()).as_array().unwrap().is_empty(), "not joined until Juniper says so");
    b.accept_group_invite(gid.clone()).unwrap();
    assert!(j(b.group_invites().unwrap()).as_array().unwrap().is_empty());
    // The message that came while it waited opens, and the chat works both ways.
    wait_for("Juniper to get the message", 20, || {
        j(b.group_thread(gid.clone()).unwrap()).as_array().unwrap().iter().any(|m| m["text"] == "Meet at the trailhead at 9")
    });
    b.send_group(gid.clone(), "On my way".into(), vec![]).unwrap();
    wait_for("Rowan to get Juniper's reply", 20, || {
        j(a.group_thread(gid.clone()).unwrap()).as_array().unwrap().iter().any(|m| m["text"] == "On my way")
    });
    a.close();
    b.close();
}
