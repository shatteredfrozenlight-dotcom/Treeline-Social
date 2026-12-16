//! The marketplace over the mesh: a listing and its photo reach a buyer two
//! phones away, the buyer can message a seller they've never met, and
//! "sold" reaches them too.

use treeline_chat::client::ChatEvent;
use treeline_core::identity::{Identity, KeyKind};
use treeline_core::market::{ListingBody, ListingStatus, Wallet};
use treeline_core::node::NodeConfig;
use treeline_core::policy::RelayPolicy;
use treeline_net::link::TransportKind::{Bluetooth, WifiDirect};
use treeline_net::mem::MemAir;
use treeline_net::service::{Activity, Service};

const T0: u64 = 1_790_000_000;
const JPEG: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg");

fn town(n: usize) -> (MemAir, Vec<Service>) {
    let air = MemAir::new();
    let cfg = NodeConfig { policy: RelayPolicy { min_pow_bits: 6, ..RelayPolicy::default() }, ..NodeConfig::default() };
    let ds = (0..n)
        .map(|i| {
            let mut s = Service::new(Identity::generate(KeyKind::Human, T0), cfg);
            s.set_envelope_work(6);
            for k in [Bluetooth, WifiDirect] {
                s.add_transport(Box::new(air.transport(i as u64, k)));
            }
            s
        })
        .collect();
    (air, ds)
}

fn run(ds: &mut [Service], now: u64) -> Vec<Vec<Activity>> {
    let mut all = vec![Vec::new(); ds.len()];
    for _ in 0..12 {
        for (i, d) in ds.iter_mut().enumerate() {
            all[i].extend(d.tick(now));
        }
    }
    all
}

#[test]
fn a_listing_reaches_a_buyer_who_can_message_the_seller_and_hears_it_sold() {
    // Seller —Bluetooth + Wi-Fi Direct— neighbour —Wi-Fi Direct— buyer.
    // Nobody has met. (Photos only move over Wi-Fi.)
    let (air, mut ds) = town(3);
    air.connect(0, 1, Bluetooth);
    air.connect(0, 1, WifiDirect);
    air.connect(1, 2, WifiDirect);
    run(&mut ds, T0);

    let photo = ds[0].attach("canoe.jpg", JPEG, T0).unwrap();
    let body = ListingBody {
        title: "Cedar strip canoe".into(),
        text: "16 ft, two paddles.".into(),
        price: "$900".into(),
        photos: vec![photo.clone()],
        wallet: Some(Wallet { coin: "Bitcoin".into(), address: "bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh".into() }),
        display_name: Some("Jeff".into()),
        seller_keys: None,
    };
    let id = ds[0].publish_listing(body, T0 + 1).unwrap();
    let a = run(&mut ds, T0 + 2);
    assert!(a[2].iter().any(|x| matches!(x, Activity::ListingReceived { id: got } if *got == id)));

    let held = ds[2].node().listings(true, T0 + 3);
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].0.listing.body.title, "Cedar strip canoe");
    for t in 0..6 {
        run(&mut ds, T0 + 3 + t * 25);
    }
    assert!(ds[2].has_media(&photo.hash), "the photo came too");

    // The buyer never met the seller, but the listing carried their keys.
    let seller = ds[0].node().id();
    assert!(ds[2].can_message(&seller));
    ds[2].send_dm(&seller, "Is the canoe still available?", vec![], T0 + 200).unwrap();
    let a = run(&mut ds, T0 + 201);
    assert!(
        a[0].iter().any(|x| matches!(x, Activity::Chat(ChatEvent::Message { text, .. }) if text == "Is the canoe still available?")),
        "the seller got the message"
    );

    ds[0].update_listing(&id, ListingStatus::Sold, false, T0 + 210).unwrap();
    run(&mut ds, T0 + 211);
    assert_eq!(ds[2].node().listings(true, T0 + 212)[0].0.status(), ListingStatus::Sold);
}

#[test]
fn listings_survive_a_restart() {
    let (_air, mut ds) = town(1);
    let photo = ds[0].attach("axe.jpg", JPEG, T0).unwrap();
    let body = ListingBody {
        title: "Splitting axe".into(),
        text: String::new(),
        price: "Free".into(),
        photos: vec![photo],
        wallet: None,
        display_name: None,
        seller_keys: None,
    };
    ds[0].publish_listing(body, T0).unwrap();
    let saved = ds[0].market_to_save();
    let cfg = NodeConfig { policy: RelayPolicy { min_pow_bits: 6, ..RelayPolicy::default() }, ..NodeConfig::default() };
    let mut fresh = Service::new(Identity::generate(KeyKind::Human, T0), cfg);
    assert_eq!(fresh.restore_market(&saved, T0 + 10), 1);
    assert_eq!(fresh.node().listings(true, T0 + 11)[0].0.listing.body.price, "Free");
}
