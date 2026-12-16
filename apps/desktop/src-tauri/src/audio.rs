//! Sound for the desktop app: the microphone and speaker in Spaces, voice
//! notes, and playing voice clips. Devices open only when needed and the
//! microphone is released the moment it isn't.

use std::collections::HashMap;

use serde_json::{json, Value};
use treeline_audio::codec::{VoiceDecoder, VoiceEncoder};
use treeline_audio::device::{Mic, Speaker};
use treeline_audio::voicenote::{decode_clip, VoiceNoteRecorder};
use treeline_core::identity::KeyId;
use treeline_net::service::Service;
use treeline_spaces::jitter::Playout;
use treeline_spaces::SpaceError;

/// The speaker source used for voice clips (live voices use their key).
const CLIP_SOURCE: u64 = u64::MAX;
/// Re-ask for the floor if the request seems lost.
const FLOOR_RETRY_MS: u64 = 3_000;
/// Opus frames per live packet (2 x 20 ms).
const FRAMES_PER_PACKET: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MicUse {
    Off,
    Space,
    Note,
}

struct Playing {
    hash: String,
    dur_ms: u64,
}

pub struct Audio {
    speaker: Option<Speaker>,
    mic: Option<Mic>,
    mic_use: MicUse,
    /// In a Space: this person asked to speak (live now, or waiting their turn).
    wants_mic: bool,
    last_floor_ask: u64,
    enc: Option<VoiceEncoder>,
    unsent: Vec<Vec<u8>>,
    /// Capture clock for live audio: start time and frames sent.
    clock0: u64,
    sent_frames: u64,
    decoders: HashMap<KeyId, VoiceDecoder>,
    note: Option<VoiceNoteRecorder>,
    note_full: bool,
    playing: Option<Playing>,
    pub last_error: Option<String>,
}

fn source(k: &KeyId) -> u64 {
    u64::from_le_bytes(k[..8].try_into().unwrap_or([0; 8])) & !1 // never CLIP_SOURCE
}

impl Audio {
    pub fn new() -> Self {
        Audio {
            speaker: None,
            mic: None,
            mic_use: MicUse::Off,
            wants_mic: false,
            last_floor_ask: 0,
            enc: None,
            unsent: Vec::new(),
            clock0: 0,
            sent_frames: 0,
            decoders: HashMap::new(),
            note: None,
            note_full: false,
            playing: None,
            last_error: None,
        }
    }

    fn speaker(&mut self) -> Option<&Speaker> {
        if self.speaker.is_none() {
            match Speaker::open() {
                Ok(s) => {
                    self.speaker = Some(s);
                    self.last_error = None;
                }
                Err(e) => {
                    if self.last_error.is_none() {
                        eprintln!("treeline: {e}");
                    }
                    self.last_error = Some(format!("Can't play sound: {e}"));
                }
            }
        }
        self.speaker.as_ref()
    }

    fn close_mic(&mut self) {
        self.mic = None;
        self.mic_use = MicUse::Off;
        self.unsent.clear();
    }

    // ---------- Spaces ----------

    /// "Open mic": takes the floor if it's free, or a place in line.
    pub fn open_space_mic(&mut self, svc: &mut Service, now_ms: u64) -> Result<(), String> {
        if self.mic_use == MicUse::Note {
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

    /// "Close mic" (or leave the line): gives the floor back.
    pub fn close_space_mic(&mut self, svc: &mut Service, now_ms: u64) -> Result<(), String> {
        self.wants_mic = false;
        if self.mic_use == MicUse::Space {
            self.close_mic();
        }
        match svc.release_floor(now_ms / 1_000) {
            Ok(()) | Err(SpaceError::NoState) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn space_json(&self, svc: &Service) -> Value {
        json!({
            "wants": self.wants_mic,
            "live": self.mic_use == MicUse::Space,
            "level": if self.mic_use == MicUse::Space { self.mic.as_ref().map(|m| m.level()).unwrap_or(0) } else { 0 },
            "place_in_line": svc.place_in_line(),
            "has_floor": svc.has_floor(),
            "needs_ok": svc.space_needs_recording_ok(),
            "error": self.last_error,
        })
    }

    // ---------- Voice notes ----------

    pub fn note_start(&mut self) -> Result<(), String> {
        if self.mic_use == MicUse::Space || self.wants_mic {
            return Err("Your mic is in use in a Space.".into());
        }
        let rec = VoiceNoteRecorder::new().map_err(|e| e.to_string())?;
        let mic = Mic::open().map_err(|e| format!("Can't use the microphone: {e}"))?;
        self.mic = Some(mic);
        self.mic_use = MicUse::Note;
        self.note = Some(rec);
        self.note_full = false;
        Ok(())
    }

    /// Stops recording; returns the Ogg Opus file, its length, and whether
    /// the microphone heard anything at all.
    pub fn note_stop(&mut self) -> Result<(Vec<u8>, u64, bool), String> {
        if self.mic_use == MicUse::Note {
            self.drain_note();
            self.close_mic();
        }
        let rec = self.note.take().ok_or("Not recording.")?;
        let ms = rec.duration_ms();
        let heard = rec.loudest() > 2;
        if ms < 500 {
            return Err("That was too short. Hold on a moment longer.".into());
        }
        Ok((rec.finish().map_err(|e| e.to_string())?, ms, heard))
    }

    pub fn note_cancel(&mut self) {
        if self.mic_use == MicUse::Note {
            self.close_mic();
        }
        self.note = None;
    }

    pub fn note_json(&self) -> Value {
        match &self.note {
            Some(r) => json!({
                "recording": true,
                "ms": r.duration_ms(),
                "level": self.mic.as_ref().map(|m| m.level()).unwrap_or(0),
                "full": self.note_full,
            }),
            None => json!({ "recording": false }),
        }
    }

    fn drain_note(&mut self) {
        let (Some(mic), Some(rec)) = (self.mic.as_ref(), self.note.as_mut()) else { return };
        for f in mic.frames() {
            match rec.push(&f) {
                Ok(true) => {}
                _ => self.note_full = true,
            }
        }
    }

    // ---------- Playing clips ----------

    pub fn play_clip(&mut self, hash: String, checked_bytes: &[u8]) -> Result<u64, String> {
        let pcm = decode_clip(checked_bytes).map_err(|e| e.to_string())?;
        let dur_ms = pcm.len() as u64 * 1_000 / treeline_audio::codec::RATE as u64;
        let sp = self.speaker().ok_or("No speaker or headphones found.")?;
        sp.clear(CLIP_SOURCE);
        sp.push(CLIP_SOURCE, &pcm, false);
        self.playing = Some(Playing { hash, dur_ms });
        Ok(dur_ms)
    }

    pub fn stop_clip(&mut self) {
        if let Some(sp) = self.speaker.as_ref() {
            sp.clear(CLIP_SOURCE);
        }
        self.playing = None;
    }

    pub fn playback_json(&self) -> Value {
        match (&self.playing, &self.speaker) {
            (Some(p), Some(sp)) => {
                let left = sp.queued_ms(CLIP_SOURCE).min(p.dur_ms);
                json!({ "hash": p.hash, "pos_ms": p.dur_ms - left, "dur_ms": p.dur_ms })
            }
            _ => Value::Null,
        }
    }

    // ---------- Every tick ----------

    /// Runs every 25 ms on the background thread. Returns events for the window.
    pub fn tick(&mut self, svc: &mut Service, now_ms: u64) -> Vec<Value> {
        let mut events = Vec::new();

        if self.mic_use == MicUse::Note {
            let was_full = self.note_full;
            self.drain_note();
            if self.note_full && !was_full {
                events.push(json!({ "type": "note_full" }));
            }
        }

        if let Some(p) = &self.playing
            && self.speaker.as_ref().is_none_or(|s| s.queued_ms(CLIP_SOURCE) == 0)
        {
            events.push(json!({ "type": "playback_ended", "hash": p.hash }));
            self.playing = None;
        }

        if svc.in_space().is_none() {
            if self.mic_use == MicUse::Space {
                self.close_mic();
            }
            self.wants_mic = false;
            self.decoders.clear();
            return events;
        }

        // Voices: decode whoever has the floor and play them.
        let out = svc.space_playout(now_ms);
        if !out.is_empty() && self.speaker().is_some() {
            for (k, p) in out {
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
                if let (Ok(pcm), Some(sp)) = (pcm, self.speaker.as_ref()) {
                    sp.push(source(&k), &pcm, true);
                }
            }
        }

        // My mic.
        let has_floor = svc.has_floor();
        if self.mic_use == MicUse::Space && !has_floor {
            // The turn ended: closed by me, passed on after silence, or by the host.
            self.close_mic();
            self.wants_mic = false;
            events.push(json!({ "type": "mic", "state": "closed" }));
        }
        if self.wants_mic && !has_floor && svc.place_in_line().is_none() && now_ms.saturating_sub(self.last_floor_ask) >= FLOOR_RETRY_MS {
            self.last_floor_ask = now_ms;
            let _ = svc.request_floor(now_ms / 1_000);
        }
        if self.wants_mic && has_floor && self.mic_use == MicUse::Off {
            match (Mic::open(), self.enc.take().map(Ok).unwrap_or_else(VoiceEncoder::new)) {
                (Ok(mic), Ok(enc)) => {
                    self.mic = Some(mic);
                    self.enc = Some(enc);
                    self.mic_use = MicUse::Space;
                    self.clock0 = now_ms;
                    self.sent_frames = 0;
                    events.push(json!({ "type": "mic", "state": "live" }));
                }
                (Err(e), _) => {
                    self.wants_mic = false;
                    let _ = svc.release_floor(now_ms / 1_000);
                    events.push(json!({ "type": "mic", "state": "error", "message": format!("Can't use the microphone: {e}") }));
                }
                (_, Err(e)) => {
                    self.wants_mic = false;
                    let _ = svc.release_floor(now_ms / 1_000);
                    events.push(json!({ "type": "mic", "state": "error", "message": e.to_string() }));
                }
            }
        }
        if self.mic_use == MicUse::Space {
            let frames = self.mic.as_ref().map(|m| m.frames()).unwrap_or_default();
            if let Some(enc) = self.enc.as_mut() {
                for f in frames {
                    if let Ok(pkt) = enc.encode(&f) {
                        self.unsent.push(pkt);
                    }
                }
            }
            // Keep the capture clock honest: if frames were lost, jump forward.
            let capture_ms = self.clock0 + self.sent_frames * 20;
            if now_ms > capture_ms + 500 {
                self.sent_frames = (now_ms - self.clock0) / 20;
            }
            while self.unsent.len() >= FRAMES_PER_PACKET {
                let batch: Vec<Vec<u8>> = self.unsent.drain(..FRAMES_PER_PACKET).collect();
                let n = batch.len() as u64;
                let at = self.clock0 + self.sent_frames * 20;
                match svc.speak(batch, at) {
                    Ok(()) => {}
                    Err(SpaceError::RecordingNotAcknowledged) => {
                        // The host started recording mid-turn: stop, and
                        // let the speaker decide before going on.
                        self.close_mic();
                        self.wants_mic = false;
                        let _ = svc.release_floor(now_ms / 1_000);
                        events.push(json!({ "type": "mic", "state": "needs_ok" }));
                        break;
                    }
                    Err(_) => {}
                }
                self.sent_frames += n;
            }
        }
        events
    }
}
