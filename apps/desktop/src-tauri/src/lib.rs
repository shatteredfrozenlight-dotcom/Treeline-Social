//! Treeline for Linux and Windows.
//!
//! The window is the screens; this is everything behind them. It runs the
//! shared Treeline session (`treeline-app`, the same one the Android app
//! uses) on a background thread, so the app keeps sending, receiving and
//! discovering while you use it, and passes what happens to the window as
//! events. Desktop-only here: files by path, and sound through cpal.

mod audio;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};
use tauri::{Emitter, Manager};
use treeline_app::session::{now_ms, Session, R};
use treeline_app::videojob::{looks_like_video, VideoJob};
use treeline_core::post::MediaKind;

const TICK: Duration = Duration::from_millis(25);

struct Desk {
    s: Session,
    /// Space recording: last progress shown, and when we last looked for
    /// finished ones to save.
    rec_pct: Option<u32>,
    rec_check_ms: u64,
    audio: audio::Audio,
    /// A video being shrunk and rebuilt, if any.
    video: Option<VideoJob>,
    /// It's for a DM or group chat (kept private, never in the public store).
    video_private: bool,
    video_pct: u32,
    /// What the Bluetooth and Wi-Fi Direct code last reported.
    radio: treeline_radio::Notes,
}

type AppState = Arc<Mutex<Desk>>;

/// The app lock, apart from the session so checking a PIN never holds up the
/// mesh. While its keys are sealed, the session only starts once the PIN
/// has unsealed them.
struct LockState {
    lock: Mutex<treeline_app::applock::AppLock>,
    dir: PathBuf,
    started: std::sync::atomic::AtomicBool,
    /// Set when the PIN has just started the session, so the page that
    /// loads straight after doesn't ask for the PIN a second time. Used once.
    just_unlocked: std::sync::atomic::AtomicBool,
}

impl LockState {
    fn get(&self) -> std::sync::MutexGuard<'_, treeline_app::applock::AppLock> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn lock<'a>(s: &'a tauri::State<'_, AppState>) -> std::sync::MutexGuard<'a, Desk> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------- You ----------

#[tauri::command]
fn me(state: tauri::State<AppState>) -> R {
    lock(&state).s.me()
}

#[tauri::command]
fn set_name(state: tauri::State<AppState>, name: String) -> R {
    lock(&state).s.set_name(&name)
}

#[tauri::command]
fn set_profile(state: tauri::State<AppState>, name: String, badges: Vec<String>, bio: String, place: String, photo: Option<String>) -> R {
    lock(&state).s.set_profile(&name, badges, &bio, &place, photo.as_deref())
}

/// The file is picked here, in a native window, never by the page: the web
/// side of the app can't name a path to read or write.
fn pick_file(app: &tauri::AppHandle, title: &str, filter: Option<(&str, &[&str])>) -> Option<PathBuf> {
    use tauri_plugin_dialog::DialogExt;
    let mut b = app.dialog().file().set_title(title);
    if let Some((name, ext)) = filter {
        b = b.add_filter(name, ext);
    }
    b.blocking_pick_file()?.into_path().ok()
}

/// A safe default file name for saving something a stranger named: no
/// folders, no hidden-file dot, no control characters.
fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = base.chars().filter(|c| !c.is_control() && !matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')).take(120).collect();
    let clean = clean.trim().trim_start_matches('.').to_string();
    if clean.is_empty() { "file".into() } else { clean }
}

/// A picture from this computer for your picture badge, checked and shrunk by Shield.
#[tauri::command]
async fn set_badge_photo(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> R {
    let Some(p) = pick_file(&app, "Pick a picture for your badge", Some(("Pictures", &["jpg", "jpeg", "png", "webp", "gif"]))) else {
        return Ok(Value::Null);
    };
    let meta = std::fs::metadata(&p).map_err(|_| "Couldn't read that file.".to_string())?;
    if meta.len() > treeline_app::session::MAX_ATTACH_BYTES as u64 {
        return Err("That picture is too big (over 25 MB).".into());
    }
    let bytes = std::fs::read(&p).map_err(|_| "Couldn't read that file.".to_string())?;
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("picture").to_string();
    lock(&state).s.set_badge_photo(&name, &bytes)
}

#[tauri::command]
fn photos(state: tauri::State<AppState>) -> R {
    lock(&state).s.photos()
}

#[tauri::command]
fn profile_view(state: tauri::State<AppState>, id: String) -> R {
    lock(&state).s.profile_view(&id)
}

#[tauri::command]
fn status(state: tauri::State<AppState>) -> R {
    let mut d = lock(&state);
    let mut notes = d.radio.all();
    // A firewall only matters while nobody can be heard; with the ports
    // open (or someone already heard) the warning would be noise.
    if d.s.lan.as_ref().is_some_and(|l| !l.heard_recently().is_empty()) {
        notes.remove("firewall");
    }
    d.s.radio_notes = notes.into_iter().collect();
    d.s.status()
}

/// The computer's time zone (from the window), for dating recordings.
#[tauri::command]
fn set_utc_offset(state: tauri::State<AppState>, seconds: i64) -> R {
    lock(&state).s.utc_offset_s = seconds.clamp(-14 * 3_600, 14 * 3_600);
    Ok(Value::Null)
}

#[tauri::command]
fn add_relay(state: tauri::State<AppState>, addr: String) -> R {
    lock(&state).s.add_relay(&addr)
}

// ---------- Home ----------

#[tauri::command]
fn feed(state: tauri::State<AppState>, include_unvouched: bool, kind: Option<String>) -> R {
    lock(&state).s.feed(include_unvouched, kind.as_deref())
}

/// `private`: for a DM or group chat. Shield checks it the same way, but it
/// never goes into the public media store; it travels sealed in the chat.
#[tauri::command]
async fn attach_file(app: tauri::AppHandle, state: tauri::State<'_, AppState>, private: Option<bool>) -> R {
    let private = private.unwrap_or(false);
    let Some(p) = pick_file(&app, "Attach a photo, video, voice clip, PDF or text file", None) else {
        return Ok(Value::Null);
    };
    // Videos are shrunk and rebuilt first, in the background.
    let mut head = [0u8; 12];
    if let Ok(mut f) = std::fs::File::open(&p) {
        use std::io::Read;
        let _ = f.read(&mut head);
    }
    if looks_like_video(&head) {
        let mut d = lock(&state);
        if d.video.is_some() {
            return Err("A video is already being prepared.".into());
        }
        let f = std::fs::File::open(&p).map_err(|_| "Couldn't read that file.".to_string())?;
        d.video = Some(VideoJob::start(std::io::BufReader::new(f)));
        d.video_private = private;
        d.video_pct = 0;
        return Ok(json!({ "preparing": true }));
    }
    let meta = std::fs::metadata(&p).map_err(|_| "Couldn't read that file.".to_string())?;
    if meta.len() > treeline_app::session::MAX_ATTACH_BYTES as u64 {
        return Err(format!("This file is {:.1} MB. Treeline carries files up to 25 MB.", meta.len() as f64 / 1_048_576.0));
    }
    let bytes = std::fs::read(&p).map_err(|_| "Couldn't read that file.".to_string())?;
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    // Shield checks and rebuilds it on this device before anything is sent.
    if private { lock(&state).s.attach_private(&name, &bytes) } else { lock(&state).s.attach(&name, &bytes) }
}

/// A photo for a listing: pictures only, checked and rebuilt by Shield.
#[tauri::command]
async fn attach_listing_photo(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> R {
    let Some(p) = pick_file(&app, "Pick a photo of what you're selling", Some(("Pictures", &["jpg", "jpeg", "png", "webp", "gif"]))) else {
        return Ok(Value::Null);
    };
    let meta = std::fs::metadata(&p).map_err(|_| "Couldn't read that file.".to_string())?;
    if meta.len() > treeline_app::session::MAX_ATTACH_BYTES as u64 {
        return Err(format!("This picture is {:.1} MB. Treeline carries files up to 25 MB.", meta.len() as f64 / 1_048_576.0));
    }
    let bytes = std::fs::read(&p).map_err(|_| "Couldn't read that file.".to_string())?;
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("photo").to_string();
    let v = lock(&state).s.attach(&name, &bytes)?;
    if v["kind"] != "image" {
        return Err("Listings take pictures only.".into());
    }
    Ok(v)
}

#[tauri::command]
fn publish(state: tauri::State<AppState>, kind: String, text: String, title: Option<String>, attachments: Vec<String>, quote: Option<String>) -> R {
    lock(&state).s.publish(&kind, text, title, &attachments, quote.as_deref())
}

#[tauri::command]
fn repost(state: tauri::State<AppState>, id: String) -> R {
    lock(&state).s.repost(&id)
}

#[tauri::command]
fn post_status(state: tauri::State<AppState>) -> R {
    lock(&state).s.post_status()
}

#[tauri::command]
fn media_data(state: tauri::State<AppState>, hash: String) -> R {
    // Re-checked by Shield on this device before display.
    let (m, bytes) = lock(&state).s.media_bytes(&hash)?;
    let mime = match m.kind {
        MediaKind::Image => if bytes.starts_with(b"\x89PNG") { "image/png" } else { "image/jpeg" },
        MediaKind::Audio => "audio/ogg",
        MediaKind::File => if bytes.starts_with(b"%PDF") { "application/pdf" } else { "text/plain" },
        MediaKind::Video => "video/mp4",
        // Never shown (media_bytes refuses it before this).
        MediaKind::LockedApp => return Err("That's a locked app.".into()),
    };
    Ok(json!(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))))
}

#[tauri::command]
async fn save_media(app: tauri::AppHandle, state: tauri::State<'_, AppState>, hash: String, name: String) -> R {
    use tauri_plugin_dialog::DialogExt;
    let (_, bytes) = lock(&state).s.media_bytes(&hash).map_err(|_| "Not here yet.".to_string())?;
    let Some(path) = app.dialog().file().set_file_name(safe_file_name(&name)).blocking_save_file().and_then(|p| p.into_path().ok()) else {
        return Ok(Value::Null);
    };
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(json!(true))
}

#[tauri::command]
fn cancel_video(state: tauri::State<AppState>) -> R {
    if let Some(j) = lock(&state).video.take() {
        j.cancel();
    }
    Ok(Value::Null)
}

/// A video's bytes for the window's player (Shield-checked on this computer).
/// Sent as raw bytes, not text, so a 60 MB video stays fast.
#[tauri::command]
fn video_bytes(state: tauri::State<AppState>, hash: String) -> Result<tauri::ipc::Response, String> {
    let (m, bytes) = lock(&state).s.media_bytes(&hash)?;
    if m.kind != MediaKind::Video {
        return Err("That isn't a video.".into());
    }
    Ok(tauri::ipc::Response::new(bytes))
}

// ---------- Voice notes and clips ----------

#[tauri::command]
fn note_start(state: tauri::State<AppState>) -> R {
    let mut d = lock(&state);
    d.audio.stop_clip();
    d.audio.note_start()?;
    Ok(Value::Null)
}

/// Stops recording, checks the note with Shield like any attachment, and
/// attaches it.
#[tauri::command]
fn note_stop(state: tauri::State<AppState>, private: Option<bool>) -> R {
    let mut d = lock(&state);
    let (bytes, ms, heard) = d.audio.note_stop()?;
    let mut v = if private.unwrap_or(false) { d.s.attach_private("voice-note.opus", &bytes)? } else { d.s.attach("voice-note.opus", &bytes)? };
    v["duration_ms"] = json!(ms);
    v["silent"] = json!(!heard);
    Ok(v)
}

/// Who sits for you around the fire in Voices (1-12).
#[tauri::command]
fn set_figure(state: tauri::State<AppState>, n: u8) -> R {
    lock(&state).s.set_figure(n)
}

#[tauri::command]
fn set_theme(state: tauri::State<AppState>, theme: String) -> R {
    lock(&state).s.set_theme(&theme)
}

#[tauri::command]
fn note_cancel(state: tauri::State<AppState>) -> R {
    lock(&state).audio.note_cancel();
    Ok(Value::Null)
}

#[tauri::command]
fn note_status(state: tauri::State<AppState>) -> R {
    Ok(lock(&state).audio.note_json())
}

/// Plays a voice clip through the speaker (re-checked by Shield first).
#[tauri::command]
fn play_media(state: tauri::State<AppState>, hash: String) -> R {
    let mut d = lock(&state);
    let (m, bytes) = d.s.media_bytes(&hash)?;
    if m.kind != MediaKind::Audio {
        return Err("That isn't a voice clip.".into());
    }
    let dur = d.audio.play_clip(hash, &bytes)?;
    Ok(json!({ "dur_ms": dur }))
}

#[tauri::command]
fn stop_playback(state: tauri::State<AppState>) -> R {
    lock(&state).audio.stop_clip();
    Ok(Value::Null)
}

#[tauri::command]
fn playback(state: tauri::State<AppState>) -> R {
    Ok(lock(&state).audio.playback_json())
}

// ---------- People ----------

#[tauri::command]
fn people(state: tauri::State<AppState>) -> R {
    lock(&state).s.people()
}

#[tauri::command]
fn hide_person(state: tauri::State<AppState>, id: String) -> R {
    lock(&state).s.hide_person(&id)
}

#[tauri::command]
fn unhide_person(state: tauri::State<AppState>, id: String) -> R {
    lock(&state).s.unhide_person(&id)
}

#[tauri::command]
fn hidden_people(state: tauri::State<AppState>) -> R {
    lock(&state).s.hidden_people()
}

#[tauri::command]
fn preview_pair(state: tauri::State<AppState>, code: String) -> R {
    lock(&state).s.preview_pair(&code)
}

#[tauri::command]
fn confirm_pair(state: tauri::State<AppState>, code: String, name: String) -> R {
    lock(&state).s.confirm_pair(&code, &name)
}

// ---------- Messages ----------

#[tauri::command]
fn conversations(state: tauri::State<AppState>) -> R {
    lock(&state).s.conversations()
}

#[tauri::command]
fn confirm_sender(state: tauri::State<AppState>, id: String, name: String) -> R {
    lock(&state).s.confirm_sender(&id, &name)
}

#[tauri::command]
fn dm_thread(state: tauri::State<AppState>, id: String) -> R {
    lock(&state).s.dm_thread(&id)
}

#[tauri::command]
fn send_dm(state: tauri::State<AppState>, id: String, text: String, media: Option<Vec<String>>) -> R {
    lock(&state).s.send_dm(&id, &text, &media.unwrap_or_default())
}

#[tauri::command]
fn groups(state: tauri::State<AppState>) -> R {
    lock(&state).s.groups()
}

#[tauri::command]
fn create_group(state: tauri::State<AppState>, name: String, members: Vec<String>) -> R {
    lock(&state).s.create_group(&name, &members)
}

#[tauri::command]
fn group_thread(state: tauri::State<AppState>, id: String) -> R {
    lock(&state).s.group_thread(&id)
}

// ---------- Community alerts ----------

#[tauri::command]
fn alerts(state: tauri::State<AppState>, with_muted: Option<bool>) -> R {
    lock(&state).s.alerts(with_muted.unwrap_or(false))
}

#[tauri::command]
fn alert_kinds(state: tauri::State<AppState>) -> R {
    lock(&state).s.alert_kinds()
}

/// Sends an alert, or an update or all-clear to one of yours. The proof of
/// work (a few seconds here) runs on a worker thread, without holding the
/// app: the mesh keeps running meanwhile.
#[tauri::command]
async fn send_alert(
    state: tauri::State<'_, AppState>,
    kind: u8,
    area: String,
    text: String,
    hours: Option<u64>,
    update_of: Option<String>,
    all_clear: Option<bool>,
) -> R {
    let (me, draft, bits) = lock(&state).s.alert_prepare(kind, &area, &text, hours.unwrap_or(6), update_of.as_deref(), all_clear.unwrap_or(false))?;
    let d = draft.clone();
    let nonce = tauri::async_runtime::spawn_blocking(move || treeline_core::alerts::mine(&me, &d, bits))
        .await
        .map_err(|e| e.to_string())?;
    lock(&state).s.alert_publish(draft, nonce)
}

#[tauri::command]
fn vote_alert(state: tauri::State<AppState>, id: String, says: String) -> R {
    lock(&state).s.vote_alert(&id, &says)
}

#[tauri::command]
fn mute_alerts_from(state: tauri::State<AppState>, author: String, on: bool) -> R {
    lock(&state).s.mute_alerts_from(&author, on)
}

#[tauri::command]
fn group_invites(state: tauri::State<AppState>) -> R {
    lock(&state).s.group_invites()
}

#[tauri::command]
fn accept_group_invite(state: tauri::State<AppState>, id: String) -> R {
    lock(&state).s.accept_group_invite(&id)
}

#[tauri::command]
fn decline_group_invite(state: tauri::State<AppState>, id: String) -> R {
    lock(&state).s.decline_group_invite(&id)
}

#[tauri::command]
fn group_info(state: tauri::State<AppState>, id: String) -> R {
    lock(&state).s.group_info(&id)
}

#[tauri::command]
fn group_manage(state: tauri::State<AppState>, id: String, action: String, args: Option<Vec<String>>) -> R {
    lock(&state).s.group_manage(&id, &action, &args.unwrap_or_default())
}

#[tauri::command]
fn send_group(state: tauri::State<AppState>, id: String, text: String, media: Option<Vec<String>>) -> R {
    lock(&state).s.send_group(&id, &text, &media.unwrap_or_default())
}

// ---------- Voices ----------

#[tauri::command]
fn spaces(state: tauri::State<AppState>) -> R {
    lock(&state).s.spaces()
}

#[tauri::command]
fn space_view(state: tauri::State<AppState>) -> R {
    let mut d = lock(&state);
    let Desk { s, audio, .. } = &mut *d;
    let mic = audio.space_json(&s.svc);
    s.space_view(mic)
}

#[tauri::command]
fn start_space(state: tauri::State<AppState>, title: String, recording: bool) -> R {
    lock(&state).s.start_space(&title, recording)
}

#[tauri::command]
fn join_space(state: tauri::State<AppState>, id: String) -> R {
    lock(&state).s.join_space(&id)
}

#[tauri::command]
fn market(state: tauri::State<AppState>, include_unvouched: bool) -> R {
    lock(&state).s.market(include_unvouched)
}

#[tauri::command]
fn my_listings(state: tauri::State<AppState>) -> R {
    lock(&state).s.my_listings()
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn publish_listing(state: tauri::State<AppState>, title: String, text: String, price: String, photos: Vec<String>, coin: Option<String>, address: Option<String>) -> R {
    lock(&state).s.publish_listing(&title, &text, &price, &photos, coin.as_deref(), address.as_deref())
}

#[tauri::command]
fn update_listing(state: tauri::State<AppState>, id: String, action: String) -> R {
    lock(&state).s.update_listing(&id, &action)
}

#[tauri::command]
fn message_seller(state: tauri::State<AppState>, id: String) -> R {
    lock(&state).s.message_seller(&id)
}

#[tauri::command]
fn offer_to_buy(state: tauri::State<AppState>, listing: String, terms: String, final_ok: bool) -> R {
    lock(&state).s.offer_to_buy(&listing, &terms, final_ok)
}

#[tauri::command]
fn answer_offer(state: tauri::State<AppState>, offer: String, accept: bool, final_ok: bool, why: String) -> R {
    lock(&state).s.answer_offer(&offer, accept, final_ok, &why)
}

#[tauri::command]
fn withdraw_offer(state: tauri::State<AppState>, offer: String) -> R {
    lock(&state).s.withdraw_offer(&offer)
}

#[tauri::command]
fn rate_deal(state: tauri::State<AppState>, offer: String, good: bool, note: String) -> R {
    lock(&state).s.rate_deal(&offer, good, &note)
}

/// Picks an app (APK) to sell and has Shield check it.
#[tauri::command]
async fn pick_apk(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> R {
    let Some(p) = pick_file(&app, "Pick the app to sell (an Android APK)", Some(("Android apps", &["apk"]))) else {
        return Ok(Value::Null);
    };
    let meta = std::fs::metadata(&p).map_err(|_| "Couldn't read that file.".to_string())?;
    if meta.len() > treeline_core::apps::MAX_APP_BYTES as u64 {
        return Err("This app is over 60 MB, the most Treeline carries.".into());
    }
    let bytes = std::fs::read(&p).map_err(|_| "Couldn't read that file.".to_string())?;
    lock(&state).s.inspect_apk(bytes)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn publish_app_listing(state: tauri::State<AppState>, title: String, text: String, price: String, photos: Vec<String>, coin: Option<String>, address: Option<String>, reasons: Vec<String>, instructions: String) -> R {
    lock(&state).s.publish_app_listing(&title, &text, &price, &photos, coin.as_deref(), address.as_deref(), &reasons, &instructions)
}

/// Saves a bought app where the person picks (to copy to their phone).
#[tauri::command]
async fn save_app(app: tauri::AppHandle, state: tauri::State<'_, AppState>, offer: String) -> R {
    use tauri_plugin_dialog::DialogExt;
    let (name, _) = lock(&state).s.bought_app(&offer)?;
    let Some(to) = app.dialog().file().set_title("Save the app").set_file_name(safe_file_name(&name)).add_filter("Android app", &["apk"]).blocking_save_file() else {
        return Ok(json!(false));
    };
    let to = to.into_path().map_err(|_| "Couldn't save there.".to_string())?;
    lock(&state).s.save_app(&offer, &to)?;
    Ok(json!(true))
}

#[tauri::command]
fn my_wallet(state: tauri::State<AppState>) -> R {
    lock(&state).s.my_wallet()
}

#[tauri::command]
fn set_my_wallet(state: tauri::State<AppState>, coin: String, address: String) -> R {
    lock(&state).s.set_my_wallet(&coin, &address)
}

#[tauri::command]
fn send_wallet(state: tauri::State<AppState>, to: String) -> R {
    lock(&state).s.send_wallet(&to)
}

#[tauri::command]
fn jobs(state: tauri::State<AppState>, include_unvouched: bool) -> R {
    lock(&state).s.jobs(include_unvouched)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
fn publish_job(state: tauri::State<AppState>, title: String, text: String, category: String, people: u32, pay: String, place: Option<String>, when: Option<String>, email: Option<String>, photos: Vec<String>) -> R {
    lock(&state).s.publish_job(&title, &text, &category, people, &pay, place.as_deref(), when.as_deref(), email.as_deref(), &photos)
}

#[tauri::command]
fn flag_reasons(state: tauri::State<AppState>) -> R {
    lock(&state).s.flag_reasons()
}

#[tauri::command]
fn flag_listing(state: tauri::State<AppState>, id: String, reasons: u32, note: String) -> R {
    lock(&state).s.flag_listing(&id, reasons, &note)
}

// ---------- App lock (a PIN over the screens; the mesh keeps running) ----------

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[tauri::command]
fn lock_status(lock_state: tauri::State<LockState>) -> R {
    let l = lock_state.get();
    let started = lock_state.started.load(std::sync::atomic::Ordering::SeqCst);
    let just_unlocked = lock_state.just_unlocked.swap(false, std::sync::atomic::Ordering::SeqCst);
    Ok(json!({ "on": l.is_on(), "idle_minutes": l.idle_minutes(), "wait": l.wait_secs(now_secs()), "started": started, "just_unlocked": just_unlocked }))
}

/// Turns the lock on (seals your keys under the PIN) or changes it.
#[tauri::command]
async fn lock_set(lock_state: tauri::State<'_, LockState>, old: Option<String>, pin: Option<String>, idle_minutes: u32) -> R {
    let mut l = lock_state.get();
    if l.is_on() {
        l.change(old.as_deref().unwrap_or(""), pin.as_deref().filter(|p| !p.is_empty()), idle_minutes, now_secs())?;
    } else {
        l.turn_on(pin.as_deref().unwrap_or(""), idle_minutes)?;
    }
    Ok(json!(true))
}

#[tauri::command]
async fn lock_clear(lock_state: tauri::State<'_, LockState>, pin: String) -> R {
    lock_state.get().turn_off(&pin, now_secs())?;
    Ok(json!(true))
}

/// Checks the PIN (deliberately slow). If Treeline is starting up with its
/// keys sealed, this is also what starts it.
#[tauri::command]
async fn lock_check(app: tauri::AppHandle, lock_state: tauri::State<'_, LockState>, pin: String) -> R {
    let keys = lock_state.get().check(&pin, now_secs())?;
    if !lock_state.started.swap(true, std::sync::atomic::Ordering::SeqCst) {
        match Session::open_unlocked(lock_state.dir.clone(), &keys) {
            Ok(s) => {
                start_session(&app, s);
                lock_state.just_unlocked.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            Err(e) => {
                lock_state.started.store(false, std::sync::atomic::Ordering::SeqCst);
                return Err(e);
            }
        }
        return Ok(json!({ "started": true }));
    }
    Ok(json!({ "started": false }))
}

#[tauri::command]
fn receipt(state: tauri::State<AppState>, offer: String) -> R {
    lock(&state).s.receipt(&offer)
}

/// Saves an agreed deal's receipt as a page, wherever you pick.
#[tauri::command]
async fn save_receipt(app: tauri::AppHandle, state: tauri::State<'_, AppState>, offer: String) -> R {
    use tauri_plugin_dialog::DialogExt;
    let number = lock(&state).s.receipt(&offer)?["number"].as_str().unwrap_or("").to_string();
    let Some(to) = app.dialog().file().set_title("Save the receipt").set_file_name(format!("Treeline receipt {number}.html")).add_filter("Web page", &["html"]).blocking_save_file() else {
        return Ok(json!(false));
    };
    let to = to.into_path().map_err(|_| "Couldn't save there.".to_string())?;
    lock(&state).s.save_receipt(&offer, &to.to_string_lossy())?;
    Ok(json!(true))
}

#[tauri::command]
fn deals(state: tauri::State<AppState>) -> R {
    lock(&state).s.deals()
}

#[tauri::command]
fn wallet_qr(state: tauri::State<AppState>, address: String) -> R {
    lock(&state).s.wallet_qr(&address)
}

#[tauri::command]
fn react_post(state: tauri::State<AppState>, id: String, emoji: u8) -> R {
    lock(&state).s.react_post(&id, emoji)
}

#[tauri::command]
fn post_comments(state: tauri::State<AppState>, id: String) -> R {
    lock(&state).s.post_comments(&id)
}

#[tauri::command]
fn comment_post(state: tauri::State<AppState>, id: String, text: String) -> R {
    lock(&state).s.comment_post(&id, &text)
}

#[tauri::command]
fn react_message(state: tauri::State<AppState>, kind: String, thread: String, message: String, emoji: u8) -> R {
    lock(&state).s.react_message(&kind, &thread, &message, emoji)
}

#[tauri::command]
fn space_comment(state: tauri::State<AppState>, text: String) -> R {
    lock(&state).s.space_comment(&text)
}

#[tauri::command]
fn space_action(state: tauri::State<AppState>, action: String, who: Option<String>, on: Option<bool>, emoji: Option<u8>) -> R {
    let mut d = lock(&state);
    let Desk { s, audio, .. } = &mut *d;
    match action.as_str() {
        "mic_open" => audio.open_space_mic(&mut s.svc, now_ms()).map(|_| Value::Null),
        "mic_close" => audio.close_space_mic(&mut s.svc, now_ms()).map(|_| Value::Null),
        "leave" => {
            let _ = audio.close_space_mic(&mut s.svc, now_ms());
            s.space_action("leave", None, None, None)
        }
        _ => s.space_action(&action, who.as_deref(), on, emoji),
    }
}

// ---------- Space recordings ----------

/// Where Space recordings go: Videos/Treeline (the folder people look in).
fn recordings_folder(app: &tauri::AppHandle) -> PathBuf {
    app.path()
        .video_dir()
        .or_else(|_| app.path().home_dir().map(|h| h.join("Videos")))
        .unwrap_or_else(|_| PathBuf::from("Videos"))
        .join("Treeline")
}

/// A recorded Space that ended: progress while its video is made, then
/// moved into Videos/Treeline (also any left from last time).
fn save_recordings(app: &tauri::AppHandle, s: &mut Session, shown: &mut Option<u32>, checked: &mut u64, now: u64, ev: &mut Vec<Value>) {
    if let Some(job) = s.recording.as_ref() {
        let j = job.json();
        match j["state"].as_str() {
            Some("making") => {
                let pct = j["pct"].as_u64().unwrap_or(0) as u32;
                if *shown != Some(pct) {
                    *shown = Some(pct);
                    ev.push(json!({ "type": "recording", "state": "making", "pct": pct, "title": j["title"] }));
                }
            }
            Some("failed") => {
                ev.push(json!({ "type": "recording", "state": "failed", "message": j["error"] }));
                s.recording = None;
                *shown = None;
            }
            _ => {
                s.recording = None;
                *shown = None;
                *checked = 0; // look for the file now
            }
        }
    }
    if now.saturating_sub(*checked) < 5_000 {
        return;
    }
    *checked = now;
    let pending = s.pending_recordings();
    if pending.is_empty() {
        return;
    }
    let folder = recordings_folder(app);
    if std::fs::create_dir_all(&folder).is_err() {
        return;
    }
    for (path, name) in pending {
        let to = treeline_app::recordings::unique(&folder, &name);
        if std::fs::copy(&path, &to).is_ok() {
            s.recording_saved(&path);
            ev.push(json!({
                "type": "recording", "state": "saved",
                "file": to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name),
                "folder": folder.display().to_string(),
            }));
        }
    }
}

// ---------- Start-up ----------

/// Starts everything: the session, the radios and the background loop.
fn start_session(app: &tauri::AppHandle, s: Session) {
    if let Some(e) = &s.lan_error {
        eprintln!("WLAN unavailable: {e}");
    }
    // Bluetooth LE and Wi-Fi Direct (BlueZ + NetworkManager on Linux, WinRT on Windows).
    let radio = treeline_radio::start(s.bt.clone(), s.wfd.clone());
    let state: AppState =
        Arc::new(Mutex::new(Desk { s, audio: audio::Audio::new(), video: None, video_private: false, video_pct: 0, radio, rec_pct: None, rec_check_ms: 0 }));
    app.manage(state.clone());

    // The background loop: keeps sending, receiving and discovering.
    let handle = app.clone();
    std::thread::spawn(move || loop {
        let events: Vec<Value> = {
            let mut d = state.lock().unwrap_or_else(|e| e.into_inner());
            let t = now_ms();
            let mut ev = d.s.tick(t);
            let Desk { s, audio, video, video_private, video_pct, rec_pct, rec_check_ms, .. } = &mut *d;
            save_recordings(&handle, s, rec_pct, rec_check_ms, t, &mut ev);
            ev.extend(audio.tick(&mut s.svc, t));
            // A video being prepared: progress, then attach it.
            if let Some(job) = video.as_ref() {
                let pct = (job.progress() * 100.0) as u32;
                if pct != *video_pct {
                    *video_pct = pct;
                    ev.push(json!({ "type": "video_progress", "pct": pct }));
                }
                if let Some(r) = job.take() {
                    *video = None;
                    let private = *video_private;
                    ev.push(match r.and_then(|p| if private { s.attach_private("video.mp4", &p.bytes) } else { s.attach("video.mp4", &p.bytes) }.map(|m| (m, p))) {
                        Ok((m, p)) => json!({ "type": "video_ready", "private": private, "media": m, "notes": p.notes, "size": format!("{}×{}", p.width, p.height) }),
                        Err(e) => json!({ "type": "video_failed", "private": private, "message": e }),
                    });
                }
            }
            ev
        };
        for e in events {
            let _ = handle.emit("treeline", e);
        }
        std::thread::sleep(TICK);
    });
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())

        .setup(|app| {
            let dir = app.path().app_data_dir().unwrap_or_else(|_| PathBuf::from("treeline-data"));
            let lock = treeline_app::applock::AppLock::load(&dir);
            // With the lock on, the keys are sealed: Treeline starts once the
            // PIN opens them (see lock_check). Otherwise it starts now.
            let sealed = lock.is_on();
            app.manage(LockState { lock: Mutex::new(lock), dir: dir.clone(), started: std::sync::atomic::AtomicBool::new(!sealed), just_unlocked: std::sync::atomic::AtomicBool::new(false) });
            if !sealed {
                start_session(app.handle(), Session::open(dir));
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            me,
            market,
            attach_listing_photo,
            my_listings,
            publish_listing,
            update_listing,
            message_seller,
            wallet_qr,
            offer_to_buy,
            answer_offer,
            withdraw_offer,
            rate_deal,
            deals,
            pick_apk,
            publish_app_listing,
            save_app,
            receipt,
            save_receipt,
            jobs,
            publish_job,
            my_wallet,
            set_my_wallet,
            send_wallet,
            flag_reasons,
            flag_listing,
            lock_status,
            lock_set,
            lock_clear,
            lock_check,
            set_utc_offset,
            set_figure,
            conversations,
            confirm_sender,
            set_name,
            set_profile,
            set_badge_photo,
            photos,
            profile_view,
            status,
            add_relay,
            feed,
            attach_file,
            cancel_video,
            video_bytes,
            publish,
            repost,
            post_status,
            media_data,
            save_media,
            people,
            note_start,
            note_stop,
            note_cancel,
            note_status,
            play_media,
            stop_playback,
            set_theme,
            playback,
            hide_person,
            unhide_person,
            hidden_people,
            preview_pair,
            confirm_pair,
            dm_thread,
            send_dm,
            groups,
            create_group,
            group_thread,
            send_group,
            group_invites,
            alerts,
            alert_kinds,
            send_alert,
            vote_alert,
            mute_alerts_from,
            accept_group_invite,
            decline_group_invite,
            group_info,
            group_manage,
            spaces,
            space_view,
            start_space,
            join_space,
            space_action,
            space_comment,
            react_post,
            post_comments,
            comment_post,
            react_message,
        ])
        // Save what this computer carries before the window closes, so it's
        // passed along again next time (posts keep their 7 days).
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                use tauri::Manager;
                let state = window.state::<AppState>();
                if let Ok(mut d) = state.lock() {
                    d.s.save_carried();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("Treeline failed to start");
}
