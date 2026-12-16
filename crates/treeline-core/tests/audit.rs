//! Regression tests for issues found in the build 1 audit.

use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::{Node, NodeConfig};
use treeline_core::policy::RelayPolicy;
use treeline_core::post::PostBody;
use treeline_core::store::TimelineFilter;
use treeline_core::vouch::Vouch;
use treeline_core::wire::{Packet, Payload};

const T0: u64 = 1_790_000_000;
const DAY: u64 = 86_400;

fn cfg(store_capacity: usize) -> NodeConfig {
    NodeConfig {
        policy: RelayPolicy { min_pow_bits: 4, ..RelayPolicy::default() },
        store_capacity,
        ..NodeConfig::default()
    }
}

fn human() -> Identity {
    Identity::generate(KeyKind::Human, T0)
}

/// Keys are free to make, so an attacker can sign endless vouches between
/// throwaway keys. A phone must not store them all.
#[test]
fn vouch_flood_from_strangers_is_bounded() {
    let mut node = Node::new(human(), cfg(100));
    let keys: Vec<Identity> = (0..60).map(|_| human()).collect();
    let mut n = 0;
    for a in &keys {
        for b in &keys {
            if a.id() != b.id() {
                let v = Vouch::create(a, b.public(), T0).unwrap();
                node.receive(&Packet { hops: 0, payload: Payload::Vouch(v) }, T0);
                n += 1;
            }
        }
    }
    assert_eq!(n, 60 * 59);
    assert!(
        node.stored_vouch_count() <= treeline_core::node::MAX_PENDING_VOUCHES,
        "stored {} vouches from strangers",
        node.stored_vouch_count()
    );
}

/// Many throwaway keys each posting their allowance, with the longest
/// lifetime, must not push real posts from trusted people out of the store.
#[test]
fn sybil_posts_cannot_evict_trusted_posts() {
    let me = human();
    let friend = human();
    let mut node = Node::new(me, cfg(50));
    node.verify_in_person(friend.public(), T0).unwrap();

    let mut friend_node = Node::new(friend, cfg(50));
    for i in 0..10 {
        let t = T0 + i * 600; // one every 10 minutes: a normal person
        let (_, p) = friend_node.publish(PostBody::story(format!("real post {i}")), t, DAY).unwrap();
        assert!(node.receive(&p, t).accepted);
    }

    for k in 0..100 {
        let mut sybil = Node::new(human(), cfg(50));
        for j in 0..6 {
            // Spread over time so the shared limit lets plenty through.
            let t = T0 + 6_000 + (k * 6 + j) * 120;
            let (_, p) = sybil.publish(PostBody::story(format!("sybil {k}/{j}")), t, 30 * DAY).unwrap();
            node.receive(&p, t);
        }
    }

    let feed = node.timeline(&TimelineFilter::default(), false);
    assert_eq!(feed.len(), 10, "all 10 trusted posts must survive");
    assert!(node.store.len() <= 50);
}

/// Throwaway keys each get their own per-key allowance, so unvouched posts
/// also need one shared limit.
#[test]
fn unvouched_posts_share_a_global_limit() {
    let mut node = Node::new(human(), cfg(10_000));
    let mut accepted = 0;
    for k in 0..200 {
        let mut sybil = Node::new(human(), cfg(10));
        let (_, p) = sybil.publish(PostBody::story(format!("hi {k}")), T0, DAY).unwrap();
        accepted += node.receive(&p, T0).accepted as usize;
    }
    assert!(accepted <= 120, "accepted {accepted} unvouched posts in one instant");
}

#[test]
fn absurd_pow_difficulty_is_refused_not_an_infinite_loop() {
    let id = human();
    assert!(treeline_core::post::Post::create(&id, PostBody::story("x"), T0, DAY, 200).is_err());
}

#[test]
fn oversized_packets_are_refused() {
    let mut big = vec![treeline_core::wire::WIRE_VERSION];
    big.extend(vec![0u8; treeline_core::wire::MAX_PACKET_BYTES + 1]);
    assert!(Packet::decode(&big).is_err());
}

/// A vouch heard before its voucher was trusted must still count once they are.
#[test]
fn early_vouches_are_promoted_later() {
    let (me, friend, newcomer) = (human(), human(), human());
    let other = human();
    let mut node = Node::new(me, cfg(100));
    // friend and other vouch for newcomer; we hear it before we know them.
    for v in [&friend, &other] {
        let vouch = Vouch::create(v, newcomer.public(), T0).unwrap();
        node.receive(&Packet { hops: 0, payload: Payload::Vouch(vouch) }, T0);
    }
    assert!(!node.trust.trust(&newcomer.id()).is_trusted());
    node.verify_in_person(friend.public(), T0).unwrap();
    node.verify_in_person(other.public(), T0).unwrap();
    assert!(node.trust.trust(&newcomer.id()).is_trusted());
}

#[test]
fn packets_with_trailing_garbage_are_refused() {
    let id = human();
    let mut n = Node::new(id, cfg(10));
    let (_, p) = n.publish(PostBody::story("hello"), T0, DAY).unwrap();
    let mut bytes = p.encode().unwrap();
    assert!(Packet::decode(&bytes).is_ok());
    bytes.push(0);
    assert!(Packet::decode(&bytes).is_err());
}

/// Display names are signed into posts but must be plain: no direction
/// tricks, control characters or padding that could fake someone's name.
#[test]
fn display_names_are_plain_and_bounded() {
    let id = human();
    let ok = PostBody::story("hello").with_display_name("  Juniper  ");
    assert_eq!(ok.display_name.as_deref(), Some("Juniper"));
    assert!(ok.validate().is_ok());
    assert!(PostBody::story("x").with_display_name("").display_name.is_none());
    for bad in ["Rowan\u{202E}nimda", "a\nb", &"x".repeat(33)] {
        let mut b = PostBody::story("x");
        b.display_name = Some(bad.to_string());
        assert!(b.validate().is_err(), "{bad:?} should be refused");
        assert!(treeline_core::post::Post::create(&id, b, T0, DAY, 8).is_err());
    }
}
