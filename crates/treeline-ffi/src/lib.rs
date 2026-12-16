//! # treeline-ffi
//!
//! Treeline for Android. The Kotlin app talks to one [`Treeline`] object:
//! the same session the desktop app runs (`treeline-app`), ticking on its
//! own background thread. Views come back as JSON in the shapes the desktop
//! screens already use; sound comes in and out as 48 kHz mono 16-bit PCM
//! bytes (little-endian), so the phone's AudioRecord and AudioTrack plug
//! straight in.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{json, Value};
use treeline_app::session::{now_ms, Session, R};
use treeline_app::videojob::VideoJob;
use treeline_app::voice::Voice;
use treeline_net::bluetooth::BluetoothHandle;
use treeline_net::wifi_direct::{WfdCommand, WifiDirectHandle};

uniffi::setup_scaffolding!();

const TICK: Duration = Duration::from_millis(20);
/// Events kept for the app to collect.
const MAX_EVENTS: usize = 500;

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum TreelineError {
    #[error("{0}")]
    Failed(String),
}

type Res<T> = Result<T, TreelineError>;

fn js(r: R) -> Res<String> {
    r.map(|v| v.to_string()).map_err(TreelineError::Failed)
}

struct Phone {
    s: Session,
    voice: Voice,
    video: Option<VideoJob>,
    /// The video being prepared is for a DM or group chat (kept private).
    video_private: bool,
    /// How the last video job ended, for the app to collect.
    video_done: Option<Value>,
}

/// One person's Treeline on this phone.
#[derive(uniffi::Object)]
pub struct Treeline {
    phone: Arc<Mutex<Phone>>,
    events: Arc<Mutex<VecDeque<String>>>,
    stop: Arc<AtomicBool>,
    // The radio handles are used straight from the Bluetooth and Wi-Fi
    // callbacks, without waiting for the session lock.
    bt: BluetoothHandle,
    wfd: Option<WifiDirectHandle>,
}

fn pcm_from_bytes(b: &[u8]) -> Vec<i16> {
    b.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()
}

fn pcm_to_bytes(p: &[i16]) -> Vec<u8> {
    p.iter().flat_map(|s| s.to_le_bytes()).collect()
}

impl Treeline {
    fn p(&self) -> MutexGuard<'_, Phone> {
        self.phone.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[uniffi::export]
impl Treeline {
    /// Opens the identity and profile saved in `data_dir` (the app's private
    /// files folder) and starts sending, receiving and discovering in the
    /// background. Keep one for the life of the app.
    #[uniffi::constructor]
    pub fn open(data_dir: String) -> Arc<Self> {
        let s = Session::open(PathBuf::from(data_dir));
        let (bt, wfd) = (s.bt.clone(), s.wfd.clone());
        let phone = Arc::new(Mutex::new(Phone { s, voice: Voice::new(), video: None, video_private: false, video_done: None }));
        let events = Arc::new(Mutex::new(VecDeque::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (p2, e2, s2) = (phone.clone(), events.clone(), stop.clone());
        std::thread::Builder::new()
            .name("treeline-mesh".into())
            .spawn(move || {
                while !s2.load(Ordering::Relaxed) {
                    let evs = {
                        let mut g = p2.lock().unwrap_or_else(|e| e.into_inner());
                        let t = now_ms();
                        let mut ev = g.s.tick(t);
                        let Phone { s, voice, video, video_private, video_done } = &mut *g;
                        ev.extend(voice.tick(&mut s.svc, t));
                        if let Some(r) = video.as_ref().and_then(|j| j.take()) {
                            *video = None;
                            let private = *video_private;
                            let done = match r.and_then(|p| if private { s.attach_private("video.mp4", &p.bytes) } else { s.attach("video.mp4", &p.bytes) }.map(|m| (m, p))) {
                                Ok((m, p)) => json!({ "state": "ready", "media": m, "notes": p.notes, "size": format!("{}×{}", p.width, p.height) }),
                                Err(e) => json!({ "state": "failed", "message": e }),
                            };
                            ev.push(json!({ "type": "video_done" }));
                            *video_done = Some(done);
                        }
                        ev
                    };
                    if !evs.is_empty() {
                        let mut q = e2.lock().unwrap_or_else(|e| e.into_inner());
                        q.extend(evs.into_iter().map(|v| v.to_string()));
                        while q.len() > MAX_EVENTS {
                            q.pop_front();
                        }
                    }
                    std::thread::sleep(TICK);
                }
            })
            .expect("start the mesh thread");
        Arc::new(Treeline { phone, events, stop, bt, wfd })
    }

    /// Stops the background thread (when the app is closed for good).
    pub fn close(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// What happened since the last call: a JSON array of events.
    pub fn take_events(&self) -> String {
        let mut q = self.events.lock().unwrap_or_else(|e| e.into_inner());
        let v: Vec<Value> = q.drain(..).filter_map(|s| serde_json::from_str(&s).ok()).collect();
        Value::Array(v).to_string()
    }

    // ---------- Bluetooth LE (called by BleMesh.kt) ----------
    //
    // The Kotlin side runs the GATT server and client, advertising and
    // scanning, and only moves chunks. See `treeline_net::bluetooth`.

    /// The 4 bytes to advertise as service data.
    pub fn bt_token(&self) -> Vec<u8> {
        self.bt.token().to_vec()
    }

    /// Whether to connect to a device advertising `token` (one side per pair).
    pub fn bt_should_connect(&self, token: Vec<u8>) -> bool {
        self.bt.should_connect(&token)
    }

    pub fn bt_set_available(&self, on: bool) {
        self.bt.set_available(on);
    }

    /// A link is ready. False means there's no room: disconnect it.
    pub fn bt_connected(&self, peer: u64, mtu: u16) -> bool {
        self.bt.connected(peer, mtu)
    }

    pub fn bt_set_mtu(&self, peer: u64, mtu: u16) {
        self.bt.set_mtu(peer, mtu);
    }

    pub fn bt_disconnected(&self, peer: u64) {
        self.bt.disconnected(peer);
    }

    pub fn bt_received(&self, peer: u64, chunk: Vec<u8>) {
        self.bt.received(peer, &chunk);
    }

    /// The next chunk to write or notify to `peer`, if any.
    pub fn bt_next_chunk(&self, peer: u64) -> Option<Vec<u8>> {
        self.bt.next_chunk(peer)
    }

    /// Links with chunks waiting.
    pub fn bt_busy_peers(&self) -> Vec<u64> {
        self.bt.busy_peers()
    }

    // ---------- Wi-Fi Direct (called by WifiDirect.kt) ----------

    /// What the radio can do: host a group, join one.
    pub fn wfd_set_caps(&self, host: bool, join: bool) {
        if let Some(w) = &self.wfd {
            w.set_caps(host, join);
        }
    }

    /// Commands for the radio, as a JSON array, waiting up to `wait_ms`:
    /// `{"do":"host"}`, `{"do":"stop_hosting"}`,
    /// `{"do":"join","ssid":..,"passphrase":..}`, `{"do":"leave"}`.
    pub fn wfd_take_commands(&self, wait_ms: u32) -> String {
        let Some(w) = &self.wfd else {
            std::thread::sleep(Duration::from_millis(wait_ms as u64));
            return "[]".into();
        };
        let v: Vec<Value> = w
            .take_commands(Duration::from_millis(wait_ms as u64))
            .into_iter()
            .map(|c| match c {
                WfdCommand::StartHosting => json!({ "do": "host" }),
                WfdCommand::StopHosting => json!({ "do": "stop_hosting" }),
                WfdCommand::Join { ssid, passphrase } => json!({ "do": "join", "ssid": ssid, "passphrase": passphrase }),
                WfdCommand::Leave => json!({ "do": "leave" }),
            })
            .collect();
        Value::Array(v).to_string()
    }

    pub fn wfd_hosting_ready(&self, ssid: String, passphrase: String, ip: String) {
        if let Some(w) = &self.wfd {
            w.hosting_ready(&ssid, &passphrase, &ip);
        }
    }

    pub fn wfd_hosting_stopped(&self) {
        if let Some(w) = &self.wfd {
            w.hosting_stopped();
        }
    }

    pub fn wfd_joined(&self, ok: bool) {
        if let Some(w) = &self.wfd {
            w.joined(ok);
        }
    }

    pub fn wfd_left(&self) {
        if let Some(w) = &self.wfd {
            w.left();
        }
    }

    /// The Wi-Fi network's handle (`Network.getNetworkHandle()`), or 0 when
    /// Wi-Fi is gone. WLAN sockets are tied to it, so discovery stays on
    /// Wi-Fi even when Android would send app traffic over mobile data.
    pub fn set_wifi_network(&self, handle: i64) {
        treeline_net::lan::set_wifi_network(handle as u64);
    }

    /// A note for the status screen, e.g. ("bluetooth", "Bluetooth is off").
    /// An empty `text` clears it.
    pub fn radio_note(&self, radio: String, text: String) {
        let mut g = self.p();
        if text.is_empty() {
            g.s.radio_notes.remove(&radio);
        } else {
            g.s.radio_notes.insert(radio, text);
        }
    }

    // ---------- You ----------

    /// Saves the colour theme: "autumn", "winter" or "northern".
    /// Who sits for you around the fire in Voices (1-12).
    pub fn set_figure(&self, n: u8) -> Res<String> {
        js(self.p().s.set_figure(n))
    }

    pub fn set_theme(&self, theme: String) -> Res<String> {
        js(self.p().s.set_theme(&theme))
    }

    pub fn me(&self) -> Res<String> {
        js(self.p().s.me())
    }

    pub fn set_name(&self, name: String) -> Res<String> {
        js(self.p().s.set_name(&name))
    }

    /// Name, up to three badges (ids from `me().all_badges`), bio, place,
    /// and the picture badge's hash (from `set_badge_photo`, or the current
    /// one; None for no picture).
    pub fn set_profile(&self, name: String, badges: Vec<String>, bio: String, place: String, photo: Option<String>) -> Res<String> {
        js(self.p().s.set_profile(&name, badges, &bio, &place, photo.as_deref()))
    }

    /// Saves what this device carries to disk now (posts, profiles, sealed
    /// mail, media). Also done every few seconds while it changes; call it
    /// when the app goes to the background.
    pub fn save_carried(&self) {
        self.p().s.save_carried()
    }

    /// Takes this device off the mesh (false) or puts it back (true).
    pub fn set_online(&self, online: bool) {
        self.p().s.set_online(online)
    }

    pub fn is_online(&self) -> bool {
        self.p().s.is_online()
    }

    /// Person id → picture hash, for everyone whose picture is on this device.
    pub fn photos(&self) -> Res<String> {
        js(self.p().s.photos())
    }

    /// Checks a picture with Shield and makes it into a picture badge.
    pub fn set_badge_photo(&self, name: String, bytes: Vec<u8>) -> Res<String> {
        js(self.p().s.set_badge_photo(&name, &bytes))
    }

    /// Someone's profile card and their posts on this device (hex id).
    pub fn profile_view(&self, id: String) -> Res<String> {
        js(self.p().s.profile_view(&id))
    }

    pub fn status(&self) -> Res<String> {
        js(self.p().s.status())
    }

    // ---------- Space recordings (host) ----------

    /// The phone's time zone (seconds east of UTC), for dating recordings.
    pub fn set_utc_offset(&self, seconds: i64) {
        self.p().s.utc_offset_s = seconds.clamp(-14 * 3_600, 14 * 3_600);
    }

    /// The recording being made: {state: making|made|failed, pct, title, error}, or null.
    pub fn recording_status(&self) -> String {
        self.p().s.recording_status().to_string()
    }

    /// Finished recordings to save into Movies/Treeline: [{path, name}].
    pub fn pending_recordings(&self) -> String {
        let v: Vec<Value> = self
            .p()
            .s
            .pending_recordings()
            .into_iter()
            .map(|(p, n)| serde_json::json!({ "path": p.display().to_string(), "name": n }))
            .collect();
        Value::Array(v).to_string()
    }

    /// The app saved it into the phone's videos: drop the private copy.
    pub fn recording_saved(&self, path: String) -> bool {
        let mut g = self.p();
        if g.s.recording.as_ref().is_some_and(|j| !j.is_running()) {
            g.s.recording = None;
        }
        g.s.recording_saved(std::path::Path::new(&path))
    }

    pub fn add_relay(&self, addr: String) -> Res<String> {
        js(self.p().s.add_relay(&addr))
    }

    // ---------- Home ----------

    pub fn feed(&self, include_unvouched: bool, kind: Option<String>) -> Res<String> {
        js(self.p().s.feed(include_unvouched, kind.as_deref()))
    }

    /// Checks a file with Shield on this phone; returns the media JSON.
    pub fn attach(&self, name: String, bytes: Vec<u8>) -> Res<String> {
        js(self.p().s.attach(&name, &bytes))
    }

    pub fn publish(&self, kind: String, text: String, title: Option<String>, attachments: Vec<String>, quote: Option<String>) -> Res<String> {
        js(self.p().s.publish(&kind, text, title, &attachments, quote.as_deref()))
    }

    pub fn repost(&self, id: String) -> Res<String> {
        js(self.p().s.repost(&id))
    }

    /// `{"left": n, "wait_secs": s}`: posts left before the 3-minute break.
    pub fn post_status(&self) -> Res<String> {
        js(self.p().s.post_status())
    }

    /// A photo's or file's bytes (re-checked by Shield on this phone).
    pub fn media_bytes(&self, hash: String) -> Res<Vec<u8>> {
        self.p().s.media_bytes(&hash).map(|(_, b)| b).map_err(TreelineError::Failed)
    }

    /// A voice clip decoded to PCM for AudioTrack.
    pub fn clip_pcm(&self, hash: String) -> Res<Vec<u8>> {
        let (_, bytes) = self.p().s.media_bytes(&hash).map_err(TreelineError::Failed)?;
        Voice::decode(&bytes).map(|p| pcm_to_bytes(&p)).map_err(TreelineError::Failed)
    }

    // ---------- Videos ----------

    /// Starts shrinking and rebuilding a video in the background. `fd` is an
    /// open file descriptor for it (ParcelFileDescriptor.detachFd()); this
    /// takes ownership and closes it when done.
    pub fn prepare_video_fd(&self, fd: i32) -> Res<()> {
        self.prepare_video(fd, false)
    }

    /// Like [`Treeline::prepare_video_fd`], for a DM or group chat: the
    /// result stays private (never in the public media store).
    pub fn prepare_video_fd_private(&self, fd: i32) -> Res<()> {
        self.prepare_video(fd, true)
    }

    /// Checks a file for a DM or group chat with Shield on this phone and
    /// keeps it ready to send; returns the media JSON.
    pub fn attach_private(&self, name: String, bytes: Vec<u8>) -> Res<String> {
        js(self.p().s.attach_private(&name, &bytes))
    }

    /// Stops a voice note meant for a DM or group chat.
    pub fn note_stop_private(&self) -> Res<String> {
        let mut g = self.p();
        let (bytes, ms, heard) = g.voice.note_stop().map_err(TreelineError::Failed)?;
        let mut v = g.s.attach_private("voice-note.opus", &bytes).map_err(TreelineError::Failed)?;
        v["duration_ms"] = json!(ms);
        v["silent"] = json!(!heard);
        Ok(v.to_string())
    }
}

impl Treeline {
    fn prepare_video(&self, fd: i32, private: bool) -> Res<()> {
        #[cfg(unix)]
        {
            use std::io::Seek;
            use std::os::fd::FromRawFd;
            // SAFETY: the app hands over a freshly detached descriptor it no longer uses.
            let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
            if f.seek(std::io::SeekFrom::End(0)).is_err() || f.rewind().is_err() {
                return Err(TreelineError::Failed("Couldn't read that video. Save it to the phone first, then try again.".into()));
            }
            let mut g = self.p();
            if g.video.is_some() {
                return Err(TreelineError::Failed("A video is already being prepared.".into()));
            }
            g.video_done = None;
            g.video_private = private;
            g.video = Some(VideoJob::start(std::io::BufReader::new(f)));
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = (fd, private);
            Err(TreelineError::Failed("Not available here.".into()))
        }
    }
}

#[uniffi::export]
impl Treeline {

    /// `{"state": "idle" | "running" | "ready" | "failed", "progress", "media", "notes", "message"}`.
    /// A finished result is handed out once.
    pub fn video_status(&self) -> String {
        let mut g = self.p();
        if let Some(j) = &g.video {
            return json!({ "state": "running", "progress": j.progress() }).to_string();
        }
        g.video_done.take().unwrap_or_else(|| json!({ "state": "idle" })).to_string()
    }

    pub fn cancel_video(&self) {
        if let Some(j) = self.p().video.take() {
            j.cancel();
        }
    }

    /// Writes a media item (Shield-checked on this phone) to a file, for the
    /// video player.
    pub fn save_media(&self, hash: String, path: String) -> Res<()> {
        let (_, bytes) = self.p().s.media_bytes(&hash).map_err(TreelineError::Failed)?;
        std::fs::write(&path, bytes).map_err(|e| TreelineError::Failed(e.to_string()))
    }

    // ---------- Voice notes ----------

    pub fn note_start(&self) -> Res<()> {
        self.p().voice.note_start().map_err(TreelineError::Failed)
    }

    /// Stops, checks the note with Shield, attaches it; returns media JSON
    /// with `duration_ms` and `silent`.
    pub fn note_stop(&self) -> Res<String> {
        let mut g = self.p();
        let (bytes, ms, heard) = g.voice.note_stop().map_err(TreelineError::Failed)?;
        let mut v = g.s.attach("voice-note.opus", &bytes).map_err(TreelineError::Failed)?;
        v["duration_ms"] = json!(ms);
        v["silent"] = json!(!heard);
        Ok(v.to_string())
    }

    pub fn note_cancel(&self) {
        self.p().voice.note_cancel();
    }

    pub fn note_status(&self) -> String {
        self.p().voice.note_json().to_string()
    }

    /// The app should be recording from the microphone right now (a voice
    /// note, or your turn in a Space).
    pub fn mic_wanted(&self) -> bool {
        self.p().voice.mic_wanted()
    }

    /// Microphone audio: 48 kHz mono 16-bit little-endian PCM.
    pub fn push_mic(&self, pcm: Vec<u8>) {
        let p = pcm_from_bytes(&pcm);
        self.p().voice.push_mic(&p);
    }

    /// Live voices to play, up to `max_samples` (48 kHz mono PCM bytes).
    pub fn take_speaker(&self, max_samples: u32) -> Vec<u8> {
        let p = self.p().voice.take_speaker(max_samples as usize);
        pcm_to_bytes(&p)
    }

    // ---------- People ----------

    pub fn people(&self) -> Res<String> {
        js(self.p().s.people())
    }

    pub fn hide_person(&self, id: String) -> Res<String> {
        js(self.p().s.hide_person(&id))
    }

    pub fn unhide_person(&self, id: String) -> Res<String> {
        js(self.p().s.unhide_person(&id))
    }

    pub fn hidden_people(&self) -> Res<String> {
        js(self.p().s.hidden_people())
    }

    pub fn preview_pair(&self, code: String) -> Res<String> {
        js(self.p().s.preview_pair(&code))
    }

    pub fn confirm_pair(&self, code: String, name: String) -> Res<String> {
        js(self.p().s.confirm_pair(&code, &name))
    }

    // ---------- Messages ----------

    /// Everyone you can DM, including people who messaged you before you
    /// paired back (with `paired: false` and their check words).
    pub fn conversations(&self) -> Res<String> {
        js(self.p().s.conversations())
    }

    /// Pair back with someone who messaged you (their check words matched).
    pub fn confirm_sender(&self, id: String, name: String) -> Res<String> {
        js(self.p().s.confirm_sender(&id, &name))
    }

    pub fn dm_thread(&self, id: String) -> Res<String> {
        js(self.p().s.dm_thread(&id))
    }

    /// `media`: hashes from attach_private / note_stop_private.
    pub fn send_dm(&self, id: String, text: String, media: Vec<String>) -> Res<String> {
        js(self.p().s.send_dm(&id, &text, &media))
    }

    pub fn groups(&self) -> Res<String> {
        js(self.p().s.groups())
    }

    pub fn create_group(&self, name: String, members: Vec<String>) -> Res<String> {
        js(self.p().s.create_group(&name, &members))
    }

    pub fn group_thread(&self, id: String) -> Res<String> {
        js(self.p().s.group_thread(&id))
    }

    /// Groups you were added to by someone you haven't paired back with.
    pub fn group_invites(&self) -> Res<String> {
        js(self.p().s.group_invites())
    }

    pub fn accept_group_invite(&self, id: String) -> Res<String> {
        js(self.p().s.accept_group_invite(&id))
    }

    pub fn decline_group_invite(&self, id: String) -> Res<String> {
        js(self.p().s.decline_group_invite(&id))
    }

    pub fn send_group(&self, id: String, text: String, media: Vec<String>) -> Res<String> {
        js(self.p().s.send_group(&id, &text, &media))
    }

    /// A group's name, description, members and their roles, settings, and
    /// what you're allowed to do in it.
    pub fn group_info(&self, id: String) -> Res<String> {
        js(self.p().s.group_info(&id))
    }

    /// Owner and admin controls, leaving and deleting. `action` is one of
    /// add, remove, admin, owner, edit, only_admins, close, leave, delete
    /// (see `Session::group_manage` for the arguments each takes).
    pub fn group_manage(&self, id: String, action: String, args: Vec<String>) -> Res<String> {
        js(self.p().s.group_manage(&id, &action, &args))
    }

    // ---------- Voices ----------

    pub fn spaces(&self) -> Res<String> {
        js(self.p().s.spaces())
    }

    pub fn space_view(&self) -> Res<String> {
        let mut g = self.p();
        let Phone { s, voice, .. } = &mut *g;
        let mic = voice.space_json(&s.svc);
        js(s.space_view(mic))
    }

    pub fn start_space(&self, title: String, recording: bool) -> Res<String> {
        js(self.p().s.start_space(&title, recording))
    }

    pub fn join_space(&self, id: String) -> Res<String> {
        js(self.p().s.join_space(&id))
    }

    /// leave, end, hand, lower, react, approve, decline, audience, auto,
    /// vouched_only, record, ack, close_mic, mic_open, mic_close.
    /// A public comment in the live Space (while the host has comments on).
    /// 👍 (1) 👎 (2) 🖕 (3) on a post; the same again takes it back.
    pub fn react_post(&self, id: String, emoji: u8) -> Res<String> {
        js(self.p().s.react_post(&id, emoji))
    }

    /// The comments under a post, oldest first.
    pub fn post_comments(&self, id: String) -> Res<String> {
        js(self.p().s.post_comments(&id))
    }

    /// A comment under a post.
    pub fn comment_post(&self, id: String, text: String) -> Res<String> {
        js(self.p().s.comment_post(&id, &text))
    }

    /// What's for sale nearby, newest first (JSON array).
    pub fn market(&self, include_unvouched: bool) -> Res<String> {
        js(self.p().s.market(include_unvouched))
    }

    /// Your own listings, including run-out ones to renew.
    pub fn my_listings(&self) -> Res<String> {
        js(self.p().s.my_listings())
    }

    /// Puts something up for sale for 30 days. `photos`: hashes from `attach`.
    pub fn publish_listing(&self, title: String, text: String, price: String, photos: Vec<String>, coin: Option<String>, address: Option<String>) -> Res<String> {
        js(self.p().s.publish_listing(&title, &text, &price, &photos, coin.as_deref(), address.as_deref()))
    }

    // ---------- Community alerts ----------

    /// Live alerts, loud ones first (`with_muted` includes muted people's).
    pub fn alerts(&self, with_muted: bool) -> Res<String> {
        js(self.p().s.alerts(with_muted))
    }

    /// The alert categories, by number.
    pub fn alert_kinds(&self) -> Res<String> {
        js(self.p().s.alert_kinds())
    }

    /// Sends an alert, or an update or all-clear to one of yours. The proof
    /// of work (up to half a minute on a phone) runs without holding the app up:
    /// messages keep arriving meanwhile. Call it off the main thread.
    pub fn send_alert(&self, kind: u8, area: String, text: String, hours: u32, update_of: Option<String>, all_clear: bool) -> Res<String> {
        let (me, draft, bits) = self
            .p()
            .s
            .alert_prepare(kind, &area, &text, hours as u64, update_of.as_deref(), all_clear)
            .map_err(TreelineError::Failed)?;
        let nonce = treeline_core::alerts::mine(&me, &draft, bits);
        js(self.p().s.alert_publish(draft, nonce))
    }

    /// "confirm", "false" or "none".
    pub fn vote_alert(&self, id: String, says: String) -> Res<String> {
        js(self.p().s.vote_alert(&id, &says))
    }

    pub fn mute_alerts_from(&self, author: String, on: bool) -> Res<String> {
        js(self.p().s.mute_alerts_from(&author, on))
    }

    /// Your wallet for getting paid (JSON, or null).
    pub fn my_wallet(&self) -> Res<String> {
        js(self.p().s.my_wallet())
    }

    /// Saves your wallet (an empty address forgets it).
    pub fn set_my_wallet(&self, coin: String, address: String) -> Res<String> {
        js(self.p().s.set_my_wallet(&coin, &address))
    }

    /// Sends your wallet to someone in a private message.
    pub fn send_wallet(&self, to: String) -> Res<String> {
        js(self.p().s.send_wallet(&to))
    }

    /// Jobs posted nearby, newest first (JSON array).
    pub fn jobs(&self, include_unvouched: bool) -> Res<String> {
        js(self.p().s.jobs(include_unvouched))
    }

    /// Posts a job for 30 days (pay required; the rest optional).
    #[allow(clippy::too_many_arguments)]
    pub fn publish_job(&self, title: String, text: String, category: String, people: u32, pay: String, place: Option<String>, when: Option<String>, email: Option<String>, photos: Vec<String>) -> Res<String> {
        js(self.p().s.publish_job(&title, &text, &category, people, &pay, place.as_deref(), when.as_deref(), email.as_deref(), &photos))
    }

    /// The reasons someone can give when flagging (JSON array of text).
    pub fn flag_reasons(&self) -> Res<String> {
        js(self.p().s.flag_reasons())
    }

    /// Flags a job or listing as a possible scam (bit set of reasons; 0
    /// takes it back). Returns the flags on it now (JSON).
    pub fn flag_listing(&self, id: String, reasons: u32, note: String) -> Res<String> {
        js(self.p().s.flag_listing(&id, reasons, &note))
    }

    /// "sold", "listed", "remove" or "renew".
    pub fn update_listing(&self, id: String, action: String) -> Res<String> {
        js(self.p().s.update_listing(&id, &action))
    }

    /// The seller to message about a listing: {"id", "name"}.
    pub fn message_seller(&self, id: String) -> Res<String> {
        js(self.p().s.message_seller(&id))
    }

    /// The buyer agreeing to buy a listing on `terms` (they ticked "all
    /// sales are final": `final_ok`). Sent privately to the seller.
    pub fn offer_to_buy(&self, listing: String, terms: String, final_ok: bool) -> Res<String> {
        js(self.p().s.offer_to_buy(&listing, &terms, final_ok))
    }

    /// The seller's answer to an offer. Accepting marks the listing sold.
    pub fn answer_offer(&self, offer: String, accept: bool, final_ok: bool, why: String) -> Res<String> {
        js(self.p().s.answer_offer(&offer, accept, final_ok, &why))
    }

    pub fn withdraw_offer(&self, offer: String) -> Res<String> {
        js(self.p().s.withdraw_offer(&offer))
    }

    /// Good or bad, and a short note, on an agreed deal (public).
    pub fn rate_deal(&self, offer: String, good: bool, note: String) -> Res<String> {
        js(self.p().s.rate_deal(&offer, good, &note))
    }

    /// Shield's check of an app (APK) to sell: what it is and every
    /// permission it asks for. Kept on this device until it's listed.
    pub fn inspect_apk(&self, bytes: Vec<u8>) -> Res<String> {
        js(self.p().s.inspect_apk(bytes))
    }

    /// Lists the checked app. `reasons`: one per permission, in order.
    #[allow(clippy::too_many_arguments)]
    pub fn publish_app_listing(&self, title: String, text: String, price: String, photos: Vec<String>, coin: Option<String>, address: Option<String>, reasons: Vec<String>, instructions: String) -> Res<String> {
        js(self.p().s.publish_app_listing(&title, &text, &price, &photos, coin.as_deref(), address.as_deref(), &reasons, &instructions))
    }

    /// Writes a bought app (checked by Shield again) to `path`.
    pub fn save_app(&self, offer: String, path: String) -> Res<String> {
        js(self.p().s.save_app(&offer, std::path::Path::new(&path)))
    }

    /// An agreed deal's receipt (JSON).
    pub fn receipt(&self, offer: String) -> Res<String> {
        js(self.p().s.receipt(&offer))
    }

    /// Saves an agreed deal's receipt to `path` as a web page.
    pub fn save_receipt(&self, offer: String, path: String) -> Res<String> {
        js(self.p().s.save_receipt(&offer, &path))
    }

    /// Your deals, newest first (JSON array).
    pub fn deals(&self) -> Res<String> {
        js(self.p().s.deals())
    }

    /// A wallet address as a QR code: {"svg", "width", "cells"}.
    pub fn wallet_qr(&self, address: String) -> Res<String> {
        js(self.p().s.wallet_qr(&address))
    }

    /// 👍 👎 🖕 on a message: `kind` "dm" (thread = their id) or "group".
    pub fn react_message(&self, kind: String, thread: String, message: String, emoji: u8) -> Res<String> {
        js(self.p().s.react_message(&kind, &thread, &message, emoji))
    }

    pub fn space_comment(&self, text: String) -> Res<String> {
        js(self.p().s.space_comment(&text))
    }

    pub fn space_action(&self, action: String, who: Option<String>, on: Option<bool>, emoji: Option<u8>) -> Res<String> {
        let mut g = self.p();
        let Phone { s, voice, .. } = &mut *g;
        let r = match action.as_str() {
            "mic_open" => voice.open_space_mic(&mut s.svc, now_ms()).map(|_| Value::Null),
            "mic_close" => voice.close_space_mic(&mut s.svc, now_ms()).map(|_| Value::Null),
            "leave" => {
                let _ = voice.close_space_mic(&mut s.svc, now_ms());
                s.space_action("leave", None, None, None)
            }
            _ => s.space_action(&action, who.as_deref(), on, emoji),
        };
        js(r)
    }
}
