//! Profile cards: spread hop by hop, newer replaces older, edits can't be
//! flooded, flagged people's cards are dropped, and they survive the wire.

use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::{Node, NodeConfig, PROFILE_MIN_GAP_SECS};
use treeline_core::policy::{RejectReason, RelayPolicy};
use treeline_core::wire::{Packet, Payload};

const T0: u64 = 1_700_000_000;

fn node() -> Node {
    Node::new(
        Identity::generate(KeyKind::Human, T0),
        NodeConfig { policy: RelayPolicy { min_pow_bits: 4, ..RelayPolicy::default() }, ..NodeConfig::default() },
    )
}

fn wire(p: &Packet) -> Packet {
    Packet::decode(&p.encode().unwrap()).unwrap()
}

fn badges(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

#[test]
fn card_travels_and_relays() {
    let mut a = node();
    let mut b = node();
    let mut c = node();
    let pkt = a.set_profile("Avery", &badges(&["pine", "kayak"]), "Out on the water most days.", "Squamish", None, T0).unwrap();

    let got = b.receive(&wire(&pkt), T0 + 1);
    assert!(got.accepted);
    let relay = got.relay.expect("passed along");
    assert_eq!(relay.hops, 1);
    assert!(c.receive(&wire(&relay), T0 + 2).accepted);

    let card = c.profile(&a.id()).unwrap();
    assert_eq!(card.name.as_deref(), Some("Avery"));
    assert_eq!(card.known_badges(), vec!["pine", "kayak"]);
    assert_eq!(card.place, "Squamish");

    // The same card again is a duplicate, not a new relay.
    assert_eq!(c.receive(&wire(&relay), T0 + 3).rejected, Some(RejectReason::Duplicate));
}

#[test]
fn newer_card_replaces_older_and_floods_are_dropped() {
    let mut a = node();
    let mut b = node();
    let first = a.set_profile("Avery", &[], "one", "", None, T0).unwrap();
    let second = a.set_profile("Avery", &badges(&["sun"]), "two", "", None, T0 + 5).unwrap();
    let third = a.set_profile("Avery", &badges(&["moon"]), "three", "", None, T0 + PROFILE_MIN_GAP_SECS + 10).unwrap();

    assert!(b.receive(&second, T0 + 6).accepted);
    // An older card arriving late doesn't win.
    assert_eq!(b.receive(&first, T0 + 7).rejected, Some(RejectReason::Duplicate));
    assert_eq!(b.profile(&a.id()).unwrap().bio, "two");
    // A newer one inside the minute is dropped...
    assert_eq!(b.receive(&third, T0 + 8).rejected, Some(RejectReason::RateLimited));
    // ...and taken once the minute has passed.
    assert!(b.receive(&third, T0 + 6 + PROFILE_MIN_GAP_SECS).accepted);
    assert_eq!(b.profile(&a.id()).unwrap().bio, "three");
}

#[test]
fn tampered_flagged_and_future_cards_are_refused() {
    let mut a = node();
    let mut b = node();
    let pkt = a.set_profile("Avery", &badges(&["pine"]), "hi", "", None, T0).unwrap();
    let mut forged = pkt.clone();
    if let Payload::Profile(c) = &mut forged.payload {
        c.bio = "send me your keys".into();
    }
    assert!(matches!(b.receive(&forged, T0 + 1).rejected, Some(RejectReason::Invalid(_))));

    let future = a.set_profile("Avery", &[], "", "", None, T0 + 10_000).unwrap();
    assert_eq!(b.receive(&future, T0 + 1).rejected, Some(RejectReason::FromFuture));

    b.flag(a.id());
    assert_eq!(b.receive(&pkt, T0 + 2).rejected, Some(RejectReason::Flagged));
    assert!(b.profile(&a.id()).is_none());
}

#[test]
fn newcomers_get_cards_on_contact() {
    let mut a = node();
    let mut b = node();
    let mut c = node();
    let pa = a.set_profile("Avery", &badges(&["fire"]), "", "", None, T0).unwrap();
    assert!(b.receive(&pa, T0 + 1).accepted);
    b.set_profile("Blake", &[], "bio", "", None, T0 + 1).unwrap();

    for p in b.profiles_to_share() {
        c.receive(&wire(&p), T0 + 2);
    }
    assert_eq!(c.profile(&a.id()).unwrap().known_badges(), vec!["fire"]);
    assert_eq!(c.profile(&b.id()).unwrap().name.as_deref(), Some("Blake"));
}

// ---------- saving what a phone carries ----------

use treeline_core::post::PostBody;

#[test]
fn carried_posts_survive_a_restart_and_keep_travelling() {
    let mut a = node();
    let mut b = node();
    let (_, pkt) = a.publish(PostBody::story("Low tide at Porteau Cove"), T0, 7 * 86_400).unwrap();
    assert!(b.receive(&wire(&pkt), T0 + 1).accepted);
    let card = a.set_profile("Avery", &badges(&["kayak"]), "hi", "", None, T0 + 1).unwrap();
    assert!(b.receive(&wire(&card), T0 + 2).accepted);

    // B "restarts": everything it carried goes to disk and back.
    let saved: treeline_core::node::Carried =
        postcard::from_bytes(&postcard::to_allocvec(&b.export_carried()).unwrap()).unwrap();
    let mut b2 = node();
    assert_eq!(b2.import_carried(saved.clone(), T0 + 3600), 1);
    assert_eq!(b2.profile(&a.id()).unwrap().bio, "hi");
    // ...and still hands the post on to the next person it meets.
    assert!(b2.posts_to_share(T0 + 3600).iter().any(|p| matches!(&p.payload, Payload::Post(_))));

    // After the 7 days, nothing comes back.
    let mut b3 = node();
    assert_eq!(b3.import_carried(saved, T0 + 8 * 86_400), 0);
}

#[test]
fn a_tampered_save_file_is_not_trusted() {
    let mut a = node();
    let mut b = node();
    let (_, pkt) = a.publish(PostBody::story("original words"), T0, 86_400).unwrap();
    b.receive(&wire(&pkt), T0 + 1);
    let mut saved = b.export_carried();
    if let Some((post, _, _)) = saved.posts.first_mut() {
        post.body = PostBody::story("words someone changed on disk");
    }
    let mut b2 = node();
    assert_eq!(b2.import_carried(saved, T0 + 2), 0);
}
