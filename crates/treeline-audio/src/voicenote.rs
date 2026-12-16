//! Voice notes: record to a standard Ogg Opus file, and decode one to play.

use treeline_spaces::recorder::OggOpusWriter;

use crate::codec::{VoiceDecoder, VoiceEncoder, FRAME};
use crate::AudioError;

/// Longest voice note: 3 minutes (about 70 KB).
pub const MAX_NOTE_MS: u64 = 3 * 60 * 1_000;

pub struct VoiceNoteRecorder {
    enc: VoiceEncoder,
    writer: OggOpusWriter,
    pending: Vec<i16>,
    frames: u64,
    loudest: u8,
}

impl VoiceNoteRecorder {
    pub fn new() -> Result<Self, AudioError> {
        Ok(VoiceNoteRecorder { enc: VoiceEncoder::new()?, writer: OggOpusWriter::new(1), pending: Vec::new(), frames: 0, loudest: 0 })
    }

    /// Adds microphone audio (48 kHz mono). Returns false once the note is
    /// full: stop and keep what you have.
    pub fn push(&mut self, pcm: &[i16]) -> Result<bool, AudioError> {
        self.pending.extend_from_slice(pcm);
        while self.pending.len() >= FRAME {
            if self.duration_ms() >= MAX_NOTE_MS {
                self.pending.clear();
                return Ok(false);
            }
            let frame: Vec<i16> = self.pending.drain(..FRAME).collect();
            self.loudest = self.loudest.max(crate::codec::level(&frame));
            let pkt = self.enc.encode(&frame)?;
            self.writer.push(&pkt);
            self.frames += 1;
        }
        Ok(self.duration_ms() < MAX_NOTE_MS)
    }

    pub fn duration_ms(&self) -> u64 {
        self.frames * 20
    }

    /// Loudest moment so far (0-100): 0 means the microphone gave silence.
    pub fn loudest(&self) -> u8 {
        self.loudest
    }

    /// Closes the file. The last partial frame is padded with silence.
    pub fn finish(mut self) -> Result<Vec<u8>, AudioError> {
        if !self.pending.is_empty() && self.duration_ms() < MAX_NOTE_MS {
            self.pending.resize(FRAME, 0);
            let frame = std::mem::take(&mut self.pending);
            let pkt = self.enc.encode(&frame)?;
            self.writer.push(&pkt);
            self.frames += 1;
        }
        Ok(self.writer.finish())
    }
}

/// Decodes an Ogg Opus clip to 48 kHz mono samples. Run untrusted clips
/// through Shield first; this only plays what's already been checked.
pub fn decode_clip(bytes: &[u8]) -> Result<Vec<i16>, AudioError> {
    let (channels, pre_skip, packets) = treeline_shield::opus::audio_packets(bytes).map_err(|e| AudioError::BadClip(format!("{e:?}")))?;
    let mut dec = VoiceDecoder::with_channels(channels)?;
    let mut out = Vec::new();
    for p in &packets {
        out.extend(dec.decode(Some(p))?);
    }
    let skip = (pre_skip as usize).min(out.len());
    out.drain(..skip);
    Ok(out)
}
