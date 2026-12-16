//! Sound for apps that bring their own microphone and speaker (Android's
//! AudioRecord and AudioTrack). The app pushes 48 kHz mono samples in and
//! pulls samples out; this does the rest: voice notes, one-voice-at-a-time
//! Spaces with Opus, and the floor.

use std::collections::{HashMap, VecDeque};

use serde_json::{json, Value};
use treeline_audio::codec::{level, VoiceDecoder, VoiceEncoder, FRAME, RATE};
use treeline_audio::voicenote::{decode_clip, VoiceNoteRecorder};
use treeline_core::identity::KeyId;
use treeline_net::service::Service;
use treeline_spaces::jitter::Playout;
use treeline_spaces::SpaceError;

const FLOOR_RETRY_MS: u64 = 3_000;
const FRAMES_PER_PACKET: usize = 2;
/// Most live audio kept waiting for the speaker (keeps voices in real time).
const MAX_OUT: usize = RATE as usize * 600 / 1_000;
/// Most captured audio kept waiting to be encoded.
const MAX_IN: usize = RATE as usize * 2;

pub struct Voice {
    wants_mic: bool,
    live: bool,
    last_floor_ask: u64,
    enc: Option<VoiceEncoder>,
    captured: VecDeque<i16>,
    unsent: Vec<Vec<u8>>,
    clock0: u64,
    sent_frames: u64,
    decoders: HashMap<KeyId, VoiceDecoder>,
    out: VecDeque<i16>,
    note: Option<VoiceNoteRecorder>,
    note_full: bool,
    level: u8,
    pub last_error: Option<String>,
}

impl Default for Voice {
    fn default() -> Self {
        Self::new()
    }
}

impl Voice {
    pub fn new() -> Self {
        Voice {
            wants_mic: false,
            live: false,
            last_floor_ask: 0,
            enc: None,
            captured: VecDeque::new(),
            unsent: Vec::new(),
            clock0: 0,
            sent_frames: 0,
            decoders: HashMap::new(),
            out: VecDeque::new(),
            note: None,
            note_full: false,
            level: 0,
            last_error: None,
        }
    }

    /// The app should be recording from the microphone right now.
    pub fn mic_wanted(&self) -> bool {
        self.live || self.note.is_some()
    }

    /// Samples from the microphone (48 kHz mono). Ignored unless recording.
    pub fn push_mic(&mut self, pcm: &[i16]) {
        if pcm.is_empty() {
            return;
        }
        self.level = level(pcm);
        if let Some(rec) = self.note.as_mut() {
            if !matches!(rec.push(pcm), Ok(true)) {
                self.note_full = true;
            }
        } else if self.live {
            self.captured.extend(pcm.iter().copied());
            while self.captured.len() > MAX_IN {
                self.captured.pop_front();
            }
        }
    }

    /// Up to `max` samples of voices to play now.
    pub fn take_speaker(&mut self, max: usize) -> Vec<i16> {
        let n = max.min(self.out.len());
        self.out.drain(..n).collect()
    }

    // ---------- Spaces ----------

    pub fn open_space_mic(&mut self, svc: &mut Service, now_ms: u64) -> Result<(), String> {
        if self.note.is_some() {
            return Err("Finish your voice note first.".into());
        }
        if svc.space_needs_recording_ok() {
            return Err("The host is recording. Tap \u{201c}I'm OK to speak\u{201d} first.".into());
        }
        svc.request_floor(now_ms / 1_000).map_err(|e| e.to_string())?;
        self.wants_mic = true;
        self.last_floor_ask = now_ms;
        Ok(())
    }

    pub fn close_space_mic(&mut self, svc: &mut Service, now_ms: u64) -> Result<(), String> {
        self.wants_mic = false;
        self.live = false;
        self.captured.clear();
        self.unsent.clear();
        match svc.release_floor(now_ms / 1_000) {
            Ok(()) | Err(SpaceError::NoState) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn space_json(&self, svc: &Service) -> Value {
        json!({
            "wants": self.wants_mic,
            "live": self.live,
            "level": if self.live { self.level } else { 0 },
            "place_in_line": svc.place_in_line(),
            "has_floor": svc.has_floor(),
            "needs_ok": svc.space_needs_recording_ok(),
            "error": self.last_error,
        })
    }

    // ---------- Voice notes ----------

    pub fn note_start(&mut self) -> Result<(), String> {
        if self.live || self.wants_mic {
            return Err("Your mic is in use in a Space.".into());
        }
        self.note = Some(VoiceNoteRecorder::new().map_err(|e| e.to_string())?);
        self.note_full = false;
        self.level = 0;
        Ok(())
    }

    /// The finished Ogg Opus file, its length, and whether anything was heard.
    pub fn note_stop(&mut self) -> Result<(Vec<u8>, u64, bool), String> {
        let rec = self.note.take().ok_or("Not recording.")?;
        let ms = rec.duration_ms();
        let heard = rec.loudest() > 2;
        if ms < 500 {
            return Err("That was too short. Hold on a moment longer.".into());
        }
        Ok((rec.finish().map_err(|e| e.to_string())?, ms, heard))
    }

    pub fn note_cancel(&mut self) {
        self.note = None;
    }

    pub fn note_json(&self) -> Value {
        match &self.note {
            Some(r) => json!({ "recording": true, "ms": r.duration_ms(), "level": self.level, "full": self.note_full }),
            None => json!({ "recording": false }),
        }
    }

    /// A voice clip as 48 kHz mono samples, for the app's player.
    pub fn decode(checked_bytes: &[u8]) -> Result<Vec<i16>, String> {
        decode_clip(checked_bytes).map_err(|e| e.to_string())
    }

    // ---------- Every tick ----------

    pub fn tick(&mut self, svc: &mut Service, now_ms: u64) -> Vec<Value> {
        let mut events = Vec::new();
        if self.note_full && self.note.is_some() {
            events.push(json!({ "type": "note_full" }));
        }
        if svc.in_space().is_none() {
            self.wants_mic = false;
            self.live = false;
            self.decoders.clear();
            self.out.clear();
            return events;
        }

        // Voices: decode whoever has the floor.
        for (k, p) in svc.space_playout(now_ms) {
            let dec = match self.decoders.entry(k) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(v) => match VoiceDecoder::new() {
                    Ok(d) => v.insert(d),
                    Err(_) => continue,
                },
            };
            let pcm = match &p {
                Playout::Frame(f) => dec.decode(Some(f)),
                Playout::Lost => dec.decode(None),
            };
            if let Ok(pcm) = pcm {
                self.out.extend(pcm);
            }
        }
        while self.out.len() > MAX_OUT {
            self.out.pop_front();
        }

        // My mic.
        let has_floor = svc.has_floor();
        if self.live && !has_floor {
            self.live = false;
            self.wants_mic = false;
            self.captured.clear();
            self.unsent.clear();
            events.push(json!({ "type": "mic", "state": "closed" }));
        }
        if self.wants_mic && !has_floor && svc.place_in_line().is_none() && now_ms.saturating_sub(self.last_floor_ask) >= FLOOR_RETRY_MS {
            self.last_floor_ask = now_ms;
            let _ = svc.request_floor(now_ms / 1_000);
        }
        if self.wants_mic && has_floor && !self.live {
            match self.enc.take().map(Ok).unwrap_or_else(VoiceEncoder::new) {
                Ok(enc) => {
                    self.enc = Some(enc);
                    self.live = true;
                    self.clock0 = now_ms;
                    self.sent_frames = 0;
                    self.captured.clear();
                    events.push(json!({ "type": "mic", "state": "live" }));
                }
                Err(e) => {
                    self.wants_mic = false;
                    let _ = svc.release_floor(now_ms / 1_000);
                    events.push(json!({ "type": "mic", "state": "error", "message": e.to_string() }));
                }
            }
        }
        if self.live {
            if let Some(enc) = self.enc.as_mut() {
                while self.captured.len() >= FRAME {
                    let frame: Vec<i16> = self.captured.drain(..FRAME).collect();
                    if let Ok(pkt) = enc.encode(&frame) {
                        self.unsent.push(pkt);
                    }
                }
            }
            if now_ms > self.clock0 + self.sent_frames * 20 + 500 {
                self.sent_frames = (now_ms - self.clock0) / 20;
            }
            while self.unsent.len() >= FRAMES_PER_PACKET {
                let batch: Vec<Vec<u8>> = self.unsent.drain(..FRAMES_PER_PACKET).collect();
                let n = batch.len() as u64;
                let at = self.clock0 + self.sent_frames * 20;
                if let Err(SpaceError::RecordingNotAcknowledged) = svc.speak(batch, at) {
                    self.live = false;
                    self.wants_mic = false;
                    self.unsent.clear();
                    let _ = svc.release_floor(now_ms / 1_000);
                    events.push(json!({ "type": "mic", "state": "needs_ok" }));
                    break;
                }
                self.sent_frames += n;
            }
        }
        events
    }
}
