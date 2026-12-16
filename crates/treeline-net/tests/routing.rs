//! Everything goes where it should, across more than one hop:
//!
//!   Ana(0) —Bluetooth— Ben(1) —Wi-Fi Direct— Cal(2)        Dee(3) arrives later
//!
//! Public things (posts, comments, 👍👎🖕) reach everyone, comments sit under
//! their post (not on the timeline), counts agree everywhere. Private things
//! (DMs, group messages, their reactions) reach only who they're for, and
//! the phones in between carry them without being able to read them.

use treeline_chat::client::ChatEvent;
use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::NodeConfig;
use treeline_core::policy::RelayPolicy;
use treeline_core::post::PostBody;
use treeline_net::link::TransportKind::{Bluetooth, WifiDirect};
use treeline_net::mem::MemAir;
use treeline_net::service::{Activity, Service};

const T0: u64 = 1_790_000_000;
const DAY: u64 = 86_400;

fn town(n: usize) -> (MemAir, Vec<Service>) {
    let air = MemAir::new();
    let cfg = NodeConfig { policy: RelayPolicy { min_pow_bits: 6, ..RelayPolicy::default() }, ..NodeConfig::default() };
    let mut ds: Vec<Service> = (0..n)
        .map(|i| {
            let mut s = Service::new(Identity::generate(KeyKind::Human, T0), cfg);
            s.set_envelope_work(6);
            for k in [Bluetooth, WifiDirect] {
                s.add_transport(Box::new(air.transport(i as u64, k)));
            }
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

fn reactions(a: &[Activity]) -> Vec<(Option<[u8; 16]>, u8)> {
    a.iter()
        .filter_map(|x| match x {
            Activity::Chat(ChatEvent::Reaction { group, emoji, .. }) => Some((*group, *emoji)),
            _ => None,
        })
        .collect()
}

fn opened(a: &[Activity]) -> usize {
    a.iter()
        .filter(|x| matches!(x, Activity::Chat(ChatEvent::Message { .. } | ChatEvent::GroupMessage { .. } | ChatEvent::Reaction { .. })))
        .count()
}

#[test]
fn public_things_reach_everyone_and_land_in_the_right_place() {
    let (air, mut ds) = town(4);
    air.connect(0, 1, Bluetooth);
    air.connect(1, 2, WifiDirect);
    run(&mut ds, T0);

    let post = ds[0].publish(PostBody::story("Trail's washed out past the bridge."), T0 + 1, DAY).unwrap();
    run(&mut ds, T0 + 2);
    assert!(ds[2].feed(true).iter().any(|i| i.id == post), "two hops away");

    // Cal comments and thumbs-up; Ben gives the finger. Ana thumbs-up her own.
    ds[2].comment_post(&post, PostBody::story("Took the ridge instead, fine."), T0 + 3, DAY).unwrap();
    ds[2].react_post(&post, 1, T0 + 3).unwrap();
    ds[1].react_post(&post, 3, T0 + 3).unwrap();
    ds[0].react_post(&post, 1, T0 + 3).unwrap();
    run(&mut ds, T0 + 4);

    for (i, d) in ds.iter().enumerate().take(3) {
        let c = d.reaction_counts(&post);
        assert_eq!((c.up, c.down, c.finger), (2, 0, 1), "device {i} sees the same counts");
        let under: Vec<_> = d.comments_on(&post, true).into_iter().map(|c| c.text).collect();
        assert_eq!(under, vec!["Took the ridge instead, fine."], "device {i}: comment is under the post");
        assert!(
            d.feed(true).iter().all(|f| f.text != "Took the ridge instead, fine."),
            "device {i}: and not on the timeline as a post of its own"
        );
    }

    // Cal changes their mind: thumbs-down replaces thumbs-up, everywhere.
    ds[2].react_post(&post, 2, T0 + 5).unwrap();
    run(&mut ds, T0 + 6);
    let c = ds[0].reaction_counts(&post);
    assert_eq!((c.up, c.down, c.finger), (1, 1, 1));
    assert_eq!(ds[0].my_reaction(&post), 1);
    assert_eq!(ds[2].my_reaction(&post), 2);

    // Dee wasn't around for any of it. She walks past Ben an hour later and
    // catches up on the post, its comment and its counts.
    air.connect(1, 3, Bluetooth);
    run(&mut ds, T0 + 3_600);
    assert!(ds[3].feed(true).iter().any(|i| i.id == post));
    let c = ds[3].reaction_counts(&post);
    assert_eq!((c.up, c.down, c.finger), (1, 1, 1), "late arrival gets the counts");
    assert_eq!(ds[3].comments_on(&post, true).len(), 1);
}

#[test]
fn private_things_reach_only_who_theyre_for() {
    let (air, mut ds) = town(4);
    // Ana and Cal are friends; Ben is the phone in between and knows nobody's
    // chat keys. Dee is in range of Ben too.
    befriend(&mut ds, 0, 2);
    befriend(&mut ds, 0, 3);
    befriend(&mut ds, 2, 3);
    air.connect(0, 1, Bluetooth);
    air.connect(1, 2, WifiDirect);
    air.connect(1, 3, Bluetooth);
    run(&mut ds, T0);

    // A DM from Ana to Cal, and Cal's 👍 on it.
    let cal = ds[2].node().id();
    let ana = ds[0].node().id();
    let dm = ds[0].send_dm(&cal, "Spare key's under the blue pot.", vec![], T0 + 1).unwrap();
    let a = run(&mut ds, T0 + 2);
    assert_eq!(opened(&a[2]), 1, "Cal got it");
    assert_eq!(opened(&a[1]) + opened(&a[3]), 0, "Ben carried it, Dee didn't see it");
    ds[2].react_dm(&ana, &dm, 1, T0 + 3).unwrap();
    let a = run(&mut ds, T0 + 4);
    assert_eq!(reactions(&a[0]), vec![(None, 1)], "Ana sees Cal's reaction, on the DM");
    assert!(reactions(&a[1]).is_empty() && reactions(&a[3]).is_empty());

    // A group of Ana, Cal, Dee. Dee reacts to Ana's message.
    let members = [cal, ds[3].node().id()];
    let g = ds[0].create_group("Cabin", &members, false, T0 + 5).unwrap();
    run(&mut ds, T0 + 6);
    let msg = ds[0].send_group(&g, "Bring firewood?", vec![], T0 + 7).unwrap();
    let a = run(&mut ds, T0 + 8);
    assert_eq!(opened(&a[2]), 1);
    assert_eq!(opened(&a[3]), 1);
    assert_eq!(opened(&a[1]), 0, "the relay isn't a member");
    ds[3].react_group(&g, &msg, 3, T0 + 9).unwrap();
    let a = run(&mut ds, T0 + 10);
    assert_eq!(reactions(&a[0]), vec![(Some(g), 3)], "Ana sees it, in the group");
    assert_eq!(reactions(&a[2]), vec![(Some(g), 3)], "so does Cal");
    assert!(reactions(&a[1]).is_empty(), "the relay doesn't");
    assert!(ds[1].carried_envelopes() >= 1, "but it did carry the sealed mail");
}
