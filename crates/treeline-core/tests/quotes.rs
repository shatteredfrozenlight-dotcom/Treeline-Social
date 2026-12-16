//! Quotes and reposts: the original travels inside, unchanged and verifiable.

use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::{Node, NodeConfig};
use treeline_core::policy::RelayPolicy;
use treeline_core::post::{InnerPost, PostBody, PostKind, QuotedPost};
use treeline_core::store::TimelineFilter;
use treeline_core::wire::{Packet, Payload};

const T0: u64 = 1_790_000_000;
const DAY: u64 = 86_400;
const BITS: u8 = 8;

fn node() -> Node {
    Node::new(
        Identity::generate(KeyKind::Human, T0),
        NodeConfig { policy: RelayPolicy { min_pow_bits: BITS, ..RelayPolicy::default() }, ..NodeConfig::default() },
    )
}

fn pkt(p: Packet) -> Packet {
    // Through the wire, as other phones see it.
    Packet::decode(&p.encode().unwrap()).unwrap()
}

#[test]
fn a_repost_carries_the_original_to_people_who_never_saw_it() {
    let (mut alice, mut bob, mut carol) = (node(), node(), node());
    let (orig_id, p) = alice.publish(PostBody::story("Ice is out on the lake!"), T0, DAY).unwrap();
    assert!(bob.receive(&pkt(p), T0 + 1).accepted);

    // Bob reposts; Carol has never heard from Alice.
    let q = bob.quotable(&orig_id).unwrap();
    assert_eq!(q.id(), orig_id, "same post, same id, same signature");
    let (_, rp) = bob.publish(PostBody::repost(q), T0 + 10, DAY).unwrap();
    assert!(carol.receive(&pkt(rp), T0 + 11).accepted);

    let feed = carol.timeline(&TimelineFilter::default(), true);
    assert_eq!(feed.len(), 1);
    let r = &feed[0].stored.post;
    assert_eq!(r.body.kind, PostKind::Repost);
    let inner = r.body.quoted.as_ref().unwrap();
    assert_eq!(inner.body.text, "Ice is out on the lake!");
    assert_eq!(inner.author.sign_pk, alice.id());

    // Reposting Bob's repost passes on Alice's original, not a repost of a repost.
    let again = carol.quotable(&feed[0].stored.id).unwrap();
    assert_eq!(again.id(), orig_id);
}

#[test]
fn a_quote_adds_words_and_keeps_the_original_intact() {
    let (mut alice, mut bob, mut carol) = (node(), node(), node());
    let (orig_id, p) = alice.publish(PostBody::story("Market moved to the hall this week."), T0, DAY).unwrap();
    bob.receive(&pkt(p), T0);
    let (quote_id, qp) = bob.publish(PostBody::quote("Good to know, bring a bag!", bob.quotable(&orig_id).unwrap()), T0 + 5, DAY).unwrap();
    assert!(carol.receive(&pkt(qp.clone()), T0 + 6).accepted);

    // Someone tampers with the quoted words on the way: refused.
    let Payload::Post(mut forged) = qp.payload.clone() else { unreachable!() };
    forged.body.quoted.as_mut().unwrap().body.text = "Market is cancelled.".into();
    assert!(forged.verify(BITS).is_err());

    // Reposting a quote works, and the quote still carries the original.
    carol.receive(&pkt(qp), T0 + 6);
    let (_, rp) = carol.publish(PostBody::repost(carol.quotable(&quote_id).unwrap()), T0 + 20, DAY).unwrap();
    let mut dave = node();
    assert!(dave.receive(&pkt(rp), T0 + 21).accepted);
    let r = &dave.timeline(&TimelineFilter::default(), true)[0].stored.post;
    let q = r.body.quoted.as_ref().unwrap();
    assert_eq!(q.body.text, "Good to know, bring a bag!");
    assert_eq!(q.body.quoted.as_ref().unwrap().id(), orig_id);

    // But a quote of a quote of a quote would nest too deep.
    let (_, qq) = carol.publish(PostBody::quote("ha", carol.quotable(&quote_id).unwrap()), T0 + 30, DAY).unwrap();
    let Payload::Post(qq) = qq.payload else { unreachable!() };
    assert!(qq.to_quoted().is_err());
}

#[test]
fn reposts_melt_with_the_original() {
    let (mut alice, mut bob) = (node(), node());
    let (orig_id, p) = alice.publish(PostBody::story("Gone by tonight"), T0, 3_600).unwrap();
    bob.receive(&pkt(p), T0);
    let (_, rp) = bob.publish(PostBody::repost(bob.quotable(&orig_id).unwrap()), T0 + 60, 7 * DAY).unwrap();
    let Payload::Post(r) = rp.payload else { unreachable!() };
    assert!(r.expires_at <= T0 + 3_600, "a repost can't keep a post alive longer than its author chose");
}

#[test]
fn reposts_are_reposts_and_nothing_else() {
    let (mut alice, mut bob) = (node(), node());
    let (orig_id, p) = alice.publish(PostBody::story("hello"), T0, DAY).unwrap();
    bob.receive(&pkt(p), T0);
    let mut body = PostBody::repost(bob.quotable(&orig_id).unwrap());
    body.text = "sneaky words".into();
    assert!(body.validate().is_err(), "words make it a quote, not a repost");
    let mut body = PostBody::article("T", "x");
    body.quoted = Some(Box::new(bob.quotable(&orig_id).unwrap()));
    assert!(body.validate().is_err(), "only stories quote");
    assert!(PostBody { quoted: None, ..PostBody::repost(bob.quotable(&orig_id).unwrap()) }.validate().is_err());
}

#[test]
fn nesting_is_limited_by_the_wire_format_itself() {
    // A quoted post that itself quotes something can't be decoded where only
    // a plain post is allowed, so a packet can never nest posts deeper than
    // two, however it's crafted.
    let (mut alice, mut bob) = (node(), node());
    let (orig_id, p) = alice.publish(PostBody::story("a"), T0, DAY).unwrap();
    bob.receive(&pkt(p), T0);
    let (qid, qp) = bob.publish(PostBody::quote("b", bob.quotable(&orig_id).unwrap()), T0 + 1, DAY).unwrap();
    let _ = qid;
    let Payload::Post(quote) = qp.payload else { unreachable!() };
    let as_quoted: QuotedPost = quote.to_quoted().unwrap();
    let bytes = postcard::to_allocvec(&as_quoted).unwrap();
    assert!(postcard::from_bytes::<InnerPost>(&bytes).is_err());
    // A plain post converts both ways with the same bytes.
    let Payload::Post(plain) = alice.publish(PostBody::story("c"), T0 + 2, DAY).unwrap().1.payload else { unreachable!() };
    let inner = plain.to_quoted().unwrap().to_inner().unwrap();
    assert_eq!(postcard::to_allocvec(&inner).unwrap(), postcard::to_allocvec(&plain).unwrap());
}

#[test]
fn reposts_count_toward_the_seven_post_limit() {
    let (mut alice, mut bob) = (node(), node());
    let (orig_id, p) = alice.publish(PostBody::story("x"), T0, DAY).unwrap();
    bob.receive(&pkt(p), T0);
    for i in 0..7 {
        let q = bob.quotable(&orig_id).unwrap();
        bob.publish(PostBody::quote(format!("{i}"), q), T0 + i, DAY).unwrap();
    }
    let err = bob.publish(PostBody::repost(bob.quotable(&orig_id).unwrap()), T0 + 8, DAY).unwrap_err();
    assert!(matches!(err, treeline_core::Error::TooFast { wait_secs } if wait_secs > 170));
    assert_eq!(bob.post_allowance(T0 + 6 + 180), (7, 0));
}
