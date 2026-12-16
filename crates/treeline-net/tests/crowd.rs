//! A crowd: dozens of devices over Bluetooth, coming and going. Measures
//! how much the radios carry when devices meet, the old way (everything,
//! every time) and the build 40 way (compare first, send what's missing),
//! and checks that a device sending forged posts gets ignored.

use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::{Node, NodeConfig};
use treeline_core::policy::RelayPolicy;
use treeline_core::post::PostBody;
use treeline_core::store::TimelineFilter;
use treeline_core::wire::Payload;
use treeline_net::frame::Frame;
use treeline_net::link::TransportKind::{Bluetooth, Wlan};
use treeline_net::mem::MemAir;
use treeline_net::service::Service;

const T0: u64 = 1_790_000_000;
const DAY: u64 = 86_400;

fn cfg() -> NodeConfig {
    NodeConfig {
        policy: RelayPolicy {
            min_pow_bits: 8,
            ..RelayPolicy::default()
        },
        ..NodeConfig::default()
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn posts_seen(d: &Service) -> usize {
    d.node().timeline(&TimelineFilter::default(), true).len()
}

fn tick_all(ds: &mut [Service], now: u64) {
    for _ in 0..4 {
        for d in ds.iter_mut() {
            d.tick(now);
        }
    }
}

fn bytes(air: &MemAir) -> usize {
    air.recorded().iter().map(|f| f.len()).sum()
}

struct Result {
    first_meeting: usize,
    churn: usize,
    churn_frames: usize,
    seen: Vec<usize>,
}

/// `n` devices, each posting a few times, linked over Bluetooth in a mesh
/// where each has a handful of neighbours. Then people wander: links drop
/// and come back `moves` times. `old` makes every device behave like one
/// from before build 40.
fn crowd(n: usize, moves: usize, old: bool) -> Result {
    let air = MemAir::new();
    let mut ds: Vec<Service> = (0..n)
        .map(|i| {
            let mut s = Service::new(Identity::generate(KeyKind::Human, T0), cfg());
            s.add_transport(Box::new(air.transport(i as u64, Bluetooth)));
            s.set_old_catch_up(old);
            s
        })
        .collect();
    // Everyone has met everyone (vouched), so all posts travel fully.
    let pubs: Vec<_> = ds.iter().map(|d| d.node().identity().public().clone()).collect();
    for (i, d) in ds.iter_mut().enumerate() {
        for (j, p) in pubs.iter().enumerate() {
            if i != j {
                d.node_mut().verify_in_person(p, T0).unwrap();
            }
        }
    }
    for (i, d) in ds.iter_mut().enumerate() {
        for k in 0..3 {
            d.publish(PostBody::story(format!("Device {i}, note {k}: the north gate is open.")), T0 + k, DAY)
                .unwrap();
        }
    }
    let mut links = Vec::new();
    for i in 0..n {
        for step in [1, 2, 5] {
            let j = (i + step) % n;
            air.connect(i as u64, j as u64, Bluetooth);
            links.push((i, j));
        }
    }
    air.record();
    let mut now = T0 + 10;
    for _ in 0..12 {
        tick_all(&mut ds, now);
        now += 1;
    }
    let first_meeting = bytes(&air);
    let frames_before = air.recorded().len();

    let mut rng = Rng(0x7ee1_11e5);
    for _ in 0..moves {
        let (a, b) = links[rng.below(links.len())];
        air.disconnect(a as u64, b as u64, Bluetooth);
        tick_all(&mut ds, now);
        now += 1;
        air.connect(a as u64, b as u64, Bluetooth);
        tick_all(&mut ds, now);
        now += 1;
    }
    // Let any old-device fallback run out.
    for _ in 0..8 {
        tick_all(&mut ds, now);
        now += 1;
    }
    let total = bytes(&air);
    Result {
        first_meeting,
        churn: total - first_meeting,
        churn_frames: air.recorded().len() - frames_before,
        seen: ds.iter().map(posts_seen).collect(),
    }
}

#[test]
fn a_crowd_coming_and_going_carries_far_less_and_still_gets_everything() {
    // 10 devices by default; CROWD_N=30 CROWD_MOVES=120 (in a release
    // build) gives the numbers in the README.
    let n: usize = std::env::var("CROWD_N").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
    let moves: usize = std::env::var("CROWD_MOVES").ok().and_then(|v| v.parse().ok()).unwrap_or(30);
    let old = crowd(n, moves, true);
    let new = crowd(n, moves, false);
    let kb = |b: usize| b / 1024;
    println!(
        "{n} devices, {moves} links dropping and coming back\n\
         first meeting: old {} KB, new {} KB\n\
         coming and going: old {} KB in {} frames, new {} KB in {} frames",
        kb(old.first_meeting),
        kb(new.first_meeting),
        kb(old.churn),
        old.churn_frames,
        kb(new.churn),
        new.churn_frames
    );
    // Everyone sees every post, either way.
    assert!(old.seen.iter().all(|s| *s == n * 3), "old: {:?}", old.seen);
    assert!(new.seen.iter().all(|s| *s == n * 3), "new: {:?}", new.seen);
    // Meeting again costs a small fraction of what it did.
    assert!(new.churn * 10 < old.churn, "new {} vs old {}", new.churn, old.churn);
    // And the first meeting costs no more than before (a summary is a
    // few KB, which a tiny crowd can notice).
    assert!(new.first_meeting <= old.first_meeting + old.first_meeting / 10, "new {} vs old {}", new.first_meeting, old.first_meeting);
}

/// Chat keys sent when `n` devices who all know each other meet in a ring.
fn key_frames(n: u64, old: bool) -> usize {
    let air = MemAir::new();
    let mut ds: Vec<Service> = (0..n)
        .map(|i| {
            let mut s = Service::new(Identity::generate(KeyKind::Human, T0), cfg());
            s.add_transport(Box::new(air.transport(i, Bluetooth)));
            s.set_old_key_relay(old);
            s
        })
        .collect();
    let pubs: Vec<_> = ds.iter().map(|d| d.node().identity().public().clone()).collect();
    for (i, d) in ds.iter_mut().enumerate() {
        for (j, p) in pubs.iter().enumerate() {
            if i != j {
                d.node_mut().verify_in_person(p, T0).unwrap();
            }
        }
    }
    air.record();
    for i in 0..n {
        air.connect(i, (i + 1) % n, Bluetooth);
        air.connect(i, (i + 2) % n, Bluetooth);
    }
    for k in 0..20 {
        tick_all(&mut ds, T0 + k);
    }
    air.recorded().iter().filter(|f| matches!(Frame::decode(f), Ok(Frame::ChatKeys { .. }))).count()
}

#[test]
fn chat_keys_are_passed_on_once_not_over_and_over() {
    let (old, new) = (key_frames(6, true), key_frames(6, false));
    println!("6 devices meeting: chat-key frames old {old}, new {new}");
    // Each device passes each key on at most once: n keys x n devices x 4 links.
    assert!(new <= 6 * 6 * 4 * 2, "{new}");
    assert!(new * 10 < old, "new {new} vs old {old}");
}

#[test]
fn old_and_new_devices_still_catch_each_other_up() {
    let air = MemAir::new();
    let mut ds: Vec<Service> = (0..6)
        .map(|i| {
            let mut s = Service::new(Identity::generate(KeyKind::Human, T0), cfg());
            s.add_transport(Box::new(air.transport(i, Bluetooth)));
            s.set_old_catch_up(i % 2 == 0);
            s
        })
        .collect();
    for (i, d) in ds.iter_mut().enumerate() {
        d.publish(PostBody::story(format!("Hello from {i}")), T0, DAY).unwrap();
    }
    // Each device meets one at a time, after posting, so only catch-up
    // (not live relaying) can deliver the posts.
    let mut now = T0 + 1;
    for i in 0..5u64 {
        air.connect(i, i + 1, Bluetooth);
        for _ in 0..10 {
            tick_all(&mut ds, now);
            now += 1;
        }
    }
    let seen: Vec<usize> = ds.iter().map(posts_seen).collect();
    assert!(seen.iter().all(|s| *s == 6), "{seen:?}");
}

#[test]
fn a_device_sending_forged_posts_is_ignored_for_a_while() {
    let air = MemAir::new();
    let mut ds: Vec<Service> = (0..3)
        .map(|i| {
            let mut s = Service::new(Identity::generate(KeyKind::Human, T0), cfg());
            s.add_transport(Box::new(air.transport(i, Wlan)));
            s
        })
        .collect();
    air.connect(0, 1, Wlan); // 1 turns hostile
    air.connect(0, 2, Wlan);
    let mut now = T0;
    tick_all(&mut ds, now);

    // Forged posts: real proof-of-work, but someone else's signature.
    let mut forger = Node::new(Identity::generate(KeyKind::Human, T0), cfg());
    let (_, a) = forger.publish(PostBody::story("Free tickets, send a deposit"), T0, DAY).unwrap();
    let (_, b) = forger.publish(PostBody::story("anything"), T0 + 1, DAY).unwrap();
    let (Payload::Post(mut fake), Payload::Post(other)) = (a.payload.clone(), b.payload) else {
        unreachable!()
    };
    fake.sig = other.sig;
    let mut forged = a;
    forged.payload = Payload::Post(fake);
    let frame = Frame::Packet(forged.encode().unwrap()).encode().unwrap();
    for _ in 0..treeline_net::guard::MAX_STRIKES {
        air.inject(1, 0, Wlan, frame.clone());
    }
    now += 1;
    tick_all(&mut ds, now);

    // Device 1's real posts are now dropped unread; device 2's still arrive.
    ds[1].publish(PostBody::story("From the hostile one"), now, DAY).unwrap();
    ds[2].publish(PostBody::story("From a neighbour"), now, DAY).unwrap();
    now += 1;
    tick_all(&mut ds, now);
    let texts: Vec<String> = ds[0]
        .node()
        .timeline(&TimelineFilter::default(), true)
        .iter()
        .map(|t| format!("{:?}", t.stored.post.body))
        .collect();
    assert!(texts.iter().any(|t| t.contains("From a neighbour")), "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("From the hostile one")), "{texts:?}");

    // A quarter of an hour later, meeting again works as normal.
    now += treeline_net::guard::QUIET_SECS + 1;
    air.disconnect(0, 1, Wlan);
    tick_all(&mut ds, now);
    air.connect(0, 1, Wlan);
    tick_all(&mut ds, now);
    tick_all(&mut ds, now + 1);
    let texts: Vec<String> = ds[0]
        .node()
        .timeline(&TimelineFilter::default(), true)
        .iter()
        .map(|t| format!("{:?}", t.stored.post.body))
        .collect();
    assert!(texts.iter().any(|t| t.contains("From the hostile one")), "{texts:?}");
}
