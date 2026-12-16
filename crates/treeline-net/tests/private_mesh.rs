//! DMs and group chats across the mesh: relayed by phones that can't read them.

use treeline_chat::client::ChatEvent;
use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::NodeConfig;
use treeline_core::policy::RelayPolicy;
use treeline_net::link::TransportKind::{Bluetooth, WifiDirect};
use treeline_net::mem::MemAir;
use treeline_net::service::{Activity, Service};

const T0: u64 = 1_790_000_000;

fn town(n: usize) -> (MemAir, Vec<Service>) {
    let air = MemAir::new();
    let cfg = NodeConfig {
        policy: RelayPolicy {
            min_pow_bits: 6,
            ..RelayPolicy::default()
        },
        ..NodeConfig::default()
    };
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

fn befriend(ds: &mut [Service], a: usize, b: usize) {
    let (ka, kb) = (ds[a].chat().keys().clone(), ds[b].chat().keys().clone());
    ds[a].add_contact(&kb).unwrap();
    ds[b].add_contact(&ka).unwrap();
}

fn run(ds: &mut [Service], now: u64) -> Vec<Vec<Activity>> {
    let mut all = vec![Vec::new(); ds.len()];
    for _ in 0..10 {
        for (i, d) in ds.iter_mut().enumerate() {
            all[i].extend(d.tick(now));
        }
    }
    all
}

fn chat_texts(a: &[Activity]) -> Vec<String> {
    a.iter()
        .filter_map(|x| match x {
            Activity::Chat(ChatEvent::Message { text, .. })
            | Activity::Chat(ChatEvent::GroupMessage { text, .. }) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn dm_crosses_a_relay_that_cannot_read_it_and_receipt_comes_back() {
    // A —Bluetooth— B —Wi-Fi Direct— C.   B is just a phone in between.
    let (air, mut ds) = town(3);
    befriend(&mut ds, 0, 2);
    air.connect(0, 1, Bluetooth);
    air.connect(1, 2, WifiDirect);
    run(&mut ds, T0);

    let c = ds[2].node().id();
    let id = ds[0]
        .send_dm(&c, "6:30 at the dock", vec![], T0 + 1)
        .unwrap();
    let act = run(&mut ds, T0 + 2);

    assert_eq!(chat_texts(&act[2]), vec!["6:30 at the dock"]);
    assert!(chat_texts(&act[1]).is_empty(), "the relay read nothing");
    assert!(act[1].iter().all(|a| !matches!(a, Activity::Chat(_))));
    assert!(ds[1].carried_envelopes() >= 1, "but it did carry it");
    let d = ds[0].chat().delivery(&id).unwrap();
    assert_eq!(
        d.delivered_at,
        Some(T0 + 2),
        "delivered receipt came back through the relay"
    );
}

#[test]
fn dm_waits_on_the_mesh_for_someone_out_of_range() {
    let (air, mut ds) = town(3);
    befriend(&mut ds, 0, 2);
    air.connect(0, 1, Bluetooth);
    run(&mut ds, T0);

    // C is nowhere near. A sends anyway; B carries it.
    let c = ds[2].node().id();
    ds[0]
        .send_dm(
            &c,
            "Are you okay? Power's out on your street.",
            vec![],
            T0 + 10,
        )
        .unwrap();
    run(&mut ds, T0 + 11);
    air.disconnect(0, 1, Bluetooth); // A goes home

    // Two hours later B walks past C.
    air.connect(1, 2, WifiDirect);
    let act = run(&mut ds, T0 + 7_200);
    assert!(act[2].iter().any(|a| matches!(a,
        Activity::Chat(ChatEvent::Message { text, sent_at, received_at, .. })
            if text.starts_with("Are you okay") && *sent_at == T0 + 10 && *received_at == T0 + 7_200)));
}

#[test]
fn group_chat_over_the_mesh_is_members_only() {
    // A, C, D in a group. B relays between everyone but isn't a member.
    let (air, mut ds) = town(4);
    for (x, y) in [(0, 2), (0, 3), (2, 3)] {
        befriend(&mut ds, x, y);
    }
    befriend(&mut ds, 0, 1); // B is even A's contact; still not in the group
    air.connect(0, 1, Bluetooth);
    air.connect(1, 2, WifiDirect);
    air.connect(1, 3, Bluetooth);
    run(&mut ds, T0);

    let (c, d) = (ds[2].node().id(), ds[3].node().id());
    let g = ds[0]
        .create_group("Garden crew", &[c, d], false, T0 + 1)
        .unwrap();
    run(&mut ds, T0 + 2);
    ds[2]
        .send_group(&g, "Bring gloves Saturday", vec![], T0 + 3)
        .unwrap();
    let act = run(&mut ds, T0 + 4);

    assert_eq!(chat_texts(&act[0]), vec!["Bring gloves Saturday"]);
    assert_eq!(chat_texts(&act[3]), vec!["Bring gloves Saturday"]);
    assert!(
        chat_texts(&act[1]).is_empty(),
        "the relay, though a contact, can't read the group"
    );
}

/// C closes the app (or the phone restarts) mid-conversation. A message
/// sent meanwhile waits on B; when C is back, it opens, and C can reply.
#[test]
fn a_conversation_carries_on_after_a_restart() {
    let (air, mut ds) = town(3);
    befriend(&mut ds, 0, 2);
    air.connect(0, 1, Bluetooth);
    air.connect(1, 2, WifiDirect);
    run(&mut ds, T0);
    let (a, c) = (ds[0].node().id(), ds[2].node().id());
    ds[0].send_dm(&c, "before", vec![], T0 + 1).unwrap();
    assert_eq!(chat_texts(&run(&mut ds, T0 + 2)[2]), vec!["before"]);

    // C saves and goes away.
    let key = [5u8; 32];
    let sealed = ds[2].save_chat(&key).unwrap();
    let (sign, dh) = ds[2].node().identity().secret_bytes();
    air.disconnect(1, 2, WifiDirect);
    ds[0].send_dm(&c, "while you were away", vec![], T0 + 10).unwrap();
    run(&mut ds, T0 + 11);

    // C starts again from its saved state and comes back into range.
    let cfg = NodeConfig { policy: RelayPolicy { min_pow_bits: 6, ..RelayPolicy::default() }, ..NodeConfig::default() };
    let mut back = Service::new(Identity::from_secret_bytes(sign, dh, KeyKind::Human, T0), cfg);
    back.set_envelope_work(6);
    assert!(back.restore_chat(&sealed, &key));
    for k in [Bluetooth, WifiDirect] {
        back.add_transport(Box::new(air.transport(2, k)));
    }
    ds[2] = back;
    air.connect(1, 2, WifiDirect);
    let act = run(&mut ds, T0 + 20);
    assert_eq!(chat_texts(&act[2]), vec!["while you were away"]);

    ds[2].send_dm(&a, "back now", vec![], T0 + 21).unwrap();
    assert_eq!(chat_texts(&run(&mut ds, T0 + 22)[0]), vec!["back now"]);
}
