//! Real phone-style videos through the whole path: shrink and rebuild on the
//! sender, then Shield's check, which every receiver runs too.

use std::io::Cursor;

use treeline_shield::mp4;
use treeline_shield::{BlockReason, Shield, Verdict};
use treeline_video::{prepare, PrepareError, Prepared};

const PHONE: &[u8] = include_bytes!("fixtures/phone.mp4"); // 1920x1080 High profile, B-frames, AAC stereo, GPS + camera tags
const PORTRAIT: &[u8] = include_bytes!("fixtures/portrait.mp4"); // 1280x720 pixels stored sideways
const SMALL: &[u8] = include_bytes!("fixtures/small480.mp4"); // 854x480, AAC mono
const LONG: &[u8] = include_bytes!("fixtures/long.mp4"); // 5:10
const HEVC: &[u8] = include_bytes!("fixtures/hevc.mp4");

fn run(b: &[u8]) -> Result<Prepared, PrepareError> {
    prepare(&mut Cursor::new(b), &mut |_| true)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn a_phone_video_is_shrunk_to_720p_rebuilt_and_stripped() {
    let mut seen = Vec::new();
    let p = prepare(&mut Cursor::new(PHONE), &mut |f| {
        seen.push(f);
        true
    })
    .unwrap();
    assert_eq!((p.width, p.height), (1280, 720));
    assert!((2_900..=3_100).contains(&p.duration_ms), "{} ms", p.duration_ms);
    assert!(seen.windows(2).all(|w| w[1] >= w[0]) && *seen.last().unwrap() == 1.0, "progress goes up to 100%");
    assert!(p.notes.iter().any(|n| n.contains("1920×1080")));
    assert!(p.notes.iter().any(|n| n.contains("Opus")), "{:?}", p.notes);

    // No location or camera tags survive.
    assert!(contains(PHONE, b"+49.2827") && contains(PHONE, b"SECRET-CAMERA-TAG"));
    assert!(!contains(&p.bytes, b"+49.2827") && !contains(&p.bytes, b"SECRET-CAMERA-TAG"));

    // The result is Treeline's format: baseline H.264 at 720p and Opus sound.
    let m = mp4::read(&mut Cursor::new(&p.bytes)).unwrap();
    assert_eq!(m.tracks.len(), 2);
    let v = m.tracks.iter().find(|t| t.is_video()).unwrap();
    let mp4::Codec::Avc(avcc) = &v.codec else { panic!() };
    assert_eq!(mp4::parse_avcc(avcc).unwrap().profile, 66);
    let fps = v.samples.len() as f64 / 3.0;
    assert!((28.0..=31.0).contains(&fps), "{fps} fps");
    let a = m.tracks.iter().find(|t| t.is_audio()).unwrap();
    assert!(matches!(a.codec, mp4::Codec::Opus(_)));
    assert_eq!(a.channels, 2);

    // Small enough for the mesh: about 1.5 Mbit/s.
    let mbps = p.bytes.len() as f64 * 8.0 / 3.0 / 1e6;
    assert!(mbps < 2.2, "{mbps:.2} Mbit/s");

    // Shield (sender and every receiver) accepts it, and rebuilding is stable.
    let Verdict::Clean(c) = Shield::new().check_outgoing("clip.mp4", &p.bytes) else { panic!("Shield refused a prepared video") };
    assert_eq!(c.media.kind, treeline_core::post::MediaKind::Video);
    assert_eq!(c.bytes, p.bytes, "rebuilding a clean video gives the same bytes");
    assert!(Shield::new().check_incoming(&c.media, &c.bytes).is_clean());
}

#[test]
fn portrait_video_comes_out_upright() {
    let p = run(PORTRAIT).unwrap();
    assert_eq!((p.width, p.height), (720, 1280), "stored sideways, shown upright");
    let m = mp4::read(&mut Cursor::new(&p.bytes)).unwrap();
    assert!(m.tracks[0].identity_matrix, "no rotation flag left: the pixels are turned");
}

#[test]
fn small_videos_keep_their_size_and_mono_sound() {
    let p = run(SMALL).unwrap();
    assert_eq!((p.width, p.height), (854, 480));
    let m = mp4::read(&mut Cursor::new(&p.bytes)).unwrap();
    let a = m.tracks.iter().find(|t| t.is_audio()).unwrap();
    assert_eq!(a.channels, 1);
    // 24 fps stays 24 fps.
    let v = m.tracks.iter().find(|t| t.is_video()).unwrap();
    assert!((46..=50).contains(&v.samples.len()), "{} frames", v.samples.len());
}

#[test]
fn over_five_minutes_is_refused_not_cut() {
    assert_eq!(run(LONG).unwrap_err(), PrepareError::TooLong { seconds: 310 });
}

#[test]
fn hevc_gets_a_clear_message() {
    assert_eq!(run(HEVC).unwrap_err(), PrepareError::Hevc);
    assert_eq!(Shield::new().check_outgoing("a.mp4", HEVC).blocked(), Some(&BlockReason::VideoHevc));
}

#[test]
fn cancelling_stops_the_work() {
    let mut calls = 0;
    let r = prepare(&mut Cursor::new(PHONE), &mut |_| {
        calls += 1;
        calls < 3
    });
    assert_eq!(r.unwrap_err(), PrepareError::Cancelled);
}

// ---------- What Shield refuses ----------

fn prepared() -> Vec<u8> {
    run(SMALL).unwrap().bytes
}

#[test]
fn shield_refuses_videos_it_did_not_prepare() {
    // A raw phone file (High profile, 1080p, AAC, tags) is not sent as-is.
    let v = Shield::new().check_outgoing("clip.mp4", PHONE);
    assert!(matches!(v.blocked(), Some(BlockReason::VideoNotPrepared(_)) | Some(BlockReason::VideoTooBig { .. })), "{v:?}");
}

#[test]
fn shield_drops_anything_hidden_around_the_frames() {
    let good = prepared();
    // Extra bytes after the file.
    let mut tail = good.clone();
    tail.extend(b"<?php system($_GET['c']); ?>");
    assert!(!Shield::new().check_outgoing("a.mp4", &tail).is_clean());
    // An extra top-level section.
    let mut extra = good.clone();
    extra.extend(&(16u32).to_be_bytes());
    extra.extend(b"uuid");
    extra.extend(b"hidden!!");
    assert!(!Shield::new().check_outgoing("a.mp4", &extra).is_clean());
    // A "free" section with junk: allowed by the format, dropped by the rebuild.
    let mut free = good.clone();
    free.extend(&(28u32).to_be_bytes());
    free.extend(b"free");
    free.extend(b"HIDDEN-PAYLOAD-123");
    free.extend([0u8; 2]);
    let Verdict::Clean(c) = Shield::new().check_outgoing("a.mp4", &free) else { panic!() };
    assert!(!contains(&c.bytes, b"HIDDEN-PAYLOAD"));
    assert_eq!(c.bytes, good);
}

#[test]
fn shield_refuses_frames_carrying_other_data() {
    let good = prepared();
    let m = mp4::read(&mut Cursor::new(&good)).unwrap();
    let v = m.tracks.iter().find(|t| t.is_video()).unwrap();
    // Change the first frame's first NAL unit into a parameter set (type 7):
    // only pictures are allowed inside frames.
    let s = v.samples[0];
    let mut bad = good.clone();
    let hdr = s.offset as usize + 4;
    bad[hdr] = (bad[hdr] & 0xe0) | 7;
    assert!(!Shield::new().check_outgoing("a.mp4", &bad).is_clean());
    // A frame length pointing past its frame.
    let mut bad = good.clone();
    bad[s.offset as usize..s.offset as usize + 4].copy_from_slice(&(s.size * 2).to_be_bytes());
    assert!(!Shield::new().check_outgoing("a.mp4", &bad).is_clean());
}

#[test]
fn rebuilt_names_and_disguises() {
    let good = prepared();
    assert!(matches!(Shield::new().check_outgoing("clip.exe", &good).blocked(), Some(BlockReason::Name(_))));
    assert!(Shield::new().check_outgoing("clip.mov", &good).is_clean());
}
