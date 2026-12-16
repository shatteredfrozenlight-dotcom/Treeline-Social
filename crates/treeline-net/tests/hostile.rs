//! A stranger in range replays and corrupts everything they overheard: posts,
//! comments, reactions, profiles, chat keys, sealed DMs and group messages,
//! Space announcements, state, comments and audio. The victim's app must
//! never crash, never show the stranger's garbage as someone else's words,
//! and never open a sealed message that wasn't for it.

use treeline_chat::client::ChatEvent;
use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::NodeConfig;
use treeline_core::policy::RelayPolicy;
use treeline_core::post::PostBody;
use treeline_net::link::TransportKind::{self, Bluetooth, WifiDirect, Wlan};
use treeline_net::mem::MemAir;
use treeline_net::service::{Activity, Service};

const T0: u64 = 1_790_000_000;
const DAY: u64 = 86_400;
const JPEG: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg");

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn cfg() -> NodeConfig {
    NodeConfig {
        policy: RelayPolicy { min_pow_bits: 6, ..RelayPolicy::default() },
        ..NodeConfig::default()
    }
}

fn device(air: &MemAir, i: u64) -> Service {
    let mut s = Service::new(Identity::generate(KeyKind::Human, T0), cfg());
    s.set_envelope_work(6);
    for k in [Bluetooth, WifiDirect, Wlan] {
        s.add_transport(Box::new(air.transport(i, k)));
    }
    s
}

fn run(ds: &mut [Service], now_ms: u64) -> Vec<Vec<Activity>> {
    let mut all = vec![Vec::new(); ds.len()];
    for _ in 0..8 {
        for (i, d) in ds.iter_mut().enumerate() {
            all[i].extend(d.tick_ms(now_ms));
        }
    }
    all
}

/// Records a realistic hour between Ana (0), Ben (1) and Cal (2).
fn overheard() -> Vec<Vec<u8>> {
    let air = MemAir::new();
    let mut ds: Vec<Service> = (0..3).map(|i| device(&air, i)).collect();
    let pubs: Vec<_> = ds.iter().map(|d| d.node().identity().public().clone()).collect();
    for (i, d) in ds.iter_mut().enumerate() {
        for (j, p) in pubs.iter().enumerate() {
            if i != j {
                d.node_mut().verify_in_person(p, T0).unwrap();
            }
        }
    }
    let keys: Vec<_> = ds.iter().map(|d| d.chat().keys().clone()).collect();
    for (i, d) in ds.iter_mut().enumerate() {
        for (j, k) in keys.iter().enumerate() {
            if i != j {
                d.add_contact(k).unwrap();
            }
        }
    }
    air.record();
    air.connect(0, 1, Wlan);
    air.connect(1, 2, Bluetooth);
    air.connect(0, 2, WifiDirect);
    let mut ms = T0 * 1000;
    run(&mut ds, ms);

    let photo = ds[0].attach("dock.jpg", JPEG, T0).unwrap();
    let post = ds[0]
        .publish(PostBody::story("Dock's flooded, use the north lot.").with_media(photo), T0 + 1, DAY)
        .unwrap();
    ms += 1000;
    run(&mut ds, ms);
    ds[1].react_post(&post, 1, T0 + 2).unwrap();
    ds[2].comment_post(&post, PostBody::story("Thanks, heading there now"), T0 + 2, DAY).unwrap();
    ds[1].set_profile("Ben", &[], "Ferry crew", "Harbour", None, T0 + 2).unwrap();
    let c = ds[2].node().id();
    let dm = ds[0].send_dm(&c, "Can you grab the spare key?", vec![], T0 + 3).unwrap();
    let members = [ds[1].node().id(), ds[2].node().id()];
    let g = ds[0].create_group("Dock crew", &members, false, T0 + 3).unwrap();
    ms += 1000;
    run(&mut ds, ms);
    ds[0].send_group(&g, "Meeting at 6", vec![], T0 + 4).unwrap();
    let a = ds[0].node().id();
    ds[2].react_dm(&a, &dm, 1, T0 + 4).unwrap();
    let space = ds[0].start_space("Harbour update", false, T0 + 4).unwrap();
    ms += 1000;
    run(&mut ds, ms);
    ds[1].join_space(&space, ms).unwrap();
    ms += 200;
    run(&mut ds, ms);
    let _ = ds[1].comment("Is the ferry running?", T0 + 6);
    ms += 200;
    run(&mut ds, ms);
    let frames = air.recorded();
    assert!(frames.len() > 30, "overheard a real conversation ({} frames)", frames.len());
    frames
}

fn mutate(rng: &mut Rng, f: &[u8]) -> Vec<u8> {
    let mut v = f.to_vec();
    for _ in 0..1 + rng.below(4) {
        if v.is_empty() {
            v.push(rng.next() as u8);
            continue;
        }
        let i = rng.below(v.len());
        match rng.below(5) {
            0 => v[i] = rng.next() as u8,
            1 => v[i] ^= 1 << rng.below(8),
            2 => v.truncate(i),
            3 => v[i] = [0, 0xff, 0x7f, 0x80][rng.below(4)],
            _ => v.insert(i, rng.next() as u8),
        }
    }
    v
}

#[test]
fn a_stranger_replaying_and_corrupting_overheard_traffic_cannot_crash_or_impersonate() {
    let frames = overheard();
    let air = MemAir::new();
    // Victim (0) and the stranger's radio (9). They never verified each other.
    let mut victim = vec![device(&air, 0)];
    for k in [Bluetooth, WifiDirect, Wlan] {
        air.connect(0, 9, k);
    }
    let mut ms = (T0 + 10) * 1000;
    run(&mut victim, ms);
    let mut rng = Rng(0xbad_c0ffee);
    let kinds: [TransportKind; 3] = [Bluetooth, WifiDirect, Wlan];

    // Straight replay first, then thousands of corrupted copies.
    let mut texts = Vec::new();
    for round in 0..40 {
        for f in &frames {
            let bytes = if round == 0 { f.clone() } else { mutate(&mut rng, f) };
            air.inject(9, 0, kinds[rng.below(3)], bytes);
        }
        ms += 250;
        for a in run(&mut victim, ms).remove(0) {
            if let Activity::Chat(ChatEvent::Message { text, .. } | ChatEvent::GroupMessage { text, .. }) = a {
                texts.push(text);
            }
        }
    }
    // The sealed DM and group message were for Cal/Ben, never the victim.
    assert!(texts.is_empty(), "the victim opened someone else's message: {texts:?}");
    // Nothing the stranger did made a fake post appear under anyone's name
    // except posts that carry a valid signature (the replayed originals).
    for item in victim[0].all_items(true) {
        assert!(
            item.text == "Dock's flooded, use the north lot." || item.text == "Thanks, heading there now",
            "a corrupted post got through: {:?}",
            item.text
        );
    }
    assert!(
        victim[0].all_items(true).iter().any(|i| i.text.starts_with("Dock's flooded")),
        "the genuine signed post was replayed and accepted, so the frames really were parsed"
    );
    // And it's still working: a real neighbour can still reach it.
    let mut friend = device(&air, 1);
    air.connect(0, 1, Wlan);
    ms += 1000;
    for _ in 0..8 {
        victim[0].tick_ms(ms);
        friend.tick_ms(ms);
    }
    assert!(victim[0].neighbor_count() >= 1);
}

#[test]
fn media_wants_stay_inside_their_memory_budget() {
    use treeline_core::post::{MediaKind, MediaRef};
    let air = MemAir::new();
    let mut d = device(&air, 0);
    let r = |i: u8, size: u32| MediaRef { hash: [i; 32], kind: MediaKind::Image, size, name: None, duration_ms: None };
    // A message claiming a 4 GB "photo" is ignored outright.
    d.want(&r(1, u32::MAX));
    d.want(&r(2, 0));
    assert_eq!(d.pending_media(), 0);
    // Lots of real-sized wants: only what fits in the budget is buffered,
    // the rest waits its turn.
    for i in 10..60 {
        d.want(&r(i, 20 * 1024 * 1024));
    }
    assert!(d.pending_media() * 20 <= 64, "at most 64 MB being fetched at once, got {}", d.pending_media());
    assert!(d.pending_media() >= 1);
    // Nobody ever sends them: after half an hour they're given up, and the
    // waiting ones get a turn (still within budget).
    let before = d.pending_media();
    d.tick(T0);
    d.tick(T0 + 1801);
    d.tick(T0 + 1802);
    assert!(d.pending_media() >= 1 && d.pending_media() <= before);
}
