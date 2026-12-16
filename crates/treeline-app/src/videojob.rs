//! Preparing a video in the background. Shrinking and rebuilding a video
//! takes a while (roughly half its length on a computer), so it runs on its
//! own thread with progress and a cancel button, while the mesh keeps going.
//! When it's done the app hands the result to [`crate::session::Session::attach`],
//! where Shield checks it like every file.

use std::io::{Read, Seek};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use treeline_video::{prepare, Prepared};

/// Is this file a video (MP4/MOV)? Checked from its bytes, not its name.
pub fn looks_like_video(head: &[u8]) -> bool {
    head.len() >= 8 && &head[4..8] == b"ftyp"
}

enum State {
    Running,
    Done(Prepared),
    Failed(String),
    Taken,
}

/// One video being prepared.
#[derive(Clone)]
pub struct VideoJob {
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
}

impl VideoJob {
    /// Starts preparing `source` on a new thread.
    pub fn start<R: Read + Seek + Send + 'static>(mut source: R) -> VideoJob {
        let job = VideoJob { progress: Arc::new(AtomicU32::new(0)), cancel: Arc::new(AtomicBool::new(false)), state: Arc::new(Mutex::new(State::Running)) };
        let j = job.clone();
        std::thread::Builder::new()
            .name("treeline-video".into())
            .spawn(move || {
                let r = prepare(&mut source, &mut |f| {
                    j.progress.store((f * 1000.0) as u32, Ordering::Relaxed);
                    !j.cancel.load(Ordering::Relaxed)
                });
                let s = match r {
                    Ok(p) => State::Done(p),
                    Err(e) => State::Failed(e.to_string()),
                };
                *j.state.lock().unwrap_or_else(|e| e.into_inner()) = s;
            })
            .expect("start the video thread");
        job
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// 0.0 to 1.0.
    pub fn progress(&self) -> f32 {
        self.progress.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// The finished video, once (None while running, and after it's taken).
    pub fn take(&self) -> Option<Result<Prepared, String>> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match std::mem::replace(&mut *s, State::Taken) {
            State::Running => {
                *s = State::Running;
                None
            }
            State::Done(p) => Some(Ok(p)),
            State::Failed(m) => Some(Err(m)),
            State::Taken => None,
        }
    }

    pub fn status_json(&self) -> Value {
        json!({ "progress": self.progress() })
    }
}
