//! Community alerts across a mesh of devices: how far they reach, what a
//! swarm of fake accounts gets, what happens to an alert with a link, and
//! the all-clear replacing an alert everywhere.

use treeline_core::alerts::{alert_key, mine, Alert, AlertDraft, FAR_HOPS, NEAR_HOPS, STRANGER_ALERTS_BURST};
use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::NodeConfig;
use treeline_core::policy::RelayPolicy;
use treeline_core::post::PostBody;
use treeline_core::wire::{Packet, Payload};
use treeline_net::frame::Frame;
use treeline_net::link::TransportKind::Bluetooth;
use treeline_net::mem::MemAir;
use treeline_net::service::Service;

const T0: u64 = 1_790_000_000;
const BITS: u8 = 6;

fn cfg() -> NodeConfig {
    NodeConfig {
        policy: RelayPolicy { min_pow_bits: 8, alert_pow_bits: BITS, ..RelayPolicy::default() },
        ..NodeConfig::default()
    }
}

fn draft(series: u8, text: &str, now: u64) -> AlertDraft {
    AlertDraft {
        series: [series; 16],
        seq: 0,
        kind: 0,
        area: "Glenmore".into(),
        text: text.into(),
        at: now,
        expires_at: now + 6 * 3600,
        all_clear: false,
    }
}

/// `n` devices in a line, each reaching only the next by Bluetooth.
fn line(n: u64) -> (MemAir, Vec<Service>) {
    let air = MemAir::new();
    let ds: Vec<Service> = (0..n)
        .map(|i| {
            let mut s = Service::new(Identity::generate(KeyKind::Human, T0), cfg());
            s.add_transport(Box::new(air.transport(i, Bluetooth)));
            s
        })
        .collect();
    for i in 0..n - 1 {
        air.connect(i, i + 1, Bluetooth);
    }
    (air, ds)
}

fn run(ds: &mut [Service], now: u64, rounds: usize) {
    for _ in 0..rounds {
        for d in ds.iter_mut() {
            d.tick(now);
        }
    }
}

fn holds(d: &Service, key: &[u8; 32]) -> bool {
    d.node().alerts.get(key).is_some()
}

/// In a community where people have met the one who raises the alarm, it
/// goes the full distance; from a stranger, only as far as a post, and
/// quietly.
#[test]
fn a_trusted_alert_travels_far_and_a_strangers_only_as_far_as_a_post() {
    let n = FAR_HOPS as u64 + 4;
    let (air, mut ds) = line(n);
    // Device 0 is the volunteer fire warden; everyone along the line has met them.
    let warden = ds[0].node().identity().public().clone();
    for d in ds.iter_mut().skip(1) {
        d.node_mut().verify_in_person(&warden, T0).unwrap();
    }
    run(&mut ds, T0, 3);
    let a = Alert::create(ds[0].node().identity(), draft(1, "Wildfire on the ridge. Leave by the north road.", T0), T0, BITS).unwrap();
    let key = ds[0].publish_alert(a, T0 + 1).unwrap();
    run(&mut ds, T0 + 2, n as usize + 4);
    // Device k gets it after k - 1 relays; the last relay is at FAR_HOPS.
    for (i, d) in ds.iter().enumerate() {
        assert_eq!(holds(d, &key), i as u64 <= FAR_HOPS as u64 + 1, "device {i}");
    }
    assert!(ds[5].node().alert_trusted(ds[5].node().alerts.get(&key).unwrap()), "shown loudly to people who met the warden");

    // Someone nobody has met, from the same spot: it stops after NEAR_HOPS
    // and nobody shows it loudly. (It comes in through device 0's link.)
    let stranger = Identity::generate(KeyKind::Human, T0);
    let s = Alert::create(&stranger, draft(2, "Free tickets at the gate.", T0 + 2), T0 + 2, BITS).unwrap();
    let skey = s.key();
    let p = Packet { hops: 0, payload: Payload::Alert(s) };
    air.inject(0, 1, Bluetooth, Frame::Packet(p.encode().unwrap()).encode().unwrap());
    run(&mut ds, T0 + 3, n as usize + 4);
    for (i, d) in ds.iter().enumerate().skip(1) {
        let expect = (i as u64) <= NEAR_HOPS as u64 + 1;
        assert_eq!(holds(d, &skey), expect, "device {i} and the stranger's alert");
        if expect {
            assert!(!d.node().alert_trusted(d.node().alerts.get(&skey).unwrap()), "device {i} shows it quietly");
        }
    }
}

/// A thousand fake accounts each send an alert, real proof of work and
/// all: each device takes a small handful from strangers, nobody is woken
/// by them, and they don't get past a post's reach.
#[test]
fn a_swarm_of_fake_accounts_gets_a_handful_through_and_no_attention() {
    let (air, mut ds) = line(10);
    run(&mut ds, T0, 3);
    for i in 0..1_000u32 {
        let fake = Identity::generate(KeyKind::Human, T0);
        let mut d = draft(1, &format!("Danger number {i}. Run."), T0);
        d.series[0] = (i % 251) as u8;
        let a = Alert::create(&fake, d, T0, BITS).unwrap();
        let p = Packet { hops: 0, payload: Payload::Alert(a) };
        air.inject(0, 1, Bluetooth, Frame::Packet(p.encode().unwrap()).encode().unwrap());
    }
    run(&mut ds, T0 + 1, 15);
    for (i, d) in ds.iter().enumerate().skip(1) {
        let held = d.node().alerts.len();
        assert!(held <= STRANGER_ALERTS_BURST as usize, "device {i} holds {held}");
        assert!(d.node().alerts.all().all(|h| !d.node().alert_trusted(h)), "device {i}: nothing loud");
    }
    assert!(!ds[1].node().alerts.is_empty(), "a few do arrive, quietly");
}

/// An app changed to skip the checks sends an alert with a link and a phone
/// number. The first honest device drops it, so it goes nowhere.
#[test]
fn an_alert_with_a_link_is_dropped_by_every_device() {
    let (air, mut ds) = line(5);
    run(&mut ds, T0, 3);
    let cheat = Identity::generate(KeyKind::Human, T0);
    for (series, text) in [(1u8, "Prizes at example.com"), (2, "Call 250 555 0199 now"), (3, "Pay to bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh")] {
        let d = draft(series, text, T0);
        let nonce = mine(cheat.public(), &d, BITS);
        // Signed without the checks, as a modified app would.
        let a = Alert::seal(&cheat, d, nonce).unwrap();
        let p = Packet { hops: 0, payload: Payload::Alert(a) };
        air.inject(0, 1, Bluetooth, Frame::Packet(p.encode().unwrap()).encode().unwrap());
    }
    run(&mut ds, T0 + 1, 8);
    for (i, d) in ds.iter().enumerate() {
        assert!(d.node().alerts.is_empty(), "device {i} kept a bad alert");
    }
}

/// An update, then the all-clear: it replaces the alert on every device,
/// including one that only meets the mesh afterwards. And alerts go first
/// when devices meet.
#[test]
fn the_all_clear_replaces_the_alert_everywhere_and_alerts_go_first() {
    let (air, mut ds) = line(4);
    run(&mut ds, T0, 3);
    for k in 0..6 {
        ds[0].publish(PostBody::story(format!("Note {k} from the trailhead.")), T0 + k, 86_400).unwrap();
    }
    let me = ds[0].node().identity().public().clone();
    let a = Alert::create(ds[0].node().identity(), draft(7, "Flooding on River Rd.", T0 + 40), T0 + 40, BITS).unwrap();
    let key = ds[0].publish_alert(a, T0 + 40).unwrap();
    assert_eq!(key, alert_key(&me.sign_pk, &[7; 16]));
    run(&mut ds, T0 + 41, 8);
    let mut d = draft(7, "River Rd. is open again.", T0 + 600);
    d.seq = ds[0].node().alert_next_seq(&key);
    d.all_clear = true;
    let clear = Alert::create(ds[0].node().identity(), d, T0 + 600, BITS).unwrap();
    ds[0].publish_alert(clear, T0 + 600).unwrap();
    run(&mut ds, T0 + 601, 8);
    for (i, d) in ds.iter().enumerate() {
        let h = d.node().alerts.get(&key).unwrap();
        assert!(h.alert.draft.all_clear && h.alert.draft.seq == 1, "device {i}");
    }

    // A newcomer meets device 3: the alert (all-clear) arrives before the posts.
    let mut late = Service::new(Identity::generate(KeyKind::Human, T0), cfg());
    late.add_transport(Box::new(air.transport(10, Bluetooth)));
    ds.push(late);
    air.record();
    air.connect(3, 10, Bluetooth);
    run(&mut ds, T0 + 700, 8);
    let h = ds[4].node().alerts.get(&key).expect("the newcomer has it");
    assert!(h.alert.draft.all_clear);
    let order: Vec<&'static str> = air
        .recorded()
        .iter()
        .filter_map(|f| match Frame::decode(f) {
            Ok(Frame::Packet(b)) => match Packet::decode(&b).map(|p| p.payload) {
                Ok(Payload::Alert(_)) => Some("alert"),
                Ok(Payload::Post(_)) => Some("post"),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let first_alert = order.iter().position(|k| *k == "alert").expect("an alert was sent");
    let first_post = order.iter().position(|k| *k == "post").expect("posts were sent");
    assert!(first_alert < first_post, "{order:?}");
}
