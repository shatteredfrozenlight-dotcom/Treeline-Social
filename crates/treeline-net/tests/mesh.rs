//! Several devices on a simulated mix of Bluetooth, Wi-Fi Direct and WLAN.

use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::NodeConfig;
use treeline_core::policy::RelayPolicy;
use treeline_core::post::PostBody;
use treeline_net::frame::{Frame, MEDIA_CHUNK};
use treeline_net::link::TransportKind::{self, Bluetooth, WifiDirect, Wlan};
use treeline_net::mem::MemAir;
use treeline_net::service::{Activity, Service};
use treeline_shield::BlockReason;

const T0: u64 = 1_790_000_000;
const DAY: u64 = 86_400;
const JPEG: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg");

struct Town {
    air: MemAir,
    devices: Vec<Service>,
}

impl Town {
    /// `n` devices that all support all three transports, and have all met.
    fn new(n: usize) -> Town {
        let air = MemAir::new();
        let cfg = NodeConfig {
            policy: RelayPolicy {
                min_pow_bits: 8,
                ..RelayPolicy::default()
            },
            ..NodeConfig::default()
        };
        let mut devices: Vec<Service> = (0..n)
            .map(|i| {
                let mut s = Service::new(Identity::generate(KeyKind::Human, T0), cfg);
                for k in [Bluetooth, WifiDirect, Wlan] {
                    s.add_transport(Box::new(air.transport(i as u64, k)));
                }
                s
            })
            .collect();
        let pubs: Vec<_> = devices
            .iter()
            .map(|d| d.node().identity().public().clone())
            .collect();
        for (i, d) in devices.iter_mut().enumerate() {
            for (j, p) in pubs.iter().enumerate() {
                if i != j {
                    d.node_mut().verify_in_person(p, T0).unwrap();
                }
            }
        }
        Town { air, devices }
    }

    fn link(&self, a: usize, b: usize, k: TransportKind) {
        self.air.connect(a as u64, b as u64, k);
    }

    fn unlink(&self, a: usize, b: usize, k: TransportKind) {
        self.air.disconnect(a as u64, b as u64, k);
    }

    /// Runs background ticks on every device; returns each device's activity.
    fn run(&mut self, now: u64) -> Vec<Vec<Activity>> {
        let mut all = vec![Vec::new(); self.devices.len()];
        for _ in 0..8 {
            for (i, d) in self.devices.iter_mut().enumerate() {
                all[i].extend(d.tick(now));
            }
        }
        all
    }
}

fn post_activity(a: &[Activity]) -> Option<(u64, u64, u8, TransportKind)> {
    a.iter().find_map(|x| match x {
        Activity::PostReceived {
            sent_at,
            received_at,
            hops,
            via,
            ..
        } => Some((*sent_at, *received_at, *hops, *via)),
        _ => None,
    })
}

#[test]
fn post_hops_from_bluetooth_to_wlan_with_timestamps() {
    // A —Bluetooth— B —WLAN— C
    let mut t = Town::new(3);
    t.link(0, 1, Bluetooth);
    t.link(1, 2, Wlan);
    t.run(T0);

    t.devices[0]
        .publish(PostBody::story("Ferry's cancelled again."), T0 + 10, DAY)
        .unwrap();
    let act = t.run(T0 + 12);

    let (sent, recv, hops, via) = post_activity(&act[1]).expect("B got it");
    assert_eq!((sent, recv, hops, via), (T0 + 10, T0 + 12, 0, Bluetooth));
    let (sent, recv, hops, via) = post_activity(&act[2]).expect("C got it");
    assert_eq!((sent, recv, hops, via), (T0 + 10, T0 + 12, 1, Wlan));

    let feed = t.devices[2].feed(false);
    assert_eq!(feed.len(), 1);
    assert_eq!((feed[0].sent_at, feed[0].received_at), (T0 + 10, T0 + 12));
}

#[test]
fn posts_travel_with_people_store_and_forward() {
    let mut t = Town::new(3);
    // A posts with nobody around.
    t.devices[0]
        .publish(PostBody::story("Power's out on the east side."), T0, DAY)
        .unwrap();
    t.run(T0);
    assert!(t.devices[1].feed(true).is_empty());

    // B walks past A (Bluetooth), then later meets C on Wi-Fi Direct.
    t.link(0, 1, Bluetooth);
    t.run(T0 + 600);
    t.unlink(0, 1, Bluetooth);
    t.run(T0 + 700);
    t.link(1, 2, WifiDirect);
    let act = t.run(T0 + 1_800);

    let (sent, recv, hops, via) = post_activity(&act[2]).expect("C got it from B");
    assert_eq!((sent, recv, hops, via), (T0, T0 + 1_800, 2, WifiDirect));
}

#[test]
fn photos_wait_for_a_fast_link_and_are_shield_checked() {
    let mut t = Town::new(2);
    let photo = t.devices[0].attach("lake.jpg", JPEG, T0).unwrap();
    t.link(0, 1, Bluetooth);
    t.run(T0);
    t.devices[0]
        .publish(
            PostBody::story("Sunrise on the lake").with_media(photo.clone()),
            T0 + 5,
            DAY,
        )
        .unwrap();

    let act = t.run(T0 + 6);
    assert!(
        post_activity(&act[1]).is_some(),
        "the text arrives over Bluetooth"
    );
    assert!(
        !t.devices[1].has_media(&photo.hash),
        "the photo does not crawl over Bluetooth"
    );
    assert_eq!(t.devices[1].pending_media(), 1);

    // Wi-Fi Direct comes up: the photo follows.
    t.link(0, 1, WifiDirect);
    let act = t.run(T0 + 30);
    assert!(
        act[1].iter().any(|a| matches!(
            a,
            Activity::MediaReceived {
                via: WifiDirect,
                ..
            }
        )),
        "{:?}",
        act[1]
    );
    assert!(t.devices[1].has_media(&photo.hash));
    let shown = t.devices[1].media_for_display(&photo).unwrap();
    assert_eq!(&shown[..3], b"\xff\xd8\xff");
    assert_eq!(t.devices[1].pending_media(), 0);
}

#[test]
fn best_link_is_used_and_falls_back_when_one_drops() {
    let mut t = Town::new(2);
    t.link(0, 1, Bluetooth);
    t.link(0, 1, Wlan);
    let act = t.run(T0);
    let ups = act[0]
        .iter()
        .filter(|a| matches!(a, Activity::NeighborUp { .. }))
        .count();
    assert_eq!(ups, 1, "one neighbour, two links");

    let n = t.devices[0].neighbors()[0];
    assert_eq!(t.devices[0].routes(&n), vec![Wlan, Bluetooth]);
    let ping = Frame::MediaWant { hash: [0; 32] };
    assert_eq!(t.devices[0].send_frame(&n, &ping), Ok(Wlan));

    // Wi-Fi switched off: same neighbour, now over Bluetooth.
    t.air.set_radio(0, Wlan, false);
    assert_eq!(t.devices[0].routes(&n), vec![Bluetooth]);
    assert_eq!(t.devices[0].send_frame(&n, &ping), Ok(Bluetooth));
    let status = t.devices[0].status();
    assert!(status.iter().any(|s| s.kind == Wlan && !s.available));

    // Out of range on everything: neighbour gone.
    t.unlink(0, 1, Bluetooth);
    t.unlink(0, 1, Wlan);
    let act = t.run(T0 + 10);
    assert!(act[0].contains(&Activity::NeighborDown));
    assert_eq!(t.devices[0].neighbor_count(), 0);
}

#[test]
fn tampered_media_from_a_neighbour_is_blocked() {
    let mut t = Town::new(3);
    let photo = t.devices[0].attach("lake.jpg", JPEG, T0).unwrap();
    t.link(0, 1, Bluetooth);
    t.run(T0);
    t.devices[0]
        .publish(
            PostBody::story("Sunrise").with_media(photo.clone()),
            T0 + 5,
            DAY,
        )
        .unwrap();
    t.run(T0 + 6);
    assert_eq!(t.devices[1].pending_media(), 1);

    // Device 2 shows up on Wi-Fi Direct and answers with fake bytes.
    t.link(1, 2, WifiDirect);
    t.run(T0 + 7);
    let b = t.devices[2]
        .neighbors()
        .into_iter()
        .find(|n| !t.devices[2].routes(n).is_empty())
        .unwrap();
    let total = photo.size;
    let mut offset = 0u32;
    while offset < total {
        let len = (MEDIA_CHUNK as u32).min(total - offset) as usize;
        let fake = Frame::MediaChunk {
            hash: photo.hash,
            offset,
            total,
            data: vec![0x41; len],
        };
        t.devices[2].send_frame(&b, &fake).unwrap();
        offset += len as u32;
    }
    let act = t.run(T0 + 8);
    assert!(
        act[1].iter().any(|a| matches!(
            a,
            Activity::MediaBlocked {
                reason: BlockReason::TamperedInTransit,
                ..
            }
        )),
        "{:?}",
        act[1]
    );
    assert!(!t.devices[1].has_media(&photo.hash));
}

#[test]
fn media_from_unvouched_authors_is_not_fetched_automatically() {
    let air = MemAir::new();
    let cfg = NodeConfig {
        policy: RelayPolicy {
            min_pow_bits: 8,
            ..RelayPolicy::default()
        },
        ..NodeConfig::default()
    };
    let mut stranger = Service::new(Identity::generate(KeyKind::Human, T0), cfg);
    let mut me = Service::new(Identity::generate(KeyKind::Human, T0), cfg);
    stranger.add_transport(Box::new(air.transport(0, Wlan)));
    me.add_transport(Box::new(air.transport(1, Wlan)));
    air.connect(0, 1, Wlan);
    let photo = stranger.attach("x.jpg", JPEG, T0).unwrap();
    for _ in 0..4 {
        stranger.tick(T0);
        me.tick(T0);
    }
    stranger
        .publish(PostBody::story("hi").with_media(photo), T0 + 1, DAY)
        .unwrap();
    for _ in 0..4 {
        stranger.tick(T0 + 2);
        me.tick(T0 + 2);
    }
    assert_eq!(me.feed(true).len(), 1);
    assert_eq!(me.pending_media(), 0);
}

#[test]
fn garbage_and_pre_hello_frames_are_ignored() {
    let mut t = Town::new(2);
    t.air.inject(1, 0, Bluetooth, b"\x01\xff\xff\xff".to_vec());
    let post = Frame::Packet(vec![1, 2, 3]).encode().unwrap();
    t.air.inject(1, 0, Wlan, post); // before any Hello
    let act = t.run(T0);
    assert!(act[0].is_empty());
}

/// A profile card (badges, bio) goes out over Bluetooth, and is handed on to
/// someone who comes into range later, by a device that only carried it.
#[test]
fn profile_cards_spread_and_are_carried() {
    let mut town = Town::new(3);
    town.link(0, 1, Bluetooth);
    town.run(T0);
    let badges = vec!["pine".to_string(), "kayak".to_string()];
    town.devices[0].set_profile("Avery", &badges, "Out on the water.", "Tofino", None, T0 + 1).unwrap();
    town.run(T0 + 1);
    let a = town.devices[0].node().id();
    assert_eq!(town.devices[1].profile(&a).map(|c| c.bio.as_str()), Some("Out on the water."));
    assert!(town.devices[2].profile(&a).is_none());

    // Avery walks off; device 1 meets device 2 and hands the card on.
    town.unlink(0, 1, Bluetooth);
    town.link(1, 2, Bluetooth);
    town.run(T0 + 2);
    let c = town.devices[2].profile(&a).expect("carried over");
    assert_eq!(c.known_badges(), vec!["pine", "kayak"]);
    assert_eq!(c.place, "Tofino");
}

/// A picture badge is checked by Shield, small enough to cross Bluetooth on
/// its own, re-checked on arrival, and carried on to someone else.
#[test]
fn picture_badges_cross_bluetooth() {
    let mut town = Town::new(3);
    town.link(0, 1, Bluetooth);
    town.run(T0);
    let photo = town.devices[0].attach_badge_photo("me.jpg", JPEG, T0).unwrap();
    assert!(photo.size <= treeline_core::profile::PHOTO_MAX_BYTES);
    town.devices[0].set_profile("Avery", &[], "", "", Some(photo.clone()), T0 + 1).unwrap();
    for t in 0..6 {
        town.run(T0 + 2 + t * 25);
    }
    assert!(town.devices[1].has_media(&photo.hash), "fetched over Bluetooth alone");

    town.unlink(0, 1, Bluetooth);
    town.link(1, 2, Bluetooth);
    for t in 0..6 {
        town.run(T0 + 200 + t * 25);
    }
    let a = town.devices[0].node().id();
    assert_eq!(town.devices[2].profile(&a).and_then(|c| c.photo.clone()), Some(photo.clone()));
    assert!(town.devices[2].has_media(&photo.hash), "carried on by device 1");

    // Something that isn't a picture is refused before it goes anywhere.
    assert!(town.devices[0].attach_badge_photo("me.jpg", b"MZ\x90\x00 not a photo at all......", T0).is_err());
}
