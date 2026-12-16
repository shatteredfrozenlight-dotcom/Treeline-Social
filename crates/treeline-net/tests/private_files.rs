//! Photos and voice notes in DMs and group chats: they travel inside the
//! conversation's encryption, as sealed mail, so they cross phones that
//! can't read them (and reach people who weren't around yet), and nobody
//! can fetch them by hash.

use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::NodeConfig;
use treeline_core::policy::RelayPolicy;
use treeline_net::frame::Frame;
use treeline_net::link::TransportKind::{Bluetooth, WifiDirect};
use treeline_net::mem::MemAir;
use treeline_net::service::{Activity, Service};

const T0: u64 = 1_790_000_000;
const JPEG: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg");
const VOICE: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/voice.opus");

fn town(n: usize) -> (MemAir, Vec<Service>) {
    let air = MemAir::new();
    let cfg = NodeConfig { policy: RelayPolicy { min_pow_bits: 6, ..RelayPolicy::default() }, ..NodeConfig::default() };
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
    for _ in 0..12 {
        for (i, d) in ds.iter_mut().enumerate() {
            all[i].extend(d.tick(now));
        }
    }
    all
}

fn files(a: &[Activity]) -> Vec<(Vec<u8>, Option<[u8; 16]>)> {
    a.iter()
        .filter_map(|x| match x {
            Activity::PrivateMedia { bytes, group, .. } => Some((bytes.clone(), *group)),
            _ => None,
        })
        .collect()
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn a_dm_photo_crosses_a_phone_that_cannot_see_it() {
    // A —Bluetooth— B —Wi-Fi Direct— C, and B records everything it hears.
    let (air, mut ds) = town(3);
    befriend(&mut ds, 0, 2);
    air.connect(0, 1, Bluetooth);
    air.connect(1, 2, WifiDirect);
    run(&mut ds, T0);
    air.record();

    let (photo, bytes) = ds[0].attach_private("lake.jpg", JPEG).unwrap();
    assert!(!ds[0].has_media(&photo.hash), "not in the public store");
    let c = ds[2].node().id();
    ds[0].send_dm_with_files(&c, "Sunset from the dock", &[(photo.clone(), bytes.clone())], T0 + 1).unwrap();
    let a = run(&mut ds, T0 + 2);

    let got = files(&a[2]);
    assert_eq!(got.len(), 1, "C got the photo");
    assert_eq!(got[0].0, bytes, "exactly as sent");
    assert!(files(&a[1]).is_empty(), "B got nothing it can open");
    assert!(!ds[1].has_media(&photo.hash) && !ds[2].has_media(&photo.hash), "never in anyone's public store");

    // What B carried was sealed: no recognisable piece of the photo in any frame.
    let probe = &bytes[bytes.len() / 2..bytes.len() / 2 + 64];
    assert!(air.recorded().iter().all(|f| !contains(f, probe)), "the photo crossed the air sealed");

    // And asking for it by hash gets nothing back from anyone.
    let before = air.recorded().len();
    for n in ds[1].neighbors() {
        ds[1].send_frame(&n, &Frame::MediaWant { hash: photo.hash }).ok();
    }
    run(&mut ds, T0 + 3);
    assert!(
        air.recorded()[before..].iter().all(|f| !matches!(Frame::decode(f), Ok(Frame::MediaChunk { hash, .. }) if hash == photo.hash)),
        "nobody serves a private file"
    );
}

#[test]
fn a_voice_note_reaches_a_group_member_who_arrives_later() {
    let (air, mut ds) = town(4);
    for (x, y) in [(0, 2), (0, 3), (2, 3)] {
        befriend(&mut ds, x, y);
    }
    air.connect(0, 1, Bluetooth);
    run(&mut ds, T0);
    let members = [ds[2].node().id(), ds[3].node().id()];
    let g = ds[0].create_group("Cabin", &members, false, T0).unwrap();
    run(&mut ds, T0 + 1);

    let (note, bytes) = ds[0].attach_private("voice-note.opus", VOICE).unwrap();
    ds[0].send_group_with_files(&g, "", &[(note, bytes.clone())], T0 + 2).unwrap();
    run(&mut ds, T0 + 3);
    air.disconnect(0, 1, Bluetooth); // Ana leaves; Ben carries the sealed mail

    // Cal and Dee come by an hour later.
    air.connect(1, 2, WifiDirect);
    air.connect(1, 3, Bluetooth);
    let a = run(&mut ds, T0 + 3_600);
    assert_eq!(files(&a[2]), vec![(bytes.clone(), Some(g))]);
    assert_eq!(files(&a[3]), vec![(bytes, Some(g))]);
    assert!(files(&a[1]).is_empty());
}

#[test]
fn too_big_or_tampered_files_are_refused() {
    let (_air, mut ds) = town(2);
    befriend(&mut ds, 0, 1);
    let to = ds[1].node().id();
    let (mut m, bytes) = ds[0].attach_private("lake.jpg", JPEG).unwrap();
    // Bytes that don't match their name can't be sent.
    let mut other = bytes.clone();
    other[100] ^= 1;
    assert!(ds[0].send_dm_with_files(&to, "", &[(m.clone(), other)], T0).is_err());
    // Nor more than 3 MB together.
    m.size = 4 * 1024 * 1024;
    let big = vec![0u8; 4 * 1024 * 1024];
    assert!(ds[0].send_dm_with_files(&to, "", &[(m, big)], T0).is_err());
}
