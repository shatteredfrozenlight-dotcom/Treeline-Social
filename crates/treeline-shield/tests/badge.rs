//! Picture badges: checked like any photo, made small and square, and
//! accepted by the receiver's own check.

use std::io::Cursor;

use image::{ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
use treeline_core::post::MediaKind;
use treeline_core::profile::PHOTO_MAX_BYTES;
use treeline_shield::{BlockReason, Shield, Verdict};

const JPEG: &[u8] = include_bytes!("fixtures/plain.jpg");

fn png(img: image::DynamicImage) -> Vec<u8> {
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).unwrap();
    out
}

fn clean(v: Verdict) -> treeline_shield::CleanFile {
    match v {
        Verdict::Clean(f) => f,
        Verdict::Blocked(r) => panic!("blocked: {}", r.message()),
    }
}

#[test]
fn a_photo_becomes_a_small_square_badge_the_receiver_accepts() {
    let s = Shield::new();
    let f = clean(s.make_badge_photo("me.jpg", JPEG));
    assert_eq!(f.media.kind, MediaKind::Image);
    assert!(f.media.size <= PHOTO_MAX_BYTES);
    assert!(f.media.name.is_none());
    let img = image::load_from_memory(&f.bytes).unwrap();
    assert_eq!((img.width(), img.height()), (128, 128));
    // The receiver's own check passes, and catches tampering.
    assert!(s.check_incoming(&f.media, &f.bytes).is_clean());
    let mut bad = f.bytes.clone();
    bad[100] ^= 1;
    assert!(!s.check_incoming(&f.media, &bad).is_clean());
}

#[test]
fn a_big_busy_photo_still_fits() {
    // Noise compresses badly: forces the JPEG quality down until it fits.
    let mut seed = 1u32;
    let img = RgbImage::from_fn(3000, 2000, |_, _| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Rgb([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8])
    });
    let f = clean(Shield::new().make_badge_photo("noise.png", &png(img.into())));
    assert!(f.media.size <= PHOTO_MAX_BYTES, "{} bytes", f.media.size);
    let out = image::load_from_memory(&f.bytes).unwrap();
    assert_eq!((out.width(), out.height()), (128, 128));
}

#[test]
fn a_see_through_logo_keeps_its_transparency() {
    let img = RgbaImage::from_fn(400, 400, |x, y| {
        let d = ((x as i32 - 200).pow(2) + (y as i32 - 200).pow(2)) as f32;
        if d < 150.0 * 150.0 { Rgba([200, 40, 40, 255]) } else { Rgba([0, 0, 0, 0]) }
    });
    let f = clean(Shield::new().make_badge_photo("logo.png", &png(img.into())));
    let out = image::load_from_memory(&f.bytes).unwrap();
    assert!(out.color().has_alpha());
}

#[test]
fn things_that_are_not_pictures_are_refused() {
    let s = Shield::new();
    let mut exe = b"MZ\x90\x00".to_vec();
    exe.extend(vec![0u8; 400]);
    assert!(matches!(s.make_badge_photo("cat.jpg", &exe), Verdict::Blocked(BlockReason::DangerousType(_))));
    assert!(matches!(s.make_badge_photo("notes.txt", b"just some words here"), Verdict::Blocked(BlockReason::NotAPhoto)));
    // Anything glued on after a photo is refused or, at the least, never
    // survives: the badge is drawn fresh from the pixels.
    let mut glued = JPEG.to_vec();
    glued.extend(b"PK\x03\x04hidden-payload");
    glued.extend(vec![0u8; 200]);
    if let Verdict::Clean(f) = s.make_badge_photo("me.jpg", &glued) {
        assert!(!f.bytes.windows(14).any(|w| w == b"hidden-payload"));
    }
}
