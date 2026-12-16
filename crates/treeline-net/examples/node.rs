//! A bare-bones Treeline node for Linux and Windows, over WLAN.
//!
//! Run it on two computers on the same Wi-Fi or network. They find each other
//! automatically. Type a line and press Enter to post it; it shows up on the
//! other computer with sent and received times.
//!
//!     cargo run --release -p treeline-net --example node
//!     cargo run --release -p treeline-net --example node -- --peer 192.168.1.20:47700   # join a relay
//!     cargo run --release -p treeline-net --example node -- --port 47700                # be a relay
//!
//! Commands: /status  /feed  /people  /dm <id> <text>  /quit
//! Spaces:   /space <title>  /spaces  /join <n>  /hand  /requests  /approve <id>
//!           /auto on|off  /record on|off  /ok  /leave  /end
//! (Spaces here run the room: hands, approvals, recording. The voice itself
//! needs the Android/desktop apps' microphone and speaker.)
//! DMs are end-to-end encrypted and sealed; the other computer's id is shown
//! when its keys arrive (or with /people).
//!
//! This is a test harness, not the app: the identity is new each run and
//! nothing is saved. Your firewall may ask to allow incoming connections.

use std::io::BufRead;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use treeline_chat::client::ChatEvent;
use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::NodeConfig;
use treeline_core::post::PostBody;
use treeline_net::lan::{LanConfig, LanTransport};
use treeline_net::service::{Activity, Service};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn clock(t: u64) -> String {
    let s = t % 86_400;
    format!("{:02}:{:02}:{:02} UTC", s / 3600, (s / 60) % 60, s % 60)
}

fn report<E: std::fmt::Display>(r: Result<(), E>) {
    if let Err(e) = r {
        println!("couldn't: {e}");
    }
}

fn short(k: &[u8; 32]) -> String {
    k[..4].iter().map(|b| format!("{b:02x}")).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cfg = LanConfig::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--peer" => {
                let a: SocketAddr = args
                    .get(i + 1)
                    .and_then(|s| s.parse().ok())
                    .expect("--peer host:port");
                cfg.static_peers.push(a);
                i += 1;
            }
            "--port" => {
                cfg.listen_port = args
                    .get(i + 1)
                    .and_then(|s| s.parse().ok())
                    .expect("--port number");
                i += 1;
            }
            other => panic!("unknown argument {other}"),
        }
        i += 1;
    }

    let lan = LanTransport::start(cfg).expect("start WLAN transport");
    let port = lan.local_port();
    let mut service = Service::new(
        Identity::generate(KeyKind::Human, now()),
        NodeConfig::default(),
    );
    service.auto_fetch_unvouched = true;
    let me = service.node().identity().public().clone();
    service.add_transport(Box::new(lan));
    println!(
        "Treeline test node · you are {} · check words: {}",
        short(&me.sign_pk),
        me.check_words().join(" ")
    );
    println!(
        "Listening on port {port} (others can join with --peer <this-ip>:{port}). Searching the local network…"
    );

    let service = Arc::new(Mutex::new(service));

    // Background: keep sending, receiving and discovering.
    {
        let service = service.clone();
        std::thread::spawn(move || {
            loop {
                let ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as u64;
                let mut s = service.lock().unwrap();
                for a in s.tick_ms(ms) {
                    match a {
                        Activity::NeighborUp { routes } => {
                            println!(
                                "· neighbour in range via {}",
                                routes
                                    .iter()
                                    .map(|r| r.label())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        }
                        Activity::NeighborDown => println!("· a neighbour went out of range"),
                        Activity::PostReceived {
                            id,
                            sent_at,
                            received_at,
                            hops,
                            via,
                            trusted,
                        } => {
                            let text = s
                                .feed(true)
                                .into_iter()
                                .find(|f| f.id == id)
                                .map(|f| (f.author, f.text));
                            if let Some((author, text)) = text {
                                println!(
                                    "[Sent {} · Received {} · via {} · {} hop(s){}] {}: {}",
                                    clock(sent_at),
                                    clock(received_at),
                                    via.label(),
                                    hops,
                                    if trusted { "" } else { " · unvouched" },
                                    short(&author),
                                    text
                                );
                            }
                        }
                        Activity::MediaReceived { hash, .. } => {
                            println!("· media {} arrived, checked by Shield", short(&hash))
                        }
                        Activity::MediaBlocked { reason, .. } => {
                            println!("· media blocked: {}", reason.message())
                        }
                        Activity::PrivateMedia { media, .. } => {
                            println!("· private {:?} arrived ({} bytes, sealed in the chat)", media.kind, media.size)
                        }
                        Activity::Chat(ChatEvent::Message {
                            from,
                            sent_at,
                            received_at,
                            text,
                            ..
                        }) => println!(
                            "[DM · encrypted · Sent {} · Received {}] {}: {}",
                            clock(sent_at),
                            clock(received_at),
                            short(&from),
                            text
                        ),
                        Activity::Chat(ChatEvent::Delivered { delivered_at, .. }) => {
                            println!("· DM delivered at {}", clock(delivered_at))
                        }
                        Activity::Chat(other) => println!("· chat: {other:?}"),
                        Activity::SpaceFound {
                            title, recording, ..
                        } => {
                            println!(
                                "· Space nearby: \"{title}\"{} (see /spaces)",
                                if recording { " · recorded" } else { "" }
                            )
                        }
                        Activity::SpaceJoined { depth, .. } => {
                            println!("· in the Space, {depth} hop(s) from the host")
                        }
                        Activity::SpaceChanged { change, .. } => {
                            if change.became_speaker {
                                println!("· you're on stage");
                            }
                            if change.left_stage {
                                println!("· you're back in the audience");
                            }
                            if change.recording_started {
                                println!(
                                    "· RECORDED BY THE HOST. Type /ok if you're happy to speak."
                                );
                            }
                            if change.recording_stopped {
                                println!("· recording stopped");
                            }
                        }
                        Activity::HandRaised { who, vouched, .. } => println!(
                            "· ✋ {} wants to speak ({}) · /approve {}",
                            short(&who),
                            if vouched { "vouched" } else { "unvouched" },
                            short(&who)
                        ),
                        Activity::SpaceReaction { who, emoji, .. } => {
                            println!("· {emoji} from {}", short(&who))
                        }
                        Activity::SpaceComment { who, text, .. } => {
                            println!("· 💬 {}: {text}", short(&who))
                        }
                        Activity::SpaceEnded { .. } => println!("· the Space has ended"),
                        Activity::ListingReceived { id } => println!("· a listing for sale: {}", hex::encode(&id[..4])),
                        Activity::Alert { key, new } => println!("· {} community alert: {}", if new { "a new" } else { "an update to a" }, hex::encode(&key[..4])),
                    }
                }
                drop(s);
                std::thread::sleep(Duration::from_millis(100));
            }
        });
    }

    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        match line {
            "" => {}
            "/quit" => break,
            "/status" => {
                let s = service.lock().unwrap();
                for st in s.status() {
                    println!(
                        "{}: {} · {} link(s)",
                        st.kind.label(),
                        if st.available { "on" } else { "off" },
                        st.neighbors
                    );
                }
            }
            "/people" => {
                let s = service.lock().unwrap();
                for k in s.chat().known_keys() {
                    println!(
                        "{}  (use: /dm {} your message)",
                        short(&k.owner_id()),
                        short(&k.owner_id())
                    );
                }
            }
            dm if dm.starts_with("/dm ") => {
                let mut parts = dm[4..].splitn(2, ' ');
                let (Some(who), Some(text)) = (parts.next(), parts.next()) else {
                    println!("usage: /dm <id> <text>");
                    continue;
                };
                if who.len() < 4 {
                    println!("give at least 4 characters of their id (see /people)");
                    continue;
                }
                let mut s = service.lock().unwrap();
                let target = s
                    .chat()
                    .known_keys()
                    .map(|k| k.owner_id())
                    .find(|id| short(id).starts_with(who));
                match target {
                    Some(id) => {
                        let t = now();
                        match s.send_dm(&id, text, vec![], t) {
                            Ok(_) => println!("[DM · Sent {}] sealed and sent", clock(t)),
                            Err(e) => println!("not sent: {e}"),
                        }
                    }
                    None => println!("no one with id {who} yet; try /people"),
                }
            }
            "/spaces" => {
                let s = service.lock().unwrap();
                for (i, sp) in s.spaces_nearby(now()).iter().enumerate() {
                    println!(
                        "{i}: \"{}\" · {} listening · {}{}",
                        sp.title,
                        sp.listeners,
                        if sp.in_reach {
                            "in reach"
                        } else {
                            "too far to listen"
                        },
                        if sp.recording { " · recorded" } else { "" }
                    );
                }
            }
            "/hand" => report(service.lock().unwrap().raise_hand(now())),
            "/ok" => service.lock().unwrap().acknowledge_recording(),
            "/leave" => service.lock().unwrap().leave_space(),
            "/end" => report(service.lock().unwrap().end_space(now())),
            "/auto on" | "/auto off" => report(
                service
                    .lock()
                    .unwrap()
                    .set_auto_approve(line.ends_with("on"), now()),
            ),
            "/record on" | "/record off" => report(
                service
                    .lock()
                    .unwrap()
                    .set_recording(line.ends_with("on"), now()),
            ),
            "/requests" => {
                let mut s = service.lock().unwrap();
                for r in s.space_requests(now()) {
                    println!(
                        "✋ {} ({}) · /approve {}",
                        short(&r.who.sign_pk),
                        if r.vouched { "vouched" } else { "unvouched" },
                        short(&r.who.sign_pk)
                    );
                }
            }
            sp if sp.starts_with("/space ") => {
                let t = now();
                match service
                    .lock()
                    .unwrap()
                    .start_space(&sp[7..], false, t * 1_000)
                {
                    Ok(_) => println!("[Started {}] your Space is live", clock(t)),
                    Err(e) => println!("couldn't start: {e}"),
                }
            }
            j if j.starts_with("/join ") => {
                let mut s = service.lock().unwrap();
                let list = s.spaces_nearby(now());
                match j[6..]
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| list.get(i))
                {
                    Some(sp) => report(s.join_space(&sp.id, now() * 1_000)),
                    None => println!("no such Space; try /spaces"),
                }
            }
            a if a.starts_with("/approve ") => {
                let mut s = service.lock().unwrap();
                let prefix = a[9..].trim().to_string();
                let who = s
                    .space_requests(now())
                    .into_iter()
                    .map(|r| r.who.sign_pk)
                    .find(|k| prefix.len() >= 4 && short(k).starts_with(&prefix));
                match who {
                    Some(k) => report(s.approve_speaker(&k, now())),
                    None => println!("no request from {prefix}"),
                }
            }
            "/feed" => {
                let s = service.lock().unwrap();
                for f in s.feed(true) {
                    println!(
                        "[Sent {} · Received {}] {}: {}",
                        clock(f.sent_at),
                        clock(f.received_at),
                        short(&f.author),
                        f.text
                    );
                }
            }
            text => {
                let t = now();
                match service
                    .lock()
                    .unwrap()
                    .publish(PostBody::story(text), t, 86_400)
                {
                    Ok(_) => println!("[Sent {}] posted", clock(t)),
                    Err(e) => println!("not posted: {e}"),
                }
            }
        }
    }
}
