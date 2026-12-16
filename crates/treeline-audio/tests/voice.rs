//! Voice without sound hardware: encoding, voice notes, Shield, resampling.

use treeline_audio::codec::{Resampler, VoiceDecoder, VoiceEncoder, FRAME, RATE};
use treeline_audio::voicenote::{decode_clip, VoiceNoteRecorder, MAX_NOTE_MS};

fn tone(hz: f32, ms: usize) -> Vec<i16> {
    let n = RATE as usize * ms / 1_000;
    (0..n).map(|i| ((i as f32 * hz * std::f32::consts::TAU / RATE as f32).sin() * 12_000.0) as i16).collect()
}

/// Estimates the main pitch from zero crossings.
fn pitch(pcm: &[i16]) -> f32 {
    let crossings = pcm.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
    crossings as f32 / 2.0 / (pcm.len() as f32 / RATE as f32)
}

#[test]
fn a_recorded_voice_note_is_a_clip_shield_accepts_and_plays_back_true() {
    let mut rec = VoiceNoteRecorder::new().unwrap();
    let input = tone(440.0, 2_000);
    for chunk in input.chunks(700) {
        // odd-sized chunks, like a real microphone
        assert!(rec.push(chunk).unwrap());
    }
    assert_eq!(rec.duration_ms(), 2_000);
    assert!(rec.loudest() > 50);
    let file = rec.finish().unwrap();
    assert!(file.len() < 10_000, "2 s of voice is small: {} bytes", file.len());

    // The sender's own Shield check accepts it as a voice clip.
    let v = treeline_shield::Shield::new().check_outgoing("voice-note.opus", &file);
    let treeline_shield::Verdict::Clean(clean) = v else { panic!("Shield refused a real voice note: {v:?}") };

    // And it plays back as the same sound.
    let pcm = decode_clip(&clean.bytes).unwrap();
    let secs = pcm.len() as f32 / RATE as f32;
    assert!((1.9..2.1).contains(&secs), "{secs} s");
    let p = pitch(&pcm[4_800..pcm.len() - 4_800]);
    assert!((430.0..450.0).contains(&p), "pitch {p}");
}

#[test]
fn voice_notes_stop_at_three_minutes() {
    let mut rec = VoiceNoteRecorder::new().unwrap();
    let second = vec![0i16; RATE as usize];
    let mut ok = true;
    for _ in 0..200 {
        ok = rec.push(&second).unwrap();
        if !ok {
            break;
        }
    }
    assert!(!ok);
    assert_eq!(rec.duration_ms(), MAX_NOTE_MS);
}

#[test]
fn live_frames_round_trip_and_lost_frames_are_concealed() {
    let mut enc = VoiceEncoder::new().unwrap();
    let mut dec = VoiceDecoder::new().unwrap();
    let input = tone(300.0, 1_000);
    let mut out = Vec::new();
    for (i, f) in input.chunks(FRAME).enumerate() {
        let pkt = enc.encode(f).unwrap();
        assert!(pkt.len() <= treeline_spaces::protocol::MAX_FRAME_BYTES);
        // Every 10th frame is lost on the way: the decoder fills the gap.
        let pcm = if i % 10 == 5 { dec.decode(None).unwrap() } else { dec.decode(Some(&pkt)).unwrap() };
        assert_eq!(pcm.len(), FRAME);
        out.extend(pcm);
    }
    let p = pitch(&out[4_800..]);
    assert!((290.0..310.0).contains(&p), "pitch {p}");
}

#[test]
fn a_real_recorded_voice_clip_decodes() {
    let clip = include_bytes!("../../treeline-shield/tests/fixtures/voice.opus");
    let pcm = decode_clip(clip).unwrap();
    assert!(pcm.len() > RATE as usize * 2, "about 3 s of speech");
    assert!(pcm.iter().any(|s| s.unsigned_abs() > 1_000), "not silence");
}

#[test]
fn resampling_keeps_pitch_and_length_across_chunks() {
    // A 44.1 kHz microphone, read in uneven chunks, becomes 48 kHz.
    let src_rate = 44_100u32;
    let n = src_rate as usize; // 1 s
    let input: Vec<f32> = (0..n).map(|i| (i as f32 * 500.0 * std::f32::consts::TAU / src_rate as f32).sin() * 0.5).collect();
    let mut r = Resampler::new(src_rate, RATE);
    let mut out = Vec::new();
    for c in input.chunks(441 + 7) {
        r.process(c, &mut out);
    }
    assert!((out.len() as i64 - RATE as i64).abs() < 5, "{} samples", out.len());
    let pcm: Vec<i16> = out.iter().map(|s| (s * 30_000.0) as i16).collect();
    let p = pitch(&pcm);
    assert!((495.0..505.0).contains(&p), "pitch {p}");
    // No clicks at chunk joins: neighbouring samples stay close.
    assert!(out.windows(2).all(|w| (w[0] - w[1]).abs() < 0.05));
}
