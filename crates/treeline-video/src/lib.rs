//! # treeline-video
//!
//! Turns any phone or camera video into Treeline's format, on the sender's
//! own device, before Shield checks it and it's sent:
//!
//! - **Rebuilt from its frames.** Every frame is decoded and encoded again,
//!   and the sound is decoded and encoded again. Nothing from the original
//!   file is passed through, so tricks hidden in it don't survive, and
//!   location, camera and other tags are gone.
//! - **Shrunk for the mesh.** At most 1280x720 (portrait 720x1280) at up to
//!   30 frames a second, about 1.5 Mbit/s at 720p: a 5-minute video is
//!   roughly 55 MB, which crosses Wi-Fi Direct in well under a minute.
//!   Videos already 480p or smaller keep their size.
//! - **Up to 5 minutes.** Longer videos are refused, not cut.
//!
//! Codecs are built into the app from source (OpenH264 for H.264, libopus,
//! a pure-Rust AAC decoder), so no system codecs or outside services touch
//! the video.

mod scale;
pub mod spacerec;

use std::io::{Read, Seek};

use openh264::decoder::{Decoder, DecoderConfig, Flush};
use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, Level, Profile, RateControlMode, UsageType};
use openh264::formats::{YUVBuffer, YUVSource};
use openh264::{OpenH264API, Timestamp};
use treeline_shield::mp4::{self, Codec, OutTrack, Track, VideoProblem, MAX_LONG_SIDE, MAX_SHORT_SIDE, MAX_VIDEO_MS};

pub use scale::Frame;

/// Video timescale (90 kHz, the usual for video).
const TIMESCALE: u32 = 90_000;
const MAX_FPS: f64 = 30.0;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum PrepareError {
    #[error("This video is {}:{:02} long. Videos can be up to 5 minutes.", seconds / 60, seconds % 60)]
    TooLong { seconds: u64 },
    #[error("This video uses HEVC (\"High Efficiency\"), which Treeline can't read yet. On an iPhone, set Camera → Formats → Most Compatible and record again.")]
    Hevc,
    #[error("Treeline can't read this video: {0}")]
    Unsupported(String),
    #[error("This video file is damaged: {0}")]
    Broken(String),
    #[error("Cancelled.")]
    Cancelled,
}

impl From<VideoProblem> for PrepareError {
    fn from(p: VideoProblem) -> Self {
        match p {
            VideoProblem::TooLong { seconds } => PrepareError::TooLong { seconds },
            VideoProblem::Hevc => PrepareError::Hevc,
            VideoProblem::Unsupported(s) => PrepareError::Unsupported(s),
            VideoProblem::Malformed(s) => PrepareError::Broken(s.into()),
            VideoProblem::TooBig { width, height } => PrepareError::Unsupported(format!("{width}x{height}")),
        }
    }
}

/// A video ready for Shield and sending.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    /// What was done, in plain words.
    pub notes: Vec<String>,
}

/// Picture size for a source of `w`x`h`: fit inside 1280x720 (either way
/// round), never enlarge, even numbers.
pub fn target_size(w: u32, h: u32) -> (u32, u32) {
    let (long, short) = if w >= h { (w, h) } else { (h, w) };
    let s = (MAX_LONG_SIDE as f64 / long as f64).min(MAX_SHORT_SIDE as f64 / short as f64).min(1.0);
    let even = |v: f64| ((v.round() as u32) / 2 * 2).max(16);
    (even(w as f64 * s), even(h as f64 * s))
}

/// About 1.5 Mbit/s at 720p, less for smaller pictures.
pub fn bitrate_for(w: u32, h: u32) -> u32 {
    let px = (w * h) as f64;
    ((px / 921_600.0) * 1_500_000.0).clamp(400_000.0, 1_500_000.0) as u32
}

fn annexb_prefix(cfg: &mp4::AvcConfig) -> Vec<u8> {
    let mut v = Vec::new();
    for p in cfg.sps.iter().chain(&cfg.pps) {
        v.extend([0, 0, 0, 1]);
        v.extend(p);
    }
    v
}

fn to_annexb(sample: &[u8], length_size: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(sample.len() + 16);
    for n in mp4::split_nals(sample, length_size)? {
        out.extend([0, 0, 0, 1]);
        out.extend(n);
    }
    Some(out)
}

/// Splits an Annex-B stream (00 00 01 / 00 00 00 01 start codes) into NAL units.
pub(crate) fn annexb_nals(b: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= b.len() {
        if b[i] == 0 && b[i + 1] == 0 && b[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for (k, &s) in starts.iter().enumerate() {
        let mut e = if k + 1 < starts.len() { starts[k + 1] - 3 } else { b.len() };
        while e > s && b[e - 1] == 0 {
            e -= 1; // the 4th byte of a 00 00 00 01 start code, or trailing zeros
        }
        if e > s {
            out.push(&b[s..e]);
        }
    }
    out
}

/// Rebuilds a video. `progress` gets 0.0 to 1.0 and returns false to cancel.
pub fn prepare<R: Read + Seek>(r: &mut R, progress: &mut dyn FnMut(f32) -> bool) -> Result<Prepared, PrepareError> {
    let movie = mp4::read(r)?;
    let video = movie.tracks.iter().find(|t| t.is_video()).ok_or_else(|| PrepareError::Unsupported("there's no picture in it".into()))?;
    let avcc = match &video.codec {
        Codec::Avc(a) => a.clone(),
        Codec::Hevc => return Err(PrepareError::Hevc),
        Codec::Other(f) => return Err(PrepareError::Unsupported(format!("the {} picture format", String::from_utf8_lossy(f)))),
        _ => return Err(PrepareError::Unsupported("the picture format".into())),
    };
    let dur_ms = video.duration_ms().max(movie.tracks.iter().filter(|t| t.is_video()).map(|t| t.duration_ms()).max().unwrap_or(0));
    if dur_ms > MAX_VIDEO_MS + 500 {
        return Err(PrepareError::TooLong { seconds: dur_ms / 1000 });
    }
    if video.samples.is_empty() {
        return Err(PrepareError::Broken("no frames".into()));
    }
    let cfg = mp4::parse_avcc(&avcc)?;
    let mut notes = Vec::new();

    // Display times, in order; the decoder hands frames out in this order.
    let mut pts: Vec<i64> = video.samples.iter().map(|s| s.dts as i64 + s.cts_offset).collect();
    pts.sort_unstable();
    let base = pts[0];
    let ts = video.timescale.max(1) as f64;

    let dcfg = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    let mut dec = Decoder::with_api_config(OpenH264API::from_source(), dcfg).map_err(|e| PrepareError::Unsupported(e.to_string()))?;
    let mut prefix = Some(annexb_prefix(&cfg));

    let mut enc: Option<Encoder> = None;
    let mut out_size = (0u32, 0u32);
    let mut sps_pps: Option<(Vec<u8>, Vec<u8>)> = None;
    let mut encoded: Vec<(Vec<u8>, f64, bool)> = Vec::new(); // bytes, seconds, sync
    let mut next_out = 0usize;
    let mut last_kept = f64::NEG_INFINITY;
    let mut scratch = scale::Scratch::default();
    let n = video.samples.len();

    let handle_frame = |frame: Frame<'_>,
                            t: f64,
                            enc: &mut Option<Encoder>,
                            out_size: &mut (u32, u32),
                            sps_pps: &mut Option<(Vec<u8>, Vec<u8>)>,
                            encoded: &mut Vec<(Vec<u8>, f64, bool)>,
                            last_kept: &mut f64,
                            scratch: &mut scale::Scratch|
     -> Result<(), PrepareError> {
        if t < *last_kept + 1.0 / MAX_FPS - 0.004 {
            return Ok(()); // over 30 fps: drop
        }
        *last_kept = t;
        let (dw, dh) = if video.rotation % 180 == 90 { (frame.height, frame.width) } else { (frame.width, frame.height) };
        if enc.is_none() {
            let (tw, th) = target_size(dw as u32, dh as u32);
            *out_size = (tw, th);
            let ec = EncoderConfig::new()
                .bitrate(BitRate::from_bps(bitrate_for(tw, th)))
                .max_frame_rate(FrameRate::from_hz(MAX_FPS as f32))
                .usage_type(UsageType::CameraVideoRealTime)
                .rate_control_mode(RateControlMode::Bitrate)
                .profile(Profile::Baseline)
                .level(Level::Level_3_1)
                .intra_frame_period(IntraFramePeriod::from_num_frames(60))
                .skip_frames(false)
                .num_threads(std::thread::available_parallelism().map(|n| n.get().min(4) as u16).unwrap_or(1));
            *enc = Some(Encoder::with_api_config(OpenH264API::from_source(), ec).map_err(|e| PrepareError::Unsupported(e.to_string()))?);
        }
        let (tw, th) = *out_size;
        let buf = scale::convert(&frame, video.rotation, tw as usize, th as usize, scratch);
        let yuv = YUVBuffer::from_vec(buf, tw as usize, th as usize);
        let e = enc.as_mut().expect("encoder made above");
        let bs = e.encode_at(&yuv, Timestamp::from_millis((t * 1000.0) as u64)).map_err(|e| PrepareError::Unsupported(e.to_string()))?;
        let stream = bs.to_vec();
        let mut sample = Vec::new();
        let mut sync = false;
        for nal in annexb_nals(&stream) {
            match nal[0] & 0x1f {
                7 => {
                    if sps_pps.is_none() {
                        *sps_pps = Some((nal.to_vec(), Vec::new()));
                    }
                }
                8 => {
                    if let Some((_, p)) = sps_pps.as_mut()
                        && p.is_empty()
                    {
                        *p = nal.to_vec();
                    }
                }
                1 | 5 => {
                    sync |= nal[0] & 0x1f == 5;
                    sample.extend((nal.len() as u32).to_be_bytes());
                    sample.extend(nal);
                }
                _ => {} // SEI and the like: not carried
            }
        }
        if !sample.is_empty() {
            encoded.push((sample, t, sync));
        }
        Ok(())
    };

    let mut src = |s: &mp4::Sample| mp4::sample_bytes(r, s);
    for (i, s) in video.samples.iter().enumerate() {
        let raw = src(s)?;
        let mut packet = prefix.take().unwrap_or_default();
        packet.extend(to_annexb(&raw, cfg.length_size).ok_or_else(|| PrepareError::Broken("unreadable frame".into()))?);
        match dec.decode(&packet) {
            Ok(Some(img)) => {
                let t = (pts.get(next_out).copied().unwrap_or(base) - base) as f64 / ts;
                next_out += 1;
                let (w, h) = img.dimensions();
                let (ys, us, vs) = img.strides();
                let f = Frame { y: img.y(), u: img.u(), v: img.v(), ys, us, vs, width: w, height: h };
                handle_frame(f, t, &mut enc, &mut out_size, &mut sps_pps, &mut encoded, &mut last_kept, &mut scratch)?;
            }
            Ok(None) => {}
            Err(_) => {} // a damaged frame is skipped; the encoder carries on
        }
        if i % 8 == 0 && !progress(i as f32 / n as f32 * 0.9) {
            return Err(PrepareError::Cancelled);
        }
    }
    if let Ok(rest) = dec.flush_remaining() {
        for img in rest {
            let t = (pts.get(next_out).copied().unwrap_or(base) - base) as f64 / ts;
            next_out += 1;
            let (w, h) = img.dimensions();
            let (ys, us, vs) = img.strides();
            let f = Frame { y: img.y(), u: img.u(), v: img.v(), ys, us, vs, width: w, height: h };
            handle_frame(f, t, &mut enc, &mut out_size, &mut sps_pps, &mut encoded, &mut last_kept, &mut scratch)?;
        }
    }
    let (sps, pps) = sps_pps.ok_or_else(|| PrepareError::Broken("no pictures could be read".into()))?;
    if encoded.is_empty() || pps.is_empty() {
        return Err(PrepareError::Broken("no pictures could be read".into()));
    }
    if !encoded[0].2 {
        return Err(PrepareError::Broken("the rebuilt video didn't start with a key frame".into()));
    }
    let (tw, th) = out_size;
    let src_dims = if video.rotation % 180 == 90 { (video.height, video.width) } else { (video.width, video.height) };
    notes.push(if (tw, th) != src_dims && src_dims.0 > 0 {
        format!("Shrunk from {}×{} to {tw}×{th} and rebuilt from its frames", src_dims.0, src_dims.1)
    } else {
        format!("Rebuilt from its frames at {tw}×{th}")
    });

    // Frame durations from the kept frames' times.
    let total_s = dur_ms as f64 / 1000.0;
    let mut vsamples = Vec::with_capacity(encoded.len());
    for k in 0..encoded.len() {
        let end = if k + 1 < encoded.len() { encoded[k + 1].1 } else { total_s.max(encoded[k].1 + 1.0 / MAX_FPS) };
        let d = ((end - encoded[k].1) * TIMESCALE as f64).round().max(1.0) as u32;
        vsamples.push((std::mem::take(&mut encoded[k].0), d, 0i64, encoded[k].2));
    }
    let vtrack = OutTrack { video: Some((tw, th, mp4::build_avcc(&sps, &pps))), opus: None, timescale: TIMESCALE, samples: vsamples };

    // Sound.
    let atrack = match movie.tracks.iter().find(|t| t.is_audio()) {
        None => None,
        Some(a) => match audio::rebuild(a, r, dur_ms) {
            Ok(t) => {
                notes.push("Sound rebuilt as Opus".into());
                Some(t)
            }
            Err(why) => {
                notes.push(format!("Sound removed: {why}"));
                None
            }
        },
    };
    if !progress(0.97) {
        return Err(PrepareError::Cancelled);
    }
    let bytes = mp4::write(&vtrack, atrack.as_ref());
    // The same check every receiver runs.
    let (bytes, info) = mp4::inspect_and_rebuild(&bytes)?;
    progress(1.0);
    Ok(Prepared { bytes, width: info.width, height: info.height, duration_ms: info.duration_ms, notes })
}

mod audio {
    use std::io::{Read, Seek};

    use symphonia_codec_aac::AacDecoder;
    use symphonia_core::codecs::audio::well_known::CODEC_ID_AAC;
    use symphonia_core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
    use symphonia_core::packet::Packet;
    use symphonia_core::units::{Duration, Timestamp};
    use treeline_audio::codec::Resampler;
    use treeline_shield::mp4::{self, Codec, OutTrack, Track};

    const FRAME: usize = 960;

    /// Decodes the original sound and encodes it again as Opus at 48 kHz.
    pub fn rebuild<R: Read + Seek>(t: &Track, r: &mut R, video_ms: u64) -> Result<OutTrack, String> {
        let (pcm, rate, ch) = match &t.codec {
            Codec::Aac(asc) => decode_aac(t, asc, r)?,
            Codec::Opus(dops) => decode_opus(t, dops, r)?,
            _ => return Err("its format isn't supported".into()),
        };
        let ch = ch.clamp(1, 2);
        // Resample each channel to 48 kHz.
        let frames = pcm.len() / ch;
        let mut chans: Vec<Vec<f32>> = (0..ch).map(|c| (0..frames).map(|i| pcm[i * ch + c]).collect()).collect();
        if rate != 48_000 {
            for c in chans.iter_mut() {
                let mut rs = Resampler::new(rate, 48_000);
                let mut out = Vec::with_capacity(c.len() * 48_000 / rate.max(1) as usize + 8);
                rs.process(c, &mut out);
                *c = out;
            }
        }
        let max_len = (video_ms.min(mp4::MAX_VIDEO_MS) as usize) * 48 + FRAME;
        let len = chans[0].len().min(max_len);
        let mut inter = Vec::with_capacity(len * ch);
        for i in 0..len {
            for c in &chans {
                inter.push(c.get(i).copied().unwrap_or(0.0));
            }
        }
        let channels = if ch == 2 { opus::Channels::Stereo } else { opus::Channels::Mono };
        let mut enc = opus::Encoder::new(48_000, channels, opus::Application::Audio).map_err(|e| e.to_string())?;
        enc.set_bitrate(opus::Bitrate::Bits(if ch == 2 { 96_000 } else { 48_000 })).map_err(|e| e.to_string())?;
        let pre_skip = enc.get_lookahead().unwrap_or(312).max(0) as u16;
        let mut samples = Vec::new();
        let mut buf = vec![0u8; 4_000];
        let step = FRAME * ch;
        let mut i = 0;
        while i < inter.len() {
            let mut frame: Vec<f32> = inter[i..(i + step).min(inter.len())].to_vec();
            frame.resize(step, 0.0);
            let n = enc.encode_float(&frame, &mut buf).map_err(|e| e.to_string())?;
            samples.push((buf[..n].to_vec(), FRAME as u32, 0i64, true));
            i += step;
        }
        if samples.is_empty() {
            return Err("it's empty".into());
        }
        Ok(OutTrack { video: None, opus: Some((ch as u16, mp4::build_dops(ch as u8, pre_skip, 48_000))), timescale: 48_000, samples })
    }

    fn decode_aac<R: Read + Seek>(t: &Track, asc: &[u8], r: &mut R) -> Result<(Vec<f32>, u32, usize), String> {
        let mut params = AudioCodecParameters::new();
        params.for_codec(CODEC_ID_AAC).with_extra_data(asc.to_vec().into_boxed_slice());
        if t.sample_rate > 0 {
            params.with_sample_rate(t.sample_rate);
        }
        let mut dec = AacDecoder::try_new(&params, &AudioDecoderOptions::default()).map_err(|e| format!("AAC: {e}"))?;
        let mut out = Vec::new();
        let mut rate = t.sample_rate;
        let mut ch = t.channels.max(1) as usize;
        let mut tmp: Vec<f32> = Vec::new();
        for s in &t.samples {
            let data = mp4::sample_bytes(r, s).map_err(|_| "unreadable".to_string())?;
            let pkt = Packet::new(t.id, Timestamp::new(s.dts as i64), Duration::new(1024), data);
            if let Ok(buf) = dec.decode(&pkt) {
                rate = buf.spec().rate();
                ch = buf.spec().channels().count().max(1);
                buf.copy_to_vec_interleaved(&mut tmp);
                out.extend_from_slice(&tmp);
            }
            if out.len() > 48_000 * 2 * 310 {
                break;
            }
        }
        if out.is_empty() || rate == 0 {
            return Err("it couldn't be read".into());
        }
        Ok((out, rate, ch))
    }

    fn decode_opus<R: Read + Seek>(t: &Track, dops: &[u8], r: &mut R) -> Result<(Vec<f32>, u32, usize), String> {
        let ch = dops.get(1).copied().unwrap_or(1).clamp(1, 2) as usize;
        let channels = if ch == 2 { opus::Channels::Stereo } else { opus::Channels::Mono };
        let mut dec = opus::Decoder::new(48_000, channels).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        let mut buf = vec![0f32; 5_760 * ch];
        for s in &t.samples {
            let data = mp4::sample_bytes(r, s).map_err(|_| "unreadable".to_string())?;
            if let Ok(n) = dec.decode_float(&data, &mut buf, false) {
                out.extend_from_slice(&buf[..n * ch]);
            }
        }
        let skip = (u16::from_be_bytes([dops.get(2).copied().unwrap_or(0), dops.get(3).copied().unwrap_or(0)]) as usize * ch).min(out.len());
        out.drain(..skip);
        Ok((out, 48_000, ch))
    }
}

/// Size of the picture a source of these dimensions becomes (for the UI).
pub fn describe(t: &Track) -> (u32, u32) {
    target_size(t.width, t.height)
}
