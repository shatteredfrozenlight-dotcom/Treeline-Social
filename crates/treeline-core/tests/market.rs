//! The marketplace between phones: a listing travels, the seller marks it
//! sold, nobody else can, and blocking someone hides what they sell.

use treeline_core::identity::{Identity, KeyKind};
use treeline_core::market::{ListingBody, ListingStatus, ListingUpdate, Wallet};
use treeline_core::node::{Node, NodeConfig};
use treeline_core::policy::RelayPolicy;
use treeline_core::post::{MediaKind, MediaRef};
use treeline_core::wire::{Packet, Payload};

const T0: u64 = 1_790_000_000;

fn node() -> Node {
    let cfg = NodeConfig { policy: RelayPolicy { min_pow_bits: 4, ..RelayPolicy::default() }, ..NodeConfig::default() };
    Node::new(Identity::generate(KeyKind::Human, T0), cfg)
}

fn canoe() -> ListingBody {
    ListingBody {
        title: "Cedar strip canoe".into(),
        text: "16 ft, two paddles included.".into(),
        price: "$900 or trade".into(),
        photos: vec![MediaRef::for_bytes(b"canoe photo", MediaKind::Image, None, None)],
        wallet: Some(Wallet { coin: "Bitcoin".into(), address: "bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh".into() }),
        display_name: Some("Jeff".into()),
        seller_keys: None,
    }
}

/// Encodes and decodes like the radio does.
fn air(p: &Packet) -> Packet {
    Packet::decode(&p.encode().unwrap()).unwrap()
}

#[test]
fn a_listing_travels_and_the_seller_marks_it_sold() {
    let (mut seller, mut buyer, mut far) = (node(), node(), node());
    let (id, packet) = seller.publish_listing(canoe(), T0).unwrap();

    let got = buyer.receive(&air(&packet), T0 + 1);
    assert!(got.accepted);
    let relay = got.relay.expect("passed on");
    assert!(far.receive(&air(&relay), T0 + 2).accepted);
    let shown = far.listings(true, T0 + 3);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0.listing.body.price, "$900 or trade");
    assert_eq!(shown[0].0.hops, 1);

    let sold = seller.update_listing(&id, ListingStatus::Sold, false, None, T0 + 60).unwrap();
    let got = buyer.receive(&air(&sold), T0 + 61);
    assert!(got.accepted);
    far.receive(&air(&got.relay.unwrap()), T0 + 62);
    assert_eq!(far.listings(true, T0 + 63)[0].0.status(), ListingStatus::Sold);

    // Hearing the same news twice is a duplicate, not a change.
    assert!(!far.receive(&air(&sold), T0 + 64).accepted);
}

#[test]
fn nobody_but_the_seller_can_change_a_listing() {
    let (mut seller, mut buyer, mut prankster) = (node(), node(), node());
    let (id, packet) = seller.publish_listing(canoe(), T0).unwrap();
    buyer.receive(&packet, T0 + 1);
    prankster.receive(&packet, T0 + 1);
    assert!(prankster.update_listing(&id, ListingStatus::Removed, false, None, T0 + 5).is_err());

    // Signing a "sold" by hand with the prankster's own key doesn't work either.
    let fake = ListingUpdate::create(&Identity::generate(KeyKind::Human, T0), id, ListingStatus::Removed, T0 + 1_000, None, T0 + 5).unwrap();
    let out = buyer.receive(&Packet { hops: 1, payload: Payload::ListingUpdate(fake) }, T0 + 6);
    assert!(!out.accepted);
    assert_eq!(buyer.listings(true, T0 + 7)[0].0.status(), ListingStatus::Listed);
}

#[test]
fn taking_it_down_spreads_to_phones_that_still_show_it() {
    let (mut seller, mut buyer) = (node(), node());
    let (id, packet) = seller.publish_listing(canoe(), T0).unwrap();
    buyer.receive(&packet, T0 + 1);
    seller.update_listing(&id, ListingStatus::Removed, false, None, T0 + 10).unwrap();
    // Next time they meet, the seller's phone catches the buyer's up.
    for p in seller.listings_to_share(T0 + 100) {
        buyer.receive(&air(&p), T0 + 100);
    }
    assert!(buyer.listings(true, T0 + 101).is_empty());
    assert!(seller.listings(true, T0 + 101).is_empty());
}

#[test]
fn blocking_a_seller_hides_their_listings() {
    let (mut seller, mut buyer) = (node(), node());
    let (_, packet) = seller.publish_listing(canoe(), T0).unwrap();
    buyer.receive(&packet, T0 + 1);
    buyer.flag(seller.id());
    assert!(buyer.listings(true, T0 + 2).is_empty());
    assert!(!buyer.receive(&packet, T0 + 3).accepted);
}

#[test]
fn a_run_out_listing_can_be_renewed() {
    let mut seller = node();
    let (id, _) = seller.publish_listing(canoe(), T0).unwrap();
    let after = T0 + 31 * 86_400;
    seller.tick(after);
    assert!(seller.listings(true, after).is_empty());
    assert_eq!(seller.my_listings().len(), 1, "still there for you to renew");
    seller.update_listing(&id, ListingStatus::Listed, true, None, after).unwrap();
    assert_eq!(seller.listings(true, after + 1).len(), 1);
}

#[test]
fn twenty_listings_at_a_time() {
    let mut seller = node();
    for i in 0..20 {
        let mut b = canoe();
        b.title = format!("Thing {i}");
        b.photos = vec![MediaRef::for_bytes(format!("p{i}").as_bytes(), MediaKind::Image, None, None)];
        seller.publish_listing(b, T0 + i).unwrap();
    }
    assert!(seller.publish_listing(canoe(), T0 + 30).is_err());
}

#[test]
fn a_rating_travels_and_builds_a_reputation_only_the_deal_can_back() {
    use treeline_core::deal::{Deal, DealOffer, Rating};
    let (mut seller, mut buyer, mut town) = (node(), node(), node());
    let (lid, _) = seller.publish_listing(canoe(), T0).unwrap();
    let offer = DealOffer::create(buyer.identity(), lid, seller.id(), "$850 cash, Saturday", &[9; 16], T0 + 10).unwrap();
    let deal = Deal::accept(seller.identity(), offer, T0 + 20).unwrap();

    let p = buyer.rate(deal.clone(), true, "Great canoe, fair price", T0 + 100).unwrap();
    let got = town.receive(&air(&p), T0 + 101);
    assert!(got.accepted);
    let rep = town.reputation(&seller.id());
    assert_eq!((rep.good, rep.bad), (1, 0));
    assert_eq!(rep.notes[0].1, "Great canoe, fair price");

    // The seller rates the buyer back.
    let p = seller.rate(deal.clone(), true, "", T0 + 120).unwrap();
    town.receive(&air(&p), T0 + 121);
    assert_eq!(town.reputation(&buyer.id()).good, 1);

    // A stranger can't rate a deal they weren't in, even with their own key.
    let stranger = Identity::generate(KeyKind::Human, T0);
    assert!(Rating::create(&stranger, deal, false, "scam", T0 + 130, 2).is_err());

    // Blocking the buyer takes their word off the seller's reputation here.
    town.flag(buyer.id());
    assert_eq!(town.reputation(&seller.id()).good, 0);
}

fn crew() -> (ListingBody, treeline_core::jobs::JobDetails) {
    let body = ListingBody {
        title: "Yard cleanup crew".into(),
        text: "Raking, hauling and pruning. Gloves provided.".into(),
        price: "$25/hour".into(),
        photos: vec![],
        wallet: None,
        display_name: Some("Dana".into()),
        seller_keys: None,
    };
    let job = treeline_core::jobs::JobDetails {
        listing: [0; 32],
        category: "Landscaping".into(),
        people: 2,
        pay: "$25/hour".into(),
        place: Some("Squamish".into()),
        when: None,
        email: Some("hiring@example.ca".into()),
    };
    (body, job)
}

#[test]
fn a_job_travels_with_its_details_and_gets_filled() {
    let (mut poster, mut near, mut far) = (node(), node(), node());
    let (body, job) = crew();
    let (id, packet) = poster.publish_job_listing(body.clone(), job, T0).unwrap();
    let got = near.receive(&air(&packet), T0 + 1);
    assert!(got.accepted);
    assert_eq!(near.market.job(&id).unwrap().people, 2);
    assert!(far.receive(&air(&got.relay.unwrap()), T0 + 2).accepted);
    assert_eq!(far.market.job(&id).unwrap().email.as_deref(), Some("hiring@example.ca"));
    // Passed on later, it still carries its details.
    assert!(near.listings_to_share(T0 + 3).iter().any(|p| matches!(&p.payload, Payload::JobListing(j) if j.listing.id() == id)));
    // "Filled" is the listing being marked sold.
    let filled = poster.update_listing(&id, ListingStatus::Sold, false, None, T0 + 60).unwrap();
    assert!(near.receive(&air(&filled), T0 + 61).accepted);
    assert_eq!(near.market.get(&id).unwrap().status(), ListingStatus::Sold);
    // A photo-less listing can't travel alone as something for sale and
    // show up stripped of its job details... it's simply a listing with no
    // job, which the app hides.
    let (b2, mut bad) = crew();
    bad.pay = "".into();
    assert!(poster.publish_job_listing(b2, bad, T0 + 70).is_err(), "pay is required");
}

#[test]
fn people_flag_a_post_and_the_warning_spreads() {
    let (mut poster, mut a, mut b) = (node(), node(), node());
    let (body, job) = crew();
    let (id, packet) = poster.publish_job_listing(body, job, T0).unwrap();
    a.receive(&air(&packet), T0 + 1);
    b.receive(&air(&packet), T0 + 1);
    // The poster can't flag their own; a stranger can, with reasons.
    assert!(poster.flag_listing(&id, 1, "", T0 + 5).is_err());
    let f = a.flag_listing(&id, 0b11, "Wanted $60 for a uniform before starting", T0 + 10).unwrap();
    let got = b.receive(&air(&f), T0 + 11);
    assert!(got.accepted);
    let s = b.flag_summary(&id);
    assert_eq!((s.people, s.trusted), (1, 0));
    assert_eq!(s.reasons[0], 1);
    assert_eq!(s.notes[0].0, "Wanted $60 for a uniform before starting");
    // It spreads on from b too.
    assert!(b.flags_to_share(T0 + 12).iter().any(|p| matches!(p.payload, Payload::Flag(_))));
    // Taking it back clears the warning everywhere it reaches.
    let back = a.flag_listing(&id, 0, "", T0 + 20).unwrap();
    assert!(b.receive(&air(&back), T0 + 21).accepted);
    assert_eq!(b.flag_summary(&id).people, 0);
    // Blocking the flagger hides their flags.
    let again = a.flag_listing(&id, 1, "", T0 + 30).unwrap();
    b.receive(&air(&again), T0 + 31);
    assert_eq!(b.flag_summary(&id).people, 1);
    b.flag(a.identity().id());
    assert_eq!(b.flag_summary(&id).people, 0);
}
