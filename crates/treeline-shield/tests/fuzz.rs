//! Throws thousands of broken and hostile files at the shield. It must say
//! "blocked" or "clean" every time; it must never crash. A crash here would
//! be a way for a stranger to knock someone's app over with one post.

use image::{ImageBuffer, ImageFormat, Rgb};
use treeline_shield::Shield;

const JPEG: &[u8] = include_bytes!("fixtures/plain.jpg");
const OPUS: &[u8] = include_bytes!("fixtures/voice.opus");

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn png() -> Vec<u8> {
    let img = ImageBuffer::from_fn(24, 16, |x, y| Rgb([x as u8 * 9, y as u8 * 13, 77]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img).write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A tiny MP4 skeleton: ftyp + moov(trak(tkhd)) + mdat. Mutations of it reach
/// deep into the box parser.
fn mp4_skeleton() -> Vec<u8> {
    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }
    let mut tkhd = vec![0u8; 84];
    tkhd[12..16].copy_from_slice(&1u32.to_be_bytes());
    let trak = boxed(b"trak", &boxed(b"tkhd", &tkhd));
    let mut f = boxed(b"ftyp", b"isom\0\0\0\0isomavc1");
    f.extend(boxed(b"moov", &trak));
    f.extend(boxed(b"mdat", &[0u8; 64]));
    f
}

fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut v = seed.to_vec();
    for _ in 0..1 + rng.below(8) {
        if v.is_empty() {
            v.push(0);
        }
        let i = rng.below(v.len());
        match rng.below(6) {
            0 => v[i] = rng.next() as u8,
            1 => v[i] ^= 1 << rng.below(8),
            2 => v.truncate(i),
            3 => {
                // Big-endian length fields set to extremes.
                let x = [0xff, 0xff, 0xff, 0xff, 0, 0, 0, 1];
                let k = rng.below(4);
                for (j, b) in x[k..k + 4].iter().enumerate() {
                    if i + j < v.len() {
                        v[i + j] = *b;
                    }
                }
            }
            4 => {
                let n = rng.below(64);
                let chunk: Vec<u8> = v[i..(i + n).min(v.len())].to_vec();
                v.splice(i..i, chunk);
            }
            _ => v.insert(i, rng.next() as u8),
        }
    }
    v
}

#[test]
fn shield_never_panics_on_broken_files() {
    let s = Shield::new();
    let png = png();
    let mp4 = mp4_skeleton();
    let seeds: [(&str, &[u8]); 4] = [("a.jpg", JPEG), ("a.png", &png), ("a.opus", OPUS), ("a.mp4", &mp4)];
    let mut rng = Rng(0x7ee1_1e5e_ed00_0001);
    for round in 0..1500 {
        for (name, seed) in seeds {
            let bytes = mutate(&mut rng, seed);
            let _ = s.check_outgoing(name, &bytes);
            if round % 3 == 0 {
                let _ = s.make_badge_photo(name, &bytes);
            }
        }
    }
    // Pure noise, under every name.
    for _ in 0..300 {
        let n = rng.below(4096);
        let bytes: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
        for name in ["x.jpg", "x.png", "x.webp", "x.gif", "x.opus", "x.mp4", "x.txt"] {
            let _ = s.check_outgoing(name, &bytes);
        }
    }
}
