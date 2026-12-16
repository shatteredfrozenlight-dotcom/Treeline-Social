//! A simulated mesh: real nodes, real crypto, real wire encoding, fake radios.
//!
//! Topology (each line is a Bluetooth link):
//!
//! ```text
//!   h0 - h1 - h2 - h3 - h4 - h5
//!             |    |
//!          stranger  bot
//! ```
//!
//! h0 and h1 are "organizers" everyone met at a community meetup, so every
//! honest person is verified or vouched. The stranger and the bot are new keys
//! nobody has met.

use std::collections::{HashMap, VecDeque};

use treeline_core::identity::{Identity, KeyId, KeyKind};
use treeline_core::node::{Node, NodeConfig};
use treeline_core::policy::{RejectReason, RelayPolicy};
use treeline_core::post::{MediaKind, MediaRef, PostBody};
use treeline_core::store::TimelineFilter;
use treeline_core::trust::Trust;
use treeline_core::vouch::Vouch;
use treeline_core::wire::{Packet, Payload};

const T0: u64 = 1_790_000_000;
const DAY: u64 = 86_400;

struct Sim {
    nodes: Vec<Node>,
    links: HashMap<usize, Vec<usize>>,
    /// Bytes put on the air, to keep an eye on packet sizes.
    bytes_sent: usize,
}

impl Sim {
    fn cfg() -> NodeConfig {
        NodeConfig { policy: RelayPolicy { min_pow_bits: 8, ..RelayPolicy::default() }, ..NodeConfig::default() }
    }

    fn new(n: usize, edges: &[(usize, usize)]) -> Sim {
        let nodes = (0..n).map(|_| Node::new(Identity::generate(KeyKind::Human, T0), Self::cfg())).collect();
        let mut links: HashMap<usize, Vec<usize>> = HashMap::new();
        for &(a, b) in edges {
            links.entry(a).or_default().push(b);
            links.entry(b).or_default().push(a);
        }
        Sim { nodes, links, bytes_sent: 0 }
    }

    /// Floods a packet from `origin` until nobody relays any more.
    fn broadcast(&mut self, origin: usize, packet: Packet, now: u64) {
        let mut queue = VecDeque::new();
        for &n in &self.links[&origin] {
            queue.push_back((n, packet.clone()));
        }
        while let Some((to, pkt)) = queue.pop_front() {
            let bytes = pkt.encode().unwrap();
            self.bytes_sent += bytes.len();
            let decoded = Packet::decode(&bytes).unwrap();
            let out = self.nodes[to].receive(&decoded, now);
            if let Some(relay) = out.relay {
                for &n in &self.links[&to] {
                    queue.push_back((n, relay.clone()));
                }
            }
        }
    }

    /// Every phone shares its vouches with each neighbour, until nothing new
    /// is learned (what happens naturally as phones meet over a day).
    fn sync(&mut self, now: u64) {
        loop {
            let before: Vec<usize> = (0..self.nodes.len()).map(|i| self.nodes[i].trust.trusted_keys().count()).collect();
            for i in 0..self.nodes.len() {
                let pkts = self.nodes[i].sync_packets();
                for p in pkts {
                    self.broadcast(i, p, now);
                }
            }
            let after: Vec<usize> = (0..self.nodes.len()).map(|i| self.nodes[i].trust.trusted_keys().count()).collect();
            if before == after {
                break;
            }
        }
    }

    fn id(&self, i: usize) -> KeyId {
        self.nodes[i].id()
    }

    fn feed_len(&self, i: usize, include_unvouched: bool) -> usize {
        self.nodes[i].timeline(&TimelineFilter::default(), include_unvouched).len()
    }
}

const H: usize = 6; // honest h0..h5
const STRANGER: usize = 6;
const BOT: usize = 7;

fn town() -> Sim {
    let mut sim = Sim::new(8, &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (2, STRANGER), (3, BOT)]);
    // The meetup: organizers h0, h1 and everyone honest scan each other.
    for org in [0, 1] {
        for p in 0..H {
            if p == org {
                continue;
            }
            let them = sim.nodes[p].identity().public().clone();
            let pkt = sim.nodes[org].verify_in_person(&them, T0).unwrap();
            sim.broadcast(org, pkt, T0);
            let orgk = sim.nodes[org].identity().public().clone();
            let pkt = sim.nodes[p].verify_in_person(&orgk, T0).unwrap();
            sim.broadcast(p, pkt, T0);
        }
    }
    sim.sync(T0);
    sim
}

#[test]
fn everyone_honest_trusts_everyone_honest() {
    let sim = town();
    for viewer in 0..H {
        for subject in 0..H {
            let t = sim.nodes[viewer].trust.trust(&sim.id(subject));
            assert!(t.is_trusted(), "h{viewer} should trust h{subject}, got {t:?}");
        }
        assert_eq!(sim.nodes[viewer].trust.trust(&sim.id(STRANGER)), Trust::Unvouched);
        assert_eq!(sim.nodes[viewer].trust.trust(&sim.id(BOT)), Trust::Unvouched);
    }
}

#[test]
fn story_with_photo_crosses_the_whole_town() {
    let mut sim = town();
    let photo = MediaRef::for_bytes(&[7u8; 300_000], MediaKind::Image, None, None);
    let body = PostBody::story(
        "Paddled out to the point before sunrise. Fog sat on the water so thick I lost the shoreline \
         for a while and just listened. When it burned away, the whole lake went orange at once.",
    )
    .with_media(photo);
    let (id, pkt) = sim.nodes[5].publish(body, T0 + 60, DAY).unwrap();
    let size = pkt.encode().unwrap().len();
    assert!(size < 1_200, "a story packet should stay small for BLE, was {size} bytes");
    sim.broadcast(5, pkt, T0 + 60);

    for i in 0..H {
        let s = sim.nodes[i].store.get(&id).expect("everyone honest has it");
        assert_eq!(sim.feed_len(i, false), 1, "shows in h{i}'s main feed");
        if i < 5 {
            assert_eq!(s.hops as usize, 4 - i, "h{i} heard it after {} relays", 4 - i);
        }
    }
    // The stranger and bot are neighbours of honest relays, so they hear it too
    // (public posts are public); that's fine.
    assert!(sim.nodes[STRANGER].store.contains(&id));
}

#[test]
fn stranger_post_reaches_the_whole_town_without_pairing() {
    let mut sim = town();
    let (id, pkt) = sim.nodes[STRANGER].publish(PostBody::story("Hi, new here!"), T0 + 60, DAY).unwrap();
    sim.broadcast(STRANGER, pkt, T0 + 60);

    // The public timeline is open: nobody has vouched for the stranger, yet
    // every phone in town gets the post and shows it.
    for i in 0..6 {
        assert!(sim.nodes[i].store.contains(&id), "h{i} should have it");
        assert_eq!(sim.feed_len(i, true), 1, "on h{i}'s timeline");
        assert_eq!(sim.feed_len(i, false), 0, "but not under 'people I trust'");
    }
}

/// A script that ignores its own app's limit: it signs and mines posts
/// directly, as fast as it can. Other phones still apply the rule.
fn scripted(node: &Node, text: String, t: u64) -> Packet {
    let post = treeline_core::post::Post::create(node.identity(), PostBody::story(text), t, DAY, 8).unwrap();
    Packet { hops: 0, payload: Payload::Post(post) }
}

#[test]
fn bot_flood_is_capped_on_every_phone() {
    let mut sim = town();
    let mut accepted_by_h3 = 0;
    for n in 0..50 {
        let pkt = scripted(&sim.nodes[BOT], format!("BUY NOW #{n}"), T0 + 60 + n);
        let out = sim.nodes[3].receive(&pkt, T0 + 60 + n);
        if out.accepted {
            accepted_by_h3 += 1;
            if let Some(r) = out.relay {
                sim.broadcast(3, r, T0 + 60 + n);
            }
        } else {
            assert_eq!(out.rejected, Some(RejectReason::RateLimited));
        }
    }
    assert_eq!(accepted_by_h3, 7, "only 7 get in; then a 3-minute cooldown");
    // Public posts travel, but no phone in town ever holds more than the
    // burst: every phone runs the same per-author limit.
    // After the cooldown the bot gets 7 more, and no more than that.
    let later = T0 + 60 + 50 + 180;
    let mut second = 0;
    for n in 0..20 {
        let pkt = scripted(&sim.nodes[BOT], format!("AGAIN #{n}"), later + n);
        second += sim.nodes[3].receive(&pkt, later + n).accepted as usize;
    }
    assert_eq!(second, 7);
    for i in 0..H {
        assert!(sim.nodes[i].store.len() <= 14, "h{i} holds {}", sim.nodes[i].store.len());
        assert_eq!(sim.feed_len(i, false), 0, "never under 'people I trust'");
    }
}

#[test]
fn compromised_accounts_get_flagged_and_careless_vouchers_pay() {
    let mut sim = town();
    // h4's phone starts running a script.
    for n in 0..20 {
        let pkt = scripted(&sim.nodes[4], format!("spam {n}"), T0 + 60 + n);
        sim.broadcast(4, pkt, T0 + 60 + n);
    }
    // Rate limits cap it at the burst size on every phone.
    for i in [0, 1, 2, 3, 5] {
        assert_eq!(sim.nodes[i].store.len(), 7, "h{i} keeps at most 7");
    }

    // h2 (who only met the organizers h0 and h1) flags h4: its posts vanish.
    let (k3, k4, k5) = (sim.id(3), sim.id(4), sim.id(5));
    sim.nodes[2].flag(k4);
    assert_eq!(sim.nodes[2].store.len(), 0);
    assert_eq!(sim.nodes[2].trust.trust(&k4), Trust::Flagged);
    // The organizers vouched for h4, but one mistake is forgiven.
    assert!(sim.nodes[2].trust.trust(&k5).is_trusted());

    // Then h3 goes bad too. The organizers vouched for both: now their
    // vouches stop counting on h2's phone, and h5 drops to unvouched there.
    sim.nodes[2].flag(k3);
    assert_eq!(sim.nodes[2].trust.trust(&k5), Trust::Unvouched);
    assert_eq!(sim.nodes[2].trust.trust(&sim.id(0)), Trust::Verified, "organizers are still people h2 met");

    // Re-verifying h5 in person fixes it, as it should.
    let h5 = sim.nodes[5].identity().public().clone();
    sim.nodes[2].verify_in_person(&h5, T0 + 100).unwrap();
    assert_eq!(sim.nodes[2].trust.trust(&k5), Trust::Verified);
}

#[test]
fn sock_puppet_vouches_do_not_spread() {
    let mut sim = town();
    // The bot makes 5 fake people who all vouch for each other and for the bot.
    let puppets: Vec<Identity> = (0..5).map(|_| Identity::generate(KeyKind::Human, T0)).collect();
    let bot_pub = sim.nodes[BOT].identity().public().clone();
    let mut relayed = 0;
    for p in &puppets {
        let v = Vouch::create(p, &bot_pub, T0).unwrap();
        let out = sim.nodes[3].receive(&Packet { hops: 0, payload: Payload::Vouch(v) }, T0);
        assert!(out.accepted);
        relayed += out.relay.is_some() as usize;
    }
    assert_eq!(relayed, 0, "honest phones don't carry vouches from untrusted keys");
    assert_eq!(sim.nodes[3].trust.trust(&sim.id(BOT)), Trust::Unvouched);
}

#[test]
fn articles_and_voice_posts_and_filters() {
    let mut sim = town();
    let clip = MediaRef::for_bytes(&[1u8; 40_000], MediaKind::Audio, None, Some(42_000));
    let (_, a) = sim.nodes[1]
        .publish(PostBody::article("What the ice storm taught our block", "The power went at about two in the morning."), T0 + 10, 7 * DAY)
        .unwrap();
    sim.broadcast(1, a, T0 + 10);
    let (_, v) = sim.nodes[2].publish(PostBody::voice("Choir warming up", clip), T0 + 20, DAY).unwrap();
    sim.broadcast(2, v, T0 + 20);
    let (_, s) = sim.nodes[3].publish(PostBody::story("Snow's sticking on the bridge."), T0 + 30, DAY).unwrap();
    sim.broadcast(3, s, T0 + 30);

    let n = &sim.nodes[5];
    let all = n.timeline(&TimelineFilter::default(), false);
    let times: Vec<u64> = all.iter().map(|i| i.stored.post.created_at).collect();
    assert_eq!(times, vec![T0 + 30, T0 + 20, T0 + 10], "strictly newest first");

    let articles = n.timeline(&TimelineFilter { kind: Some(treeline_core::post::PostKind::Article), ..Default::default() }, false);
    assert_eq!(articles.len(), 1);

    // Everything melts: the story and voice post after a day, the article after a week.
    let mut node = sim.nodes.swap_remove(5);
    assert_eq!(node.tick(T0 + DAY + 31), 2);
    assert_eq!(node.tick(T0 + 7 * DAY + 11), 1);
    assert!(node.store.is_empty());
}

#[test]
fn bot_keys_cannot_join_public_life() {
    let bot = Identity::generate(KeyKind::Machine, T0);
    let mut node = Node::new(bot, Sim::cfg());
    assert!(node.publish(PostBody::story("hello humans"), T0, DAY).is_err());
}
