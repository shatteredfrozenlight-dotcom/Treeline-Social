//! A recorded Space, end to end: the host records over the mesh while they
//! and a listener they brought on stage take turns talking, then the host's
//! device turns it into a video. The video must be a normal MP4 that Shield
//! accepts, as long as the talk, with the sound in it.

use std::collections::HashMap;

use treeline_audio::codec::VoiceEncoder;
use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::NodeConfig;
use treeline_core::policy::RelayPolicy;
use treeline_net::link::TransportKind::Wlan;
use treeline_net::mem::MemAir;
use treeline_net::service::Service;
use treeline_shield::{Shield, Verdict};
use treeline_video::spacerec::{self, Look, Person};

const T0: u64 = 1_790_000_000_000;

fn device(air: &MemAir, i: u64) -> Service {
    let cfg = NodeConfig { policy: RelayPolicy { min_pow_bits: 6, ..RelayPolicy::default() }, ..NodeConfig::default() };
    let mut s = Service::new(Identity::generate(KeyKind::Human, T0 / 1000), cfg);
    s.add_transport(Box::new(air.transport(i, Wlan)));
    s
}

fn run(ds: &mut [Service], now: u64) {
    for _ in 0..6 {
        for d in ds.iter_mut() {
            d.tick_ms(now);
        }
    }
}

/// `ms` of a tone at `hz`, spoken by `who` into the Space starting at `now`.
fn talk(ds: &mut [Service], who: usize, hz: f32, ms: u64, now: &mut u64) {
    let mut enc = VoiceEncoder::new().unwrap();
    let mut n = 0u64;
    let start = *now;
    while n * 20 < ms {
        let mut batch = Vec::new();
        for _ in 0..2 {
            let pcm: Vec<i16> = (0..960)
                .map(|i| (((n * 960 + i) as f32 * hz * std::f32::consts::TAU / 48_000.0).sin() * 9_000.0) as i16)
                .collect();
            batch.push(enc.encode(&pcm).unwrap());
            n += 1;
        }
        ds[who].speak(batch, start + (n - 2) * 20).unwrap();
        *now = start + n * 20;
        run(ds, *now);
    }
}

#[test]
fn a_recorded_space_becomes_a_video_of_the_stage() {
    let air = MemAir::new();
    let mut ds = vec![device(&air, 0), device(&air, 1)];
    let p0 = ds[0].node().identity().public().clone();
    let p1 = ds[1].node().identity().public().clone();
    ds[0].node_mut().verify_in_person(&p1, T0 / 1000).unwrap();
    ds[1].node_mut().verify_in_person(&p0, T0 / 1000).unwrap();
    air.connect(0, 1, Wlan);
    let mut now = T0;
    run(&mut ds, now);

    let space = ds[0].start_space("Harbour update: ferry schedule", true, now).unwrap();
    now += 100;
    run(&mut ds, now);
    ds[1].join_space(&space, now).unwrap();
    now += 100;
    run(&mut ds, now);
    ds[1].raise_hand(now / 1000).unwrap();
    now += 100;
    run(&mut ds, now);
    let who1 = ds[1].node().id();
    ds[0].approve_speaker(&who1, now / 1000).unwrap();
    now += 100;
    run(&mut ds, now);
    assert!(ds[0].space_recording_ms().is_some(), "the host sees it's recording");

    // The host talks for 2 s.
    ds[0].request_floor(now / 1000).unwrap();
    now += 100;
    run(&mut ds, now);
    talk(&mut ds, 0, 440.0, 2_000, &mut now);
    ds[0].release_floor(now / 1000).unwrap();
    now += 500;
    run(&mut ds, now);

    // The speaker says they're OK with the recording, then talks for 2 s.
    ds[1].acknowledge_recording();
    ds[1].request_floor(now / 1000).unwrap();
    now += 100;
    run(&mut ds, now);
    assert!(ds[1].has_floor());
    talk(&mut ds, 1, 660.0, 2_000, &mut now);
    now += 300;
    run(&mut ds, now);

    // Recording off for a while: none of this is kept.
    ds[0].set_recording(false, now / 1000).unwrap();
    now += 100;
    run(&mut ds, now);
    talk(&mut ds, 1, 660.0, 1_000, &mut now);
    ds[0].end_space(now / 1000).unwrap();
    run(&mut ds, now + 100);

    assert!(ds[1].take_space_recording().is_none(), "listeners never get a recording");
    let tape = ds[0].take_space_recording().expect("the host has the recording");
    let len = tape.length_ms(now);
    assert!((4_000..6_500).contains(&len), "about 4.5 s of recording, off-time cut out: {len} ms");

    let mut people = HashMap::new();
    people.insert(ds[0].node().id(), Person { name: "Ana Reyes".into(), photo: None });
    people.insert(who1, Person { name: "Ben".into(), photo: Some(include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg").to_vec()) });
    let rec = spacerec::render(&tape, len, &people.clone(), Look::theme("autumn"), &mut |_| true).unwrap();
    assert!(rec.mp4.len() < 400_000, "small: {} bytes", rec.mp4.len());

    // A normal video that Shield accepts (so the host could share it).
    match Shield::new().check_outgoing("space.mp4", &rec.mp4) {
        Verdict::Clean(_) => {}
        Verdict::Blocked(r) => panic!("Shield refused the recording: {}", r.message()),
    }
    if let Ok(dir) = std::env::var("TREELINE_KEEP_RECORDING") {
        std::fs::write(format!("{dir}/space.mp4"), &rec.mp4).unwrap();
    }

    // The same tape through the app's background job: the video waits in the
    // private folder (owner-only) until the app has saved it somewhere the
    // person can see, then the private copy goes.
    use treeline_app::recordings::{self, RecordingJob};
    let dir = std::env::temp_dir().join(format!("tl-rec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let job = RecordingJob::start(&dir, tape, len, people, Look::theme("winter"), -8 * 3_600);
    let t = std::time::Instant::now();
    while job.is_running() && t.elapsed().as_secs() < 60 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(job.json()["state"], "made", "{}", job.json());
    let waiting = recordings::pending(&dir);
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].1, recordings::file_name("Harbour update: ferry schedule", T0 / 1000 - 8 * 3_600));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&waiting[0].0).unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert!(!recordings::saved(&dir, std::path::Path::new("/etc/hostname")), "only its own files");
    assert!(recordings::saved(&dir, &waiting[0].0));
    assert!(recordings::pending(&dir).is_empty());
}
