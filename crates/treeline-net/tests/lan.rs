//! The WLAN transport over real sockets on this machine.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::NodeConfig;
use treeline_core::policy::RelayPolicy;
use treeline_core::post::PostBody;
use treeline_net::lan::{LanConfig, LanTransport};
use treeline_net::link::TransportKind;
use treeline_net::service::{Activity, Service};

const JPEG: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg");

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn service() -> Service {
    let cfg = NodeConfig {
        policy: RelayPolicy {
            min_pow_bits: 8,
            ..RelayPolicy::default()
        },
        ..NodeConfig::default()
    };
    Service::new(Identity::generate(KeyKind::Human, now()), cfg)
}

fn meet(a: &mut Service, b: &mut Service) {
    let (pa, pb) = (
        a.node().identity().public().clone(),
        b.node().identity().public().clone(),
    );
    a.node_mut().verify_in_person(&pb, now()).unwrap();
    b.node_mut().verify_in_person(&pa, now()).unwrap();
}

/// Ticks both services until `done` or the timeout.
fn run_until(
    a: &mut Service,
    b: &mut Service,
    secs: u64,
    mut done: impl FnMut(&[Activity], &[Activity]) -> bool,
) -> (Vec<Activity>, Vec<Activity>) {
    let (mut aa, mut ba) = (Vec::new(), Vec::new());
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        aa.extend(a.tick(now()));
        ba.extend(b.tick(now()));
        if done(&aa, &ba) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    (aa, ba)
}

#[test]
fn relay_style_connection_carries_posts_and_photos() {
    // "relay" listens; "phone" is told its address, like joining a relay.
    let relay_t = LanTransport::start(LanConfig {
        discovery: false,
        ..LanConfig::default()
    })
    .unwrap();
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, relay_t.local_port()));
    let phone_t = LanTransport::start(LanConfig {
        discovery: false,
        static_peers: vec![addr],
        ..LanConfig::default()
    })
    .unwrap();

    let mut relay = service();
    let mut phone = service();
    meet(&mut relay, &mut phone);
    relay.add_transport(Box::new(relay_t));
    phone.add_transport(Box::new(phone_t));

    let (a, b) = run_until(&mut relay, &mut phone, 10, |a, b| {
        a.iter().any(|x| matches!(x, Activity::NeighborUp { .. }))
            && b.iter().any(|x| matches!(x, Activity::NeighborUp { .. }))
    });
    assert!(
        a.iter().any(
            |x| matches!(x, Activity::NeighborUp { routes } if routes == &vec![TransportKind::Wlan])
        ),
        "{a:?} {b:?}"
    );

    let photo = phone.attach("lake.jpg", JPEG, now()).unwrap();
    let sent = now();
    phone
        .publish(
            PostBody::story("Testing over real sockets").with_media(photo.clone()),
            sent,
            3_600,
        )
        .unwrap();

    let (a, _) = run_until(&mut relay, &mut phone, 10, |a, _| {
        a.iter()
            .any(|x| matches!(x, Activity::MediaReceived { .. }))
    });
    let got = a.iter().find_map(|x| match x {
        Activity::PostReceived {
            sent_at,
            received_at,
            via,
            ..
        } => Some((*sent_at, *received_at, *via)),
        _ => None,
    });
    let (s, r, via) = got.expect("relay received the post");
    assert_eq!((s, via), (sent, TransportKind::Wlan));
    assert!(r >= s && r - s <= 10);
    assert!(
        a.iter()
            .any(|x| matches!(x, Activity::MediaReceived { .. })),
        "photo arrived: {a:?}"
    );
    assert!(relay.media_for_display(&photo).is_some());
}

#[test]
fn neighbours_find_each_other_automatically() {
    // Multicast discovery on a private port so parallel runs don't collide.
    let port = 47_000 + (std::process::id() % 1_000) as u16;
    let cfg = LanConfig {
        discovery_port: port,
        beacon_interval: Duration::from_millis(200),
        ..LanConfig::default()
    };
    let (ta, tb) = match (LanTransport::start(cfg.clone()), LanTransport::start(cfg)) {
        (Ok(a), Ok(b)) => (a, b),
        _ => {
            eprintln!("multicast unavailable here; skipping");
            return;
        }
    };
    let mut a = service();
    let mut b = service();
    meet(&mut a, &mut b);
    a.add_transport(Box::new(ta));
    b.add_transport(Box::new(tb));
    let (aa, ba) = run_until(&mut a, &mut b, 10, |a, b| {
        a.iter().any(|x| matches!(x, Activity::NeighborUp { .. }))
            && b.iter().any(|x| matches!(x, Activity::NeighborUp { .. }))
    });
    assert!(
        aa.iter().any(|x| matches!(x, Activity::NeighborUp { .. }))
            && ba.iter().any(|x| matches!(x, Activity::NeighborUp { .. })),
        "discovery failed: {aa:?} {ba:?}"
    );
    assert_eq!(a.neighbor_count(), 1, "exactly one link per pair");
}
