//! Spaces over a simulated mesh, with real Opus voice audio.

use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::NodeConfig;
use treeline_core::policy::RelayPolicy;
use treeline_net::link::TransportKind::{self, Bluetooth, WifiDirect, Wlan};
use treeline_net::mem::MemAir;
use treeline_net::service::{Activity, Service};
use treeline_spaces::SpaceError;
use treeline_spaces::jitter::Playout;

const T0_MS: u64 = 1_790_000_000_000;
const VOICE: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/voice.opus");

fn opus_packets() -> Vec<Vec<u8>> {
    let (mut pos, mut packets, mut cur) = (0, Vec::new(), Vec::new());
    while pos + 27 <= VOICE.len() {
        let nseg = VOICE[pos + 26] as usize;
        let mut off = pos + 27 + nseg;
        for &l in &VOICE[pos + 27..pos + 27 + nseg] {
            cur.extend_from_slice(&VOICE[off..off + l as usize]);
            off += l as usize;
            if l < 255 {
                packets.push(std::mem::take(&mut cur));
            }
        }
        pos = off;
    }
    packets.split_off(2)
}

struct Town {
    air: MemAir,
    d: Vec<Service>,
}

impl Town {
    fn new(n: usize) -> Town {
        let air = MemAir::new();
        let cfg = NodeConfig {
            policy: RelayPolicy {
                min_pow_bits: 6,
                ..RelayPolicy::default()
            },
            ..NodeConfig::default()
        };
        let mut d: Vec<Service> = (0..n)
            .map(|i| {
                let mut s = Service::new(Identity::generate(KeyKind::Human, T0_MS / 1_000), cfg);
                for k in [Bluetooth, WifiDirect, Wlan] {
                    s.add_transport(Box::new(air.transport(i as u64, k)));
                }
                s
            })
            .collect();
        let pubs: Vec<_> = d
            .iter()
            .map(|s| s.node().identity().public().clone())
            .collect();
        for (i, s) in d.iter_mut().enumerate() {
            for (j, p) in pubs.iter().enumerate() {
                if i != j {
                    s.node_mut().verify_in_person(p, T0_MS / 1_000).unwrap();
                }
            }
        }
        Town { air, d }
    }

    fn link(&self, a: usize, b: usize, k: TransportKind) {
        self.air.connect(a as u64, b as u64, k);
    }

    fn run(&mut self, now_ms: u64) -> Vec<Vec<Activity>> {
        let mut all = vec![Vec::new(); self.d.len()];
        for _ in 0..8 {
            for (i, s) in self.d.iter_mut().enumerate() {
                all[i].extend(s.tick_ms(now_ms));
            }
        }
        all
    }

    fn id(&self, i: usize) -> [u8; 32] {
        self.d[i].node().id()
    }
}

fn joined_depth(a: &[Activity]) -> Option<u8> {
    a.iter().find_map(|x| match x {
        Activity::SpaceJoined { depth, .. } => Some(*depth),
        _ => None,
    })
}

#[test]
fn find_join_raise_hand_speak_and_hear_real_audio_through_a_relay() {
    // host 0 —WLAN— 1 —Wi-Fi Direct— 2 —Bluetooth— 3
    let mut t = Town::new(4);
    t.link(0, 1, Wlan);
    t.link(1, 2, WifiDirect);
    t.link(2, 3, Bluetooth);
    let mut now = T0_MS;
    t.run(now);

    let space = t.d[0]
        .start_space("Community garden: spring planning", false, now)
        .unwrap();
    now += 100;
    let act = t.run(now);
    for i in [1, 2, 3] {
        assert!(
            act[i]
                .iter()
                .any(|a| matches!(a, Activity::SpaceFound { id, .. } if *id == space)),
            "device {i} found it"
        );
    }
    let near3 = t.d[3].spaces_nearby(now / 1_000);
    assert!(
        near3[0].in_reach && near3[0].bluetooth_only,
        "Bluetooth-only: close enough, flagged as Bluetooth"
    );
    let near2 = t.d[2].spaces_nearby(now / 1_000);
    assert!(near2[0].in_reach && !near2[0].bluetooth_only);

    // 1 joins through the host, 2 through 1, and 3, right next to 2 but
    // only over Bluetooth, through 2.
    t.d[1].join_space(&space, now).unwrap();
    now += 100;
    let a = t.run(now);
    assert_eq!(joined_depth(&a[1]), Some(1));
    t.d[2].join_space(&space, now).unwrap();
    t.d[3].join_space(&space, now).unwrap();
    now += 100;
    let a = t.run(now);
    assert_eq!(joined_depth(&a[2]), Some(2), "2 listens through 1");
    // 3 asked while 2 was still joining; it asks again a few seconds later.
    now += 3_100;
    let a3 = t.run(now);
    assert_eq!(
        joined_depth(&a3[3]),
        Some(3),
        "3 listens through 2, over Bluetooth"
    );
    assert!(t.d[3].space_over_bluetooth());
    assert!(!t.d[2].space_over_bluetooth());

    // 2 raises a hand; it travels up to the host, who approves.
    t.d[2].raise_hand(now / 1_000).unwrap();
    now += 100;
    let a = t.run(now);
    let who2 = t.id(2);
    assert!(
        a[0].iter()
            .any(|x| matches!(x, Activity::HandRaised { who, vouched: true, .. } if *who == who2))
    );
    assert!(
        t.d[2].speak(vec![vec![0xf8, 0]], now).is_err(),
        "not before approval"
    );
    t.d[0].approve_speaker(&who2, now / 1_000).unwrap();
    now += 100;
    let a = t.run(now);
    assert!(
        a[2].iter()
            .any(|x| matches!(x, Activity::SpaceChanged { change, .. } if change.became_speaker))
    );
    assert_eq!(
        t.d[1].space_state().unwrap().speakers.len(),
        2,
        "the relay has the new stage too"
    );

    // One voice at a time. The host opens their mic first; 2 asks too and,
    // two hops away, is put in line. Its audio can't go out yet.
    t.d[0].request_floor(now / 1_000).unwrap();
    t.d[2].request_floor(now / 1_000).unwrap();
    now += 100;
    t.run(now);
    assert_eq!(t.d[2].space_floor(), Some(t.id(0)));
    assert_eq!(t.d[2].place_in_line(), Some(0));
    assert_eq!(
        t.d[2].speak(vec![vec![0xf8, 0]], now).unwrap_err(),
        SpaceError::NotYourTurn
    );
    // The host closes their mic: the floor travels down to 2.
    t.d[0].release_floor(now / 1_000).unwrap();
    now += 100;
    let a = t.run(now);
    assert!(
        a[2].iter()
            .any(|x| matches!(x, Activity::SpaceChanged { change, .. } if change.got_floor)),
        "2's turn"
    );
    assert!(t.d[2].has_floor());
    assert_eq!(
        t.d[0].speak(vec![vec![0xf8, 0]], now).unwrap_err(),
        SpaceError::NotYourTurn,
        "the host can't talk over 2"
    );

    // 2 speaks 3 s of real voice. The host hears it through 1, unchanged.
    let source = opus_packets();
    let mut heard_host = Vec::new();
    let mut heard_relay = 0;
    let mut heard_bluetooth = 0;
    for f in &source {
        t.d[2].speak(vec![f.clone()], now).unwrap();
        t.run(now + 10);
        heard_host.extend(t.d[0].space_playout(now + 10));
        heard_relay += t.d[1].space_playout(now + 10).len();
        heard_bluetooth += t.d[3].space_playout(now + 10).len();
        now += 20;
    }
    now += 1_000;
    heard_host.extend(t.d[0].space_playout(now));
    heard_relay += t.d[1].space_playout(now).len();
    heard_bluetooth += t.d[3].space_playout(now).len();
    let frames: Vec<Vec<u8>> = heard_host
        .into_iter()
        .map(|(_, p)| match p {
            Playout::Frame(f) => f,
            Playout::Lost => panic!("lost a frame"),
        })
        .collect();
    assert_eq!(frames, source, "host played every frame, in order");
    assert_eq!(
        heard_relay,
        source.len(),
        "the relay listener heard it all too"
    );
    assert!(
        heard_bluetooth > 0,
        "and so did 3, next to the speaker over Bluetooth"
    );

    // A reaction from 1 reaches the host.
    t.d[1].react(1, now / 1_000).unwrap();
    let a = t.run(now + 10);
    assert!(
        a[0].iter()
            .any(|x| matches!(x, Activity::SpaceReaction { emoji: "🌱", .. }))
    );
}

#[test]
fn listeners_stay_within_three_hops_of_the_host() {
    // 0 — 1 — 2 — 3 — 4, all WLAN.
    let mut t = Town::new(5);
    for i in 0..4 {
        t.link(i, i + 1, Wlan);
    }
    let mut now = T0_MS;
    t.run(now);
    let space = t.d[0].start_space("Chain test", false, now).unwrap();
    now += 100;
    t.run(now);
    let mut depths = vec![];
    for i in 1..5 {
        t.d[i].join_space(&space, now).unwrap();
        now += 100;
        let a = t.run(now);
        depths.push(joined_depth(&a[i]));
    }
    assert_eq!(depths, vec![Some(1), Some(2), Some(3), None]);
}

#[test]
fn a_listener_whose_relay_walks_away_finds_another_way_in() {
    // host 0; 1 and 2 near the host; 3 near both 1 and 2.
    let mut t = Town::new(4);
    t.link(0, 1, Wlan);
    t.link(0, 2, Wlan);
    t.link(1, 3, WifiDirect);
    t.link(2, 3, WifiDirect);
    let mut now = T0_MS;
    t.run(now);
    let space = t.d[0].start_space("Healing test", false, now).unwrap();
    now += 100;
    t.run(now);
    for i in [1, 2] {
        t.d[i].join_space(&space, now).unwrap();
    }
    now += 100;
    t.run(now);
    t.d[3].join_space(&space, now).unwrap();
    now += 100;
    assert_eq!(joined_depth(&t.run(now)[3]), Some(2));

    // Both relays walk off one at a time; each time 3 must find the other.
    for gone in [1, 2] {
        t.air.disconnect(gone, 3, WifiDirect);
        now += 100;
        t.run(now);
        now += 4_000; // the rejoin timer
        t.run(now);
        if gone == 1 {
            assert_eq!(t.d[3].space_depth(), Some(2), "found the other relay");
            // And audio from the host really reaches it now.
            let f = opus_packets()[0].clone();
            t.d[0].request_floor(now / 1_000).unwrap();
            t.d[0].speak(vec![f.clone()], now).unwrap();
            t.run(now + 10);
            let heard = t.d[3].space_playout(now + 1_000);
            assert_eq!(heard.len(), 1, "audio flows after healing");
            assert!(matches!(&heard[0].1, Playout::Frame(x) if *x == f));
        } else {
            assert_eq!(t.d[3].space_depth(), None, "no way in left: still looking");
        }
    }
    assert_eq!(t.d[3].in_space(), Some(space));
}

#[test]
fn recording_is_announced_and_needs_each_speakers_ok() {
    let mut t = Town::new(2);
    t.link(0, 1, Wlan);
    let mut now = T0_MS;
    t.run(now);
    let space = t.d[0].start_space("Recorded talk", false, now).unwrap();
    now += 100;
    t.run(now);
    t.d[1].join_space(&space, now).unwrap();
    now += 100;
    t.run(now);
    t.d[1].raise_hand(now / 1_000).unwrap();
    t.run(now + 10);
    let who = t.id(1);
    t.d[0].approve_speaker(&who, now / 1_000).unwrap();
    t.run(now + 20);
    t.d[1].request_floor(now / 1_000).unwrap();
    t.run(now + 25);
    assert!(
        t.d[1]
            .speak(vec![opus_packets()[0].clone()], now + 30)
            .is_ok()
    );

    t.d[0].set_recording(true, now / 1_000).unwrap();
    let a = t.run(now + 40);
    assert!(
        a[1].iter().any(
            |x| matches!(x, Activity::SpaceChanged { change, .. } if change.recording_started)
        )
    );
    assert_eq!(
        t.d[1]
            .speak(vec![opus_packets()[1].clone()], now + 50)
            .unwrap_err(),
        SpaceError::RecordingNotAcknowledged
    );
    t.d[1].acknowledge_recording();
    assert!(
        t.d[1]
            .speak(vec![opus_packets()[1].clone()], now + 60)
            .is_ok()
    );

    // The next re-announcement carries the recording flag for the Voices tab.
    t.run(now + 31_000);
    let seen = t.d[1].spaces_nearby((now + 31_000) / 1_000);
    assert!(seen.iter().any(|s| s.id == space && s.recording));
}

#[test]
fn ending_the_space_reaches_every_listener() {
    let mut t = Town::new(3);
    t.link(0, 1, Wlan);
    t.link(1, 2, WifiDirect);
    let mut now = T0_MS;
    t.run(now);
    let space = t.d[0].start_space("Short one", false, now).unwrap();
    now += 100;
    t.run(now);
    t.d[1].join_space(&space, now).unwrap();
    now += 100;
    t.run(now);
    t.d[2].join_space(&space, now).unwrap();
    now += 100;
    t.run(now);
    t.d[0].end_space(now / 1_000).unwrap();
    let a = t.run(now + 100);
    for i in [1, 2] {
        let told = a[i]
            .iter()
            .filter(|x| matches!(x, Activity::SpaceEnded { .. }))
            .count();
        assert_eq!(told, 1, "device {i} told exactly once");
        assert_eq!(t.d[i].in_space(), None);
    }
}

fn comments(a: &[Activity]) -> Vec<String> {
    a.iter()
        .filter_map(|x| match x {
            Activity::SpaceComment { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// Comments travel through the whole Space (host and every listener, relays
/// included), only while the host has them on.
#[test]
fn audience_comments_reach_everyone_and_the_host_can_turn_them_off() {
    // host 0 —WLAN— 1 —Wi-Fi Direct— 2
    let mut t = Town::new(3);
    t.link(0, 1, Wlan);
    t.link(1, 2, WifiDirect);
    let mut now = T0_MS;
    t.run(now);
    let space = t.d[0].start_space("Trail stewardship Q&A", false, now).unwrap();
    now += 100;
    t.run(now);
    t.d[1].join_space(&space, now).unwrap();
    now += 100;
    t.run(now);
    t.d[2].join_space(&space, now).unwrap();
    now += 100;
    t.run(now);
    assert!(t.d[2].space_comments_on(), "on by default");

    // A listener two hops down comments: the relay and the host see it.
    t.d[2].comment("Is the north loop open yet?", now / 1_000).unwrap();
    now += 100;
    let a = t.run(now);
    assert_eq!(comments(&a[0]), vec!["Is the north loop open yet?"]);
    assert_eq!(comments(&a[1]), vec!["Is the north loop open yet?"]);
    assert!(comments(&a[2]).is_empty(), "your own isn't echoed back");

    // The host answers in the comments: everyone sees it.
    t.d[0].comment("Opens Saturday!", now / 1_000).unwrap();
    now += 100;
    let a = t.run(now);
    assert_eq!(comments(&a[1]), vec!["Opens Saturday!"]);
    assert_eq!(comments(&a[2]), vec!["Opens Saturday!"]);

    // One comment every few seconds per person.
    assert!(t.d[2].comment("again", now / 1_000).is_err());

    // The host turns comments off: nobody can post, and relays drop any
    // that were already on the way.
    now += 5_000;
    t.d[0].set_comments(false, now / 1_000).unwrap();
    now += 100;
    t.run(now);
    assert!(!t.d[2].space_comments_on());
    assert!(t.d[2].comment("hello?", now / 1_000).is_err());

    // Back on.
    t.d[0].set_comments(true, now / 1_000).unwrap();
    now += 100;
    t.run(now);
    t.d[1].comment("Thanks for doing this", now / 1_000).unwrap();
    now += 100;
    let a = t.run(now);
    assert_eq!(comments(&a[2]), vec!["Thanks for doing this"]);
    assert!(t.d[1].comment("   ", now / 1_000).is_err(), "nothing to say");
    assert!(t.d[1].comment(&"x".repeat(281), now / 1_000 + 10).is_err(), "too long");
}
