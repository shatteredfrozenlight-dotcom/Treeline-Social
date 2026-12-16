//! The host's recording of a Space, as it happens: every voice packet in
//! the room put on one timeline, and what the stage looked like when.
//!
//! Only the host's device keeps a tape, and only while recording is on
//! (which every listener sees as the red "Recorded" banner, and which each
//! speaker has to accept). Switching recording off and on again leaves the
//! off part out: the tape's clock only runs while it's on.
//!
//! The tape holds the Opus packets exactly as they were sent (signed and
//! checked on the way in), so nothing is lost or re-compressed while the
//! Space is live. Turning it into a video happens on the device afterwards
//! (see `treeline_video::spacerec`).

use std::collections::HashMap;

use treeline_core::identity::KeyId;

use crate::protocol::RoomState;

/// How much voice a tape keeps (about 4½ hours at Treeline's voice bitrate).
pub const TAPE_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Opus frame length in Spaces.
pub const FRAME_MS: u32 = 20;

/// One 20 ms Opus frame, placed on the tape.
#[derive(Clone, Debug)]
pub struct TapeFrame {
    /// Milliseconds since the tape started (recording time only).
    pub at_ms: u32,
    pub speaker: KeyId,
    /// The speaker's speaking session (a new one restarts their decoder).
    pub session: u32,
    pub data: Vec<u8>,
}

/// A frame as kept while live: its time on the speaker's own clock, and
/// which anchor turns that into tape time (anchors only get better as more
/// packets arrive, so placing is done when the tape is read).
#[derive(Clone, Debug)]
struct Kept {
    anchor: u32,
    offset_ms: u32,
    speaker: KeyId,
    session: u32,
    data: Vec<u8>,
}

/// What the stage looked like from this moment on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageMark {
    pub at_ms: u32,
    pub host: KeyId,
    /// On stage, host first.
    pub speakers: Vec<KeyId>,
    pub floor: Option<KeyId>,
    pub listeners: u32,
}

#[derive(Clone, Debug)]
pub struct Tape {
    pub title: String,
    /// Wall-clock time recording first started (seconds).
    pub started_at: u64,
    frames: Vec<Kept>,
    pub stage: Vec<StageMark>,
    /// The tape filled up and stopped taking voice.
    pub full: bool,
    bytes: usize,
    /// Recording time banked before the current stretch, and when the
    /// current stretch began (None while recording is off).
    banked_ms: u64,
    on_since_ms: Option<u64>,
    /// Tape time of each speaking stretch's capture-clock zero (the earliest
    /// estimate wins), so packets land where they were spoken, not when the
    /// network happened to deliver them. One per (speaker, session) per
    /// stretch of recording.
    anchors: Vec<i64>,
    anchor_ix: HashMap<(KeyId, u32), u32>,
    listeners: u32,
}

impl Tape {
    pub fn new(title: &str, now_ms: u64) -> Tape {
        Tape {
            title: title.to_string(),
            started_at: now_ms / 1_000,
            frames: Vec::new(),
            stage: Vec::new(),
            full: false,
            bytes: 0,
            banked_ms: 0,
            on_since_ms: Some(now_ms),
            anchors: Vec::new(),
            anchor_ix: HashMap::new(),
            listeners: 0,
        }
    }

    pub fn is_on(&self) -> bool {
        self.on_since_ms.is_some()
    }

    /// Recording paused (the host switched it off). Nothing is taken until
    /// [`Tape::resume`].
    pub fn pause(&mut self, now_ms: u64) {
        if let Some(s) = self.on_since_ms.take() {
            self.banked_ms += now_ms.saturating_sub(s);
        }
        self.anchor_ix.clear();
    }

    pub fn resume(&mut self, now_ms: u64) {
        if self.on_since_ms.is_none() {
            self.on_since_ms = Some(now_ms);
        }
    }

    /// Recording time at wall-clock `now_ms`.
    pub fn clock(&self, now_ms: u64) -> u64 {
        self.banked_ms + self.on_since_ms.map(|s| now_ms.saturating_sub(s)).unwrap_or(0)
    }

    /// Length of the tape so far.
    pub fn length_ms(&self, now_ms: u64) -> u64 {
        let last = self.sorted_frames().last().map(|f| (f.at_ms + FRAME_MS) as u64).unwrap_or(0);
        self.clock(now_ms).max(last)
    }

    /// Voice frames kept so far.
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Voice heard (or spoken by the host): `frames` were captured from
    /// `ts_ms` on the speaker's clock, and arrived at `now_ms`.
    pub fn audio(&mut self, speaker: KeyId, session: u32, ts_ms: u32, frames: &[Vec<u8>], now_ms: u64) {
        if self.on_since_ms.is_none() || self.full {
            return;
        }
        if self.anchors.len() >= 100_000 {
            return;
        }
        let clock_now = self.clock(now_ms) as i64;
        let estimate = clock_now - ts_ms as i64;
        let next = self.anchors.len() as u32;
        let ix = *self.anchor_ix.entry((speaker, session)).or_insert(next);
        if ix == next {
            self.anchors.push(estimate);
        }
        let a = &mut self.anchors[ix as usize];
        *a = (*a).min(estimate);
        for (i, f) in frames.iter().enumerate() {
            if self.bytes + f.len() > TAPE_MAX_BYTES {
                self.full = true;
                return;
            }
            self.bytes += f.len();
            let offset_ms = ts_ms.saturating_add(i as u32 * FRAME_MS);
            self.frames.push(Kept { anchor: ix, offset_ms, speaker, session, data: f.clone() });
        }
    }

    /// The room's state changed (or the audience did).
    pub fn stage(&mut self, s: &RoomState, now_ms: u64) {
        self.mark(Some(s), None, now_ms);
    }

    pub fn listeners(&mut self, n: u32, now_ms: u64) {
        if n != self.listeners {
            self.mark(None, Some(n), now_ms);
        }
    }

    fn mark(&mut self, s: Option<&RoomState>, listeners: Option<u32>, now_ms: u64) {
        if let Some(n) = listeners {
            self.listeners = n;
        }
        if self.on_since_ms.is_none() {
            return;
        }
        let at_ms = self.clock(now_ms).min(u32::MAX as u64) as u32;
        let mut m = match (s, self.stage.last()) {
            (Some(s), _) => StageMark {
                at_ms,
                host: s.host.sign_pk,
                speakers: s.speakers.iter().map(|p| p.sign_pk).collect(),
                floor: s.floor,
                listeners: self.listeners,
            },
            (None, Some(last)) => StageMark { at_ms, listeners: self.listeners, ..last.clone() },
            (None, None) => return,
        };
        m.speakers.truncate(16);
        match self.stage.last_mut() {
            Some(last) if last.at_ms == at_ms => *last = m,
            Some(last) if StageMark { at_ms, ..last.clone() } == m => {}
            _ => {
                if self.stage.len() < 100_000 {
                    self.stage.push(m);
                }
            }
        }
    }

    /// Every frame placed on the tape, in time order. A frame that would
    /// land before the start (or on top of the same speaker's previous one)
    /// is dropped.
    pub fn sorted_frames(&self) -> Vec<TapeFrame> {
        let mut v: Vec<TapeFrame> = self
            .frames
            .iter()
            .filter_map(|k| {
                let at = self.anchors[k.anchor as usize] + k.offset_ms as i64;
                (0..=u32::MAX as i64).contains(&at).then(|| TapeFrame {
                    at_ms: at as u32,
                    speaker: k.speaker,
                    session: k.session,
                    data: k.data.clone(),
                })
            })
            .collect();
        v.sort_by_key(|f| (f.at_ms, f.speaker));
        v.dedup_by(|b, a| a.speaker == b.speaker && b.at_ms < a.at_ms + FRAME_MS / 2);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_land_where_they_were_spoken_and_off_time_is_cut() {
        let k = [7u8; 32];
        let mut t = Tape::new("x", 10_000);
        // Packet at ts 0 arrives 30 ms late, the next on time: both placed
        // by the speaker's clock.
        t.audio(k, 1, 0, &[vec![1], vec![2]], 10_030);
        t.audio(k, 1, 40, &[vec![3], vec![4]], 10_040);
        let at: Vec<u32> = t.sorted_frames().iter().map(|f| f.at_ms).collect();
        assert_eq!(at, vec![0, 20, 40, 60]);
        // Off for a minute: nothing taken, and the clock doesn't run.
        t.pause(10_100);
        t.audio(k, 1, 60_000, &[vec![5]], 70_000);
        t.resume(70_100);
        assert_eq!(t.clock(70_200), 200);
        t.audio(k, 2, 0, &[vec![6]], 70_200);
        let f = t.sorted_frames();
        assert_eq!(f.len(), 5);
        assert_eq!(f[4].at_ms, 200);
    }
}
