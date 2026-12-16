//! Bluetooth and Wi-Fi Direct, end to end, with the platform radio code
//! replaced by stand-ins:
//!
//! - Bluetooth: chunks are moved between the two devices' Bluetooth
//!   bridges at a small MTU, exactly as the GATT code on a phone would.
//! - Wi-Fi Direct: a stand-in radio thread answers the service's
//!   commands ("start a group", "join this group") the way Android's
//!   `WifiP2pManager` code does. The links inside the group are real TCP.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::NodeConfig;
use treeline_core::policy::RelayPolicy;
use treeline_core::post::PostBody;
use treeline_net::bluetooth::{BluetoothHandle, BluetoothTransport};
use treeline_net::lan::{LanConfig, LanTransport};
use treeline_net::link::TransportKind;
use treeline_net::service::{Activity, Service};
use treeline_net::wifi_direct::{self, WfdCommand, WifiDirectHandle};

const T0: u64 = 1_790_000_000;
const DAY: u64 = 86_400;
const JPEG: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg");

/// Runs both tests one after the other: they use the same Wi-Fi Direct port.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

struct Phone {
    svc: Service,
    bt: BluetoothHandle,
    wfd: WifiDirectHandle,
    log: Arc<Mutex<Vec<WfdCommand>>>,
}

fn phone(host: bool, join: bool, stop: &Arc<AtomicBool>) -> Phone {
    let cfg = NodeConfig {
        policy: RelayPolicy {
            min_pow_bits: 8,
            ..RelayPolicy::default()
        },
        ..NodeConfig::default()
    };
    let mut svc = Service::new(Identity::generate(KeyKind::Human, T0), cfg);
    let (bt_t, bt) = BluetoothTransport::new();
    svc.add_transport(Box::new(bt_t));
    let (wfd_t, coord, wfd) = wifi_direct::start().unwrap();
    svc.add_transport(Box::new(wfd_t));
    svc.enable_wifi_direct(coord);
    wfd.set_caps(host, join);
    bt.set_available(true);

    // The stand-in radio: what the Android / Windows code does.
    let log = Arc::new(Mutex::new(Vec::new()));
    {
        let (wfd, log, stop) = (wfd.clone(), log.clone(), stop.clone());
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                for c in wfd.take_commands(Duration::from_millis(50)) {
                    log.lock().unwrap().push(c.clone());
                    match c {
                        WfdCommand::StartHosting => {
                            wfd.hosting_ready("DIRECT-tl-Kj3x", "maple-leaf-2026", "127.0.0.1")
                        }
                        WfdCommand::Join { ssid, passphrase } => {
                            wfd.joined(ssid == "DIRECT-tl-Kj3x" && passphrase == "maple-leaf-2026")
                        }
                        WfdCommand::StopHosting | WfdCommand::Leave => {}
                    }
                }
            }
        });
    }
    Phone { svc, bt, wfd, log }
}

/// Moves Bluetooth chunks between two phones (one link, MTU 23 or 185).
fn bt_air(a: &Phone, b: &Phone) {
    for (_, c) in a.bt.take_chunks(1_000, Duration::ZERO) {
        b.bt.received(2, &c);
    }
    for (_, c) in b.bt.take_chunks(1_000, Duration::ZERO) {
        a.bt.received(1, &c);
    }
}

fn run(a: &mut Phone, b: &mut Phone, now: u64, rounds: usize) -> (Vec<Activity>, Vec<Activity>) {
    let (mut ea, mut eb) = (Vec::new(), Vec::new());
    for _ in 0..rounds {
        ea.extend(a.svc.tick(now));
        eb.extend(b.svc.tick(now));
        bt_air(a, b);
        thread::sleep(Duration::from_millis(10));
    }
    (ea, eb)
}

fn vouch(a: &mut Phone, b: &mut Phone) {
    let pa = a.svc.node().identity().public().clone();
    let pb = b.svc.node().identity().public().clone();
    a.svc.node_mut().verify_in_person(&pb, T0).unwrap();
    b.svc.node_mut().verify_in_person(&pa, T0).unwrap();
}

#[test]
fn bluetooth_carries_posts_then_wifi_direct_carries_the_photo() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let stop = Arc::new(AtomicBool::new(false));
    let mut a = phone(true, true, &stop);
    let mut b = phone(true, true, &stop);
    vouch(&mut a, &mut b);

    // They meet over Bluetooth at the oldest-phone MTU.
    let tok_a = a.bt.token();
    let tok_b = b.bt.token();
    assert_ne!(a.bt.should_connect(&tok_b), b.bt.should_connect(&tok_a));
    assert!(a.bt.connected(1, 23));
    assert!(b.bt.connected(2, 23));

    // A text post arrives over Bluetooth.
    let photo = a.svc.attach("lake.jpg", JPEG, T0).unwrap();
    a.svc
        .publish(
            PostBody::story("Sunrise on the lake").with_media(photo.clone()),
            T0 + 1,
            DAY,
        )
        .unwrap();
    let (_, eb) = run(&mut a, &mut b, T0 + 1, 30);
    let via = eb.iter().find_map(|x| match x {
        Activity::PostReceived { via, .. } => Some(*via),
        _ => None,
    });
    assert_eq!(
        via,
        Some(TransportKind::Bluetooth),
        "the post itself travels over Bluetooth"
    );

    // Meanwhile they agreed on a Wi-Fi Direct group, and the photo came over it.
    let media_via = |ev: &[Activity]| {
        ev.iter().find_map(|x| match x {
            Activity::MediaReceived { via, .. } => Some(*via),
            _ => None,
        })
    };
    let mut got = media_via(&eb);
    for i in 0..300 {
        if got.is_some() {
            break;
        }
        let (_, eb) = run(&mut a, &mut b, T0 + 2 + i / 50, 1);
        got = media_via(&eb);
    }
    assert_eq!(got, Some(TransportKind::WifiDirect));
    assert!(b.svc.has_media(&photo.hash));

    // Exactly one of them hosted, and the other joined.
    let la = a.log.lock().unwrap().clone();
    let lb = b.log.lock().unwrap().clone();
    let hosts = [&la, &lb]
        .iter()
        .filter(|l| l.contains(&WfdCommand::StartHosting))
        .count();
    let joins = [&la, &lb]
        .iter()
        .filter(|l| l.iter().any(|c| matches!(c, WfdCommand::Join { .. })))
        .count();
    assert_eq!((hosts, joins), (1, 1));

    // Both now prefer Wi-Fi Direct, with Bluetooth kept as the fallback.
    let n = b.svc.neighbors()[0];
    assert_eq!(
        b.svc.routes(&n),
        vec![TransportKind::WifiDirect, TransportKind::Bluetooth]
    );
    let host = if la.contains(&WfdCommand::StartHosting) {
        &a
    } else {
        &b
    };
    assert_eq!(host.wfd.status(), "hosting a group");

    // Bluetooth goes off: still connected over Wi-Fi Direct.
    a.bt.set_available(false);
    b.bt.set_available(false);
    let _ = run(&mut a, &mut b, T0 + 20, 5);
    assert_eq!(b.svc.routes(&n), vec![TransportKind::WifiDirect]);
    stop.store(true, Ordering::Relaxed);
}

#[test]
fn nobody_hosts_when_neither_can() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let stop = Arc::new(AtomicBool::new(false));
    // Two devices that can only join (e.g. desktops already on Wi-Fi with no
    // hosting support): they stay on Bluetooth and never ask the radio for anything.
    let mut a = phone(false, true, &stop);
    let mut b = phone(false, true, &stop);
    vouch(&mut a, &mut b);
    a.bt.connected(1, 185);
    b.bt.connected(2, 185);
    let photo = a.svc.attach("lake.jpg", JPEG, T0).unwrap();
    a.svc
        .publish(
            PostBody::story("Sunrise").with_media(photo.clone()),
            T0 + 1,
            DAY,
        )
        .unwrap();
    for i in 0..40 {
        run(&mut a, &mut b, T0 + 1 + i * 10, 3);
    }
    assert!(a.log.lock().unwrap().is_empty() && b.log.lock().unwrap().is_empty());
    assert!(
        !b.svc.has_media(&photo.hash),
        "photos never crawl over Bluetooth"
    );
    assert_eq!(b.svc.feed(true).len(), 1, "but the post itself arrived");
    stop.store(true, Ordering::Relaxed);
}

#[test]
fn bluetooth_tells_each_other_where_they_are_on_the_wlan() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // Both on the same Wi-Fi, but the router drops discovery messages: no
    // multicast, no broadcasts. Only Bluetooth links them at first.
    let stop = Arc::new(AtomicBool::new(false));
    let mut a = phone(false, false, &stop);
    let mut b = phone(false, false, &stop);
    for p in [&mut a, &mut b] {
        let cfg = LanConfig {
            listen_port: 0,
            discovery: false,
            loopback_for_tests: true,
            ..LanConfig::default()
        };
        let t = LanTransport::start(cfg).unwrap();
        p.svc.set_lan(t.handle());
        p.svc.add_transport(Box::new(t));
    }
    vouch(&mut a, &mut b);
    a.bt.connected(1, 185);
    b.bt.connected(2, 185);
    let mut routes = vec![];
    for i in 0..200 {
        run(&mut a, &mut b, T0 + 1 + i / 50, 1);
        if let Some(n) = b.svc.neighbors().first().copied() {
            routes = b.svc.routes(&n);
            if routes.first() == Some(&TransportKind::Wlan) {
                break;
            }
        }
    }
    assert_eq!(routes, vec![TransportKind::Wlan, TransportKind::Bluetooth]);
    assert!(b.svc.has_fast_neighbor());
    stop.store(true, Ordering::Relaxed);
}

const VOICE: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/voice.opus");

fn opus_packets() -> Vec<Vec<u8>> {
    let (mut pos, mut packets, mut cur) = (0, Vec::new(), Vec::new());
    while pos + 27 <= VOICE.len() {
        let nseg = VOICE[pos + 26] as usize;
        let mut off = pos + 27 + nseg;
        for &l in &VOICE[pos + 27..pos + 27 + nseg] {
            cur.extend_from_slice(&VOICE[off..off + l as usize]);
            off += l as usize;
            if l < 255 {
                packets.push(std::mem::take(&mut cur));
            }
        }
        pos = off;
    }
    packets.split_off(2)
}

/// Moves at most `budget` chunks each way: a Bluetooth link of a given speed.
fn bt_air_limited(a: &Phone, b: &Phone, budget: usize) {
    for (_, c) in a.bt.take_chunks(budget, Duration::ZERO) {
        b.bt.received(2, &c);
    }
    for (_, c) in b.bt.take_chunks(budget, Duration::ZERO) {
        a.bt.received(1, &c);
    }
}

#[test]
fn a_space_works_over_bluetooth_alone_without_falling_behind() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let stop = Arc::new(AtomicBool::new(false));
    // No Wi-Fi of any kind: only Bluetooth between the two.
    let mut a = phone(false, false, &stop);
    let mut b = phone(false, false, &stop);
    vouch(&mut a, &mut b);
    a.bt.connected(1, 185);
    b.bt.connected(2, 185);
    let mut now = T0 * 1_000;
    let tick = |a: &mut Phone, b: &mut Phone, now: u64, budget: usize| {
        let mut ev = (a.svc.tick_ms(now), b.svc.tick_ms(now));
        bt_air_limited(a, b, budget);
        ev.0.extend(a.svc.tick_ms(now));
        ev.1.extend(b.svc.tick_ms(now));
        ev
    };
    for _ in 0..20 {
        tick(&mut a, &mut b, now, 1_000);
        now += 50;
    }
    let space = a.svc.start_space("Porch talk", false, now).unwrap();
    for _ in 0..20 {
        tick(&mut a, &mut b, now, 1_000);
        now += 50;
    }
    let near = b.svc.spaces_nearby(now / 1_000);
    assert!(
        near[0].in_reach && near[0].bluetooth_only,
        "right next to it: in reach, over Bluetooth"
    );
    b.svc.join_space(&space, now).unwrap();
    let mut joined = false;
    for _ in 0..40 {
        let (_, eb) = tick(&mut a, &mut b, now, 1_000);
        joined |= eb.iter().any(|x| matches!(x, Activity::SpaceJoined { .. }));
        now += 50;
    }
    assert!(
        joined && b.svc.space_over_bluetooth(),
        "joined over Bluetooth"
    );

    a.svc.request_floor(now / 1_000).unwrap();
    for _ in 0..10 {
        tick(&mut a, &mut b, now, 1_000);
        now += 50;
    }
    // The host talks for 3 s over a slow Bluetooth link: one 185-byte chunk
    // each way every 20 ms (~9 KB/s), less than the voice needs.
    let source = opus_packets();
    let mut heard = 0;
    let mut worst_backlog = 0;
    for f in &source {
        a.svc.speak(vec![f.clone()], now).unwrap();
        tick(&mut a, &mut b, now, 1);
        heard += b
            .svc
            .space_playout(now)
            .into_iter()
            .filter(|(_, p)| matches!(p, treeline_spaces::jitter::Playout::Frame(_)))
            .count();
        worst_backlog = worst_backlog.max(a.bt.queued(1));
        now += 20;
    }
    for _ in 0..50 {
        tick(&mut a, &mut b, now, 1);
        heard += b
            .svc
            .space_playout(now)
            .into_iter()
            .filter(|(_, p)| matches!(p, treeline_spaces::jitter::Playout::Frame(_)))
            .count();
        now += 20;
    }
    eprintln!(
        "RESULT heard {heard} of {} frames, worst queue {worst_backlog} bytes",
        source.len()
    );
    assert!(
        heard > source.len() / 3,
        "most of the voice came through ({heard} of {})",
        source.len()
    );
    assert!(
        worst_backlog <= treeline_net::link::LIVE_BACKLOG + 1_024,
        "the Bluetooth queue never ran far behind ({worst_backlog} bytes)"
    );
    stop.store(true, Ordering::Relaxed);
}
