//! Space recordings on the host's device: when a recorded Space ends, its
//! video is made in the background and kept in the app's private folder
//! until the app has saved it where the person can find it (Videos/Treeline
//! on a computer, Movies/Treeline on a phone). Nothing is ever posted.
//!
//! A recording waiting in the private folder survives the app closing: it's
//! offered again the next time the app starts.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use treeline_core::identity::KeyId;
use treeline_spaces::tape::Tape;
use treeline_video::spacerec::{self, Look, Person};

const DIR: &str = "recordings";

fn dir(app_dir: &Path) -> PathBuf {
    app_dir.join(DIR)
}

enum State {
    Running,
    Done(String),
    Failed(String),
}

/// One recording being made.
pub struct RecordingJob {
    pub title: String,
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
}

impl RecordingJob {
    pub fn start(app_dir: &Path, tape: Tape, length_ms: u64, people: HashMap<KeyId, Person>, look: Look, utc_offset_s: i64) -> RecordingJob {
        let job = RecordingJob {
            title: tape.title.clone(),
            progress: Arc::new(AtomicU32::new(0)),
            cancel: Arc::new(AtomicBool::new(false)),
            state: Arc::new(Mutex::new(State::Running)),
        };
        let (progress, cancel, state) = (job.progress.clone(), job.cancel.clone(), job.state.clone());
        let out_dir = dir(app_dir);
        let spawned = std::thread::Builder::new().name("treeline-recording".into()).spawn(move || {
            let r = spacerec::render(&tape, length_ms, &people, look, &mut |f| {
                progress.store((f * 1000.0) as u32, Ordering::Relaxed);
                !cancel.load(Ordering::Relaxed)
            });
            let s = match r {
                Ok(rec) => {
                    let name = file_name(&tape.title, (tape.started_at as i64 + utc_offset_s).max(0) as u64);
                    // The name it really got (" (2)" if a recording of the same Space that day is already there).
                    let to = unique(&out_dir, &name);
                    let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
                    let saved = crate::store::private_dir(&out_dir).and_then(|_| crate::store::write_private(&to, &rec.mp4));
                    match saved {
                        Ok(()) => State::Done(name),
                        Err(e) => State::Failed(format!("Couldn't save the recording: {e}")),
                    }
                }
                Err(e) => State::Failed(e.to_string()),
            };
            *state.lock().unwrap_or_else(|e| e.into_inner()) = s;
        });
        if spawned.is_err() {
            *job.state.lock().unwrap_or_else(|e| e.into_inner()) = State::Failed("Couldn't start making the recording.".into());
        }
        job
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_running(&self) -> bool {
        matches!(*self.state.lock().unwrap_or_else(|e| e.into_inner()), State::Running)
    }

    pub fn json(&self) -> Value {
        match &*self.state.lock().unwrap_or_else(|e| e.into_inner()) {
            State::Running => json!({ "state": "making", "title": self.title, "pct": self.progress.load(Ordering::Relaxed) / 10 }),
            State::Done(name) => json!({ "state": "made", "title": self.title, "file": name }),
            State::Failed(e) => json!({ "state": "failed", "title": self.title, "error": e }),
        }
    }
}

/// "Treeline Space – Harbour update – 2026-11-21.mp4" (`local_secs`: the
/// start time in the device's own time zone): no folders, no characters a
/// file system would refuse.
pub fn file_name(title: &str, local_secs: u64) -> String {
    let clean: String = title
        .chars()
        .map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .filter(|w| !w.chars().all(|c| c == '.'))
        .collect::<Vec<_>>()
        .join(" ");
    let clean: String = clean.trim_start_matches('.').chars().take(60).collect();
    let clean = if clean.trim().is_empty() { "Untitled".to_string() } else { clean.trim().to_string() };
    let (y, m, d) = civil(local_secs / 86_400);
    format!("Treeline Space – {clean} – {y:04}-{m:02}-{d:02}.mp4")
}

/// A path in `dir` for `name` that doesn't overwrite anything.
pub fn unique(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, "mp4"));
    (2..10_000).map(|i| dir.join(format!("{stem} ({i}).{ext}"))).find(|p| !p.exists()).unwrap_or(p)
}

/// Finished recordings waiting to be saved by the app: (path, file name).
pub fn pending(app_dir: &Path) -> Vec<(PathBuf, String)> {
    let Ok(rd) = fs::read_dir(dir(app_dir)) else { return Vec::new() };
    let mut v: Vec<(PathBuf, String)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.ends_with(".mp4").then(|| (e.path(), name))
        })
        .collect();
    v.sort();
    v
}

/// The app saved it somewhere the person can see: drop the private copy.
/// Only files inside the recordings folder can be removed this way.
pub fn saved(app_dir: &Path, path: &Path) -> bool {
    let d = dir(app_dir);
    match (path.canonicalize(), d.canonicalize()) {
        (Ok(p), Ok(d)) if p.parent() == Some(d.as_path()) => fs::remove_file(p).is_ok(),
        _ => false,
    }
}

/// Days since 1970-01-01 to (year, month, day). (Howard Hinnant's algorithm.)
pub(crate) fn civil(days: u64) -> (i64, u32, u32) {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_safe_and_dated() {
        assert_eq!(file_name("Harbour update", 1_795_305_600), "Treeline Space – Harbour update – 2026-11-22.mp4");
        assert_eq!(file_name("../../etc/passwd", 0), "Treeline Space – etc passwd – 1970-01-01.mp4");
        assert_eq!(file_name("  ", 0), "Treeline Space – Untitled – 1970-01-01.mp4");
    }
}
