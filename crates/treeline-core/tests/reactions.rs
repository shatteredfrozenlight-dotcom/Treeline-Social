//! 👍 👎 🖕 on posts, and comments under them.

use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::{Node, NodeConfig};
use treeline_core::policy::{RejectReason, RelayPolicy};
use treeline_core::post::PostBody;
use treeline_core::reaction::Counts;
use treeline_core::wire::{Packet, Payload};

const T0: u64 = 1_700_000_000;

fn node() -> Node {
    Node::new(
        Identity::generate(KeyKind::Human, T0),
        NodeConfig { policy: RelayPolicy { min_pow_bits: 6, ..RelayPolicy::default() }, ..NodeConfig::default() },
    )
}

fn wire(p: &Packet) -> Packet {
    Packet::decode(&p.encode().unwrap()).unwrap()
}

#[test]
fn reactions_count_change_and_travel() {
    let (mut a, mut b, mut c) = (node(), node(), node());
    let (pid, post) = a.publish(PostBody::story("Fresh snow on the Chief"), T0, 86_400).unwrap();
    for n in [&mut b, &mut c] {
        assert!(n.receive(&wire(&post), T0 + 1).accepted);
    }
    // b likes it; it reaches a and, carried, c.
    let r = b.react(&pid, 1, T0 + 2).unwrap();
    assert!(a.receive(&wire(&r), T0 + 3).accepted);
    let relayed = c.receive(&wire(&r), T0 + 3);
    assert!(relayed.accepted && relayed.relay.is_some());
    assert_eq!(a.reaction_counts(&pid), Counts { up: 1, down: 0, finger: 0 });

    // c gives it the finger, a gives it a thumbs down.
    let rc = c.react(&pid, 3, T0 + 4).unwrap();
    let ra = a.react(&pid, 2, T0 + 4).unwrap();
    a.receive(&wire(&rc), T0 + 5);
    b.receive(&wire(&rc), T0 + 5);
    b.receive(&wire(&ra), T0 + 5);
    c.receive(&wire(&ra), T0 + 5);
    let all = Counts { up: 1, down: 1, finger: 1 };
    assert_eq!(a.reaction_counts(&pid), all);
    assert_eq!(b.reaction_counts(&pid), all);
    assert_eq!(a.my_reaction(&pid), 2);

    // b changes their mind (one per person: the newest counts)...
    let r2 = b.react(&pid, 3, T0 + 6).unwrap();
    a.receive(&wire(&r2), T0 + 7);
    assert_eq!(a.reaction_counts(&pid), Counts { up: 0, down: 1, finger: 2 });
    // ...an old copy arriving late changes nothing...
    assert_eq!(a.receive(&wire(&r), T0 + 8).rejected, Some(RejectReason::Duplicate));
    // ...and then takes it back.
    let r3 = b.react(&pid, 0, T0 + 9).unwrap();
    a.receive(&wire(&r3), T0 + 10);
    assert_eq!(a.reaction_counts(&pid), Counts { up: 0, down: 1, finger: 1 });

    // A newcomer gets the post and its reactions on contact.
    let mut d = node();
    for p in a.posts_to_share(T0 + 11).iter().chain(a.reactions_to_share(T0 + 11).iter()) {
        d.receive(&wire(p), T0 + 12);
    }
    assert_eq!(d.reaction_counts(&pid), Counts { up: 0, down: 1, finger: 1 });
}

#[test]
fn reactions_cannot_be_forged_or_outlive_the_post() {
    let (mut a, mut b) = (node(), node());
    let (pid, post) = a.publish(PostBody::story("hello"), T0, 3_600).unwrap();
    b.receive(&wire(&post), T0 + 1);
    let r = b.react(&pid, 1, T0 + 2).unwrap();
    let mut forged = r.clone();
    if let Payload::Reaction(x) = &mut forged.payload {
        x.emoji = 3;
    }
    assert!(matches!(a.receive(&forged, T0 + 3).rejected, Some(RejectReason::Invalid(_))));
    // For a post this phone doesn't hold: not kept.
    let mut stranger = node();
    assert!(!stranger.receive(&wire(&r), T0 + 3).accepted);
    // Once the post melts, so do its reactions.
    a.receive(&wire(&r), T0 + 3);
    assert_eq!(a.reaction_counts(&pid).up, 1);
    a.tick(T0 + 3_601);
    a.tidy_reactions(T0 + 3_601);
    assert_eq!(a.reaction_counts(&pid).up, 0);
    // Flagged people's reactions don't count.
    let mut c = node();
    c.receive(&wire(&post), T0 + 1);
    c.receive(&wire(&r), T0 + 4);
    c.flag(b.id());
    assert_eq!(c.reaction_counts(&pid).up, 0);
}

#[test]
fn comments_sit_under_their_post_and_have_their_own_allowance() {
    let (mut a, mut b) = (node(), node());
    let (pid, post) = a.publish(PostBody::story("Who's coming to the cleanup?"), T0, 3_600).unwrap();
    b.receive(&wire(&post), T0 + 1);
    // Use up b's 7 posts...
    for i in 0..7 {
        b.publish(PostBody::story(format!("post {i}")), T0 + 2, 86_400).unwrap();
    }
    assert!(b.publish(PostBody::story("one more"), T0 + 2, 86_400).is_err());
    // ...comments still go.
    let (cid, comment) = b.publish(PostBody::story("Me! Bringing gloves.").replying_to(pid), T0 + 3, 7 * 86_400).unwrap();
    let got = a.receive(&wire(&comment), T0 + 4);
    assert!(got.accepted);
    let c = a.post(&cid).unwrap();
    assert_eq!(c.body.reply_to, Some(pid));
    assert!(c.expires_at <= T0 + 3_600, "a comment melts with its post");
}
