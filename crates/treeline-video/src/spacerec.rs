//! Turns a Space's recording (a [`Tape`]) into an ordinary MP4 video: the
//! room's sound, with the stage drawn as it was at every moment. The title,
//! the red REC timer, everyone on stage with their picture and name, and a
//! glowing ring on whoever is talking.
//!
//! The stage is drawn here rather than screen-grabbed, so it works with the
//! phone locked or the window hidden, needs no screen-capture permission,
//! and always looks the same. It's small: 640×360, and a new picture only
//! when something on stage changes (at most a few a second).

use std::collections::HashMap;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use image::{Rgba, RgbaImage};
use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, Level, Profile, RateControlMode, UsageType};
use openh264::formats::YUVBuffer;
use openh264::{OpenH264API, Timestamp};
use treeline_audio::codec::{FRAME, RATE, VoiceDecoder};
use treeline_core::identity::KeyId;
use treeline_shield::mp4::{self, OutTrack};
use treeline_spaces::tape::{StageMark, Tape};

pub const WIDTH: u32 = 640;
pub const HEIGHT: u32 = 360;
/// Video and stage timing in milliseconds.
const TIMESCALE: u32 = 1_000;
/// Talking is judged in 100 ms steps.
const STEP_MS: u32 = 100;
/// Someone counts as talking for this long after their voice drops.
const HANG_MS: u32 = 400;
/// Quietest sound that counts as talking (RMS of 16-bit samples).
const TALK_RMS: f32 = 350.0;
const ROBOTO: &[u8] = include_bytes!("../fonts/roboto_regular.ttf");
const ROBOTO_MEDIUM: &[u8] = include_bytes!("../fonts/roboto_medium.ttf");
const SERIF: &[u8] = include_bytes!("../fonts/noto_serif_semibold.ttf");

/// Someone on stage, as the host's device knows them.
#[derive(Clone, Debug, Default)]
pub struct Person {
    pub name: String,
    /// Their picture badge (already checked by Shield), if they have one.
    pub photo: Option<Vec<u8>>,
}

/// The colours to draw with (the host's theme).
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub ground: [u8; 3],
    pub card: [u8; 3],
    pub line: [u8; 3],
    pub text: [u8; 3],
    pub muted: [u8; 3],
    pub heading: [u8; 3],
    pub live: [u8; 3],
    pub talk: [u8; 3],
}

const fn hex(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

impl Look {
    /// "autumn" (default), "winter" or "northern", as in the apps.
    pub fn theme(name: &str) -> Look {
        match name {
            "winter" => Look {
                ground: hex(0xF5F7F9),
                card: hex(0xFFFFFF),
                line: hex(0xD6DDE3),
                text: hex(0x132A3D),
                muted: hex(0x536B7E),
                heading: hex(0x1C4A35),
                live: hex(0xB3202A),
                talk: hex(0x1D6A46),
            },
            "northern" => Look {
                ground: hex(0x060A0F),
                card: hex(0x0E1A20),
                line: hex(0x1F3A3A),
                text: hex(0xD6F6EC),
                muted: hex(0x7DB3A7),
                heading: hex(0x8DF0C3),
                live: hex(0xE2513F),
                talk: hex(0x52E3A4),
            },
            _ => Look {
                ground: hex(0x0D100D),
                card: hex(0x1A1914),
                line: hex(0x3A3125),
                text: hex(0xF4DFC0),
                muted: hex(0xBC9B78),
                heading: hex(0xF2B45E),
                live: hex(0xCC3B2B),
                talk: hex(0x7FC796),
            },
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RecordingError {
    #[error("Nothing was said while recording, so there's no video to make.")]
    Empty,
    #[error("Stopped.")]
    Cancelled,
    #[error("Couldn't make the video: {0}")]
    Failed(String),
}

/// The finished video.
pub struct Recording {
    pub mp4: Vec<u8>,
    pub duration_ms: u64,
}

/// Makes the video. `progress` gets 0.0–1.0 and returns false to stop.
pub fn render(
    tape: &Tape,
    length_ms: u64,
    people: &HashMap<KeyId, Person>,
    look: Look,
    progress: &mut dyn FnMut(f32) -> bool,
) -> Result<Recording, RecordingError> {
    let frames = tape.sorted_frames();
    if frames.is_empty() {
        return Err(RecordingError::Empty);
    }
    let end_ms = frames.last().map(|f| f.at_ms as u64 + 20).unwrap_or(0).max(length_ms);
    let end_ms = end_ms.min(u32::MAX as u64) as u32;

    // ---- Sound: decode every voice onto one timeline, re-encode as one track.
    let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).map_err(fail)?;
    enc.set_bitrate(opus::Bitrate::Bits(32_000)).map_err(fail)?;
    let pre_skip = enc.get_lookahead().unwrap_or(312).max(0) as u16;
    let mut decoders: HashMap<(KeyId, u32), VoiceDecoder> = HashMap::new();
    let mut mix: Vec<i32> = Vec::new(); // samples from `base` on
    let mut base: u64 = 0;
    let mut audio: Vec<(Vec<u8>, u32, i64, bool)> = Vec::new();
    let mut packet = vec![0u8; 4_000];
    // Loudness per speaker per 100 ms step: (sum of squares, samples).
    let steps = (end_ms / STEP_MS + 1) as usize;
    let mut energy: HashMap<KeyId, Vec<(f64, u32)>> = HashMap::new();

    let mut flush = |upto: u64, mix: &mut Vec<i32>, base: &mut u64, audio: &mut Vec<(Vec<u8>, u32, i64, bool)>| -> Result<(), RecordingError> {
        while *base + FRAME as u64 <= upto {
            let block: Vec<i16> = (0..FRAME).map(|i| mix.get(i).copied().unwrap_or(0).clamp(-32_768, 32_767) as i16).collect();
            let n = enc.encode(&block, &mut packet).map_err(fail)?;
            audio.push((packet[..n].to_vec(), FRAME as u32, 0, true));
            mix.drain(..FRAME.min(mix.len()));
            *base += FRAME as u64;
        }
        Ok(())
    };

    let n = frames.len();
    for (i, f) in frames.iter().enumerate() {
        let dec = match decoders.entry((f.speaker, f.session)) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(v) => v.insert(VoiceDecoder::new().map_err(fail)?),
        };
        let Ok(pcm) = dec.decode(Some(&f.data)) else { continue };
        let start = f.at_ms as u64 * (RATE as u64 / 1_000);
        // Anything more than a second behind this frame is final: encode it.
        flush(start.saturating_sub(RATE as u64), &mut mix, &mut base, &mut audio)?;
        let off = start.saturating_sub(base) as usize;
        if mix.len() < off + pcm.len() {
            mix.resize(off + pcm.len(), 0);
        }
        let e = energy.entry(f.speaker).or_insert_with(|| vec![(0.0, 0); steps]);
        for (j, s) in pcm.iter().enumerate() {
            mix[off + j] += *s as i32;
            let step = ((f.at_ms as usize * 48 + j) / 48 / STEP_MS as usize).min(steps - 1);
            e[step].0 += (*s as f64) * (*s as f64);
            e[step].1 += 1;
        }
        if i % 500 == 0 && !progress(i as f32 / n as f32 * 0.4) {
            return Err(RecordingError::Cancelled);
        }
    }
    let total_samples = end_ms as u64 * (RATE as u64 / 1_000);
    let padded = total_samples.div_ceil(FRAME as u64) * FRAME as u64;
    flush(padded, &mut mix, &mut base, &mut audio)?;
    let atrack = OutTrack { video: None, opus: Some((1, mp4::build_dops(1, pre_skip, RATE))), timescale: RATE, samples: audio };

    // ---- Who's talking, step by step (loudest voice, held briefly).
    let mut talking: Vec<Option<KeyId>> = vec![None; steps];
    for (k, e) in &energy {
        let mut hold = 0u32;
        for (s, (sum, cnt)) in e.iter().enumerate() {
            let rms = if *cnt > 0 { (sum / *cnt as f64).sqrt() as f32 } else { 0.0 };
            if rms >= TALK_RMS {
                hold = HANG_MS / STEP_MS;
            }
            if hold > 0 {
                let louder = talking[s].and_then(|o| energy.get(&o)).map(|oe| oe[s].0 > *sum).unwrap_or(false);
                if !louder {
                    talking[s] = Some(*k);
                }
                if rms < TALK_RMS {
                    hold -= 1;
                }
            }
        }
    }

    // ---- Pictures: a new one whenever what's shown changes.
    let painter = Painter::new(look, people);
    #[derive(PartialEq, Clone)]
    struct Shown {
        mark: usize,
        talking: Option<KeyId>,
        second: u32,
    }
    let mark_at = |t: u32| tape.stage.iter().rposition(|m| m.at_ms <= t).unwrap_or(0);
    let mut shots: Vec<(u32, Shown)> = Vec::new();
    let mut t = 0u32;
    while t < end_ms {
        let s = Shown { mark: mark_at(t), talking: talking.get((t / STEP_MS) as usize).copied().flatten(), second: t / 1_000 };
        if shots.last().is_none_or(|(_, last)| *last != s) {
            shots.push((t, s));
        }
        t += STEP_MS;
    }

    let cfg = EncoderConfig::new()
        .bitrate(BitRate::from_bps(180_000))
        .max_frame_rate(FrameRate::from_hz(10.0))
        .usage_type(UsageType::ScreenContentRealTime)
        .rate_control_mode(RateControlMode::Quality)
        .profile(Profile::Baseline)
        .level(Level::Level_3_1)
        .intra_frame_period(IntraFramePeriod::from_num_frames(20))
        .skip_frames(false);
    let mut venc = Encoder::with_api_config(OpenH264API::from_source(), cfg).map_err(fail)?;
    let mut sps_pps: (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
    let mut video: Vec<(Vec<u8>, u32, i64, bool)> = Vec::new();
    let empty = StageMark { at_ms: 0, host: [0; 32], speakers: Vec::new(), floor: None, listeners: 0 };
    let ns = shots.len();
    for (i, (at, s)) in shots.iter().enumerate() {
        let mark = tape.stage.get(s.mark).unwrap_or(&empty);
        let img = painter.paint(&tape.title, mark, s.talking, s.second);
        let yuv = YUVBuffer::from_vec(rgba_to_i420(&img), WIDTH as usize, HEIGHT as usize);
        let bs = venc.encode_at(&yuv, Timestamp::from_millis(*at as u64)).map_err(fail)?;
        let stream = bs.to_vec();
        let mut sample = Vec::new();
        let mut sync = false;
        for nal in crate::annexb_nals(&stream) {
            match nal[0] & 0x1f {
                7 if sps_pps.0.is_empty() => sps_pps.0 = nal.to_vec(),
                8 if sps_pps.1.is_empty() => sps_pps.1 = nal.to_vec(),
                1 | 5 => {
                    sync |= nal[0] & 0x1f == 5;
                    sample.extend((nal.len() as u32).to_be_bytes());
                    sample.extend(nal);
                }
                _ => {}
            }
        }
        let next = shots.get(i + 1).map(|(t, _)| *t).unwrap_or(end_ms);
        let dur = next.saturating_sub(*at).max(1);
        if sample.is_empty() {
            // The encoder skipped this picture: the previous one stays up longer.
            if let Some(last) = video.last_mut() {
                last.1 += dur;
            }
        } else {
            video.push((sample, dur, 0, sync));
        }
        if i % 20 == 0 && !progress(0.4 + i as f32 / ns as f32 * 0.6) {
            return Err(RecordingError::Cancelled);
        }
    }
    if video.is_empty() || sps_pps.0.is_empty() || sps_pps.1.is_empty() || !video[0].3 {
        return Err(RecordingError::Failed("the picture encoder gave nothing back".into()));
    }
    // The first picture covers from the very start.
    let vtrack = OutTrack { video: Some((WIDTH, HEIGHT, mp4::build_avcc(&sps_pps.0, &sps_pps.1))), opus: None, timescale: TIMESCALE, samples: video };
    progress(1.0);
    Ok(Recording { mp4: mp4::write(&vtrack, Some(&atrack)), duration_ms: end_ms as u64 })
}

fn fail(e: impl std::fmt::Display) -> RecordingError {
    RecordingError::Failed(e.to_string())
}

/// RGBA to the encoder's YUV 4:2:0 (BT.601, limited range).
fn rgba_to_i420(img: &RgbaImage) -> Vec<u8> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut out = vec![0u8; w * h * 3 / 2];
    let (y_plane, uv) = out.split_at_mut(w * h);
    let (u_plane, v_plane) = uv.split_at_mut(w * h / 4);
    let px = img.as_raw();
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let (r, g, b) = (px[i] as i32, px[i + 1] as i32, px[i + 2] as i32);
            y_plane[y * w + x] = (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16).clamp(0, 255) as u8;
        }
    }
    for y in 0..h / 2 {
        for x in 0..w / 2 {
            let (mut r, mut g, mut b) = (0i32, 0i32, 0i32);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let i = ((y * 2 + dy) * w + x * 2 + dx) * 4;
                r += px[i] as i32;
                g += px[i + 1] as i32;
                b += px[i + 2] as i32;
            }
            let (r, g, b) = (r / 4, g / 4, b / 4);
            u_plane[y * (w / 2) + x] = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
            v_plane[y * (w / 2) + x] = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
        }
    }
    out
}

// ---------------------------------------------------------------- drawing

struct Painter<'a> {
    look: Look,
    people: &'a HashMap<KeyId, Person>,
    /// Round pictures, made once per person per size.
    faces: HashMap<KeyId, RgbaImage>,
    sans: FontRef<'static>,
    medium: FontRef<'static>,
    serif: FontRef<'static>,
}

const FACE: u32 = 76;

impl<'a> Painter<'a> {
    fn new(look: Look, people: &'a HashMap<KeyId, Person>) -> Self {
        let mut faces = HashMap::new();
        for (k, p) in people {
            if let Some(img) = p.photo.as_deref().and_then(|b| image::load_from_memory(b).ok()) {
                let sq = img.width().min(img.height());
                let crop = img.crop_imm((img.width() - sq) / 2, (img.height() - sq) / 2, sq, sq);
                faces.insert(*k, image::imageops::resize(&crop.to_rgba8(), FACE, FACE, image::imageops::FilterType::Triangle));
            }
        }
        Painter {
            look,
            people,
            faces,
            sans: FontRef::try_from_slice(ROBOTO).expect("bundled font"),
            medium: FontRef::try_from_slice(ROBOTO_MEDIUM).expect("bundled font"),
            serif: FontRef::try_from_slice(SERIF).expect("bundled font"),
        }
    }

    fn name(&self, k: &KeyId) -> String {
        self.people
            .get(k)
            .map(|p| p.name.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("{:02x}{:02x}{:02x}", k[0], k[1], k[2]))
    }

    fn paint(&self, title: &str, m: &StageMark, talking: Option<KeyId>, second: u32) -> RgbaImage {
        let l = self.look;
        let mut img = RgbaImage::from_pixel(WIDTH, HEIGHT, rgba(l.ground, 255));
        // The card the stage sits on.
        round_rect(&mut img, 14.0, 14.0, 612.0, 332.0, 18.0, rgba(l.line, 255));
        round_rect(&mut img, 15.0, 15.0, 610.0, 330.0, 17.0, rgba(l.card, 255));

        // Title and who's hosting.
        let title = fit(&self.serif, 24.0, title.trim(), 430.0);
        text(&mut img, &self.serif, 24.0, 34.0, 56.0, &title, l.heading);
        let host = if m.host == [0; 32] { String::new() } else { self.name(&m.host) };
        let sub = match m.listeners {
            0 => format!("Hosted by {host}"),
            1 => format!("Hosted by {host} · 1 listening"),
            n => format!("Hosted by {host} · {n} listening"),
        };
        text(&mut img, &self.sans, 13.5, 34.0, 80.0, &fit(&self.sans, 13.5, &sub, 430.0), l.muted);

        // REC and the time.
        let clock = if second >= 3_600 {
            format!("{}:{:02}:{:02}", second / 3_600, second / 60 % 60, second % 60)
        } else {
            format!("{}:{:02}", second / 60, second % 60)
        };
        let label = format!("REC  {clock}");
        let w = width(&self.medium, 13.0, &label) + 34.0;
        round_rect(&mut img, 604.0 - w, 32.0, w, 26.0, 13.0, rgba(l.live, 255));
        circle(&mut img, 604.0 - w + 14.0, 45.0, 4.5, rgba([255, 255, 255], 255));
        text(&mut img, &self.medium, 13.0, 604.0 - w + 24.0, 50.0, &label, [255, 255, 255]);

        // Everyone on stage.
        let n = m.speakers.len().max(1) as f32;
        let per_row = n.min(6.0);
        let rows = (n / 6.0).ceil();
        let gap = 98.0;
        let top = if rows > 1.0 { 112.0 } else { 140.0 };
        for (i, k) in m.speakers.iter().enumerate() {
            let row = (i / 6) as f32;
            let in_row = if row + 1.0 < rows { per_row } else { n - row * 6.0 };
            let col = (i % 6) as f32;
            let cx = 320.0 - (in_row - 1.0) * gap / 2.0 + col * gap;
            let cy = top + row * 118.0 + FACE as f32 / 2.0;
            let is_talking = talking == Some(*k);
            let r = FACE as f32 / 2.0;
            if is_talking {
                circle(&mut img, cx, cy, r + 10.0, rgba(l.talk, 50));
                circle(&mut img, cx, cy, r + 6.0, rgba(l.talk, 255));
                circle(&mut img, cx, cy, r + 2.5, rgba(l.card, 255));
            } else if m.floor == Some(*k) {
                circle(&mut img, cx, cy, r + 3.0, rgba(l.talk, 140));
                circle(&mut img, cx, cy, r + 1.5, rgba(l.card, 255));
            }
            match self.faces.get(k) {
                Some(face) => paste_round(&mut img, face, cx, cy),
                None => {
                    circle(&mut img, cx, cy, r, rgba(l.line, 255));
                    let ini = initials(&self.name(k));
                    let iw = width(&self.medium, 26.0, &ini);
                    text(&mut img, &self.medium, 26.0, cx - iw / 2.0, cy + 9.0, &ini, l.text);
                }
            }
            let name = fit(&self.medium, 13.0, &self.name(k), gap - 8.0);
            let nw = width(&self.medium, 13.0, &name);
            text(&mut img, &self.medium, 13.0, cx - nw / 2.0, cy + r + 20.0, &name, if is_talking { l.talk } else { l.text });
            let role = if *k == m.host { "Host" } else if is_talking { "Speaking" } else { "Speaker" };
            let role = if *k == m.host && is_talking { "Host · Speaking" } else { role };
            let rw = width(&self.sans, 11.0, role);
            text(&mut img, &self.sans, 11.0, cx - rw / 2.0, cy + r + 35.0, role, if is_talking { l.talk } else { l.muted });
        }

        // Who's talking now, and where this came from.
        let now = match talking {
            Some(k) => format!("{} is speaking", self.name(&k)),
            None => String::new(),
        };
        text(&mut img, &self.medium, 13.0, 34.0, 322.0, &fit(&self.medium, 13.0, &now, 400.0), l.talk);
        let foot = "Recorded on Treeline";
        let fw = width(&self.sans, 11.5, foot);
        text(&mut img, &self.sans, 11.5, 606.0 - fw, 322.0, foot, l.muted);
        img
    }
}

fn rgba(c: [u8; 3], a: u8) -> Rgba<u8> {
    Rgba([c[0], c[1], c[2], a])
}

fn blend(img: &mut RgbaImage, x: i64, y: i64, c: Rgba<u8>, cover: f32) {
    if x < 0 || y < 0 || x >= img.width() as i64 || y >= img.height() as i64 {
        return;
    }
    let a = cover.clamp(0.0, 1.0) * c.0[3] as f32 / 255.0;
    if a <= 0.0 {
        return;
    }
    let p = img.get_pixel_mut(x as u32, y as u32);
    for i in 0..3 {
        p.0[i] = (p.0[i] as f32 * (1.0 - a) + c.0[i] as f32 * a).round() as u8;
    }
}

/// A filled circle with smooth edges.
fn circle(img: &mut RgbaImage, cx: f32, cy: f32, r: f32, c: Rgba<u8>) {
    for y in (cy - r - 1.0) as i64..=(cy + r + 1.0) as i64 {
        for x in (cx - r - 1.0) as i64..=(cx + r + 1.0) as i64 {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            blend(img, x, y, c, r - d + 0.5);
        }
    }
}

fn round_rect(img: &mut RgbaImage, x0: f32, y0: f32, w: f32, h: f32, r: f32, c: Rgba<u8>) {
    for y in y0 as i64..(y0 + h).ceil() as i64 {
        for x in x0 as i64..(x0 + w).ceil() as i64 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let qx = (px - (x0 + w / 2.0)).abs() - (w / 2.0 - r);
            let qy = (py - (y0 + h / 2.0)).abs() - (h / 2.0 - r);
            let out = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
            blend(img, x, y, c, 0.5 - out);
        }
    }
}

fn paste_round(img: &mut RgbaImage, face: &RgbaImage, cx: f32, cy: f32) {
    let r = face.width() as f32 / 2.0;
    let (x0, y0) = ((cx - r).round() as i64, (cy - r).round() as i64);
    for (x, y, p) in face.enumerate_pixels() {
        let d = ((x as f32 + 0.5 - r).powi(2) + (y as f32 + 0.5 - r).powi(2)).sqrt();
        blend(img, x0 + x as i64, y0 + y as i64, Rgba([p.0[0], p.0[1], p.0[2], 255]), (r - d + 0.5) * p.0[3] as f32 / 255.0);
    }
}

fn width(font: &FontRef<'_>, size: f32, s: &str) -> f32 {
    let f = font.as_scaled(PxScale::from(size));
    let mut w = 0.0;
    let mut prev = None;
    for ch in s.chars() {
        let g = f.glyph_id(ch);
        if let Some(p) = prev {
            w += f.kern(p, g);
        }
        w += f.h_advance(g);
        prev = Some(g);
    }
    w
}

/// `s`, shortened with "…" to fit `max` pixels.
fn fit(font: &FontRef<'_>, size: f32, s: &str, max: f32) -> String {
    if width(font, size, s) <= max {
        return s.to_string();
    }
    let mut t: String = s.to_string();
    while !t.is_empty() && width(font, size, &format!("{t}…")) > max {
        t.pop();
    }
    format!("{}…", t.trim_end())
}

/// Draws `s` with its baseline at `y`.
fn text(img: &mut RgbaImage, font: &FontRef<'_>, size: f32, x: f32, y: f32, s: &str, c: [u8; 3]) {
    let scale = PxScale::from(size);
    let f = font.as_scaled(scale);
    let mut pen = x;
    let mut prev = None;
    for ch in s.chars().filter(|c| !c.is_control()) {
        let id = f.glyph_id(ch);
        if let Some(p) = prev {
            pen += f.kern(p, id);
        }
        let g = id.with_scale_and_position(scale, point(pen, y));
        pen += f.h_advance(id);
        prev = Some(id);
        if let Some(o) = font.outline_glyph(g) {
            let b = o.px_bounds();
            o.draw(|gx, gy, cov| {
                blend(img, b.min.x as i64 + gx as i64, b.min.y as i64 + gy as i64, rgba(c, 255), cov);
            });
        }
    }
}

fn initials(name: &str) -> String {
    let s: String = name.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect();
    if s.is_empty() { "?".into() } else { s.to_uppercase() }
}
