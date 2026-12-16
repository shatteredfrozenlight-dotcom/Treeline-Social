//! Opus voice: 48 kHz, mono, 20 ms frames.

use crate::AudioError;

pub const RATE: u32 = 48_000;
/// Samples in one 20 ms frame at 48 kHz.
pub const FRAME: usize = 960;
/// Voice bitrate: clear speech, about 3 KB a second.
pub const BITRATE: i32 = 24_000;
/// Spaces refuse frames bigger than this; the encoder is held under it.
pub const MAX_PACKET: usize = treeline_spaces::protocol::MAX_FRAME_BYTES;

pub struct VoiceEncoder {
    enc: opus::Encoder,
}

impl VoiceEncoder {
    pub fn new() -> Result<Self, AudioError> {
        let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip)?;
        enc.set_bitrate(opus::Bitrate::Bits(BITRATE))?;
        Ok(VoiceEncoder { enc })
    }

    /// Encodes exactly one 20 ms frame.
    pub fn encode(&mut self, pcm: &[i16]) -> Result<Vec<u8>, AudioError> {
        if pcm.len() != FRAME {
            return Err(AudioError::Codec("a frame is 960 samples".into()));
        }
        let mut out = vec![0u8; MAX_PACKET];
        let n = self.enc.encode(pcm, &mut out)?;
        out.truncate(n);
        Ok(out)
    }
}

pub struct VoiceDecoder {
    dec: opus::Decoder,
    channels: usize,
}

impl VoiceDecoder {
    pub fn new() -> Result<Self, AudioError> {
        Self::with_channels(1)
    }

    pub fn with_channels(channels: u8) -> Result<Self, AudioError> {
        let ch = if channels == 2 { opus::Channels::Stereo } else { opus::Channels::Mono };
        Ok(VoiceDecoder { dec: opus::Decoder::new(RATE, ch)?, channels: channels.clamp(1, 2) as usize })
    }

    /// Decodes one packet to mono 48 kHz. `None` = the packet was lost: Opus
    /// fills the gap with a plausible continuation (20 ms).
    pub fn decode(&mut self, packet: Option<&[u8]>) -> Result<Vec<i16>, AudioError> {
        // Up to 120 ms per packet.
        let mut out = vec![0i16; 5_760 * self.channels];
        let n = match packet {
            Some(p) => self.dec.decode(p, &mut out, false)?,
            None => self.dec.decode(&[], &mut out[..FRAME * self.channels], false)?,
        };
        out.truncate(n * self.channels);
        if self.channels == 2 {
            Ok(out.chunks_exact(2).map(|c| ((c[0] as i32 + c[1] as i32) / 2) as i16).collect())
        } else {
            Ok(out)
        }
    }
}

/// Simple linear resampler for voice (device rate <-> 48 kHz). Keeps its
/// place between calls so chunks join without clicks.
#[derive(Clone, Debug)]
pub struct Resampler {
    step: f64,
    pos: f64,
    last: f32,
    passthrough: bool,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Resampler { step: from as f64 / to as f64, pos: 0.0, last: 0.0, passthrough: from == to }
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.passthrough {
            out.extend_from_slice(input);
            return;
        }
        if input.is_empty() {
            return;
        }
        let n = input.len() as f64;
        // Index -1 is the last sample of the previous chunk.
        let at = |i: isize| if i < 0 { self.last } else { input[i as usize] };
        while self.pos < n - 1.0 {
            let i = self.pos.floor();
            let frac = (self.pos - i) as f32;
            let (a, b) = (at(i as isize), at(i as isize + 1));
            out.push(a + (b - a) * frac);
            self.pos += self.step;
        }
        self.pos -= n;
        self.last = input[input.len() - 1];
    }
}

pub fn to_f32(s: i16) -> f32 {
    s as f32 / 32_768.0
}

pub fn to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32_767.0) as i16
}

/// Loudest sample in a frame, 0 to 100, for the level meter.
pub fn level(pcm: &[i16]) -> u8 {
    let peak = pcm.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0) as f32 / 32_768.0;
    // Perceptual-ish: quiet speech still moves the meter.
    (peak.sqrt() * 100.0).round().min(100.0) as u8
}
